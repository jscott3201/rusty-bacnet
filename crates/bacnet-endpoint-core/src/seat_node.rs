//! What a seat carries of its node beyond the link: the holds that let the
//! endpoint's stop wait for a role's tasks, the notice of the node's network
//! number, the node's DeviceCommunicationControl state and its device
//! settings (#2617). The roles reach these through
//! [`crate::host`]; the [seat module](super) documents how they are used.

use std::any::Any;
use std::sync::{Arc, Mutex, Weak};

use bacnet_types::sync::MutexExt;
use tokio::sync::{Notify, mpsc};

use super::Role;

/// Held by each task that keeps a seat's network layer, and dropped with
/// it, so the endpoint's stop can wait for those tasks before it stops the
/// layer. Keep it in a field after the layer's `Arc`: fields drop in order,
/// so the layer has been let go when the hold is seen to drop.
#[derive(Clone, Debug)]
pub struct SeatHold(#[allow(dead_code)] mpsc::Sender<()>);

/// What the endpoint knows of the role on a seat.
#[derive(Default)]
pub(crate) struct SeatedRole {
    /// The role's tasks, aborted when the endpoint stops.
    pub(super) tasks: Vec<tokio::task::AbortHandle>,
    /// Dead once the role itself is dropped.
    pub(super) alive: Option<Weak<dyn Any + Send + Sync>>,
    /// Why the endpoint closed the seat, set as it closes (#3160).
    pub(super) ended: Option<SeatEnd>,
}

/// Why an endpoint closed its seats (#3160), which a role reads once its
/// queues have ended ([`SeatHolds::ended`]): whether the endpoint's owner
/// asked for the end, or the link's receive side ended by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SeatEnd {
    /// The endpoint was stopped or dropped.
    Stopped,
    /// The link's receive queue closed because the link's owner asked for
    /// it: the link was stopped or aborted under the endpoint, or what it
    /// is a share of (a router, for its application port) was stopped or
    /// dropped. The link says so through
    /// [`TransportPort::closed_on_purpose`](bacnet_transport::port::TransportPort::closed_on_purpose).
    LinkStopped,
    /// The link's receive queue closed while nobody asked for it: the
    /// transport's receive task ended, after an error or a panic. The
    /// endpoint then stops the link.
    LinkClosed,
    /// The node's own dispatch went away while nobody asked for it: the
    /// queue ingress hands it policy outcomes closed.
    NodeEnded,
}

/// A seat's line back to its endpoint: the [`SeatHold`]s of the role's
/// tasks, the tasks themselves, and whether the role still lives. It is
/// not a hold itself, so a seat nobody started a role on doesn't keep the
/// endpoint's stop waiting.
#[derive(Clone)]
pub struct SeatHolds {
    pub(super) holds: mpsc::WeakSender<()>,
    pub(super) role: Arc<Mutex<SeatedRole>>,
}

impl SeatHolds {
    fn role(&self) -> std::sync::MutexGuard<'_, SeatedRole> {
        self.role.locked()
    }

    /// A hold for one task, or `None` once the endpoint is stopping.
    pub fn hold(&self) -> Option<SeatHold> {
        self.holds.upgrade().map(SeatHold)
    }

    /// Have the endpoint's stop abort `task`, which keeps the layer: the
    /// stop then never waits on that task's own progress.
    pub fn abort_on_stop(&self, task: tokio::task::AbortHandle) {
        self.role().tasks.push(task);
    }

    /// The role lives while `role` can be upgraded. Once it can't, the
    /// endpoint takes another role on this seat at once, without waiting
    /// for the dropped one's tasks to finish ending.
    pub fn alive_while(&self, role: Weak<dyn Any + Send + Sync>) {
        self.role().alive = Some(role);
    }

    /// Why the endpoint closed this seat, once it has: set before the
    /// seat's queues close and its tasks are aborted, so a role whose
    /// queues have ended finds it here (#3160). `None` while the seat is
    /// open, and for a seat the endpoint let go of with its role.
    pub fn ended(&self) -> Option<SeatEnd> {
        self.role().ended
    }
}

/// Tells a seated role that the node's Number owner may have changed the
/// layer's local network number. A seated role runs no Number owner of its
/// own: the client folds its discovery table when this fires, and a server
/// with target Audit routes its recipient again. Each seat waits on a
/// notice of its own, so one publication reaches both.
#[derive(Clone, Debug, Default)]
pub struct SeatNumber {
    seats: Arc<[Notify; 2]>,
    /// Which seat's notice [`Self::changed`] waits on.
    seat: usize,
}

impl SeatNumber {
    /// This one's handle for `role`'s seat.
    pub(crate) fn for_seat(&self, role: Role) -> Self {
        Self {
            seats: Arc::clone(&self.seats),
            seat: role as usize,
        }
    }

    /// The node's Number owner published the number.
    pub fn published(&self) {
        for seat in self.seats.iter() {
            seat.notify_one();
        }
    }

    /// Wait for the next publication. One made while nothing waited is kept.
    pub async fn changed(&self) {
        self.seats[self.seat].notified().await;
    }
}

/// A seated client's part in the node's DeviceCommunicationControl
/// (Clause 16.1): told when the node's server restricts initiation, and
/// when it enables it again.
pub trait InitiationGate: Send + Sync {
    /// Initiation is now restricted (`true`) or enabled again (`false`).
    fn restrict(&self, restricted: bool);
}

#[derive(Default)]
struct NodeDccState {
    restricted: bool,
    /// The server seat whose state this is (see [`ServerDcc`]); 0 for none.
    owner: u64,
    last_owner: u64,
    gates: Vec<Weak<dyn InitiationGate>>,
    /// Clients started outside the node's state, by their operator's
    /// choice: warned about, never restricted.
    exempt: Vec<Weak<dyn Any + Send + Sync>>,
}

impl NodeDccState {
    fn prune(&mut self) {
        self.gates.retain(|gate| gate.strong_count() > 0);
        self.exempt.retain(|client| client.strong_count() > 0);
    }

    fn warn_exempt(&self) {
        if self.restricted && !self.exempt.is_empty() {
            tracing::warn!(
                exempt_clients = self.exempt.len(),
                "DeviceCommunicationControl disabled initiation on this node, but a client \
                 started outside the node's DeviceCommunicationControl keeps initiating \
                 (an operator override of Clause 16.1)"
            );
        }
    }

    fn apply(&mut self, restricted: bool) {
        self.prune();
        if self.restricted == restricted {
            return;
        }
        self.restricted = restricted;
        for gate in self.gates.iter().filter_map(Weak::upgrade) {
            gate.restrict(restricted);
        }
        self.warn_exempt();
    }
}

/// The node's DeviceCommunicationControl state (Clause 16.1), which its
/// seated server sets and every seated client follows: the standard binds
/// the device, and the node is one device. Changes are applied to each
/// client under one lock, before the server answers the request that made
/// them.
#[derive(Clone, Default)]
pub struct NodeDcc(Arc<Mutex<NodeDccState>>);

impl std::fmt::Debug for NodeDcc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeDcc")
            .field("restricted", &self.is_restricted())
            .finish_non_exhaustive()
    }
}

impl NodeDcc {
    fn state(&self) -> std::sync::MutexGuard<'_, NodeDccState> {
        self.0.locked()
    }

    /// Whether the node's server has restricted initiation now.
    pub fn is_restricted(&self) -> bool {
        self.state().restricted
    }

    /// Have `gate` follow the node's state from now on, starting from the
    /// state in force. It is let go once it can't be upgraded.
    pub fn follow(&self, gate: Weak<dyn InitiationGate>) {
        let mut state = self.state();
        state.prune();
        if state.restricted
            && let Some(gate) = gate.upgrade()
        {
            gate.restrict(true);
        }
        state.gates.push(gate);
    }

    /// A client that its operator started outside the node's state, alive
    /// while `client` can be upgraded: it is never restricted, and a
    /// warning is logged when DeviceCommunicationControl takes effect while
    /// it is attached, or when it attaches while it is in effect.
    pub fn exempt(&self, client: Weak<dyn Any + Send + Sync>) {
        let mut state = self.state();
        state.prune();
        state.exempt.push(client);
        state.warn_exempt();
    }

    /// The handle a newly seated server sets the state through. The state
    /// is the newest server's: one that was seated before can no longer
    /// change it.
    pub(super) fn claim(&self) -> ServerDcc {
        let mut state = self.state();
        state.last_owner += 1;
        state.owner = state.last_owner;
        let owner = state.owner;
        state.apply(false);
        ServerDcc {
            node: self.clone(),
            owner,
        }
    }
}

/// A seated server's hold on its node's DeviceCommunicationControl state.
/// Released when it drops, or by [`Self::release`]: the node then enables
/// initiation again, as a restarted device would.
pub struct ServerDcc {
    node: NodeDcc,
    owner: u64,
}

impl std::fmt::Debug for ServerDcc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerDcc").finish_non_exhaustive()
    }
}

impl ServerDcc {
    /// The server restricted initiation (`true`) or enabled it (`false`).
    /// Does nothing once another server holds the node's state.
    pub fn set(&self, restricted: bool) {
        let mut state = self.node.state();
        if state.owner == self.owner {
            state.apply(restricted);
        }
    }

    /// The server is going: the node enables initiation again, unless
    /// another server holds its state by now.
    pub fn release(&self) {
        let mut state = self.node.state();
        if state.owner == self.owner {
            state.apply(false);
            state.owner = 0;
        }
    }
}

impl Drop for ServerDcc {
    fn drop(&mut self) {
        self.release();
    }
}

/// The node's own device settings, which a full server on its seat follows
/// so that the Device it serves states what the whole node does (#2617):
/// whether the node has a client role, the largest APDU that role accepts,
/// and the one APDU timeout and retry count both roles use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeDevice {
    /// The node has a client role, whose executed services the Device
    /// lists beside the server's.
    pub client: bool,
    /// The largest APDU the node's client role accepts.
    pub client_max_apdu_length: u16,
    /// The node's APDU_Timeout.
    pub apdu_timeout: core::time::Duration,
    /// The node's Number_Of_APDU_Retries.
    pub apdu_retries: u8,
}

impl NodeDevice {
    /// The APDU timeout in the milliseconds a Device states it in. The
    /// node's settings keep it within 32 bits of whole milliseconds.
    pub fn apdu_timeout_ms(&self) -> u64 {
        u64::try_from(self.apdu_timeout.as_millis()).unwrap_or(u64::MAX)
    }
}
