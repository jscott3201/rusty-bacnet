//! What the durable logs hand their storage and allocate per record
//! (#2921): ceilings that a change which brings a figure down lowers with
//! it.
//!
//! Octets are what the log hands `CountingStorage`, divided by the new
//! records they were handed for.
//!
//! - A Trend Log, Event Log or Trend Log Multiple appends each record to
//!   its journal and writes its image only at a checkpoint, so its figure
//!   is taken from the end of one checkpoint to the end of the second
//!   after it: two whole cycles, with every journal append, both images
//!   and both journal marks in it. Each ceiling is the measured figure
//!   plus about 10 percent: where a checkpoint falls among the appends
//!   moves the figure by a few percent from run to run.
//! - An Audit Log still hands storage its whole image for every record;
//!   its figure is summed over a window of new records
//!   ([`checkpoint_window`]) that will cover two checkpoint cycles once it
//!   has a journal too. Its largest row would write tens of gigabytes, so
//!   it is ignored by default; run it in release with `cargo test
//!   --release -p bacnet-benchmarks --test log_persistence_octets --
//!   --ignored` (it takes minutes, past nextest's time limit).
//!
//! Allocations are counted on the test's own thread by this binary's
//! allocator: what the log allocates while the caller holds it, which under
//! the server is the database write guard. The writer thread's work is not
//! in them.
#![allow(clippy::print_stderr)] // each test prints today's figures

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Duration;

use bacnet_benchmarks::logs::{
    CountingStorage, DurableLog, audit_filled, audit_record, checkpoint_window, filled,
};
use bacnet_objects::event_log::EventLogObject;
use bacnet_objects::log_persistence::LogCommitCadence;
use bacnet_objects::traits::Timed;
use bacnet_objects::trend::{TrendLogMultipleObject, TrendLogObject};
use bacnet_types::constructed::{BACnetAuditLogDatum, BACnetAuditLogRecordResult};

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

/// Octets handed to storage per new record by `log`, full, as `step`
/// appends records to it (returning how many) and settles it: from the end
/// of one checkpoint to the end of the second after it.
fn octets_over_two_checkpoints(storage: &CountingStorage, mut step: impl FnMut() -> u64) -> u64 {
    let images = storage.counts().images;
    while storage.counts().images == images {
        step();
    }
    let before = storage.counts();
    let mut records = 0;
    while storage.counts().images < before.images + 2 {
        records += step();
    }
    let taken = storage.counts().since(&before);
    assert_eq!(taken.images, 2, "a step spans at most one checkpoint");
    assert_eq!(taken.failures, 0);
    taken.octets / records
}

/// Octets per new record for a full log of `size` records of kind `L` at
/// the default cadence: the journal synchronized every 100 records.
fn octets_per_record_by_count<L: DurableLog>(size: u32) -> u64 {
    let storage = CountingStorage::memory();
    let (mut log, mut next) = filled::<L>(1, size, &storage);
    let records = LogCommitCadence::DEFAULT_RECORDS;
    octets_over_two_checkpoints(&storage, || {
        let syncs = storage.counts().syncs;
        for _ in 0..records {
            log.append(L::record(next));
            next += 1;
        }
        log.settle();
        assert!(storage.counts().syncs > syncs, "100 records synchronize");
        u64::from(records)
    })
}

/// The same for a Trend Log of `size` records sampled less often than its
/// 60-second time trigger, so every record is synchronized on its own.
fn octets_per_record_sampled_slowly(size: u32) -> u64 {
    let storage = CountingStorage::memory();
    let (mut log, mut next) = filled::<TrendLogObject>(1, size, &storage);
    let mut clock = Duration::from_secs(1);
    octets_over_two_checkpoints(&storage, || {
        let syncs = storage.counts().syncs;
        // The pass that first sees the record starts the interval.
        log.append(TrendLogObject::record(next));
        next += 1;
        log.advance_monotonic_time(clock);
        clock += LogCommitCadence::DEFAULT_INTERVAL;
        log.advance_monotonic_time(clock);
        clock += Duration::from_secs(1);
        log.settle();
        assert!(storage.counts().syncs > syncs, "the interval synchronizes");
        1
    })
}

/// The same for an Audit Log of `size` records taking one record at a
/// time; the first record's image sets the window.
fn audit_octets_per_record(size: u32) -> u64 {
    let storage = CountingStorage::memory();
    let (mut log, mut next) = audit_filled(1, size, &storage);
    log.add_record(audit_record(next)).unwrap();
    next += 1;
    let window = checkpoint_window(storage.counts().octets, size);
    for _ in 1..window {
        log.add_record(audit_record(next)).unwrap();
        next += 1;
    }
    let taken = storage.counts();
    assert_eq!(taken.syncs, window);
    taken.octets / window
}

/// Check today's `measured` figure for `what` against its `ceiling`,
/// printing it for the record.
fn at_most(what: &str, measured: u64, ceiling: u64) {
    eprintln!("{what}: {measured} (ceiling {ceiling})");
    assert!(measured > 0, "{what}: nothing measured");
    assert!(measured <= ceiling, "{what}: {measured}, over {ceiling}");
}

/// Sizes and ceilings, in octets per record.
/// 0.16 wrote the whole image every 100 records: 265 and 2,650.
const TREND: [(u32, u64); 2] = [(1_000, 70), (10_000, 97)];
/// 0.16: 1,060 and 10,600.
const EVENT: [(u32, u64); 2] = [(1_000, 290), (10_000, 292)];
/// 0.16: 408 and 4,080.
const MULTIPLE: [(u32, u64); 2] = [(1_000, 108), (10_000, 128)];
/// 0.16 wrote the whole image for every record: 26,500 and 265,000.
const SLOW: [(u32, u64); 2] = [(1_000, 122), (10_000, 176)];

#[test]
fn the_window_spans_two_checkpoint_cycles() {
    // A 1,000-record Audit Log's image is past 64 KiB, so the image sets
    // the checkpoint; under it the floor does.
    assert_eq!(checkpoint_window(26_091, 1_000), 5_042);
    assert_eq!(checkpoint_window(260_091, 10_000), 20_008);
    assert_eq!(checkpoint_window(910_051, 10_000), 20_002);
}

// A REAL sample with status flags takes 26 octets of an image, an Event Log
// alarm 104, a Trend Log Multiple record of four REALs 40 and an Audit Log
// record 91. In the journal each record is one transaction: 20 octets of
// framing and the entry's few octets more; each synchronization that
// covered a record is followed by a 25-octet marker.

#[test]
fn a_trend_log_hands_storage_each_record_and_an_image_per_checkpoint() {
    for (size, ceiling) in TREND {
        at_most(
            &format!("Trend Log of {size}, octets per record"),
            octets_per_record_by_count::<TrendLogObject>(size),
            ceiling,
        );
    }
}

#[test]
fn an_event_log_hands_storage_each_record_and_an_image_per_checkpoint() {
    for (size, ceiling) in EVENT {
        at_most(
            &format!("Event Log of {size}, octets per record"),
            octets_per_record_by_count::<EventLogObject>(size),
            ceiling,
        );
    }
}

#[test]
fn a_trend_log_multiple_hands_storage_each_record_and_an_image_per_checkpoint() {
    for (size, ceiling) in MULTIPLE {
        at_most(
            &format!("Trend Log Multiple of {size}, octets per record"),
            octets_per_record_by_count::<TrendLogMultipleObject>(size),
            ceiling,
        );
    }
}

#[test]
fn a_slow_trend_log_hands_storage_each_record_with_its_marker() {
    for (size, ceiling) in SLOW {
        at_most(
            &format!("Trend Log of {size} sampled slowly, octets per record"),
            octets_per_record_sampled_slowly(size),
            ceiling,
        );
    }
}

#[test]
fn an_audit_log_hands_storage_its_whole_image_for_every_record() {
    for (size, ceiling) in [(100, 9_300), (1_000, 92_800)] {
        at_most(
            &format!("Audit Log of {size}, octets per record"),
            audit_octets_per_record(size),
            ceiling,
        );
    }
}

#[test]
#[ignore = "today's code writes 18 GB over the window: run in release with --ignored"]
fn a_full_audit_log_hands_storage_its_whole_image_for_every_record() {
    at_most(
        "Audit Log of 10000, octets per record",
        audit_octets_per_record(10_000),
        928_000,
    );
}

/// What the 100th append since the last synchronization allocates on the
/// caller's thread, in a full log of `size` records of kind `L`.
fn commit_append_allocations<L: DurableLog>(size: u32) -> (u64, u64) {
    let storage = CountingStorage::memory();
    let (mut log, next) = filled::<L>(1, size, &storage);
    for index in next..next + 99 {
        log.append(L::record(index));
    }
    let record = L::record(next + 99);
    let before = storage.counts().syncs;
    let ((), allocated) = allocations(|| log.append(record));
    log.settle();
    // The synchronization, and a checkpoint when one was due.
    assert!(storage.counts().syncs > before);
    allocated
}

/// Octets allocated for `size` copies of a record of `per_record` octets
/// (its type's size and the heap blocks it owns), with 16 octets of slack
/// per record and 4 KiB for the rest.
fn copy_ceiling(size: u32, per_record: usize) -> u64 {
    u64::from(size) * (per_record as u64 + 16) + 4_096
}

#[test]
fn the_append_that_synchronizes_allocates_for_its_record_alone() {
    // The log hands its writer the one record (a copy of it, its encoded
    // transaction and the queue's entry, whose buffer grows now and then),
    // whatever the log's size; 0.16 copied every resident record here.
    for size in [1_000, 10_000] {
        let (calls, octets) = commit_append_allocations::<TrendLogObject>(size);
        at_most(&format!("Trend Log of {size}, allocation calls"), calls, 8);
        at_most(
            &format!("Trend Log of {size}, octets allocated"),
            octets,
            2_048,
        );
        let (calls, octets) = commit_append_allocations::<EventLogObject>(size);
        at_most(&format!("Event Log of {size}, allocation calls"), calls, 80);
        at_most(
            &format!("Event Log of {size}, octets allocated"),
            octets,
            2_048,
        );
        let (calls, octets) = commit_append_allocations::<TrendLogMultipleObject>(size);
        at_most(
            &format!("Trend Log Multiple of {size}, allocation calls"),
            calls,
            80,
        );
        at_most(
            &format!("Trend Log Multiple of {size}, octets allocated"),
            octets,
            2_048,
        );
    }
}

#[test]
fn an_audit_record_copies_the_log_under_the_guard() {
    // Each resident record is copied with its two encoded values; the
    // commit itself runs on the writer thread, which the caller waits for.
    let BACnetAuditLogDatum::AuditNotification(notification) = audit_record(0).datum else {
        unreachable!("the Audit Log records a notification");
    };
    let values = [notification.target_value, notification.current_value]
        .iter()
        .flatten()
        .map(Vec::len)
        .sum::<usize>();
    for size in [100, 1_000, 10_000] {
        let storage = CountingStorage::memory();
        let (mut log, next) = audit_filled(1, size, &storage);
        let record = audit_record(next);
        let (added, (calls, octets)) = allocations(|| log.add_record(record));
        added.unwrap();
        at_most(
            &format!("Audit Log of {size}, allocation calls"),
            calls,
            2 * u64::from(size) + 64,
        );
        at_most(
            &format!("Audit Log of {size}, octets allocated"),
            octets,
            copy_ceiling(size, size_of::<BACnetAuditLogRecordResult>() + values),
        );
    }
}
