//! A durable log against power loss and failing storage (#2921): at every
//! step storage takes, a power loss leaves a state the log handed over,
//! no older than the last one it had synchronized, and no damage report.
//! The script here crosses appends, syncs, their markers, a purge, written
//! and configured settings, checkpoints, and (with a step failed first)
//! the image a log writes from memory.

use std::sync::Arc;
use std::time::Duration;

use bacnet_types::constructed::{BACnetLogRecord, LogDatum};
use bacnet_types::enums::{ObjectType, PropertyIdentifier as P};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use super::store::DurableLog;
use super::store::replay::Finding;
use super::tests::{Counted, DATE, HandClock, at, recovered, settled, trend_record};
use super::*;
use crate::traits::{BACnetObject, Timed};
use crate::trend::TrendLogObject;

pub(super) fn oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::TREND_LOG, 1).unwrap()
}

/// Synchronize at every record.
pub(super) const EVERY_RECORD: LogCommitCadence = LogCommitCadence {
    records: 1,
    interval: Duration::ZERO,
};

/// A record of about 6 KiB, so a dozen pass the journal's 64 KiB.
pub(super) fn big_record(hour: u8) -> BACnetLogRecord {
    BACnetLogRecord {
        date: DATE,
        time: at(hour),
        log_datum: LogDatum::BitstringValue {
            unused_bits: 0,
            data: vec![hour; 6000],
        },
        status_flags: None,
    }
}

/// The log as it stands, as a snapshot at generation 0.
pub(super) fn live(log: &mut TrendLogObject) -> LogSnapshot<BACnetLogRecord> {
    let state = log.log_state();
    let (_, buffer) = log.durable_parts();
    state.snapshot(oid(), buffer.records().iter().cloned().collect())
}

/// A Trend Log of four records on `storage`, synchronizing at every
/// record, its hand-overs traced.
pub(super) fn traced_log(storage: &Arc<Counted>) -> Option<TrendLogObject> {
    let mut log = TrendLogObject::with_storage(1, "TL-1", 4, storage.clone()).ok()?;
    log.set_commit_cadence(EVERY_RECORD).unwrap();
    log.bind_clocks(&crate::traits::Clocks {
        clock: Some(HandClock::at(10)),
        ..crate::traits::Clocks::default()
    });
    let now = live(&mut log);
    log.durable_parts().0.unwrap().trace_hand_overs(now);
    Some(log)
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Op {
    Record(u8),
    Big(u8),
    /// A peer's write of Notification_Class: kept, and synchronized
    /// before it is answered.
    Class(u64),
    /// The application's setter: journaled with whatever comes next.
    Threshold(u32),
    /// A peer's write of Record_Count 0.
    Purge,
    Enable(bool),
}

impl Op {
    pub(super) fn apply(self, log: &mut TrendLogObject) {
        let mut write = |property, value| {
            let _ = log.write_property(property, None, value, None);
        };
        match self {
            Self::Record(hour) => {
                let _ = log.add_record(trend_record(hour));
            }
            Self::Big(hour) => {
                let _ = log.add_record(big_record(hour));
            }
            Self::Class(class) => write(P::NOTIFICATION_CLASS, PropertyValue::Unsigned(class)),
            Self::Threshold(threshold) => log.set_notification_threshold(threshold),
            Self::Purge => write(P::RECORD_COUNT, PropertyValue::Unsigned(0)),
            Self::Enable(enable) => write(P::ENABLE, PropertyValue::Boolean(enable)),
        }
    }
}

/// Small records past the buffer's size, settings of both kinds, a
/// purge, a stop and start, then big records through two checkpoints.
pub(super) fn script() -> Vec<Op> {
    let mut ops = vec![
        Op::Record(1),
        Op::Record(2),
        Op::Class(9),
        Op::Record(3),
        Op::Threshold(2),
        Op::Record(4),
        Op::Record(5),
        Op::Record(6),
        Op::Purge,
        Op::Record(7),
        Op::Enable(false),
        Op::Record(8),
        Op::Enable(true),
        Op::Class(4),
    ];
    ops.extend((9..36).map(Op::Big));
    ops.push(Op::Record(36));
    ops
}

/// What one run of the script came to.
struct Run {
    storage: Arc<Counted>,
    /// The log at each hand-over.
    handed: Vec<LogSnapshot<BACnetLogRecord>>,
    /// How many of those hand-overs storage is known to hold
    /// synchronized: a power loss leaves one of the rest, or the last of
    /// these.
    synchronized: usize,
    /// The changing steps storage took.
    steps: usize,
}

/// Run the script on new storage, armed to stop dead before step `crash`
/// and to fail step `fail` once.
fn run(crash: Option<usize>, fail: Option<usize>) -> Run {
    let storage = Counted::new();
    if let Some(step) = crash {
        storage.arm_crash(step);
    }
    if let Some(step) = fail {
        storage.arm_fail(step);
    }
    let Some(mut log) = traced_log(&storage) else {
        // The first open did not get through.
        let steps = storage.faults().steps();
        return Run {
            storage,
            handed: Vec::new(),
            synchronized: 0,
            steps,
        };
    };
    let mut synchronized = 1;
    for op in script() {
        let before = (storage.syncs(), storage.images(), storage.faults().steps());
        op.apply(&mut log);
        settled(&mut log);
        let faults = storage.faults();
        let landed = storage.syncs() > before.0 || storage.images() > before.1;
        let failed = fail.is_some_and(|step| (before.2..faults.steps()).contains(&step));
        // Whatever was handed over is synchronized once a sync or an
        // image has come back with no step failing or stopping first.
        if landed && !failed && !faults.crashed() {
            synchronized = log.store().unwrap().hand_overs().len();
        }
    }
    let handed = log.store().unwrap().hand_overs().to_vec();
    let steps = storage.faults().steps();
    drop(log);
    Run {
        storage,
        handed,
        synchronized,
        steps,
    }
}

/// A log started on a copy of `files` takes a record and synchronizes it,
/// and the start after that finds the journal sound with the record in
/// it: the first start left its counter where replay expects the next
/// transaction.
pub(super) fn goes_on_after_a_restart(files: &MemoryLogFiles, what: &str) {
    let files = files.detached();
    let storage = Counted::on(&files);
    let mut log = traced_log(&storage).unwrap_or_else(|| panic!("{what}: the log starts"));
    log.add_record(trend_record(23)).unwrap();
    settled(&mut log);
    let expected = live(&mut log);
    drop(log);
    let found = recovered::<BACnetLogRecord>(&files, oid()).unwrap();
    assert_eq!(found.finding, Finding::Sound, "{what}: after a restart");
    let snapshot = found.snapshot.expect("an image");
    assert_eq!(
        (snapshot.records, snapshot.total_record_count),
        (expected.records, expected.total_record_count),
        "{what}: after a restart"
    );
}

/// Every state a power loss may leave after `run` holds a log the run
/// handed over, no older than the last one synchronized, and reads as no
/// damage; a log started on it goes on, and restarts sound (from every
/// state with `restart`, else from those with a hole). Returns how many
/// of the states held a hole.
fn check(run: &Run, restart: bool, what: &str) -> usize {
    let mut holes = 0;
    for (index, state) in run.storage.faults().crash_states().iter().enumerate() {
        let what = format!("{what}, state {index}");
        let found = recovered::<BACnetLogRecord>(&state.files, oid())
            .unwrap_or_else(|error| panic!("{what}: a start refuses the files: {error:?}"));
        holes += usize::from(state.hole);
        if restart || state.hole {
            goes_on_after_a_restart(&state.files, &what);
        }
        if state.torn_start {
            // A mark written in part, which one sector never is, reads as
            // damage; what verifies is still served.
            continue;
        }
        assert!(
            !matches!(found.finding, Finding::Damaged(_)),
            "{what}: {:?} (hole: {})",
            found.finding,
            state.hole
        );
        let Some(mut snapshot) = found.snapshot else {
            assert!(
                run.handed.is_empty(),
                "{what}: no image, after a first open"
            );
            continue;
        };
        snapshot.generation = 0;
        if run.handed.is_empty() {
            // The first open was cut short after its image: the log as
            // configured, with nothing in it.
            assert_eq!(
                (snapshot.total_record_count, snapshot.records.len()),
                (0, 0),
                "{what}"
            );
            continue;
        }
        let newest = run.handed.iter().rposition(|handed| *handed == snapshot);
        let Some(newest) = newest else {
            panic!(
                "{what}: storage holds a log never handed over: Total_Record_Count {}, {} \
                 records",
                snapshot.total_record_count,
                snapshot.records.len()
            );
        };
        assert!(
            newest + 1 >= run.synchronized,
            "{what}: hand-over {newest} is older than the {} synchronized",
            run.synchronized
        );
    }
    holes
}

/// The script as it runs with no fault: it crosses two checkpoints, every
/// number storage sees is above the one before, and the files hold the
/// log.
#[test]
fn the_script_runs_clean_through_two_checkpoints() {
    let clean = run(None, None);
    assert_eq!(
        clean.storage.images(),
        3,
        "the first image and two checkpoints"
    );
    let numbers = clean.storage.numbers();
    assert!(
        numbers.windows(2).all(|pair| pair[0] <= pair[1]),
        "{numbers:?}"
    );
    let stored = clean.storage.stored::<BACnetLogRecord>(oid());
    let mut last = clean.handed.last().unwrap().clone();
    last.generation = stored.generation;
    assert_eq!(stored, last);
    assert_eq!(clean.synchronized, clean.handed.len());
    check(&clean, true, "no fault");
}

/// §6.8 rows 1 to 6: a power loss before each step storage takes.
#[test]
fn a_power_loss_at_any_step_leaves_a_log_that_was_handed_over() {
    let steps = run(None, None).steps;
    assert!(steps > 100, "{steps} steps");
    let mut holes = 0;
    for step in 0..=steps {
        let crashed = run(Some(step), None);
        holes += check(&crashed, true, &format!("stopped before step {step}"));
    }
    // The model's late-allocation states were among them.
    assert!(holes > 0);
}

/// Every fourth step from `first` fails, the log writes itself as an
/// image from memory, and the power goes at any step of that.
fn check_a_power_loss_after_a_failed_step(first: usize) {
    let steps = run(None, None).steps;
    for fail in (first..steps).step_by(4) {
        let failed = run(None, Some(fail));
        check(&failed, true, &format!("step {fail} failed"));
        // The log caught up: storage holds what it last handed over.
        if let Some(last) = failed.handed.last() {
            let mut stored = failed.storage.stored::<BACnetLogRecord>(oid());
            stored.generation = 0;
            assert_eq!(&stored, last, "step {fail} failed");
        }
        for crash in fail + 1..fail + 12 {
            let crashed = run(Some(crash), Some(fail));
            check(
                &crashed,
                false,
                &format!("step {fail} failed, stopped before step {crash}"),
            );
        }
    }
}

/// §6.8 rows 7, 9 and 10, whichever step fails. A quarter of the steps to a
/// test, since all of them take over a minute on a slow machine and tests
/// run beside each other.
mod a_power_loss_after_a_failed_step_leaves_a_log_that_was_handed_over {
    use super::check_a_power_loss_after_a_failed_step;

    #[test]
    fn steps_from_the_first() {
        check_a_power_loss_after_a_failed_step(0);
    }

    #[test]
    fn steps_from_the_second() {
        check_a_power_loss_after_a_failed_step(1);
    }

    #[test]
    fn steps_from_the_third() {
        check_a_power_loss_after_a_failed_step(2);
    }

    #[test]
    fn steps_from_the_fourth() {
        check_a_power_loss_after_a_failed_step(3);
    }
}
