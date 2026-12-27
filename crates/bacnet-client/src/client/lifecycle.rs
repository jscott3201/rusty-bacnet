use super::dispatch_context::{DispatchContext, InboundApdu, ReplyLink};
use super::dispatch_turn::{Turn, TurnOrder};
use super::receive_end::{LoopEnding, ReceiveEnd, ReceiveEndCell, ReceiveEnding};
use super::seat::{Inbound, Own};
use super::*;
use bacnet_network::layer::ReceivedNetworkControl;
use futures_util::FutureExt;
use futures_util::future::{Map, Shared};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::mpsc::error::TryRecvError;

pub(super) const DEVICE_PURGE_INTERVAL: Duration = Duration::from_secs(300);
/// How long a device stays in the table without an I-Am or an answer to a
/// confirmed request. Rows age by Tokio's clock, so a test's paused time
/// ages them too.
pub(super) const DEVICE_MAX_AGE: Duration = Duration::from_secs(600);

impl ClientConfig {
    pub(super) fn validate_request_settings(&self) -> Result<(), Error> {
        validate_max_apdu_length(self.max_apdu_length)?;
        validate_max_segments(self.max_segments)?;
        if self.segmentation.to_raw() > Segmentation::NO_SEGMENTATION.to_raw() {
            return Err(Error::InvalidConfig(
                Refusal::new(
                    "invalid segmentation {}; expected SEGMENTED_BOTH, SEGMENTED_TRANSMIT, \
                     SEGMENTED_RECEIVE or NO_SEGMENTATION",
                )
                .with_value(u64::from(self.segmentation.to_raw())),
            ));
        }
        self.requests.validate()
    }

    /// Whether this client receives segments: SEGMENTED_BOTH (0) or
    /// SEGMENTED_RECEIVE (2), the values with the low bit clear. Read on
    /// every request's header, so it is one bit test, not a branch; the
    /// build refuses any value past NO_SEGMENTATION (3).
    #[inline(always)]
    pub(super) fn receives_segments(&self) -> bool {
        self.segmentation.to_raw() & 1 == 0
    }

    /// Whether this client transmits segments: SEGMENTED_BOTH (0) or
    /// SEGMENTED_TRANSMIT (1), the values with the second bit clear.
    #[inline(always)]
    pub(super) fn transmits_segments(&self) -> bool {
        self.segmentation.to_raw() & 2 == 0
    }

    /// Refuse a request that needs segments when this client sends none
    /// ([`Self::segmentation`]), before anything is sent. Asked only of a
    /// request too long for one APDU.
    pub(super) fn check_segmented_request(&self) -> Result<(), Error> {
        if self.transmits_segments() {
            Ok(())
        } else {
            Err(bacnet_types::error::SegmentationError::LocalCannotTransmit.into())
        }
    }

    pub(super) fn validate_window(&self) -> Result<(), Error> {
        if !(1..=127).contains(&self.proposed_window_size) {
            return Err(Error::InvalidConfig(
                Refusal::new("invalid proposed-window-size {}; expected 1..=127")
                    .with_value(u64::from(self.proposed_window_size)),
            ));
        }
        Ok(())
    }
}

/// A task the client owns: how to abort it, and its join, which any number
/// of stops can wait on at once through a shared reference (#2637). Nothing
/// is taken out of it, so a stop that is cancelled leaves the join for the
/// next, and a stop beside another waits for the same end. A clone is the
/// same task: the reassembly task's slot hands each stop one.
#[derive(Clone)]
pub(super) struct OwnedTask {
    pub(super) abort: tokio::task::AbortHandle,
    joined: Shared<Map<JoinHandle<()>, Ended>>,
}

/// What a join's result is reduced to: the task ended, however it ended.
type Ended = fn(Result<(), tokio::task::JoinError>);

impl OwnedTask {
    pub(super) fn new(task: JoinHandle<()>) -> Self {
        let ended: Ended = |_| ();
        Self {
            abort: task.abort_handle(),
            joined: task.map(ended).shared(),
        }
    }

    /// Wait until the task has ended and its future has gone.
    pub(super) async fn joined(&self) {
        self.joined.clone().await;
    }
}

/// The tasks a client owns (see [`OwnedTask`]).
pub(super) struct OwnedTasks {
    pub(super) dispatch: OwnedTask,
    /// The local Number work, on a link that takes the Number controls.
    pub(super) number: Option<OwnedTask>,
    /// Purges devices not heard from; see [`spawn_device_purge`].
    pub(super) purge: OwnedTask,
    /// How the receive side ended, once it has (#3160).
    pub(super) receive_end: Arc<ReceiveEndCell>,
}

impl OwnedTasks {
    fn each(&self) -> impl Iterator<Item = &OwnedTask> {
        [
            Some(&self.dispatch),
            self.number.as_ref(),
            Some(&self.purge),
        ]
        .into_iter()
        .flatten()
    }

    fn abort(&self) {
        for task in self.each() {
            task.abort.abort();
        }
    }
}

impl<T: TransportPort> BACnetClient<T> {
    fn abort_owned_tasks(&self) {
        if let Some(tasks) = &self.tasks {
            tasks.abort();
        }
    }

    /// The tasks this client owns, for tests to watch.
    #[cfg(test)]
    pub(super) fn owned_tasks(&self) -> &OwnedTasks {
        self.tasks
            .as_deref()
            .expect("a started client owns its tasks")
    }
}

/// The dispatch loop's network controls, read without waiting: see the
/// [`dispatch_turn`] docs for why they need no waker.
pub(super) struct Controls {
    rx: mpsc::Receiver<ReceivedNetworkControl>,
    pub(super) open: bool,
    /// The layer's ingress sequence when the queue was last found empty.
    drained_at: u64,
}

impl Controls {
    pub(super) fn new(rx: mpsc::Receiver<ReceivedNetworkControl>, admitted: u64) -> Self {
        Self {
            rx,
            open: true,
            drained_at: admitted,
        }
    }

    /// Take a queued control, given the layer's ingress sequence now. It
    /// advances for each control the layer admits, which happens only in
    /// this task's APDU receive, so while it stands where the queue was last
    /// found empty there is nothing to take and the queue isn't read. At
    /// `u64::MAX` it stops advancing, and the queue is read every time.
    pub(super) fn take(&mut self, admitted: u64) -> Option<ReceivedNetworkControl> {
        if !self.open || (admitted == self.drained_at && admitted != u64::MAX) {
            return None;
        }
        match self.rx.try_recv() {
            Ok(control) => Some(control),
            Err(TryRecvError::Empty) => {
                self.drained_at = admitted;
                None
            }
            Err(TryRecvError::Disconnected) => {
                self.open = false;
                None
            }
        }
    }
}

/// What the client's dispatch task owns: where its turns come from, and
/// the client state and channels it hands each one to. Built once by
/// `BACnetClient::assemble`. The fields are in the order the task's body
/// first names them, the order its captures were in when the task was a
/// block inside `assemble`.
struct DispatchTask<S> {
    /// Records the receive side's end for a client with its own link, and
    /// holds the routing-query end, dropped when the task ends, however it
    /// ends (#2612), once the receive end is recorded (#3160). One pointer,
    /// where the routing end was, so the loop's future keeps its shape; a
    /// seated client's seat records its end instead.
    ending: LoopEnding,
    /// Where the APDUs and network controls come from.
    inbound: S,
    /// Requests' cleanups (`TransactionGuard`).
    cleanup_rx: mpsc::UnboundedReceiver<TransactionCleanup>,
    /// Network reports' subscribers.
    network_report_tx: broadcast::Sender<bacnet_network::layer::ReceivedNetworkReport>,
    /// The routing-table queries waiting for their answers.
    routing_query: Arc<routing_table::RoutingQueries>,
    /// The Number owner's queue, on a link that takes the Number controls.
    number_tx: Option<mpsc::Sender<network_number::Received>>,
    /// The routed paths' limits, which network rejects teach.
    routed_path_limits: Arc<RoutedPathLimits>,
    /// Transaction state machine.
    tsm: Arc<SyncMutex<Tsm>>,
    /// SegmentACK routes to the segmented requests being sent.
    seg_ack_senders: Arc<SyncMutex<HashMap<SegAckKey, SegmentAckRoute>>>,
    /// Tests' view of the cleanups applied.
    #[cfg(test)]
    segmented_cleanup: Arc<SegmentedCleanupHook>,
    /// Confirmed requests ignored for coming from a group address.
    group_source_drops: Arc<AtomicU64>,
    /// Event notifications' subscribers.
    event_tx: broadcast::Sender<ReceivedEventNotification>,
    /// Throttle on warnings about APDUs that don't decode.
    decode_warning: Arc<WarnThrottle>,
    /// Discovered-device table.
    device_table: Arc<network_number::Discovery>,
    /// COV notifications' subscribers.
    cov_tx: broadcast::Sender<CovEvent>,
    /// When to acknowledge a confirmed COV notification.
    confirmed_cov_ack_policy: ConfirmedCOVNotificationAckPolicy,
    /// Device events' subscribers.
    device_tx: broadcast::Sender<DeviceEvent>,
    /// Device collision events' subscribers.
    device_collision_tx: broadcast::Sender<DeviceCollisionEvent>,
    /// I-Have answers' subscribers.
    i_have_tx: broadcast::Sender<ReceivedIHave>,
    /// Throttle on warnings about responses refused.
    response_warning: Arc<WarnThrottle>,
    /// The receive-side limits this client puts on the wire.
    response_limits: ResponseLimits,
    /// The device purge, which ends with the loop.
    device_purge: tokio::task::AbortHandle,
}

/// Every [`DEVICE_PURGE_INTERVAL`], drop the devices not heard from in
/// [`DEVICE_MAX_AGE`] and announce each as lost, then each contest that
/// lost a claimant. Beside it, polled in the same task, the checks of the
/// routed paths the dispatch task marked (`route_checks`, #2823): a check's
/// waits never hold a purge back. A task of its own, so the dispatch loop
/// doesn't poll this timer on every turn (#1978 item 8); it ends when the
/// loop does, however the loop ends ([`ReceiveEnding`], #3160), and
/// `stop()` and drop abort both, the checks with it.
fn spawn_device_purge<T: TransportPort + 'static>(
    device_table: Arc<network_number::Discovery>,
    device_tx: broadcast::Sender<DeviceEvent>,
    device_collision_tx: broadcast::Sender<DeviceCollisionEvent>,
    route_checks: route_checks::RouteChecks<T>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let purge = async {
            let mut interval = tokio::time::interval(DEVICE_PURGE_INTERVAL);
            // Tokio intervals tick immediately; consume that tick so purges
            // run on the configured cadence.
            interval.tick().await;
            loop {
                interval.tick().await;
                // The events go out under the table's lock, as a broadcast
                // send never waits. The dispatch task adds a device and
                // announces it in that order, so a device it adds back after
                // this purge is announced after its Lost event, never before.
                let mut table = device_table.lock();
                let purged = table.purge_stale_collect(DEVICE_MAX_AGE);
                for device in purged.lost {
                    let _ = device_tx.send(DeviceEvent {
                        kind: DeviceEventKind::Lost,
                        device,
                    });
                }
                for instance in purged.contested {
                    let _ = device_collision_tx.send(DeviceCollisionEvent::of(&table, instance));
                }
            }
        };
        let checks = route_checks.run(&device_table, (&device_tx, &device_collision_tx));
        tokio::join!(purge, checks);
    })
}

impl<T: TransportPort + 'static> BACnetClient<T> {
    /// Start the client: bind transport, start network layer, spawn dispatch.
    pub async fn start(config: ClientConfig, transport: T) -> Result<Self, Error> {
        Self::start_with_options(config, transport, ClientOptions::default()).await
    }

    /// Start the client with additional startup options.
    pub async fn start_with_options(
        config: ClientConfig,
        transport: T,
        options: ClientOptions,
    ) -> Result<Self, Error> {
        config.validate_request_settings()?;
        // `config.max_apdu_length` stays the configured maximum: each request
        // takes the minimum with the transport's live limit, so it follows a
        // limit that rises after start as well as one that falls (#2086).
        // These checks only refuse a transport that leaves no APDU bucket.
        let _bucket =
            cap_max_apdu_to_transport(config.max_apdu_length, transport.egress_apdu_limit())?;
        config.validate_window()?;
        options.validate()?;
        let number = options.network_number;
        number.fits_port(transport.attached_networks())?;

        let mut network = NetworkLayer::new(transport);
        // A given number is the client's before the link starts, so no send
        // and no answer goes without it (#3157).
        network.local_network_number().publish(number.held());
        let (network_control_rx, control_drops) =
            network.enable_network_control_receiver_counting_drops()?;
        let apdu_rx = network.start().await?;
        let _bucket = cap_max_apdu_to_transport(
            config.max_apdu_length,
            network.transport().egress_apdu_limit(),
        )?;
        let coordinator = Arc::new(OutboundTransactionCoordinator::new());
        let inbound = Own::new(Arc::new(network), apdu_rx, network_control_rx);
        Ok(Self::assemble(
            config,
            options,
            inbound,
            coordinator,
            Some(control_drops),
        ))
    }

    /// Build the client on a started network layer: its state, its dispatch
    /// task and its Number work. `inbound` is where its APDUs and controls
    /// come from: its own layer's receivers, or a seat's queues (#2617).
    /// `control_drops` counts the controls its own layer's queue turned
    /// away; `None` for a seat, which can't read its node's. Nothing here
    /// waits, and the caller has checked `config` and `options`.
    pub(super) fn assemble<S: Inbound<T>>(
        mut config: ClientConfig,
        options: ClientOptions,
        mut inbound: S,
        coordinator: Arc<OutboundTransactionCoordinator>,
        control_drops: Option<bacnet_network::layer::QueueAdmissionCounters>,
    ) -> Self {
        // A client that takes no segments states no segment count either:
        // settled here once, so no request's header asks.
        if !config.receives_segments() {
            config.max_segments = None;
        }
        let network = Arc::clone(inbound.network());
        let local_mac = MacAddr::from_slice(network.local_mac());
        // On a link that takes the local Number controls, the client asks
        // this network's number on first need, and again when the link comes
        // back while it is still unknown (#2572), unless its options leave
        // the asking to the application or give the number (#3157); nothing
        // goes out at start.
        let numbers = network
            .transport()
            .supports_local_nonrouter_number_controls();
        let source = options.network_number;
        let link_returns = numbers
            .then(|| network.transport().link_returns())
            .flatten()
            .map(|mut returns| {
                returns.mark_unchanged();
                returns
            });

        let mut tsm = new_coordinated_tsm(&config, coordinator);
        if options.request_records.is_some() {
            // Each registration then reaches the client's cold path, which
            // registers it and tells the request's watch (#3149).
            tsm.divert_registrations();
        }
        let tsm = Arc::new(SyncMutex::new(tsm));
        let tsm_dispatch = Arc::clone(&tsm);
        let device_table = Arc::new(network_number::Discovery::new(
            numbers && source.asks_by_itself(),
            S::SEATED,
            network.local_network_number().clone(),
        ));
        let device_table_dispatch = Arc::clone(&device_table);
        inbound.bind(&tsm, &device_table);
        let seat = inbound.seat();
        let (cov_tx, _) = broadcast::channel::<CovEvent>(options.cov_channel_capacity);
        let cov_tx_dispatch = cov_tx.clone();
        let (event_tx, _) =
            broadcast::channel::<ReceivedEventNotification>(options.event_channel_capacity);
        let event_tx_dispatch = event_tx.clone();
        let confirmed_cov_ack_policy = options.confirmed_cov_notification_ack_policy.clone();
        let (device_tx, _) = broadcast::channel::<DeviceEvent>(DEVICE_EVENT_CHANNEL_CAPACITY);
        let device_tx_dispatch = device_tx.clone();
        let (device_collision_tx, _) =
            broadcast::channel::<DeviceCollisionEvent>(DEVICE_EVENT_CHANNEL_CAPACITY);
        let device_collision_tx_dispatch = device_collision_tx.clone();
        // Made ahead of the Number owner, whose router check listens to the
        // reports (#2826).
        let (network_report_tx, _) = broadcast::channel(NETWORK_REPORT_CHANNEL_CAPACITY);
        let network_report_tx_dispatch = network_report_tx.clone();
        let beside_server = !inbound.answers_for_device();
        let routed_path_limits = Arc::new(RoutedPathLimits::new(&config.requests, beside_server));
        let (number_tx, network_number_task) = if numbers {
            let owner = network_number::Owner {
                discovery: Arc::clone(&device_table),
                device_tx: device_tx.clone(),
                collision_tx: device_collision_tx.clone(),
                link_returns,
                waits: bacnet_network::network_number::NumberWaits::for_node(
                    config.requests.apdu_timeout(),
                ),
                reports: network_report_tx.clone(),
                control_drops: control_drops.clone(),
                source,
            };
            let (tx, task) = inbound.spawn_number_owner(owner);
            (Some(tx), Some(task))
        } else {
            (None, None)
        };
        let (i_have_tx, _) = broadcast::channel::<ReceivedIHave>(I_HAVE_CHANNEL_CAPACITY);
        let i_have_tx_dispatch = i_have_tx.clone();
        let (routing_end, routing_ended) = tokio::sync::watch::channel(());
        let routing_query = Arc::new(routing_table::RoutingQueries::new(routing_ended));
        let routing_query_dispatch = Arc::clone(&routing_query);
        let seg_ack_senders: Arc<SyncMutex<HashMap<SegAckKey, SegmentAckRoute>>> =
            Arc::new(SyncMutex::new(HashMap::new()));
        let seg_ack_senders_dispatch = Arc::clone(&seg_ack_senders);
        let (cleanup_tx, cleanup_rx) = mpsc::unbounded_channel::<TransactionCleanup>();
        #[cfg(test)]
        let segmented_cleanup = Arc::new(SegmentedCleanupHook::default());
        #[cfg(test)]
        let segmented_cleanup_dispatch = Arc::clone(&segmented_cleanup);
        let response_limits = ResponseLimits::from_config(&config);
        let routed_path_limits_dispatch = Arc::clone(&routed_path_limits);
        let group_source_request_drops = Arc::new(AtomicU64::new(0));
        let group_source_drops_dispatch = Arc::clone(&group_source_request_drops);
        // One of each per client: a peer's flood of undecodable APDUs, or of
        // responses refused, warns once per interval, the rest at debug
        // (#1950).
        let decode_warning = Arc::new(WarnThrottle::default());
        let response_warning = Arc::new(WarnThrottle::default());
        #[cfg(test)]
        let decode_warning_hook = Arc::clone(&decode_warning);
        #[cfg(test)]
        let response_warning_hook = Arc::clone(&response_warning);

        let route_checks = route_checks::RouteChecks::new(
            Arc::clone(&network),
            Arc::clone(&routed_path_limits),
            network_report_tx.clone(),
            control_drops,
            config.requests.apdu_timeout(),
        );
        let device_purge_task = spawn_device_purge(
            Arc::clone(&device_table),
            device_tx.clone(),
            device_collision_tx.clone(),
            route_checks,
        );
        // Recorded as the dispatch loop ends, or as a seat closes, however
        // the task ends (#3160).
        let receive_end = Arc::new(ReceiveEndCell::new());
        let ending = inbound.ends_with(ReceiveEnding {
            cell: Arc::clone(&receive_end),
            tsm: Arc::clone(&tsm),
            lease_hold: config.requests.apdu_timeout(),
            purge: device_purge_task.abort_handle(),
            routing_end,
        });
        let device_purge = device_purge_task.abort_handle();
        let dispatch_task = tokio::spawn(Self::dispatch_task(DispatchTask {
            ending,
            inbound,
            cleanup_rx,
            network_report_tx: network_report_tx_dispatch,
            routing_query: routing_query_dispatch,
            number_tx,
            routed_path_limits: routed_path_limits_dispatch,
            tsm: tsm_dispatch,
            seg_ack_senders: seg_ack_senders_dispatch,
            #[cfg(test)]
            segmented_cleanup: segmented_cleanup_dispatch,
            group_source_drops: group_source_drops_dispatch,
            event_tx: event_tx_dispatch,
            decode_warning,
            device_table: device_table_dispatch,
            cov_tx: cov_tx_dispatch,
            confirmed_cov_ack_policy,
            device_tx: device_tx_dispatch,
            device_collision_tx: device_collision_tx_dispatch,
            i_have_tx: i_have_tx_dispatch,
            response_warning,
            response_limits,
            device_purge,
        }));

        // Shared: each paced request's guard keeps the pacer it reports to.
        let pacer = Arc::new(
            pacing::RequestPacer::new(config.requests.min_request_interval())
                .recording(options.request_records.is_some()),
        );
        // On a seat, the node aborts these tasks when it stops, and takes
        // another client as soon as this one, which alone keeps the pacer,
        // is dropped (#2617).
        if let Some(seat) = seat {
            seat.abort_on_stop(dispatch_task.abort_handle());
            seat.abort_on_stop(device_purge_task.abort_handle());
            if let Some(task) = &network_number_task {
                seat.abort_on_stop(task.abort_handle());
            }
            let alive: Arc<dyn std::any::Any + Send + Sync> = pacer.clone();
            seat.alive_while(Arc::downgrade(&alive));
        }
        Self {
            config,
            network,
            tsm,
            device_table,
            cov_tx,
            event_tx,
            device_tx,
            device_collision_tx,
            i_have_tx,
            network_report_tx,
            routing_query,
            tasks: Some(Box::new(OwnedTasks {
                dispatch: OwnedTask::new(dispatch_task),
                number: network_number_task.map(OwnedTask::new),
                purge: OwnedTask::new(device_purge_task),
                receive_end,
            })),
            seg_ack_senders,
            cleanup_tx,
            #[cfg(test)]
            segmented_post_wait_cleanup: Arc::new(SegmentedPostWaitCleanupHook::default()),
            #[cfg(test)]
            segmented_cleanup,
            #[cfg(test)]
            decode_warning: decode_warning_hook,
            #[cfg(test)]
            response_warning: response_warning_hook,
            local_mac,
            routed_path_limits,
            group_source_request_drops,
            pacer,
            outcomes: options.request_records,
        }
    }

    /// The client's dispatch task: take each turn, a network control, a
    /// request's cleanup or a received APDU, as [`TurnOrder`] orders them,
    /// and handle it before taking the next, until the receive queue or
    /// the cleanup channel closes. Moved as it stood from `assemble`
    /// (#2558), reaching what it captured through `task`.
    ///
    /// Not an `async fn`, which would hold `task` twice: the block below
    /// captures it once (#1713).
    #[allow(
        clippy::manual_async_fn,
        reason = "an async fn would hold its moved arguments twice (#1713)"
    )]
    fn dispatch_task<S: Inbound<T>>(
        mut task: DispatchTask<S>,
    ) -> impl Future<Output = ()> + Send + 'static {
        async move {
            // Records the end when this task ends, however it ends (#3160).
            let mut ending = task.ending;
            let mut seg_state: HashMap<SegKey, SegmentedReceiveState> = HashMap::new();
            let mut order = TurnOrder::default();

            loop {
                let turn = std::future::poll_fn(|cx| {
                    task.inbound
                        .poll_turn(&mut order, cx, |cx| task.cleanup_rx.poll_recv(cx))
                })
                .await;
                match turn {
                    Turn::Control(control) => {
                        // Read once; subscribers first, and a broadcast
                        // send never waits.
                        let number = bacnet_network::network_number::NumberControl::parse(&control);
                        network_reports::publish(
                            &task.network_report_tx,
                            &control,
                            number,
                            &task.routing_query.outstanding,
                        );
                        if let Some((tx, parsed)) = task.number_tx.as_ref().zip(number) {
                            if tx.try_send(network_number::Received::now(parsed)).is_err() {
                                // A window open now may have lost an answer
                                // (#2826).
                                task.device_table.asking.turned_away();
                                debug!(
                                    "client Number control queue full or closed; dropping control"
                                );
                            }
                        } else {
                            // Preserve the original envelope and ingress sequence for Reject correlation.
                            // The data link, read here and not kept by the task,
                            // names the router in a reject's error (#2724).
                            let link = task.inbound.network().transport().data_link();
                            task.routed_path_limits
                                .handle_network_control(&task.tsm, control, link)
                                .await;
                        }
                    }
                    Turn::Cleanup(cleanup) => {
                        let Some(cleanup) = cleanup else {
                            break;
                        };
                        // The request's caller dropped it: its transaction
                        // ends, and its invoke ID stays leased while a
                        // frame of it may still go out (#3037).
                        if cleanup.cancel_tsm {
                            task.tsm.lock().end_dropped_transaction(
                                &cleanup.mac,
                                cleanup.invoke_id,
                                &cleanup.owner,
                            );
                        }
                        // Cleanup is provenance-agnostic: drop any reassembly
                        // snapshot for this (mac, invoke) with a matching
                        // owner, regardless of trust context (fail-closed).
                        let found = seg_state
                            .keys()
                            .find(|key| {
                                key.0 == cleanup.mac
                                    && key.1 == cleanup.invoke_id
                                    && seg_state
                                        .get(*key)
                                        .is_some_and(|state| state.owner.same_as(&cleanup.owner))
                            })
                            .cloned();
                        #[cfg(test)]
                        let removed = found.is_some();
                        if let Some(found) = found {
                            seg_state.remove(&found);
                        }
                        if let Some(expected_sender) = cleanup.seg_ack_sender {
                            let key = (cleanup.mac, cleanup.invoke_id);
                            let mut senders = task.seg_ack_senders.lock();
                            if senders.get(&key).is_some_and(|route| {
                                route.owner.same_as(&cleanup.owner)
                                    && route.sender.same_channel(&expected_sender)
                            }) {
                                senders.remove(&key);
                            }
                        }
                        #[cfg(test)]
                        task.segmented_cleanup.record_processed(removed);
                    }
                    Turn::Apdu(received) => {
                        let Some(received) = received else {
                            break;
                        };
                        let network_dispatch = task.inbound.network();
                        match apdu::decode_apdu(received.apdu.clone()) {
                            // Its answer would go back to a group address,
                            // to every node there (#1504).
                            Ok(Apdu::ConfirmedRequest(_))
                                if network_dispatch
                                    .transport()
                                    .is_group_destination(&received.source_mac) =>
                            {
                                task.group_source_drops.fetch_add(1, Ordering::Relaxed);
                                debug!("Ignoring a ConfirmedRequest from a group address");
                            }
                            // Beside a server role, which answers for the
                            // device, only a confirmed COV notification, of
                            // either form, is the client's to answer (#2617).
                            Ok(Apdu::ConfirmedRequest(request))
                                if !task.inbound.answers_for_device()
                                    && !dispatch::seated_client_answers(&request) =>
                            {
                                dispatch::heard_for_the_server(
                                    &task.event_tx,
                                    &received,
                                    &request,
                                    &task.decode_warning,
                                );
                            }
                            Ok(decoded) => {
                                Self::dispatch_apdu(
                                    &DispatchContext {
                                        tsm: &task.tsm,
                                        device_table: &task.device_table,
                                        link: ReplyLink {
                                            network: network_dispatch,
                                            paths: &task.routed_path_limits,
                                        },
                                        cov_tx: &task.cov_tx,
                                        event_tx: &task.event_tx,
                                        confirmed_cov_ack_policy: &task.confirmed_cov_ack_policy,
                                        device_tx: &task.device_tx,
                                        device_collision_tx: &task.device_collision_tx,
                                        i_have_tx: &task.i_have_tx,
                                        seg_ack_senders: &task.seg_ack_senders,
                                        decode_warning: &task.decode_warning,
                                        response_warning: &task.response_warning,
                                    },
                                    &mut seg_state,
                                    InboundApdu {
                                        source_mac: &received.source_mac,
                                        source_network: &received.source_network,
                                        provenance: received.provenance.clone(),
                                        response_route: received.response_route(),
                                        is_group: received.is_group,
                                        reply_tx: received.reply_tx,
                                    },
                                    decoded,
                                    task.response_limits,
                                )
                                .await;
                            }
                            Err(e) => {
                                warn_throttled!(
                                    task.decode_warning,
                                    error = %e,
                                    "Failed to decode received APDU"
                                );
                            }
                        }
                    }
                }
            }
            // The receive queue closed: no device can be heard from again,
            // so the purge ends with the loop, as it did inside it. The link
            // says whether that was asked for (#3160); a seat records its own
            // end as it is dropped with `task`.
            task.device_purge.abort();
            ending.loop_ended(task.inbound.network().transport());
        }
    }

    /// Confirmed requests ignored since start because the link-layer address
    /// they came from is a group destination of the transport
    /// ([`TransportPort::is_group_destination`]), such as a B/IP broadcast or
    /// multicast address (#1504). The answer, such as the acknowledgment of
    /// a confirmed COV notification, would go back to that address and reach
    /// every node in the group, so the request is neither handled nor
    /// answered. No built-in transport hands one up; a custom one can.
    pub fn group_source_request_drops(&self) -> u64 {
        self.group_source_request_drops.load(Ordering::Relaxed)
    }

    /// I-Ams heard since start whose Max APDU Length Accepted is below the
    /// 50 octets every device must accept (Clause 5.2.1.2 (c) and Clause
    /// 12.11.18), on the local network or routed (#3159). Such an I-Am
    /// never takes a usable value from the row at its address: when that
    /// row holds the same instance with 50 octets or more, the row keeps
    /// that value and takes the rest of the I-Am, and when it holds another
    /// instance with such a value, the I-Am changes nothing. So one wrong or
    /// forged I-Am, direct or relayed, no longer stops the requests to a
    /// device that works. A device never heard with a usable value keeps
    /// the claim, and its requests fail before anything is sent, with the
    /// [`Error::InvalidConfig`] that names the limit. Each such I-Am is
    /// logged at debug level with its address and instance.
    pub fn below_minimum_max_apdu_i_ams(&self) -> u64 {
        self.device_table
            .below_minimum_i_ams
            .load(Ordering::Relaxed)
    }

    /// I-Ams dropped since start because the discovery table had no room
    /// for the address they came from (#3253): it held 4,096 addresses and
    /// none was this one, and, for an answer to a Who-Is for one instance,
    /// none of the rows kept for those was left
    /// ([`device_table_full`](Self::device_table_full)). It only grows, and
    /// [`clear_devices`](Self::clear_devices) leaves it as it is.
    ///
    /// Compare it from before a Who-Is with after the wait for its answers.
    /// If it moved, the scan missed something: the I-Am of at least one
    /// device, though not necessarily of one the Who-Is asked. If it didn't
    /// move, a device may still have been missed: its answer can be lost on
    /// the way, or claim a Max APDU below 50 octets, which only the counter
    /// named below counts.
    ///
    /// It counts messages, not devices: one that announces itself again is
    /// counted again. An I-Am that refreshed or took a row isn't counted,
    /// nor is one refused for another reason: it came through another
    /// router than its row's, or it claims a Max APDU Length Accepted below
    /// 50 octets, which
    /// [`below_minimum_max_apdu_i_ams`](Self::below_minimum_max_apdu_i_ams)
    /// counts whether or not there was room. A registration by hand that
    /// found no room is no I-Am: it returns an error
    /// ([`add_device`](Self::add_device), #3248).
    pub fn device_table_drops(&self) -> u64 {
        self.device_table.no_room_i_ams.load(Ordering::Relaxed)
    }

    /// Reject-Message-To-Network messages with reason 4 (message too long)
    /// dropped since start because they could answer a frame of an earlier
    /// request on the same router and network rather than the request
    /// active there (#2651). A request frees its path the moment it ends,
    /// but a frame of it may still draw a reject: when it got no answer,
    /// when its caller dropped it or a send of it failed, and when it was
    /// answered or refused after more than one frame (#3240). For the APDU
    /// timeout times the attempts from its end, a reason 4 therefore fails
    /// a later request on that path only when that request sent a frame at
    /// least as large as the earlier one's largest. A smaller request runs
    /// on to its own answer, retry or timeout, and the reject is counted
    /// here. This clears by itself; see
    /// [`below_minimum_reject_drops`](Self::below_minimum_reject_drops) for
    /// the drop that may need action.
    pub fn too_long_reject_drops(&self) -> u64 {
        self.routed_path_limits.dropped_rejects()
    }

    /// Answers dropped since start because they named a device and one of
    /// its open requests but came by another path than that request took
    /// (#2831): from another station on this link than the router a routed
    /// request went to, or relayed with this network's own number as SNET
    /// for a request sent straight to the device. A routed frame's SNET and
    /// SADR are written by whoever sends it; the link station it comes from
    /// is the part a sender can't choose on most links. So another station
    /// can no longer complete a request by sending the answer itself: such
    /// an answer is neither kept nor answered, and the request waits for
    /// the device's own. A site whose router relays a local device's
    /// answers back onto this network sees those requests time out and
    /// this count rise.
    ///
    /// Only this client's requests are counted, and a relayed answer for a
    /// request sent straight to a device only once the client knows its
    /// network's number. A server's own writes and notifications to a local
    /// device that get only a relayed answer time out with a debug log; a
    /// server counter comes with the server half of #2831.
    ///
    /// Not covered: an answer a station hands to the request's own router,
    /// which relays it back (only that router can tell: this stack's
    /// routers drop one whose source network their table places behind
    /// another port, #2837, but pass one from a network they don't know,
    /// and other vendors' routers relay it as the standard describes); a
    /// request sent by local broadcast
    /// ([`Station::routed_via_local_broadcast`]), which names no router, so
    /// the first answer any station relays completes it; a client on a
    /// router's application port, whose requests the router's own table
    /// routes, so its routed answers have no link hop to check; and B/IPv6,
    /// where a frame's source virtual address is the sender's own claim. A
    /// rise means a station is answering for other devices: one guessing
    /// invoke IDs, a router relaying a local device's answers, or a second
    /// path to a network, which Clause 4.2 rules out.
    pub fn off_path_answer_drops(&self) -> u64 {
        self.routed_path_limits.off_path_answers()
    }

    /// Reason-4 rejects dropped since start because the request they landed
    /// on had sent nothing above 228 octets of NPDU, the smallest size every
    /// router must forward (Table 6-1, #2665). A conforming router never
    /// refuses a frame that small as too long, so the reject belongs to
    /// other traffic, and learning from it would pin the path below any
    /// link's minimum. A rise can also mean a router that really limits the
    /// path below 228 octets: its requests then end by timeout, and the limit
    /// is set by hand with
    /// [`configure_routed_path_max_npdu`](Self::configure_routed_path_max_npdu).
    /// The first drop on each path logs a warning.
    pub fn below_minimum_reject_drops(&self) -> u64 {
        self.routed_path_limits.below_minimum_drops()
    }
    /// Get the client's local MAC address.
    pub fn local_mac(&self) -> &[u8] {
        &self.local_mac
    }

    /// How long a confirmed request waits for its answer before it is sent
    /// again or fails, as the builder set it.
    pub fn apdu_timeout(&self) -> Duration {
        self.config.requests.apdu_timeout()
    }

    /// How many times a confirmed request is sent again before it fails, as
    /// the builder set it.
    pub fn apdu_retries(&self) -> u8 {
        self.config.requests.apdu_retries()
    }

    /// Current BACnet max-APDU bucket advertised by this client.
    ///
    /// Returns `0` if the live transport budget is below the smallest BACnet
    /// max-APDU bucket and a confirmed request would currently fail before
    /// encoding.
    pub fn max_apdu_length(&self) -> u16 {
        max_apdu_bucket_at_or_below(
            self.config
                .max_apdu_length
                .min(self.network.transport().egress_apdu_limit()),
        )
        .unwrap_or(0)
    }

    /// Current APDU payload budget reported by the underlying transport.
    ///
    /// For BACnet/SC this reflects the negotiated hub envelope after connect
    /// and may be lower than the encoded BACnet max-APDU bucket advertised by
    /// the client.
    pub fn transport_max_apdu_length(&self) -> u16 {
        self.network.transport().egress_apdu_limit()
    }

    /// Stop the client, aborting and joining dispatch, the device purge and
    /// local Number work, then stopping its network layer and transport,
    /// whoever else still holds the layer: their sends fail from then on
    /// (#2617). A client on a seat ([`Self::start_on_seat`]) stops only
    /// itself: the node that owns the link stops the transport, and this
    /// client's calls fail once it has.
    ///
    /// Through a shared reference (#2637), so a client shared behind an
    /// `Arc` stops while other holders still have it. A confirmed request
    /// that reaches registration after the stop starts is refused before
    /// anything is sent ([`Error::State`] with [`Lifecycle::Closed`]); one
    /// still waiting for its pacing turn is cut off unsent
    /// ([`Error::RequestCutOff`], `sent: false`). One already registered
    /// loses its transaction at once, as nothing would answer it once
    /// dispatch has gone: it ends cut off (`sent: true`), or with the error
    /// its send returned (the link's stopped error on a standalone client),
    /// and its frame may still go out. Stopping again, or beside
    /// another stop, is safe: each waits for the same tasks to end, the
    /// reassembly task's included. A stop that is cancelled leaves the task
    /// joins it had not finished to the next.
    ///
    /// The invoke IDs of the requests the stop ended are not free at once
    /// (#3024), since a frame may still go out with one. On a seat, where
    /// the node's other roles and its next client lease from the same 256,
    /// each stays taken for one APDU timeout ([`Self::apdu_timeout`]) from
    /// the end of its request, whether or not the stop is awaited to its
    /// end, or until the node's link has stopped if that comes first; a
    /// role that finds none free meanwhile is refused as it is whenever
    /// the pool is used up. The stop ends a request's wait at once, so
    /// its call returns then and that timeout runs from the stop, but for
    /// a request still inside a send, which keeps its ID until the send
    /// has returned and for the timeout after: a request future that is
    /// neither polled nor dropped keeps it until the node stops. A client
    /// with its own link keeps them until that link has stopped.
    pub async fn stop(&self) -> Result<(), Error> {
        // Asked for: recorded before the dispatch task ends, under the
        // TSM's lock the stop closes it in, so a host the record wakes is
        // refused (#3160).
        let held = {
            let mut tsm = self.tsm.lock();
            if let Some(tasks) = &self.tasks {
                tasks.receive_end.set(ReceiveEnd::Stopped);
            }
            tsm.stop_client()
        };
        let seated = self.device_table.asking.seated;
        // On a seat the hold is timed, and is arranged here, before this
        // future first waits: a stop dropped part-way has already left
        // each lease with its request, whose end starts the timer
        // (`tsm::held`). With a link of its own the client keeps
        // them until that link has stopped, or failed to, or until this
        // future is dropped; nobody else leases from its coordinator.
        let _until_the_link_stops = if seated {
            held.release_after(self.config.requests.apdu_timeout());
            None
        } else {
            Some(held)
        };
        if let Some(tasks) = &self.tasks {
            tasks.abort();
            for task in tasks.each() {
                task.joined().await;
            }
        }
        // The segmented requests the client was reassembling end with it.
        // With dispatch gone no new reassembly starts, and every stop waits
        // on the same join; the slot is let go of once the task has ended.
        let reassembly = (self.tsm.lock().request_reassembly.as_ref()).and_then(|r| r.ending());
        if let Some(task) = reassembly {
            task.joined().await;
        }
        self.tsm.lock().request_reassembly = None;
        // On a seat the node owns the network layer and stops it (#2617).
        if seated {
            return Ok(());
        }
        self.network.stop().await
    }
}

impl<T: TransportPort> Drop for BACnetClient<T> {
    fn drop(&mut self) {
        // A runner shares its client's transactions and owns no task: its
        // own request ends with the request's future (#2617).
        if self
            .pacer
            .audit
            .get()
            .is_some_and(super::source_audit::Role::is_runner)
        {
            return;
        }
        if let Some(tasks) = &self.tasks {
            tasks.receive_end.set(ReceiveEnd::Stopped);
        }
        self.abort_owned_tasks();
        let held = self.tsm.try_lock().map(|mut tsm| {
            let held = tsm.cancel_all_transactions();
            tsm.request_reassembly = None;
            held
        });
        // On a seat a frame of a transaction ended here may still be on
        // its way out through the node's link: one the link has queued, or
        // one a request the node runs for this client is sending. The
        // node's other roles lease from the same pool, so the invoke IDs
        // are held as a stop holds them (#3024). A client with its own link
        // shares its pool with nobody: there they go back at once. The
        // TSM's lock is let go of before either.
        if let Some(held) = held
            && self.device_table.asking.seated
        {
            held.release_after(self.config.requests.apdu_timeout());
        }
    }
}

#[cfg(test)]
#[path = "shared_stop_tests.rs"]
mod shared_stop_tests;
