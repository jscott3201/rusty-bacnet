//! The one owner of a node's Number controls (#2839): the standalone
//! client, the server and the endpoint each run a [`NumberOwner`] over
//! their link, and a node learns its network's number nowhere else.
//!
//! The owner answers What-Is-Network-Number when it holds the number,
//! holding the answer to a broadcast question as a node that is not a
//! router may ([`DelayedAnswer`], #2597), and takes the number by the rule
//! in [`rounds`](super::rounds): only from the answers to the node's own
//! question ([`LocalNetworkNumber::asking`]), when every one names it, and
//! a new one only after the router check below. An announcement nobody
//! asked for that names another number is a cue to ask, paced; it sets
//! nothing. An owner told not to ask on announcements
//! ([`NumberOwner::asking_on_announcements`]) passes such a cue over.
//!
//! **The router check** (maintainer decisions on #2826, 2026-11-26). A
//! window's answers agreed on a number other than the one the node holds,
//! none included. Taking it would make every device the node reaches
//! through a router on that network local, now and later. A router lists
//! the networks it can reach, never the one its port is on (Clause
//! 6.6.3.2), so a link can't be a network a router on it routes to. Before
//! taking the number the owner broadcasts the node's router query for it,
//! the one the router rule sends ([`crate::router_learning`], #2845), and
//! listens for the node's APDU timeout, [`MIN_WAIT`] at least, as that
//! rule's own checks do:
//!
//! - no router on this link answers: the number is taken;
//! - a router answers that it routes there: the number is refused;
//! - an answer may have been lost, to a lagging report receiver or to a
//!   queue on the way to the owner, or the query didn't go: refused too.
//!
//! A refusal keeps what the node held and counts in
//! [`LocalNetworkNumber::disagreements`]. Each check is one query for one
//! window that agreed, and windows come only from the node's own questions,
//! which are paced. A router that, against the clause, lists the network of
//! the port the query came in on keeps the node from taking that number at
//! all: the node stays as it was, which is safe, and the counter shows it.
//!
//! A number that was configured, a registered Network Port's, is the
//! node's whatever it hears: the owner asks nothing for it and opens no
//! window.
//!
//! Where the number lives is the host's ([`NumberStore`]): in the task
//! ([`Held`]), in a registered Network Port, or beside a table that folds
//! when it changes. The host also owns the queue of controls and stamps
//! each as it arrives ([`Received`]), runs the owner's turns beside
//! whatever else its task waits for, and broadcasts the answers the owner
//! hands it, by the path its other sends take.

use super::rounds::{CUE_HOLD_MAX, CUE_HOLD_MIN, Decision, Heard, Learning, window_for};
use super::{DelayedAnswer, LocalNetworkNumber, NumberControl, number_is_reply};
use crate::layer::{NetworkLayer, ReceivedNetworkControl};
use crate::router_checks::Answer;
use crate::router_learning::{MIN_WAIT, RouterReports, routers_to};
use bacnet_npdu::NetworkMessageType;
use bacnet_transport::port::TransportPort;
use bacnet_transport::warn_throttle::WarnThrottle;
use bacnet_transport::warn_throttled;
use bacnet_types::network_number::NetworkNumber;
use tokio::sync::mpsc;
use tokio::time::{Duration, Instant};
use tracing::debug;

/// The quality of a number set by local configuration (Clause 12.56).
const CONFIGURED: u8 = 3;

/// A Number control and when the node heard it: an answer is judged by
/// when it came, not when the owner took it from its queue (#2826).
#[derive(Debug, Clone, Copy)]
pub struct Received {
    /// The control.
    pub control: NumberControl,
    /// When the host took it from its link.
    pub at: Instant,
}

impl Received {
    /// `control`, heard now.
    pub fn now(control: NumberControl) -> Self {
        Self {
            control,
            at: Instant::now(),
        }
    }

    /// `control` as a Number control heard now, when it is one.
    pub fn heard(control: &ReceivedNetworkControl) -> Option<Self> {
        NumberControl::parse(control).map(Self::now)
    }
}

/// Where a node's number lives. The owner reads and changes it only
/// through here, and the store publishes what it holds to the layer's
/// [`LocalNetworkNumber`] with whatever follows a change.
pub trait NumberStore: Send {
    /// The state held, after `announcement` (a number and its configured
    /// flag) was applied to it by Clause 6.4.20's precedence when one is
    /// given, published to the layer's slot. `None` when the store has
    /// gone (its Network Port was removed): the control is passed over.
    fn apply(
        &mut self,
        announcement: Option<(u16, u8)>,
    ) -> impl Future<Output = Option<NetworkNumber>> + Send;
}

/// A number held in the owner's task, for a node with no registered
/// Network Port: it starts unknown and is published to the layer's slot.
#[derive(Debug)]
pub struct Held {
    state: NetworkNumber,
    slot: LocalNetworkNumber,
}

impl Held {
    /// An unknown number, published to `slot`.
    pub fn new(slot: LocalNetworkNumber) -> Self {
        Self {
            state: NetworkNumber::default(),
            slot,
        }
    }
}

impl NumberStore for Held {
    async fn apply(&mut self, announcement: Option<(u16, u8)>) -> Option<NetworkNumber> {
        if let Some((number, flag)) = announcement {
            self.state.observe(number, flag);
        }
        self.slot.publish(self.state);
        Some(self.state)
    }
}

/// How long a node's owner listens, for the answers to a question of the
/// node's and for the answers to the router check's query, and how long it
/// holds off between the questions that announcements call for. A host
/// gets them from [`Self::for_node`] alone, which keeps the router check
/// from listening too briefly to hear a router.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberWaits {
    /// How long the answers to a What-Is-Network-Number count.
    window: Duration,
    /// How long the router check listens.
    check: Duration,
    /// The hold after the first question an announcement calls for
    /// ([`CUE_HOLD_MIN`]).
    hold_min: Duration,
    /// The longest hold between two such questions, and the quiet after
    /// which the hold starts over ([`CUE_HOLD_MAX`]).
    hold_max: Duration,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static TEST_WAITS: std::cell::Cell<Option<NumberWaits>> = const { std::cell::Cell::new(None) };
}

/// Test support: have [`NumberWaits::for_node`] give `waits` on this thread
/// from now on, whatever the APDU timeout, so a wire test on the wall
/// clock learns a number in well under the window a held answer sets;
/// `None` puts the real waits back. A host takes its waits as it starts,
/// in the task that starts it, so set this on the test's thread before the
/// start.
#[cfg(any(test, feature = "test-support"))]
pub fn waits_for_tests(waits: Option<NumberWaits>) {
    TEST_WAITS.with(|held| held.set(waits));
}

impl NumberWaits {
    /// Test support: waits of a test's own choosing, the router check's
    /// below three seconds included, for [`waits_for_tests`]. `window` is
    /// how long answers count, `check` how long the router check listens,
    /// and `hold_min` and `hold_max` the first and the longest hold between
    /// the questions that announcements call for.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn for_tests(
        window: Duration,
        check: Duration,
        hold_min: Duration,
        hold_max: Duration,
    ) -> Self {
        Self {
            window,
            check,
            hold_min,
            hold_max,
        }
    }

    /// The waits of a node whose APDU timeout is `apdu_timeout`: the window
    /// [`window_for`] it, and for the router check that timeout, or
    /// three seconds when it is shorter (the router rule's own floor): a
    /// router's answer that came after a briefer wait would read as no
    /// router at all.
    pub fn for_node(apdu_timeout: Duration) -> Self {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(waits) = TEST_WAITS.with(std::cell::Cell::get) {
            return waits;
        }
        Self {
            window: window_for(apdu_timeout),
            check: apdu_timeout.max(MIN_WAIT),
            hold_min: CUE_HOLD_MIN,
            hold_max: CUE_HOLD_MAX,
        }
    }
}

/// The owner's next piece of work ([`NumberOwner::next`]).
#[derive(Debug)]
pub enum NumberTurn {
    /// A control arrived.
    Control(Received),
    /// The answer a broadcast question left waiting came due.
    Answer,
    /// The window the node's question opened has closed.
    Closes,
}

/// The owner of one node's Number controls: the standalone client, the
/// server and the endpoint each run one over their link (#2839). It answers
/// What-Is-Network-Number when the node holds the number, and takes a
/// number only from the answers to the node's own question
/// ([`LocalNetworkNumber::asking`]), when every answer in the window after
/// it names one number, and a number other than the one held only after a
/// router check: the node's router query for that network, which no router
/// on the link may answer (Clause 6.6.3.2). An announcement nobody asked
/// for that names another number only has the owner ask, paced, unless it
/// was told not to ([`Self::asking_on_announcements`]); a
/// configured number is never asked about or changed. A window that
/// decides nothing counts in [`LocalNetworkNumber::disagreements`].
///
/// The host's task takes each turn from [`Self::next`] and gives it to
/// [`Self::take`].
#[derive(Debug)]
pub struct NumberOwner<S> {
    store: S,
    slot: LocalNetworkNumber,
    /// The answer to a broadcast What-Is-Network-Number, held for its
    /// random wait and dropped when another node answers first (#2597).
    answer: DelayedAnswer,
    /// The window a question opens, and the hold on the questions that
    /// unasked announcements call for.
    learning: Learning,
    /// Where the router check's answers come from.
    reports: RouterReports,
    /// How long the router check listens.
    check_wait: Duration,
    /// Whether an unasked announcement that names another number has the
    /// owner ask.
    asks_on_announcements: bool,
    /// A window that decided nothing, or a number the check refused.
    refusals: WarnThrottle,
}

impl<S: NumberStore> NumberOwner<S> {
    /// An owner for the node whose layer holds `slot`, keeping the number
    /// in `store` and listening as `waits` says
    /// ([`NumberWaits::for_node`]). The router check hears its answers
    /// through `reports`; reports that can't tell a lost answer
    /// ([`RouterReports::new`] with `None`) refuse every new number.
    pub fn new(
        store: S,
        slot: LocalNetworkNumber,
        waits: NumberWaits,
        reports: RouterReports,
    ) -> Self {
        Self {
            store,
            slot,
            answer: DelayedAnswer::new(),
            learning: Learning::new(waits.window).holding(waits.hold_min, waits.hold_max),
            reports,
            check_wait: waits.check,
            asks_on_announcements: true,
            refusals: WarnThrottle::default(),
        }
    }

    /// Whether the owner asks What-Is-Network-Number when an announcement
    /// nobody asked for names another number than the one held; it does by
    /// default. With `false` such an announcement changes nothing, sends
    /// nothing and starts no hold, so the owner never asks by itself: it
    /// still answers questions and still takes a number from the answers to
    /// a question the host sent ([`LocalNetworkNumber::asking`]), router
    /// check included.
    pub fn asking_on_announcements(mut self, asks: bool) -> Self {
        self.asks_on_announcements = asks;
        self
    }

    /// Wait for the next piece of work: a control from `controls`, the
    /// held answer coming due, or the open window closing. `None` once
    /// `controls` has closed. Cancel safe: nothing is taken until this
    /// returns, so a host may wait for other work beside it.
    pub async fn next(&mut self, controls: &mut mpsc::Receiver<Received>) -> Option<NumberTurn> {
        loop {
            tokio::select! {
                control = controls.recv() => return control.map(NumberTurn::Control),
                () = self.answer.due() => return Some(NumberTurn::Answer),
                // Not while controls wait in the queue: one that came
                // before the close is an answer still to count.
                () = self.learning.closes(), if controls.is_empty() => {
                    // One queued while this waited goes first too. What
                    // its host has stamped and not yet queued is late when
                    // it comes (`Heard::Late`).
                    if controls.is_empty() {
                        return Some(NumberTurn::Closes);
                    }
                }
            }
        }
    }

    /// Do `turn`'s work on `network`, the node's link: ask, or decide what
    /// a closed window's answers named. Its own sends, the question and
    /// the router check's query, are finished before it returns, the
    /// check's wait included, and it holds no lock of its own across them.
    /// Returns the Network-Number-Is that answers a question now, a
    /// complete local-control NPDU for the host to broadcast on the link:
    /// the answer to a What-Is-Network-Number sent to this node alone, or
    /// the held answer to a broadcast one that came due.
    pub async fn take<T: TransportPort + 'static>(
        &mut self,
        turn: NumberTurn,
        network: &NetworkLayer<T>,
    ) -> Option<[u8; 6]> {
        let Received { control, at } = match turn {
            NumberTurn::Control(received) => received,
            NumberTurn::Answer => {
                self.answer.taken();
                return number_is_reply(self.store.apply(None).await?);
            }
            NumberTurn::Closes => {
                self.close(network).await;
                return None;
            }
        };
        match control {
            NumberControl::NumberIs { number, flag } => {
                // A window that closed before this came is decided first,
                // so its answers and later ones never mix.
                if self.learning.due(at) {
                    self.close(network).await;
                }
                let state = self.heard(number, flag, at, network).await?;
                // After the state took the announcement in, so one naming
                // the number held counts as agreeing.
                self.answer.heard(state, number, flag);
                None
            }
            NumberControl::WhatIs { broadcast } => {
                let state = self.store.apply(None).await?;
                self.answer
                    .asked(state, broadcast)
                    .then(|| number_is_reply(state))
                    .flatten()
            }
        }
    }

    /// A Network-Number-Is naming `number` with `flag` came at `at`: the
    /// state held once it is dealt with.
    async fn heard<T: TransportPort + 'static>(
        &mut self,
        number: u16,
        flag: u8,
        at: Instant,
        network: &NetworkLayer<T>,
    ) -> Option<NetworkNumber> {
        let state = self.store.apply(None).await?;
        let (ours, quality) = state.snapshot();
        if quality == CONFIGURED {
            // Nothing heard changes a configured number: the store only
            // notes one that conflicts.
            return self.store.apply(Some((number, flag))).await;
        }
        match self
            .learning
            .heard((ours, number, flag), self.slot.question(), at)
        {
            // Nobody asked: the number is the one held, and its quality
            // changes only by a window's answers (lead decision,
            // 2026-12-03).
            Heard::Answer | Heard::Same => Some(state),
            Heard::Late => {
                if number != ours {
                    self.refused(
                        ours,
                        Some(number),
                        "an answer to What-Is-Network-Number came after its window was decided",
                    );
                }
                Some(state)
            }
            Heard::Cue { .. } if !self.asks_on_announcements => {
                debug!(
                    number,
                    "an unasked Network-Number-Is is passed over: this owner does not ask on \
                     announcements"
                );
                Some(state)
            }
            Heard::Cue { ask } => {
                debug!(number, ask, "an unasked Network-Number-Is is a cue");
                // Only a question that went takes the hold.
                if ask && ask_number(network, &self.slot).await {
                    self.learning.cue_asked(Instant::now());
                }
                Some(state)
            }
        }
    }

    /// The open window has closed: act on what its answers decided. Count
    /// and log a split or a possible loss; take an agreed number that
    /// changes the one held only after the router check, unless a router
    /// routes there or may have said so.
    async fn close<T: TransportPort + 'static>(&mut self, network: &NetworkLayer<T>) {
        let decision = self
            .learning
            .close(self.slot.losses(), self.slot.question());
        let (number, flag) = match decision {
            Decision::Unanswered => return,
            Decision::Void => {
                debug!(
                    "a What-Is-Network-Number window's question may not have gone; it decides \
                     nothing"
                );
                return;
            }
            Decision::Lost => {
                return self.refused(
                    0,
                    None,
                    "an answer to What-Is-Network-Number may have been lost",
                );
            }
            Decision::Split => {
                return self.refused(
                    0,
                    None,
                    "the answers to What-Is-Network-Number named different numbers",
                );
            }
            Decision::Agreed { number, flag } => (number, flag),
        };
        let Some(state) = self.store.apply(None).await else {
            return;
        };
        let (ours, quality) = state.snapshot();
        if quality == CONFIGURED {
            return;
        }
        // Every change of number waits for the check (maintainer decision,
        // 2026-11-26).
        if number != ours {
            const LOST: &str =
                "a router's answer for the network the answers named may have been lost";
            let losses = self.slot.losses();
            let refusal =
                match routers_to(network, &self.reports, number, None, self.check_wait).await {
                    Ok(Some(routers)) if routers.answer() != Answer::Nobody => {
                        Some("a router on this link routes to the network the answers named")
                    }
                    // A control turned away on the way to this owner while the
                    // check listened counts too: the node lost track of what
                    // the link said meanwhile.
                    Ok(Some(_)) if self.slot.losses() == losses => None,
                    Ok(Some(_)) | Ok(None) => Some(LOST),
                    Err(error) => {
                        debug!(%error, number, "the router check's query failed");
                        Some("the router check for the network the answers named sent no query")
                    }
                };
            if let Some(why) = refusal {
                return self.refused(ours, Some(number), why);
            }
        }
        // An agreed number the held one outranks (a learned answer against
        // a number taken as configured, Clause 6.4.20) is passed over: the
        // node kept its number against what it heard, which counts.
        if let Some(state) = self.store.apply(Some((number, flag))).await
            && state.snapshot().0 != number
        {
            self.refused(
                ours,
                Some(number),
                "the answers to What-Is-Network-Number named a number the one held outranks",
            );
        }
    }

    /// A window decided nothing, for `why`: count it, and log it once an
    /// interval. `held` is the node's number (zero when unknown) and
    /// `named` the number the window's answers agreed on, if they did.
    fn refused(&self, held: u16, named: Option<u16>, why: &'static str) {
        self.slot.refused();
        warn_throttled!(
            self.refusals,
            number = held,
            named,
            why,
            "{why}; this network's number stays as it was"
        );
    }
}

/// Ask this network's number with a local broadcast What-Is-Network-Number,
/// which carries no DNET and is never routed (Clause 6.4.19), noted in
/// `slot` so its answers count. Whether it went: a send that fails is
/// logged and left for the next need.
async fn ask_number<T: TransportPort + 'static>(
    network: &NetworkLayer<T>,
    slot: &LocalNetworkNumber,
) -> bool {
    let ask = network.send_network_message(NetworkMessageType::WHAT_IS_NETWORK_NUMBER, &[], None);
    match slot.asking(ask).await {
        Ok(()) => true,
        Err(error) => {
            debug!(%error, "What-Is-Network-Number broadcast failed");
            false
        }
    }
}

#[cfg(test)]
mod tests;
