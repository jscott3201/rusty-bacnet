//! When a durable log synchronizes its journal (#1541, #2921): after the
//! cadence's record count, its interval after the pass that first saw a
//! change no sync had covered, and once more at stop or drop; and what it
//! does when storage fails. Time is the hand-set monotonic `now` the
//! server's pass would give.

use crate::traits::Timed;
use std::sync::Arc;
use std::time::Duration;

use bacnet_types::constructed::{BACnetEventLogRecord, BACnetLogRecord};
use bacnet_types::enums::{ObjectType, PropertyIdentifier as P};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use super::tests::{Counted, HandClock, event_record, settled, trend_record};
use super::*;
use crate::event_log::EventLogObject;
use crate::traits::BACnetObject;
use crate::trend::{TrendLogMultipleObject, TrendLogObject};

const SECOND: Duration = Duration::from_secs(1);

fn oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::TREND_LOG, 1).unwrap()
}

fn trend_log(cadence: LogCommitCadence) -> (TrendLogObject, Arc<Counted>) {
    let storage = Counted::new();
    let mut log = TrendLogObject::with_storage(1, "TL-1", 500, storage.clone()).unwrap();
    log.set_commit_cadence(cadence).unwrap();
    log.bind_clocks(&crate::traits::Clocks {
        clock: Some(HandClock::at(10)),
        ..crate::traits::Clocks::default()
    });
    (log, storage)
}

/// Total_Record_Count as the files hold it, synchronized or not.
fn stored_total(storage: &Counted) -> u32 {
    storage.stored::<BACnetLogRecord>(oid()).total_record_count
}

/// The fewest and the most records a power loss now would leave.
fn durable(storage: &Counted) -> (u32, u32) {
    storage.after_power_loss::<BACnetLogRecord>(oid())
}

/// Never by itself: neither trigger is on.
const NEVER: LogCommitCadence = LogCommitCadence {
    records: 0,
    interval: Duration::ZERO,
};

#[test]
fn every_n_records_synchronize_without_waiting_for_the_interval() {
    let (mut log, storage) = trend_log(LogCommitCadence {
        records: 3,
        interval: Duration::ZERO,
    });
    for (hour, syncs) in [(1, 0), (2, 0), (3, 1), (4, 1), (5, 1), (6, 2)] {
        log.add_record(trend_record(hour)).unwrap();
        settled(&mut log);
        assert_eq!(storage.syncs(), syncs, "after record {hour}");
        // Every record is in the journal as soon as the writer has it.
        assert_eq!(stored_total(&storage), u32::from(hour));
        // A power loss keeps what was synchronized, and any prefix since.
        let synchronized = u32::from(hour) / 3 * 3;
        assert_eq!(durable(&storage), (synchronized, u32::from(hour)));
    }
    // Status records count too: a purge's BUFFER_PURGED is the 7th.
    log.write_property(P::RECORD_COUNT, None, PropertyValue::Unsigned(0), None)
        .unwrap();
    log.add_record(trend_record(7)).unwrap();
    log.add_record(trend_record(8)).unwrap();
    settled(&mut log);
    assert_eq!(storage.syncs(), 3);
    assert_eq!(durable(&storage), (9, 9));
    // The purge is in the journal with them.
    assert_eq!(storage.stored::<BACnetLogRecord>(oid()).records.len(), 3);
    // Nothing but the first image was ever written whole.
    assert_eq!(storage.images(), 1);
}

#[test]
fn the_interval_synchronizes_a_changed_log_and_skips_an_unchanged_one() {
    let (mut log, storage) = trend_log(LogCommitCadence {
        records: 0,
        interval: 60 * SECOND,
    });
    log.advance_monotonic_time(Duration::ZERO);
    log.add_record(trend_record(1)).unwrap();
    // The pass that first sees the record starts the interval.
    log.advance_monotonic_time(SECOND);
    log.advance_monotonic_time(60 * SECOND);
    settled(&mut log);
    assert_eq!(storage.syncs(), 0);
    assert_eq!(durable(&storage), (0, 1));
    log.advance_monotonic_time(61 * SECOND);
    settled(&mut log);
    assert_eq!(storage.syncs(), 1);
    assert_eq!(durable(&storage), (1, 1));

    // Nothing changed: no sync however long it waits.
    for seconds in [62, 125, 300] {
        log.advance_monotonic_time(seconds * SECOND);
    }
    settled(&mut log);
    assert_eq!((storage.syncs(), storage.appends()), (1, 2));

    // A peer's write of a setting is a change too, journaled at the next
    // look and synchronized an interval after it.
    log.write_property(P::LOG_INTERVAL, None, PropertyValue::Unsigned(500), None)
        .unwrap();
    log.advance_monotonic_time(301 * SECOND);
    settled(&mut log);
    let stored = storage.stored::<BACnetLogRecord>(oid());
    assert_eq!(stored.acquisition.unwrap().log_interval, 500);
    assert_eq!(storage.syncs(), 1);
    log.advance_monotonic_time(360 * SECOND);
    settled(&mut log);
    assert_eq!(storage.syncs(), 1);
    log.advance_monotonic_time(361 * SECOND);
    settled(&mut log);
    assert_eq!(storage.syncs(), 2);
}

#[test]
fn a_count_sync_restarts_the_interval() {
    let (mut log, storage) = trend_log(LogCommitCadence {
        records: 2,
        interval: 60 * SECOND,
    });
    log.advance_monotonic_time(Duration::ZERO);
    log.add_record(trend_record(1)).unwrap();
    log.advance_monotonic_time(50 * SECOND);
    log.add_record(trend_record(2)).unwrap();
    settled(&mut log);
    assert_eq!(storage.syncs(), 1);
    // The record after the sync starts a new interval at the pass that
    // sees it, at 56 s.
    log.advance_monotonic_time(55 * SECOND);
    log.add_record(trend_record(3)).unwrap();
    log.advance_monotonic_time(56 * SECOND);
    log.advance_monotonic_time(115 * SECOND);
    settled(&mut log);
    assert_eq!(storage.syncs(), 1);
    log.advance_monotonic_time(116 * SECOND);
    settled(&mut log);
    assert_eq!(storage.syncs(), 2);
    assert_eq!(durable(&storage), (3, 3));
}

#[cfg(feature = "durable-writes")]
#[test]
fn stop_synchronizes_once_more_and_waits_for_it() {
    let (mut log, storage) = trend_log(LogCommitCadence::default());
    log.add_record(trend_record(1)).unwrap();
    let wait = log
        .durable_writes()
        .expect("a durable log settles at stop")
        .settle_forgotten_writes()
        .expect("a wait for its sync");
    wait.block();
    assert_eq!(storage.syncs(), 1);
    assert_eq!(durable(&storage), (1, 1));
    // Nothing changed since: the next stop, or the drop, synchronizes
    // nothing.
    log.durable_writes()
        .unwrap()
        .settle_forgotten_writes()
        .unwrap()
        .block();
    drop(log);
    assert_eq!(storage.syncs(), 1);
}

#[test]
fn dropping_a_changed_log_synchronizes_it() {
    let storage = Counted::new();
    let mut log = EventLogObject::with_storage(1, "EL-1", 8, storage.clone()).unwrap();
    log.add_record(event_record(1)).unwrap();
    assert_eq!(log.commit_cadence(), Some(LogCommitCadence::default()));
    drop(log);
    assert_eq!(storage.syncs(), 1);
    let object = ObjectIdentifier::new(ObjectType::EVENT_LOG, 1).unwrap();
    let stored = storage.stored::<BACnetEventLogRecord>(object);
    assert_eq!(stored.records, vec![event_record(1)]);
    // The image is the first open's; the record is in the journal.
    assert_eq!(stored.generation, 1);
    assert_eq!(
        storage.after_power_loss::<BACnetEventLogRecord>(object),
        (1, 1)
    );
}

#[test]
fn a_log_without_storage_journals_nothing_and_refuses_a_cadence() {
    let mut trend = TrendLogObject::new(1, "TL-1", 4).unwrap();
    let mut event = EventLogObject::new(1, "EL-1", 4).unwrap();
    let mut multiple = TrendLogMultipleObject::new(1, "TLM-1", 4).unwrap();
    for log in [
        &mut trend as &mut dyn BACnetObject,
        &mut event,
        &mut multiple,
    ] {
        assert!(log.durable_writes().is_none());
        assert!(!log.timed().unwrap().advance_monotonic_time(1000 * SECOND));
    }
    assert_eq!(trend.commit_cadence(), None);
    // A setting with no effect is refused, not ignored.
    let cadence = LogCommitCadence::default();
    assert!(matches!(
        trend.set_commit_cadence(cadence),
        Err(Error::InvalidConfig(_))
    ));
    assert!(matches!(
        event.set_commit_cadence(cadence),
        Err(Error::InvalidConfig(_))
    ));
    assert!(matches!(
        multiple.set_commit_cadence(cadence),
        Err(Error::InvalidConfig(_))
    ));
    assert!(!trend.reopened());
}

#[test]
fn a_failed_append_is_answered_by_an_image_from_memory_at_the_next_hook() {
    let (mut log, storage) = trend_log(NEVER);
    log.add_record(trend_record(1)).unwrap();
    settled(&mut log);
    storage.fail_next();
    log.add_record(trend_record(2)).unwrap();
    settled(&mut log);
    assert_eq!((storage.appends(), storage.images()), (1, 1));
    // The log served the record; storage is behind until the image lands.
    log.add_record(trend_record(3)).unwrap();
    settled(&mut log);
    assert_eq!((storage.appends(), storage.images()), (1, 2));
    // An image is synchronized whole, and the journal is empty behind it.
    assert_eq!(durable(&storage), (3, 3));
    assert_eq!(log.storage_generation(), Some(4));
    // Appends go on from it.
    log.add_record(trend_record(4)).unwrap();
    settled(&mut log);
    assert_eq!((storage.appends(), storage.images()), (2, 2));
    assert_eq!(stored_total(&storage), 4);
}

#[test]
fn an_image_that_fails_is_tried_again_on_a_backoff_from_the_pass() {
    let (mut log, storage) = trend_log(NEVER);
    storage.fail_next();
    log.add_record(trend_record(1)).unwrap();
    settled(&mut log);
    // The image the next hook asks for fails too.
    storage.fail_next();
    log.add_record(trend_record(2)).unwrap();
    settled(&mut log);
    assert_eq!(storage.images(), 1);
    // A record does not try again, and neither does a pass before the
    // wait is over: one second from the pass that starts it.
    log.add_record(trend_record(3)).unwrap();
    log.advance_monotonic_time(100 * SECOND);
    log.advance_monotonic_time(100 * SECOND + SECOND / 2);
    settled(&mut log);
    assert_eq!(storage.images(), 1);
    // The try at one second fails as well; the wait doubles.
    storage.fail_next();
    log.advance_monotonic_time(101 * SECOND);
    settled(&mut log);
    assert_eq!(storage.images(), 1);
    log.advance_monotonic_time(102 * SECOND);
    log.advance_monotonic_time(103 * SECOND);
    settled(&mut log);
    assert_eq!(storage.images(), 1);
    log.advance_monotonic_time(104 * SECOND);
    settled(&mut log);
    assert_eq!(storage.images(), 2);
    assert_eq!(durable(&storage), (3, 3));
}

#[cfg(feature = "durable-writes")]
#[test]
fn stop_writes_the_image_a_failure_left_owing_with_no_new_change() {
    let (mut log, storage) = trend_log(LogCommitCadence {
        records: 1,
        interval: Duration::ZERO,
    });
    storage.fail_next();
    log.add_record(trend_record(1)).unwrap();
    settled(&mut log);
    assert_eq!((storage.syncs(), storage.images()), (0, 1));
    log.durable_writes()
        .unwrap()
        .settle_forgotten_writes()
        .unwrap()
        .block();
    assert_eq!(storage.images(), 2);
    assert_eq!(durable(&storage), (1, 1));
}
