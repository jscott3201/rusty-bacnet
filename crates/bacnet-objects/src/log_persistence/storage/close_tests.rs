//! Closing a storage (#2921): the lock goes whoever else still holds the
//! storage, every later call is refused, and a new storage opens the same
//! files.

use super::tests::{
    blank, checkpoint, faulty_open, image, is_refusal, judge, limits, mark, open, read_all,
    read_part, transaction,
};
use super::*;

/// The octets of the three parts.
fn parts(files: &MemoryLogFiles) -> [Option<Vec<u8>>; 3] {
    [files.journal(), files.slot(0), files.slot(1)]
}

/// Every call but `close`, each refused by a closed storage as `text`.
fn refuses_every_call(storage: &dyn LogStorage, text: &str) {
    assert!(is_refusal(storage.open(&blank(), limits()), text), "open");
    assert!(
        is_refusal(read_part(storage, LogPart::Journal), text),
        "read"
    );
    assert!(is_refusal(storage.append(&transaction(9)), text), "append");
    assert!(is_refusal(storage.sync(), text), "sync");
    assert!(
        is_refusal(storage.cut_journal(TRANSACTIONS_OFFSET), text),
        "cut"
    );
    assert!(is_refusal(storage.begin_image(1), text), "begin image");
    assert!(is_refusal(storage.write_image(&image(9)), text), "image");
    assert!(is_refusal(storage.finish_image(), text), "finish image");
    assert!(is_refusal(storage.abandon_image(), text), "abandon image");
    assert!(is_refusal(storage.empty_journal(&mark(9)), text), "empty");
    assert!(is_refusal(storage.keep_damaged(8), text), "keep damaged");
}

#[test]
fn a_closed_storage_holds_no_lock_and_takes_no_call() {
    let files = MemoryLogFiles::new();
    let (first, _) = open(&files);
    checkpoint(&first, 0, 1).unwrap();
    first.append(&transaction(2)).unwrap();
    first.sync().unwrap();
    // A second handle on the storage, as a caller that built it keeps.
    let first = std::sync::Arc::new(first);
    let kept: std::sync::Arc<dyn LogStorage> = first.clone();
    assert!(files.is_locked());

    first.close();
    assert!(!files.is_locked(), "the lock went with both handles alive");
    let stored = parts(&files);
    refuses_every_call(&*kept, "was closed");
    assert_eq!(parts(&files), stored, "a refused call changes nothing");

    // Closing again does nothing, and a new storage takes the files as
    // the closed one left them.
    let (second, found) = open(&files);
    first.close();
    kept.close();
    assert!(
        files.is_locked(),
        "a second close leaves the new opener's lock"
    );
    assert_eq!(judge(&found).last, 2);
    second.append(&transaction(3)).unwrap();
    second.sync().unwrap();
    drop(first);
    drop(kept);
    assert!(files.is_locked(), "and so does dropping the closed storage");
    drop(second);
    assert!(!files.is_locked());
}

#[test]
fn a_storage_closed_before_it_was_opened_is_never_opened() {
    let files = MemoryLogFiles::new();
    let storage = MemoryLogStorage::new(files.clone());
    storage.close();
    refuses_every_call(&storage, "was closed");
    assert!(!files.is_locked());
    assert_eq!(parts(&files), [None, None, None]);
}

#[test]
fn closing_empties_an_image_in_progress_and_leaves_a_failed_storage_as_it_is() {
    // An image begun and not finished: its slot is emptied, so a start
    // finds no part of an image to pass over, and the journal and the
    // other slot are whole.
    let files = MemoryLogFiles::new();
    let (storage, _) = open(&files);
    checkpoint(&storage, 0, 1).unwrap();
    storage.append(&transaction(2)).unwrap();
    storage.sync().unwrap();
    let before = parts(&files);
    storage.begin_image(1).unwrap();
    storage.write_image(&image(2)[..8]).unwrap();
    assert_eq!(files.slot(1).map(|slot| slot.len()), Some(8));
    storage.close();
    assert!(!files.is_locked());
    assert_eq!(files.slot(1).unwrap_or_default(), Vec::<u8>::new());
    assert_eq!(parts(&files)[..2], before[..2]);
    let (again, found) = open(&files);
    assert_eq!(judge(&found).last, 2);
    drop(again);

    // A storage that failed: closed all the same.
    let (storage, faults) = faulty_open(&files);
    faults.fail_at(faults.steps());
    assert!(storage.append(&transaction(3)).is_err());
    storage.close();
    assert!(!files.is_locked());
    refuses_every_call(&storage, "was closed");
    assert_eq!(judge(&read_all(&open(&files).0)).last, 2);
}

/// The file backend: the operating system's lock goes at the close, with
/// the storage still alive, and the files are closed, so a new storage
/// opens them (on Windows a file still open would refuse some of that).
#[cfg(feature = "std")]
#[test]
fn a_closed_file_storage_lets_another_open_the_same_files() {
    use super::file_tests::{Scratch, open as open_files, unopened};

    let scratch = Scratch::new("close");
    let (first, _) = open_files(&scratch.base());
    checkpoint(&first, 0, 1).unwrap();
    first.append(&transaction(2)).unwrap();
    first.sync().unwrap();
    let second = unopened(&scratch.base());
    assert!(second.open(&blank(), limits()).is_err(), "still held");

    first.close();
    refuses_every_call(&first, "was closed");
    // The refused opener is spent; a new one gets in while `first` lives.
    let (third, found) = open_files(&scratch.base());
    assert_eq!(judge(&found).last, 2);
    third.append(&transaction(3)).unwrap();
    third.sync().unwrap();
    first.close();
    drop(first);
    let fourth = unopened(&scratch.base());
    assert!(
        fourth.open(&blank(), limits()).is_err(),
        "the third holds it"
    );
    drop(third);
    let (_, found) = open_files(&scratch.base());
    assert_eq!(judge(&found).last, 3);
}
