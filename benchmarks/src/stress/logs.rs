//! Durable logs under a ReadProperty load (#2921): what saving its logs
//! costs a server's readers, and what it writes.
//!
//! Each step puts `--logs` full logs of the step's size in a B/IP server's
//! database, kept in files in a temporary directory (a Trend Log's journal
//! and images, an Audit Log's image at every commit; each save ends with
//! `File::sync_all`). For `--duration`
//! seconds one task appends records to them in turn at `--rate` records a
//! second (0: as fast as it can), as the trend poller does, each under its
//! own hold of the database write guard, while `--readers` clients read an
//! Analog Input's Present_Value over loopback, one request after another.
//!
//! - `trend`: Trend Logs at the default cadence: the journal is
//!   synchronized after 100 records, or `--commit-interval` seconds after
//!   the first record no synchronization covers, which the server's
//!   once-a-second pass checks. Each record is appended to the journal by
//!   the log's writer thread; the image is written at a checkpoint.
//! - `audit`: Audit Logs, each record a one-notification batch staged as
//!   the server stages one: built and checked under the guard, committed
//!   with the guard dropped, taken under the guard again.
//!
//! Each hold of the guard is timed in nanoseconds. Beside all holds, the
//! scenario keeps the holds that start a save: a Trend Log's 100th record
//! since its last save (a save the time trigger starts is not told apart,
//! and the server's own pass, which starts it, is not timed), or an Audit
//! Log record's two holds together. A Trend Log's octets are counted as
//! its storage is handed them. An Audit Log's are counted by encoding each
//! image once more after its save, on the log's writer thread
//! ([`CountingStorage::file_counted`]); the next save waits for that
//! encode, so `--no-octets` leaves it out where the save sets the pace (an
//! Audit Log taking records as fast as it can).
//!
//! The step's curve point is the readers'; the persistence figures (records
//! appended a second, the guard's holds, read latency up to the maximum,
//! saves and octets) are in the result's parameters.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bacnet_objects::audit::{AuditBatchStage, MAX_AUDIT_RECORDS};
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::log_persistence::LogCommitCadence;
use bacnet_objects::trend::TrendLogObject;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use hdrhistogram::Histogram;
use tokio::sync::RwLock;
use tokio::time::MissedTickBehavior;

use crate::logs::{
    CountingStorage, Counts, DurableLog, TempDir, audit_filled, audit_notification, check_durable,
    filled,
};
use crate::stress::harness::{make_bip_server_with_db, make_large_db, make_stress_client};
use crate::stress::output::{DegradationPoint, LatencyRecorder, LatencyStats};

/// The APDU_Timeout an Audit batch's merge window is computed from.
const APDU_TIMEOUT_MS: u32 = 3_000;

/// Which log the scenario appends to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Trend,
    Audit,
}

impl Kind {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "trend" => Some(Self::Trend),
            "audit" => Some(Self::Audit),
            _ => None,
        }
    }

    fn object_type(self) -> ObjectType {
        match self {
            Self::Trend => ObjectType::TREND_LOG,
            Self::Audit => ObjectType::AUDIT_LOG,
        }
    }
}

/// The scenario's settings beside its steps and duration.
#[derive(Clone, Copy, Debug)]
pub struct LogsOptions {
    pub kind: Kind,
    pub logs: u32,
    /// Records a second over all logs; 0 for as fast as the appender can.
    pub rate: u64,
    pub readers: u32,
    /// The Trend Logs' time trigger.
    pub commit_interval: Duration,
    /// Count the octets handed to storage (see the module comment).
    pub count_octets: bool,
}

/// Refuse steps a durable log of `options.kind` can't be built at.
pub fn check(options: &LogsOptions, steps: &[u64]) -> Result<(), String> {
    for &step in steps {
        if options.kind == Kind::Trend {
            check_durable::<TrendLogObject>(step as u32).map_err(|error| {
                format!("a durable Trend Log can't keep {step} records: {error}")
            })?;
        }
    }
    Ok(())
}

/// Hold times in nanoseconds.
struct Holds(Histogram<u64>);

impl Holds {
    fn new() -> Self {
        Self(Histogram::new_with_bounds(1, 60_000_000_000, 3).expect("valid bounds"))
    }

    fn record(&mut self, held: Duration) {
        let nanos = u64::try_from(held.as_nanos()).unwrap_or(u64::MAX);
        self.0.saturating_record(nanos.max(1));
    }

    fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "count": self.0.len(),
            "p50": self.0.value_at_quantile(0.50),
            "p99": self.0.value_at_quantile(0.99),
            "p999": self.0.value_at_quantile(0.999),
            "max": self.0.max(),
        })
    }

    /// `quantile` in microseconds, to a tenth.
    fn micros(&self, quantile: f64) -> f64 {
        (self.0.value_at_quantile(quantile) / 100) as f64 / 10.0
    }
}

/// One step's logs, in `db`, and their storages.
struct Logs {
    oids: Vec<ObjectIdentifier>,
    next: Vec<u32>,
    /// Records each Trend Log took since its last save by count.
    since_save: Vec<u32>,
    storages: Vec<Arc<CountingStorage>>,
}

impl Logs {
    fn build(options: &LogsOptions, size: u32, dir: &TempDir, db: &mut ObjectDatabase) -> Self {
        let mut logs = Self {
            oids: Vec::new(),
            next: Vec::new(),
            since_save: Vec::new(),
            storages: Vec::new(),
        };
        for instance in 1..=options.logs {
            let base = dir.join(&format!("log-{instance}"));
            let storage = if options.count_octets {
                CountingStorage::file_counted(&base)
            } else {
                CountingStorage::file(&base)
            };
            let next = match options.kind {
                Kind::Trend => {
                    let (mut log, next) = filled::<TrendLogObject>(instance, size, &storage);
                    log.set_commit_cadence(LogCommitCadence {
                        interval: options.commit_interval,
                        ..LogCommitCadence::default()
                    })
                    .expect("a log with storage");
                    db.add(Box::new(log)).expect("the database takes the log");
                    next
                }
                Kind::Audit => {
                    let (log, next) = audit_filled(instance, size, &storage);
                    db.add(Box::new(log)).expect("the database takes the log");
                    next
                }
            };
            logs.oids.push(
                ObjectIdentifier::new(options.kind.object_type(), instance)
                    .expect("a valid identifier"),
            );
            logs.next.push(next);
            // A filled log has just synchronized.
            logs.since_save.push(0);
            logs.storages.push(storage);
        }
        logs
    }

    /// Every storage's counts, summed.
    fn counts(&self) -> Counts {
        self.storages.iter().map(|storage| storage.counts()).fold(
            Counts::default(),
            |sum, counts| Counts {
                syncs: sum.syncs + counts.syncs,
                images: sum.images + counts.images,
                octets: sum.octets + counts.octets,
                commit_time: sum.commit_time + counts.commit_time,
                longest_commit: sum.longest_commit.max(counts.longest_commit),
                failures: sum.failures + counts.failures,
            },
        )
    }
}

/// Append one record to log `index`, timing each hold of the write guard
/// into `held`, and the holds that start a save into `saving` (see the
/// module comment). Returns whether the log took it.
async fn append(
    kind: Kind,
    db: &RwLock<ObjectDatabase>,
    logs: &mut Logs,
    index: usize,
    held: &mut Holds,
    saving: &mut Holds,
) -> bool {
    let oid = logs.oids[index];
    let number = logs.next[index];
    logs.next[index] += 1;
    match kind {
        Kind::Trend => {
            let record = TrendLogObject::record(number);
            let mut guard = db.write().await;
            let started = Instant::now();
            let added = guard
                .get_mut(&oid)
                .and_then(|log| log.log_buffer_mut())
                .expect("a Trend Log")
                .add_trend_record(record);
            drop(guard);
            let took = started.elapsed();
            held.record(took);
            logs.since_save[index] += 1;
            if logs.since_save[index] == LogCommitCadence::DEFAULT_RECORDS {
                logs.since_save[index] = 0;
                saving.record(took);
            }
            added.is_ok()
        }
        Kind::Audit => {
            let batch = [audit_notification(number)];
            loop {
                let mut guard = db.write().await;
                let started = Instant::now();
                let stage = guard
                    .get_mut(&oid)
                    .and_then(|log| log.audit_log_mut())
                    .and_then(|log| log.notification_sink())
                    .expect("an Audit Log")
                    .stage_notification_batch(&batch, APDU_TIMEOUT_MS, None);
                drop(guard);
                let staging = started.elapsed();
                held.record(staging);
                let staged = match stage {
                    Ok(AuditBatchStage::Staged(staged)) => staged,
                    Ok(AuditBatchStage::Busy(wait)) => {
                        wait.await;
                        continue;
                    }
                    Ok(AuditBatchStage::Done(..)) | Err(_) => return false,
                };
                staged.saved().await;
                let mut guard = db.write().await;
                let started = Instant::now();
                let finished = guard
                    .get_mut(&oid)
                    .and_then(|log| log.audit_log_mut())
                    .and_then(|log| log.notification_sink())
                    .expect("an Audit Log")
                    .finish_notification_batch(staged);
                drop(guard);
                let finishing = started.elapsed();
                held.record(finishing);
                saving.record(staging + finishing);
                return finished.is_ok();
            }
        }
    }
}

fn stats_json(stats: &LatencyStats) -> serde_json::Value {
    serde_json::json!({
        "p50": stats.p50,
        "p99": stats.p99,
        "p999": stats.p999,
        "max": stats.max,
    })
}

pub async fn run(
    options: LogsOptions,
    duration_secs: u64,
    steps: &[u64],
) -> (Vec<DegradationPoint>, serde_json::Value) {
    let mut curve = Vec::new();
    let mut figures = Vec::new();

    for &step in steps {
        let size = match options.kind {
            Kind::Trend => step as u32,
            Kind::Audit => (step as u32).min(MAX_AUDIT_RECORDS),
        };
        eprintln!(
            "--- {} {:?} logs of {size} records ---",
            options.logs, options.kind
        );
        let dir = TempDir::new("stress-logs");
        let mut db = make_large_db(1234, 10);
        let mut logs = Logs::build(&options, size, &dir, &mut db);
        let mut server = make_bip_server_with_db(db).await.unwrap();
        let server_mac = server.local_mac().to_vec();
        let database = Arc::clone(server.database());
        let mut readers = Vec::new();
        for _ in 0..options.readers {
            readers.push(make_stress_client().await.unwrap());
        }

        for storage in &logs.storages {
            storage.clear_longest();
        }
        let before = logs.counts();
        let started = Instant::now();
        let deadline = started + Duration::from_secs(duration_secs);
        let mut handles = Vec::new();
        for client in readers {
            let mac = server_mac.clone();
            handles.push(tokio::spawn(async move {
                let mut recorder = LatencyRecorder::new();
                let oid = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
                while Instant::now() < deadline {
                    let start = Instant::now();
                    match client
                        .read_property(&mac, oid, PropertyIdentifier::PRESENT_VALUE, None)
                        .await
                    {
                        Ok(_) => recorder.record_success(start),
                        Err(_) => recorder.record_failure(),
                    }
                }
                let ended = Instant::now();
                let _ = client.stop().await;
                (recorder, ended)
            }));
        }

        let mut held = Holds::new();
        let mut saving = Holds::new();
        let mut appended = 0u64;
        let mut refused = 0u64;
        let mut pace = (options.rate > 0).then(|| {
            let mut pace =
                tokio::time::interval(Duration::from_secs_f64(1.0 / options.rate as f64));
            pace.set_missed_tick_behavior(MissedTickBehavior::Skip);
            pace
        });
        let mut index = 0;
        while Instant::now() < deadline {
            if let Some(pace) = &mut pace {
                pace.tick().await;
            }
            if append(
                options.kind,
                &database,
                &mut logs,
                index,
                &mut held,
                &mut saving,
            )
            .await
            {
                appended += 1;
            } else {
                refused += 1;
            }
            index = (index + 1) % logs.oids.len();
        }
        let appending = started.elapsed();
        let written = logs.counts().since(&before);

        let mut results = Vec::new();
        for handle in handles {
            if let Ok(result) = handle.await {
                results.push(result);
            }
        }
        let mut reads = LatencyRecorder::new();
        for (recorder, _) in &results {
            reads.merge(recorder);
        }
        let point = DegradationPoint::from_clients(step, started, results);
        point.log();
        let read_stats = reads.stats();
        let records_per_sec = appended as f64 / appending.as_secs_f64();
        let octets_per_record = options
            .count_octets
            .then(|| written.octets / appended.max(1));
        eprintln!(
            "  appended {appended} ({refused} refused) = {records_per_sec:.0} per second; guard held p99 {} µs, max {} µs; reads p999 {} µs, max {} µs",
            held.micros(0.99),
            held.micros(1.0),
            read_stats.p999,
            read_stats.max,
        );
        eprintln!(
            "  holds that start a save: {}, median {} µs, p99 {} µs, max {} µs",
            saving.0.len(),
            saving.micros(0.5),
            saving.micros(0.99),
            saving.micros(1.0),
        );
        eprintln!(
            "  {} saves ({} of them whole images, {} failed), {}; longest save {:?}",
            written.syncs,
            written.images,
            written.failures,
            match octets_per_record {
                Some(per_record) => format!("{} octets = {per_record} per record", written.octets),
                None => "octets not counted".into(),
            },
            written.longest_commit,
        );
        figures.push(serde_json::json!({
            "buffer_size": size,
            "records_appended": appended,
            "records_refused": refused,
            "records_per_sec": records_per_sec,
            "guard_held_ns": held.json(),
            "save_start_held_ns": saving.json(),
            "read_us": stats_json(&read_stats),
            "saves": written.syncs,
            "images": written.images,
            "saves_failed": written.failures,
            "octets_written": options.count_octets.then_some(written.octets),
            "octets_per_record": octets_per_record,
            "mean_save_ms": written.commit_time.as_secs_f64() * 1_000.0
                / written.syncs.max(1) as f64,
            "longest_save_ms": written.longest_commit.as_secs_f64() * 1_000.0,
        }));
        curve.push(point);

        let _ = server.stop().await;
        // Dropping the database waits for the logs' last commits.
        let _ = tokio::task::spawn_blocking(move || {
            drop(database);
            drop(server);
        })
        .await;
        drop(dir);
    }

    (curve, serde_json::Value::Array(figures))
}
