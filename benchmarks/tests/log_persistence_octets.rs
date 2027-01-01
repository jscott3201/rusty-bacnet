//! What the durable logs hand their storage and allocate per record
//! (#2921): ceilings that a change which brings a figure down lowers with
//! it.
//!
//! Octets are what the log hands `CountingStorage`, divided by the new
//! records they were handed for.
//!
//! - A Trend Log, Event Log or Trend Log Multiple appends each record to
//!   its journal and writes its image only at a checkpoint, so it is
//!   measured from the end of one checkpoint to the end of the second
//!   after it: two whole cycles, with every journal append, both images
//!   and both journal marks in it.
//!
//!   The total over that window is not one number. The writer thread
//!   puts whatever the log has queued into one transaction, so how many
//!   records share a transaction's 20 octets of framing depends on how
//!   the two threads are scheduled: from every record alone to a hundred
//!   together. Fewer octets per record in the journal also put more
//!   records between two checkpoints. So the parts that do not depend on
//!   scheduling are pinned one by one ([`Parts`]), and the total is held
//!   under the worst case those parts give ([`Parts::ceiling`]): every
//!   record in a transaction of its own.
//! - An Audit Log appends each record to its journal as a transaction of
//!   its own, synchronized before `add_record` returns, with no marker
//!   after it. Its parts are pinned exactly ([`AuditParts`]) over one
//!   checkpoint cycle. Where the cycle ends does depend on the writer: a
//!   checkpoint that comes due gives way to a record already waiting for
//!   its sync, so under a steady stream of records the journal runs on to
//!   its hard cap before the checkpoint runs. The test therefore pauses
//!   once a checkpoint is due. The total is held under the cycle that ends
//!   soonest.
//!
//! Allocations are counted on the test's own thread by this binary's
//! allocator: what the log allocates while the caller holds it, which under
//! the server is the database write guard. The writer thread's work is not
//! in them.
#![allow(clippy::print_stderr)] // each test prints today's figures

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::thread;
use std::time::{Duration, Instant};

use bacnet_benchmarks::logs::{
    CountingStorage, Counts, DurableLog, JournalCounts, audit_filled, audit_record, filled,
};
use bacnet_objects::event_log::EventLogObject;
use bacnet_objects::log_persistence::LogCommitCadence;
use bacnet_objects::traits::Timed;
use bacnet_objects::trend::{TrendLogMultipleObject, TrendLogObject};

thread_local! {
    /// Allocation calls and octets asked for, on this thread.
    static ALLOCATED: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

fn count(octets: usize) {
    // A const-initialized thread-local whose type needs no drop is never
    // torn down, so it is there for every call, even from a thread's
    // other locals' destructors.
    ALLOCATED.with(|allocated| {
        let (calls, total) = allocated.get();
        allocated.set((calls + 1, total + octets as u64));
    });
}

struct ThreadCounting;

// SAFETY: every call goes to System unchanged, so the GlobalAlloc contract
// holds as System's does; the count is a const-initialized thread-local
// cell with no destructor, which never allocates.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for ThreadCounting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        // SAFETY: the caller's contract is System.alloc's.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        // SAFETY: the caller's contract is System.alloc_zeroed's.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(new_size);
        // SAFETY: the caller's contract is System.realloc's.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the block came from System with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: ThreadCounting = ThreadCounting;

/// Allocation calls and octets this thread made in `f`.
fn allocations<T>(f: impl FnOnce() -> T) -> (T, (u64, u64)) {
    let (calls, octets) = ALLOCATED.with(Cell::get);
    let value = f();
    let (after_calls, after_octets) = ALLOCATED.with(Cell::get);
    (value, (after_calls - calls, after_octets - octets))
}

/// A transaction's framing in the journal: its 16-octet header and its
/// 4-octet checksum.
const FRAMING: u64 = 20;
/// A sync marker: a transaction of one empty 5-octet entry.
const MARKER: u64 = FRAMING + 5;
/// The mark written when the journal is emptied.
const MARK: u64 = 24;
/// A journal's header and mark, before its first transaction.
const JOURNAL_HEAD: u64 = 42;
/// A checkpoint is due once the journal is as long as the image, and
/// never under this.
const MIN_CHECKPOINT: u64 = 64 * 1024;
/// Records in one step of a measurement by count.
const STEP: u64 = LogCommitCadence::DEFAULT_RECORDS as u64;

/// What a log handed storage over two checkpoint cycles.
#[derive(Debug)]
struct Taken {
    records: u64,
    counts: Counts,
    journal: JournalCounts,
}

/// The parts of a log's cost that do not depend on how its writer thread
/// is scheduled, as pinned for one family and size.
#[derive(Clone, Copy, Debug)]
struct Parts {
    /// Octets of one record's entry in a transaction.
    entry: u64,
    /// Octets of the full log's image.
    image: u64,
    /// Records per journal sync, each sync followed by a marker.
    per_sync: u64,
    /// Records a measurement appends between two looks at the image
    /// count.
    step: u64,
}

impl Parts {
    /// Journal octets `records` records cost at most: each in a
    /// transaction of its own, and a marker per sync.
    fn journal_at_most(&self, records: u64) -> u64 {
        records * (self.entry + FRAMING) + records.div_ceil(self.per_sync) * MARKER
    }

    /// Journal octets between two checkpoints, at least.
    fn cycle(&self) -> u64 {
        self.image.max(MIN_CHECKPOINT) - JOURNAL_HEAD
    }

    /// The fewest records a window of two checkpoint cycles holds: those
    /// whose worst-case journal octets fill two cycles, less the records
    /// of the step the first checkpoint fell in.
    fn fewest_records(&self) -> u64 {
        let per_sync = self.journal_at_most(self.per_sync);
        2 * (self.cycle() * self.per_sync).div_ceil(per_sync) - (self.step - 1)
    }

    /// The most octets per record the window can cost:
    ///
    /// ```text
    /// (journal_at_most(n) + 2 * (image + MARK)) / n,  n = fewest_records()
    /// ```
    ///
    /// The journal's share per record is the same at any `n` and the
    /// images' share falls as `n` grows, so the fewest records give the
    /// most.
    fn ceiling(&self) -> u64 {
        let records = self.fewest_records();
        (self.journal_at_most(records) + 2 * (self.image + MARK)).div_ceil(records)
    }

    /// Check what was `taken` over two checkpoint cycles part by part,
    /// and its total against [`ceiling`](Self::ceiling); returns the
    /// total per record.
    fn check(&self, what: &str, taken: &Taken) -> u64 {
        let Taken {
            records,
            counts,
            journal,
        } = taken;
        // Two checkpoints and nothing else: no failure, no image written
        // from memory.
        assert_eq!(
            (counts.images, counts.failures, journal.empties),
            (2, 0, 2),
            "{what}: {taken:?}"
        );
        // One journal sync per `per_sync` records, each with its marker.
        // A checkpoint that runs between a record's append and the sync
        // asked for it leaves that sync nothing to do (emptying the
        // journal synchronized it), so each of the two checkpoints may
        // take one away; which, is the writer thread's scheduling.
        let markers = journal.journal_syncs;
        let most = records.div_ceil(self.per_sync);
        assert!(
            markers <= most && markers + 2 >= most,
            "{what}: {markers} journal syncs, {taken:?}"
        );
        // No transaction without a record but the markers.
        assert!(
            journal.transactions > markers && journal.transactions <= records + markers,
            "{what}: {taken:?}"
        );
        // Each record's entry, whatever transaction it went in.
        let entries = journal.transaction_octets
            - FRAMING * journal.transactions
            - (MARKER - FRAMING) * markers;
        assert_eq!(
            entries,
            self.entry * records,
            "{what}: entry octets, {taken:?}"
        );
        // Each checkpoint's image.
        assert_eq!(journal.image_octets, 2 * self.image, "{what}: {taken:?}");
        // No checkpoint before the journal was as long as it may get.
        assert!(
            journal.transaction_octets + self.journal_at_most(self.step) >= 2 * self.cycle(),
            "{what}: a checkpoint came early, {taken:?}"
        );
        assert!(*records >= self.fewest_records(), "{what}: {taken:?}");
        assert_eq!(
            counts.octets,
            journal.transaction_octets + journal.image_octets + 2 * MARK,
            "{what}: {taken:?}"
        );
        let measured = counts.octets / records;
        at_most(what, measured, self.ceiling());
        measured
    }
}

/// What `storage` is handed as `step` appends records to a full log
/// (returning how many) and settles it: from the end of one checkpoint to
/// the end of the second after it.
fn over_two_checkpoints(storage: &CountingStorage, mut step: impl FnMut() -> u64) -> Taken {
    let images = storage.counts().images;
    while storage.counts().images == images {
        step();
    }
    let before = storage.counts();
    let journal = storage.journal_counts();
    let mut records = 0;
    while storage.counts().images < before.images + 2 {
        records += step();
    }
    Taken {
        records,
        counts: storage.counts().since(&before),
        journal: storage.journal_counts().since(&journal),
    }
}

/// A full log of `size` records of kind `L` at the default cadence: the
/// journal synchronized every 100 records.
fn taken_by_count<L: DurableLog>(size: u32) -> Taken {
    let storage = CountingStorage::memory();
    let (mut log, mut next) = filled::<L>(1, size, &storage);
    over_two_checkpoints(&storage, || {
        for _ in 0..STEP {
            log.append(L::record(next));
            next += 1;
        }
        log.settle();
        STEP
    })
}

/// A Trend Log of `size` records sampled less often than its 60-second
/// time trigger, so every record is synchronized on its own.
fn taken_sampled_slowly(size: u32) -> Taken {
    let storage = CountingStorage::memory();
    let (mut log, mut next) = filled::<TrendLogObject>(1, size, &storage);
    let mut clock = Duration::from_secs(1);
    over_two_checkpoints(&storage, || {
        // The pass that first sees the record starts the interval.
        log.append(TrendLogObject::record(next));
        next += 1;
        log.advance_monotonic_time(clock);
        clock += LogCommitCadence::DEFAULT_INTERVAL;
        log.advance_monotonic_time(clock);
        clock += Duration::from_secs(1);
        log.settle();
        1
    })
}

/// The longest a record waits for a checkpoint that is due. One takes 60 ms
/// at 1,000 records in an unoptimized build, and more at 10,000.
const CHECKPOINT_PAUSE: Duration = Duration::from_secs(10);

/// What an Audit Log of `size` records hands storage over one checkpoint
/// cycle, taking one record at a time.
///
/// Each record's sync returns before its checkpoint runs, and the next
/// record's append waits for that checkpoint, so each end of the window
/// is taken after the record that follows a checkpoint: the window then
/// holds its records' transactions and one checkpoint whatever the
/// writer's scheduling.
///
/// A checkpoint gives way to a waiting record, so records without a pause
/// keep putting it off until the journal is at its 4 MiB hard cap, 37,000
/// records on. Once a checkpoint is due (`cycle` octets of journal), the
/// next record therefore waits [`CHECKPOINT_PAUSE`] for it at most.
fn audit_taken(size: u32, cycle: u64) -> Taken {
    let storage = CountingStorage::memory();
    let (mut log, mut next) = audit_filled(1, size, &storage);
    let mut emptied = storage.journal_counts();
    let mut add = || {
        let now = storage.journal_counts();
        if now.empties != emptied.empties {
            emptied = now;
        } else if now.since(&emptied).transaction_octets >= cycle {
            let pause = Instant::now();
            while storage.journal_counts().empties == emptied.empties
                && pause.elapsed() < CHECKPOINT_PAUSE
            {
                thread::sleep(Duration::from_millis(1));
            }
        }
        log.add_record(audit_record(next)).unwrap();
        next += 1;
    };
    let empties = storage.journal_counts().empties;
    while storage.journal_counts().empties == empties {
        add();
    }
    let before = storage.counts();
    let journal = storage.journal_counts();
    let mut records = 0;
    while storage.journal_counts().empties == journal.empties {
        add();
        records += 1;
    }
    Taken {
        records,
        counts: storage.counts().since(&before),
        journal: storage.journal_counts().since(&journal),
    }
}

/// An Audit Log's record entry and its image at one size, in octets.
struct AuditParts {
    entry: u64,
    size: u32,
    image: u64,
}

impl AuditParts {
    /// Check what was `taken` over a checkpoint cycle part by part;
    /// returns octets per record.
    fn check(&self, taken: &Taken) -> u64 {
        let what = format!("Audit Log of {}", self.size);
        let Taken {
            records,
            counts,
            journal,
        } = taken;
        // One checkpoint, no failure, no image written from memory.
        assert_eq!(
            (counts.images, counts.failures, journal.empties),
            (1, 0, 1),
            "{what}: {taken:?}"
        );
        // One transaction and one sync a record, and no marker.
        assert_eq!(
            (journal.transactions, journal.journal_syncs),
            (*records, *records),
            "{what}: {taken:?}"
        );
        assert_eq!(
            journal.transaction_octets,
            (self.entry + FRAMING) * records,
            "{what}: entry octets, {taken:?}"
        );
        assert_eq!(journal.image_octets, self.image, "{what}: {taken:?}");
        // No checkpoint before the journal was as long as it may get.
        assert!(
            journal.transaction_octets + 2 * (self.entry + FRAMING) >= self.cycle(),
            "{what}: a checkpoint came early, {taken:?}"
        );
        assert_eq!(
            counts.octets,
            journal.transaction_octets + journal.image_octets + MARK,
            "{what}: {taken:?}"
        );
        // Each record's sync, and the checkpoint's image and emptied
        // journal.
        assert_eq!(counts.syncs, records + 2, "{what}: {taken:?}");
        counts.octets / records
    }
}

/// Check today's `measured` figure for `what` against its `ceiling`,
/// printing it for the record.
fn at_most(what: &str, measured: u64, ceiling: u64) {
    eprintln!("{what}: {measured} (ceiling {ceiling})");
    assert!(measured > 0, "{what}: nothing measured");
    assert!(measured <= ceiling, "{what}: {measured}, over {ceiling}");
}

/// A record's entry and the full log's image at 1,000 and 10,000 records,
/// in octets. The ceilings on octets per record that follow from them
/// ([`Parts::ceiling`]) are in each constant's comment, and printed.
struct Family {
    entry: u64,
    sizes: [(u32, u64); 2],
}

/// A REAL sample with status flags: 26 octets of an image, 35 of a
/// transaction. Ceilings: 79 and 112 octets per record. 0.16 wrote the
/// whole image every 100 records: 265 and 2,650.
const TREND: Family = Family {
    entry: 35,
    sizes: [(1_000, 26_092), (10_000, 260_092)],
};
/// An alarm: 104 and 113. Ceilings: 276 and 268. 0.16: 1,060 and 10,600.
const EVENT: Family = Family {
    entry: 113,
    sizes: [(1_000, 104_079), (10_000, 1_040_079)],
};
/// Four REALs: 40 and 49. Ceilings: 114 and 140. 0.16: 408 and 4,080.
const MULTIPLE: Family = Family {
    entry: 49,
    sizes: [(1_000, 40_092), (10_000, 400_092)],
};
/// The Trend Log's sample, each with its own sync and marker. Ceilings:
/// 112 and 161. 0.16 wrote the whole image for every record: 26,500 and
/// 265,000.
const SLOW: Family = Family {
    entry: 35,
    sizes: [(1_000, 26_092), (10_000, 260_092)],
};

/// A WriteProperty's audit record: 91 octets of an image, 92 of a
/// transaction (its entry's kind, number and length, 13 octets, and the
/// encoded record). Ceiling: 225 octets per record at both sizes, where a
/// checkpoint runs as soon as it is due, at the image's length; under a
/// steady stream of records, which the test does not send, the journal runs
/// to its 4 MiB hard cap first, and the figure was 114 and 136 (measured).
/// One sync a record. 0.16 wrote
/// the whole image for every record: 91,052 and 910,052.
const AUDIT_1_000: AuditParts = AuditParts {
    entry: 92,
    size: 1_000,
    image: 91_052,
};
/// See [`AUDIT_1_000`].
const AUDIT_10_000: AuditParts = AuditParts {
    entry: 92,
    size: 10_000,
    image: 910_052,
};

impl AuditParts {
    /// Journal octets between two checkpoints, at least.
    fn cycle(&self) -> u64 {
        self.image.max(MIN_CHECKPOINT) - JOURNAL_HEAD
    }

    /// The most octets per record the window can cost: its fewest records
    /// fill a cycle of journal, and the image is spread over them.
    fn ceiling(&self) -> u64 {
        let per_record = self.entry + FRAMING;
        let records = self.cycle().div_ceil(per_record) - 1;
        (records * per_record + self.image + MARK).div_ceil(records)
    }
}

/// Check `family` at each size, `per_sync` records to a sync, as `taken`
/// measures it.
fn check_family(what: &str, family: &Family, per_sync: u64, taken: impl Fn(u32) -> Taken) {
    for (size, image) in family.sizes {
        let parts = Parts {
            entry: family.entry,
            image,
            per_sync,
            step: per_sync,
        };
        parts.check(
            &format!("{what} of {size}, octets per record"),
            &taken(size),
        );
    }
}

#[test]
fn the_ceiling_is_every_record_in_a_transaction_of_its_own() {
    // A log whose checkpoint is due at 64 KiB, 100 records to a sync:
    // 100 records cost 100 * (35 + 20) + 25 = 5,525 octets of journal at
    // most, so a cycle of 65,536 - 42 octets holds at least 1,186 records
    // and two cycles, less a step's 99, 2,273. Those cost at most
    // 2,273 * 55 + 23 * 25 journal octets and two images with their
    // marks: (125,590 + 52,232) / 2,273 = 78.3.
    let parts = Parts {
        entry: 35,
        image: 26_092,
        per_sync: 100,
        step: 100,
    };
    assert_eq!(parts.journal_at_most(100), 5_525);
    assert_eq!(parts.fewest_records(), 2_273);
    assert_eq!(parts.ceiling(), 79);
}

#[test]
fn a_trend_log_hands_storage_each_record_and_an_image_per_checkpoint() {
    check_family("Trend Log", &TREND, STEP, taken_by_count::<TrendLogObject>);
}

#[test]
fn an_event_log_hands_storage_each_record_and_an_image_per_checkpoint() {
    check_family("Event Log", &EVENT, STEP, taken_by_count::<EventLogObject>);
}

#[test]
fn a_trend_log_multiple_hands_storage_each_record_and_an_image_per_checkpoint() {
    check_family(
        "Trend Log Multiple",
        &MULTIPLE,
        STEP,
        taken_by_count::<TrendLogMultipleObject>,
    );
}

#[test]
fn a_slow_trend_log_hands_storage_each_record_with_its_marker() {
    check_family("Trend Log sampled slowly", &SLOW, 1, taken_sampled_slowly);
}

/// Check an Audit Log at `parts`' size over a checkpoint cycle.
fn check_audit(parts: &AuditParts) {
    let taken = audit_taken(parts.size, parts.cycle());
    let per_record = parts.check(&taken);
    eprintln!(
        "Audit Log of {}: {:.3} syncs per record over {} records",
        parts.size,
        taken.counts.syncs as f64 / taken.records as f64,
        taken.records,
    );
    at_most(
        &format!("Audit Log of {}, octets per record", parts.size),
        per_record,
        parts.ceiling(),
    );
}

#[test]
fn an_audit_log_hands_storage_each_record_and_an_image_per_checkpoint() {
    check_audit(&AUDIT_1_000);
}

#[test]
fn a_full_audit_log_hands_storage_each_record_and_an_image_per_checkpoint() {
    check_audit(&AUDIT_10_000);
}

/// Appends [`commit_append_allocations`] measures, one after another.
const MEASURED_APPENDS: u32 = 6;

/// What an append that asks for a synchronization allocates on the
/// caller's thread, in a full log of `size` records of kind `L`: the most
/// of [`MEASURED_APPENDS`] in a row, less the two that may find a buffer
/// without room.
///
/// The log synchronizes at every record here and its writer is idle
/// before each append, so the queue the record goes into is empty. With
/// records still queued (99 of them, at the default cadence, if the
/// writer has not run) the same append may also grow the queue's
/// buffers, by an amount that follows the writer thread's scheduling.
///
/// The queue has two sets of buffers, and each pass of the writer swaps
/// them. How many passes filled the log is scheduling too, so either set
/// may be one no record has been in yet, and the first append into it
/// makes its room. That can happen once to each set: two appends at most.
/// A third that allocates more is the log's doing.
fn commit_append_allocations<L: DurableLog>(size: u32) -> (u64, u64) {
    let storage = CountingStorage::memory();
    let (mut log, next) = filled::<L>(1, size, &storage);
    log.cadence(LogCommitCadence {
        records: 1,
        ..LogCommitCadence::default()
    });
    log.append(L::record(next));
    log.settle();
    let mut each: Vec<_> = (1..=MEASURED_APPENDS)
        .map(|n| {
            let record = L::record(next + n);
            let before = storage.journal_counts();
            let ((), allocated) = allocations(|| log.append(record));
            log.settle();
            let taken = storage.journal_counts().since(&before);
            // The record's transaction, its synchronization and the marker.
            assert_eq!((taken.journal_syncs, taken.transactions), (1, 2));
            allocated
        })
        .collect();
    each.sort_unstable();
    each[each.len() - 3]
}

#[test]
fn the_append_that_synchronizes_allocates_for_its_record_alone() {
    // The log hands its writer the one record (a copy of it, its encoded
    // entry and the queue's entry), whatever the log's size; 0.16 copied
    // every resident record here. The queue's buffers go back and forth
    // between the log and its writer, which keeps their room, so the
    // append does not grow them again (three calls fewer than when the
    // writer took them away). Measured: 3 calls and 56 octets for a Trend
    // Log, 58 and 1,094 for an Event Log's alarm, 4 and 120 for a Trend
    // Log Multiple.
    for size in [1_000, 10_000] {
        let (calls, octets) = commit_append_allocations::<TrendLogObject>(size);
        at_most(&format!("Trend Log of {size}, allocation calls"), calls, 4);
        at_most(
            &format!("Trend Log of {size}, octets allocated"),
            octets,
            128,
        );
        let (calls, octets) = commit_append_allocations::<EventLogObject>(size);
        at_most(&format!("Event Log of {size}, allocation calls"), calls, 59);
        at_most(
            &format!("Event Log of {size}, octets allocated"),
            octets,
            1_280,
        );
        let (calls, octets) = commit_append_allocations::<TrendLogMultipleObject>(size);
        at_most(
            &format!("Trend Log Multiple of {size}, allocation calls"),
            calls,
            5,
        );
        at_most(
            &format!("Trend Log Multiple of {size}, octets allocated"),
            octets,
            192,
        );
    }
}

#[test]
fn an_audit_record_allocates_for_itself_alone() {
    // The log builds the record's transaction and hands it to its writer,
    // whatever its size; 0.16 copied every resident record with its two
    // encoded values here. The writer's work is on its own thread.
    // Measured: 55 calls and 7,119 octets at every size.
    for size in [100, 1_000, 10_000] {
        let storage = CountingStorage::memory();
        let (mut log, next) = audit_filled(1, size, &storage);
        let record = audit_record(next);
        let (added, (calls, octets)) = allocations(|| log.add_record(record));
        added.unwrap();
        at_most(&format!("Audit Log of {size}, allocation calls"), calls, 64);
        at_most(
            &format!("Audit Log of {size}, octets allocated"),
            octets,
            8_192,
        );
    }
}
