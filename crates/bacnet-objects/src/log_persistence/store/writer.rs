//! The writer's side of a durable log: every storage call after the log
//! has opened, made one at a time in the order the log's side queued the
//! work (`durable`'s writer thread with std, the caller's without).
//!
//! There is one writer for every image family
//! ([`ImageFamily`]): the family gives the image's codec,
//! its applier, its count and the [`Policy`](super::family::Policy) read
//! below; everything else here is the same for all of them.
//!
//! # Order
//!
//! One pass, for whatever is queued when it starts:
//!
//! 1. **An image from memory** (a resync), if the log's side queued one:
//!    take the next number of the counter, write the image under it into
//!    the spare slot, synchronize the slot, then empty the journal with a
//!    mark for that image. Storage that had failed takes appends again
//!    only after this.
//! 2. **Append**: the queued entries become one transaction under the
//!    next number, written at the journal's end. A journal that would
//!    pass its hard cap is checkpointed first, to the end. A writer that
//!    ran behind its log can find more queued than a whole journal may
//!    hold: that goes in as several transactions, each a run of what the
//!    log's side queued as long as fits, with a checkpoint before each
//!    run there is no room for. It is not a failure.
//! 3. **Sync**, when the log's side asked for one and something was
//!    appended since the last: synchronize the journal, then append a
//!    sync marker (below), unless the family takes none.
//! 4. **Checkpoint**, when the journal has reached the larger of 64 KiB
//!    and the last image's size and nothing more is queued: read the valid
//!    slot and the journal, replay strictly to exactly the last number
//!    and count written, write the image under that number into the spare
//!    slot, synchronize it, then empty the journal with its mark. It gives
//!    way between parts to a caller waiting under the guard and to a queue
//!    half way to its bound, unless the journal is at its hard cap.
//!
//! Any error stops the pass, and the writer refuses every later pass
//! until an image from memory has landed (step 1): what storage holds
//! after a failed call is in doubt, and the log's side has served what
//! was queued.
//!
//! # The counter
//!
//! One counter numbers the transactions and the images from memory. A
//! number is spent when it is taken, whether or not the call it was taken
//! for succeeds: a failed append may have written its transaction whole.
//! A checkpoint's image takes the number of the last transaction folded
//! into it, and spends none.
//!
//! # The spare slot
//!
//! `valid` is the slot of the newest image known whole: the one loaded,
//! or the last one written and synchronized. Only the other is ever
//! written.
//!
//! # The sync marker
//!
//! After each sync of the journal that covered an append, the writer
//! appends a transaction holding one Settings entry with no octets,
//! unless the family's policy says it takes no markers. An
//! empty Settings entry changes nothing; a transaction that holds only
//! it, found whole, proves that a sync covered every octet before it. A
//! start uses that to tell damage to synchronized transactions from what
//! a power loss does to appends no sync had covered ([`super::replay`]).

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::marker::PhantomData;
use core::ops::Range;
use core::sync::atomic::Ordering;

use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

use super::delta::Pending;
use super::family::{Apply, ImageFamily};
use super::start::{Starting, Unfinished};
use super::{MAX_QUEUED_OCTETS, MAX_QUEUED_TRANSACTIONS, MIN_CHECKPOINT_OCTETS};
use crate::log_persistence::storage::{LogPart, LogStorage};
use crate::prelude::*;
use crate::snapshot::journal::{
    self, Entry, Mark, StrictReplay, TRANSACTIONS_OFFSET, TransactionBuilder,
};
use crate::sync::{AtomicU64, Mutex};

/// The octets a part is read or an image written in at a time; between
/// two of them a checkpoint can give way.
pub(super) const CHUNK: usize = 64 * 1024;

/// What the log's side queues for the writer, and what the writer tells
/// it. One lock, held for a few statements at a time, never across a
/// storage call.
pub(super) struct Queue<F: ImageFamily> {
    /// The transactions to append, in order.
    pub(super) pending: Pending,
    /// An image to write from this state first, in place of everything
    /// queued before it.
    pub(super) resync: Option<F::Snapshot>,
    /// Synchronize the journal after the appends.
    pub(super) sync: bool,
    /// Callers waiting for the writer under the guard.
    pub(super) waiters: u32,
    /// The journal's octets, as of the writer's last pass.
    pub(super) journal_len: usize,
    /// The most the journal may hold before a checkpoint must run through.
    pub(super) hard_cap: usize,
    /// The writer takes nothing until an image from memory has landed.
    pub(super) refusing: bool,
    /// Storage failed and no image from memory has landed since, as of
    /// the writer's last pass. Unlike `refusing`, an image queued or
    /// being written does not clear it: only one that lands does.
    pub(super) fault: bool,
    /// How many times an image from memory has dropped queued
    /// transactions in its place ([`Wake::queued_at`]).
    pub(super) dropped: u64,
    /// The start owes the copy of a damaged journal, and the writer holds
    /// it unfinished ([`WriterSide::owing`]).
    pub(super) copy_owed: bool,
    /// For tests: how long the writer waits before it takes the queue,
    /// as a thread woken late does. The log runs ahead of it meanwhile.
    #[cfg(all(test, feature = "std"))]
    pub(super) late: core::time::Duration,
}

impl<F: ImageFamily> Queue<F> {
    pub(super) fn new(journal: &Journal<F>) -> Self {
        Self {
            pending: Pending::default(),
            resync: None,
            sync: false,
            waiters: 0,
            journal_len: journal.journal_len,
            hard_cap: journal.hard_cap(),
            refusing: false,
            fault: false,
            dropped: 0,
            copy_owed: false,
            #[cfg(all(test, feature = "std"))]
            late: core::time::Duration::ZERO,
        }
    }

    /// Whether there is anything for the writer to take.
    pub(super) fn has_work(&self) -> bool {
        self.resync.is_some() || self.sync || !self.pending.is_empty()
    }

    /// Whether a checkpoint that need not run through gives way: a caller
    /// waits under the guard, an image from memory is queued, or the queue
    /// is half way to its bound.
    fn presses(&self) -> bool {
        self.waiters > 0
            || self.resync.is_some()
            || self.pending.transactions() >= MAX_QUEUED_TRANSACTIONS / 2
            || self.pending.octets() >= MAX_QUEUED_OCTETS / 2
            // A family that queues one transaction a change queues it for
            // a request waiting on its sync.
            || (F::POLICY.one_transaction_a_change && !self.pending.is_empty())
    }
}

/// One job on the save writer: take what is queued. The work itself is in
/// the [`Queue`], so a job that replaces one not yet started loses nothing.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Wake {
    /// Synchronize the journal in this pass, whatever the queue says: the
    /// job's outcome is then that everything queued before it is durable.
    pub(super) sync: bool,
    /// Run a checkpoint that is due through in this pass: the appender
    /// is waiting at the hard cap.
    pub(super) checkpoint: bool,
    /// Make no checkpoint in this pass: the job's outcome answers a
    /// request, and a job queued after it runs the checkpoint, so the
    /// answer never waits for one (but at the hard cap, where the
    /// append must run it through first).
    pub(super) answer_first: bool,
    /// Take nothing from the queue: only run the checkpoint that is
    /// due, giving way as any does. Nothing while the writer refuses.
    pub(super) checkpoint_only: bool,
    /// For a job whose outcome answers for the transactions queued with
    /// it: the queue's [`dropped`](Queue::dropped) count then. If an image
    /// from memory has dropped queued transactions since, the job fails,
    /// since its own may have been among them: a job that only wrote the
    /// image never says it stored them.
    pub(super) queued_at: Option<u64>,
}

impl Wake {
    /// A job whose outcome is that everything queued before it is
    /// durable.
    pub(super) const fn synchronized() -> Self {
        Self {
            sync: true,
            checkpoint: false,
            answer_first: false,
            checkpoint_only: false,
            queued_at: None,
        }
    }
}

/// The step of a pass that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Writing an image from memory.
    Resync,
    /// Appending, a checkpoint the append ran through at the hard cap
    /// included; and a writer that refuses, which appends nothing.
    Append,
    /// Synchronizing the journal, or appending its marker.
    Sync,
    /// The checkpoint after the sync.
    Checkpoint,
}

/// A pass that failed, and where.
#[derive(Debug)]
pub(crate) struct Failed {
    pub(crate) stage: Stage,
    pub(crate) error: Error,
}

impl From<Failed> for Error {
    fn from(failed: Failed) -> Self {
        failed.error
    }
}

/// The outcome of a job whose transactions an image from memory dropped
/// before the writer took them. Built apart from the pass, which never
/// returns it.
#[cold]
#[inline(never)]
fn dropped_for_an_image() -> Error {
    crate::snapshot::backend_failed(
        "the change was dropped for an image from memory before it was stored",
    )
    .into()
}

/// Tag a step's error with its stage.
fn at<T>(stage: Stage, result: Result<T, Error>) -> Result<T, Failed> {
    result.map_err(|error| Failed { stage, error })
}

/// What the save writer's thread runs.
pub(super) struct WriterSide<F: ImageFamily> {
    /// `None` once the log has let go of its storage (see
    /// [`close`](Self::close)), and while `owed` holds the start.
    journal: Mutex<Option<Journal<F>>>,
    /// A start whose damaged journal's copy could not be kept, which
    /// each image from memory finishes again ([`owing`](Self::owing)).
    owed: Mutex<Option<Box<Starting<F>>>>,
    queue: Arc<Mutex<Queue<F>>>,
    generation: Arc<AtomicU64>,
}

impl<F: ImageFamily> WriterSide<F> {
    pub(super) fn new(
        journal: Journal<F>,
        queue: Arc<Mutex<Queue<F>>>,
        generation: Arc<AtomicU64>,
    ) -> Self {
        Self {
            journal: Mutex::new(Some(journal)),
            owed: Mutex::new(None),
            queue,
            generation,
        }
    }

    /// A writer for a start that owes the copy of a damaged journal: the
    /// files are as found and the storage locked. Until the copy is kept
    /// the writer takes nothing, and the image from memory a failure asks
    /// for ([`Queue::resync`]) is the start's finish, which keeps the copy
    /// first and then writes that image; changes queued behind it fail
    /// with it.
    pub(super) fn owing(
        starting: Box<Starting<F>>,
        queue: Arc<Mutex<Queue<F>>>,
        generation: Arc<AtomicU64>,
    ) -> Self {
        Self {
            journal: Mutex::new(None),
            owed: Mutex::new(Some(starting)),
            queue,
            generation,
        }
    }

    /// Finish the start that owes a copy, with the image queued as the
    /// state it writes: `None` once it has finished, or when there is no
    /// such start, for the pass to go on; the job's outcome otherwise.
    ///
    /// The image is taken under the queue's lock in one step, and an image
    /// the log queues while the start runs is left for the next pass: it
    /// holds numbers the one taken does not.
    fn finish_owed(&self, slot: &mut Option<Journal<F>>, wake: &Wake) -> Option<Result<(), Error>> {
        let mut owed = self.owed.lock();
        if owed.is_none() {
            return None;
        }
        // A checkpoint has nothing to finish with, and leaves a queued
        // image to the wake that asked for it.
        if wake.checkpoint_only {
            return Some(Ok(()));
        }
        let live = {
            let mut queue = self.queue.lock();
            let Some(live) = queue.resync.take() else {
                // A change with no image ahead of it, which the log does
                // not queue: refused, as a writer that refuses does.
                refuse(&mut queue);
                return Some(Err(refusing()));
            };
            live
        };
        let starting = owed.take()?;
        let oid = starting.journal().oid;
        let finished = starting.finish(move || live);
        let mut queue = self.queue.lock();
        match finished {
            Ok(started) => {
                let journal = started.journal;
                self.generation
                    .store(journal.image_generation, Ordering::Release);
                queue.journal_len = journal.journal_len;
                queue.hard_cap = journal.hard_cap();
                queue.copy_owed = false;
                *slot = Some(journal);
                None
            }
            Err(unfinished) => {
                // What was queued behind the image fails with it; an image
                // queued since answers the failure, with what is behind it.
                if queue.resync.is_none() {
                    refuse(&mut queue);
                }
                Some(Err(match unfinished {
                    Unfinished::CopyOwed(starting, error) => {
                        *owed = Some(starting);
                        error
                    }
                    Unfinished::ImageFailed(refusing, error) => {
                        // The copy was kept, and the image after it
                        // failed: the storage stays open and locked, and
                        // the next image from memory, on the backoff,
                        // finishes what the start did not (#3088).
                        let journal = refusing.keep();
                        queue.journal_len = journal.journal_len;
                        queue.hard_cap = journal.hard_cap();
                        queue.copy_owed = false;
                        queue.fault = true;
                        *slot = Some(journal);
                        log_warn!(
                            log = %oid,
                            %error,
                            "An Audit Log kept the copy of its damaged journal, but the image \
                             after it failed: it keeps its storage locked, refuses records, and \
                             writes the log again from memory on its backoff"
                        );
                        error
                    }
                    Unfinished::Failed(error) => {
                        // A storage call before the image failed: the
                        // start closed the storage, which the next start
                        // finds as it was.
                        queue.copy_owed = false;
                        queue.fault = true;
                        log_warn!(
                            log = %oid,
                            %error,
                            "An Audit Log kept the copy of its damaged journal, but the start \
                             failed after it: its storage is closed, and it refuses records \
                             until the next start"
                        );
                        error
                    }
                }))
            }
        }
    }

    /// One pass; see the [module](self).
    ///
    /// A checkpoint that fails after the pass synchronized the journal
    /// fails the job no more: what the job asked for is durable, and the
    /// checkpoint lost none of it (the image it was writing is the spare
    /// one). The writer refuses from then on all the same, as after any
    /// failure, and the failure is logged here, since the job's outcome
    /// no longer says it.
    pub(super) fn run(&self, wake: &Wake) -> Result<(), Error> {
        let mut journal = self.journal.lock();
        if journal.is_none()
            && let Some(outcome) = self.finish_owed(&mut journal, wake)
        {
            return outcome;
        }
        let Some(journal) = journal.as_mut() else {
            // An image from memory queued meanwhile cannot land: the log
            // goes on refusing, and storage fails it.
            let mut queue = self.queue.lock();
            queue.refusing = true;
            queue.fault = true;
            return Err(Error::invalid_config("log storage is closed"));
        };
        if wake.checkpoint_only {
            if journal.refusing {
                return Ok(());
            }
            let presses = || self.queue.lock().presses();
            let result = journal.checkpoint_due(&presses);
            return self.finish(journal, result, false);
        }
        #[cfg(all(test, feature = "std"))]
        {
            let late = self.queue.lock().late;
            if !late.is_zero() {
                std::thread::sleep(late);
            }
        }
        // The queue's buffers are swapped for the pair this pass emptied
        // last, not taken: the log's side then queues its next records
        // into space it has used before, and allocates nothing for them.
        let (resync, sync, dropped) = {
            let mut queue = self.queue.lock();
            core::mem::swap(&mut queue.pending, &mut journal.taken);
            let dropped = wake.queued_at.is_some_and(|at| at != queue.dropped);
            (
                queue.resync.take(),
                core::mem::take(&mut queue.sync),
                dropped,
            )
        };
        let pending = core::mem::take(&mut journal.taken);
        let synced = sync || wake.sync;
        let presses = || wake.answer_first || self.queue.lock().presses();
        let result = journal.pass(resync, &pending, synced, wake.checkpoint, &presses);
        journal.taken = pending;
        journal.taken.recycle();
        let result = self.finish(journal, result, synced);
        if dropped && result.is_ok() {
            return Err(dropped_for_an_image());
        }
        result
    }

    /// What a pass that `synced` the journal came to, told to the queue.
    fn finish(
        &self,
        journal: &mut Journal<F>,
        result: Result<(), Failed>,
        synced: bool,
    ) -> Result<(), Error> {
        let result = match result {
            Ok(()) => Ok(()),
            Err(failed) => {
                journal.refusing = true;
                if synced && failed.stage == Stage::Checkpoint {
                    log_warn!(
                        log = %journal.oid,
                        error = %failed.error,
                        "A log's checkpoint failed after its journal was synchronized: nothing \
                         synchronized is lost, and the log is written again whole from memory \
                         before it journals more"
                    );
                    Ok(())
                } else {
                    Err(failed.error)
                }
            }
        };
        self.generation
            .store(journal.image_generation, Ordering::Release);
        let mut queue = self.queue.lock();
        queue.journal_len = journal.journal_len;
        queue.hard_cap = journal.hard_cap();
        // An image queued since this pass began is the answer to a failure
        // it does not know of yet.
        queue.refusing = journal.refusing && queue.resync.is_none();
        queue.fault = journal.refusing;
        result
    }
}

impl<F: ImageFamily> WriterSide<F> {
    /// Let go of the storage, and close it. The log's store calls this
    /// once its writer has nothing left to run, so the storage's lock is
    /// free when the log's release or drop returns: not whenever the
    /// writer's thread has finished exiting, and not whenever the last
    /// handle on the storage goes, which may be the application's. A log
    /// dropped and built again on the same files finds them unlocked.
    pub(super) fn close(&self) {
        if let Some(journal) = self.journal.lock().take() {
            journal.storage.close();
        }
        // A start still owed its copy closes its storage as it goes.
        drop(self.owed.lock().take());
    }
}

/// The most a family's journal ever holds beside an image of
/// `image_len` octets: twice the length a checkpoint is due at (the
/// image's size, and never under 64 KiB), or the family's floor if that
/// is more, and never more than a slot may.
pub(super) fn hard_cap_beside<F: ImageFamily>(image_len: usize) -> usize {
    image_len
        .max(MIN_CHECKPOINT_OCTETS)
        .saturating_mul(2)
        .max(F::MIN_HARD_CAP)
        .min(F::MAX_IMAGE_OCTETS)
}

/// What a checkpoint came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Checkpoint {
    /// The image is in its slot and the journal is empty.
    Done,
    /// It gave way; the spare slot is empty and nothing else changed.
    GaveWay,
}

/// The writer's own state: where storage stands.
pub(super) struct Journal<F: ImageFamily> {
    oid: ObjectIdentifier,
    storage: Arc<dyn LogStorage>,
    /// The last number spent.
    counter: u64,
    /// The number of the last transaction the journal holds; the image's
    /// generation when it holds none.
    last_number: u64,
    /// Total_Record_Count as storage holds it: the image's, moved on by
    /// each record appended.
    total_record_count: u64,
    /// The slot of the newest image known whole.
    valid: Option<usize>,
    image_generation: u64,
    image_total_record_count: u64,
    /// That image's octets.
    image_len: usize,
    /// The journal's octets.
    pub(super) journal_len: usize,
    /// Something was appended since the last sync.
    unsynced: bool,
    /// A call failed: nothing is taken until an image from memory lands.
    refusing: bool,
    /// The queue's buffers as the last pass left them, emptied: the next
    /// pass gives them back to the queue for the ones it takes.
    taken: Pending,
    family: PhantomData<fn() -> F>,
}

/// Where storage stood when a start had put it in order.
pub(super) struct Opened {
    pub(super) counter: u64,
    pub(super) last_number: u64,
    pub(super) total_record_count: u64,
    pub(super) valid: Option<usize>,
    pub(super) image_generation: u64,
    pub(super) image_total_record_count: u64,
    pub(super) image_len: usize,
    pub(super) journal_len: usize,
}

fn refusing() -> Error {
    crate::snapshot::backend_failed(
        "log storage failed earlier; nothing is appended until an image from memory lands",
    )
    .into()
}

/// The writer refuses until an image from memory lands, and what is
/// queued fails: its jobs find the count of drops moved
/// ([`Wake::queued_at`]), so no later image answers for them.
fn refuse<F: ImageFamily>(queue: &mut Queue<F>) {
    if !queue.pending.is_empty() {
        queue.dropped = queue.dropped.wrapping_add(1);
    }
    queue.pending.clear();
    queue.refusing = true;
}

impl<F: ImageFamily> Journal<F> {
    pub(super) fn new(oid: ObjectIdentifier, storage: Arc<dyn LogStorage>, at: Opened) -> Self {
        Self {
            oid,
            storage,
            counter: at.counter,
            last_number: at.last_number,
            total_record_count: at.total_record_count,
            valid: at.valid,
            image_generation: at.image_generation,
            image_total_record_count: at.image_total_record_count,
            image_len: at.image_len,
            journal_len: at.journal_len,
            unsynced: false,
            refusing: false,
            taken: Pending::default(),
            family: PhantomData,
        }
    }

    pub(super) fn image_generation(&self) -> u64 {
        self.image_generation
    }

    /// A call failed outside a writer's pass (a start's image): nothing is
    /// taken until an image from memory lands, as after a pass that
    /// failed.
    pub(super) fn refuse_until_image(&mut self) {
        self.refusing = true;
    }

    /// The newest image's octets.
    pub(super) fn image_len(&self) -> usize {
        self.image_len
    }

    /// The journal length a checkpoint is due at: the image's size, and
    /// never under 64 KiB.
    fn due(&self) -> usize {
        self.image_len.max(MIN_CHECKPOINT_OCTETS)
    }

    /// The most the journal ever holds; see [`hard_cap_beside`].
    pub(super) fn hard_cap(&self) -> usize {
        hard_cap_beside::<F>(self.image_len)
    }

    /// The next number of the counter, spent as it is taken. A counter at
    /// its end is reported by that name: the log can change no more.
    fn next_number(&mut self) -> Result<u64, Error> {
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or_else(|| Error::limit_reached("log journal transaction counter is exhausted"))?;
        Ok(self.counter)
    }

    /// One pass over what the queue held; see the [module](self). A
    /// failure says at which step.
    pub(super) fn pass(
        &mut self,
        resync: Option<F::Snapshot>,
        pending: &Pending,
        sync: bool,
        checkpoint: bool,
        presses: &dyn Fn() -> bool,
    ) -> Result<(), Failed> {
        if let Some(mut snapshot) = resync {
            at(Stage::Resync, self.write_resync(&mut snapshot))?;
        }
        if self.refusing {
            return at(Stage::Append, Err(refusing()));
        }
        if !pending.is_empty() {
            at(Stage::Append, self.append(pending))?;
        }
        if sync {
            at(Stage::Sync, self.sync())?;
        }
        if checkpoint {
            // The appender is waiting at the hard cap.
            if self.checkpoint_is_due() {
                at(Stage::Checkpoint, self.checkpoint(&|| false))?;
            }
            return Ok(());
        }
        self.checkpoint_due(presses)
    }

    /// Whether the journal has reached the length a checkpoint is due at
    /// and holds a transaction the image does not.
    fn checkpoint_is_due(&self) -> bool {
        self.journal_len >= self.due() && self.last_number != self.image_generation
    }

    /// The checkpoint, if one is due and nothing `presses`.
    pub(super) fn checkpoint_due(&mut self, presses: &dyn Fn() -> bool) -> Result<(), Failed> {
        if self.checkpoint_is_due() && !presses() {
            at(Stage::Checkpoint, self.checkpoint(presses))?;
        }
        Ok(())
    }

    /// Append what is queued: as one transaction when the journal has
    /// room for it, which it nearly always has. A writer that ran behind
    /// its log can find more queued than the journal may hold at once;
    /// that is appended a run of the queued transactions at a time, each
    /// run as long as fits, with a checkpoint before each run the journal
    /// has no room for. Only one change of the log longer than a whole
    /// journal is refused.
    ///
    /// A run is never longer than one transaction may be
    /// ([`journal::MAX_TRANSACTION_LEN`]), however much room the journal
    /// has: two queued transactions that each fit one would otherwise be
    /// joined into one the codec refuses, after its number was spent. And
    /// a family whose policy says so gets a transaction for each one
    /// queued.
    pub(super) fn append(&mut self, pending: &Pending) -> Result<(), Error> {
        let queued = pending.transactions();
        let mut from = 0;
        while from < queued {
            // The most a run may end at: the next one alone, or the rest.
            let most = if F::POLICY.one_transaction_a_change {
                from + 1
            } else {
                queued
            };
            let mut room = self.hard_cap().saturating_sub(self.journal_len);
            let wanted = pending
                .run_octets(from..most)
                .min(journal::MAX_TRANSACTION_LEN);
            if wanted > room && self.last_number != self.image_generation {
                // At the hard cap the checkpoint runs through first.
                self.checkpoint(&|| false)?;
                room = self.hard_cap().saturating_sub(self.journal_len);
            }
            let to = pending
                .fitting(from, room.min(journal::MAX_TRANSACTION_LEN))
                .min(most);
            if to == from {
                return Err(Error::limit_reached(
                    "log journal transaction is longer than the journal may be",
                ));
            }
            self.append_run(pending, from..to)?;
            from = to;
        }
        Ok(())
    }

    /// Append queued transactions `run` as one transaction, which the
    /// journal has room for.
    fn append_run(&mut self, pending: &Pending, run: Range<usize>) -> Result<(), Error> {
        let number = self.next_number()?;
        let mut transaction = TransactionBuilder::new(number);
        for entry in pending.entries(run.clone()) {
            transaction.push(&entry)?;
        }
        let octets = transaction.finish()?;
        if self.journal_len.saturating_add(octets.len()) > self.hard_cap() {
            return Err(Error::limit_reached(
                "log journal transaction is longer than the journal may be",
            ));
        }
        // A transaction follows on from the one before it by number.
        debug_assert_eq!(self.last_number.checked_add(1), Some(number));
        self.storage.append(&octets)?;
        self.journal_len += octets.len();
        self.last_number = number;
        if let Some(count) = pending.last_sequence_number(run) {
            self.total_record_count = count;
        }
        self.unsynced = true;
        Ok(())
    }

    /// Synchronize the journal, if anything was appended since the last
    /// sync, and append the marker that says so, for a family that takes
    /// markers.
    pub(super) fn sync(&mut self) -> Result<(), Error> {
        if !self.unsynced {
            return Ok(());
        }
        self.storage.sync()?;
        self.unsynced = false;
        if F::POLICY.no_sync_markers {
            return Ok(());
        }
        let marker_len = journal::TRANSACTION_HEADER_LEN + 1 + 4 + journal::TRANSACTION_TRAILER_LEN;
        if self.journal_len.saturating_add(marker_len) > self.hard_cap() {
            // No room: the checkpoint that is due empties the journal.
            return Ok(());
        }
        let number = self.next_number()?;
        let mut marker = TransactionBuilder::new(number);
        marker.push(&Entry::Settings(&[]))?;
        let octets = marker.finish()?;
        self.storage.append(&octets)?;
        self.journal_len += octets.len();
        self.last_number = number;
        Ok(())
    }

    /// Write `snapshot`, numbered here, as the newest image, and empty the
    /// journal after it.
    pub(super) fn write_resync(&mut self, snapshot: &mut F::Snapshot) -> Result<(), Error> {
        let number = self.next_number()?;
        F::set_generation(snapshot, number);
        let image = F::encode(snapshot)?;
        self.write_image(&image, &|| false)?;
        self.image_written(number, F::total_record_count(snapshot), image.len())
    }

    /// The image is whole in the spare slot: it is the valid one now.
    /// Empty the journal behind it.
    fn image_written(&mut self, generation: u64, total: u64, len: usize) -> Result<(), Error> {
        self.valid = Some(self.spare());
        self.image_generation = generation;
        self.image_total_record_count = total;
        self.image_len = len;
        let mark = Mark {
            generation,
            total_record_count: total,
        }
        .encode()?;
        self.storage.empty_journal(&mark)?;
        self.journal_len = TRANSACTIONS_OFFSET;
        self.last_number = generation;
        self.total_record_count = total;
        self.unsynced = false;
        self.refusing = false;
        Ok(())
    }

    /// The slot that does not hold the newest image known whole.
    fn spare(&self) -> usize {
        match self.valid {
            Some(0) => 1,
            _ => 0,
        }
    }

    /// Write `image` into the spare slot in parts and synchronize it.
    /// Returns false, with the slot emptied again, if `presses` said to
    /// give way between two parts.
    fn write_image(&mut self, image: &[u8], presses: &dyn Fn() -> bool) -> Result<bool, Error> {
        self.storage.begin_image(self.spare())?;
        for part in image.chunks(CHUNK) {
            if presses() {
                self.storage.abandon_image()?;
                return Ok(false);
            }
            self.storage.write_image(part)?;
        }
        self.storage.finish_image()?;
        Ok(true)
    }

    /// Fold the journal into a new image, from storage alone.
    fn checkpoint(&mut self, presses: &dyn Fn() -> bool) -> Result<Checkpoint, Error> {
        let Some(valid) = self.valid.and_then(LogPart::slot) else {
            return Err(crate::snapshot::backend_failed("log has no image to checkpoint").into());
        };
        let Some(slot) = read_part(&*self.storage, valid, F::MAX_IMAGE_OCTETS, presses)? else {
            return Ok(Checkpoint::GaveWay);
        };
        let image = F::decode(&slot, self.oid)?;
        drop(slot);
        if F::generation(&image) != self.image_generation {
            return Err(crate::snapshot::damaged(
                "valid slot does not hold the image the journal follows",
            )
            .in_format(F::WHAT)
            .into());
        }
        let Some(journal) = read_part(&*self.storage, LogPart::Journal, self.hard_cap(), presses)?
        else {
            return Ok(Checkpoint::GaveWay);
        };
        let mut replaying = F::replaying(image);
        let mut replay = StrictReplay::new(self.oid, &journal, replaying.image(), F::CYCLE)?;
        let mut since_look = 0usize;
        while let Some(transaction) = replay.next_transaction() {
            if let Err(detail) = replaying.apply(transaction.entries()) {
                replay.refuse(detail);
            }
            since_look += transaction.encoded_len();
            if since_look >= CHUNK {
                since_look = 0;
                if presses() {
                    return Ok(Checkpoint::GaveWay);
                }
            }
        }
        // Exactly what was written, or no image: never an older state
        // under a newer number.
        replay.finish(self.last_number, self.total_record_count)?;
        drop(journal);
        let mut snapshot = replaying.into_snapshot();
        F::set_generation(&mut snapshot, self.last_number);
        let total = F::total_record_count(&snapshot);
        let image = F::encode(&snapshot)?;
        drop(snapshot);
        if !self.write_image(&image, presses)? {
            return Ok(Checkpoint::GaveWay);
        }
        self.image_written(self.last_number, total, image.len())?;
        Ok(Checkpoint::Done)
    }
}

/// Read `part` whole, a chunk at a time, into a buffer that grows with
/// what is read: `None` if `presses` said to give way between two chunks.
/// A part longer than `most` is refused.
pub(super) fn read_part(
    storage: &dyn LogStorage,
    part: LogPart,
    most: usize,
    presses: &dyn Fn() -> bool,
) -> Result<Option<Vec<u8>>, Error> {
    let mut octets = Vec::new();
    loop {
        let held = octets.len();
        if held > most {
            return Err(Error::limit_reached(
                "log storage part is longer than it may be",
            ));
        }
        octets.resize(held + CHUNK, 0);
        let read = storage.read(part, held, octets.get_mut(held..).unwrap_or_default())?;
        octets.truncate(held + read.min(CHUNK));
        if read < CHUNK {
            return Ok(Some(octets));
        }
        if presses() {
            return Ok(None);
        }
    }
}
