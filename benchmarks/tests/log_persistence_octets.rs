//! What the durable logs hand their storage and allocate per record today
//! (#2921): the ceilings a journal of appended records must come in under.
//! A change that brings a figure down lowers its ceiling with it.
//!
//! Octets are what the log hands `CountingStorage` (in memory, each image
//! encoded as the file backends encode it), summed over a window of new
//! records that covers at least two checkpoint cycles of #2921's journal
//! design ([`checkpoint_window`]), divided by the records in the window.
//! So the figure stays comparable once the journal lands: a shorter window
//! would see only journal appends. Each octets ceiling is today's figure
//! plus about 1 to 2 percent. Two rows would write tens of gigabytes over
//! their window with today's code, so they are ignored by default; run them
//! in release with `cargo test --release -p bacnet-benchmarks --test
//! log_persistence_octets -- --ignored` (the Audit Log's takes minutes,
//! past nextest's time limit).
//!
//! Allocations are counted on the test's own thread by this binary's
//! allocator: what the log allocates while the caller holds it, which under
//! the server is the database write guard. The writer thread's encoding is
//! not in them. Their ceilings are the record type's size plus the heap
//! blocks a record owns, with slack, per record in the log, so a field
//! added to a record moves them with it; the calls are counted as well.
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
use bacnet_types::constructed::{
    BACnetAuditLogDatum, BACnetAuditLogRecordResult, BACnetEventLogRecord, BACnetLogMultipleRecord,
    BACnetLogRecord, EventLogDatum, LogData, LogValue,
};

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

/// Octets handed to storage per new record by a full log of `size` records
/// of kind `L` at the default cadence (one image per 100 records), over its
/// checkpoint window. Each commit lands before the next records go in, so
/// none is replaced by a later one while it waits for the writer.
fn octets_per_record_by_count<L: DurableLog>(size: u32) -> u64 {
    let storage = CountingStorage::memory();
    let (mut log, mut next) = filled::<L>(1, size, &storage);
    let before = storage.counts();
    // The fill's one commit handed over today's image.
    let window = checkpoint_window(before.octets, size);
    let records = u64::from(LogCommitCadence::DEFAULT_RECORDS);
    let commits = window.div_ceil(records);
    for commit in 1..=commits {
        for _ in 0..records {
            log.append(L::record(next));
            next += 1;
        }
        storage.wait_for(before.syncs + commit);
    }
    let taken = storage.counts().since(&before);
    assert_eq!(taken.syncs, commits);
    taken.octets / (commits * records)
}

/// The same for a Trend Log of `size` records sampled less often than its
/// 60-second time trigger, so every record is committed on its own.
fn octets_per_record_sampled_slowly(size: u32) -> u64 {
    let storage = CountingStorage::memory();
    let (mut log, mut next) = filled::<TrendLogObject>(1, size, &storage);
    let before = storage.counts();
    let window = checkpoint_window(before.octets, size);
    let mut clock = Duration::from_secs(1);
    for commit in 1..=window {
        // The first look after a commit starts the interval again.
        log.advance_monotonic_time(clock);
        log.append(TrendLogObject::record(next));
        next += 1;
        clock += LogCommitCadence::DEFAULT_INTERVAL;
        log.advance_monotonic_time(clock);
        storage.wait_for(before.syncs + commit);
    }
    let taken = storage.counts().since(&before);
    assert_eq!(taken.syncs, window);
    taken.octets / window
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

#[test]
fn the_window_spans_two_checkpoint_cycles() {
    // A 1,000-record Trend Log's image is under 64 KiB, so the floor sets
    // the checkpoint; at 10,000 records the image does.
    assert_eq!(checkpoint_window(26_091, 1_000), 5_042);
    assert_eq!(checkpoint_window(260_091, 10_000), 20_008);
    assert_eq!(checkpoint_window(910_051, 10_000), 20_002);
}

// A REAL sample with status flags takes 26 octets of an image, an Event Log
// alarm 104, a Trend Log Multiple record of four REALs 40 and an Audit Log
// record 91; an image's header and checksum add 51 to 91.

#[test]
fn a_trend_log_hands_storage_its_whole_image_every_100_records() {
    for (size, ceiling) in [(1_000, 265), (10_000, 2_650)] {
        at_most(
            &format!("Trend Log of {size}, octets per record"),
            octets_per_record_by_count::<TrendLogObject>(size),
            ceiling,
        );
    }
}

#[test]
fn an_event_log_hands_storage_its_whole_image_every_100_records() {
    for (size, ceiling) in [(1_000, 1_060), (10_000, 10_600)] {
        at_most(
            &format!("Event Log of {size}, octets per record"),
            octets_per_record_by_count::<EventLogObject>(size),
            ceiling,
        );
    }
}

#[test]
fn a_trend_log_multiple_hands_storage_its_whole_image_every_100_records() {
    for (size, ceiling) in [(1_000, 408), (10_000, 4_080)] {
        at_most(
            &format!("Trend Log Multiple of {size}, octets per record"),
            octets_per_record_by_count::<TrendLogMultipleObject>(size),
            ceiling,
        );
    }
}

#[test]
fn a_slow_trend_log_hands_storage_its_whole_image_for_every_record() {
    at_most(
        "Trend Log of 1000 sampled slowly, octets per record",
        octets_per_record_sampled_slowly(1_000),
        26_500,
    );
}

#[test]
#[ignore = "today's code writes 5 GB over the window: run in release with --ignored"]
fn a_slow_10000_record_trend_log_hands_storage_its_whole_image_for_every_record() {
    at_most(
        "Trend Log of 10000 sampled slowly, octets per record",
        octets_per_record_sampled_slowly(10_000),
        265_000,
    );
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

/// What the 100th append since the last commit allocates on the caller's
/// thread, in a full log of `size` records of kind `L`.
fn commit_append_allocations<L: DurableLog>(size: u32) -> (u64, u64) {
    let storage = CountingStorage::memory();
    let (mut log, next) = filled::<L>(1, size, &storage);
    for index in next..next + 99 {
        log.append(L::record(index));
    }
    let record = L::record(next + 99);
    let before = storage.counts().syncs;
    let ((), allocated) = allocations(|| log.append(record));
    storage.wait_for(before + 1);
    allocated
}

/// Octets allocated for `size` copies of a record of `per_record` octets
/// (its type's size and the heap blocks it owns), with 16 octets of slack
/// per record and 4 KiB for the rest.
fn copy_ceiling(size: u32, per_record: usize) -> u64 {
    u64::from(size) * (per_record as u64 + 16) + 4_096
}

#[test]
fn the_append_that_commits_copies_the_log_under_the_guard() {
    // A Trend Log record owns no heap data, so the copy is one block among
    // a few calls; an Event Log alarm owns its message text and a Trend Log
    // Multiple record its values, one block more per record.
    let EventLogDatum::Notification(alarm) = EventLogObject::record(0).log_datum else {
        unreachable!("the Event Log records an alarm");
    };
    let text = alarm.message_text.map_or(0, |text| text.len());
    let LogData::Values(values) = TrendLogMultipleObject::record(0).log_data else {
        unreachable!("the Trend Log Multiple records values");
    };
    let values = values.len() * size_of::<LogValue>();
    for size in [1_000, 10_000] {
        let (calls, octets) = commit_append_allocations::<TrendLogObject>(size);
        at_most(&format!("Trend Log of {size}, allocation calls"), calls, 8);
        at_most(
            &format!("Trend Log of {size}, octets allocated"),
            octets,
            copy_ceiling(size, size_of::<BACnetLogRecord>()),
        );
        let (calls, octets) = commit_append_allocations::<EventLogObject>(size);
        at_most(
            &format!("Event Log of {size}, allocation calls"),
            calls,
            u64::from(size) + 64,
        );
        at_most(
            &format!("Event Log of {size}, octets allocated"),
            octets,
            copy_ceiling(size, size_of::<BACnetEventLogRecord>() + text),
        );
        let (calls, octets) = commit_append_allocations::<TrendLogMultipleObject>(size);
        at_most(
            &format!("Trend Log Multiple of {size}, allocation calls"),
            calls,
            u64::from(size) + 64,
        );
        at_most(
            &format!("Trend Log Multiple of {size}, octets allocated"),
            octets,
            copy_ceiling(size, size_of::<BACnetLogMultipleRecord>() + values),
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
