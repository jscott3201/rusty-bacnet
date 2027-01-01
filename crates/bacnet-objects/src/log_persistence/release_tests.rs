//! A durable log that lets go of its storage, as the server's stop has
//! it do (#2921): what it took is in storage and the storage is free once
//! the release is finished; the call itself touches no storage; and the
//! log answers afterwards as it did, storing nothing more.

use std::sync::Arc;

use bacnet_types::enums::PropertyIdentifier as P;
use bacnet_types::error::Error;
use bacnet_types::primitives::PropertyValue;

use super::journal_tests::live;
use super::store::DurableLog;
use super::tests::{Counted, settled, trend_record};
use super::*;
use crate::traits::BACnetObject;
use crate::trend::TrendLogObject;

fn log_on(storage: Arc<dyn LogStorage>) -> Result<TrendLogObject, Error> {
    TrendLogObject::with_storage(1, "TL-1", 4, storage)
}

/// Another log on `files`, through a storage of its own.
fn another(files: &MemoryLogFiles) -> Result<TrendLogObject, Error> {
    log_on(Arc::new(MemoryLogStorage::new(files.clone())))
}

/// A log told to let go of its storage has synchronized what it took and
/// freed the storage once the release is finished: a new log opens the
/// same files at once, with the old one still alive, and finds every
/// record. The same when an image is still owed for a failure. The old
/// log serves on, and a record it takes then is stored nowhere.
#[test]
fn a_log_that_lets_go_of_its_storage_leaves_it_whole_and_free() {
    for failing in [false, true] {
        let storage = Counted::new();
        let files = storage.files.clone();
        let mut first = log_on(storage.clone()).unwrap();
        first.add_record(trend_record(1)).unwrap();
        settled(&mut first);
        if failing {
            // The append fails; the image that answers it is owed until
            // the next hook, which the release is.
            storage.fail_next();
        }
        first.add_record(trend_record(2)).unwrap();
        settled(&mut first);
        assert!(matches!(another(&files), Err(Error::InvalidConfig(_))));

        // The test keeps its own handle on the storage: the release
        // closes the storage all the same, and says its saves landed.
        assert_eq!(storage.closes(), 0);
        let release = first.release_storage().expect("a release");
        release.finish().expect("everything the log took is stored");
        assert_eq!(storage.closes(), 1);
        assert!(first.release_storage().is_none(), "once");
        let mut second = another(&files).expect("the storage is free");
        let mut expected = live(&mut first);
        let mut found = live(&mut second);
        // The new log notes its start with a record of its own.
        expected
            .records
            .retain(|record| found.records.contains(record));
        found.records.truncate(expected.records.len());
        assert_eq!(found.records, vec![trend_record(1), trend_record(2)]);
        assert_eq!(expected.records, found.records, "failing: {failing}");

        // The old log serves on, and takes a record it keeps nowhere,
        // which it says (once).
        assert!(!first.store().unwrap().warned_unstored());
        first.add_record(trend_record(3)).unwrap();
        assert!(first.records().contains(&trend_record(3)));
        assert!(first.store().unwrap().warned_unstored());
        drop(first);
        drop(second);
        let after = another(&files).unwrap();
        assert!(!after.records().contains(&trend_record(3)));
    }
}

/// The call that lets go makes no storage call: it returns while the
/// writer is held inside an append, with the storage still taken. The
/// storage calls left, and the close, are the release's to finish, where
/// the caller chooses: the server finishes it off the database guard.
#[cfg(feature = "std")]
#[test]
fn letting_go_calls_no_storage_until_the_release_is_finished() {
    let storage = Counted::new();
    let files = storage.files.clone();
    let mut log = log_on(storage.clone()).unwrap();
    let held = storage.hold_appends();
    log.add_record(trend_record(1)).unwrap();
    storage.wait_for_a_held_append();
    // A second record, queued behind the append the writer is held in.
    log.add_record(trend_record(2)).unwrap();
    let appends = storage.appends();

    let release = log.release_storage().expect("a release");
    assert_eq!(
        storage.appends(),
        appends,
        "nothing was written by the call"
    );
    assert!(matches!(another(&files), Err(Error::InvalidConfig(_))));

    drop(held);
    release.finish().unwrap();
    let reopened = another(&files).expect("the storage is free");
    assert!(reopened.records().contains(&trend_record(1)));
    assert!(reopened.records().contains(&trend_record(2)));
}

/// Letting go changes one thing: the log stores nothing more. What it
/// says of itself stays (reopened, the settings a write set, its
/// cadence), a setting a peer wrote still wins over the application's
/// setter, and a write made afterwards is kept the same way. Only the
/// cadence can no longer be set, which says why.
#[test]
fn a_log_that_let_go_answers_as_it_did() {
    let files = MemoryLogFiles::new();
    let mut first = another(&files).unwrap();
    first
        .write_property(
            P::NOTIFICATION_CLASS,
            None,
            PropertyValue::Unsigned(7),
            None,
        )
        .unwrap();
    first.add_record(trend_record(1)).unwrap();
    drop(first);

    let mut log = another(&files).unwrap();
    assert!(log.reopened());
    let written = log.written_reporting();
    assert_eq!(written.notification_class, Some(7));
    let cadence = log.commit_cadence();
    let generation = log.storage_generation();

    log.release_storage().expect("a release").finish().unwrap();
    assert!(log.reopened());
    assert_eq!(log.written_reporting(), written);
    assert_eq!(log.commit_cadence(), cadence);
    assert_eq!(log.storage_generation(), generation);
    // The peer's write still wins over the setter.
    log.set_notification_class(3);
    assert_eq!(
        log.read_property(P::NOTIFICATION_CLASS, None).unwrap(),
        PropertyValue::Unsigned(7)
    );
    // A write made now is served, and wins the same way.
    log.write_property(
        P::NOTIFICATION_CLASS,
        None,
        PropertyValue::Unsigned(9),
        None,
    )
    .unwrap();
    log.set_notification_class(3);
    assert_eq!(
        log.read_property(P::NOTIFICATION_CLASS, None).unwrap(),
        PropertyValue::Unsigned(9)
    );
    assert_eq!(log.written_reporting().notification_class, Some(9));
    let refused = log.set_commit_cadence(LogCommitCadence::default());
    let Err(Error::InvalidConfig(refusal)) = refused else {
        panic!("{refused:?}");
    };
    assert!(
        refusal.to_string().contains("let go of its storage"),
        "{refusal}"
    );
    // Clearing the written settings works on what the log serves.
    log.clear_written_reporting().unwrap();
    assert_eq!(log.written_reporting().notification_class, None);

    // Storage holds what it held when the log let go: the first write.
    drop(log);
    let after = another(&files).unwrap();
    assert_eq!(after.written_reporting().notification_class, Some(7));
}

/// A log whose storage failed, and whose image from memory then failed
/// too, says so when it lets go: the release's outcome is an error, since
/// storage may hold less than the log served. The storage is closed and free
/// all the same.
#[test]
fn a_release_says_when_the_last_save_failed() {
    let storage = Counted::new();
    let files = storage.files.clone();
    let mut log = log_on(storage.clone()).unwrap();
    log.add_record(trend_record(1)).unwrap();
    settled(&mut log);
    // The append of the second record fails; the image that answers it
    // is owed until the next hook, which is the release, and fails too.
    storage.fail_next();
    log.add_record(trend_record(2)).unwrap();
    settled(&mut log);
    storage.fail_next();

    let release = log.release_storage().expect("a release");
    let Err(Error::Persistence(failed)) = release.finish() else {
        panic!("a failed last save is the release's outcome");
    };
    assert!(
        failed
            .to_string()
            .contains("storage may not hold the log as it was last served"),
        "{failed}"
    );
    assert_eq!(storage.closes(), 1);
    let reopened = another(&files).expect("the storage is free");
    assert!(reopened.records().contains(&trend_record(1)));
}

/// A failure the log got over before it let go is no failure of the
/// release: the image from memory that answers it lands as the release
/// is finished, and storage holds everything.
#[test]
fn a_release_after_a_failure_that_an_image_answered_is_sound() {
    let storage = Counted::new();
    let files = storage.files.clone();
    let mut log = log_on(storage.clone()).unwrap();
    log.add_record(trend_record(1)).unwrap();
    settled(&mut log);
    storage.fail_next();
    log.add_record(trend_record(2)).unwrap();
    settled(&mut log);

    let release = log.release_storage().expect("a release");
    release.finish().expect("the image landed");
    let reopened = another(&files).expect("the storage is free");
    assert!(reopened.records().contains(&trend_record(2)));
}

/// The last hand-over is made under the caller's guard, as at the
/// server's stop, so it never waits for the writer there: not even when
/// it finds the journal at its hard cap, where an appender waits for the
/// checkpoint. Here the writer is held inside an append the whole time.
#[cfg(feature = "std")]
#[test]
fn the_last_hand_over_does_not_wait_for_the_writer_at_the_hard_cap() {
    let storage = Counted::new();
    let files = storage.files.clone();
    let mut log = log_on(storage.clone()).unwrap();
    let held = storage.hold_appends();
    log.add_record(trend_record(1)).unwrap();
    storage.wait_for_a_held_append();
    // A change no hook has handed over yet, and a journal at its cap
    // for as long as the writer stays in its pass.
    log.set_notification_threshold(3);
    log.durable_parts().0.unwrap().cap_journal_at(0);

    let (done, returned) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let log = &mut log;
        scope.spawn(move || done.send(log.release_storage()));
        // The bound only turns a call that waits into a failure.
        let release = returned.recv_timeout(std::time::Duration::from_secs(10));
        // Either way the writer goes on, so the scope can end.
        drop(held);
        let release = release
            .expect("the last hand-over waited for the writer under its caller's guard")
            .expect("a release");
        release.finish().unwrap();
    });
    let mut reopened = another(&files).expect("the storage is free");
    let mut expected = live(&mut log);
    let mut found = live(&mut reopened);
    // The new log notes its start with a record of its own.
    found.records.truncate(expected.records.len());
    expected.records.truncate(found.records.len());
    assert_eq!(found.records, vec![trend_record(1)]);
    assert_eq!(found.notification_threshold, 3);
    assert_eq!(
        found.notification_threshold,
        expected.notification_threshold
    );
}

/// An image begun in the spare slot and never finished, as a call beside
/// the log's own would leave one, is emptied when the log closes its
/// storage: the next start finds an empty slot, passes over nothing and
/// warns of no damaged slot.
#[test]
fn a_close_empties_a_begun_image_so_the_next_start_passes_over_no_slot() {
    use super::store::replay::Finding;
    use super::tests::recovered;
    use bacnet_types::constructed::BACnetLogRecord;

    let storage = Counted::new();
    let mut log = log_on(storage.clone()).unwrap();
    log.add_record(trend_record(1)).unwrap();
    if let Some(wait) = log.journal_final() {
        wait.block();
    }
    // The first image is in slot 0, so slot 1 is the spare one.
    storage.begin_image(1).unwrap();
    storage.write_image(&[0xAA; 8]).unwrap();
    assert_eq!(storage.files.slot(1).map(|slot| slot.len()), Some(8));
    drop(log);
    assert_eq!(storage.files.slot(1).unwrap_or_default(), Vec::<u8>::new());
    let found = recovered::<BACnetLogRecord>(&storage.files, super::journal_tests::oid()).unwrap();
    assert_eq!(found.passed_over, [None, None]);
    assert_eq!(found.finding, Finding::Sound);
    assert_eq!(found.total_record_count, 1);
}
