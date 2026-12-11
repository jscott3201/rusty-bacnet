//! What the durable logs write and allocate per record today (#2921): the
//! ceilings a journal of appended records must come in under. Each ceiling
//! is today's figure, rounded up a little; a change that brings a figure
//! down lowers its ceiling with it.
//!
//! Octets are counted by `CountingStorage` (in memory, as the file backends
//! encode each slot). Allocations are counted on the test's own thread by
//! this binary's allocator: what the log allocates while the caller holds
//! it, which under the server is the database write guard. The writer
//! thread's encoding is not in them.
#![allow(clippy::print_stderr)] // each test prints today's figures

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Duration;

use bacnet_benchmarks::logs::{CountingStorage, DurableLog, audit_filled, audit_record, filled};
use bacnet_objects::event_log::EventLogObject;
use bacnet_objects::log_persistence::LogCommitCadence;
use bacnet_objects::traits::Timed;
use bacnet_objects::trend::{TrendLogMultipleObject, TrendLogObject};

thread_local! {
    /// Allocation calls and octets asked for, on this thread.
    static ALLOCATED: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

fn count(octets: usize) {
    // A thread being torn down has no counter left; its calls go uncounted.
    let _ = ALLOCATED.try_with(|allocated| {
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

/// Commits in each measurement.
const COMMITS: u32 = 10;

/// Octets written per record by a full log of `size` records of kind `L`
/// at the default cadence: one commit of the whole log per 100 records.
/// Each commit lands before the next records go in, so none is replaced
/// by a later one while it waits for the writer.
fn octets_per_record_by_count<L: DurableLog>(size: u32) -> u64 {
    let storage = CountingStorage::memory();
    let (mut log, mut next) = filled::<L>(1, size, &storage);
    let before = storage.counts();
    for commit in 1..=u64::from(COMMITS) {
        for _ in 0..LogCommitCadence::DEFAULT_RECORDS {
            log.append(L::record(next));
            next += 1;
        }
        storage.wait_for(before.commits + commit);
    }
    let after = storage.counts();
    assert_eq!(after.commits - before.commits, u64::from(COMMITS));
    (after.octets - before.octets) / u64::from(COMMITS * LogCommitCadence::DEFAULT_RECORDS)
}

/// Check today's `measured` figure for `what` against its `ceiling`,
/// printing it for the record.
fn at_most(what: &str, measured: u64, ceiling: u64) {
    eprintln!("{what}: {measured}");
    assert!(measured > 0, "{what}: nothing measured");
    assert!(measured <= ceiling, "{what}: {measured}, over {ceiling}");
}

#[test]
fn a_log_writes_itself_whole_every_100_records() {
    // A REAL sample with status flags takes 26 octets in a slot, an Event
    // Log alarm 104, a Trend Log Multiple record of four REALs 40; the
    // slot's header and checksum add 78 to 91.
    for (size, trend, event, multiple) in [(1_000, 265, 1_050, 405), (10_000, 2_650, 10_500, 4_050)]
    {
        at_most(
            &format!("Trend Log of {size}, octets per record"),
            octets_per_record_by_count::<TrendLogObject>(size),
            trend,
        );
        at_most(
            &format!("Event Log of {size}, octets per record"),
            octets_per_record_by_count::<EventLogObject>(size),
            event,
        );
        at_most(
            &format!("Trend Log Multiple of {size}, octets per record"),
            octets_per_record_by_count::<TrendLogMultipleObject>(size),
            multiple,
        );
    }
}

#[test]
fn a_slow_log_writes_itself_whole_for_every_record() {
    // One record a pass, the interval run out at each: the 60-second rule
    // commits after every record of a log sampled less often than that.
    let storage = CountingStorage::memory();
    let (mut log, mut next) = filled::<TrendLogObject>(1, 10_000, &storage);
    let before = storage.counts();
    let mut clock = Duration::from_secs(1);
    for commit in 1..=10 {
        log.advance_monotonic_time(clock);
        log.append(TrendLogObject::record(next));
        next += 1;
        clock += LogCommitCadence::DEFAULT_INTERVAL;
        log.advance_monotonic_time(clock);
        storage.wait_for(before.commits + commit);
    }
    let after = storage.counts();
    at_most(
        "Trend Log of 10000 sampled slowly, octets per record",
        (after.octets - before.octets) / 10,
        262_000,
    );
}

#[test]
fn an_audit_log_writes_itself_whole_for_every_record() {
    // A property write's record takes 91 octets in a slot.
    for (size, ceiling) in [(100, 9_200), (1_000, 92_000), (10_000, 920_000)] {
        let storage = CountingStorage::memory();
        let (mut log, next) = audit_filled(1, size, &storage);
        let before = storage.counts();
        for index in next..next + 5 {
            log.add_record(audit_record(index)).unwrap();
        }
        let after = storage.counts();
        assert_eq!(after.commits - before.commits, 5);
        at_most(
            &format!("Audit Log of {size}, octets per record"),
            (after.octets - before.octets) / 5,
            ceiling,
        );
    }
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
    let before = storage.counts().commits;
    let ((), allocated) = allocations(|| log.append(record));
    storage.wait_for(before + 1);
    allocated
}

#[test]
fn the_append_that_commits_copies_the_log_under_the_guard() {
    // A Trend Log record is 56 bytes in memory and owns no heap data, so
    // the copy is one block; an Event Log alarm owns its message text and a
    // Trend Log Multiple record its values, one block more per record.
    for size in [1_000, 10_000] {
        let (calls, octets) = commit_append_allocations::<TrendLogObject>(size);
        at_most(&format!("Trend Log of {size}, allocation calls"), calls, 8);
        at_most(
            &format!("Trend Log of {size}, octets allocated"),
            octets,
            57 * u64::from(size),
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
            175 * u64::from(size),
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
            205 * u64::from(size),
        );
    }
}

#[test]
fn an_audit_record_copies_the_log_under_the_guard() {
    // Each resident record is copied with its two encoded values.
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
            290 * u64::from(size) + 2_048,
        );
    }
}
