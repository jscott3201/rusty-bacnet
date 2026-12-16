//! How a durable log keeps its storage (#2921): what it hands its writer
//! as it changes, when it asks for a sync, an image from memory or a
//! checkpoint to run through, the staged writes of its reporting settings
//! ([`staging`]), and the hooks the three log objects share.
//!
//! The log's side works under the database guard and makes no storage
//! call after the log has opened. At each hook (a record landed, the
//! server's pass, a stop or drop) it compares the log with the state it
//! last handed over and queues the difference as the entries of one
//! journal transaction ([`delta`]). The [`writer`] thread takes what is
//! queued, numbers it, and makes the storage calls. A start reads storage
//! and puts it in order before any of that ([`start`]).

use crate::prelude::*;
use alloc::sync::Arc;
use core::sync::atomic::Ordering;
use core::time::Duration;

use bacnet_types::constructed::BACnetDeviceObjectPropertyReference;
use bacnet_types::error::Error;
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};
use bytes::BytesMut;

use super::codec::{LogSettings, SnapshotRecord};
use super::storage::{LockPolicy, LogStorage};
use super::{LogAcquisitionSettings, LogCommitCadence, LogReportingSettings, LogSnapshot};
use crate::durable::SaveWait;
use crate::durable::SaveWriter;
use crate::durable::staged::StagedSaves;
use crate::log_buffer::{LogRecordBuffer, ResidentLogRecord};
use crate::log_reporting::BufferReadyReporting;
use crate::log_window::LogWindow;
use crate::snapshot::journal;
use crate::sync::{AtomicU64, Mutex};
use crate::traits::BACnetObject;
use crate::trend::CovSettings;

pub(crate) mod audit;
pub(crate) mod audit_store;
pub(crate) mod delta;
pub(crate) mod family;
pub(crate) mod logs;
pub(crate) mod replay;
pub(crate) mod staging;
mod start;
mod writer;

use delta::Delta;
use logs::Logs;
use writer::{Queue, Wake};

// std: the helpers these use are gated with the file backend's.
#[cfg(all(test, feature = "std"))]
mod audit_applier_tests;
#[cfg(all(test, feature = "std"))]
mod audit_tests;
#[cfg(all(test, feature = "std"))]
mod audit_writer_tests;
#[cfg(all(test, feature = "std"))]
mod policy_tests;

/// The most transactions a log queues for its writer before the queue is
/// replaced by one image from memory.
pub(crate) const MAX_QUEUED_TRANSACTIONS: usize = 256;
/// The most octets of them.
pub(crate) const MAX_QUEUED_OCTETS: usize = 1024 * 1024;
/// The journal length below which no checkpoint is due, whatever the
/// image's size.
pub(crate) const MIN_CHECKPOINT_OCTETS: usize = 64 * 1024;
/// The first wait before an image that failed is tried again; it doubles
/// up to [`LONGEST_RETRY`].
const FIRST_RETRY: Duration = Duration::from_secs(1);
/// The longest wait between two tries.
const LONGEST_RETRY: Duration = Duration::from_secs(60);

/// Everything an image holds but the records themselves, plus how many
/// records are resident: what the log is compared by, against the state it
/// last handed its writer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LogState {
    buffer_size: u32,
    log_enable: bool,
    stop_when_full: bool,
    total_record_count: u32,
    record_count: usize,
    last_notify_record: u32,
    records_since_notification_from: u32,
    notification_threshold: u32,
    start_time: (Date, Time),
    stop_time: (Date, Time),
    acquisition: Option<LogAcquisitionSettings>,
    log_device_object_property: Vec<BACnetDeviceObjectPropertyReference>,
    reporting: LogReportingSettings,
}

impl LogState {
    /// The state of a log held in these parts; the trend logs add their
    /// acquisition settings and references with [`trend`](Self::trend), and
    /// a Trend Log its COV settings with [`cov`](Self::cov).
    pub(crate) fn of<R: ResidentLogRecord>(
        buffer: &LogRecordBuffer<R>,
        log_enable: bool,
        stop_when_full: bool,
        window: &LogWindow,
        reporting: &BufferReadyReporting,
    ) -> Self {
        let (start_time, stop_time) = window.ends();
        let (last_notify_record, records_since_notification_from) = reporting.counts();
        Self {
            buffer_size: buffer.capacity(),
            log_enable,
            stop_when_full,
            total_record_count: buffer.total_record_count(),
            record_count: buffer.records().len(),
            last_notify_record,
            records_since_notification_from,
            notification_threshold: reporting.notification_threshold(),
            start_time,
            stop_time,
            acquisition: None,
            log_device_object_property: Vec::new(),
            reporting: reporting.saved(),
        }
    }

    /// Add a trend log's acquisition settings and references.
    pub(crate) fn trend(
        mut self,
        acquisition: LogAcquisitionSettings,
        references: Vec<BACnetDeviceObjectPropertyReference>,
    ) -> Self {
        self.acquisition = Some(acquisition);
        self.log_device_object_property = references;
        self
    }

    /// Add the COV settings a write set on a Trend Log.
    pub(crate) fn cov(mut self, cov: &CovSettings) -> Self {
        cov.save_into(&mut self.reporting);
        self
    }

    /// The state `snapshot` holds: what storage holds once it does.
    fn of_snapshot<R>(snapshot: &LogSnapshot<R>) -> Self {
        Self {
            buffer_size: snapshot.buffer_size,
            log_enable: snapshot.log_enable,
            stop_when_full: snapshot.stop_when_full,
            total_record_count: snapshot.total_record_count,
            record_count: snapshot.records.len(),
            last_notify_record: snapshot.last_notify_record,
            records_since_notification_from: snapshot.records_since_notification_from,
            notification_threshold: snapshot.notification_threshold,
            start_time: snapshot.start_time,
            stop_time: snapshot.stop_time,
            acquisition: snapshot.acquisition,
            log_device_object_property: snapshot.log_device_object_property.clone(),
            reporting: snapshot.reporting.clone(),
        }
    }

    /// This state as a snapshot holding `records`. The writer gives it its
    /// generation.
    pub(crate) fn snapshot<R>(&self, oid: ObjectIdentifier, records: Vec<R>) -> LogSnapshot<R> {
        LogSnapshot {
            object_identifier: oid,
            generation: 0,
            buffer_size: self.buffer_size,
            log_enable: self.log_enable,
            stop_when_full: self.stop_when_full,
            total_record_count: self.total_record_count,
            records,
            last_notify_record: self.last_notify_record,
            records_since_notification_from: self.records_since_notification_from,
            notification_threshold: self.notification_threshold,
            start_time: self.start_time,
            stop_time: self.stop_time,
            acquisition: self.acquisition,
            log_device_object_property: self.log_device_object_property.clone(),
            reporting: self.reporting.clone(),
        }
    }

    /// The counts and switches a journal's State entry carries.
    fn counts(&self) -> journal::LogState {
        journal::LogState {
            buffer_size: self.buffer_size,
            log_enable: self.log_enable,
            stop_when_full: self.stop_when_full,
            total_record_count: u64::from(self.total_record_count),
            last_notify_record: u64::from(self.last_notify_record),
            records_since_notification_from: u64::from(self.records_since_notification_from),
            notification_threshold: self.notification_threshold,
        }
    }

    /// Whether a State entry written for `other` still holds for this
    /// state. Total_Record_Count is not compared: only records move it.
    fn same_counts(&self, other: &Self) -> bool {
        self.buffer_size == other.buffer_size
            && self.log_enable == other.log_enable
            && self.stop_when_full == other.stop_when_full
            && self.last_notify_record == other.last_notify_record
            && self.records_since_notification_from == other.records_since_notification_from
            && self.notification_threshold == other.notification_threshold
    }

    /// Whether a Settings entry written for `other` still holds for this
    /// state.
    fn same_settings(&self, other: &Self) -> bool {
        self.start_time == other.start_time
            && self.stop_time == other.stop_time
            && self.acquisition == other.acquisition
            && self.log_device_object_property == other.log_device_object_property
            && self.reporting == other.reporting
    }

    /// What a journal's Settings entry carries.
    fn settings(&self) -> LogSettings {
        LogSettings {
            start_time: self.start_time,
            stop_time: self.stop_time,
            acquisition: self.acquisition,
            log_device_object_property: self.log_device_object_property.clone(),
            reporting: self.reporting.clone(),
        }
    }
}

/// When the journal is made durable with what a hook hands over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SyncWhen {
    /// When the cadence's record count is reached.
    Counted,
    /// At the server's pass at this monotonic time: also when the
    /// cadence's interval has run out.
    Pass(Duration),
    /// Now: a stop, a drop, or storage put back after a dropped write.
    Now,
}

/// One durable log's storage: the writer its storage calls run on, with
/// the write of a reporting setting staged on it, and what the log's side
/// needs to tell the next change from the last.
pub(crate) struct LogStore<R: SnapshotRecord> {
    oid: ObjectIdentifier,
    /// The writer, and a staged write's steps (#1952): each holds only its
    /// write (#2431).
    saves: StagedSaves<Wake, ()>,
    /// Lets go of the storage once `saves`, declared before it and so
    /// dropped first, has ended the writer.
    _close: CloseStorage<Logs<R>>,
    /// Writes of the reporting settings the log keeps made so far, so a
    /// staged step is taken only if no other came between (#1952).
    writes: u64,
    /// What the writer takes its work from, and says how it went.
    queue: Arc<Mutex<Queue<Logs<R>>>>,
    /// The generation of the newest image storage holds.
    generation: Arc<AtomicU64>,
    cadence: LogCommitCadence,
    /// The state storage holds once the writer has made every call queued
    /// so far; `None` when that is not known, and only an image from
    /// memory can put storage and the log in step again.
    handed: Option<LogState>,
    /// Records handed over since the last sync was asked for.
    unsynced_records: u32,
    /// Anything was handed over since the last sync was asked for.
    unsynced: bool,
    /// The pass that first saw it.
    unsynced_since: Option<Duration>,
    /// The wait before the next try of an image that failed; `None` while
    /// none has since the last one that landed.
    retry_delay: Option<Duration>,
    /// When that wait ends, once a pass has started it.
    retry_at: Option<Duration>,
    reopened: bool,
    interruption_pending: bool,
    /// The log has let go of its storage ([`release`](Self::release)):
    /// nothing more is handed over.
    released: bool,
    /// A released log has said once that it took a record it does not
    /// store.
    warned_unstored: bool,
    /// Scratch space a record is encoded in before it is queued.
    scratch: BytesMut,
    /// In tests that ask for it: the log at each hand-over, which is each
    /// state storage can come to hold.
    #[cfg(test)]
    handed_trace: Option<Vec<LogSnapshot<R>>>,
}

/// Closes the writer's side when dropped.
pub(crate) struct CloseStorage<F: family::ImageFamily>(Arc<writer::WriterSide<F>>);

impl<F: family::ImageFamily> Drop for CloseStorage<F> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// A log's storage, opened and read, while the log takes the state it
/// held; see [`LogStore::open`].
pub(crate) struct Opening<R: SnapshotRecord> {
    oid: ObjectIdentifier,
    starting: start::Starting<Logs<R>>,
    /// The state read, fitted to the configured Buffer_Size: what
    /// storage holds unless the finish writes an image.
    handed: LogState,
    reopened: bool,
}

impl<R: SnapshotRecord> Opening<R> {
    /// Put the storage in order as a start does ([`start`]) and set up
    /// the writer. `state` and `buffer` are the log now that it has taken
    /// what storage held: a start that writes an image writes these. A
    /// log that took a state owes a LOG_INTERRUPTED record from here on.
    pub(crate) fn finish(
        self,
        state: &LogState,
        buffer: &LogRecordBuffer<R>,
    ) -> Result<LogStore<R>, Error> {
        let oid = self.oid;
        let live = || state.snapshot(oid, buffer.records().iter().cloned().collect());
        let started = self
            .starting
            .finish(live)
            .map_err(start::Unfinished::into_error)?;
        let handed = started
            .written
            .as_ref()
            .map_or(self.handed, LogState::of_snapshot);
        Ok(LogStore::started(
            oid,
            started.journal,
            handed,
            self.reopened,
        ))
    }
}

impl<R: SnapshotRecord> LogStore<R> {
    /// Open the log's `storage` and read it, as a start does
    /// ([`start`]). Returns the state storage held, fitted to
    /// `buffer_size`, for the caller to apply to the log before it calls
    /// [`Opening::finish`]; `None` for a new log, which starts as
    /// configured (`initial`). Nothing is written before the finish, so a
    /// log that refuses the state leaves its storage as it was found.
    ///
    /// `buffer_size` is the log's configured Buffer_Size; one whose
    /// worst-case image could outgrow a slot is refused before storage is
    /// opened, so a log can never reach the slot's limit.
    pub(crate) fn open(
        oid: ObjectIdentifier,
        buffer_size: u32,
        storage: Arc<dyn LogStorage>,
        initial: &LogState,
    ) -> Result<(Opening<R>, Option<LogSnapshot<R>>), Error> {
        super::codec::check_buffer_size::<R>(buffer_size)?;
        // These logs warn of storage that keeps no second writer out, and
        // open it (maintainer decision 2026-12-11).
        let read = start::read::<Logs<R>>(oid, storage, LockPolicy::WarnIfUnsupported)?;
        let mut starting = read.starting;
        let reopened = read.snapshot.is_some() || read.damaged;
        let mut snapshot = read.snapshot.unwrap_or_else(|| {
            let mut snapshot = initial.snapshot(oid, Vec::new());
            snapshot.total_record_count = logs::count(read.total_record_count);
            snapshot
        });
        // The configured Buffer_Size wins; a changed one goes into an image,
        // so no replay evicts at the old size.
        if fit_to_buffer_size(&mut snapshot, buffer_size) {
            starting.owe_image();
        }
        let opening = Opening {
            oid,
            starting,
            handed: LogState::of_snapshot(&snapshot),
            reopened,
        };
        Ok((opening, reopened.then_some(snapshot)))
    }

    fn started(
        oid: ObjectIdentifier,
        journal: writer::Journal<Logs<R>>,
        handed: LogState,
        reopened: bool,
    ) -> Self {
        let generation = Arc::new(AtomicU64::new(journal.image_generation()));
        let queue = Arc::new(Mutex::new(Queue::new(&journal)));
        let side = Arc::new(writer::WriterSide::new(
            journal,
            Arc::clone(&queue),
            Arc::clone(&generation),
        ));
        let close = CloseStorage(Arc::clone(&side));
        let writer = SaveWriter::new(
            format!(
                "bacnet-log-{}-{}-save",
                oid.object_type().to_raw(),
                oid.instance_number()
            ),
            move |wake: &Wake| side.run(wake),
            move |_, result| {
                if let Err(error) = result {
                    log_warn!(
                        log = %oid,
                        %error,
                        "A log could not journal a change, because its storage failed or the \
                         change is longer than the journal may be; it is written again whole \
                         from memory, now and then on a backoff"
                    );
                }
            },
        );
        Self {
            oid,
            saves: StagedSaves::new(writer),
            _close: close,
            writes: 0,
            queue,
            generation,
            cadence: LogCommitCadence::default(),
            handed: Some(handed),
            unsynced_records: 0,
            unsynced: false,
            unsynced_since: None,
            retry_delay: None,
            retry_at: None,
            reopened,
            interruption_pending: reopened,
            released: false,
            warned_unstored: false,
            scratch: BytesMut::new(),
            #[cfg(test)]
            handed_trace: None,
        }
    }

    pub(crate) fn is_reopened(&self) -> bool {
        self.reopened
    }

    /// Whether the log has let go of its storage.
    pub(crate) fn is_released(&self) -> bool {
        self.released
    }

    /// Let go of the storage: from now on nothing is handed over. The
    /// caller has made the last hand-over. Returns the rest, to run off
    /// any guard: wait for the writer to finish what is queued (an image
    /// a failure left owing included), then close the storage, which
    /// frees its lock whoever else holds the storage. Its outcome is an
    /// error when storage failed and the image that answers a failure
    /// did not land. Storage may then hold less than the log served; it
    /// need not (a checkpoint or a marker that failed lost no record),
    /// but nothing has shown that it holds it all. `None` when that was
    /// done before.
    ///
    /// The store itself stays, with what it knows of the log (reopened
    /// or not, its cadence, the newest image's generation), so the log
    /// answers as it did. Its writer has nothing more to run and ends
    /// when the log drops.
    pub(crate) fn release(&mut self) -> Option<crate::durable::StorageRelease> {
        if core::mem::replace(&mut self.released, true) {
            return None;
        }
        let idle = self.saves.idle();
        let side = Arc::clone(&self._close.0);
        let queue = Arc::clone(&self.queue);
        Some(crate::durable::StorageRelease::new(move || {
            idle.block();
            // Whatever the writer could not put in storage is still
            // queued, or it is refusing with no image queued to answer.
            let unsaved = {
                let queue = queue.lock();
                queue.refusing || queue.has_work()
            };
            side.close();
            if unsaved {
                return Err(crate::snapshot::backend_failed(
                    "log storage failed, and the write that answers a failure did not land: \
                     storage may not hold the log as it was last served",
                )
                .into());
            }
            Ok(())
        }))
    }

    /// Whether a released log has said that it took a record it does not
    /// store.
    #[cfg(test)]
    pub(crate) fn warned_unstored(&self) -> bool {
        self.warned_unstored
    }

    /// A released log was asked to hand over `state`: say once that a
    /// record it took is stored nowhere.
    fn note_unstored(&mut self, state: &LogState) {
        let took_a_record = self
            .handed
            .as_ref()
            .is_none_or(|handed| handed.total_record_count != state.total_record_count);
        if took_a_record && !core::mem::replace(&mut self.warned_unstored, true) {
            log_warn!(
                log = %self.oid,
                "A log that has let go of its storage, as at the server's stop, took a record: \
                 it is served and not stored, nor is anything after it; build a new log on \
                 the storage to keep records again"
            );
        }
    }

    pub(crate) fn interruption_pending(&self) -> bool {
        self.interruption_pending
    }

    /// The LOG_INTERRUPTED record is in, from the log or the application.
    pub(crate) fn interruption_recorded(&mut self) {
        self.interruption_pending = false;
    }

    pub(crate) fn cadence(&self) -> LogCommitCadence {
        self.cadence
    }

    pub(crate) fn set_cadence(&mut self, cadence: LogCommitCadence) {
        self.cadence = cadence;
    }

    /// The generation of the newest image storage holds: the number of the
    /// last journal transaction folded into it.
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// The log's records were replaced without its count saying so (a
    /// restore): what storage holds can no longer be compared with the
    /// log, so the next hook writes an image from memory.
    pub(crate) fn forget(&mut self) {
        self.handed = None;
    }

    /// Whether a write of a reporting setting is staged, its request still
    /// to take or release it. Nothing else is handed over meanwhile: the
    /// log still serves the old setting, and a transaction of the served
    /// state would put it back in storage behind a write about to be
    /// answered (#1952).
    pub(crate) fn staged(&self) -> bool {
        self.saves.is_staged()
    }

    /// Drop a staged write, as when the log stops or drops with its
    /// request gone. Its transaction may have left storage holding
    /// settings the log never served; the next hook hands over the served
    /// ones, since they differ from the ones handed last.
    fn drop_staged(&mut self) {
        self.saves.drop_staged();
        let _ = self.saves.take_correction();
    }

    /// A wait that ends once every storage call queued so far has run.
    pub(crate) fn idle(&self) -> SaveWait {
        self.saves.idle()
    }

    /// Hand the writer what changed since the last hand-over: the log now
    /// holds `state` and `buffer`. Does nothing while a write is staged.
    ///
    /// Storage that failed, a queue past its bound and a change no
    /// transaction can carry are each answered by an image from memory,
    /// which replaces whatever is queued. A journal at its hard cap makes
    /// the caller wait here until the writer's checkpoint has run through,
    /// except when `when` is `SyncWhen::Now`: the last hand-over at a
    /// stop or drop, or storage put back after a dropped write. Those run
    /// under the database guard, the wait would hold back nothing that
    /// follows, and the writer runs the checkpoint through before it
    /// appends in any case; a stop or drop waits for the writer
    /// afterwards, off the guard.
    fn hand_over(&mut self, state: LogState, buffer: &LogRecordBuffer<R>, when: SyncWhen) {
        if self.staged() {
            return;
        }
        let shared = Arc::clone(&self.queue);
        let mut queue = shared.lock();
        let refusing = queue.refusing;
        if refusing {
            if !self.retry_due(when) {
                return;
            }
        } else if queue.resync.is_none() {
            // The last image from memory landed.
            self.retry_delay = None;
            self.retry_at = None;
        }
        let records = self.queue_change(&mut queue, &state, buffer, refusing);
        if let Some(records) = records {
            self.unsynced = true;
            self.unsynced_records = self.unsynced_records.saturating_add(records);
        }
        let at_hard_cap = records.is_some()
            && queue.journal_len.saturating_add(queue.pending.octets()) > queue.hard_cap;
        if self.unsynced && self.sync_due(when) {
            queue.sync = true;
            self.synced();
        }
        let work = queue.has_work();
        drop(queue);
        self.handed = Some(state);
        if at_hard_cap && when != SyncWhen::Now {
            // The appender waits for the checkpoint: a rare hold, bounded
            // by one checkpoint. A failure shows at the next hook.
            let _ = self.wait_for(Wake {
                checkpoint: true,
                ..Wake::default()
            });
        } else if work {
            // At the hard cap too: the writer's append runs the checkpoint
            // through first when the journal has no room.
            self.saves.submit_coalescing(Wake::default());
        }
    }

    /// Queue what takes storage to `state` and `buffer`, for a write of a
    /// reporting setting, whose job then has the journal synchronized: a
    /// transaction, or an image from memory where storage has failed or
    /// no transaction can carry the change.
    pub(super) fn queue_state(&mut self, state: LogState, buffer: &LogRecordBuffer<R>) {
        let shared = Arc::clone(&self.queue);
        let mut queue = shared.lock();
        let refusing = queue.refusing;
        if refusing && self.retry_delay.is_none() {
            self.retry_delay = Some(FIRST_RETRY);
        }
        let _ = self.queue_change(&mut queue, &state, buffer, refusing);
        drop(queue);
        self.handed = Some(state);
        // The job that follows synchronizes everything queued so far.
        self.synced();
    }

    /// Queue the transaction from the state last handed over to `state`,
    /// and return how many records it holds; or, when `image` says so,
    /// when there is no such transaction, or when the queue is past its
    /// bound with it, queue an image of `state` and `buffer` in place of
    /// everything queued and return `None`. `None` too when nothing
    /// changed.
    fn queue_change(
        &mut self,
        queue: &mut Queue<Logs<R>>,
        state: &LogState,
        buffer: &LogRecordBuffer<R>,
        image: bool,
    ) -> Option<u32> {
        #[cfg(test)]
        if let Some(trace) = &mut self.handed_trace {
            trace.push(state.snapshot(self.oid, buffer.records().iter().cloned().collect()));
        }
        let delta = match (&self.handed, image) {
            (Some(handed), false) => {
                delta::push(handed, state, buffer, &mut queue.pending, &mut self.scratch)
            }
            _ => Delta::Unexpressible,
        };
        let over = queue.pending.transactions() > MAX_QUEUED_TRANSACTIONS
            || queue.pending.octets() > MAX_QUEUED_OCTETS;
        match delta {
            Delta::Nothing => None,
            Delta::Pushed { records } if !over => Some(records),
            Delta::Pushed { .. } | Delta::Unexpressible => {
                // Copied here, under the guard; the writer gives it a
                // number above every transaction it has written.
                queue.pending.clear();
                queue.sync = false;
                queue.refusing = false;
                queue.resync =
                    Some(state.snapshot(self.oid, buffer.records().iter().cloned().collect()));
                // An image is synchronized whole.
                self.synced();
                None
            }
        }
    }

    /// Whether a log whose storage is refusing writes its image again at
    /// this hook: at once after the failure, then after a wait that
    /// doubles from a second to a minute, counted by the server's pass,
    /// and once more at a stop or drop.
    fn retry_due(&mut self, when: SyncWhen) -> bool {
        let Some(delay) = self.retry_delay else {
            self.retry_delay = Some(FIRST_RETRY);
            self.retry_at = None;
            return true;
        };
        let due = match (when, self.retry_at) {
            (SyncWhen::Now, _) => true,
            (SyncWhen::Counted, _) => false,
            // A clock that moved back starts the wait again.
            (SyncWhen::Pass(now), Some(at)) if at.saturating_sub(delay) <= now => now >= at,
            (SyncWhen::Pass(now), _) => {
                self.retry_at = Some(now.saturating_add(delay));
                false
            }
        };
        if due {
            self.retry_delay = Some(delay.saturating_mul(2).min(LONGEST_RETRY));
            self.retry_at = None;
        }
        due
    }

    /// Whether what was handed over and not yet synchronized is due a
    /// sync: the cadence's count of records, its interval since the pass
    /// that first saw them, or `when` says now.
    fn sync_due(&mut self, when: SyncWhen) -> bool {
        if self.cadence.records > 0 && self.unsynced_records >= self.cadence.records {
            return true;
        }
        match when {
            SyncWhen::Now => true,
            SyncWhen::Counted => false,
            SyncWhen::Pass(now) => match self.unsynced_since {
                Some(since) if since <= now => {
                    !self.cadence.interval.is_zero() && now - since >= self.cadence.interval
                }
                _ => {
                    self.unsynced_since = Some(now);
                    false
                }
            },
        }
    }

    /// Everything handed over is synchronized, or about to be.
    fn synced(&mut self) {
        self.unsynced = false;
        self.unsynced_records = 0;
        self.unsynced_since = None;
    }

    /// Queue `wake` and wait for the writer's pass, here, under whatever
    /// guard the caller holds. A checkpoint that is running gives way.
    fn wait_for(&mut self, wake: Wake) -> Result<(), Error> {
        self.queue.lock().waiters += 1;
        let result = self.saves.save_now(wake);
        let mut queue = self.queue.lock();
        queue.waiters = queue.waiters.saturating_sub(1);
        result
    }

    /// Wake the writer `late` before each pass from now on, for tests.
    #[cfg(all(test, feature = "std"))]
    pub(crate) fn wake_writer_late(&self, late: core::time::Duration) {
        self.queue.lock().late = late;
    }

    /// Have the queue say the journal's hard cap is `cap` octets until
    /// the writer's next pass ends, for tests: a hand-over then finds the
    /// journal at its cap.
    #[cfg(all(test, feature = "std"))]
    pub(crate) fn cap_journal_at(&self, cap: usize) {
        self.queue.lock().hard_cap = cap;
    }

    /// Keep the log as it stands at each hand-over from now on, `now`
    /// first, for tests.
    #[cfg(test)]
    pub(crate) fn trace_hand_overs(&mut self, now: LogSnapshot<R>) {
        self.handed_trace = Some(vec![now]);
    }

    /// The log at each hand-over since
    /// [`trace_hand_overs`](Self::trace_hand_overs).
    #[cfg(test)]
    pub(crate) fn hand_overs(&self) -> &[LogSnapshot<R>] {
        self.handed_trace.as_deref().unwrap_or_default()
    }
}

/// Fit a loaded snapshot to the Buffer_Size the application configured,
/// which wins over the saved one: peers can't write it, and Clause 12.25.13
/// leaves what happens to the records on a resize to the device. Returns
/// whether the snapshot changed.
///
/// A larger size keeps every record. A smaller one keeps the newest records
/// that fit; their sequence numbers, Total_Record_Count and the
/// BUFFER_READY counts, which all follow Total_Record_Count, stay as they
/// were. A log with Stop_When_Full and Enable both TRUE keeps one slot fewer,
/// since such a log stops before its last slot is taken, so its next record
/// stops it with the usual LOG_DISABLED record.
pub(crate) fn fit_to_buffer_size<R>(snapshot: &mut LogSnapshot<R>, buffer_size: u32) -> bool {
    if snapshot.buffer_size == buffer_size {
        return false;
    }
    let stops_when_full = snapshot.log_enable && snapshot.stop_when_full;
    let dropped = snapshot
        .records
        .len()
        .saturating_sub(room(buffer_size, stops_when_full));
    log_warn!(
        log = %snapshot.object_identifier,
        saved = snapshot.buffer_size,
        configured = buffer_size,
        dropped,
        "Reopening a log at the configured Buffer_Size, not the saved one"
    );
    snapshot.records.drain(..dropped);
    snapshot.buffer_size = buffer_size;
    true
}

/// How many records a log resized to `buffer_size` keeps: all that fit,
/// and one fewer for a log that stops when full.
pub(crate) fn room(buffer_size: u32, stops_when_full: bool) -> usize {
    if stops_when_full {
        (buffer_size as usize).saturating_sub(1)
    } else {
        buffer_size as usize
    }
}

/// The parts of a log object its storage works with. Each log implements it
/// and gets the hooks below.
pub(crate) trait DurableLog: BACnetObject {
    /// The log's record family.
    type Record: SnapshotRecord;

    /// The state an image would hold now.
    fn log_state(&self) -> LogState;

    /// The storage, if the log has one.
    fn store(&self) -> Option<&LogStore<Self::Record>>;

    /// The log's reporting settings: its BUFFER_READY state, and a Trend
    /// Log's COV settings.
    fn reporting(&self) -> (&BufferReadyReporting, Option<&CovSettings>);

    /// [`reporting`](Self::reporting), to change.
    fn reporting_mut(&mut self) -> (&mut BufferReadyReporting, Option<&mut CovSettings>);

    /// The Description the log serves, for a written one it keeps (#2364).
    fn description_mut(&mut self) -> &mut String;

    /// The storage, if the log has one, and the resident records, borrowed
    /// together.
    fn durable_parts(
        &mut self,
    ) -> (
        Option<&mut LogStore<Self::Record>>,
        &LogRecordBuffer<Self::Record>,
    );

    /// Append the owed LOG_INTERRUPTED record, stamped with the clock's time
    /// or, without a valid clock, `fallback`; returns whether it went in.
    fn record_owed_interruption(&mut self, fallback: Option<(Date, Time)>) -> bool;

    /// Record the owed LOG_INTERRUPTED, if any, at the clock's time or else
    /// at `fallback`, the timestamp of a record about to land.
    fn settle_interruption(&mut self, fallback: Option<(Date, Time)>) {
        let owed = matches!(self.durable_parts().0, Some(store) if store.interruption_pending());
        if owed && self.record_owed_interruption(fallback) {
            if let Some(store) = self.durable_parts().0 {
                store.interruption_recorded();
            }
            self.journal_changes();
        }
    }

    /// Hand the log's storage what changed since the last hook, as when a
    /// record has landed; the journal is synchronized once the cadence's
    /// count of records is reached.
    fn journal_changes(&mut self) {
        self.hand_over(SyncWhen::Counted);
    }

    /// The server's monotonic pass at `now`: hand over what changed, and
    /// synchronize the journal when the cadence's interval has run out.
    fn journal_at(&mut self, now: Duration) {
        self.settle_interruption(None);
        self.hand_over(SyncWhen::Pass(now));
    }

    /// Whether the log has storage it still hands its changes to: none
    /// without storage, and none once it has let go of it.
    fn stores(&self) -> bool {
        self.store().is_some_and(|store| !store.is_released())
    }

    /// Hand the log's storage what changed, to be synchronized as `when`
    /// says. Nothing while a staged write holds the storage, or once the
    /// log has let go of it.
    fn hand_over(&mut self, when: SyncWhen) {
        if self.store().is_none_or(LogStore::staged) {
            return;
        }
        let state = self.log_state();
        if !self.stores() {
            if let Some(store) = self.durable_parts().0 {
                store.note_unstored(&state);
            }
            return;
        }
        if let (Some(store), buffer) = self.durable_parts() {
            store.hand_over(state, buffer, when);
        }
    }

    /// The last hand-over, as the server stops or the log drops: drop a
    /// staged write no request is left to take, hand over what changed,
    /// ask for the journal to be synchronized, and return the wait for
    /// every storage call queued, or `None` without storage.
    fn journal_final(&mut self) -> Option<SaveWait> {
        if !self.stores() {
            return None;
        }
        if let Some(store) = self.durable_parts().0 {
            store.drop_staged();
        }
        self.hand_over(SyncWhen::Now);
        self.durable_parts().0.map(|store| store.idle())
    }

    /// Let go of the storage, as the server's stop does after
    /// [`journal_final`](Self::journal_final) and its wait: make that last
    /// hand-over if it was not made, which queues it and calls no
    /// storage, and stop handing over. Returns the rest
    /// ([`LogStore::release`]) for the caller to finish off its guard;
    /// the storage's lock is free once that is finished. `None` without
    /// storage, and when the log let go before.
    fn release_storage(&mut self) -> Option<crate::durable::StorageRelease> {
        let _ = self.journal_final();
        self.durable_parts().0.and_then(LogStore::release)
    }
}

/// Implement [`DurableWrites`](crate::durable::DurableWrites) and `Drop` for
/// a [`DurableLog`]. A write of a reporting setting the log keeps stages
/// its transaction ([`staging`]); the server's stop drops a staged write no
/// request is left to take, hands over what changed, has the journal
/// synchronized and waits for that, and so does dropping it. The stop
/// then has the log let go of its storage, as a drop does, so that the
/// storage's lock is free when the stop returns.
macro_rules! impl_durable_log {
    ($log:ty) => {
        #[cfg(feature = "durable-writes")]
        impl $crate::durable::DurableWrites for $log {
            fn stage_write(
                &mut self,
                property: bacnet_types::enums::PropertyIdentifier,
                array_index: Option<u32>,
                value: &bacnet_types::primitives::PropertyValue,
            ) -> $crate::durable::StageStep {
                self.stage_writes(&[$crate::durable::PendingWrite {
                    property,
                    array_index,
                    value: value.clone(),
                }])
            }

            fn stage_writes(
                &mut self,
                writes: &[$crate::durable::PendingWrite],
            ) -> $crate::durable::StageStep {
                $crate::log_persistence::store::staging::stage_writes(self, writes)
            }

            fn release_staged_write(&mut self, staged: &$crate::durable::SaveWait) {
                $crate::log_persistence::store::staging::release(self, staged);
            }

            fn has_staged_write(&self) -> bool {
                $crate::log_persistence::store::DurableLog::store(self)
                    .is_some_and($crate::log_persistence::store::LogStore::staged)
            }

            fn settle_forgotten_writes(&mut self) -> Option<$crate::durable::SaveWait> {
                $crate::log_persistence::store::DurableLog::journal_final(self)
            }

            fn release_storage(&mut self) -> Option<$crate::durable::StorageRelease> {
                $crate::log_persistence::store::DurableLog::release_storage(self)
            }

            fn expire_staged(&mut self, now: core::time::Duration) {
                $crate::log_persistence::store::staging::expire(self, now);
            }
        }

        impl Drop for $log {
            fn drop(&mut self) {
                // The last hand-over, the wait for the writer and the
                // close, here; the writer's own drop follows.
                drop($crate::log_persistence::store::DurableLog::release_storage(
                    self,
                ));
            }
        }
    };
}

pub(crate) use impl_durable_log;
