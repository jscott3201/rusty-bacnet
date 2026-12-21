//! The seats: what a full client and a full server are handed to run on an
//! endpoint's link beside the endpoint's own roles (#2617).
//!
//! An endpoint owns one transport, one [`NetworkLayer`] and one
//! [`OutboundTransactionCoordinator`]. A [`ClientSeat`] or a [`ServerSeat`]
//! shares the last two with a role that would otherwise make its own, and
//! gives it the APDUs (and, to the client, the network controls) that are
//! its to take. Nothing is encoded again and no invoke ID is translated:
//! each role sends on the shared layer itself, and leases its invoke IDs
//! from the shared coordinator, so they are unique across the node. Both
//! seats of one endpoint share one coordinator.
//!
//! # Who receives what
//!
//! Endpoint ingress decides from an APDU's first octets, after its own
//! validity checks. The server seat, while it is attached, takes the place
//! of the endpoint's own request queue: what that queue would take goes to
//! the full server instead, and goes back to that queue, where the endpoint
//! counts and drops it, only once the full server is gone.
//!
//! - an Unconfirmed-Request goes to the server role (the server seat, or
//!   the endpoint's request queue), and a copy with no reply authority to
//!   the client seat;
//! - a Confirmed-Request goes to the server role. A ConfirmedCOVNotification
//!   or ConfirmedCOVNotificationMultiple goes to the client seat instead,
//!   with its reply authority. With no client seat attached, or one whose
//!   client is gone, it goes to the server role like any other request: a
//!   server whose Device lists the client's services acknowledges it in
//!   the client's place and counts it
//!   ([`ServerSeatCounters::unclaimed_cov_notifications`], #3029). A
//!   ConfirmedEventNotification goes to the server role, and a copy with no
//!   reply authority to the client seat. One that comes in segments goes to
//!   the server alone, segment by segment: once the server has reassembled
//!   it, it hands the client the whole request ([`ClientCopies`], #2743), a
//!   copy as ingress makes of one that comes whole. On an endpoint with no
//!   server role every Confirmed-Request goes to the client seat;
//! - an answer (Simple-ACK, Complex-ACK and its segments, Error, Reject, and
//!   an Abort or Segment-ACK sent by the answering side) goes to the seat of
//!   the role [`OutboundTransactionCoordinator::holder_of_source`] names for
//!   its source and invoke ID: the client seat for a full client's lease,
//!   the server seat for a server's (any [`LeaseOwner::Notification`]
//!   lease, so the node must leave the server seat the only role that makes
//!   them). A segmented Complex-ACK, or a Segment-ACK sent by the answering
//!   side, that no lease holds goes to the client seat when one is attached:
//!   the client in its idle state aborts either (Clause 5.4.4.1). Any other
//!   goes to the endpoint's answer queue, where an answer no lease claims is
//!   counted and dropped;
//! - an Abort or Segment-ACK sent by a requester is about a request the
//!   node serves: it goes to the server seat, or to the endpoint's answer
//!   queue when there is none. The client seat also gets a copy of such an
//!   Abort, with no reply authority: the client may be reassembling the
//!   segmented notification it ends (#2646);
//! - every network control goes to the client seat, beside the endpoint's
//!   own Number owner. The server seat gets none: the node's one Number
//!   owner answers for the network number.
//!
//! [`LeaseOwner::Notification`]: crate::coordinator::LeaseOwner::Notification
//! [`ClientCopies`]: crate::host::ClientCopies
//! [`NodeDcc`]: crate::host::NodeDcc
//! [`InitiationGate`]: crate::host::InitiationGate
//! [`NodeDevice`]: crate::host::NodeDevice
//! [`SeatHolds::abort_on_stop`]: crate::host::SeatHolds::abort_on_stop
//! [`SeatHold`]: crate::host::SeatHold
//!
//! Ingress never waits for a seat. An APDU or control that finds a seat's
//! queue full is dropped and counted ([`ClientSeatCounters`],
//! [`ServerSeatCounters`]), so a role that stops reading holds nothing else
//! up, the other role included.
//!
//! Each seat's queue has three tiers (#2635), so what the role can best
//! spare finds it full first:
//!
//! - Unconfirmed-Requests (I-Ams, Who-Is, notifications), and on the client
//!   seat the segmented answers no lease holds and the copies of a
//!   requester's Abort, may fill it only down to half of it;
//! - Confirmed-Requests may fill it down to its last quarter, the reserve
//!   each endpoint queue keeps;
//! - answers to the role's own requests, and a requester's Abort or
//!   Segment-ACK, may fill all of it.
//!
//! A burst of I-Ams from the node's own discovery then shuts out neither
//! role's confirmed requests nor its answers. Each tier keeps a slot of its
//! own where the capacity allows: one slot for all at a capacity of 1;
//! unconfirmed one and answers one at 2; one each at 3; 2, 1 and 1 at 4;
//! and at the client seat's 256, 128, 64 and 64.
//!
//! The server seat's queue is as deep as the endpoint's request queue,
//! whose place it takes (the endpoint's queue capacity), and its tiers
//! scale with it. At a capacity of 2 its confirmed requests share the
//! answers' slot instead, so a confirmed request behind an unconfirmed one
//! still finds room, as it does in the request queue (#2635).
//!
//! # One device
//!
//! The node is one device, so what DeviceCommunicationControl does binds
//! both roles (Clause 16.1): the seated server sets the node's state
//! ([`NodeDcc`]) as it accepts a request, its duration runs out, or a
//! restart enables it again, and every seated client follows it
//! ([`InitiationGate`]), unless its operator started it outside it. The
//! server's seat also carries the node's own device settings
//! ([`NodeDevice`]), so the Device it serves states what the node does.
//!
//! # Lifetime
//!
//! The endpoint stops the link. Its stop closes the seats' queues and aborts
//! the tasks a role names when it starts ([`SeatHolds::abort_on_stop`]),
//! then waits for each task's [`SeatHold`] before it stops the layer, so
//! none of them is still at work: a task in the middle of a turn can't hold
//! the stop up. A role that is still alive keeps its own reference to the
//! layer, and the layer stops all the same, through that shared reference
//! (#2617): the role's later sends fail with the transport's stopped error,
//! and its drop changes nothing. A full server names no task and takes no
//! hold: it has a graceful stop of its own, best run before the endpoint's.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use bacnet_network::layer::{NetworkLayer, ReceivedApdu, ReceivedNetworkControl};
use bacnet_transport::port::TransportPort;
use bacnet_types::error::Error;
use bacnet_types::sync::MutexExt;
use tokio::sync::mpsc;

use crate::coordinator::OutboundTransactionCoordinator;

#[path = "seat_copies.rs"]
pub(crate) mod copies;
pub use copies::MAX_REASSEMBLED_COPY_OCTETS;
pub(crate) use copies::{ClientCopies, CopyBudget, ReservedCopy};

#[path = "seat_node.rs"]
pub(crate) mod node;
pub(crate) use node::{NodeDcc, SeatEnd, SeatHolds, SeatNumber, SeatedRole};

/// APDUs a client seat queues by default before ingress drops for it. A
/// Who-Is can bring hundreds of I-Ams at once, and the seat's queue is the
/// only buffer between the endpoint's ingress and the client.
pub const CLIENT_SEAT_QUEUE: usize = 256;

/// Network controls a client seat queues before ingress drops for it.
pub const CLIENT_SEAT_CONTROL_QUEUE: usize = 64;

/// The other roles attached to the node a seat is on. Fixed when the seat
/// is made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SeatRoles {
    /// A server role answers for the device. The client then answers only
    /// what is its own (a confirmed COV notification, of either form): it
    /// rejects no
    /// Confirmed-Request and acknowledges no ConfirmedEventNotification.
    pub server: bool,
}

impl SeatRoles {
    /// The roles beside a client seat: whether a server role is attached.
    pub fn new(server: bool) -> Self {
        Self { server }
    }
}

/// What a full client is handed in place of a transport: see the
/// [module docs](self). Its parts are for the client that runs on it, which
/// takes them through [`SeatParts`](crate::host::SeatParts).
pub struct ClientSeat<T: TransportPort>(pub(crate) crate::host::ClientSeatParts<T>);

impl<T: TransportPort> std::fmt::Debug for ClientSeat<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientSeat")
            .field("roles", &self.0.roles)
            .finish_non_exhaustive()
    }
}

/// What a full server is handed in place of a transport: see the
/// [module docs](self). Its parts are for the server that runs on it, which
/// takes them through [`SeatParts`](crate::host::SeatParts).
pub struct ServerSeat<T: TransportPort>(pub(crate) crate::host::ServerSeatParts<T>);

impl<T: TransportPort> std::fmt::Debug for ServerSeat<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerSeat").finish_non_exhaustive()
    }
}

/// What ingress did for the client seat since the endpoint started. Each
/// count saturates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClientSeatCounters {
    /// APDUs handed to the seat.
    pub apdus: u64,
    /// APDUs the seat refused: those its full queue had no room for, and
    /// those its tiers held back for what the client can spare less (see
    /// the [module docs](self)). On an endpoint with no server role, a
    /// Confirmed-Request the seat refuses is counted here, not in the
    /// endpoint's own counts.
    pub full_drops: u64,
    /// Network controls dropped because the seat's control queue was full.
    pub control_full_drops: u64,
}

/// What ingress did for the server seat since the endpoint started, and
/// the COV notifications the server answered in a client's place. Each
/// count saturates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServerSeatCounters {
    /// APDUs handed to the seat. Counted as the seat's queue takes them:
    /// what a server finds still queued when it stops, or takes after it
    /// began stopping, it drops unanswered, and that is counted here, not
    /// in [`Self::full_drops`].
    pub apdus: u64,
    /// APDUs the seat refused: those its full queue had no room for, and
    /// those its tiers held back for what the server can spare less (see
    /// the [module docs](self)). A Confirmed-Request counted here got no
    /// answer: its requester's retry is its recovery. The endpoint's own
    /// counts never count what the server seat refused.
    pub full_drops: u64,
    /// ConfirmedCOVNotification and ConfirmedCOVNotificationMultiple
    /// requests that came while no client was attached, which the server
    /// acknowledged with a Simple-ACK, as a client's default policy does,
    /// and dropped (#3029). Only a server whose Device lists the client's
    /// services (a node with a client role) does this; one with no client
    /// role rejects them as services it doesn't execute. One that doesn't
    /// decode draws the Reject a client gives it and is not counted here.
    /// Also counted in [`Self::apdus`], as the seat took each. A segmented
    /// one counts once here, once the server has it whole, and once per
    /// segment in [`Self::apdus`].
    pub unclaimed_cov_notifications: u64,
}

/// Which of the endpoint's two seats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Client = 0,
    Server = 1,
}

impl Role {
    /// The refusal of a seat queue with no room, a static label for each
    /// role (#1833).
    fn no_room(self) -> &'static str {
        match self {
            Self::Client => "client seat queue capacity must be greater than zero",
            Self::Server => "server seat queue capacity must be greater than zero",
        }
    }

    /// The refusal of a second full role of this kind, which one at a time
    /// holds (#1833).
    fn taken(self) -> &'static str {
        match self {
            Self::Client => "the endpoint already has a full client: drop it before making another",
            Self::Server => "the endpoint already has a full server: drop it before making another",
        }
    }
}

/// The senders of one attached seat.
pub(crate) struct Attached {
    pub(crate) apdus: mpsc::Sender<ReceivedApdu>,
    /// The client's copy of each network control; the server seat has none.
    controls: Option<mpsc::Sender<ReceivedNetworkControl>>,
    pub(crate) coordinator: Arc<OutboundTransactionCoordinator>,
    pub(crate) roles: SeatRoles,
    role: Role,
    seated: Arc<Mutex<SeatedRole>>,
}

impl Attached {
    fn seated(&self) -> std::sync::MutexGuard<'_, SeatedRole> {
        self.seated.locked()
    }

    /// Whether the seat still has, or may still get, a role: its queue is
    /// open, and the role that started on it has not been dropped.
    fn occupied(&self) -> bool {
        let dropped = self
            .seated()
            .alive
            .as_ref()
            .is_some_and(|alive| alive.strong_count() == 0);
        !self.apdus.is_closed() && !dropped
    }
}

struct State {
    /// By [`Role`].
    seats: [Option<Attached>; 2],
    /// Mints each seat's [`SeatHold`](crate::host::SeatHold); gone once the endpoint is stopping.
    holds: Option<mpsc::Sender<()>>,
}

/// One seat's counts.
#[derive(Default)]
struct Counts {
    apdus: AtomicU64,
    full_drops: AtomicU64,
}

/// The endpoint's places for a client seat and a server seat, shared by its
/// owner, which attaches seats, and its ingress task, which routes to those
/// attached.
pub(crate) struct SeatSlot {
    state: Mutex<State>,
    /// Whether any seat is attached, so an endpoint with none takes no lock
    /// for an APDU or a control. A seat counts from the next APDU after it
    /// attaches.
    attached: AtomicBool,
    number: SeatNumber,
    dcc: NodeDcc,
    /// By [`Role`].
    counts: [Counts; 2],
    control_full_drops: AtomicU64,
    /// The COV notifications the server acknowledged while no client was
    /// attached ([`ServerSeatCounters::unclaimed_cov_notifications`]).
    unclaimed_cov_notifications: AtomicU64,
    /// The link's router announcements, shared with a server seat (#2831).
    router_reports: bacnet_network::router_learning::RouterReports,
    /// The octets of the reassembled requests' copies the client seat holds
    /// (see [`ClientCopies`]).
    reassembled_octets: Arc<AtomicUsize>,
}

/// The free slots of a seat of `capacity` that Unconfirmed-Requests leave:
/// twice the [`reserve`](crate::endpoint_ingress::reserve), so they fill at
/// most half of a seat of 8 or more, but never all of it, so they keep a
/// slot too.
pub(crate) fn copy_floor(capacity: usize) -> usize {
    (2 * crate::endpoint_ingress::reserve(capacity)).min(capacity.saturating_sub(1))
}

fn add(counter: &AtomicU64) {
    let _ = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
        count.checked_add(1)
    });
}

/// The parts of one seat [`SeatSlot::attach`] made.
struct Made {
    apdus: mpsc::Receiver<ReceivedApdu>,
    controls: Option<mpsc::Receiver<ReceivedNetworkControl>>,
    holds: SeatHolds,
}

impl SeatSlot {
    /// An empty slot, and the receiver that ends when every hold is gone.
    pub(crate) fn new(
        router_reports: bacnet_network::router_learning::RouterReports,
    ) -> (Arc<Self>, mpsc::Receiver<()>) {
        let (holds, held) = mpsc::channel(1);
        let slot = Arc::new(Self {
            state: Mutex::new(State {
                seats: [None, None],
                holds: Some(holds),
            }),
            attached: AtomicBool::new(false),
            number: SeatNumber::default(),
            dcc: NodeDcc::default(),
            counts: Default::default(),
            control_full_drops: AtomicU64::new(0),
            unclaimed_cov_notifications: AtomicU64::new(0),
            router_reports,
            reassembled_octets: Arc::default(),
        });
        (slot, held)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.locked()
    }

    pub(crate) fn number(&self) -> &SeatNumber {
        &self.number
    }

    pub(crate) fn dcc(&self) -> &NodeDcc {
        &self.dcc
    }

    pub(crate) fn counters(&self) -> ClientSeatCounters {
        let counts = &self.counts[Role::Client as usize];
        ClientSeatCounters {
            apdus: counts.apdus.load(Ordering::Relaxed),
            full_drops: counts.full_drops.load(Ordering::Relaxed),
            control_full_drops: self.control_full_drops.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn server_counters(&self) -> ServerSeatCounters {
        let counts = &self.counts[Role::Server as usize];
        ServerSeatCounters {
            apdus: counts.apdus.load(Ordering::Relaxed),
            full_drops: counts.full_drops.load(Ordering::Relaxed),
            unclaimed_cov_notifications: self.unclaimed_cov_notifications.load(Ordering::Relaxed),
        }
    }

    /// Make the client's seat on `network`. One client at a time: a second
    /// seat is refused until the first one's client has dropped its queues.
    pub(crate) fn attach<T: TransportPort>(
        &self,
        network: Arc<NetworkLayer<T>>,
        coordinator: Arc<OutboundTransactionCoordinator>,
        roles: SeatRoles,
        capacity: usize,
    ) -> Result<ClientSeat<T>, Error> {
        let made = self.make(Role::Client, &coordinator, roles, capacity)?;
        Ok(ClientSeat(crate::host::ClientSeatParts {
            network,
            coordinator,
            apdus: made.apdus,
            controls: made.controls.expect("a client seat's controls"),
            roles,
            number: self.number.for_seat(Role::Client),
            holds: made.holds,
            dcc: self.dcc.clone(),
        }))
    }

    /// Make the server's seat on `network`. One server at a time, as for
    /// the client.
    pub(crate) fn attach_server<T: TransportPort>(
        self: &Arc<Self>,
        network: Arc<NetworkLayer<T>>,
        coordinator: Arc<OutboundTransactionCoordinator>,
        capacity: usize,
    ) -> Result<ServerSeat<T>, Error> {
        let made = self.make(Role::Server, &coordinator, SeatRoles::default(), capacity)?;
        Ok(ServerSeat(crate::host::ServerSeatParts {
            network,
            coordinator,
            apdus: made.apdus,
            holds: made.holds,
            number: self.number.for_seat(Role::Server),
            dcc: self.dcc.claim(),
            node: None,
            client_copies: ClientCopies(Arc::downgrade(self)),
            router_reports: self.router_reports.clone(),
        }))
    }

    fn make(
        &self,
        role: Role,
        coordinator: &Arc<OutboundTransactionCoordinator>,
        roles: SeatRoles,
        capacity: usize,
    ) -> Result<Made, Error> {
        if capacity == 0 {
            return Err(Error::invalid_config(role.no_room()));
        }
        let mut state = self.state();
        let Some(holds) = state.holds.as_ref().map(mpsc::Sender::downgrade) else {
            return Err(crate::endpoint_ingress::shutdown_error());
        };
        if state.seats[role as usize]
            .as_ref()
            .is_some_and(Attached::occupied)
        {
            return Err(Error::limit_reached(role.taken()));
        }
        // Answers go to a seat by the lease its coordinator names, so every
        // role on one node leases from the same pool.
        let other = &state.seats[1 - role as usize];
        if other
            .as_ref()
            .is_some_and(|other| other.occupied() && !Arc::ptr_eq(&other.coordinator, coordinator))
        {
            return Err(Error::invalid_config(
                "every seat on one endpoint shares its pool of invoke IDs",
            ));
        }
        let (apdu_tx, apdus) = mpsc::channel(capacity);
        let (control_tx, controls) = match role {
            Role::Client => {
                let (tx, rx) = mpsc::channel(CLIENT_SEAT_CONTROL_QUEUE);
                (Some(tx), Some(rx))
            }
            Role::Server => (None, None),
        };
        let seated = Arc::new(Mutex::new(SeatedRole::default()));
        state.seats[role as usize] = Some(Attached {
            apdus: apdu_tx,
            controls: control_tx,
            coordinator: Arc::clone(coordinator),
            roles,
            role,
            seated: Arc::clone(&seated),
        });
        self.attached.store(true, Ordering::Relaxed);
        Ok(Made {
            apdus,
            controls,
            holds: SeatHolds {
                holds,
                role: seated,
            },
        })
    }

    /// Close the seats' queues, abort their roles' tasks and make no more
    /// seats: the endpoint is stopping, for the reason `end` gives, which
    /// each role finds on its seat as its queues end (#3160). Only the
    /// first close finds the seats attached, so its reason stands.
    pub(crate) fn close(&self, end: SeatEnd) {
        let mut state = self.state();
        self.attached.store(false, Ordering::Relaxed);
        for attached in state.seats.iter_mut().filter_map(Option::take) {
            // Recorded before the seat's queues close, as `attached` drops.
            let tasks = {
                let mut seated = attached.seated();
                seated.ended = Some(end);
                std::mem::take(&mut seated.tasks)
            };
            for task in tasks {
                task.abort();
            }
        }
        state.holds = None;
    }

    /// Run `route` with the attached client and server seats, if any seat
    /// is attached. A seat whose queue has closed (its role's reader is
    /// gone) is let go of first, so `route` doesn't see it; one whose role
    /// was dropped but whose queue is still open is still offered to, as
    /// its reader may yet drain it.
    pub(crate) fn with<R>(
        &self,
        route: impl FnOnce(Option<&Attached>, Option<&Attached>) -> R,
    ) -> Option<R> {
        if !self.attached.load(Ordering::Relaxed) {
            return None;
        }
        let mut state = self.state();
        for seat in &mut state.seats {
            if seat
                .as_ref()
                .is_some_and(|attached| attached.apdus.is_closed())
            {
                *seat = None;
            }
        }
        if state.seats.iter().all(Option::is_none) {
            self.attached.store(false, Ordering::Relaxed);
        }
        let [client, server] = &state.seats;
        Some(route(client.as_ref(), server.as_ref()))
    }

    /// Whether the seat takes `received`, or a copy of it, now: whether more
    /// than its tier's floor of free slots is left (see the
    /// [module docs](self)). One that isn't is dropped and counted here,
    /// before any copy is made. An answer is offered as it is.
    pub(crate) fn takes(&self, attached: &Attached, received: &ReceivedApdu) -> bool {
        self.has_room(attached, received.apdu.first().map(|first| first >> 4))
    }

    /// [`Self::takes`], for an APDU of `pdu_type`.
    #[inline]
    fn has_room(&self, attached: &Attached, pdu_type: Option<u8>) -> bool {
        let capacity = attached.apdus.max_capacity();
        let floor = match pdu_type {
            Some(1) => copy_floor(capacity),
            // Too small for three tiers: the server seat's confirmed
            // requests keep the request queue's rule (#2635) and may take
            // the last slot.
            Some(0) if attached.role == Role::Server && capacity < 3 => 0,
            Some(0) => crate::endpoint_ingress::reserve(capacity),
            _ => return true,
        };
        if attached.apdus.capacity() <= floor {
            add(&self.counts[attached.role as usize].full_drops);
            return false;
        }
        true
    }

    /// Whether the client seat takes an answer to nothing the node asked (see
    /// the [module docs](self)): only while more than a copy's floor of free
    /// slots is left, so such answers never take the room the client's own
    /// answers have. One that isn't is dropped and counted here.
    pub(crate) fn takes_stray(&self, attached: &Attached) -> bool {
        let floor = copy_floor(attached.apdus.max_capacity());
        if attached.apdus.capacity() <= floor {
            add(&self.counts[attached.role as usize].full_drops);
            return false;
        }
        true
    }

    /// Hand `received` to the seat without waiting. A full queue drops and
    /// counts it. It comes back only when the seat's role is gone.
    pub(crate) fn offer(
        &self,
        attached: &Attached,
        received: ReceivedApdu,
    ) -> Option<ReceivedApdu> {
        let counts = &self.counts[attached.role as usize];
        match attached.apdus.try_send(received) {
            Ok(()) => {
                add(&counts.apdus);
                None
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                add(&counts.full_drops);
                None
            }
            Err(mpsc::error::TrySendError::Closed(received)) => Some(received),
        }
    }

    /// Hand a copy of `control` to the client seat, if one is attached,
    /// without waiting.
    pub(crate) fn offer_control(&self, control: &ReceivedNetworkControl) {
        self.with(|client, _| {
            if let Some(controls) = client.and_then(|client| client.controls.as_ref())
                && let Err(mpsc::error::TrySendError::Full(_)) = controls.try_send(control.clone())
            {
                add(&self.control_full_drops);
            }
        });
    }
}
