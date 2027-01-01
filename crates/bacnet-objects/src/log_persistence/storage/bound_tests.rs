//! Bounds: the limits a log sets, reading in parts into the caller's
//! buffer, and what a part longer than its limit comes to.

use bacnet_types::error::Error;

use super::tests::{
    CAP, blank, files_at, image, judge, limits, mark, open, open_again, read_all, read_part,
    transaction, write_image,
};
use super::*;

#[test]
fn limits_are_bounded_on_both_sides() {
    assert!(LogLimits::new(1, TRANSACTIONS_OFFSET).is_ok());
    assert!(LogLimits::new(MAX_PART_LEN, MAX_PART_LEN).is_ok());
    for (slot, journal) in [
        (0, CAP),
        (CAP, TRANSACTIONS_OFFSET - 1),
        (MAX_PART_LEN + 1, CAP),
        (CAP, MAX_PART_LEN + 1),
        // No value stands for "anything".
        (usize::MAX, CAP),
        (CAP, usize::MAX),
    ] {
        assert!(
            matches!(LogLimits::new(slot, journal), Err(Error::InvalidConfig(_))),
            "{slot} {journal}"
        );
    }
    let limits = LogLimits::new(10, 100).unwrap();
    assert_eq!((limits.slot(), limits.journal()), (10, 100));
    assert_eq!(limits.of(LogPart::Slot1), 10);
    assert_eq!(limits.of(LogPart::Journal), 100);
}

#[test]
fn a_read_fills_the_buffer_from_an_offset_and_stops_at_the_end() {
    let files = files_at(4);
    let whole = files.journal().unwrap();
    let (storage, _) = open(&files);
    let mut buffer = [0xEE; 10];
    assert_eq!(storage.read(LogPart::Journal, 0, &mut buffer).unwrap(), 10);
    assert_eq!(buffer[..], whole[..10]);
    assert_eq!(storage.read(LogPart::Journal, 7, &mut buffer).unwrap(), 10);
    assert_eq!(buffer[..], whole[7..17]);
    // At the end: what is left, and the rest of the buffer untouched.
    let mut buffer = [0xEE; 10];
    let read = storage
        .read(LogPart::Journal, whole.len() - 4, &mut buffer)
        .unwrap();
    assert_eq!(read, 4);
    assert_eq!(buffer[..4], whole[whole.len() - 4..]);
    assert_eq!(buffer[4..], [0xEE; 6]);
    // Past it, an empty buffer, and a slot that holds nothing: none.
    for offset in [whole.len(), whole.len() + 1, usize::MAX] {
        assert_eq!(
            storage.read(LogPart::Journal, offset, &mut buffer).unwrap(),
            0
        );
    }
    assert_eq!(storage.read(LogPart::Journal, 0, &mut []).unwrap(), 0);
    assert_eq!(storage.read(LogPart::Slot1, 0, &mut buffer).unwrap(), 0);
    assert_eq!(read_part(&storage, LogPart::Slot0).unwrap(), image(1));
    // An append no sync has covered is read back too.
    storage.append(&transaction(5)).unwrap();
    assert_eq!(judge(&read_all(&storage)).last, 5);
}

#[test]
fn a_part_longer_than_its_limit_is_reported_by_length_and_never_read() {
    let files = files_at(2);
    files.set_slot(1, Some(vec![7; CAP + 500]));
    let mut journal = files.journal().unwrap();
    journal.resize(CAP + 300, 0);
    files.set_journal(Some(journal));
    let storage = MemoryLogStorage::new(files.clone());
    let found = storage.open(&blank(), limits()).unwrap();
    assert_eq!(found.lengths.slots[1], (CAP + 500) as u64);
    assert_eq!(found.lengths.journal, (CAP + 300) as u64);
    for part in [LogPart::Slot1, LogPart::Journal] {
        for offset in [0, CAP] {
            assert!(matches!(
                storage.read(part, offset, &mut [0; 16]),
                Err(Error::LimitReached(_))
            ));
        }
    }
    // The other slot reads, and such a journal takes nothing more until
    // it is emptied; neither refusal is a failed call.
    assert_eq!(read_part(&storage, LogPart::Slot0).unwrap(), image(1));
    assert!(matches!(
        storage.append(&transaction(3)),
        Err(Error::LimitReached(_))
    ));
    // The start it leads to: an image over the long slot, no copy of a
    // journal that long, and the empty.
    write_image(&storage, 1, &image(2)).unwrap();
    assert!(matches!(
        storage.keep_damaged(100),
        Err(Error::LimitReached(_))
    ));
    assert_eq!(files.damaged(), []);
    storage.empty_journal(&mark(2)).unwrap();
    storage.append(&transaction(3)).unwrap();
    storage.sync().unwrap();
    assert_eq!(judge(&open_again(storage, &files)).last, 3);
}

#[test]
fn the_journal_and_an_image_stay_within_their_limits() {
    let files = files_at(1);
    let storage = MemoryLogStorage::new(files.clone());
    storage
        .open(&blank(), LogLimits::new(100, 200).unwrap())
        .unwrap();
    let room = 200 - TRANSACTIONS_OFFSET;
    storage.append(&vec![0xFF; room]).unwrap();
    assert!(matches!(
        storage.append(&[0xFF]),
        Err(Error::LimitReached(_))
    ));
    assert_eq!(files.journal().unwrap().len(), 200);

    storage.begin_image(1).unwrap();
    storage.write_image(&[1; 60]).unwrap();
    // The part that would pass the limit is refused whole, and the image
    // with it: what there was of it is no image.
    assert!(matches!(
        storage.write_image(&[2; 41]),
        Err(Error::LimitReached(_))
    ));
    assert_eq!(files.slot(1), Some(Vec::new()));
    storage.begin_image(1).unwrap();
    storage.write_image(&[1; 60]).unwrap();
    storage.write_image(&[2; 40]).unwrap();
    storage.finish_image().unwrap();
    assert_eq!(files.slot(1).unwrap().len(), 100);
    // None of the refusals was a failed call.
    storage.sync().unwrap();
}
