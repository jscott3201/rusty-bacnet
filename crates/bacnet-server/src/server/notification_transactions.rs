use std::collections::HashMap;
use std::fmt;
use std::future::{Future, poll_fn};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

use bacnet_encoding::apdu::Apdu;
use bacnet_encoding::npdu::NpduAddress;
use bacnet_endpoint_core::coordinator::{
    Admission, AdmissionKind, AdmissionOutcome, CanonicalPeer, LeaseMetadata, LeaseOwner,
    LeaseToken, OutboundTransactionCoordinator, ReserveError, Room,
};
use bacnet_objects::audit::AuditReporterStatus;
use bacnet_transport::warn_throttle::WarnThrottle;
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::{Error, Lifecycle, RemoteError};
use bacnet_types::primitives::{BACnetTimeStamp, ObjectIdentifier};
use bacnet_types::sync::MutexExt;
use tokio::sync::oneshot;
use tokio::task::{JoinError, JoinSet};

use super::event_recipient_route::ConfirmedRecipientRoute;
use super::{CommState, CovAckResult};

/// Audit deliveries in flight at once: the device's reports, peer
/// batches' forwards and held records' forwards share them.
const AUDIT_PERMITS: usize = 64;

/// Permits a held record's forward leaves free (#3088), so the writes
/// mandatory audit covers and the other deliveries are never starved by
/// a long run of held records.
pub(super) const AUDIT_RESERVE: usize = AUDIT_PERMITS / 2;

#[path = "notification_attempts.rs"]
mod attempts;
pub use attempts::run_notification_worker;
pub(super) use attempts::{
    Attempt, AttemptsEnd, InitiationRestricted, run_attempts, run_notification_under_dcc,
};

#[cfg(test)]
#[path = "notification_worker_owner_tests.rs"]
mod notification_worker_owner_tests;

/// Why [`NotificationTransactions::reserve`] leased no invoke ID.
#[derive(Debug)]
pub enum NotificationReserveError {
    /// The pool has closed: its server is stopping or gone.
    Closed,
    /// The coordinator refused the lease.
    Coordinator(ReserveError),
    /// The pool's state was poisoned by a panic under its lock.
    StatePoisoned,
}

impl fmt::Display for NotificationReserveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => formatter.write_str("notification transaction adapter is closed"),
            Self::Coordinator(error) => error.fmt(formatter),
            Self::StatePoisoned => {
                formatter.write_str("notification transaction state is poisoned")
            }
        }
    }
}

/// How a confirmed notification's worker ([`run_notification_worker`])
/// ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationWorkerResult {
    /// The recipient acknowledged it.
    Ack,
    /// The peer's Error, Reject or Abort, with what it said.
    Error(RemoteError),
    /// Every attempt timed out, or no attempt could be sent.
    Exhausted,
    /// The pool closed before an answer came.
    Closed,
}

struct NotificationState {
    closed: bool,
    pending: HashMap<LeaseToken, oneshot::Sender<CovAckResult>>,
    /// The event notifications waiting for an invoke ID, first-come (#2563).
    waiters: waiters::Waiters,
    /// The stations a binding check counts the answers of (#2825).
    listening: answer_listeners::Listening,
}

/// The pool a server's confirmed notifications lease their invoke IDs and
/// run their workers from, with the Audit deliveries' permits and failure
/// queues. On a node's seat it leases from the node's coordinator, and the
/// node's source Audit sends through it too, so the server completes and
/// joins those records (#2617).
pub struct NotificationTransactions {
    pub(super) audit_batch:
        std::sync::OnceLock<std::sync::Weak<super::audit_batch_queue::AuditBatchQueue>>,
    pub(super) application_sealed: std::sync::atomic::AtomicBool,
    pub(super) audit_routes: std::sync::OnceLock<Arc<super::audit_recipient_routes::AuditRoutes>>,
    core: Arc<NotificationCore>,
    workers: Mutex<NotificationWorkers>,
    audit_permits: Arc<tokio::sync::Semaphore>,
    pub(super) audit_association:
        std::sync::OnceLock<Arc<bacnet_objects::audit::TargetAuditAssociation>>,
    audit_failures: std::sync::OnceLock<Vec<ReporterFailureQueue>>,
    /// Where the requests the server's runs make in other devices wait, so
    /// they take a bounded share of the invoke IDs leased here.
    run_slots: crate::command_lists::RemoteSlots,
    /// Each destination's event notifications waiting to go out in order,
    /// each lane drained by a task of its own (#2537). Made on first use (a
    /// push, or the seal at `stop()` or the drop), so a server that sends no
    /// event notification allocates nothing for them.
    pub(super) event_lanes: std::sync::OnceLock<Box<super::event_send::LaneState>>,
    /// How many times a confirmed event notification is sent again: the
    /// server's [`super::ServerConfig::notification_retries`], set at start.
    retries: std::sync::atomic::AtomicU8,
    /// The throttle on the warning for a request to another device (a
    /// Channel's or Command's write or read) the server doesn't start
    /// because the device is bound at a broadcast or group form on another
    /// network (#2732). Event and COV notifications have their own.
    pub(super) remote_request_warning: WarnThrottle,
}

type ReporterFailureQueue = (
    Arc<AuditReporterStatus>,
    AuditFailureQueue<Arc<ConfirmedRecipientRoute>>,
);

#[derive(Default)]
struct NotificationWorkers {
    audit_owner: Option<std::sync::Weak<bacnet_objects::database::AuditOwnership>>,
    closed: bool,
    tasks: JoinSet<()>,
    waiter: Option<Waker>,
}

struct AuditWorkerWake(Option<std::sync::Weak<super::audit_batch_queue::AuditBatchQueue>>);
impl Drop for AuditWorkerWake {
    fn drop(&mut self) {
        if let Some(queue) = self.0.as_ref().and_then(std::sync::Weak::upgrade) {
            queue.changed.notify_one();
        }
    }
}

// Operations retain transaction state, never the owner of their JoinSet.
// Lock order: `state`, then the coordinator's (a leaf).
struct NotificationCore {
    /// The pool these transactions lease from: the server's own, or on a
    /// node's seat the node's, whose reserves decide how much of it the
    /// server may hold (#2617).
    coordinator: Arc<OutboundTransactionCoordinator>,
    /// Pending answers, waiters and the closed flag. It fails closed when a
    /// panic poisoned it (#2559): every user then treats the adapter as
    /// closed, as the coordinator it leases from does, so nothing acts on
    /// an answer, lease or waiter a half-done update left.
    state: Mutex<NotificationState>,
}

#[path = "notification_room.rs"]
mod room;

#[path = "notification_waiters.rs"]
mod waiters;

#[path = "answer_listeners.rs"]
mod answer_listeners;
pub(super) use answer_listeners::AnswerListener;

pub(super) type NotificationReservation = (NotificationOperation, oneshot::Receiver<CovAckResult>);

#[path = "audit_failure_queue.rs"]
mod audit_failure_queue;
pub use audit_failure_queue::{
    AuditFailureBatch, AuditFailureContext, AuditFailureQueue, AuditFailureTicket,
    AuditFailureWorker,
};

impl NotificationTransactions {
    pub(super) fn install_target_audit(
        &self,
        association: Arc<bacnet_objects::audit::TargetAuditAssociation>,
    ) {
        let budget = Arc::new(tokio::sync::Semaphore::new(256));
        let queues = association
            .reporters()
            .iter()
            .map(|(_, status)| {
                (
                    Arc::clone(status),
                    AuditFailureQueue::target(
                        Arc::clone(&budget),
                        status.configuration_epoch(),
                        status.auditing_failure_epoch().is_some(),
                    ),
                )
            })
            .collect();
        assert!(self.audit_failures.set(queues).is_ok());
        assert!(self.audit_association.set(association).is_ok());
    }
    pub(super) fn audit_failure_queue(
        &self,
        status: &Arc<AuditReporterStatus>,
    ) -> Option<&AuditFailureQueue<Arc<ConfirmedRecipientRoute>>> {
        self.audit_failures
            .get()?
            .iter()
            .find(|(current, _)| Arc::ptr_eq(current, status))
            .map(|(_, queue)| queue)
    }
    pub(super) fn audit_recipient_changed(&self) {
        if let Some(queues) = self.audit_failures.get() {
            for (_, queue) in queues {
                queue.recipient_changed();
            }
        }
    }

    pub(super) fn audit_idle(&self) -> bool {
        self.audit_permits.available_permits() == AUDIT_PERMITS
            && self
                .audit_failures
                .get()
                .into_iter()
                .flatten()
                .all(|(_, q)| !q.has_pending())
    }
    /// Admit one Audit delivery: a permit from the pool's share of Audit
    /// deliveries in flight at once, or the error when none is free.
    pub fn try_admit_audit(
        &self,
    ) -> Result<tokio::sync::OwnedSemaphorePermit, tokio::sync::TryAcquireError> {
        Arc::clone(&self.audit_permits).try_acquire_owned()
    }

    /// Admit one Audit delivery that must leave room for the rest (#3088):
    /// a held Audit Log record's forward, which may come many at once. It
    /// is admitted only while half the pool stays free after it, so the
    /// writes mandatory audit covers, the device's own reports and peer
    /// batches' forwards still find permits. `None` takes nothing: the
    /// reserve is checked before a permit is taken, so at the reserve no
    /// admission is held even for a moment, and again after, for two held
    /// forwards that took the last permit above it at once (the one that
    /// lost gives its permit back).
    pub(super) fn try_admit_audit_above_reserve(
        &self,
    ) -> Option<tokio::sync::OwnedSemaphorePermit> {
        if self.audit_permits.available_permits() <= AUDIT_RESERVE {
            return None;
        }
        let permit = self.try_admit_audit().ok()?;
        (self.audit_permits.available_permits() >= AUDIT_RESERVE).then_some(permit)
    }

    /// A pool with a coordinator of its own: a server on its own link.
    pub(crate) fn new() -> Arc<Self> {
        Self::with_coordinator(Arc::new(OutboundTransactionCoordinator::new()))
    }

    /// Lease from `coordinator`: a node's pool, on a seat or for a node's
    /// source Audit, whose reserves (#2617) decide how much of it these
    /// transactions may hold.
    pub(crate) fn with_coordinator(coordinator: Arc<OutboundTransactionCoordinator>) -> Arc<Self> {
        Arc::new(Self {
            audit_batch: std::sync::OnceLock::new(),
            application_sealed: std::sync::atomic::AtomicBool::new(false),
            audit_routes: std::sync::OnceLock::new(),
            core: Arc::new(NotificationCore {
                coordinator,
                state: Mutex::new(NotificationState {
                    closed: false,
                    pending: HashMap::new(),
                    waiters: waiters::Waiters::default(),
                    listening: answer_listeners::Listening::default(),
                }),
            }),
            workers: Mutex::new(NotificationWorkers::default()),
            audit_permits: Arc::new(tokio::sync::Semaphore::new(AUDIT_PERMITS)),
            audit_association: std::sync::OnceLock::new(),
            audit_failures: std::sync::OnceLock::new(),
            run_slots: crate::command_lists::RemoteSlots::default(),
            event_lanes: std::sync::OnceLock::new(),
            retries: std::sync::atomic::AtomicU8::new(super::DEFAULT_APDU_RETRIES),
            remote_request_warning: WarnThrottle::default(),
        })
    }

    /// Take the server's [`super::ServerConfig::notification_retries`], once,
    /// at start (#2617).
    pub(super) fn set_retries(&self, retries: u8) {
        self.retries
            .store(retries, std::sync::atomic::Ordering::Relaxed);
    }

    /// How many times a confirmed event notification is sent again.
    pub(super) fn retries(&self) -> u8 {
        self.retries.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Where the requests the server's runs make in other devices wait
    /// (`crate::command_lists::RemoteSlots`).
    pub(super) fn run_slots(&self) -> &crate::command_lists::RemoteSlots {
        &self.run_slots
    }

    /// Hold `owner` alive while any worker of this pool runs, so the Audit
    /// ownership a node's source Audit holds outlives its deliveries.
    pub fn set_audit_owner(&self, owner: &Arc<bacnet_objects::database::AuditOwnership>) {
        self.workers.locked().audit_owner = Some(Arc::downgrade(owner));
    }
    pub(super) fn audit_owner_lease(
        &self,
    ) -> Option<Arc<bacnet_objects::database::AuditOwnership>> {
        self.workers
            .locked()
            .audit_owner
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
    }
    /// Seal `owner` under the workers' lock, so no Audit change commits
    /// beside the seal: [`Self::commit_audit`] takes the same lock.
    pub fn seal_audit_owner(&self, owner: &bacnet_objects::database::AuditOwnership) {
        let _workers = self.workers.locked();
        owner.seal();
    }
    // Silent changes still serialize with sealing/close, but have no runtime or
    // worker requirement. The closure rechecks the concrete owner's active state.
    pub(super) fn commit_audit_without_worker(
        &self,
        commit: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let workers = self.workers.locked();
        if workers.closed {
            return Err(owner_closed());
        }
        commit()
    }

    /// Commit one Audit change and spawn its delivery: `prepare_commit`
    /// runs under the workers' lock, so no seal or close comes between the
    /// change and its delivery task, and returns that task. Refused with no
    /// Tokio runtime, and once the pool has closed.
    pub fn commit_audit<F: Future<Output = ()> + Send + 'static>(
        &self,
        prepare_commit: impl FnOnce() -> Result<F, Error>,
    ) -> Result<(), Error> {
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| Error::unsupported("Audit changes require a Tokio runtime"))?;
        let mut workers = self.workers.locked();
        if workers.closed {
            return Err(owner_closed());
        }
        let task = prepare_commit()?;
        let owner = workers
            .audit_owner
            .as_ref()
            .and_then(std::sync::Weak::upgrade);
        let wake = AuditWorkerWake(self.audit_batch.get().cloned());
        workers.tasks.spawn_on(
            async move {
                let _wake = wake;
                let _owner = owner;
                task.await;
            },
            &handle,
        );
        let waiter = workers.waiter.take();
        drop(workers);
        if let Some(waiter) = waiter {
            waiter.wake();
        }
        Ok(())
    }

    /// Run `task` as one of the owner's workers: `false`, with `task`
    /// dropped unpolled, once the owner has closed.
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) -> bool {
        let mut workers = self.workers.locked();
        if workers.closed {
            // A rejected future may own an operation and resource guards.
            drop(workers);
            drop(task);
            return false;
        }
        let owner = workers
            .audit_owner
            .as_ref()
            .and_then(std::sync::Weak::upgrade);
        let wake = AuditWorkerWake(self.audit_batch.get().cloned());
        workers.tasks.spawn(async move {
            let _wake = wake;
            let _owner = owner;
            task.await;
        });
        let waiter = workers.waiter.take();
        drop(workers);
        if let Some(waiter) = waiter {
            waiter.wake();
        }
        true
    }

    /// Seal the event notification lanes (#2537), dropping what they hold,
    /// and abort and join their tasks: once this returns, no lane sends
    /// anything more.
    pub(super) async fn shut_lanes(&self) {
        super::event_send::lanes(self).seal();
        super::event_send::join_sealed(self).await;
    }

    /// Test hook: abort every worker, as a crash would, leaving the owner
    /// open for new ones.
    #[cfg(test)]
    pub(crate) fn abort_workers(&self) {
        self.workers.lock().unwrap().tasks.abort_all();
    }

    /// Close the pool: no lease, permit or worker is taken from now on,
    /// the Audit batch queue closes, and every running worker is aborted.
    pub(crate) fn close(&self) {
        self.audit_permits.close();
        if let Some(queue) = self.audit_batch.get().and_then(std::sync::Weak::upgrade) {
            drop(queue.close());
        }
        let mut workers = self.workers.locked();
        // Serialize worker registration with transaction sealing. Reservation
        // uses only the core; no future can bypass closed worker admission.
        self.core.close();
        workers.closed = true;
        workers.tasks.abort_all();
        let waiter = workers.waiter.take();
        drop(workers);
        if let Some(waiter) = waiter {
            waiter.wake();
        }
    }

    /// Dispatch is the sole consumer until joined by stop. An empty open set
    /// waits for producer admission, including when ingress is idle. Cancelling
    /// this future retains every outstanding join in the owner.
    pub(crate) async fn join_next(&self) -> Option<Result<(), JoinError>> {
        poll_fn(|cx| {
            let mut workers = self.workers.locked();
            match workers.tasks.poll_join_next(cx) {
                Poll::Ready(None) if !workers.closed => {
                    workers.waiter = Some(cx.waker().clone());
                    Poll::Pending
                }
                result => result,
            }
        })
        .await
    }

    /// Log a worker's join result from [`Self::join_next`] when the worker
    /// failed other than by being cancelled.
    pub(crate) fn observe(result: Option<Result<(), JoinError>>) {
        if let Some(Err(error)) = result
            && !error.is_cancelled()
        {
            tracing::warn!(%error, "Confirmed notification worker failed");
        }
    }

    /// Lease an invoke ID for one confirmed notification to `peer`: the
    /// operation, and the receiver its answer arrives on.
    pub fn reserve(
        &self,
        peer: CanonicalPeer,
        service_choice: ConfirmedServiceChoice,
    ) -> Result<(NotificationOperation, oneshot::Receiver<CovAckResult>), NotificationReserveError>
    {
        self.core
            .reserve(LeaseMetadata::notification(peer, service_choice))
    }

    /// Poison the transaction state, as a panic under its lock would, for
    /// tests of a state that can lease no invoke ID at all.
    #[cfg(test)]
    pub(super) fn poison_state_for_test(self: &Arc<Self>) {
        let transactions = Arc::clone(self);
        let _ = std::thread::spawn(move || {
            let _held = transactions.core.state.lock().unwrap();
            panic!("poison the notification state");
        })
        .join();
    }

    /// Lease every invoke ID to another peer, for tests that need none
    /// free.
    #[cfg(test)]
    pub(super) fn lease_every_invoke_id(&self) -> Vec<NotificationReservation> {
        (0..256)
            .map(|_| {
                self.reserve(
                    canonical_direct_peer(&[1]),
                    ConfirmedServiceChoice::CONFIRMED_EVENT_NOTIFICATION,
                )
                .expect("a free invoke ID")
            })
            .collect()
    }

    /// Lease an invoke ID for a read this server sends, answered by an
    /// unsegmented ComplexAck whose service data reaches the receiver
    /// ([`LeaseMetadata::server_read`]).
    pub(super) fn reserve_read(
        &self,
        peer: CanonicalPeer,
        service_choice: ConfirmedServiceChoice,
    ) -> Result<NotificationReservation, NotificationReserveError> {
        self.core
            .reserve(LeaseMetadata::server_read(peer, service_choice))
    }

    /// Admit and complete one terminal answer to a notification lease.
    /// `local_network` is this device's known network number, if any: an
    /// answer relayed with it as SNET matches only a lease reserved for that
    /// routed form while the number was unknown, never one keyed to its
    /// SADR's MAC
    /// ([`OutboundTransactionCoordinator::admit_from_source`], #2831).
    pub(crate) fn admit_terminal(
        &self,
        immediate_source: &[u8],
        routed_source: Option<&NpduAddress>,
        local_network: Option<u16>,
        apdu: &Apdu,
    ) -> bool {
        self.core
            .admit_terminal(immediate_source, routed_source, local_network, apdu)
    }

    /// Answers to this pool's routed requests refused for arriving through
    /// another station than the request's attempt went to (#2831); zero
    /// once the pool is poisoned.
    pub(super) fn off_path_answers(&self) -> u64 {
        self.core.coordinator.off_path_answers().unwrap_or(0)
    }

    /// Completes one already-admitted terminal: the shared coordinator's
    /// `admit` owns the exact-once claim; this releases the exact lease
    /// without admitting again. The pool's own path is
    /// [`Self::admit_terminal`]; tests check the step alone.
    #[cfg(test)]
    pub(crate) fn complete_pre_admitted(&self, admission: Admission, apdu: &Apdu) -> bool {
        self.core.complete_pre_admitted(admission, apdu)
    }

    /// Per-delivery tasks are idle; the one supervised target scheduler may remain.
    #[cfg(test)]
    pub(super) fn delivery_workers_idle(&self) -> bool {
        let queue = self.audit_batch.get().and_then(std::sync::Weak::upgrade);
        let scheduler = usize::from(queue.as_ref().is_some_and(|queue| !queue.stopped()));
        self.workers.lock().unwrap().tasks.len() == scheduler
            && self.audit_idle()
            && queue.is_none_or(|queue| queue.empty())
    }
    #[cfg(test)]
    pub(super) fn workers_empty(&self) -> bool {
        self.workers.lock().unwrap().tasks.is_empty()
    }

    #[cfg(test)]
    pub(super) fn audit_resources(&self) -> (bool, u64, usize) {
        let (owned, count) = self.audit_failures.get().into_iter().flatten().fold(
            (false, 0u64),
            |(owned, count), (_, queue)| {
                let (current_owned, current_count) = queue.resources();
                (owned || current_owned, count.saturating_add(current_count))
            },
        );
        (owned, count, self.audit_permits.available_permits())
    }

    #[cfg(test)]
    pub(super) fn active_count(&self) -> usize {
        self.core.coordinator.active_count().unwrap_or(usize::MAX)
    }

    #[cfg(test)]
    pub(super) fn is_closed(&self) -> bool {
        self.core
            .state
            .lock()
            .map(|state| state.closed)
            .unwrap_or(true)
    }

    #[cfg(test)]
    pub(super) fn release_token_for_test(&self, token: LeaseToken) {
        self.core.release(token);
    }

    /// Take the lease's answer slot and complete its lease as an arriving
    /// answer does, leaving the caller to send that answer when it chooses.
    #[cfg(test)]
    pub(super) fn claim_answer_for_test(&self, token: LeaseToken) -> oneshot::Sender<CovAckResult> {
        let sender = self.core.state.lock().unwrap().pending.remove(&token);
        let _ = self.core.coordinator.complete(token);
        sender.expect("an armed answer slot")
    }
}

impl NotificationCore {
    /// Lease an invoke ID now, without waiting ([`Self::lease`]).
    pub(super) fn reserve(
        self: &Arc<Self>,
        metadata: LeaseMetadata,
    ) -> Result<NotificationReservation, NotificationReserveError> {
        self.lease(metadata, None)
    }

    pub(super) fn admit_terminal(
        &self,
        immediate_source: &[u8],
        routed_source: Option<&NpduAddress>,
        local_network: Option<u16>,
        apdu: &Apdu,
    ) -> bool {
        let admitted = self.coordinator.admit_from_source(
            immediate_source,
            routed_source,
            local_network,
            apdu,
        );
        let admission = match admitted {
            Ok(AdmissionOutcome::Admitted(admission))
                if admission.kind() == AdmissionKind::Terminal =>
            {
                admission
            }
            Ok(_) | Err(_) => return false,
        };

        self.complete_pre_admitted(admission, apdu)
    }

    pub(super) fn complete_pre_admitted(&self, admission: Admission, apdu: &Apdu) -> bool {
        if admission.kind() != AdmissionKind::Terminal
            || admission.metadata().owner() != LeaseOwner::Notification
        {
            return false;
        }
        let token = admission.token();
        let result = match apdu {
            Apdu::SimpleAck(pdu)
                if pdu.invoke_id == token.invoke_id()
                    && pdu.service_choice == admission.metadata().service_choice() =>
            {
                CovAckResult::Ack
            }
            // Only a read lease admits one, unsegmented (#1342).
            Apdu::ComplexAck(pdu)
                if !pdu.segmented
                    && pdu.invoke_id == token.invoke_id()
                    && pdu.service_choice == admission.metadata().service_choice() =>
            {
                CovAckResult::Data(pdu.service_ack.clone())
            }
            // What the refusal said goes to the waiting worker (#1323).
            Apdu::Error(pdu) if pdu.invoke_id == token.invoke_id() => {
                CovAckResult::Error(pdu.remote_error())
            }
            Apdu::Reject(pdu) if pdu.invoke_id == token.invoke_id() => {
                CovAckResult::Error(pdu.remote_error())
            }
            Apdu::Abort(pdu) if pdu.invoke_id == token.invoke_id() => {
                CovAckResult::Error(pdu.remote_error())
            }
            _ => return false,
        };
        // lock-poison: fail-closed (poisoned acts closed; the request times out)
        let sender = match self.state.lock() {
            Ok(mut state) => {
                let sender = state.pending.remove(&token);
                if sender.is_some() {
                    state.listening.answered(admission.metadata().peer());
                }
                sender
            }
            Err(_) => None,
        };
        let Some(sender) = sender else {
            return false;
        };

        let _ = self.coordinator.complete(token);
        let _ = sender.send(result);
        true
    }

    pub(super) fn close(&self) {
        // lock-poison: fail-closed (poisoned: returns without waking parked waiters)
        let (pending, waiters) = match self.state.lock() {
            Ok(mut state) => {
                if state.closed {
                    return;
                }
                state.closed = true;
                let waiters = state.waiters.wake_all();
                (state.pending.drain().collect::<Vec<_>>(), waiters)
            }
            Err(_) => return,
        };

        waiters.into_iter().for_each(Waker::wake);
        for (token, sender) in pending {
            drop(sender);
            let _ = self.coordinator.cancel(token);
        }
    }

    fn rearm(&self, token: LeaseToken) -> Result<oneshot::Receiver<CovAckResult>, Rearm> {
        let (sender, receiver) = oneshot::channel();
        // lock-poison: fail-closed (poisoned acts closed)
        let Ok(mut state) = self.state.lock() else {
            return Err(Rearm::Closed);
        };
        if state.closed {
            return Err(Rearm::Closed);
        }
        // Only an answer takes the sender out while the adapter is open.
        let Some(pending) = state.pending.get_mut(&token) else {
            return Err(Rearm::Claimed);
        };
        *pending = sender;
        Ok(receiver)
    }

    /// Take the sender back from the pending answers: whether it was still
    /// there, rather than taken by an answer or by closing.
    fn withdraw(&self, token: LeaseToken) -> bool {
        // lock-poison: fail-closed (poisoned acts closed; sender kept)
        self.state
            .lock()
            .map_or(true, |mut state| state.pending.remove(&token).is_some())
    }

    /// A poisoned coordinator records nothing; it admits nothing either.
    fn route_through(&self, token: LeaseToken, station: Option<&[u8]>) {
        let _ = self.coordinator.route_through(token, station);
    }

    fn release(&self, token: LeaseToken) {
        // lock-poison: fail-closed (poisoned acts closed; lease still released)
        if let Ok(mut state) = self.state.lock() {
            state.pending.remove(&token);
        }
        let _ = self.coordinator.release(token);
    }

    fn cancel(&self, token: LeaseToken) {
        // lock-poison: fail-closed (poisoned acts closed; lease still cancelled)
        if let Ok(mut state) = self.state.lock() {
            state.pending.remove(&token);
        }
        let _ = self.coordinator.cancel(token);
    }
}

impl Drop for NotificationTransactions {
    fn drop(&mut self) {
        self.close();
    }
}

/// One confirmed request's lease from a [`NotificationTransactions`] pool:
/// its invoke ID, until an answer completes it. Dropped before then, it
/// cancels the lease.
pub struct NotificationOperation {
    transactions: Arc<NotificationCore>,
    token: LeaseToken,
    active: bool,
}

impl NotificationOperation {
    /// The invoke ID the request is sent with.
    pub fn invoke_id(&self) -> u8 {
        self.token.invoke_id()
    }

    fn rearm(&self) -> Result<oneshot::Receiver<CovAckResult>, Rearm> {
        self.transactions.rearm(self.token)
    }

    fn withdraw(&self) -> bool {
        self.transactions.withdraw(self.token)
    }

    /// Record the router this request's next attempt goes through, before
    /// it is sent (#2831): only an answer arriving from that station then
    /// completes it ([`OutboundTransactionCoordinator::route_through`]).
    /// `None` for an attempt sent with the link's broadcast address, whose
    /// answer any router may carry. A request to a station on this link
    /// records nothing: its answer is matched by that station's own address.
    pub fn route_through(&self, station: Option<&[u8]>) {
        self.transactions.route_through(self.token, station);
    }

    /// [`Self::route_through`] for each attempt, from inside the attempts
    /// once this operation has moved into them.
    pub(super) fn path(&self) -> AttemptPath {
        AttemptPath {
            transactions: Arc::clone(&self.transactions),
            token: self.token,
        }
    }

    fn terminal_completed(&mut self) {
        self.active = false;
    }

    fn release(&mut self) {
        if self.active {
            self.transactions.release(self.token);
            self.active = false;
        }
    }

    fn cancel(&mut self) {
        if self.active {
            self.transactions.cancel(self.token);
            self.active = false;
        }
    }

    #[cfg(test)]
    pub(super) fn token(&self) -> LeaseToken {
        self.token
    }
}

impl Drop for NotificationOperation {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Where each attempt of one confirmed request goes
/// ([`NotificationOperation::path`]).
pub(super) struct AttemptPath {
    transactions: Arc<NotificationCore>,
    token: LeaseToken,
}

impl AttemptPath {
    /// [`NotificationOperation::route_through`].
    pub(super) fn through(&self, station: Option<&[u8]>) {
        self.transactions.route_through(self.token, station);
    }
}

/// Why an attempt's receiver couldn't be replaced.
enum Rearm {
    /// An answer took the sender as the timer fired; it is on its way to
    /// the receiver already in hand.
    Claimed,
    /// The adapter closed.
    Closed,
}

pub(crate) fn canonical_direct_peer(mac: &[u8]) -> CanonicalPeer {
    CanonicalPeer::direct(mac)
}

pub(crate) fn canonical_routed_peer(network: u16, address: &[u8]) -> CanonicalPeer {
    CanonicalPeer::routed(network, address)
}

/// What an Audit change fails with once the delivery owner has closed, for
/// good (#1833).
fn owner_closed() -> Error {
    Error::state(Lifecycle::Closed, "Audit delivery owner is closed")
}
