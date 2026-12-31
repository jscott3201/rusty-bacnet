//! Inbound dispatch: what the router does with each frame a port receives.
//!
//! Every port runs one [`PortDispatch`] task. For each frame it takes the
//! engine's lock, hands the frame to the engine (`bacnet-router-core`,
//! #1679), drains the sends the engine asks for onto the port queues, and
//! lets the lock go. The engine decides everything Clause 6 asks of a
//! router, in the order the router always followed: the address bounds,
//! the broadcast rules, network messages (routed first when they name
//! another network), local delivery, routing, rejects and the search for
//! unknown networks. Then, outside the lock, the frame's APDU goes to the
//! local application queue when the engine delivers it here, and a reject
//! addressed to the router goes to its own network-control consumer.

use std::sync::Arc;

use bacnet_encoding::npdu::Npdu;
use bacnet_npdu::{MAX_MAC_LEN, NpduLimits};
use bacnet_router_core::PortId;
use bacnet_router_core::router::{Discard, Frame, Received};
use bacnet_transport::port::{ReceivedNpdu, TransportProvenance};
use tokio::sync::{mpsc, watch};
use tracing::{debug, warn};

use super::actions::drain;
use super::control_policy::ControlGate;
use super::engine::Engine;
use super::hosted_host::{EngineWarnings, HostedHost};
use super::local_control::LocalControl;
use super::local_delivery::Delivery;
use super::send_queue;
use crate::layer::{AdmissionSender, ReceivedApdu};

/// What the router, every port's dispatch and the sweep share.
pub(super) struct Shared {
    /// The engine and its clock.
    pub(super) engine: Engine,
    /// The RB-09 wire-control gate.
    pub(super) gate: Arc<ControlGate>,
    /// Each port's network number, by port index.
    pub(super) networks: Vec<u16>,
    /// The data link of each port whose transport names one, in port order:
    /// what a device hosted on the application port is checked against.
    pub(super) data_links: Vec<bacnet_types::data_link::DataLink>,
    /// The throttles for the engine's per-frame warnings.
    pub(super) warnings: EngineWarnings,
    /// The smallest NPDU limits among the ports, as they change: what the
    /// router's application ports report (#2070).
    pub(super) application_limits: watch::Sender<NpduLimits>,
}

impl Shared {
    /// The state the dispatch tasks share, for `engine` on ports with
    /// `networks`, gated by `gate`.
    pub(super) fn new(engine: Engine, gate: Arc<ControlGate>, networks: Vec<u16>) -> Self {
        let limits = super::limits::smallest(engine.lock().ports());
        Self {
            engine,
            gate,
            networks,
            data_links: Vec::new(),
            warnings: EngineWarnings::default(),
            application_limits: watch::Sender::new(limits),
        }
    }

    /// With the ports' data links, for the application port to report.
    pub(super) fn with_data_links(
        mut self,
        data_links: Vec<bacnet_types::data_link::DataLink>,
    ) -> Self {
        self.data_links = data_links;
        self
    }

    /// Queue the startup announcements and send them on `send_txs`.
    pub(super) fn announce(&self, send_txs: &[send_queue::Sender]) {
        let mut router = self.engine.lock();
        router.start();
        drain(&mut router, &[], send_txs, self.engine.now());
    }

    /// Run the engine's sweep if it is due, and return when the next is.
    pub(super) fn sweep(&self) -> Option<bacnet_router_core::Instant> {
        let mut host = HostedHost::new(
            &self.gate,
            &self.warnings,
            TransportProvenance::unverified(),
        );
        let mut router = self.engine.lock();
        router.on_deadline(self.engine.now(), &mut host);
        // The sweep queues no sends; were one to come, it would be refused
        // here rather than left waiting.
        drain(&mut router, &[], &[], self.engine.now());
        router.next_deadline()
    }
}

/// Where the dispatch tasks put what they don't route: the port queues and
/// the local consumers. Only the dispatch tasks hold it, so when
/// [`BACnetRouter::stop`](super::BACnetRouter::stop) ends them, the local
/// receivers see their queues close.
pub(super) struct Outputs {
    pub(super) replies: Arc<super::replies::ReplyLifetime>,
    /// Each port's send queue, by port index.
    pub(super) send_txs: Vec<send_queue::Sender>,
    /// The local application receive queue.
    pub(super) local_tx: AdmissionSender<ReceivedApdu>,
    /// The router's own network-control consumer.
    pub(super) local_control: LocalControl,
    /// The senders' stop signal, `true` once a stop has begun.
    pub(super) stop_signal: watch::Receiver<bool>,
}

impl Outputs {
    /// Whether the router is stopping, for a send that met a closed queue:
    /// if not, that port's own sender has ended (#2875).
    ///
    /// Read it only after finding the queue closed. A stop sets the signal
    /// first and a sender lets its queue go on seeing it, so a queue that a
    /// stop closed always reads as stopping, unless the runtime itself is
    /// torn down under a live handle: some sends then say
    /// [`PortDown`](super::OriginateFailure::PortDown) for a moment, before
    /// `Stopped`. It takes the watch's lock, which a send on an open queue
    /// never does.
    pub(super) fn stopping(&self) -> bool {
        *self.stop_signal.borrow()
    }
}

/// What the engine made of a frame, owned, so the frame can move on.
enum Outcome {
    /// Its APDU is for the router's application.
    Local(Delivery),
    /// A reject addressed to the router: its control information, read
    /// from the engine's view, and where its data starts, when the router
    /// has a network-control consumer.
    ToRouter(Option<(Npdu, usize)>),
    /// Discarded, and counted, for this reason.
    Discarded(Discard),
    /// Routed, answered or taken: the sends say the rest.
    Handled,
}

/// One port's dispatch task.
pub(super) struct PortDispatch {
    /// What the router shares.
    pub(super) shared: Arc<Shared>,
    /// Where the frames go.
    pub(super) outputs: Arc<Outputs>,
    /// This port's index.
    pub(super) port: u8,
}

impl PortDispatch {
    /// Dispatch every frame the port receives until its channel closes.
    pub(super) async fn run(self, mut rx: mpsc::Receiver<ReceivedNpdu>) {
        while let Some(received) = rx.recv().await {
            self.dispatch(received);
        }
    }

    /// Dispatch one frame. Nothing here waits: the engine's lock is held
    /// for the call and its drain only, and every queue takes `try_send`.
    pub(super) fn dispatch(&self, received: ReceivedNpdu) {
        let (shared, outputs) = (&*self.shared, &*self.outputs);
        let port = PortId(self.port);
        let frame = Frame {
            port,
            source: &received.source_mac,
            link_group: received.link_layer_group,
            npdu: &received.npdu,
        };
        let mut host = HostedHost::new(&shared.gate, &shared.warnings, received.provenance.clone());
        let outcome = {
            let mut router = shared.engine.lock();
            let failures = router.counters().write_failures;
            let outcome = match router.receive(frame, shared.engine.now(), &mut host) {
                Received::Local(local) => Outcome::Local(Delivery::of(
                    &local,
                    router.ports()[usize::from(port.0)].max_npdu.unicast,
                )),
                Received::ToRouter(npdu) => Outcome::ToRouter(
                    outputs
                        .local_control
                        .wanted()
                        .then(|| (Npdu::header_from(&npdu), npdu.payload_offset)),
                ),
                Received::Discarded(reason) => Outcome::Discarded(reason),
                Received::Handled => Outcome::Handled,
            };
            // A rewrite or relay that couldn't be written; one the frame's
            // own result names is logged below.
            if router.counters().write_failures != failures
                && !matches!(outcome, Outcome::Discarded(Discard::Unwritable))
            {
                warn!(port = self.port, "Failed to encode forwarded NPDU");
            }
            drain(
                &mut router,
                &received.data_attributes,
                &outputs.send_txs,
                shared.engine.now(),
            );
            outcome
        };
        let network = shared
            .networks
            .get(usize::from(self.port))
            .copied()
            .unwrap_or_default();
        match outcome {
            Outcome::Local(delivery) => {
                let _ = outputs.local_tx.try_send_apdu(delivery.application(
                    received,
                    network,
                    &self.outputs,
                ));
            }
            Outcome::ToRouter(Some((header, offset))) => {
                outputs.local_control.deliver(header, offset, &received);
            }
            Outcome::ToRouter(None) => {}
            Outcome::Discarded(Discard::SourceBehindOtherPort { snet, behind }) => {
                let behind_network = shared
                    .networks
                    .get(usize::from(behind.0))
                    .copied()
                    .unwrap_or_default();
                shared.warnings.source_behind_other_port(
                    snet,
                    (self.port, network),
                    (behind.0, behind_network),
                );
            }
            Outcome::Discarded(reason) => {
                log_discard(reason, self.port, received.source_mac.len());
            }
            Outcome::Handled => {}
        }
    }
}

/// Log a discarded frame as the router logged it before the engine. Hop
/// counts are logged by the engine's event; denials, refused network
/// messages and unroutable rejects drop without a word, as they did.
fn log_discard(reason: Discard, port: u8, source_len: usize) {
    match reason {
        Discard::LinkSourceLength { .. } => warn!(
            octets = source_len,
            limit = MAX_MAC_LEN,
            "Dropping a frame whose link-layer source MAC is empty or over the limit"
        ),
        Discard::AddressTooLong { field, length } => {
            warn!(
                error = %format_args!(
                    "NPDU {}={length} exceeds the {MAX_MAC_LEN}-octet address limit",
                    field.length_octet()
                ),
                port,
                "Router refused an NPDU"
            );
        }
        Discard::Malformed(fault) => warn!(error = %fault, port, "Router decode failed"),
        Discard::GlobalWithDadr => {
            warn!("Dropping a global broadcast NPDU that also names a DADR")
        }
        Discard::BroadcastNotUnconfirmed => {
            warn!("Dropping a broadcast NPDU whose APDU isn't an Unconfirmed-Request")
        }
        Discard::GroupDadr => warn!(
            port,
            "Dropping a routed NPDU for a group DADR its port's broadcast doesn't stand for, \
             or that isn't an Unconfirmed-Request"
        ),
        Discard::Unwritable => warn!(port, "Failed to encode forwarded NPDU"),
        Discard::UnknownPort
        | Discard::HopCount
        | Discard::Denied
        | Discard::BadMessage
        | Discard::Unroutable => {}
        Discard::Isolated => debug!(port, "Router dropped a frame between two isolated ports"),
        // Warned through its throttle by the dispatch.
        Discard::SourceBehindOtherPort { .. } => {}
        // A reason a later engine adds.
        _ => debug!(port, ?reason, "Router dropped a frame"),
    }
}
