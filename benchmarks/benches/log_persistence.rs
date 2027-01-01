//! Criterion suite: what the durable logs cost as they save themselves
//! (#2921).
//!
//! A Trend Log, Event Log or Trend Log Multiple hands each new record to
//! its writer thread, which appends it to the log's journal; the journal
//! is synchronized by default after 100 records, or on the once-a-second
//! pass 60 seconds after the first record no synchronization covers, and
//! folded into a new image at a checkpoint. An Audit Log appends each
//! record or batch it takes to its journal as one transaction, and its
//! caller waits for that transaction's sync; its checkpoints follow the
//! same rule.
//!
//! Each log is full when timing starts, so every record pushes the oldest
//! out. Storage is [`CountingStorage`]: the stack's storage in memory, or
//! (the `_file` benchmarks, for wall time only) in files in a temporary
//! directory, synchronized with `File::sync_all`. That is `fsync` on Linux
//! and `fcntl(F_FULLFSYNC)` on macOS, which also flushes the drive's cache.
//!
//! - `commit_append`: the append that asks for a synchronization by count,
//!   as the caller sees it under the database write guard. The 99 appends
//!   before it and the writer's work are not timed.
//! - `interval_pass` (Trend Log): the once-a-second pass that finds the
//!   interval run out with one new record, under the guard.
//! - `records_with_commit`: 100 appends and the synchronization they ask
//!   for, until the writer has nothing left to do: what each record costs
//!   with its share of the synchronization and of the checkpoints.
//! - `add_record` (Audit Log): an application's record, stored in place:
//!   the caller waits for its transaction's sync.
//! - `staged_batch_guard` (Audit Log): a one-notification batch as the
//!   server takes it, the time under the guard only: staging it (search
//!   for a record to merge into, the transaction, the applier's check) and
//!   taking the stored state. The sync between is not timed.
//!
//! The benchmark ids are those the suite had when each log wrote its
//! whole image at every commit, so the figures compare.
//!
//! Before timing each size the suite prints what storage was handed.
#![allow(clippy::print_stderr)] // the suite prints the octets each commit wrote

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use criterion::{BenchmarkGroup, Criterion, Throughput, criterion_group, criterion_main};

use bacnet_benchmarks::logs::{
    CountingStorage, DurableLog, TempDir, audit_filled, audit_notification, audit_record, filled,
};
use bacnet_objects::audit::{AuditBatchStage, AuditLogNotificationSink, AuditLogObject};
use bacnet_objects::event_log::EventLogObject;
use bacnet_objects::log_persistence::LogCommitCadence;
use bacnet_objects::trend::{TrendLogMultipleObject, TrendLogObject};

use criterion::measurement::WallTime;

/// Trend Log and Event Log sizes, in records.
const SIZES: [u32; 3] = [1_000, 10_000, 100_000];
/// Trend Log Multiple sizes: its largest durable Buffer_Size is 15,848,
/// since a slot must hold a full buffer of worst-case 64-member records.
const MULTIPLE_SIZES: [u32; 2] = [1_000, 10_000];
/// Audit Log sizes; 10,000 is its cap.
const AUDIT_SIZES: [u32; 3] = [100, 1_000, 10_000];
/// The default count trigger.
const CADENCE: u32 = LogCommitCadence::DEFAULT_RECORDS;
/// The APDU_Timeout an Audit batch's merge window is computed from.
const APDU_TIMEOUT_MS: u32 = 3_000;

/// A log, its storage and the index of the next record to
/// append.
struct Bench<L> {
    log: L,
    storage: Arc<CountingStorage>,
    next: u32,
}

impl<L: DurableLog> Bench<L> {
    fn new(size: u32, storage: Arc<CountingStorage>) -> Self {
        let (log, next) = filled(1, size, &storage);
        Self { log, storage, next }
    }

    /// Wait until the writer has nothing left to do.
    fn landed(&mut self) {
        self.log.settle();
    }

    fn append(&mut self) {
        let record = L::record(self.next);
        self.next += 1;
        self.log.append(record);
    }

    /// See the module comment.
    fn commit_append(&mut self, iters: u64) -> Duration {
        let mut timed = Duration::ZERO;
        for _ in 0..iters {
            for _ in 1..CADENCE {
                self.append();
            }
            let record = L::record(self.next);
            self.next += 1;
            let started = Instant::now();
            self.log.append(black_box(record));
            timed += started.elapsed();
            self.landed();
        }
        timed
    }

    /// See the module comment. `clock` is the monotonic time the pass
    /// reads, moved on past each interval.
    fn interval_pass(&mut self, iters: u64, clock: &mut Duration) -> Duration {
        let mut timed = Duration::ZERO;
        for _ in 0..iters {
            // The pass that first sees the record starts the interval.
            self.append();
            self.log.advance_monotonic_time(*clock);
            *clock += LogCommitCadence::DEFAULT_INTERVAL;
            let started = Instant::now();
            self.log.advance_monotonic_time(black_box(*clock));
            timed += started.elapsed();
            self.landed();
            *clock += Duration::from_secs(1);
        }
        timed
    }

    /// See the module comment.
    fn records_with_commit(&mut self, iters: u64) -> Duration {
        let started = Instant::now();
        for _ in 0..iters {
            for _ in 0..CADENCE {
                self.append();
            }
            self.landed();
        }
        started.elapsed()
    }
}

/// Print what `storage` was handed so far, for `what`, per
/// synchronization and per record at `records_per_commit` records each.
fn report(what: &str, storage: &CountingStorage, records_per_commit: u32) {
    let counts = storage.counts();
    let octets = counts.octets / counts.syncs.max(1);
    if octets == 0 {
        eprintln!(
            "{what}: {} saves so far (octets not counted on files); longest storage call {:?}",
            counts.syncs, counts.longest_commit,
        );
        return;
    }
    eprintln!(
        "{what}: {} saves so far ({} of them whole images), {octets} octets each on average, {} per record at {records_per_commit} records a save; longest storage call {:?}",
        counts.syncs,
        counts.images,
        octets / u64::from(records_per_commit),
        counts.longest_commit,
    );
}

fn group<'c>(c: &'c mut Criterion, name: String, size: u32) -> BenchmarkGroup<'c, WallTime> {
    let mut group = c.benchmark_group(name);
    group
        .sample_size(if size >= 10_000 { 10 } else { 20 })
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3));
    group
}

/// The benchmarks of one log family at each of `sizes`; with `trend`, the
/// interval pass and the file-backed records too.
fn bench_family<L: DurableLog>(c: &mut Criterion, sizes: &[u32], trend: bool) {
    for &size in sizes {
        let mut bench = Bench::<L>::new(size, CountingStorage::memory());
        let mut group = group(c, format!("log_persistence_{}_{size}", L::NAME), size);
        group.bench_function("commit_append", |b| {
            b.iter_custom(|iters| bench.commit_append(iters))
        });
        if trend {
            let mut clock = Duration::from_secs(1);
            group.bench_function("interval_pass", |b| {
                b.iter_custom(|iters| bench.interval_pass(iters, &mut clock))
            });
        }
        group.throughput(Throughput::Elements(u64::from(CADENCE)));
        group.bench_function("records_with_commit", |b| {
            b.iter_custom(|iters| bench.records_with_commit(iters))
        });
        report(&format!("{} {size}", L::NAME), &bench.storage, CADENCE);
        if trend {
            let dir = TempDir::new("log-bench");
            let mut on_file = Bench::<L>::new(size, CountingStorage::file(&dir.join("log")));
            group.bench_function("records_with_commit_file", |b| {
                b.iter_custom(|iters| on_file.records_with_commit(iters))
            });
            report(
                &format!("{} {size} on file", L::NAME),
                &on_file.storage,
                CADENCE,
            );
        }
        group.finish();
    }
}

fn bench_logs(c: &mut Criterion) {
    bench_family::<TrendLogObject>(c, &SIZES, true);
    bench_family::<EventLogObject>(c, &SIZES, false);
    bench_family::<TrendLogMultipleObject>(c, &MULTIPLE_SIZES, false);
}

/// An Audit Log and the index of its next record.
struct AuditBench {
    log: AuditLogObject,
    next: u32,
}

impl AuditBench {
    fn new(size: u32, storage: &Arc<CountingStorage>) -> Self {
        let (log, next) = audit_filled(1, size, storage);
        Self { log, next }
    }

    /// See the module comment.
    fn add_record(&mut self, iters: u64) -> Duration {
        let mut timed = Duration::ZERO;
        for _ in 0..iters {
            let record = audit_record(self.next);
            self.next += 1;
            let started = Instant::now();
            let added = self.log.add_record(black_box(record));
            timed += started.elapsed();
            added.expect("the log takes the record");
        }
        timed
    }

    /// See the module comment.
    fn staged_batch_guard(&mut self, iters: u64) -> Duration {
        let mut timed = Duration::ZERO;
        for _ in 0..iters {
            let batch: Arc<[_]> = Arc::from([audit_notification(self.next)]);
            self.next += 1;
            let started = Instant::now();
            let stage = AuditLogNotificationSink::stage_notification_batch(
                &mut self.log,
                batch,
                APDU_TIMEOUT_MS,
                None,
            );
            timed += started.elapsed();
            let Ok(AuditBatchStage::Staged(staged)) = stage else {
                panic!("the batch stages: {stage:?}");
            };
            staged.saved().block();
            let started = Instant::now();
            let finished =
                AuditLogNotificationSink::finish_notification_batch(&mut self.log, staged);
            timed += started.elapsed();
            assert!(finished.expect("the batch commits").1);
        }
        timed
    }
}

fn bench_audit_log(c: &mut Criterion) {
    for size in AUDIT_SIZES {
        let storage = CountingStorage::memory();
        let mut bench = AuditBench::new(size, &storage);
        let mut group = group(c, format!("log_persistence_audit_log_{size}"), size);
        group.bench_function("add_record", |b| {
            b.iter_custom(|iters| bench.add_record(iters))
        });
        group.bench_function("staged_batch_guard", |b| {
            b.iter_custom(|iters| bench.staged_batch_guard(iters))
        });
        report(&format!("audit_log {size}"), &storage, 1);

        let dir = TempDir::new("audit-bench");
        let storage = CountingStorage::file(&dir.join("audit"));
        let mut on_file = AuditBench::new(size, &storage);
        group.bench_function("add_record_file", |b| {
            b.iter_custom(|iters| on_file.add_record(iters))
        });
        report(&format!("audit_log {size} on file"), &storage, 1);
        group.finish();
    }
}

criterion_group!(benches, bench_logs, bench_audit_log);
criterion_main!(benches);
