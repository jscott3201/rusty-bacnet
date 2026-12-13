//! Damaged journal copies: their numbers, which are kept at the bound,
//! that keeping one never replaces another, and the order a damaged start
//! runs them in.

use bacnet_types::error::Error;

use super::engine::Engine;
use super::medium::{CopyKind, DamagedCopy, Medium};
use super::memory::MemoryMedium;
use super::tests::{
    CAP, Stored, blank, checkpoint, faulty_open, files_at, image, judge, limits, mark, open,
    read_all, transaction, write_image,
};
use super::*;

/// Keep `count` copies, the journal one transaction longer for each.
fn keep(storage: &dyn LogStorage, files: &MemoryLogFiles, next: &mut u64, count: usize) {
    for _ in 0..count {
        storage.append(&transaction(*next)).unwrap();
        *next += 1;
        storage.keep_damaged(CAP).unwrap();
        // Each copy is the journal as it stood.
        let (_, newest) = files.damaged().pop().unwrap();
        assert_eq!(Some(newest), files.journal());
    }
}

fn numbers(files: &MemoryLogFiles) -> Vec<u32> {
    files
        .damaged()
        .into_iter()
        .map(|(number, _)| number)
        .collect()
}

#[test]
fn copies_are_numbered_from_one_and_hold_the_journal_as_it_stood() {
    let files = files_at(3);
    let (storage, _) = open(&files);
    let mut next = 4;
    let first = files.journal().unwrap();
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(files.damaged(), [(1, first.clone())]);
    keep(&storage, &files, &mut next, 2);
    assert_eq!(numbers(&files), [1, 2, 3]);
    // The earlier copies are as they were kept.
    assert_eq!(files.damaged()[0], (1, first));
    // Keeping a copy leaves the journal alone.
    assert_eq!(judge(&open_again(storage, &files)).last, 5);
}

fn open_again(storage: impl LogStorage, files: &MemoryLogFiles) -> Stored {
    drop(storage);
    open(files).1
}

#[test]
fn the_first_copy_and_the_seven_most_recent_are_kept() {
    let files = files_at(2);
    let (storage, _) = open(&files);
    let mut next = 3;
    keep(&storage, &files, &mut next, MAX_DAMAGED_COPIES);
    assert_eq!(numbers(&files), [1, 2, 3, 4, 5, 6, 7, 8]);
    let first = files.damaged()[0].clone();
    // The ninth removes the oldest of the recent seven, never the first.
    keep(&storage, &files, &mut next, 1);
    assert_eq!(numbers(&files), [1, 3, 4, 5, 6, 7, 8, 9]);
    keep(&storage, &files, &mut next, 1);
    assert_eq!(numbers(&files), [1, 4, 5, 6, 7, 8, 9, 10]);
    keep(&storage, &files, &mut next, 5);
    assert_eq!(numbers(&files), [1, 9, 10, 11, 12, 13, 14, 15]);
    assert_eq!(files.damaged()[0], first);
    // A restart goes on from the highest number, not from the count.
    drop(storage);
    let (storage, _) = open(&files);
    keep(&storage, &files, &mut next, 1);
    assert_eq!(numbers(&files), [1, 10, 11, 12, 13, 14, 15, 16]);
}

#[test]
fn a_number_is_never_used_twice_even_after_its_copy_is_gone() {
    let files = MemoryLogFiles::holding(
        files_at(2).contents().parts,
        [(40, vec![1]), (41, vec![2])].into(),
    );
    let (storage, _) = open(&files);
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(numbers(&files), [40, 41, 42]);
    assert_eq!(files.damaged()[0], (40, vec![1]));
    assert_eq!(files.damaged()[1], (41, vec![2]));
}

#[test]
fn more_copies_than_the_bound_are_brought_back_under_it() {
    // A crash between keeping a copy and removing one leaves nine; so
    // does someone copying files in.
    let copies = (1..=11)
        .map(|number| (number, vec![number as u8]))
        .collect();
    let files = MemoryLogFiles::holding(files_at(2).contents().parts, copies);
    let (storage, _) = open(&files);
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(numbers(&files), [1, 6, 7, 8, 9, 10, 11, 12]);
}

#[test]
fn the_new_copy_is_in_place_before_an_old_one_is_removed() {
    let files = files_at(2);
    let (storage, faults) = faulty_open(&files);
    let mut next = 3;
    keep(&storage, &files, &mut next, MAX_DAMAGED_COPIES);
    let before = faults.trace().len();
    keep(&storage, &files, &mut next, 1);
    assert_eq!(
        faults.trace().split_off(before),
        [
            "append journal",
            "copy damaged",
            "place damaged",
            "sync damaged",
            "report: kept damaged copy 9",
            "remove damaged",
        ]
    );
    // Stopped between the two, there are nine: none was lost for the new
    // one.
    drop(storage);
    let (storage, faults) = faulty_open(&files);
    faults.crash_at(faults.steps() + 3);
    let _ = storage.keep_damaged(CAP);
    assert!(faults.crashed());
    assert_eq!(numbers(&files), [1, 3, 4, 5, 6, 7, 8, 9, 10]);
}

#[test]
fn a_copy_that_will_not_go_is_left_for_next_time_and_the_new_one_is_kept() {
    let files = files_at(2);
    let (storage, faults) = faulty_open(&files);
    let mut next = 3;
    keep(&storage, &files, &mut next, MAX_DAMAGED_COPIES);
    // The removal fails: the keep still succeeded, and says so.
    faults.fail_at(faults.steps() + 3);
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(numbers(&files), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert!(
        faults
            .trace()
            .contains(&"report: damaged copy 2 not removed".to_string())
    );
    // It was not a failed call, and the next keep clears both.
    storage.append(&transaction(next)).unwrap();
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(numbers(&files), [1, 4, 5, 6, 7, 8, 9, 10]);
}

#[test]
fn a_journal_with_no_octets_is_not_copied() {
    for journal in [None, Some(Vec::new())] {
        let files = files_at(2);
        files.set_journal(journal);
        let (storage, _) = open(&files);
        storage.keep_damaged(CAP).unwrap();
        assert_eq!(files.damaged(), []);
    }
}

#[test]
fn a_copy_holds_no_more_than_the_log_asks_whatever_the_journal_s_limit() {
    let files = files_at(2);
    let mut journal = files.journal().unwrap();
    journal.resize(CAP, 0xA5);
    files.set_journal(Some(journal.clone()));
    let storage = MemoryLogStorage::new(files.clone());
    storage.open(&blank(), limits()).unwrap();
    // The bound is the log's (its journal's hard cap): above the journal,
    // below it, nothing at all, and no bound of the log's own.
    storage.keep_damaged(CAP + 100).unwrap();
    storage.keep_damaged(60).unwrap();
    storage.keep_damaged(0).unwrap();
    storage.keep_damaged(usize::MAX).unwrap();
    assert_eq!(
        files.damaged(),
        [
            (1, journal.clone()),
            (2, journal[..60].to_vec()),
            (3, journal)
        ]
    );
}

#[test]
fn a_journal_longer_than_its_limit_is_not_copied_whatever_the_log_asks() {
    let files = files_at(2);
    let mut journal = files.journal().unwrap();
    journal.resize(CAP + 1, 0xA5);
    files.set_journal(Some(journal));
    let storage = MemoryLogStorage::new(files.clone());
    storage.open(&blank(), limits()).unwrap();
    // By its length alone: no octet of it is read, even for a short copy.
    for most in [60, CAP, usize::MAX] {
        assert!(matches!(
            storage.keep_damaged(most),
            Err(Error::LimitReached(_))
        ));
    }
    assert_eq!(files.damaged(), []);
    // Not a failed call: the journal is emptied behind an image as ever.
    checkpoint(&storage, 1, 2).unwrap();
    storage.append(&transaction(3)).unwrap();
    storage.sync().unwrap();
}

#[test]
fn an_open_reports_the_copies_kept() {
    let files = files_at(2);
    let (storage, _) = open(&files);
    storage.keep_damaged(CAP).unwrap();
    storage.keep_damaged(CAP).unwrap();
    drop(storage);
    let (_storage, faults) = faulty_open(&files);
    assert_eq!(
        faults.trace(),
        ["sync names", "report: 2 damaged copies kept"]
    );
}

#[test]
fn a_damaged_start_keeps_the_copy_before_its_image_and_its_empty() {
    // The journal is damaged in the middle: what verified is transaction
    // 2; 3 is broken and 4 follows it.
    let files = files_at(4);
    let mut journal = files.journal().unwrap();
    let broken = TRANSACTIONS_OFFSET + transaction(2).len() + 3;
    journal[broken] ^= 0x40;
    files.set_journal(Some(journal.clone()));
    let (storage, stored) = open(&files);
    let recovered = judge(&stored);
    assert_eq!(recovered.last, 2);
    assert!(recovered.damage().is_some());
    // The design's §6.5 step 5, in §14.6's order: the copy, the
    // recovered state as an image under a fresh number, then the empty.
    let fresh = recovered.replayed.highest_number + 1;
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(read_all(&storage), stored);
    write_image(&storage, 1, &image(fresh)).unwrap();
    assert_eq!(files.journal(), Some(journal.clone()));
    storage.empty_journal(&mark(fresh)).unwrap();
    assert_eq!(files.damaged(), [(1, journal)]);
    let recovered = judge(&open_again(storage, &files));
    assert_eq!((recovered.last, recovered.damage()), (fresh, None));
}

/// A medium whose listing of damaged copies is changed on the way out:
/// for what a directory can hold that memory cannot.
struct Listed(MemoryMedium, fn(Vec<DamagedCopy>) -> Vec<DamagedCopy>);

impl Medium for Listed {
    fn take_lock(&mut self) -> Result<WriterExclusion, Error> {
        self.0.take_lock()
    }
    fn release_lock(&mut self) {
        self.0.release_lock();
    }
    fn len(&mut self, part: LogPart) -> Result<Option<u64>, Error> {
        self.0.len(part)
    }
    fn read(&mut self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        self.0.read(part, offset, buffer)
    }
    fn create(&mut self, part: LogPart) -> Result<(), Error> {
        self.0.create(part)
    }
    fn write_at(&mut self, part: LogPart, offset: usize, octets: &[u8]) -> Result<(), Error> {
        self.0.write_at(part, offset, octets)
    }
    fn append(&mut self, part: LogPart, octets: &[u8]) -> Result<(), Error> {
        self.0.append(part, octets)
    }
    fn set_len(&mut self, part: LogPart, len: usize) -> Result<(), Error> {
        self.0.set_len(part, len)
    }
    fn sync(&mut self, part: LogPart) -> Result<(), Error> {
        self.0.sync(part)
    }
    fn sync_names(&mut self) -> Result<(), Error> {
        self.0.sync_names()
    }
    fn close(&mut self, part: LogPart) {
        self.0.close(part);
    }
    fn damaged(&mut self) -> Result<Vec<DamagedCopy>, Error> {
        Ok((self.1)(self.0.damaged()?))
    }
    fn keep_damaged(&mut self, number: u32, most: usize) -> Result<bool, Error> {
        self.0.keep_damaged(number, most)
    }
    fn remove_damaged(&mut self, copy: DamagedCopy) -> Result<(), Error> {
        // Only a copy, or what is left of one, is ever removed.
        assert_ne!(copy.kind, CopyKind::Other);
        self.0.remove_damaged(copy)
    }
}

/// An engine on `files` whose listing goes through `listed`, opened.
fn listing(
    files: &MemoryLogFiles,
    listed: fn(Vec<DamagedCopy>) -> Vec<DamagedCopy>,
) -> Engine<Listed> {
    let storage = Engine::new(Listed(MemoryMedium::new(files.clone()), listed));
    storage.open(&blank(), limits()).unwrap();
    storage
}

fn other(number: u32) -> DamagedCopy {
    DamagedCopy {
        number,
        kind: CopyKind::Other,
    }
}

#[test]
fn a_number_taken_since_the_listing_is_passed_over_not_replaced() {
    let files = MemoryLogFiles::holding(
        files_at(2).contents().parts,
        [(1, vec![1]), (2, vec![2]), (3, vec![3])].into(),
    );
    // The listing misses the newest copy, so 3 is tried first, and it is
    // taken.
    let storage = listing(&files, |mut copies| {
        copies.pop();
        copies
    });
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(numbers(&files), [1, 2, 3, 4]);
    assert_eq!(files.damaged()[2], (3, vec![3]));
    assert_eq!(files.damaged()[3].1, files.journal().unwrap());
    // And the storage is as usable as before.
    checkpoint(&storage, 1, 2).unwrap();
}

#[test]
fn what_is_not_a_copy_takes_no_part_in_the_numbering_or_the_bound() {
    let files = MemoryLogFiles::holding(
        files_at(2).contents().parts,
        [(1, vec![1]), (2, vec![2])].into(),
    );
    // A directory at 3 and 4, and a link under the highest number there
    // is: none of them is a copy.
    let storage = listing(&files, |mut copies| {
        copies.extend([other(3), other(4), other(u32::MAX)]);
        copies
    });
    // The next copy goes above the copies, past what is in the way, and
    // the highest number being taken by something else stops nothing.
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(numbers(&files), [1, 2, 5]);
    // The bound counts copies only, and only copies are removed (the
    // stub checks that).
    for _ in 0..7 {
        storage.keep_damaged(CAP).unwrap();
    }
    assert_eq!(numbers(&files), [1, 6, 7, 8, 9, 10, 11, 12]);
}

#[test]
fn a_copy_under_the_highest_number_ends_the_numbers_and_wedges_nothing() {
    let files = MemoryLogFiles::holding(files_at(2).contents().parts, [(u32::MAX, vec![9])].into());
    let (storage, faults) = faulty_open(&files);
    // Numbers do not wrap: that would give one out twice. The copy is
    // refused, and said to be.
    for _ in 0..2 {
        assert!(matches!(
            storage.keep_damaged(CAP),
            Err(Error::LimitReached(_))
        ));
    }
    assert_eq!(files.damaged(), [(u32::MAX, vec![9])]);
    assert!(
        faults
            .trace()
            .contains(&"report: damaged copy numbers spent".to_string())
    );
    // Nothing failed: what the log does without its copy is its choice,
    // and it can go on.
    storage.append(&transaction(3)).unwrap();
    storage.sync().unwrap();
    // With that copy moved away the numbers start over.
    drop(storage);
    let files = MemoryLogFiles::holding(files.contents().parts, [].into());
    let (storage, _) = open(&files);
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(numbers(&files), [1]);

    // One below the top: the last number is given out, once.
    let files = MemoryLogFiles::holding(files.contents().parts, [(u32::MAX - 1, vec![9])].into());
    let (storage, _) = open(&files);
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(numbers(&files), [u32::MAX - 1, u32::MAX]);
    assert!(matches!(
        storage.keep_damaged(CAP),
        Err(Error::LimitReached(_))
    ));
}

#[test]
fn what_a_copy_cut_short_left_is_no_copy_and_goes_before_the_next() {
    let files = files_at(3);
    let (storage, faults) = faulty_open(&files);
    // The copy's octets stop half way.
    faults.fail_at(faults.steps());
    assert!(storage.keep_damaged(CAP).is_err());
    assert_eq!(files.damaged(), []);
    assert_eq!(files.contents().partials.len(), 1);
    // The next keep removes the leftover and takes the number it had.
    let before = faults.steps();
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(
        faults.trace().split_off(before)[..2],
        ["remove damaged", "copy damaged"]
    );
    assert_eq!(files.damaged(), [(1, files.journal().unwrap())]);
    assert!(files.contents().partials.is_empty());

    // A leftover that will not go keeps its number: the copy takes the
    // next, and the leftover is still not a copy.
    faults.fail_at(faults.steps());
    assert!(storage.keep_damaged(CAP).is_err());
    faults.fail_at(faults.steps());
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(numbers(&files), [1, 3]);
    assert_eq!(files.contents().partials.keys().collect::<Vec<_>>(), [&2]);
    assert!(
        faults
            .trace()
            .contains(&"report: damaged copy 2 not removed".to_string())
    );
    // An empty journal still clears a leftover.
    drop(storage);
    files.set_journal(Some(Vec::new()));
    let (storage, _) = open(&files);
    storage.keep_damaged(CAP).unwrap();
    assert!(files.contents().partials.is_empty());
    assert_eq!(numbers(&files), [1, 3]);
}
