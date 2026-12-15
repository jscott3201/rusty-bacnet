//! Audit Log changes, stored off the database lock (#1270) as journal
//! transactions (#2921).
//!
//! Every change is built under the guard as the entries of one journal
//! transaction, with no storage call: an inbound notification batch with
//! its receipt, a request's Enable, Buffer_Size and Description (#2407)
//! writes, an application's purge (#1238) or record. The log's store
//! ([`AuditStore`]) queues it with a job that appends it and synchronizes
//! the journal, and the log goes on serving what it served. The change is
//! taken, through the journal's own applier, only once that job has come
//! back `Ok`: what the log serves is what a replay of its journal makes,
//! and a confirmed batch is acknowledged only once its records and
//! receipt are synchronized. A job that fails leaves the log as it was
//! but for the record numbers the change took, which no later record
//! gets, and the request is refused.
//!
//! The server stages: it awaits the job after dropping the database
//! guard, so readers carry on meanwhile. A request's writes are staged
//! together: one transaction holds them all, each write's entries in it
//! as a step the request takes when it makes that write. If the request
//! stops before taking every step, the log keeps what it took and storage
//! is written again from memory as the log serves it.
//!
//! One change is staged at a time; a request that finds one staged waits
//! for it without the guard. Code that changes the log in place (an
//! application's `add_record`, or a change nobody staged) first settles
//! what is staged, and then waits for its own job where it is.
//!
//! Before a change is queued it is tried on the served state through the
//! same applier, which refuses one that leaves an image longer than a
//! slot holds: a start would refuse that transaction as damage, and an
//! acknowledged record would be lost. While storage has failed and the
//! image from memory that answers it has not landed, the log takes no
//! change at all.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::ops::Range;

#[cfg_attr(not(feature = "durable-writes"), allow(unused_imports))]
use super::buffer::{Timestamp, change_entries, written_buffer_size};
use super::*;
#[cfg(feature = "durable-writes")]
use crate::durable::DurableWrites;
#[cfg_attr(not(feature = "durable-writes"), allow(unused_imports))]
use crate::durable::{Event, PendingWrite, SaveTicket, SaveWait, StageStep};
use crate::log_persistence::store::audit::Replaying;
use crate::log_persistence::store::delta::Pending;
use crate::snapshot::journal::Entry;

/// Outcomes of batches settled before their requests came back for them.
/// Past it the oldest is dropped and its request is refused with
/// OPERATIONAL_PROBLEM. That needs more than 16 batches settled while their
/// requests are all still away, which is not expected in practice.
const MAX_SETTLED: usize = 16;

/// What staging an Audit notification batch gave the caller.
#[derive(Debug)]
pub enum AuditBatchStage {
    /// No staged commit was needed: the batch's outcome, and whether its
    /// retained records changed. A duplicate confirmed batch, an unconfirmed
    /// one that changed nothing, and any batch to a sink that stores at once
    /// end here.
    Done(ConfirmedAuditNotificationOutcome, bool),
    /// The commit is queued. Await [`StagedAuditBatch::saved`] without the
    /// database guard, then pass the batch to
    /// [`AuditLogNotificationSink::finish_notification_batch`].
    Staged(StagedAuditBatch),
    /// Another staged commit holds the log. Await the wait, then stage the
    /// batch again.
    Busy(SaveWait),
    /// The log refuses records for now (its storage failed, or a damaged
    /// journal's copy is owed), so it holds this unconfirmed batch in
    /// memory, unnumbered and not stored, and stores it once it takes
    /// records again. Nothing is stored: nothing is to be forwarded, and
    /// a restart before then loses it. Never for a confirmed batch.
    Held,
}

/// A notification batch whose commit is queued on the Audit Log's writer.
#[derive(Debug)]
pub struct StagedAuditBatch {
    token: u64,
    saved: SaveWait,
}

impl StagedAuditBatch {
    /// A future that resolves once the commit has run.
    pub fn saved(&self) -> SaveWait {
        self.saved.clone()
    }
}

pub(super) enum StagedKind {
    Batch {
        token: u64,
        outcome: ConfirmedAuditNotificationOutcome,
        changed: bool,
        /// An unconfirmed batch's notifications, shared with the request
        /// that staged them (no copy), held if its job fails (#3088): its
        /// sender gets no answer to retry on. `None` for a confirmed
        /// batch, which is refused instead.
        unconfirmed: Option<Arc<[BACnetAuditNotification]>>,
        /// The batch's APDU_Timeout, which sets the matching window when
        /// it is held and stored later.
        apdu_timeout_ms: u32,
    },
    /// Unconfirmed notifications the log held while it refused records,
    /// staged as one batch once it took records again, and the octets
    /// they encode to. Held again if the job fails; owed a forward to the
    /// parent log once it succeeds.
    Held {
        notifications: Vec<BACnetAuditNotification>,
        octets: usize,
    },
    // Built only by staging, which needs `durable-writes`.
    /// The changes one request makes, in its order, all in one
    /// transaction. The request makes them one at a time under the guard,
    /// and the log takes each change's step as it is made; `taken` counts
    /// the steps taken.
    #[cfg_attr(not(feature = "durable-writes"), allow(dead_code))]
    Changes {
        steps: VecDeque<StagedChange>,
        taken: usize,
    },
}

/// A change a request stages and then makes under the guard, where the log
/// takes the staged step if it still builds on the state served.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StagedChange {
    /// A Enable write of this value.
    LogEnable(bool),
    /// A Buffer_Size write of this size.
    BufferSize(u32),
    /// A Description write of this text, which storage then keeps (#2407).
    Description(String),
    /// The application's purge.
    Purge,
}

/// A change held aside while its job runs.
pub(super) struct StagedCommit {
    /// Its entries: one queued transaction a step, a batch being one.
    changes: Pending,
    ticket: SaveTicket,
    kind: StagedKind,
    /// The log's [`version`](AuditLogObject::version) the first step
    /// builds on.
    staged_on: u64,
    /// Set when the change is taken or dropped, for a request that found
    /// the log busy.
    released: Arc<Event>,
}

/// A batch settled before its request finished it.
pub(super) struct Settled {
    token: u64,
    result: Result<(ConfirmedAuditNotificationOutcome, bool), Error>,
}

pub(super) fn operational_problem() -> Error {
    Error::protocol(ErrorClass::DEVICE, ErrorCode::OPERATIONAL_PROBLEM)
}

/// The refusal of a change while storage has failed.
fn refusing() -> Error {
    crate::snapshot::backend_failed(
        "Audit Log storage failed: the log takes no change until it has been written again \
         whole from memory",
    )
    .into()
}

/// The error a change gets while the start owes the copy of a damaged
/// journal: storage holds the log as found until the copy is kept.
fn copy_owed() -> Error {
    crate::snapshot::backend_failed(
        "Audit Log storage holds a damaged journal whose copy could not be kept: the log takes \
         no change until the copy is kept",
    )
    .into()
}

/// The refusal of a change the applier does not take: one that leaves an
/// image longer than a slot holds, in practice.
fn unfit(detail: &'static str) -> Error {
    crate::snapshot::refused_on_encode(detail)
        .in_format(persistence::codec::WHAT)
        .into()
}

impl AuditLogObject {
    /// Apply queued transactions `run` of `changes` to the served state
    /// through the journal's applier, as one transaction, as a replay of
    /// the journal would; or, when `keep` is false, only try them, leaving
    /// the state as it is. Returns the octets the state then takes as an
    /// image.
    pub(super) fn apply_changes(
        &mut self,
        changes: &Pending,
        run: Range<usize>,
        keep: bool,
    ) -> Result<usize, &'static str> {
        let entries = || changes.entries(run.clone());
        // The applier keeps a written Description in the state it changes;
        // the text served without one stays the object's.
        let served_text = (self.description_kept
            && keep
            && entries().any(|entry| matches!(entry, Entry::Settings(_))))
        .then(|| self.description.clone());
        let head = AuditLogSnapshot {
            object_identifier: self.oid,
            generation: self.store.generation(),
            capacity: self.buffer_size,
            log_enable: self.log_enable,
            total_record_count: self.total_record_count,
            records: Vec::new(),
            completed_receipts: core::mem::take(&mut self.completed_receipts),
            description: self
                .description_kept
                .then(|| core::mem::take(&mut self.description)),
        };
        let records = core::mem::take(&mut self.buffer);
        let mut state = Replaying::live(head, records, self.store.image_octets());
        let result = if keep {
            crate::log_persistence::store::family::Apply::apply(&mut state, entries())
        } else {
            state.try_apply(entries()).map(drop)
        };
        let (head, records, octets) = state.into_live();
        self.buffer = records;
        self.buffer_size = head.capacity;
        self.log_enable = head.log_enable;
        self.total_record_count = head.total_record_count;
        self.completed_receipts = head.completed_receipts;
        match head.description {
            Some(text) => {
                self.description = text;
                self.description_kept = true;
            }
            None => {
                self.description_kept = false;
                if let Some(text) = served_text {
                    self.description = text;
                }
            }
        }
        result?;
        let octets = octets.unwrap_or_else(|| self.store.image_octets());
        if keep {
            self.store.set_image_octets(octets);
            self.version = self.version.wrapping_add(1);
        }
        Ok(octets)
    }

    /// The error a change gets while storage has failed; `None` while
    /// storage takes changes. The first change after a failure asks for
    /// the image from memory that answers it and is queued behind that
    /// image, failing with it if it fails; later ones are refused until
    /// the server's pass retries. A change the log can hold instead
    /// (`holdable`: unconfirmed notifications) asks for the image all the
    /// same but is refused, and is held until the image has landed.
    fn refused(&mut self, holdable: bool) -> Option<Error> {
        if !self.store.refusing() {
            return None;
        }
        if self.store.retry_due(None) {
            let served = self.current_snapshot();
            self.store.resync(served);
            return holdable.then(refusing);
        }
        Some(if self.store.copy_owed() {
            copy_owed()
        } else {
            refusing()
        })
    }

    /// Check `changes` against the served state and queue them; returns
    /// the job's ticket. Refused while storage has failed, and when the
    /// applier would not take them.
    pub(super) fn queue_changes(&mut self, changes: &Pending) -> Result<SaveTicket, Error> {
        self.queue_checked(changes, false)
    }

    /// As [`queue_changes`](Self::queue_changes), for unconfirmed
    /// notifications, which the log holds rather than queue behind an
    /// image that has not landed: refused whenever storage has failed,
    /// even as that refusal starts the image.
    pub(super) fn queue_holdable(&mut self, changes: &Pending) -> Result<SaveTicket, Error> {
        self.queue_checked(changes, true)
    }

    fn queue_checked(&mut self, changes: &Pending, holdable: bool) -> Result<SaveTicket, Error> {
        if let Some(error) = self.refused(holdable) {
            return Err(error);
        }
        self.apply_changes(changes, 0..changes.transactions(), false)
            .map_err(unfit)?;
        Ok(self.store.queue(changes))
    }

    /// Store `changes`, one transaction, and take them, waiting for the
    /// job in place.
    pub(super) fn commit_in_place(&mut self, changes: Pending) -> Result<(), Error> {
        self.settle_staged();
        let ticket = self.queue_changes(&changes)?;
        let outcome = ticket.take_outcome();
        self.settle_job(&changes, 0..changes.transactions(), outcome)
    }

    /// Take queued transactions `run` of `changes` if their job succeeded;
    /// or, if it failed, skip the record numbers they took and ask for the
    /// image from memory that answers the failure
    /// ([`answer_failure`](Self::answer_failure)), and return its error.
    fn settle_job(
        &mut self,
        changes: &Pending,
        run: Range<usize>,
        outcome: Result<(), Error>,
    ) -> Result<(), Error> {
        match outcome {
            Ok(()) => {
                // Tried on this state before it was queued: it applies.
                self.apply_changes(changes, run, true).map_err(unfit)?;
                Ok(())
            }
            Err(error) => {
                self.skip_numbers(changes);
                self.answer_failure();
                Err(error)
            }
        }
    }

    /// After a job failed, storage must count past the numbers its change
    /// spent before it journals anything more. A writer that refuses gets
    /// the image from memory that answers it as [`refused`](Self::refused)
    /// says. One that does not, because an image dropped the change and
    /// landed in its place, gets another now, taken after the numbers
    /// were spent: else the next change's numbers would not follow on from
    /// the image's count, and a start would take them for damage.
    fn answer_failure(&mut self) {
        if self.store.refusing() {
            let _ = self.refused(false);
        } else if self.staged.is_none() {
            let served = self.current_snapshot();
            self.store.resync(served);
        }
    }

    /// The numbers `changes` gave records are spent, whether or not
    /// storage holds them: the next record takes the one after.
    fn skip_numbers(&mut self, changes: &Pending) {
        if let Some(last) = changes.last_sequence_number(0..changes.transactions()) {
            self.total_record_count = last;
        }
    }

    /// Before the log builds on its state in place, let a staged change
    /// land, waiting for it if it is still running.
    pub(super) fn settle_staged(&mut self) {
        let Some(commit) = self.staged.take() else {
            return;
        };
        commit.released.set();
        match commit.kind {
            StagedKind::Batch {
                token,
                outcome,
                changed,
                unconfirmed,
                apdu_timeout_ms,
            } => {
                let taken = commit.ticket.take_outcome();
                let result = match (self.settle_job(&commit.changes, 0..1, taken), unconfirmed) {
                    (Ok(()), _) => Ok((outcome, changed)),
                    // Storage failed this unconfirmed batch's own job,
                    // after it was staged with no fault in sight: it is
                    // held, ahead of anything held since, as a held
                    // chunk is after a failed job, and stored once
                    // storage is back. Its sender has no answer to wait
                    // for, so the request ends as a held batch does:
                    // nothing stored now, nothing to forward.
                    (Err(_), Some(notifications)) => {
                        self.held.apdu_timeout_ms = apdu_timeout_ms;
                        self.hold_again(notifications.to_vec());
                        Ok((outcome, false))
                    }
                    (Err(error), None) => Err(error),
                };
                if self.settled.len() == MAX_SETTLED {
                    self.settled.pop_front();
                }
                self.settled.push_back(Settled { token, result });
            }
            StagedKind::Held {
                notifications,
                octets,
            } => {
                let taken = commit.ticket.take_outcome();
                if self.settle_job(&commit.changes, 0..1, taken).is_ok() {
                    self.held_stored(notifications, octets);
                } else {
                    self.hold_again(notifications);
                }
            }
            StagedKind::Changes { .. } => self.drop_staged_write(&commit.ticket),
        }
    }

    /// Staged changes are dropped before the request took them all. Their
    /// job may have left storage with a state the log never served: write
    /// the served state again from memory, so storage follows the log.
    fn drop_staged_write(&mut self, ticket: &SaveTicket) {
        if ticket.succeeded() != Some(false) {
            let served = self.current_snapshot();
            self.store.resync(served);
        }
    }

    /// The log is going away (#1363). Staged changes no request finished
    /// are dropped as [`settle_staged`](Self::settle_staged) drops them; the
    /// image from memory that follows is waited for by the release. A
    /// staged batch stays as it is: storage holds it, or will once its job
    /// runs, and a restart serving it is what this log would have done.
    fn close_staged(&mut self) {
        let Some(commit) = self
            .staged
            .take_if(|commit| matches!(commit.kind, StagedKind::Changes { .. }))
        else {
            return;
        };
        commit.released.set();
        self.drop_staged_write(&commit.ticket);
    }

    /// The wait for a staged change that still holds the log: a batch's
    /// while its job runs, a write's until its request takes or drops it
    /// (or `STAGED_WRITE_LIFETIME` after its job finished). A batch whose
    /// job ran is settled, and a forgotten write dropped.
    fn make_way(&mut self) -> Option<SaveWait> {
        let commit = self.staged.as_ref()?;
        let holds = match commit.kind {
            StagedKind::Batch { .. } | StagedKind::Held { .. } => !commit.ticket.is_done(),
            StagedKind::Changes { .. } => !commit.ticket.outlived(),
        };
        if holds {
            return Some(match commit.kind {
                StagedKind::Batch { .. } | StagedKind::Held { .. } => commit.ticket.wait(),
                StagedKind::Changes { .. } => SaveWait::new(Arc::clone(&commit.released)),
            });
        }
        self.settle_staged();
        None
    }

    /// Keep `changes`, queued as `ticket`, as the staged commit; the wait
    /// for its job.
    pub(super) fn stage(
        &mut self,
        changes: Pending,
        ticket: SaveTicket,
        kind: StagedKind,
    ) -> SaveWait {
        let saved = ticket.wait();
        self.staged = Some(StagedCommit {
            changes,
            ticket,
            kind,
            staged_on: self.version,
            released: Arc::default(),
        });
        saved
    }

    /// [`stage_shared`](Self::stage_shared) from a slice, for tests.
    #[cfg(test)]
    pub(super) fn stage_notification_batch(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
        receipt: Option<CompletedAuditReceipt>,
    ) -> Result<AuditBatchStage, Error> {
        self.stage_shared(Arc::from(notifications), apdu_timeout_ms, receipt)
    }

    /// Stage a notification batch: build its transaction as
    /// `store_confirmed_notifications_with_change` (with a receipt) or
    /// `store_notifications_with_change` (without) would, and queue it.
    /// An unconfirmed batch keeps `notifications`, shared, to hold them if
    /// its job fails.
    pub(super) fn stage_shared(
        &mut self,
        shared: Arc<[BACnetAuditNotification]>,
        apdu_timeout_ms: u32,
        receipt: Option<CompletedAuditReceipt>,
    ) -> Result<AuditBatchStage, Error> {
        let notifications = &*shared;
        if let Some(wait) = self.make_way() {
            return Ok(AuditBatchStage::Busy(wait));
        }
        // What was held goes first.
        if let Some(wait) = self.stage_held() {
            return Ok(AuditBatchStage::Busy(wait));
        }
        // Asked after what was held, which may have been held again as
        // storage failed meanwhile: a newer batch must not pass it.
        if receipt.is_none() && self.holds_notifications() {
            return self.hold_notifications(notifications, apdu_timeout_ms);
        }
        let Some((changes, changed)) =
            self.notification_changes(notifications, apdu_timeout_ms, receipt.as_ref())?
        else {
            return Ok(AuditBatchStage::Done(
                ConfirmedAuditNotificationOutcome::Duplicate,
                false,
            ));
        };
        // As in place: an unconfirmed batch that changes no record stores
        // nothing.
        if receipt.is_none() && !changed {
            return Ok(AuditBatchStage::Done(
                ConfirmedAuditNotificationOutcome::Stored,
                false,
            ));
        }
        let changed = changed && self.buffer_size != 0;
        self.next_token = self.next_token.wrapping_add(1);
        let token = self.next_token;
        let queued = if receipt.is_none() {
            self.queue_holdable(&changes)
        } else {
            self.queue_changes(&changes)
        };
        let ticket = match queued {
            Ok(ticket) => ticket,
            // Storage failed since the check above (a job the writer was
            // running, such as a checkpoint): an unconfirmed batch is
            // held, as it would have been a moment earlier, not lost, nor
            // queued behind the image that answers the failure.
            Err(_) if receipt.is_none() && self.store.storage_fault() => {
                return self.hold_notifications(notifications, apdu_timeout_ms);
            }
            Err(_) => return Err(operational_problem()),
        };
        let saved = self.stage(
            changes,
            ticket,
            StagedKind::Batch {
                token,
                outcome: ConfirmedAuditNotificationOutcome::Stored,
                changed,
                unconfirmed: receipt.is_none().then(|| Arc::clone(&shared)),
                apdu_timeout_ms,
            },
        );
        Ok(AuditBatchStage::Staged(StagedAuditBatch { token, saved }))
    }

    /// Take a staged batch once its job has run: apply it if the job
    /// succeeded, or return the job's error and leave the log as it was.
    pub(super) fn finish_notification_batch(
        &mut self,
        staged: StagedAuditBatch,
    ) -> Result<(ConfirmedAuditNotificationOutcome, bool), Error> {
        let ours = self.staged.as_ref().is_some_and(|commit| {
            matches!(commit.kind, StagedKind::Batch { token, .. } if token == staged.token)
        });
        if ours {
            self.settle_staged();
        }
        let index = self
            .settled
            .iter()
            .position(|settled| settled.token == staged.token)
            .ok_or_else(operational_problem)?;
        self.settled
            .remove(index)
            .expect("index found above")
            .result
    }

    /// Make `change`: take its step if it is the next one staged on the
    /// current state, or build it and store it in place. Errors building it
    /// (no clock) pass through; a change that cannot be stored is refused
    /// with DEVICE / OPERATIONAL_PROBLEM, as a Notification Forwarder
    /// refuses a list it cannot save, and leaves the log as it was. The
    /// writer has logged the storage error.
    pub(super) fn commit_change(&mut self, change: StagedChange) -> Result<(), Error> {
        if let Some(taken) = self.take_step(&change) {
            return taken.map_err(|_| operational_problem());
        }
        let timestamp = match change {
            StagedChange::BufferSize(_) | StagedChange::Description(_) => None,
            StagedChange::LogEnable(_) | StagedChange::Purge => Some(self.valid_timestamp()?),
        };
        self.settle_staged();
        let mut changes = Pending::default();
        let mut prospect = self.prospect();
        change_entries(
            &mut prospect,
            &change,
            timestamp,
            &mut changes,
            &mut self.scratch,
        )?;
        self.commit_in_place(changes)
            .map_err(|_| operational_problem())
    }

    /// Take the next staged step if it is `change` and builds on the state
    /// served: the first step on the state the changes were staged on, a
    /// later one on the step before it. A job that failed drops every
    /// step and returns its error.
    fn take_step(&mut self, change: &StagedChange) -> Option<Result<(), Error>> {
        let version = self.version;
        let commit = self.staged.as_mut()?;
        let staged_on = commit.staged_on;
        let StagedKind::Changes { steps, taken } = &mut commit.kind else {
            return None;
        };
        let builds_on = staged_on.wrapping_add(*taken as u64) == version;
        if steps.front() != Some(change) || !builds_on {
            return None;
        }
        let step = *taken;
        steps.pop_front();
        *taken += 1;
        let last = steps.is_empty();
        let outcome = commit.ticket.take_outcome();
        if outcome.is_err() || last {
            let commit = self.staged.take().expect("matched above");
            commit.released.set();
            return Some(self.settle_job(&commit.changes, step..step + 1, outcome));
        }
        let changes = core::mem::take(&mut self.staged.as_mut().expect("matched above").changes);
        let result = self.settle_job(&changes, step..step + 1, Ok(()));
        if let Some(commit) = self.staged.as_mut() {
            commit.changes = changes;
        }
        Some(result)
    }

    /// From the operation task: settle a batch whose job has run, and drop
    /// a write its request forgot.
    pub(super) fn settle_finished(&mut self) -> bool {
        let Some(commit) = &self.staged else {
            return false;
        };
        let finished = commit.ticket.is_done()
            && match commit.kind {
                StagedKind::Batch { .. } | StagedKind::Held { .. } => true,
                StagedKind::Changes { .. } => commit.ticket.outlived(),
            };
        if finished {
            self.settle_staged();
        }
        finished
    }

    /// The server's pass at `now`: settle what finished, and while storage
    /// has failed, write the served state again from memory when the
    /// backoff says so.
    ///
    /// Not while a change is staged: its job may have stored it already
    /// (a checkpoint after its sync can fail), or may yet, and an image
    /// of the state served, which lacks it, would take it out of storage
    /// before its request takes it, so that the request would be answered
    /// for a change storage no longer holds. A later pass writes the image
    /// once the change has settled, or outlived its lifetime.
    pub(super) fn storage_pass(&mut self, now: core::time::Duration) {
        self.settle_finished();
        if self.staged.is_none() && self.store.refusing() && self.store.retry_due(Some(now)) {
            let served = self.current_snapshot();
            self.store.resync(served);
        }
        let _ = self.stage_held();
        self.store.note_fault();
    }

    /// Block until every queued job has run.
    #[cfg(test)]
    pub(super) fn wait_for_commits(&self) {
        self.store.idle().block();
    }

    /// Build a step for each of `changes` in turn and queue one transaction
    /// of them all. A change that cannot be built here, such as a purge
    /// without a valid clock, ends the steps: made under the guard, it then
    /// fails as it would unstaged, and the request makes no later change.
    #[cfg(feature = "durable-writes")]
    fn stage_changes(&mut self, changes: &[StagedChange]) -> StageStep {
        self.settle_staged();
        let timestamp: Option<Timestamp> = self.valid_timestamp().ok();
        let mut prospect = self.prospect();
        let mut queued = Pending::default();
        let mut steps = VecDeque::with_capacity(changes.len());
        for change in changes {
            if change_entries(
                &mut prospect,
                change,
                timestamp,
                &mut queued,
                &mut self.scratch,
            )
            .is_err()
            {
                break;
            }
            steps.push_back(change.clone());
        }
        if steps.is_empty() {
            return StageStep::Skip;
        }
        match self.queue_changes(&queued) {
            Ok(ticket) => StageStep::Staged(self.stage(
                queued,
                ticket,
                StagedKind::Changes { steps, taken: 0 },
            )),
            // Made under the guard, the first change fails as it would
            // unstaged.
            Err(_) => StageStep::Skip,
        }
    }
}

/// The Enable, Buffer_Size and Description changes `writes` make, in
/// order, each judged as the log will be when the request makes it. A write
/// the log will refuse ends the list, since the request makes no write after
/// it; a write of the value the log will already hold changes nothing; other
/// properties commit nothing. Neither Enable nor Buffer_Size takes a NULL,
/// so one the log refuses as the wrong datatype changes nothing either: the
/// server answers it as a relinquish that leaves the property as it is, and
/// the request goes on (#1396). A NULL to Description changes nothing and
/// commits nothing (#2407).
#[cfg(feature = "durable-writes")]
fn changes_made(
    mut log_enable: bool,
    mut buffer_size: u32,
    mut kept: Option<String>,
    writes: &[PendingWrite],
) -> Vec<StagedChange> {
    let mut changes = Vec::new();
    for write in writes {
        let change = match (write.property, write.array_index, &write.value) {
            (PropertyIdentifier::ENABLE, None, PropertyValue::Boolean(on)) => {
                if *on == log_enable {
                    continue;
                }
                log_enable = *on;
                StagedChange::LogEnable(*on)
            }
            (PropertyIdentifier::ENABLE, None, PropertyValue::Null) => continue,
            (PropertyIdentifier::BUFFER_SIZE, None, value) => {
                match written_buffer_size(log_enable, value) {
                    Ok(size) if size == buffer_size => continue,
                    Ok(size) => {
                        buffer_size = size;
                        StagedChange::BufferSize(size)
                    }
                    // Logging off, a NULL is refused only as a datatype.
                    Err(_) if *value == PropertyValue::Null && !log_enable => continue,
                    Err(_) => break,
                }
            }
            (PropertyIdentifier::DESCRIPTION, None, PropertyValue::Null) => continue,
            (PropertyIdentifier::DESCRIPTION, None, value) => {
                match crate::write_config::description::written(value) {
                    Ok(text) if kept.as_ref() == Some(&text) => continue,
                    Ok(text) => {
                        kept = Some(text.clone());
                        StagedChange::Description(text)
                    }
                    Err(_) => break,
                }
            }
            (
                PropertyIdentifier::ENABLE
                | PropertyIdentifier::BUFFER_SIZE
                | PropertyIdentifier::DESCRIPTION,
                ..,
            ) => break,
            _ => continue,
        };
        changes.push(change);
    }
    changes
}

#[cfg(feature = "durable-writes")]
impl DurableWrites for AuditLogObject {
    fn stage_write(
        &mut self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: &PropertyValue,
    ) -> StageStep {
        self.stage_writes(&[PendingWrite {
            property,
            array_index,
            value: value.clone(),
        }])
    }

    /// Fold the request's Enable, Buffer_Size and Description writes into
    /// one staged transaction, so a WritePropertyMultiple that turns
    /// logging off and then resizes stores both off the guard.
    fn stage_writes(&mut self, writes: &[PendingWrite]) -> StageStep {
        if !writes.iter().any(|write| {
            matches!(
                write.property,
                PropertyIdentifier::ENABLE
                    | PropertyIdentifier::BUFFER_SIZE
                    | PropertyIdentifier::DESCRIPTION
            )
        }) {
            return StageStep::Skip;
        }
        // Wait for a change staged ahead of these first: they are judged by
        // the log as it is once that lands.
        if let Some(wait) = self.make_way() {
            return StageStep::Busy(wait);
        }
        let kept = self.written_description().map(String::from);
        let changes = changes_made(self.log_enable, self.buffer_size, kept, writes);
        self.stage_changes(&changes)
    }

    fn stage_purge(&mut self) -> StageStep {
        if let Some(wait) = self.make_way() {
            return StageStep::Busy(wait);
        }
        self.stage_changes(&[StagedChange::Purge])
    }

    fn commit_purge(&mut self) -> Result<(), Error> {
        self.purge().map(drop)
    }

    fn release_staged_write(&mut self, staged: &SaveWait) {
        if self.staged.as_ref().is_some_and(|commit| {
            matches!(commit.kind, StagedKind::Changes { .. }) && commit.ticket.issued(staged)
        }) {
            self.settle_staged();
        }
    }

    fn has_staged_write(&self) -> bool {
        self.staged.is_some()
    }

    /// Settle what the operation task would, without waiting out a
    /// lifetime: drop staged changes, putting storage back, and take a
    /// batch whose job has run. A batch whose job still runs is left to
    /// land; the wait returned covers it.
    fn settle_forgotten_writes(&mut self) -> Option<SaveWait> {
        if self.store.is_released() {
            return None;
        }
        if self.staged.as_ref().is_some_and(|commit| {
            commit.ticket.is_done() || matches!(commit.kind, StagedKind::Changes { .. })
        }) {
            self.settle_staged();
        }
        Some(self.store.idle())
    }

    /// Let go of the storage, as the server's stop does: drop staged
    /// changes no request finished, putting storage back to the state
    /// served, and return the rest for the caller to finish off its
    /// guard; the storage's lock is free once that is finished.
    fn release_storage(&mut self) -> Option<crate::durable::StorageRelease> {
        self.close_staged();
        self.store.release()
    }
}

impl Drop for AuditLogObject {
    fn drop(&mut self) {
        // The image from memory a dropped staged write owes, the wait for
        // the writer and the close, here; the writer's own drop follows.
        self.close_staged();
        drop(self.store.release());
    }
}
