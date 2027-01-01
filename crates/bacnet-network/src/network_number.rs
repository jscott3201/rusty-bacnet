//! The two local nonrouter Network Number controls: their packet contract,
//! the number a node holds, and the one owner that learns it ([`NumberOwner`]).
use crate::layer::{QueueAdmissionCounters, ReceivedNetworkControl};
use bacnet_npdu::NetworkMessageType;
use bacnet_router_core::message::NetworkNumberIs;
use bacnet_types::error::Error;
use bacnet_types::network_number::NetworkNumber;
use bacnet_types::sync::MutexExt;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::time::Instant;

/// A validated local control, independent of transport and configured authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberControl {
    /// A local query.
    WhatIs {
        /// Whether it came as a logical broadcast, which lets a node that
        /// is not a router hold its answer (up to [`ANSWER_DELAY_MAX`]); one sent to
        /// the node alone is answered at once (Clause 6.4.19).
        broadcast: bool,
    },
    /// A valid logical-broadcast announcement.
    NumberIs {
        /// Peer-reported number, in 1..=65534.
        number: u16,
        /// Peer-reported configured flag, zero or one.
        flag: u8,
    },
}
impl NumberControl {
    /// Refuse routed, malformed or ineligible controls without changing state.
    pub fn parse(control: &ReceivedNetworkControl) -> Option<Self> {
        Self::parse_npdu(&control.npdu, control.link_layer_group)
    }

    /// Parse a decoded NPDU with its actual logical link delivery kind.
    pub fn parse_npdu(npdu: &bacnet_encoding::npdu::Npdu, link_layer_group: bool) -> Option<Self> {
        if !npdu.is_network_message() || npdu.source.is_some() || npdu.destination.is_some() {
            return None;
        }
        match npdu.message_type {
            Some(t)
                if t == NetworkMessageType::WHAT_IS_NETWORK_NUMBER && npdu.payload.is_empty() =>
            {
                Some(Self::WhatIs {
                    broadcast: link_layer_group,
                })
            }
            Some(t) if t == NetworkMessageType::NETWORK_NUMBER_IS && link_layer_group => {
                // The router core's view, the one reader of this payload
                // (#1818): it refuses any length but three octets.
                let NetworkNumberIs { network, flag } =
                    NetworkNumberIs::parse(&npdu.payload).ok()?;
                (network != 0 && network != u16::MAX && flag <= NetworkNumberIs::CONFIGURED)
                    .then_some(Self::NumberIs {
                        number: network,
                        flag,
                    })
            }
            _ => None,
        }
    }
}

/// Encode a known number as a complete local-broadcast control NPDU.
/// Learned-configured state still transmits flag zero; unknown has no reply.
pub fn number_is_reply(state: NetworkNumber) -> Option<[u8; 6]> {
    let (number, quality) = state.snapshot();
    if number == 0 {
        return None;
    }
    let [high, low, flag] = NetworkNumberIs {
        network: number,
        flag: u8::from(quality == 3),
    }
    .to_bytes();
    Some([
        1,
        0x80,
        NetworkMessageType::NETWORK_NUMBER_IS.to_raw(),
        high,
        low,
        flag,
    ])
}

/// The number of the network a single-port node is attached to, shared
/// between the task that owns its Number controls and the senders that read
/// it. Each [`NetworkLayer`](crate::layer::NetworkLayer) holds one
/// ([`NetworkLayer::local_network_number`](crate::layer::NetworkLayer::local_network_number)),
/// and clones share one value. Reading or publishing takes no lock.
///
/// It starts unknown. The layer never learns a number by itself: the owner of
/// its Number controls ([`NumberOwner`]) publishes the state it holds
/// whenever what it heard may have changed it, and a registered Network
/// Port's owner also publishes the port's number at startup. The value is a
/// copy of that state, never a second authority.
///
/// Beside the number it keeps what every role on the node shares about
/// learning it (#2839): the note of the node's latest
/// What-Is-Network-Number ([`Self::asking`]), which opens the window its
/// answers count in, the controls lost on the way to the owner
/// ([`Self::turned_away`] and the layer's own control queue), and the
/// windows that decided nothing ([`Self::disagreements`]). A client on a
/// node's seat asks through the node's layer, so the node's owner sees its
/// question.
#[derive(Clone, Debug, Default)]
pub struct LocalNetworkNumber(Arc<Shared>);

/// The number first, where it always sat: a read is the one load it was.
#[repr(C)]
#[derive(Debug, Default)]
struct Shared {
    number: AtomicU16,
    /// A question went out. A send that failed doesn't count.
    asked: AtomicBool,
    /// The node's questions.
    questions: Mutex<Questions>,
    /// Controls a queue behind the layer's turned away, full.
    turned_away: AtomicU64,
    /// Windows that decided nothing, and numbers the router check refused.
    disagreements: AtomicU64,
    /// The layer's control queue's counts, once it has a control receiver.
    drops: OnceLock<QueueAdmissionCounters>,
}

/// The node's questions: the note the owner judges answers by, and the
/// latest one known to have gone out, which a note goes back to.
#[derive(Debug, Default)]
struct Questions {
    /// The latest question, which went or is going.
    noted: Option<Question>,
    /// The latest question that went.
    went: Option<Question>,
}

impl LocalNetworkNumber {
    /// Record the number `state` holds. An unknown state records unknown;
    /// a known number is always in 1..=65534.
    pub fn publish(&self, state: NetworkNumber) {
        self.0.number.store(state.snapshot().0, Ordering::Release);
    }

    /// The last number published, or `None` while it is unknown.
    pub fn get(&self) -> Option<u16> {
        match self.0.number.load(Ordering::Acquire) {
            0 => None,
            number => Some(number),
        }
    }

    /// Send a What-Is-Network-Number with `send`, noting first when it goes
    /// and how many controls were lost by then, so the answers that come in
    /// the window after it count (#2826), and give the send's own result. A
    /// send that fails, or is cut off before it finishes, puts the note
    /// back to the latest question that did go out, never to one whose own
    /// send was still running. Every question a node sends goes through
    /// here, whichever role sends it: an answer to a question that was not
    /// noted is only a cue.
    pub async fn asking<R>(
        &self,
        send: impl Future<Output = Result<R, Error>>,
    ) -> Result<R, Error> {
        let question = Question {
            at: Instant::now(),
            losses: self.losses(),
        };
        self.0.questions.locked().noted = Some(question);
        let mut note = Note {
            shared: &self.0,
            question,
            went: false,
        };
        let sent = send.await;
        if sent.is_ok() {
            note.went = true;
            let mut questions = self.0.questions.locked();
            if questions.went.is_none_or(|went| went.at <= question.at) {
                questions.went = Some(question);
            }
            // A cancelled question beside this one may have put the note
            // back past it.
            if questions.noted.is_none_or(|noted| noted.at <= question.at) {
                questions.noted = Some(question);
            }
            self.0.asked.store(true, Ordering::Release);
        }
        sent
    }

    /// Whether a question of the node's has gone out. Clause 6.4.19 has a
    /// node keep the answer rather than repeat the question, so a role asks
    /// on its first need only while this is `false`.
    pub fn asked(&self) -> bool {
        self.0.asked.load(Ordering::Acquire)
    }

    /// A queue between the layer's control queue and the Number owner
    /// turned a control away, full: a window open now may have lost an
    /// answer, and decides nothing (#2826).
    pub fn turned_away(&self) {
        self.0.turned_away.fetch_add(1, Ordering::Relaxed);
    }

    /// How many controls a queue between the layer's control queue and the
    /// Number owner has turned away, full ([`Self::turned_away`]): a part
    /// of [`Self::losses`], which counts the layer's own queue too. A
    /// node's counters show it (#2640).
    pub fn turned_away_count(&self) -> u64 {
        self.0.turned_away.load(Ordering::Relaxed)
    }

    /// How many times the node kept its number against what it heard: a
    /// window of answers that named two numbers, or may have lost one, an
    /// agreed number the router check refused or the number held outranks,
    /// and an answer naming another number that came after its window was
    /// decided (#2826, #2839).
    pub fn disagreements(&self) -> u64 {
        self.0.disagreements.load(Ordering::Relaxed)
    }

    /// The node's latest question.
    pub(crate) fn question(&self) -> Option<Question> {
        self.0.questions.locked().noted
    }

    /// Controls lost so far on the way to the Number owner: to the layer's
    /// control queue, or to a queue behind it. What is lost before them, in
    /// the socket's buffer or on the link, isn't counted.
    pub fn losses(&self) -> u64 {
        let layer = self.0.drops.get().map_or(0, |drops| {
            let counts = drops.snapshot();
            counts.full_drops.saturating_add(counts.closed_drops)
        });
        layer.saturating_add(self.0.turned_away.load(Ordering::Relaxed))
    }

    /// A window decided nothing, or the router check refused its number.
    pub(crate) fn refused(&self) {
        self.0.disagreements.fetch_add(1, Ordering::Relaxed);
    }

    /// Count what the layer's control queue turns away among the losses.
    pub(crate) fn count_drops(&self, drops: QueueAdmissionCounters) {
        let _ = self.0.drops.set(drops);
    }
}

/// A question's note while its send runs: unless the send finished and
/// went, the note goes back to the latest question that did. Not to the
/// note this one replaced: that may be another question still being sent,
/// which, cancelled first, would be left noted though it never went.
struct Note<'a> {
    shared: &'a Shared,
    question: Question,
    went: bool,
}

impl Drop for Note<'_> {
    fn drop(&mut self) {
        if self.went {
            return;
        }
        let mut questions = self.shared.questions.locked();
        if questions.noted == Some(self.question) {
            questions.noted = questions.went;
        }
    }
}

mod answer;
pub(crate) use answer::DelayedAnswer;
#[cfg(any(test, feature = "test-support"))]
pub use answer::queue_answer_waits;
pub use answer::{ANSWER_DELAY_MAX, ANSWER_DELAY_MIN};

mod rounds;
use rounds::Question;
pub use rounds::{ANSWER_MARGIN, CUE_HOLD_MAX, CUE_HOLD_MIN, LONGEST_WINDOW, window_for};

mod owner;
#[cfg(any(test, feature = "test-support"))]
pub use owner::waits_for_tests;
pub use owner::{Held, NumberOwner, NumberStore, NumberTurn, NumberWaits, Received};

#[cfg(test)]
mod tests;
