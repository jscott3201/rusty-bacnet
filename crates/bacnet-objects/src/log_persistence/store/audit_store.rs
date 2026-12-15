//! The Audit Log's storage (#2921 part 2, PR 5c): the shared writer and
//! start ([`super::writer`], [`super::start`]) under the
//! [`AuditLogs`] family, as the log object drives them.
//!
//! The object builds each request's changes as one transaction under the
//! database guard and hands it here ([`AuditStore::queue`]); nothing here
//! calls storage on the caller's thread after the start. The writer's job
//! for it appends the transaction and synchronizes the journal, and its
//! ticket is the request's wait: the object takes the change, and the
//! request is answered, only once that job came back `Ok`. The
//! checkpoint the append makes due runs in a job of its own after it
//! ([`Wake::answer_first`]), so no answer waits for one but at the
//! journal's hard cap.
//!
//! A job that fails leaves the writer refusing until an image from memory
//! lands. The object refuses records meanwhile, and asks for that image
//! at once and then after a wait that doubles from a second to a minute
//! ([`AuditStore::retry_due`]), as the three logs do.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::sync::atomic::Ordering;
use core::time::Duration;

use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

use super::audit::AuditLogs;
use super::delta::Pending;
use super::start;
use super::writer::{Queue, Wake, WriterSide};
use super::{CloseStorage, FIRST_RETRY, LONGEST_RETRY};
use crate::audit::AuditLogSnapshot;
use crate::durable::{SaveTicket, SaveWriter, StorageRelease};
use crate::log_persistence::storage::{LockPolicy, LogStorage};
use crate::sync::{AtomicU64, Mutex};

/// An Audit Log's storage once its start has come through.
pub(crate) struct AuditStore {
    oid: ObjectIdentifier,
    writer: SaveWriter<Wake>,
    /// Lets go of the storage once `writer`, declared before it and so
    /// dropped first, has ended.
    close: CloseStorage<AuditLogs>,
    queue: Arc<Mutex<Queue<AuditLogs>>>,
    /// The generation of the newest image storage holds.
    generation: Arc<AtomicU64>,
    /// The octets the state the log serves takes as an image, by the
    /// measure a replay keeps ([`super::audit::Replaying::try_apply`]).
    image_octets: usize,
    /// The wait before the next image from memory, while refusing; `None`
    /// before the first.
    retry_delay: Option<Duration>,
    /// When that wait ends, once a pass has started it.
    retry_at: Option<Duration>,
    released: bool,
    /// The storage fault last seen by [`note_fault`](Self::note_fault).
    faulted: bool,
    /// Debug builds: the change jobs queued and not yet run, so
    /// [`resync`](Self::resync) can check its rule.
    #[cfg(debug_assertions)]
    unsettled: alloc::vec::Vec<SaveTicket>,
    /// Tests: run once at the start of the next
    /// [`refusing`](Self::refusing); see
    /// [`before_refusing`](Self::before_refusing).
    #[cfg(all(test, feature = "std"))]
    before_refusing: Option<BeforeRefusing>,
}

/// Tests: a hook [`AuditStore::refusing`] runs once.
#[cfg(all(test, feature = "std"))]
type BeforeRefusing = Box<dyn FnOnce(&AuditStore) + Send + Sync>;

/// An Audit Log's storage, opened and read, while the log takes the state
/// it held; see [`AuditStore::open`].
pub(crate) struct AuditOpening {
    starting: start::Starting<AuditLogs>,
    image_octets: Option<usize>,
}

/// What a start read.
pub(crate) struct AuditRead {
    /// The state storage held; `None` for a new log.
    pub(crate) snapshot: Option<AuditLogSnapshot>,
    /// Total_Record_Count for a log that starts as configured: past
    /// every number a damaged journal shows was given out.
    pub(crate) total_record_count: u64,
}

impl AuditStore {
    /// Open `storage` and read it, as a start does ([`start`]), refusing
    /// storage that keeps no second writer out unless `lock` allows it.
    /// Nothing is written before [`AuditOpening::finish`], so a log that
    /// refuses what was read leaves its storage as it was found.
    pub(crate) fn open(
        oid: ObjectIdentifier,
        storage: Arc<dyn LogStorage>,
        lock: LockPolicy,
    ) -> Result<(AuditOpening, AuditRead), Error> {
        let read = start::read::<AuditLogs>(oid, storage, lock)?;
        Ok((
            AuditOpening {
                starting: read.starting,
                image_octets: read.image_octets,
            },
            AuditRead {
                snapshot: read.snapshot,
                total_record_count: read.total_record_count,
            },
        ))
    }

    fn started(
        oid: ObjectIdentifier,
        journal: super::writer::Journal<AuditLogs>,
        image_octets: usize,
    ) -> Self {
        let generation = Arc::new(AtomicU64::new(journal.image_generation()));
        let queue = Arc::new(Mutex::new(Queue::new(&journal)));
        let side = WriterSide::new(journal, Arc::clone(&queue), Arc::clone(&generation));
        Self::running(oid, side, queue, generation, image_octets)
    }

    /// A store whose start owes the copy of a damaged journal: the log
    /// serves what it read and refuses records, and each image from
    /// memory, on the backoff of one after a failure, tries the copy
    /// again and finishes the start ([`WriterSide::owing`]).
    fn owing(
        oid: ObjectIdentifier,
        starting: Box<start::Starting<AuditLogs>>,
        image_octets: usize,
    ) -> Self {
        let generation = Arc::new(AtomicU64::new(starting.journal().image_generation()));
        let mut queue = Queue::new(starting.journal());
        queue.refusing = true;
        queue.copy_owed = true;
        let queue = Arc::new(Mutex::new(queue));
        let side = WriterSide::owing(starting, Arc::clone(&queue), Arc::clone(&generation));
        Self::running(oid, side, queue, generation, image_octets)
    }

    fn running(
        oid: ObjectIdentifier,
        side: WriterSide<AuditLogs>,
        queue: Arc<Mutex<Queue<AuditLogs>>>,
        generation: Arc<AtomicU64>,
        image_octets: usize,
    ) -> Self {
        let side = Arc::new(side);
        let close = CloseStorage(Arc::clone(&side));
        let told = Arc::clone(&queue);
        let writer = SaveWriter::new(
            format!("bacnet-al-{}-save", oid.instance_number()),
            move |wake: &Wake| side.run(wake),
            move |_, result| {
                let Err(error) = result else { return };
                // A job fails either with storage, which the writer then
                // refuses, or because an image from memory took its
                // change's place before it was stored ([`Wake::queued_at`]).
                let (refusing, copy_owed) = {
                    let queue = told.lock();
                    (queue.refusing, queue.copy_owed)
                };
                if copy_owed {
                    log_warn!(
                        audit_log = %oid,
                        %error,
                        "An Audit Log still cannot keep the copy of its damaged journal: it serves \
                         what it loaded, refuses records, and tries again on a backoff"
                    );
                } else if refusing {
                    log_warn!(
                        audit_log = %oid,
                        %error,
                        "An Audit Log could not store a change: it refuses records until it \
                         has been written again whole from memory, now and then on a backoff"
                    );
                } else {
                    log_warn!(
                        audit_log = %oid,
                        %error,
                        "An Audit Log refused a change that an image of the state it serves \
                         took the place of before it was stored"
                    );
                }
            },
        );
        Self {
            oid,
            writer,
            close,
            queue,
            generation,
            image_octets,
            retry_delay: None,
            retry_at: None,
            released: false,
            faulted: false,
            #[cfg(debug_assertions)]
            unsettled: alloc::vec::Vec::new(),
            #[cfg(all(test, feature = "std"))]
            before_refusing: None,
        }
    }

    /// The generation of the newest image storage holds.
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// The octets the served state takes as an image.
    pub(crate) fn image_octets(&self) -> usize {
        self.image_octets
    }

    /// The served state took a change that leaves it `octets` long.
    pub(crate) fn set_image_octets(&mut self, octets: usize) {
        self.image_octets = octets;
    }

    /// Whether storage failed and no image from memory that answers the
    /// failure is queued: the log takes no change meanwhile. A change
    /// queued behind such an image is appended once it lands, and fails
    /// with it if it does not. Once an image from memory has landed, and
    /// none is queued or owed, the next failure starts the wait from a
    /// second again. An image the writer has taken and is still writing
    /// has not landed: a call meanwhile, such as the server's pass on slow
    /// storage, keeps the wait, which then doubles if the image fails.
    pub(crate) fn refusing(&mut self) -> bool {
        #[cfg(all(test, feature = "std"))]
        if let Some(hook) = self.before_refusing.take() {
            hook(self);
        }
        let queue = Arc::clone(&self.queue);
        let queue = queue.lock();
        if queue.refusing {
            return true;
        }
        if !queue.fault && queue.resync.is_none() && !queue.copy_owed {
            self.retry_delay = None;
            self.retry_at = None;
        }
        false
    }

    /// Whether storage fails the log, for its Reliability: it failed and
    /// no image from memory has landed since (one queued or being written
    /// has not), or the copy of a damaged journal is owed.
    pub(crate) fn storage_fault(&self) -> bool {
        let queue = self.queue.lock();
        queue.fault || queue.copy_owed
    }

    /// Whether the start still owes the copy of a damaged journal: the
    /// log refuses records until it is kept.
    pub(crate) fn copy_owed(&self) -> bool {
        self.queue.lock().copy_owed
    }

    /// Say when the storage fault clears; the writer warns as it starts.
    pub(crate) fn note_fault(&mut self) {
        let faulted = self.storage_fault();
        if core::mem::replace(&mut self.faulted, faulted) && !faulted {
            log_warn!(
                audit_log = %self.oid,
                "An Audit Log's storage is sound again: it takes records, and its Reliability \
                 no longer reports the fault"
            );
        }
    }

    /// Whether the log has let go of its storage.
    #[cfg(feature = "durable-writes")]
    pub(crate) fn is_released(&self) -> bool {
        self.released
    }

    /// Queue `transaction`'s queued transactions as one, and a job that
    /// appends it and synchronizes the journal: the ticket's outcome is
    /// the change's, and an image from memory that drops the transaction
    /// before the writer takes it fails the job ([`Wake::queued_at`]). A
    /// job that runs the checkpoint follows it.
    pub(crate) fn queue(&mut self, transaction: &Pending) -> SaveTicket {
        let dropped = {
            let mut queue = self.queue.lock();
            queue.pending.queue_as_one(transaction);
            queue.dropped
        };
        let ticket = self.writer.submit(Wake {
            sync: true,
            answer_first: true,
            queued_at: Some(dropped),
            ..Wake::default()
        });
        self.writer.submit_coalescing(Wake {
            checkpoint_only: true,
            ..Wake::default()
        });
        #[cfg(debug_assertions)]
        {
            self.unsettled.retain(|queued| !queued.is_done());
            self.unsettled.push(ticket.clone());
        }
        ticket
    }

    /// Queue an image of `served` from memory in place of anything queued:
    /// after a failure, or to put storage back to the state served after
    /// a staged change was dropped. The image is synchronized whole. A
    /// change it drops fails its job, so the log must not call this while
    /// a change it may take is queued or staged.
    ///
    /// At most one change job may still be to run, the log's own staged
    /// change that the image drops; a debug build checks it.
    pub(crate) fn resync(&mut self, served: AuditLogSnapshot) {
        #[cfg(debug_assertions)]
        {
            self.unsettled.retain(|queued| !queued.is_done());
            debug_assert!(
                self.unsettled.len() <= 1,
                "an image from memory was queued with {} change jobs yet to run; \
                 one change job at most may be",
                self.unsettled.len()
            );
        }
        {
            let mut queue = self.queue.lock();
            if !queue.pending.is_empty() {
                queue.dropped = queue.dropped.wrapping_add(1);
            }
            queue.pending.clear();
            queue.refusing = false;
            queue.resync = Some(served);
        }
        self.writer.submit_coalescing(Wake::default());
    }

    /// Whether a refusing log writes its image again now: at once after
    /// the failure is first seen, then at the server's pass once a wait
    /// that doubles from a second to a minute has run, counted from the
    /// pass at `now` that started it. `None` for `now` is a call off the
    /// pass, which only the first image is due at.
    pub(crate) fn retry_due(&mut self, now: Option<Duration>) -> bool {
        let Some(delay) = self.retry_delay else {
            self.retry_delay = Some(FIRST_RETRY);
            self.retry_at = None;
            return true;
        };
        let due = match (now, self.retry_at) {
            (None, _) => false,
            // A clock that moved back starts the wait again.
            (Some(now), Some(at)) if at.saturating_sub(delay) <= now => now >= at,
            (Some(now), _) => {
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

    /// For tests: run `hook` once, at the start of the next
    /// [`refusing`](Self::refusing), as the log is about to queue a
    /// change. A hook that lets a held writer job fail and waits for it
    /// lands that failure inside a call that has already checked for one.
    #[cfg(all(test, feature = "std"))]
    pub(crate) fn before_refusing(
        &mut self,
        hook: impl FnOnce(&AuditStore) + Send + Sync + 'static,
    ) {
        self.before_refusing = Some(Box::new(hook));
    }

    /// For tests: have the writer wait `late` before it takes the queue in
    /// each pass that takes it, as a thread woken late does.
    #[cfg(all(test, feature = "std"))]
    pub(crate) fn set_late(&self, late: core::time::Duration) {
        self.queue.lock().late = late;
    }

    /// A wait that ends once every job queued so far has run.
    #[cfg(any(test, feature = "durable-writes"))]
    pub(crate) fn idle(&self) -> crate::durable::SaveWait {
        self.writer.idle()
    }

    /// Let go of the storage: nothing more is queued. The rest is
    /// returned to run off any guard: wait for the writer, then close the
    /// storage, which frees its lock. Its outcome is an error when
    /// storage failed and the image that answers the failure did not
    /// land, so that storage may not hold the log as it was last served.
    /// `None` when that was done before.
    pub(crate) fn release(&mut self) -> Option<StorageRelease> {
        if core::mem::replace(&mut self.released, true) {
            return None;
        }
        let idle = self.writer.idle();
        let side = Arc::clone(&self.close.0);
        let queue = Arc::clone(&self.queue);
        let _oid = self.oid;
        Some(StorageRelease::new(move || {
            idle.block();
            // A start that still owes its copy wrote nothing: storage
            // holds what the log loaded, and serves.
            let unsaved = {
                let queue = queue.lock();
                (queue.refusing && !queue.copy_owed) || queue.has_work()
            };
            side.close();
            if unsaved {
                return Err(crate::snapshot::backend_failed(
                    "Audit Log storage failed, and the image that answers a failure did not \
                     land: storage may not hold the log as it was last served",
                )
                .into());
            }
            Ok(())
        }))
    }
}

impl AuditOpening {
    /// Put the storage in order as a start does ([`start`]) and set up the
    /// writer. `live` is the state the log takes, which an image the start
    /// writes holds. Returns the store and the state to serve: `live`, or
    /// the image written from it under its new generation.
    ///
    /// A damaged journal whose copy cannot be kept does not refuse the
    /// log: the files stay as found under the lock, the log serves `live`
    /// and refuses records, and the copy is tried again
    /// ([`AuditStore::owing`]), as at each start.
    pub(crate) fn finish(
        self,
        oid: ObjectIdentifier,
        live: AuditLogSnapshot,
    ) -> Result<(AuditStore, AuditLogSnapshot), Error> {
        let measured = self.image_octets;
        let octets = |live: &AuditLogSnapshot| match measured {
            Some(octets) => Ok(octets),
            None => {
                <AuditLogs as super::family::ImageFamily>::encode(live).map(|image| image.len())
            }
        };
        // Copied only when the start writes an image of it.
        let started = match self.starting.finish(|| live.clone()) {
            Ok(started) => started,
            Err(start::Unfinished::CopyOwed(starting, _error)) => {
                log_warn!(
                    audit_log = %oid,
                    error = %_error,
                    "An Audit Log could not keep a copy of its damaged journal: it serves what it \
                     loaded, refuses records, and tries the copy again on a backoff and at each \
                     start"
                );
                let octets = octets(&live)?;
                return Ok((AuditStore::owing(oid, starting, octets), live));
            }
            // A start that fails closes its storage, as a refused start does.
            Err(unfinished) => return Err(unfinished.into_error()),
        };
        let (served, octets) = match started.written {
            Some(written) => (written, started.journal.image_len()),
            None => {
                let octets = octets(&live)?;
                (live, octets)
            }
        };
        Ok((AuditStore::started(oid, started.journal, octets), served))
    }
}
