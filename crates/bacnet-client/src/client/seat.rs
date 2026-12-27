//! Where the dispatch loop's APDUs and network controls come from: the
//! client's own network layer, or a seat on a node's (#2617).
//!
//! A standalone client makes and starts a network layer, and its dispatch
//! task reads that layer's receivers ([`Own`]). A client on a
//! [`ClientSeat`] shares a node's started layer and its invoke-ID
//! coordinator, and reads the queues the node fills with what is the
//! client's to take ([`Seated`]). The dispatch loop is generic over the
//! two, so the standalone client's loop is the code it was, and nothing a
//! seat needs sits in a struct a request touches.

use std::task::{Context, Poll};

use std::any::Any;
use std::sync::Weak;

use bacnet_endpoint_core::host::{
    ClientSeatParts, InitiationGate, NodeDcc, SeatHold, SeatHolds, SeatNumber, SeatParts as _,
};
use bacnet_endpoint_core::seat::ClientSeat;
use bacnet_network::layer::{ApduReceiver, ReceivedApdu, ReceivedNetworkControl};

use super::dispatch_turn::{Turn, TurnOrder};
use super::lifecycle::Controls;
use super::network_number::{self, Owner, Received};
use super::receive_end::{LoopEnding, ReceiveEnd, ReceiveEnding};
use super::*;
use bacnet_endpoint_core::host::SeatEnd;

/// One turn of the dispatch loop.
pub(super) type InboundTurn<C> = Turn<ReceivedApdu, ReceivedNetworkControl, C>;

/// The source of a client's inbound work, and what differs with it.
pub(super) trait Inbound<T: TransportPort + 'static>: Send + 'static {
    /// Whether the client runs on a seat, so a node owns the layer.
    const SEATED: bool;

    /// The started network layer the client sends on.
    fn network(&self) -> &Arc<NetworkLayer<T>>;

    /// Take the next piece of work, as [`TurnOrder::poll_turn`] orders it.
    fn poll_turn<C>(
        &mut self,
        order: &mut TurnOrder,
        cx: &mut Context<'_>,
        cleanups: impl FnOnce(&mut Context<'_>) -> Poll<Option<C>>,
    ) -> Poll<InboundTurn<C>>;

    /// Whether the client answers the confirmed requests it is sent: always,
    /// except on a seat beside a server role.
    fn answers_for_device(&self) -> bool;

    /// Start the task that takes the Number controls.
    fn spawn_number_owner(&self, owner: Owner) -> (mpsc::Sender<Received>, JoinHandle<()>);

    /// Take the client's transaction state and discovery state, which a
    /// seat closes when its queues end. Called once, before the dispatch
    /// task starts.
    fn bind(&mut self, tsm: &Arc<SyncMutex<Tsm>>, discovery: &Arc<network_number::Discovery>);

    /// The seat's line back to its node, when the client runs on one.
    fn seat(&self) -> Option<SeatHolds>;

    /// Take what records how the receive side ended, which a seat records
    /// as it is dropped, however the dispatch task ends, or hand it back
    /// for the dispatch loop to keep (#3160). Called once, before the
    /// dispatch task starts.
    fn ends_with(&mut self, ending: ReceiveEnding) -> LoopEnding;
}

/// A standalone client's own layer and its receivers.
pub(super) struct Own<T: TransportPort> {
    network: Arc<NetworkLayer<T>>,
    apdu_rx: ApduReceiver,
    controls: Controls,
}

impl<T: TransportPort + 'static> Own<T> {
    pub(super) fn new(
        network: Arc<NetworkLayer<T>>,
        apdu_rx: ApduReceiver,
        controls: mpsc::Receiver<ReceivedNetworkControl>,
    ) -> Self {
        let controls = Controls::new(controls, network.network_control_ingress_sequence());
        Self {
            network,
            apdu_rx,
            controls,
        }
    }
}

impl<T: TransportPort + 'static> Inbound<T> for Own<T> {
    const SEATED: bool = false;

    #[inline(always)]
    fn network(&self) -> &Arc<NetworkLayer<T>> {
        &self.network
    }

    #[inline(always)]
    fn poll_turn<C>(
        &mut self,
        order: &mut TurnOrder,
        cx: &mut Context<'_>,
        cleanups: impl FnOnce(&mut Context<'_>) -> Poll<Option<C>>,
    ) -> Poll<InboundTurn<C>> {
        let Self {
            network,
            apdu_rx,
            controls,
        } = self;
        order.poll_turn(
            cx,
            || controls.take(network.network_control_ingress_sequence()),
            |cx| apdu_rx.poll_recv(cx),
            cleanups,
        )
    }

    #[inline(always)]
    fn answers_for_device(&self) -> bool {
        true
    }

    #[inline(always)]
    fn spawn_number_owner(&self, owner: Owner) -> (mpsc::Sender<Received>, JoinHandle<()>) {
        network_number::spawn(&self.network, owner)
    }

    #[inline(always)]
    fn bind(&mut self, _: &Arc<SyncMutex<Tsm>>, _: &Arc<network_number::Discovery>) {}

    #[inline(always)]
    fn seat(&self) -> Option<SeatHolds> {
        None
    }

    /// Kept by the dispatch loop, which records the link's end as it ends
    /// (#3160).
    fn ends_with(&mut self, ending: ReceiveEnding) -> LoopEnding {
        LoopEnding::new(ending)
    }
}

/// A node's layer with the seat's hold on it. The layer is the first field,
/// so it is let go before the hold, and the node sees the hold drop only
/// once this reference is gone.
struct HeldNetwork<T: TransportPort> {
    network: Arc<NetworkLayer<T>>,
    _hold: SeatHold,
}

/// A seat's queues.
pub(super) struct Seated<T: TransportPort> {
    held: HeldNetwork<T>,
    apdus: mpsc::Receiver<ReceivedApdu>,
    controls: mpsc::Receiver<ReceivedNetworkControl>,
    /// A server role answers for the device.
    server: bool,
    number: SeatNumber,
    holds: SeatHolds,
    /// What closes with the seat: see the `Drop`.
    closing: Option<(Arc<SyncMutex<Tsm>>, Arc<network_number::Discovery>)>,
    /// What the close records and how long it keeps the invoke IDs of the
    /// requests it ends: see [`SeatEnding`].
    ending: SeatEnding,
    /// The node's DeviceCommunicationControl state, and whether this client
    /// was started outside it ([`ClientOptions::with_node_dcc_override`]).
    dcc: (NodeDcc, bool),
    /// Keeps this client's place in the node's state while the seat is
    /// read: its gate, or for a client outside it, the token the node warns
    /// by.
    _follows: Option<Arc<dyn Any + Send + Sync>>,
}

/// What a seat's close does with the client's requests. Until the dispatch
/// task starts, only how long it keeps their invoke IDs taken: the client's
/// APDU timeout (#3024). From then on, what records how the receive side
/// ended, which keeps that hold too (#3160). No larger than the hold alone,
/// so the seat, which the dispatch task's future holds, keeps its size.
enum SeatEnding {
    Hold(Duration),
    Records(Box<ReceiveEnding>),
}

// The ending takes the hold's place without growing the seat (#3160).
const _: () = assert!(std::mem::size_of::<SeatEnding>() == std::mem::size_of::<Duration>());

/// How the node's DeviceCommunicationControl reaches a seated client: the
/// transaction state stops leasing invoke IDs and withholds retries, and
/// the sends that keep no transaction are refused (#2617). Both checks are
/// the ones a closed seat already makes, so a request pays nothing for them.
struct DccGate {
    tsm: Weak<SyncMutex<Tsm>>,
    discovery: Weak<network_number::Discovery>,
}

impl InitiationGate for DccGate {
    fn restrict(&self, restricted: bool) {
        if let Some(discovery) = self.discovery.upgrade() {
            discovery.asking.restrict(restricted);
        }
        if let Some(tsm) = self.tsm.upgrade() {
            tsm.lock().restrict_initiation(restricted);
        }
    }
}

/// The seat's queues are gone, with the dispatch task that read them: the
/// node stopped or dropped the seat, or aborted the task, or the client was
/// stopped. Nothing can answer a request any more, so the open ones fail
/// now, not at their timeouts, and no new one is sent: a confirmed request
/// finds no coordinator, and the sends that keep no transaction find the
/// seal. The client's `transport()` is left as it is.
///
/// First the client records how its receive side ended (#3160): its own
/// stop or drop recorded itself already; otherwise the seat says why the
/// node closed it, and a seat the node left open means the task ended by
/// itself (a panic, its runtime's shutdown). A node whose link failed ends
/// the open requests, and refuses later ones, with [`Error::ReceiveEnded`];
/// one that was stopped, or whose link its owner stopped, as a stop does.
impl<T: TransportPort> Drop for Seated<T> {
    fn drop(&mut self) {
        let closing = self.closing.take();
        if let Some((_, discovery)) = &closing {
            discovery.asking.seal();
        }
        // A blocking lock, where the crate's other drops only try: a close
        // skipped here would leave the client's leases taken and its
        // coordinator in place. It can't deadlock: an aborted task is
        // dropped by the runtime, never inside a caller that holds the
        // guard, and no TSM guard is held across an await. The end is
        // recorded and the seat closed under one hold of it (#3160). The
        // node's link may still send a frame of a request ended here, and
        // its other roles lease from the same pool until it has stopped:
        // the invoke IDs go back after the hold (#3024), with the TSM's
        // lock let go of.
        let ending = std::mem::replace(&mut self.ending, SeatEnding::Hold(Duration::ZERO));
        match (ending, closing) {
            (SeatEnding::Records(ending), Some(_)) => {
                (*ending).end_then(seat_end(self.holds.ended()), Tsm::close_coordinated);
            }
            (SeatEnding::Records(ending), None) => (*ending).end(seat_end(self.holds.ended())),
            (SeatEnding::Hold(hold), Some((tsm, _))) => {
                let held = tsm.lock().close_coordinated();
                held.release_after(hold);
            }
            (SeatEnding::Hold(_), None) => {}
        }
    }
}

/// The client's receive end for how its node closed its seat: a stop of
/// the node, or of its link by the link's owner, is asked for, a link
/// that failed is not, and anything else, the node's own dispatch ending
/// or no end recorded, is a task's end (#3160).
pub(super) fn seat_end(ended: Option<SeatEnd>) -> ReceiveEnd {
    match ended {
        Some(SeatEnd::Stopped) => ReceiveEnd::NodeStopped,
        Some(SeatEnd::LinkStopped) => ReceiveEnd::LinkStopped,
        Some(SeatEnd::LinkClosed) => ReceiveEnd::LinkClosed,
        _ => ReceiveEnd::TaskEnded,
    }
}

impl<T: TransportPort + 'static> Inbound<T> for Seated<T> {
    const SEATED: bool = true;

    fn network(&self) -> &Arc<NetworkLayer<T>> {
        &self.held.network
    }

    fn poll_turn<C>(
        &mut self,
        order: &mut TurnOrder,
        cx: &mut Context<'_>,
        cleanups: impl FnOnce(&mut Context<'_>) -> Poll<Option<C>>,
    ) -> Poll<InboundTurn<C>> {
        let Self {
            apdus, controls, ..
        } = self;
        let turn = order.poll_turn(
            cx,
            || controls.try_recv().ok(),
            |cx| apdus.poll_recv(cx),
            cleanups,
        );
        if turn.is_ready() {
            return turn;
        }
        // The node's ingress task fills the control queue, not this task's
        // APDU receive, so the queue needs this task's waker too.
        match controls.poll_recv(cx) {
            Poll::Ready(Some(control)) => Poll::Ready(Turn::Control(control)),
            Poll::Ready(None) | Poll::Pending => Poll::Pending,
        }
    }

    fn answers_for_device(&self) -> bool {
        !self.server
    }

    fn spawn_number_owner(&self, owner: Owner) -> (mpsc::Sender<Received>, JoinHandle<()>) {
        let held = HeldNetwork {
            network: Arc::clone(&self.held.network),
            _hold: self.held._hold.clone(),
        };
        spawn_seated_number(held, owner, self.number.clone())
    }

    fn bind(&mut self, tsm: &Arc<SyncMutex<Tsm>>, discovery: &Arc<network_number::Discovery>) {
        self.closing = Some((Arc::clone(tsm), Arc::clone(discovery)));
        let (dcc, outside) = &self.dcc;
        // Neither lock is held here: the node applies its state in force to
        // the gate under its own lock, which takes the TSM's.
        self._follows = Some(if *outside {
            let token: Arc<dyn Any + Send + Sync> = Arc::new(());
            dcc.exempt(Arc::downgrade(&token));
            token
        } else {
            let gate = Arc::new(DccGate {
                tsm: Arc::downgrade(tsm),
                discovery: Arc::downgrade(discovery),
            });
            let follower: Weak<dyn InitiationGate> = Arc::downgrade(&gate) as _;
            dcc.follow(follower);
            gate
        });
    }

    fn seat(&self) -> Option<SeatHolds> {
        Some(self.holds.clone())
    }

    /// Kept here: the seat says why it closed, and the end is recorded as
    /// the seat closes.
    fn ends_with(&mut self, ending: ReceiveEnding) -> LoopEnding {
        self.ending = SeatEnding::Records(Box::new(ending));
        LoopEnding::none()
    }
}

/// What a seated client's request or send fails with once its seat has
/// closed, by its node's stop or the client's own: closed for good, as a
/// seat never opens again (#1833).
pub(super) fn seat_closed() -> Error {
    Error::state(
        Lifecycle::Closed,
        "the client's seat has closed: its node or the client stopped",
    )
}

impl<T: TransportPort> BACnetClient<T> {
    /// Refuse a service request that keeps no transaction once the client's
    /// seat has closed, or while the node it is seated on restricts
    /// initiation ([`Error::InitiationDisabled`], #2617). A client with a
    /// transport of its own has no seat and never refuses here.
    pub(super) fn seat_open(&self) -> Result<(), Error> {
        match self.device_table.asking.refusal() {
            None => Ok(()),
            Some(network_number::Refusal::Restricted) => {
                Err(Error::InitiationDisabled { sent: false })
            }
            Some(network_number::Refusal::Sealed) => Err(seat_closed()),
        }
    }

    /// Refuse a network-layer message once the client's seat has closed.
    /// DeviceCommunicationControl stops services, not the network layer's
    /// own messages, so a restricted node still sends these.
    pub(super) fn link_open(&self) -> Result<(), Error> {
        if self.device_table.asking.is_sealed() {
            return Err(seat_closed());
        }
        Ok(())
    }
}

/// The Number work of a seated client. The node has one Number owner, which
/// answers What-Is-Network-Number, decides the number by the shared rule
/// and publishes it to the shared layer (#2839); this task neither answers
/// nor publishes. It asks, as a standalone client does (on first need, and
/// again when the link returns, unless [`NetworkNumberSource::AskOnCall`]
/// leaves that to the application), through the node's layer, so the node's
/// owner counts the answers to its question, and it folds the discovery
/// table when the node's owner has published another number.
fn spawn_seated_number<T: TransportPort + 'static>(
    held: HeldNetwork<T>,
    owner: Owner,
    published: SeatNumber,
) -> (mpsc::Sender<Received>, JoinHandle<()>) {
    let (tx, mut rx) = mpsc::channel(network_number::CAPACITY);
    let task = tokio::spawn(async move {
        // The node's owner decides the number, and runs the router check.
        let Owner {
            discovery,
            device_tx,
            collision_tx,
            mut link_returns,
            waits: _,
            reports: _,
            control_drops: _,
            // The asking follows it already, and no number is given here.
            source: _,
        } = owner;
        let network = &held.network;
        let asking = &discovery.asking;
        // The number the table was last folded to. One published before
        // this client started needs no fold: its table was empty then.
        let mut folded = network.local_network_number().get();
        loop {
            // No branch holds a lock, and each arm finishes its work, the
            // send included, before the next turn polls any of them.
            tokio::select! {
                control = rx.recv() => match control {
                    // The node's owner takes the same control; a number it
                    // changes is folded below, or when it says so.
                    Some(_) => {}
                    None => break,
                },
                () = published.changed() => {}
                () = asking.wanted() => {
                    asking.owner_need(network).await;
                    continue;
                }
                () = network_number::link_returned(&mut link_returns) => {
                    asking.again(network).await;
                    continue;
                }
            }
            let now = network.local_network_number().get();
            if let Some(number) = now.filter(|_| now != folded) {
                device_events::fold_to_number(
                    &mut discovery.table.lock(),
                    folded.is_some(),
                    number,
                    (&device_tx, &collision_tx),
                );
                folded = now;
            }
        }
    });
    (tx, task)
}

impl ClientOptions {
    /// Leave this client outside its node's DeviceCommunicationControl
    /// (`true`): an **operator override of Clause 16.1**, for an operator's
    /// own tools on a node whose server may be told to stop initiating.
    ///
    /// By default (`false`) a client on a node's seat follows the node: while
    /// the node's full server holds DISABLE_INITIATION, the client's
    /// requests and unconfirmed sends fail with
    /// [`Error::InitiationDisabled`] and nothing goes out, as the standard
    /// has it for the whole device. A client started with the override keeps
    /// initiating then, so the node initiates while it says it doesn't; the
    /// node logs a warning when DeviceCommunicationControl takes effect while
    /// such a client is attached, and when one attaches while it is in
    /// effect. Use it only for a tool its operator runs by hand. A client
    /// with a transport of its own has no node and ignores it.
    pub fn with_node_dcc_override(mut self, outside: bool) -> Self {
        self.node_dcc_override = outside;
        self
    }
}

/// A [`ClientBuilder`] with a seat in place of a transport, from
/// [`ClientBuilder::seat`].
pub struct SeatedClientBuilder<T: TransportPort> {
    config: ClientConfig,
    options: ClientOptions,
    seat: ClientSeat<T>,
}

impl<T: TransportPort + 'static> ClientBuilder<T> {
    /// Run the client on `seat`, a node's started link, in place of a
    /// transport of its own (#2617). Set the builder's other options first.
    /// See [`BACnetClient::start_on_seat`].
    pub fn seat(self, seat: ClientSeat<T>) -> SeatedClientBuilder<T> {
        SeatedClientBuilder {
            config: self.config,
            options: self.options,
            seat,
        }
    }
}

impl<T: TransportPort + 'static> SeatedClientBuilder<T> {
    /// Hand the record of every request, as it ends, to `sink`
    /// ([`outcome`]), as [`ClientBuilder::request_records`]
    /// does before the seat is given. Off by default.
    pub fn request_records(mut self, sink: Arc<dyn super::outcome::RequestSink>) -> Self {
        self.options = self.options.with_request_records(sink);
        self
    }

    /// Build and start the client on its seat.
    pub async fn build(self) -> Result<BACnetClient<T>, Error> {
        BACnetClient::start_on_seat(self.config, self.seat, self.options)
    }
}

impl<T: TransportPort + 'static> BACnetClient<T> {
    /// Start the client on a seat: a node's started network layer and its
    /// invoke-ID coordinator, shared with the node's other roles (#2617).
    ///
    /// The client is the one a transport of its own gives, with the same
    /// calls: it sends on the shared layer, so [`Self::transport`] is the
    /// node's real link, and its invoke IDs come from the node's one pool.
    /// What differs:
    ///
    /// - it receives what the node hands it: the answers to its own
    ///   requests, every Unconfirmed-Request, each ConfirmedCOVNotification,
    ///   and the network controls;
    /// - beside a server role it answers only a ConfirmedCOVNotification.
    ///   It rejects no other Confirmed-Request, and a
    ///   ConfirmedEventNotification is published to
    ///   [`Self::event_notifications`] without an acknowledgment, which is
    ///   the server role's to send: the full server on the node's seat
    ///   acknowledges it. With no
    ///   server role the client answers as a standalone client does;
    /// - the node has the one owner of the local network number. This
    ///   client still asks What-Is-Network-Number on first need, but it
    ///   never answers one, and it takes the number the node's owner
    ///   publishes. [`NetworkNumberSource::AskOnCall`] stops the client's
    ///   own questions, not the ones the node's owner sends after an
    ///   announcement;
    /// - the node is one device, so a DeviceCommunicationControl its full
    ///   server accepts binds this client too (Clause 16.1): while it holds
    ///   DISABLE_INITIATION, each request and unconfirmed send fails with
    ///   [`Error::InitiationDisabled`] (`sent: false`) and nothing goes
    ///   out, and a request already waiting ends with `sent: true` when its
    ///   retry falls due (an answer that comes first still completes it).
    ///   Its answers to what it receives, and its network-layer messages,
    ///   still go. It ends with
    ///   the control's duration, an ENABLE, an accepted WARMSTART or
    ///   COLDSTART, or the server's stop. A segmented request already being
    ///   sent finishes its segments. [`ClientOptions::with_node_dcc_override`]
    ///   starts a client outside it;
    /// - a segmented Complex-ACK, or a Segment-ACK from an answering device,
    ///   that answers no request of the node's reaches this client, which
    ///   aborts it as an idle client does (Clause 5.4.4.1). Other answers to
    ///   nothing the node asked stay with the node, which counts them;
    /// - [`Self::stop`] stops the client alone. The node stops the link,
    ///   which it can do once this client is dropped. The invoke IDs of the
    ///   requests a stop or a drop ends stay taken in the node's pool for
    ///   one APDU timeout past each request's end (the return of a send
    ///   still in progress included), as a frame may still go out with one, or
    ///   until the node's link has stopped (#3024). When the node stops
    ///   first, this client's tasks end, its open requests fail, and it
    ///   sends nothing more: every later request and unconfirmed send
    ///   fails at once. [`Self::transport`] is the node's link for as long
    ///   as the client lives, and a call made on it directly, such as a
    ///   B/IP BVLC query, still goes out.
    ///
    /// Must be called within a Tokio runtime. Fails on settings
    /// [`Self::start_with_options`] refuses, on
    /// [`NetworkNumberSource::Given`], as the node's number is its
    /// registered Network Port's, and once the node is stopping.
    pub fn start_on_seat(
        config: ClientConfig,
        seat: ClientSeat<T>,
        options: ClientOptions,
    ) -> Result<Self, Error> {
        config.validate_request_settings()?;
        let _bucket = cap_max_apdu_to_transport(
            config.max_apdu_length,
            seat.parts().network.transport().egress_apdu_limit(),
        )?;
        config.validate_window()?;
        options.validate()?;
        options.network_number.fits_seat()?;
        let ClientSeatParts {
            network,
            coordinator,
            apdus,
            controls,
            roles,
            number,
            holds,
            dcc,
        } = seat.into_parts();
        let hold = holds.hold().ok_or(Error::state(
            Lifecycle::Stopping,
            "the seat's node is stopping",
        ))?;
        let inbound = Seated {
            held: HeldNetwork {
                network,
                _hold: hold,
            },
            apdus,
            controls,
            server: roles.server,
            number,
            holds,
            closing: None,
            ending: SeatEnding::Hold(config.requests.apdu_timeout()),
            dcc: (dcc, options.node_dcc_override),
            _follows: None,
        };
        // The node's queues count their own control drops, which a seat
        // can't read: its path checks take every router query's answers as
        // possibly lost, so they never strike (#2823).
        Ok(Self::assemble(config, options, inbound, coordinator, None))
    }
}
