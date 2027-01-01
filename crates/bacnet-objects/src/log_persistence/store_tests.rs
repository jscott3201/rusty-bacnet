//! The rules a running durable log's store keeps (#2921): a checkpoint's
//! order and its strict replay, the journal's bound, the queue's bound,
//! numbers never used twice, the image written from memory, and what the
//! image decoder and the slots do with a shorter image after a longer one.

use std::sync::Arc;
use std::time::Duration;

use bacnet_types::constructed::BACnetLogRecord;
use bacnet_types::error::Error;

use super::codec;
use super::journal_tests::{big_record, live, oid, traced_log};
#[cfg(feature = "std")]
use super::store::DurableLog;
#[cfg(feature = "std")]
use super::store::MAX_QUEUED_TRANSACTIONS;
use super::store::MIN_CHECKPOINT_OCTETS;
use super::tests::{Counted, settled, trend_record};
use super::*;
use crate::snapshot::journal::{self, TRANSACTIONS_OFFSET};
use crate::trend::TrendLogObject;

/// Never by itself: neither trigger is on.
const NEVER: LogCommitCadence = LogCommitCadence {
    records: 0,
    interval: Duration::ZERO,
};

fn stored(storage: &Counted) -> LogSnapshot<BACnetLogRecord> {
    let mut stored = storage.stored::<BACnetLogRecord>(oid());
    stored.generation = 0;
    stored
}

fn journal_len(storage: &Counted) -> usize {
    storage.files.journal().map_or(0, |journal| journal.len())
}

/// Big records until the next image lands; returns the hour of the last.
fn through_a_checkpoint(log: &mut TrendLogObject, storage: &Counted, mut hour: u8) -> u8 {
    let images = storage.images();
    while storage.images() == images {
        hour += 1;
        log.add_record(big_record(hour)).unwrap();
        settled(log);
    }
    hour
}

/// A checkpoint is due once the journal holds as much as the image, and
/// never under 64 KiB. It writes the image into the slot the newest image
/// is not in and synchronizes it before it touches the journal, and the
/// journal is emptied before the next append.
#[test]
fn a_checkpoint_synchronizes_its_image_before_it_empties_the_journal() {
    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    let mut longest = 0;
    let mut hour = 0;
    let emptied = storage.empties();
    while storage.images() == 1 {
        longest = longest.max(journal_len(&storage));
        hour += 1;
        log.add_record(big_record(hour)).unwrap();
        settled(&mut log);
    }
    // Not before 64 KiB, and at the first pass that finds it there.
    assert!(longest < MIN_CHECKPOINT_OCTETS, "{longest}");
    assert!(longest + 7000 > MIN_CHECKPOINT_OCTETS, "{longest}");
    assert_eq!(journal_len(&storage), TRANSACTIONS_OFFSET);
    assert_eq!(storage.empties(), emptied + 1);
    // One image since the first, and no fault was armed: the image is
    // the checkpoint's, not one a failed step had the log write from
    // memory (that one would take a number of its own, checked below).
    assert_eq!(storage.images(), 2);

    let trace = storage.faults().trace();
    let last = |line: &str| {
        trace
            .iter()
            .rposition(|step| step == line)
            .unwrap_or_else(|| panic!("no step {line:?} in {trace:?}"))
    };
    // The first image went into slot 0, so this one is in slot 1.
    let image_synchronized = last("sync slot1");
    assert!(last("write slot1") < image_synchronized);
    let journal_emptied = last("truncate journal");
    assert!(image_synchronized < journal_emptied, "{trace:?}");
    // The mark is written, the journal cut and synchronized after the
    // image, and nothing is appended in between.
    let between = &trace[image_synchronized + 1..];
    assert_eq!(
        between,
        ["write journal", "truncate journal", "sync journal"],
        "{trace:?}"
    );

    // The image is the log, numbered as the last transaction folded in.
    assert_eq!(stored(&storage), live(&mut log));
    let image = storage.files.slot(1).unwrap();
    let generation = u64::from_be_bytes(image[14..22].try_into().unwrap());
    assert_eq!(log.storage_generation(), Some(generation));
    let numbers = storage.numbers();
    assert_eq!(numbers.last(), Some(&generation));
    assert_eq!(numbers[numbers.len() - 2], generation);

    // The next checkpoint goes back into slot 0.
    through_a_checkpoint(&mut log, &storage, hour);
    let image = storage.files.slot(0).unwrap();
    let next = u64::from_be_bytes(image[14..22].try_into().unwrap());
    assert!(next > generation);
    assert_eq!(stored(&storage), live(&mut log));
}

/// The journal never passes twice what a checkpoint is due at, however
/// the records arrive: here with no sync asked for, so nothing but the
/// bound itself makes the writer checkpoint.
#[test]
fn the_journal_never_passes_its_hard_cap() {
    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    log.set_commit_cadence(NEVER).unwrap();
    let mut longest = 0;
    for hour in 1..=80 {
        log.add_record(big_record(hour)).unwrap();
        longest = longest.max(journal_len(&storage));
    }
    settled(&mut log);
    assert!(longest <= 2 * MIN_CHECKPOINT_OCTETS, "{longest}");
    assert!(storage.images() > 3, "{} images", storage.images());
    assert_eq!(storage.syncs(), 0);
    assert_eq!(stored(&storage), live(&mut log));
}

/// The same with the writer behind its log, as a thread woken late or a
/// slow disk puts it: the log then hands over more between two of the
/// writer's passes than the journal may hold at once. That is no failure
/// of storage. The writer appends it a run at a time, with a checkpoint
/// before each run the journal has no room for, and everything handed
/// over is in storage once the writer is idle: no image from memory, no
/// number spent on a refused transaction, nothing left for a retry.
///
/// (Refused, such a batch made the log write itself from memory; a
/// second one before that image was seen to land left the log waiting
/// out its retry delay with its newest records not in storage.)
#[cfg(feature = "std")]
#[test]
fn a_writer_behind_its_log_splits_what_the_journal_cannot_hold_at_once() {
    for delay in [1, 3, 10] {
        let storage = Counted::new();
        let mut log = traced_log(&storage).unwrap();
        log.set_commit_cadence(NEVER).unwrap();
        let store = log.durable_parts().0.unwrap();
        store.wake_writer_late(Duration::from_millis(delay));
        let mut longest = 0;
        for hour in 1..=80 {
            log.add_record(big_record(hour)).unwrap();
            longest = longest.max(journal_len(&storage));
        }
        settled(&mut log);
        assert!(longest <= 2 * MIN_CHECKPOINT_OCTETS, "{longest}");
        assert_eq!(
            stored(&storage),
            live(&mut log),
            "the writer {delay} ms late"
        );
        // Every image was a checkpoint's: its number is the last
        // transaction's, where an image from memory takes a new one.
        let numbers = storage.numbers();
        assert!(
            numbers.windows(2).all(|pair| pair[0] <= pair[1]),
            "{numbers:?}"
        );
        let checkpoints = numbers.windows(2).filter(|pair| pair[0] == pair[1]);
        assert_eq!(
            checkpoints.count() as u64,
            storage.images() - 1,
            "the writer {delay} ms late: {numbers:?}"
        );
        // And no number was spent on a transaction that was refused.
        assert!(
            numbers.windows(2).all(|pair| pair[1] - pair[0] <= 1),
            "the writer {delay} ms late: {numbers:?}"
        );
    }
}

/// A checkpoint replays strictly from the slot the store knows valid: if
/// that slot no longer holds its image, no image is written from it. The
/// log writes itself from memory instead, and loses nothing.
#[test]
fn a_checkpoint_that_cannot_replay_strictly_writes_no_image_from_storage() {
    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    log.add_record(trend_record(1)).unwrap();
    settled(&mut log);
    // The first image, in slot 0, goes bad under the running log.
    let mut image = storage.files.slot(0).unwrap();
    let middle = image.len() / 2;
    image[middle] ^= 0xFF;
    storage.files.set_slot(0, Some(image));
    let mut hour = 1;
    while journal_len(&storage) + 7000 < MIN_CHECKPOINT_OCTETS {
        hour += 1;
        log.add_record(big_record(hour)).unwrap();
        settled(&mut log);
    }
    assert_eq!(storage.images(), 1);
    // This record makes the checkpoint due; it fails, and the log's next
    // hook writes the image from memory.
    log.add_record(big_record(hour + 1)).unwrap();
    settled(&mut log);
    assert_eq!(storage.images(), 1, "no image came from the bad slot");
    log.add_record(big_record(hour + 2)).unwrap();
    settled(&mut log);
    assert_eq!(storage.images(), 2);
    assert_eq!(stored(&storage), live(&mut log));
    // That image's number is above every number used before it.
    let numbers = storage.numbers();
    let (last, before) = numbers.split_last().unwrap();
    assert!(before.iter().all(|number| number < last), "{numbers:?}");
}

/// The same when the journal's octets were changed under the log: the
/// strict replay refuses a transaction that does not verify.
#[test]
fn a_checkpoint_refuses_a_journal_that_does_not_verify() {
    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    let mut hour = 0;
    while journal_len(&storage) + 7000 < MIN_CHECKPOINT_OCTETS {
        hour += 1;
        log.add_record(big_record(hour)).unwrap();
        settled(&mut log);
    }
    let mut journal = storage.files.journal().unwrap();
    journal[TRANSACTIONS_OFFSET + 40] ^= 1;
    storage.files.set_journal(Some(journal));
    log.add_record(big_record(hour + 1)).unwrap();
    settled(&mut log);
    assert_eq!(storage.images(), 1);
    log.add_record(big_record(hour + 2)).unwrap();
    settled(&mut log);
    assert_eq!(storage.images(), 2);
    assert_eq!(stored(&storage), live(&mut log));
}

/// The writer's queue holds 256 transactions; a log that hands over more
/// while its writer is held up has them replaced by one image of itself.
/// Without std the writer runs where the record lands, and nothing queues.
#[cfg(feature = "std")]
#[test]
fn a_queue_past_its_bound_is_replaced_by_one_image() {
    let storage = Counted::new();
    let mut log = TrendLogObject::with_storage(1, "TL-1", 1000, storage.clone()).unwrap();
    log.set_commit_cadence(NEVER).unwrap();
    let held = storage.hold_appends();
    // The writer takes the first record and is held in its append. Only
    // then does the queue fill: however late the writer first looks, it
    // has taken nothing of what follows.
    log.add_record(trend_record(0)).unwrap();
    storage.wait_for_a_held_append();
    let records = MAX_QUEUED_TRANSACTIONS + 1;
    for index in 0..records {
        log.add_record(trend_record((index % 24) as u8)).unwrap();
    }
    drop(held);
    settled(&mut log);
    // The writer found an image waiting after the append it was held
    // in, in place of the 257 transactions.
    assert_eq!(storage.images(), 2);
    assert_eq!(storage.appends(), 1);
    let stored = stored(&storage);
    assert_eq!(stored.total_record_count as usize, records + 1);
    assert_eq!(stored, live(&mut log));
}

/// No number is handed to storage twice, whatever happens between: a
/// restart, a failed append and the image that answers it, damage, a
/// checkpoint. A transaction's number is above every number before it;
/// an image's is above them too, except a checkpoint's, which is the
/// last transaction's.
#[test]
fn no_number_is_used_twice_across_restarts_failures_and_damage() {
    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    for hour in 1..=3 {
        log.add_record(trend_record(hour)).unwrap();
        settled(&mut log);
    }
    drop(log);

    // A restart, then an append that fails and the image after it.
    let mut log = traced_log(&storage).unwrap();
    log.add_record(trend_record(4)).unwrap();
    settled(&mut log);
    storage.fail_next();
    log.add_record(trend_record(5)).unwrap();
    settled(&mut log);
    log.add_record(trend_record(6)).unwrap();
    settled(&mut log);
    assert_eq!(storage.images(), 2);
    let hour = through_a_checkpoint(&mut log, &storage, 6);
    log.add_record(trend_record(hour + 1)).unwrap();
    settled(&mut log);
    log.add_record(trend_record(hour + 2)).unwrap();
    settled(&mut log);
    drop(log);

    // Damage, with a later transaction that verifies: the start's image
    // is numbered past it.
    let mut journal = storage.files.journal().unwrap();
    let first = journal::transactions_after(&journal, TRANSACTIONS_OFFSET)
        .next()
        .unwrap();
    let at = first.offset() + first.encoded_len() / 2;
    journal[at] ^= 4;
    storage.files.set_journal(Some(journal));
    let mut log = traced_log(&storage).unwrap();
    assert_eq!(storage.files.damaged().len(), 1);
    log.add_record(trend_record(1)).unwrap();
    settled(&mut log);
    drop(log);

    let numbers = storage.numbers();
    assert!(numbers.len() > 20, "{numbers:?}");
    let mut repeats = 0;
    for pair in numbers.windows(2) {
        assert!(pair[0] <= pair[1], "{numbers:?}");
        repeats += usize::from(pair[0] == pair[1]);
    }
    assert_eq!(repeats, 1, "only the checkpoint's image: {numbers:?}");
}

/// Records put back with `restore_log_buffer` say nothing a transaction
/// could carry, so the log writes itself as an image; a shorter image
/// written into a slot that held a longer one leaves none of the longer
/// one's octets behind it.
#[test]
fn a_restored_buffer_is_written_as_an_image_and_a_shorter_image_ends_its_slot() {
    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    // Two checkpoints: both slots hold an image of big records.
    let hour = through_a_checkpoint(&mut log, &storage, 0);
    through_a_checkpoint(&mut log, &storage, hour);
    assert_eq!(storage.images(), 3);
    let long = storage.files.slot(1).unwrap().len();
    assert!(long > 4 * 6000, "{long}");

    log.restore_log_buffer(7, [trend_record(1), trend_record(2)])
        .unwrap();
    settled(&mut log);
    assert_eq!(storage.images(), 4);
    assert_eq!(journal_len(&storage), TRANSACTIONS_OFFSET);
    let short = storage.files.slot(1).unwrap();
    assert!(short.len() < 1000, "{}", short.len());
    let held = stored(&storage);
    assert_eq!(held, live(&mut log));
    assert_eq!(held.records, vec![trend_record(1), trend_record(2)]);
    assert_eq!(held.total_record_count, 7);
}

/// What the image decoder does with a whole image followed by octets of
/// an older, longer one: the declared length no longer matches the
/// slot's, and it is refused as damage. A slot is therefore cut to its
/// image's length when the image is finished (the test above).
#[test]
fn an_image_followed_by_old_octets_is_damage_to_the_decoder() {
    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    log.add_record(trend_record(1)).unwrap();
    let image = codec::encode(&{
        let mut snapshot = live(&mut log);
        snapshot.generation = 9;
        snapshot
    })
    .unwrap();
    assert!(codec::decode::<BACnetLogRecord>(&image, oid()).is_ok());
    for tail in [&[0u8][..], &[0xFF; 40], &image[..30], &image] {
        let mut longer = image.clone();
        longer.extend_from_slice(tail);
        let error = codec::decode::<BACnetLogRecord>(&longer, oid()).unwrap_err();
        assert!(error.is_damage(), "{error:?}");
    }
}

/// A Buffer_Size whose full buffer could outgrow a slot is refused when
/// the log is built, before its storage is opened: a log's image can
/// never reach the slot's limit from records the stack makes.
#[test]
fn a_buffer_size_no_slot_could_hold_is_refused_before_storage_is_opened() {
    let most = codec::max_buffer_size::<BACnetLogRecord>();
    let storage = Counted::new();
    let refused = TrendLogObject::with_storage(1, "TL-1", most + 1, storage.clone());
    assert!(
        matches!(refused, Err(Error::Range(_))),
        "{:?}",
        refused.err()
    );
    assert_eq!(storage.files.journal(), None);
    assert!(!storage.files.is_locked());
    let storage: Arc<Counted> = Counted::new();
    TrendLogObject::with_storage(1, "TL-1", most, storage).unwrap();
}

/// §6.8 row 8: a staged write's transaction is synchronized before its
/// request is answered, so a power loss then reads the written setting,
/// served or not; once the request lets go of it unmade, storage is put
/// back and synchronized.
#[cfg(feature = "durable-writes")]
#[test]
fn a_staged_write_is_what_a_power_loss_reads_until_it_is_put_back() {
    use crate::durable::{DurableWrites, PendingWrite, StageStep};
    use crate::traits::BACnetObject;
    use bacnet_types::enums::PropertyIdentifier as P;
    use bacnet_types::primitives::PropertyValue;

    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    let classes = |storage: &Counted| -> Vec<Option<u32>> {
        storage
            .faults()
            .crash_states()
            .iter()
            .map(|state| {
                super::tests::served_from::<BACnetLogRecord>(&state.files, oid())
                    .reporting
                    .notification_class
            })
            .collect()
    };
    let write = PendingWrite {
        property: P::NOTIFICATION_CLASS,
        array_index: None,
        value: PropertyValue::Unsigned(9),
    };
    let StageStep::Staged(wait) = log.stage_writes(&[write]) else {
        panic!("expected a staged write");
    };
    wait.block();
    assert!(classes(&storage).iter().all(|class| *class == Some(9)));
    assert_eq!(
        log.read_property(P::NOTIFICATION_CLASS, None).unwrap(),
        PropertyValue::Unsigned(0)
    );
    log.release_staged_write(&wait);
    settled(&mut log);
    assert!(classes(&storage).iter().all(Option::is_none));
}
