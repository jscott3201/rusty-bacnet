//! The writer's side of a change for the Audit Log's family (#2921 part
//! 2, PR 5c): a pass names the step that failed, and a job whose sync
//! returned stands whatever its checkpoint does.

use std::sync::Arc;

use super::MIN_CHECKPOINT_OCTETS;
use super::audit_tests::{Log, Op, make, recovered, state};
use crate::log_persistence::tests::Counted;

/// A log one record short of a due checkpoint, and the id of that record.
fn one_short_of_a_checkpoint() -> (Arc<Counted>, Log, u32) {
    let storage = Counted::new();
    let mut log = Log::open(&storage).ok().unwrap();
    let mut id = 0;
    // A record adds more than 4,096 octets: the next one makes the
    // checkpoint due, and none before it did.
    while log.journal.journal_len + 4_096 < MIN_CHECKPOINT_OCTETS {
        log.change(&Op::Add(id, 4_096)).unwrap();
        id += 1;
    }
    (storage, log, id)
}

/// Condition 1 of the second part (§18.9): a pass says which of its
/// steps failed; and a job whose pass synchronized the journal before its
/// checkpoint failed comes back `Ok`, since what it was asked to store is
/// stored, while the writer refuses as after any failure. A failed append
/// or sync fails the job.
#[test]
fn a_pass_names_the_step_that_failed_and_a_checkpoint_after_its_sync_fails_no_job() {
    use super::writer::{Queue, Stage, Wake, WriterSide};
    use crate::sync::{AtomicU64, Mutex};

    // The append is the change's first step, its sync the second, and the
    // checkpoint's image begins with the third.
    for (step, stage) in [(0, Stage::Append), (1, Stage::Sync), (2, Stage::Checkpoint)] {
        // The pass, called directly.
        let (storage, mut log, id) = one_short_of_a_checkpoint();
        let mut next = log.served.clone();
        let mut building = log.pending.transaction();
        make(&mut next, &Op::Add(id, 4_096), &mut building);
        building.end().unwrap();
        let faults = storage.faults();
        faults.fail_at(faults.steps() + step);
        let failed = log
            .journal
            .pass(None, &log.pending, true, false, &|| false)
            .unwrap_err();
        assert_eq!(failed.stage, stage);

        // The same pass as the writer's job.
        let (storage, mut log, id) = one_short_of_a_checkpoint();
        let mut next = log.served.clone();
        let mut building = log.pending.transaction();
        make(&mut next, &Op::Add(id, 4_096), &mut building);
        building.end().unwrap();
        let queue = Arc::new(Mutex::new(Queue::new(&log.journal)));
        queue.lock().pending.queue_as_one(&log.pending);
        let side = WriterSide::new(log.journal, Arc::clone(&queue), Arc::new(AtomicU64::new(0)));
        let faults = storage.faults();
        faults.fail_at(faults.steps() + step);
        let outcome = side.run(&Wake::synchronized());
        assert_eq!(outcome.is_ok(), stage == Stage::Checkpoint, "{stage:?}");
        assert!(queue.lock().refusing, "{stage:?}");
        // A job that came back Ok left its change in storage, whatever a
        // power cut now does.
        if outcome.is_ok() {
            for cut in storage.faults().crash_states() {
                let stored = recovered(&cut.files).snapshot.unwrap();
                assert_eq!(state(&stored), state(&next));
            }
        }
    }
}
