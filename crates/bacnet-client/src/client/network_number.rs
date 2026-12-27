//! One bounded serial owner; raw Reject/APDU dispatch never awaits Number egress.
//!
//! The client asks for its network's number on first need, never at start
//! (#2572): before its first Who-Is, whose answers are about to fill the
//! discovery table, and when it first stores a routed row while the number
//! is unknown, the row that can turn out to be a local device's twin. A
//! client that only names devices by address never asks. After that first
//! ask, each return of the link while the number is still unknown asks once
//! more. Clause 6.4.19 lets any node ask with a local broadcast and has it
//! keep the answer rather than repeat the question, so a known number is
//! never asked for again.
//!
//! All of that is [`NetworkNumberSource::AskAsNeeded`], the default. With
//! the other sources the client never asks by itself (#3157): each way it
//! would is closed in [`Asking`] and in the owner below, and a question
//! goes only by [`BACnetClient::what_is_network_number`]. A given number is
//! published before the link starts and held as a configured one.
//!
//! The number itself comes only from the answers to the client's own
//! questions, when every one names it, and a new one only after a router
//! check; an announcement it did not ask for that names another number is
//! a cue to ask (#2826), for a client that asks by itself. That rule is
//! the network crate's [`NumberOwner`], which the server and the endpoint
//! learn through too (#2839); this task runs it with the client's own
//! store, whose number folds the discovery table when it changes.
//!
//! The client also answers the question when it holds the number. It is
//! not a router, so the same clause lets it hold its answer to a broadcast
//! question for a random wait and skip it when another node answers first
//! (#2597, [`NumberOwner`]); a question
//! sent to the client alone is answered at once.
use super::device_events::{self, TableNotices};
use super::*;
use bacnet_network::layer::QueueAdmissionCounters;
use bacnet_network::layer::ReceivedNetworkReport;
use bacnet_network::network_number::{LocalNetworkNumber, NumberOwner, NumberStore, NumberWaits};
use bacnet_network::router_learning::RouterReports;
use bacnet_npdu::NetworkMessageType;
use bacnet_types::network_number::{NetworkNumber, Observation};
use std::sync::atomic::{AtomicU8, Ordering};
use tokio::sync::{Notify, watch};

pub(super) use bacnet_network::network_number::Received;

use crate::poll_gate::PollGate;

pub(super) const CAPACITY: usize = 256;

/// [`Asking::sends`]: the client sends.
const OPEN: u8 = 0;
/// [`Asking::sends`]: the node this client is seated on restricts
/// initiation (DeviceCommunicationControl, Clause 16.1): the client
/// initiates no service, but its network-layer messages, which are no
/// service, still go out.
const RESTRICTED: u8 = 1;
/// [`Asking::sends`]: the seat this client ran on has closed: its node
/// stopped or dropped it, or the client was stopped. Nothing more is sent,
/// the question for the network's number included.
const SEALED: u8 = 2;

/// Why [`Asking::sends`] refuses a send.
pub(super) enum Refusal {
    /// DeviceCommunicationControl restricts the node.
    Restricted,
    /// The seat has closed.
    Sealed,
}

/// When the client asks for its network's number: shared by the request
/// methods, which ask before a Who-Is, the dispatch task, which wants an
/// ask when it stores a routed row, and the Number owner, which makes that
/// ask and the ones a link return calls for.
#[derive(Debug)]
pub(super) struct Asking {
    /// The client asks by itself: the link takes the local Number
    /// controls, without which nothing is asked and no owner runs, and the
    /// client's source is [`NetworkNumberSource::AskAsNeeded`] (#3157).
    /// Every way it asks tests this: [`Self::first_need`], [`Self::want`],
    /// [`Self::owner_need`] and [`Self::again`].
    asks: bool,
    /// The client runs on a seat (#2617): the node owns the network layer,
    /// so the client's stop leaves it running. Kept here, beside the other
    /// flag, so neither the client nor this allocation grows for it.
    pub(super) seated: bool,
    /// [`OPEN`], [`RESTRICTED`] or [`SEALED`]: whether this client may send
    /// what keeps no transaction (#2617). Never other than open for a client
    /// with a transport of its own.
    sends: AtomicU8,
    /// Held across a send, so two needs at once ask once. A need takes it
    /// only as it is polled (#2759).
    sending: PollGate,
    /// Wakes the owner to ask for the dispatch task, which never waits on
    /// Number egress.
    wanted: Notify,
    /// The layer's number slot, which notes the node's questions and
    /// counts the controls lost on the way to its Number owner (#2826,
    /// #2839). A question that went is noted there, for every role on the
    /// node, so the next need doesn't ask again.
    slot: LocalNetworkNumber,
}

impl Asking {
    pub(super) fn new(asks: bool, slot: LocalNetworkNumber) -> Self {
        Self {
            asks,
            seated: false,
            sends: AtomicU8::new(OPEN),
            sending: PollGate::default(),
            wanted: Notify::new(),
            slot,
        }
    }

    /// The client's own queue for the Number owner turned a control away,
    /// full: a window open now may have lost an answer. On a seat the
    /// node's owner has a queue of its own, and this one only wakes the
    /// client's fold, so nothing was lost.
    pub(super) fn turned_away(&self) {
        if !self.seated {
            self.slot.turned_away();
        }
    }

    /// The client's seat closed: see [`SEALED`].
    pub(super) fn seal(&self) {
        self.sends.store(SEALED, Ordering::Release);
    }

    /// Whether the client's seat has closed.
    pub(super) fn is_sealed(&self) -> bool {
        self.sends.load(Ordering::Relaxed) == SEALED
    }

    /// Follow the node's DeviceCommunicationControl state (#2617). A sealed
    /// client stays sealed.
    pub(super) fn restrict(&self, restricted: bool) {
        let (from, to) = if restricted {
            (OPEN, RESTRICTED)
        } else {
            (RESTRICTED, OPEN)
        };
        let _ = self
            .sends
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Relaxed);
    }

    /// Whether this client may initiate a service now. One load and a test,
    /// as the seal's check always was; the reason is read only on refusal.
    #[inline]
    pub(super) fn refusal(&self) -> Option<Refusal> {
        match self.sends.load(Ordering::Relaxed) {
            OPEN => None,
            RESTRICTED => Some(Refusal::Restricted),
            _ => Some(Refusal::Sealed),
        }
    }

    /// Wait until the dispatch task wants the number asked for.
    pub(super) async fn wanted(&self) {
        self.wanted.notified().await;
    }

    /// Whether the client may send a question of its own now.
    fn may_ask(&self) -> bool {
        self.asks && !self.is_sealed()
    }

    /// Ask now, unless the client doesn't ask by itself, the number is
    /// known, or the question went out already. Awaited before a Who-Is,
    /// so the question goes ahead of it; a send that fails is logged and
    /// doesn't hold the Who-Is back. How the send ended, when this call made
    /// it: the caller owes it a record
    /// ([`BACnetClient::ask_first_need`]).
    pub(super) async fn first_need<T: TransportPort + 'static>(
        &self,
        network: &NetworkLayer<T>,
    ) -> Option<Result<(), Error>> {
        let needed = || !self.slot.asked() && self.slot.get().is_none();
        if !self.may_ask() || !needed() {
            return None;
        }
        let _one = self.sending.lock().await;
        if !needed() {
            return None;
        }
        Some(self.ask(network).await)
    }

    /// The dispatch task stored a routed row while the number is unknown:
    /// the owner asks, once, if nothing has. Never waits.
    pub(super) fn want(&self) {
        if self.asks && !self.slot.asked() {
            self.wanted.notify_one();
        }
    }

    /// The owner's ask for a routed row stored while the number is unknown.
    /// It never waits on the send lock, so the owner's controls keep
    /// moving: a busy lock means a question is going out already, and one
    /// that fails is asked again at the next need. It runs in the client's
    /// own task, with no caller to charge, so it makes no record.
    pub(super) async fn owner_need<T: TransportPort + 'static>(&self, network: &NetworkLayer<T>) {
        let needed = || !self.slot.asked() && self.slot.get().is_none();
        if !self.may_ask() {
            return;
        }
        let Some(_one) = self.sending.try_lock() else {
            return;
        };
        if needed() {
            let _logged = self.ask(network).await;
        }
    }

    /// The link is back: ask again if a question went out before and the
    /// number is still unknown. A link return never starts the asking, and
    /// the owner doesn't wait for a question already going out. A client
    /// that leaves the asking to the application doesn't repeat its
    /// question: that would be a send no caller made (#3157). No record, as
    /// for [`Self::owner_need`].
    pub(super) async fn again<T: TransportPort + 'static>(&self, network: &NetworkLayer<T>) {
        let needed = || self.slot.asked() && self.slot.get().is_none();
        if !self.may_ask() || !needed() {
            return;
        }
        let Some(_one) = self.sending.try_lock() else {
            return;
        };
        if needed() {
            let _logged = self.ask(network).await;
        }
    }

    /// Ask this network's number with a local broadcast
    /// What-Is-Network-Number, which carries no DNET and is never routed
    /// (Clause 6.4.19), noted in the layer's slot so its answers count and
    /// the next need doesn't ask again. A send that fails is logged here and
    /// left for the next need.
    async fn ask<T: TransportPort + 'static>(
        &self,
        network: &NetworkLayer<T>,
    ) -> Result<(), Error> {
        let ask =
            network.send_network_message(NetworkMessageType::WHAT_IS_NETWORK_NUMBER, &[], None);
        let sent = self.slot.asking(ask).await;
        if let Err(error) = &sent {
            debug!(%error, "What-Is-Network-Number broadcast failed");
        }
        sent
    }
}

/// The discovery table, and beside it in the same allocation the asking
/// that storing a routed row can call for. The client and its dispatch
/// task hold this one `Arc` where they held the table's alone, so neither
/// grows a field on the request path, and the table sits first, where it
/// always sat; a request's lookups reach it unchanged (#2572).
#[repr(C)]
#[derive(Debug)]
pub(super) struct Discovery {
    pub(super) table: SyncMutex<DeviceTable>,
    pub(super) asking: Asking,
    /// Peers sent a segmented request's whole first window at once (#2742),
    /// after the table and the asking, so neither moves. Only a segmented
    /// request proposing a window above one touches it.
    pub(super) whole_first_window: SyncMutex<Option<Box<super::first_window::WholeFirstWindow>>>,
    /// Wakes the purge task when the dispatch task has held a routed I-Am
    /// that came through another station than its row's router, so the
    /// task checks the path (#2823).
    pub(super) route_cue: Notify,
    /// I-Ams heard with a Max APDU Length Accepted below 50 octets
    /// ([`BACnetClient::below_minimum_max_apdu_i_ams`], #3159). The I-Am
    /// counters come last, so nothing before them moves.
    pub(super) below_minimum_i_ams: std::sync::atomic::AtomicU64,
    /// I-Ams the table had no room for
    /// ([`BACnetClient::device_table_drops`], #3253).
    pub(super) no_room_i_ams: std::sync::atomic::AtomicU64,
}

impl Discovery {
    /// `asks`: whether the client asks for the number by itself. `slot`:
    /// the number slot of the layer the client sends on.
    pub(super) fn new(asks: bool, seated: bool, slot: LocalNetworkNumber) -> Self {
        Self {
            table: SyncMutex::new(DeviceTable::new()),
            asking: Asking {
                seated,
                ..Asking::new(asks, slot)
            },
            whole_first_window: SyncMutex::new(None),
            route_cue: Notify::new(),
            below_minimum_i_ams: std::sync::atomic::AtomicU64::new(0),
            no_room_i_ams: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

impl std::ops::Deref for Discovery {
    type Target = SyncMutex<DeviceTable>;

    fn deref(&self) -> &Self::Target {
        &self.table
    }
}

/// What the owner keeps beside the layer: the discovery table its learning
/// folds and the asking it shares with the client, the table's
/// subscribers, the link's returns, when the transport reports them, how
/// long the answers to a question and the router check's count, and what
/// the router check before a change of number needs: the client's network
/// reports and the count of the controls its layer's queue turned away
/// (`None` on a seat, whose node runs the check) (#2826). Last, who gives
/// the client its number (#3157).
pub(super) struct Owner {
    pub(super) discovery: Arc<Discovery>,
    pub(super) device_tx: broadcast::Sender<DeviceEvent>,
    pub(super) collision_tx: broadcast::Sender<DeviceCollisionEvent>,
    pub(super) link_returns: Option<watch::Receiver<u64>>,
    pub(super) waits: NumberWaits,
    pub(super) reports: broadcast::Sender<ReceivedNetworkReport>,
    pub(super) control_drops: Option<QueueAdmissionCounters>,
    pub(super) source: NetworkNumberSource,
}

/// Wait for the link to come back; forever once the transport has no more
/// returns to report, or never had any.
pub(super) async fn link_returned(returns: &mut Option<watch::Receiver<u64>>) {
    let back = match returns.as_mut() {
        Some(returns) => returns.changed().await.is_ok(),
        None => false,
    };
    if !back {
        *returns = None;
        std::future::pending::<()>().await;
    }
}

/// The standalone client's number, where the shared owner keeps it, and
/// what follows a change of it: the discovery table it folds, the table's
/// subscribers, and the throttled log.
struct Folding<'a> {
    state: NetworkNumber,
    slot: &'a LocalNetworkNumber,
    table: &'a SyncMutex<DeviceTable>,
    notices: TableNotices<'a>,
    /// A changed number: the table follows each change, the log once an
    /// interval.
    changes: WarnThrottle,
    /// Announcements that contradict a given number: each is passed over,
    /// and the log says so once an interval.
    conflicts: WarnThrottle,
}

impl NumberStore for Folding<'_> {
    /// Apply an announcement by Clause 6.4.20's precedence. A number that
    /// changes is published and folds the discovery table, in one locked
    /// call (#2572). A given number stays, and another one announced as
    /// configured is a warning, since a wrong number puts a whole network
    /// out of reach, at most once an interval: any station can send a
    /// stream of them (#3157).
    async fn apply(&mut self, announcement: Option<(u16, u8)>) -> Option<NetworkNumber> {
        let Some((number, flag)) = announcement else {
            return Some(self.state);
        };
        let before = self.state.snapshot().0;
        let observed = self.state.observe(number, flag);
        if observed == Observation::ConfiguredConflict {
            if let Some(occurrences) = self.conflicts.note() {
                warn!(
                    occurrences,
                    given = before,
                    announced = number,
                    "the link announces another network number than the one this client was \
                     given, which it keeps"
                );
            }
            return Some(self.state);
        }
        let after = self.state.snapshot().0;
        if after == before {
            return Some(self.state);
        }
        if before != 0 {
            warn_throttled!(
                self.changes,
                previous = before,
                number = after,
                "this network's number changed; rows made local under the previous number \
                 are dropped"
            );
        }
        device_events::learned_number(self.table, self.slot, self.state, self.notices);
        Some(self.state)
    }
}

pub(super) fn spawn<T: TransportPort + 'static>(
    network: &Arc<NetworkLayer<T>>,
    owner: Owner,
) -> (mpsc::Sender<Received>, JoinHandle<()>) {
    let (tx, mut rx) = mpsc::channel(CAPACITY);
    let network = Arc::clone(network);
    let task = tokio::spawn(async move {
        let Owner {
            discovery,
            device_tx,
            collision_tx,
            mut link_returns,
            waits,
            reports,
            control_drops,
            source,
        } = owner;
        let asking = &discovery.asking;
        let slot = network.local_network_number();
        let store = Folding {
            // A given number is in the slot already; the state here also
            // holds that it was configured.
            state: source.held(),
            slot,
            table: &discovery.table,
            notices: (&device_tx, &collision_tx),
            changes: WarnThrottle::default(),
            conflicts: WarnThrottle::default(),
        };
        // The one learning rule (#2839), with the router check's answers
        // taken from the client's own network reports.
        let mut numbers = NumberOwner::new(
            store,
            slot.clone(),
            waits,
            RouterReports::sharing(reports, control_drops),
        )
        .asking_on_announcements(source.asks_by_itself());
        loop {
            // No branch holds a lock, and each arm finishes its work, the
            // send included, before the next turn polls any of them.
            let turn = tokio::select! {
                turn = numbers.next(&mut rx) => match turn {
                    Some(turn) => turn,
                    None => break,
                },
                () = asking.wanted.notified() => {
                    asking.owner_need(&network).await;
                    continue;
                }
                () = link_returned(&mut link_returns) => {
                    asking.again(&network).await;
                    continue;
                }
            };
            // The answer to a question, when one goes now. A send that
            // fails is logged: the asker asks again.
            if let Some(npdu) = numbers.take(turn, &network).await
                && let Err(error) = network.transport().send_broadcast(&npdu).await
            {
                debug!(%error, "Network-Number-Is broadcast failed");
            }
        }
    });
    (tx, task)
}
