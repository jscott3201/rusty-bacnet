//! The one `TransportPort` double the workspace's tests share (#904, #2557).
//!
//! Test support, built only for this crate's tests and with the
//! `test-support` feature: it is not a stable surface, and nothing outside a
//! `dev-dependencies` table may enable the feature.
//!
//! `BACnetServer<T>`, `NetworkLayer<T>` and `BACnetRouter` are generic over
//! their transport, so every distinct test transport type compiles the whole
//! stack, and every task it spawns, again. Tests therefore share this single
//! non-generic [`TestTransport`] and customise it at runtime: plain builder
//! fields, the [`StartMode`] and [`SendMode`] enums, the built-in send
//! controls on [`TestTransportHandle`], and hooks stored as `Arc<dyn Fn ..>`.
//! Builder methods that take a closure erase it at once, so no closure type
//! ever reaches `TestTransport` or the stack above it.
//!
//! Before adding to it: compose the hooks, modes and controls that exist. A
//! new one must be general (several fixtures need it), small, and pinned by
//! its own test here; behaviour only one test needs belongs in that test's
//! hook closure, not in this type.
//!
//! A transport can stand in front of another: [`TestTransportBuilder::inner`]
//! takes any `TransportPort` (a real link, a double, another `TestTransport`)
//! behind an object-safe adapter, so the type stays concrete. The inner
//! transport answers whatever the test does not set, rule by rule, runs
//! `start`, `stop` and `abort`, says whether its link was closed on purpose
//! where its receive queue is the one handed out, and takes the unicasts
//! and broadcasts sent under [`SendMode::Forward`].
//!
//! Every send runs this pipeline, unless the transport has stopped: from a
//! stop's return, or an abort, to the next start every send fails at once
//! with [`crate::port::stopped`]'s error, recording nothing, as a real
//! link's does (#2617). After an abort, a start waits for a stop.
//! 1. The [`SendMode`] for its kind (unicast or broadcast): `Ignore` returns
//!    `Ok(())` untouched, skipping every later step, `Panic` panics, and
//!    `Fail` records the frame and returns its error.
//! 2. The frame, with any data attributes, is appended to the [`SendLog`].
//! 3. The [`TestTransportBuilder::on_send`] hook, if any, runs to completion;
//!    its error ends the send.
//! 4. Built-in controls: a pending `fail_next_send` is taken; a held send
//!    (`block_next_send`) signals `wait_blocked` and waits for one
//!    `release_sends` permit; then the send fails if `fail_next_send` was
//!    taken.
//! 5. `Forward` only: the [`TestTransportBuilder::intercept`] hook, if any,
//!    decides whether the send goes on (`false` ends it as a success, nothing
//!    forwarded); then the send goes to the inner transport and returns its
//!    result. A send that failed or erred in steps 3 or 4 never reaches the
//!    intercept hook.
//!
//!    `ForwardFirst` instead runs the intercept hook and forwards between
//!    steps 2 and 3, so the hook and the controls see a frame already
//!    forwarded (or already dropped by the intercept hook).

use std::any::Any;
use std::future::Future;
use std::net::SocketAddrV4;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use bacnet_npdu::NpduLimits;
use bacnet_types::MacAddr;
use bacnet_types::data_link::DataLink;
use bacnet_types::error::{Error, Lifecycle};
use bytes::Bytes;
use tokio::sync::{mpsc, watch};

use crate::port::{
    Bip6Port, BipPort, DataAttribute, GroupDestinations, ReceivedNpdu, TransportPort,
};

mod builder;
mod handle;
mod inner;
mod log;

pub use builder::TestTransportBuilder;
pub use handle::{InnerLimits, TestTransportHandle};
pub use log::{SendLog, SentFrame};

use handle::Shared;

/// The boxed future a send or stop hook returns.
type HookFuture = Pin<Box<dyn Future<Output = Result<(), Error>> + Send>>;

type SendHook = Arc<dyn Fn(SentFrame) -> HookFuture + Send + Sync>;
type StopHook = Arc<dyn Fn() -> HookFuture + Send + Sync>;
type Callback = Arc<dyn Fn() + Send + Sync>;
type StartedHook = Arc<dyn Fn(Started<'_>) + Send + Sync>;
type MacPredicate = Arc<dyn Fn(&[u8]) -> bool + Send + Sync>;
type EndpointHook = Arc<dyn Fn() -> Option<SocketAddrV4> + Send + Sync>;
type LimitsHook = Arc<dyn Fn() -> NpduLimits + Send + Sync>;
type InterceptHook =
    Arc<dyn Fn(SentFrame) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;
type InboundHook = Arc<
    dyn Fn(ReceivedNpdu) -> Pin<Box<dyn Future<Output = Option<ReceivedNpdu>> + Send>>
        + Send
        + Sync,
>;
type BipPortHook = Arc<dyn Fn(Option<BipPort>) -> Option<BipPort> + Send + Sync>;
type LeaseHook = Arc<dyn Fn(&Arc<()>) + Send + Sync>;

/// A B/IP-shaped local MAC (127.0.0.1:47808) for tests that want six octets.
pub const BIP_LOCAL_MAC: [u8; 6] = [127, 0, 0, 1, 0xBA, 0xC0];

/// How `start` behaves.
pub enum StartMode {
    /// Return a receiver whose sender is already gone: the link is closed.
    /// With an [`inner`](TestTransportBuilder::inner) transport, start it and
    /// return its receiver instead.
    Closed,
    /// Return this receiver, which the test feeds. `start` takes it, so a
    /// second start fails.
    Inbound(Option<mpsc::Receiver<ReceivedNpdu>>),
    /// Start the [`inner`](TestTransportBuilder::inner) transport, drop the
    /// receiver it returns, and return this one instead: the test takes over a
    /// real link's inbound stream. A second start fails, as for `Inbound`;
    /// without an inner transport every start fails.
    Replace(Option<mpsc::Receiver<ReceivedNpdu>>),
    /// Start the [`inner`](TestTransportBuilder::inner) transport and relay
    /// its frames through a new channel of this capacity, each passed through
    /// the [`on_inbound`](TestTransportBuilder::on_inbound) hook when there
    /// is one. The handle keeps the channel's sender
    /// ([`TestTransportHandle::inbound`]) until `stop` or `abort` drops it,
    /// so the test can inject frames beside the link's own. Without an inner
    /// transport every start fails.
    Relay(usize),
    /// Make a new channel of this capacity on every start. The handle keeps
    /// the sender ([`TestTransportHandle::inbound`]) until `stop` (after its
    /// hook and inner stop) or `abort` drops it, so the link closes when the stack stops it.
    Fresh(usize),
    /// Panic with this message, for tests proving startup is never reached.
    Panic(&'static str),
}

/// What one kind of send (unicast or broadcast) does.
#[derive(Clone, Copy, Debug)]
pub enum SendMode {
    /// Run the full pipeline (record, hook, built-in controls).
    Record,
    /// Run the full pipeline, then hand the send to the inner transport and
    /// return its result. Without an inner transport the send fails.
    Forward,
    /// Record the frame, hand it to the inner transport first, and only then
    /// run the hook and the built-in controls, returning their result: a
    /// link that has put the frame on the wire when a later step holds or
    /// fails the send. The inner transport's own error ends the send before
    /// the hook. Without an inner transport the send fails.
    ForwardFirst,
    /// Record the frame, then fail as a link whose send failed does: an
    /// `Error::Transport` carrying this message, skipping the hook and the
    /// built-in controls.
    Fail(&'static str),
    /// Return `Ok(())` without recording or running anything.
    Ignore,
    /// Panic with this message.
    Panic(&'static str),
}

/// What a transport reports once its start has succeeded, for
/// [`TestTransportBuilder::on_started`].
#[derive(Clone, Debug)]
pub struct Started<'a> {
    /// The local MAC, as the transport reports it after the start.
    pub local_mac: &'a [u8],
    /// The local receive capacity, as reported after the start.
    pub receive_capacity: u16,
    /// The egress limit, as reported after the start.
    pub egress_limit: u16,
    /// The B/IPv6 port the transport reports after the start (its
    /// [`TransportPort::bip6_port`]): for a test that needs the address an
    /// ephemeral bind took. `None` for a transport that is not B/IPv6.
    pub bip6_port: Option<Bip6Port>,
}

#[derive(Default)]
struct Hooks {
    on_start: Option<Callback>,
    /// Awaited after `on_start`, before `start` answers: a start the test
    /// holds, or fails.
    start_gate: Option<StopHook>,
    on_started: Option<StartedHook>,
    /// Awaited after `on_started`: a start the test holds open once the link
    /// is up, or fails.
    after_start: Option<StopHook>,
    intercept: Option<InterceptHook>,
    on_inbound: Option<InboundHook>,
    on_bip_port: Option<BipPortHook>,
    on_retain_lease: Option<LeaseHook>,
    on_send: Option<SendHook>,
    before_stop: Option<StopHook>,
    after_stop: Option<StopHook>,
    on_stop: Option<StopHook>,
    on_abort: Option<Callback>,
    on_drop: Option<Callback>,
    is_broadcast_mac: Option<MacPredicate>,
    is_group_destination: Option<MacPredicate>,
    bip_broadcast_endpoint: Option<EndpointHook>,
    max_npdu: Option<LimitsHook>,
}

/// The shared, non-generic test transport. See the module docs.
pub struct TestTransport {
    /// `None` takes the inner transport's MAC, or `[1]` without one.
    local_mac: Option<MacAddr>,
    /// Reported until a start succeeds; see
    /// [`TestTransportBuilder::local_mac_until_started`].
    mac_until_started: Option<MacAddr>,
    started: bool,
    broadcast_macs: Vec<MacAddr>,
    /// Group destinations beside the broadcast MACs (#1493).
    group_macs: Vec<MacAddr>,
    start: StartMode,
    unicast: SendMode,
    broadcast: SendMode,
    hooks: Hooks,
    state: Option<Arc<dyn Any + Send + Sync>>,
    shared: Arc<Shared>,
    /// `None` takes the inner transport's answer, or `false`.
    number_controls: Option<bool>,
    /// See [`TestTransportBuilder::data_link`].
    data_link: Option<DataLink>,
    /// See [`TestTransportBuilder::bip_port`].
    bip_port: Option<BipPort>,
    /// See [`TestTransportBuilder::bip6_port`].
    bip6_port: Option<Bip6Port>,
    /// See [`TestTransportBuilder::sc_port_status`].
    sc_port_status: Option<Arc<dyn bacnet_types::sc_port::ScPortStatus>>,
    /// See [`TestTransportBuilder::max_npdu_changes`].
    max_npdu_changes: Option<watch::Receiver<NpduLimits>>,
    /// See [`TestTransportBuilder::link_returns`].
    link_returns: Option<watch::Receiver<u64>>,
    /// See [`TestTransportBuilder::inner`].
    inner: Option<Box<dyn inner::InnerPort>>,
    /// See [`TestTransportBuilder::skip_prepare_for_routing`].
    prepare_inner: bool,
    /// A registered Network Port's lease, held until `stop` or the drop.
    port_lease: std::sync::Mutex<Option<Arc<()>>>,
    /// One stop at a time, as on a real link (#2617).
    stop_gate: crate::stopping::StopGate,
}

impl TestTransport {
    /// A closed link with local MAC `[1]` that records every send and succeeds.
    pub fn new() -> Self {
        Self::builder().build()
    }

    /// A transport whose `start` panics, for tests that fail before startup.
    pub fn never_start() -> Self {
        Self::builder()
            .start(StartMode::Panic("test transport must never start"))
            .build()
    }

    /// [`Self::new`] fed by an inbound channel of `capacity`.
    pub fn inbound(capacity: usize) -> (Self, mpsc::Sender<ReceivedNpdu>) {
        let (tx, rx) = mpsc::channel(capacity);
        (Self::builder().inbound(rx).build(), tx)
    }

    /// A builder with the defaults named on [`TestTransportBuilder`].
    pub fn builder() -> TestTransportBuilder {
        TestTransportBuilder {
            transport: Self {
                local_mac: None,
                mac_until_started: None,
                started: false,
                broadcast_macs: Vec::new(),
                group_macs: Vec::new(),
                start: StartMode::Closed,
                unicast: SendMode::Record,
                broadcast: SendMode::Record,
                hooks: Hooks::default(),
                state: None,
                shared: Arc::default(),
                number_controls: None,
                bip_port: None,
                bip6_port: None,
                sc_port_status: None,
                data_link: None,
                max_npdu_changes: None,
                link_returns: None,
                inner: None,
                prepare_inner: true,
                port_lease: std::sync::Mutex::new(None),
                stop_gate: crate::stopping::StopGate::default(),
            },
        }
    }

    /// The cloneable view of this transport's log, counters and controls.
    pub fn handle(&self) -> TestTransportHandle {
        TestTransportHandle {
            shared: Arc::clone(&self.shared),
        }
    }

    /// The send log.
    pub fn sent(&self) -> SendLog {
        self.shared.sent.clone()
    }

    /// The value attached with [`TestTransportBuilder::state`], for tests that
    /// only hold the stack. Panics when absent or of another type.
    pub fn state<T: Any + Send + Sync>(&self) -> &T {
        self.state
            .as_deref()
            .and_then(|state| state.downcast_ref::<T>())
            .expect("test transport state is missing or has another type")
    }

    /// Whether any own broadcast or group rule is set.
    fn own_group_rule(&self) -> bool {
        !self.group_macs.is_empty() || self.hooks.is_group_destination.is_some()
    }

    fn own_broadcast_rule(&self) -> bool {
        !self.broadcast_macs.is_empty() || self.hooks.is_broadcast_mac.is_some()
    }

    /// Remember what the inner transport reports now, for the handle.
    fn refresh_inner_limits(&self) {
        if let Some(inner) = &self.inner {
            *self
                .shared
                .inner_limits
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(InnerLimits {
                receive_capacity: inner.receive_capacity(),
                egress_limit: inner.egress_limit(),
                max_npdu: inner.max_npdu(),
            });
        }
    }

    fn close_fresh_channel(&self) {
        self.shared
            .inbound
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    async fn send_frame(&self, mode: SendMode, frame: SentFrame) -> Result<(), Error> {
        // After a stop, as on a real link: nothing is recorded or run.
        if self.shared.stopped.load(Ordering::Acquire) {
            return Err(crate::port::stopped());
        }
        let (forward, first) = match mode {
            SendMode::Record => (false, false),
            SendMode::Forward => (true, false),
            SendMode::ForwardFirst => (true, true),
            SendMode::Fail(message) => {
                self.shared.sent.push(frame);
                return Err(Error::Transport(std::io::Error::other(message)));
            }
            SendMode::Ignore => return Ok(()),
            SendMode::Panic(message) => panic!("{message}"),
        };
        self.refresh_inner_limits();
        self.shared.sent.push(frame.clone());
        if forward && first && self.forwards(&frame).await {
            self.forward(&frame).await?;
        }
        if let Some(hook) = &self.hooks.on_send {
            hook(frame.clone()).await?;
        }
        self.shared.controls().await?;
        if forward && !first && self.forwards(&frame).await {
            return self.forward(&frame).await;
        }
        Ok(())
    }

    /// Whether the intercept hook, if any, lets the frame go on to the inner
    /// transport.
    async fn forwards(&self, frame: &SentFrame) -> bool {
        match &self.hooks.intercept {
            Some(hook) => hook(frame.clone()).await,
            None => true,
        }
    }

    async fn forward(&self, frame: &SentFrame) -> Result<(), Error> {
        let inner = self
            .inner
            .as_ref()
            .ok_or_else(|| Error::invalid_config("test transport has no inner transport"))?;
        if frame.broadcast {
            inner.send_broadcast(&frame.npdu, &frame.attributes).await
        } else {
            inner
                .send_unicast(&frame.npdu, &frame.mac, &frame.attributes)
                .await
        }
    }

    fn frame(npdu: &[u8], mac: &[u8], broadcast: bool, attributes: &[DataAttribute]) -> SentFrame {
        SentFrame {
            npdu: Bytes::copy_from_slice(npdu),
            mac: MacAddr::from_slice(mac),
            broadcast,
            attributes: attributes.to_vec(),
        }
    }
}

impl Default for TestTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TestTransport {
    fn drop(&mut self) {
        if let Some(hook) = &self.hooks.on_drop {
            hook();
        }
    }
}

impl TransportPort for TestTransport {
    fn data_link(&self) -> Option<DataLink> {
        self.data_link
            .or_else(|| self.inner.as_ref().and_then(|i| i.data_link()))
    }

    /// The inner transport's, such as a router application port's
    /// networks; none without one.
    fn attached_networks(&self) -> &[u16] {
        self.inner.as_ref().map_or(&[], |i| i.attached_networks())
    }

    /// The inner transport's, as for `attached_networks`.
    fn attached_data_links(&self) -> &[DataLink] {
        self.inner.as_ref().map_or(&[], |i| i.attached_data_links())
    }

    fn bip_transport(&self) -> Option<&crate::bip::BipTransport> {
        self.inner.as_ref().and_then(|i| i.bip_transport())
    }

    #[cfg(feature = "ipv6")]
    fn bip6_transport(&self) -> Option<&crate::bip6::Bip6Transport> {
        self.inner.as_ref().and_then(|i| i.bip6_transport())
    }

    fn supports_local_nonrouter_number_controls(&self) -> bool {
        match (self.number_controls, &self.inner) {
            (Some(own), _) => own,
            (None, Some(inner)) => inner.number_controls(),
            (None, None) => false,
        }
    }

    fn bip_port(&self) -> Option<BipPort> {
        let port = self
            .bip_port
            .clone()
            .or_else(|| self.inner.as_ref().and_then(|i| i.bip_port()));
        match &self.hooks.on_bip_port {
            Some(hook) => hook(port),
            None => port,
        }
    }

    fn bip6_port(&self) -> Option<Bip6Port> {
        self.bip6_port
            .clone()
            .or_else(|| self.inner.as_ref().and_then(|i| i.bip6_port()))
    }

    fn sc_port_status(&self) -> Option<Arc<dyn bacnet_types::sc_port::ScPortStatus>> {
        (self.sc_port_status.clone())
            .or_else(|| self.inner.as_ref().and_then(|i| i.sc_port_status()))
    }

    fn retain_network_port_lease(&mut self, lease: Arc<()>) -> Result<(), Error> {
        if let Some(hook) = &self.hooks.on_retain_lease {
            hook(&lease);
        }
        if self.bip_port.is_some() || self.bip6_port.is_some() {
            *self
                .port_lease
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner) = Some(lease);
            return Ok(());
        }
        match &mut self.inner {
            Some(inner) => inner.retain_lease(lease),
            None => Err(Error::unsupported("not a B/IP test link")),
        }
    }

    fn bip_broadcast_endpoint(&self) -> Option<SocketAddrV4> {
        match &self.hooks.bip_broadcast_endpoint {
            Some(hook) => hook(),
            None => self.inner.as_ref().and_then(|i| i.bip_broadcast_endpoint()),
        }
    }

    fn prepare_for_routing(&mut self) {
        self.shared.prepares.fetch_add(1, Ordering::SeqCst);
        if self.prepare_inner
            && let Some(inner) = &mut self.inner
        {
            inner.prepare_for_routing();
        }
        self.refresh_inner_limits();
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<ReceivedNpdu>, Error> {
        self.shared.starts.fetch_add(1, Ordering::SeqCst);
        // As on a real link, a start after an abort waits for a stop.
        if self.stop_gate.is_aborted() {
            return Err(Error::state(
                Lifecycle::Stopping,
                "test transport aborted: stop it before starting again",
            ));
        }
        self.shared.stopped.store(false, Ordering::Release);
        self.stop_gate.open();
        if let Some(hook) = &self.hooks.on_start {
            hook();
        }
        if let Some(gate) = &self.hooks.start_gate {
            gate().await?;
        }
        let received = match &mut self.start {
            StartMode::Closed => match &mut self.inner {
                Some(inner) => inner.start().await?,
                None => mpsc::channel(1).1,
            },
            StartMode::Inbound(receiver) => receiver.take().ok_or_else(|| {
                Error::state(Lifecycle::AlreadyStarted, "test transport already started")
            })?,
            StartMode::Replace(receiver) => {
                let inner = self.inner.as_mut().ok_or_else(|| {
                    Error::invalid_config("test transport has no inner transport to start")
                })?;
                let _real = inner.start().await?;
                receiver.take().ok_or_else(|| {
                    Error::state(Lifecycle::AlreadyStarted, "test transport already started")
                })?
            }
            StartMode::Relay(capacity) => {
                let inner = self.inner.as_mut().ok_or_else(|| {
                    Error::invalid_config("test transport has no inner transport to start")
                })?;
                let mut from_link = inner.start().await?;
                let (tx, rx) = mpsc::channel(*capacity);
                *self
                    .shared
                    .inbound
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(tx.clone());
                let hook = self.hooks.on_inbound.clone();
                tokio::spawn(async move {
                    while let Some(frame) = from_link.recv().await {
                        let frame = match &hook {
                            Some(hook) => hook(frame).await,
                            None => Some(frame),
                        };
                        if let Some(frame) = frame
                            && tx.send(frame).await.is_err()
                        {
                            break;
                        }
                    }
                });
                rx
            }
            StartMode::Fresh(capacity) => {
                let (tx, rx) = mpsc::channel(*capacity);
                *self
                    .shared
                    .inbound
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(tx);
                rx
            }
            StartMode::Panic(message) => panic!("{message}"),
        };
        self.started = true;
        self.refresh_inner_limits();
        if let Some(hook) = self.hooks.on_started.clone() {
            hook(Started {
                local_mac: self.local_mac(),
                receive_capacity: self.local_receive_apdu_capacity(),
                egress_limit: self.egress_apdu_limit(),
                bip6_port: self.bip6_port(),
            });
        }
        if let Some(hook) = self.hooks.after_start.clone() {
            hook().await?;
        }
        Ok(received)
    }

    /// Count the stop and run its hooks (or the inner transport's stop);
    /// then every send fails until the next start, the `Fresh` channel
    /// closes and a held lease goes, as on a real link, even when a hook
    /// failed. A `before_stop` hook that fails ends the stop first, and
    /// changes nothing. As on a real link, a stop that comes while another
    /// runs waits for it, and one after a stop that succeeded, before the
    /// next start, runs nothing; every call is counted (#2617).
    async fn stop(&self) -> Result<(), Error> {
        self.shared.stops.fetch_add(1, Ordering::SeqCst);
        let Some(stopping) = self.stop_gate.enter().await else {
            return Ok(());
        };
        if let Some(hook) = &self.hooks.before_stop {
            hook().await?;
        }
        let result = match (&self.hooks.on_stop, &self.inner) {
            (Some(hook), _) => hook().await,
            (None, Some(inner)) => inner.stop().await,
            (None, None) => Ok(()),
        };
        let result = match (result, &self.hooks.after_stop) {
            (Ok(()), Some(hook)) => hook().await,
            (result, _) => result,
        };
        // Here the link closes, as on a real link: a stop that fails in
        // `before_stop`, or is cancelled before this, leaves it running
        // (#3160).
        self.stop_gate.mark_closed();
        self.shared.stopped.store(true, Ordering::Release);
        self.close_fresh_channel();
        // Stopping releases a Network Port lease the transport holds, as a
        // real transport's stop does; a failing stop releases it too.
        self.port_lease
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.refresh_inner_limits();
        // A stop that failed may be tried again.
        if result.is_ok() {
            stopping.finish();
        }
        result
    }

    /// Count the abort, through `&self` (#2617); then, as on a real link,
    /// every send fails, the `Fresh` channel closes, a held lease goes, and
    /// a start is refused until a stop. The hook, or the inner transport's
    /// abort, runs too.
    fn abort(&self) {
        self.shared.aborts.fetch_add(1, Ordering::SeqCst);
        self.stop_gate.abort();
        self.shared.stopped.store(true, Ordering::Release);
        self.close_fresh_channel();
        self.port_lease
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(hook) = &self.hooks.on_abort {
            hook();
        }
        if let Some(inner) = &self.inner {
            inner.abort();
        }
    }

    /// A stop has closed the link, or an abort come, since the last start,
    /// as on a real link (#3160), or, where the receive queue handed out is
    /// the inner transport's (`Closed` and `Relay`), the inner transport
    /// says so: one stopped past this one, or a share of something its
    /// owner stopped, as a wrapper must forward. In the other modes the
    /// queue is not the inner one's, so its answer does not count: `Fresh`
    /// and `Inbound` leave it unstarted, and one it kept from an earlier
    /// stop would stay.
    fn closed_on_purpose(&self) -> bool {
        let inner_queue = matches!(self.start, StartMode::Closed | StartMode::Relay(_));
        self.stop_gate.closed_on_purpose()
            || (inner_queue
                && self
                    .inner
                    .as_ref()
                    .is_some_and(|inner| inner.closed_on_purpose()))
    }

    async fn send_unicast(&self, npdu: &[u8], mac: &[u8]) -> Result<(), Error> {
        self.send_frame(self.unicast, Self::frame(npdu, mac, false, &[]))
            .await
    }

    async fn send_unicast_with_data_attributes(
        &self,
        npdu: &[u8],
        mac: &[u8],
        data_attributes: &[DataAttribute],
    ) -> Result<(), Error> {
        self.send_frame(self.unicast, Self::frame(npdu, mac, false, data_attributes))
            .await
    }

    async fn send_broadcast(&self, npdu: &[u8]) -> Result<(), Error> {
        self.send_frame(self.broadcast, Self::frame(npdu, &[], true, &[]))
            .await
    }

    async fn send_broadcast_with_data_attributes(
        &self,
        npdu: &[u8],
        data_attributes: &[DataAttribute],
    ) -> Result<(), Error> {
        self.send_frame(
            self.broadcast,
            Self::frame(npdu, &[], true, data_attributes),
        )
        .await
    }

    fn local_mac(&self) -> &[u8] {
        if !self.started
            && let Some(mac) = &self.mac_until_started
        {
            return mac;
        }
        match (&self.local_mac, &self.inner) {
            (Some(mac), _) => mac,
            (None, Some(inner)) => inner.local_mac(),
            (None, None) => &[1],
        }
    }

    fn local_receive_apdu_capacity(&self) -> u16 {
        self.refresh_inner_limits();
        match (self.shared.settings().receive_capacity, &self.inner) {
            (Some(set), _) => set,
            (None, Some(inner)) => inner.receive_capacity(),
            (None, None) => 1476,
        }
    }

    fn egress_apdu_limit(&self) -> u16 {
        self.refresh_inner_limits();
        match (self.shared.settings().egress_limit, &self.inner) {
            (Some(set), _) => set,
            (None, Some(inner)) => inner.egress_limit(),
            (None, None) => 1476,
        }
    }

    fn max_npdu(&self) -> NpduLimits {
        if let Some(hook) = &self.hooks.max_npdu {
            return hook();
        }
        self.refresh_inner_limits();
        match (self.shared.settings().max_npdu, &self.inner) {
            (Some(own), _) => own,
            (None, Some(inner)) => inner.max_npdu(),
            (None, None) => NpduLimits::default(),
        }
    }

    fn max_npdu_changes(&self) -> Option<watch::Receiver<NpduLimits>> {
        self.max_npdu_changes
            .clone()
            .or_else(|| self.inner.as_ref().and_then(|i| i.max_npdu_changes()))
    }

    fn link_returns(&self) -> Option<watch::Receiver<u64>> {
        self.link_returns
            .clone()
            .or_else(|| self.inner.as_ref().and_then(|i| i.link_returns()))
    }

    /// The hook, else the broadcast MAC list, else the inner transport's
    /// rule, else `false`.
    fn is_broadcast_mac(&self, mac: &[u8]) -> bool {
        if let Some(hook) = &self.hooks.is_broadcast_mac {
            return hook(mac);
        }
        if !self.broadcast_macs.is_empty() {
            return self.broadcast_macs.iter().any(|b| b.as_slice() == mac);
        }
        self.inner.as_ref().is_some_and(|i| i.is_broadcast_mac(mac))
    }

    /// With an own group rule (a [`TestTransportBuilder::group_mac`] or an
    /// [`on_is_group_destination`](TestTransportBuilder::on_is_group_destination)
    /// hook): `is_broadcast_mac`, one of those MACs, or that hook. Without
    /// one: the inner transport's rule, unless the broadcast rule is the
    /// test's own, which then stands alone.
    fn is_group_destination(&self, mac: &[u8]) -> bool {
        if self.own_group_rule() {
            return self.is_broadcast_mac(mac)
                || self.group_macs.iter().any(|g| g.as_slice() == mac)
                || self
                    .hooks
                    .is_group_destination
                    .as_ref()
                    .is_some_and(|hook| hook(mac));
        }
        match &self.inner {
            Some(inner) if !self.own_broadcast_rule() => inner.is_group_destination(mac),
            _ => self.is_broadcast_mac(mac),
        }
    }

    /// The broadcast and group MAC lists, copied, so the rule never calls a
    /// hook (a hook-only rule gives an empty one); the inner transport's rule
    /// when the test set no broadcast or group rule at all, list or hook.
    fn group_destinations(&self) -> GroupDestinations {
        if let Some(inner) = &self.inner
            && !self.own_group_rule()
            && !self.own_broadcast_rule()
        {
            return inner.group_destinations();
        }
        let macs: Vec<MacAddr> = self
            .broadcast_macs
            .iter()
            .chain(&self.group_macs)
            .cloned()
            .collect();
        GroupDestinations::new(move |mac| macs.iter().any(|g| g.as_slice() == mac))
    }

    fn local_broadcast_destinations(&self) -> GroupDestinations {
        match &self.inner {
            Some(inner) if !self.own_group_rule() && !self.own_broadcast_rule() => {
                inner.local_broadcast_destinations()
            }
            _ => self.group_destinations(),
        }
    }
}

#[cfg(test)]
mod hook_tests;
#[cfg(test)]
mod inner_tests;
#[cfg(test)]
mod tests;
