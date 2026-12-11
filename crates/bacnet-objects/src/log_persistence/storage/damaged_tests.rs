//! Damaged journal copies: their numbers, which are kept at the bound,
//! that keeping one never replaces another, and the order a damaged start
//! runs them in.

use bacnet_types::error::Error;

use super::engine::{DamagedCopy, Engine, Medium, Part};
use super::memory::MemoryMedium;
use super::tests::{CAP, blank, checkpoint, files_at, image, judge, mark, open, transaction};
use super::*;

/// Keep `count` copies, the journal one transaction longer for each.
fn keep(storage: &dyn LogStorage, files: &MemoryLogFiles, next: &mut u64, count: usize) {
    for _ in 0..count {
        storage.append(&transaction(*next)).unwrap();
        *next += 1;
        storage.keep_damaged().unwrap();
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
    storage.keep_damaged().unwrap();
    assert_eq!(files.damaged(), [(1, first.clone())]);
    keep(&storage, &files, &mut next, 2);
    assert_eq!(numbers(&files), [1, 2, 3]);
    // The earlier copies are as they were kept.
    assert_eq!(files.damaged()[0], (1, first));
    // Keeping a copy leaves the journal alone.
    assert_eq!(judge(&open_again(storage, &files)).last, 5);
}

fn open_again(storage: impl LogStorage, files: &MemoryLogFiles) -> StoredLog {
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
    storage.keep_damaged().unwrap();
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
    storage.keep_damaged().unwrap();
    assert_eq!(numbers(&files), [1, 6, 7, 8, 9, 10, 11, 12]);
}

#[test]
fn the_new_copy_is_in_place_before_an_old_one_is_removed() {
    let files = files_at(2);
    let faults = Faults::new(&files);
    let storage = FaultyLogStorage::new(&faults);
    storage.load(&blank(), CAP).unwrap();
    let mut next = 3;
    keep(&storage, &files, &mut next, MAX_DAMAGED_COPIES);
    let before = faults.trace().len();
    keep(&storage, &files, &mut next, 1);
    assert_eq!(
        faults.trace().split_off(before),
        [
            "append journal",
            "keep damaged",
            "report: kept damaged copy 9",
            "remove damaged",
        ]
    );
    // Stopped between the two, there are nine: none was lost for the new
    // one.
    drop(storage);
    let faults = Faults::new(&files);
    let storage = FaultyLogStorage::new(&faults);
    storage.load(&blank(), CAP).unwrap();
    faults.crash_at(faults.steps() + 1);
    let _ = storage.keep_damaged();
    assert!(faults.crashed());
    assert_eq!(numbers(&files), [1, 3, 4, 5, 6, 7, 8, 9, 10]);
}

#[test]
fn a_copy_that_will_not_go_is_left_for_next_time_and_the_new_one_is_kept() {
    let files = files_at(2);
    let faults = Faults::new(&files);
    let storage = FaultyLogStorage::new(&faults);
    storage.load(&blank(), CAP).unwrap();
    let mut next = 3;
    keep(&storage, &files, &mut next, MAX_DAMAGED_COPIES);
    // The removal fails: the keep still succeeded, and says so.
    faults.fail_at(faults.steps() + 1);
    storage.keep_damaged().unwrap();
    assert_eq!(numbers(&files), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert!(
        faults
            .trace()
            .contains(&"report: damaged copy 2 not removed".to_string())
    );
    // It was not a failed call, and the next keep clears both.
    storage.append(&transaction(next)).unwrap();
    storage.keep_damaged().unwrap();
    assert_eq!(numbers(&files), [1, 4, 5, 6, 7, 8, 9, 10]);
}

#[test]
fn a_journal_with_no_octets_is_not_copied() {
    for journal in [None, Some(Vec::new())] {
        let files = files_at(2);
        files.set_journal(journal);
        let (storage, _) = open(&files);
        storage.keep_damaged().unwrap();
        assert_eq!(files.damaged(), []);
    }
}

#[test]
fn a_copy_holds_no_more_than_a_load_reads() {
    let files = files_at(2);
    let mut journal = files.journal().unwrap();
    journal.resize(CAP + 900, 0xA5);
    files.set_journal(Some(journal.clone()));
    let (storage, _) = open(&files);
    storage.keep_damaged().unwrap();
    assert_eq!(files.damaged(), [(1, journal[..CAP].to_vec())]);
}

#[test]
fn an_open_reports_the_copies_kept() {
    let files = files_at(2);
    let (storage, _) = open(&files);
    storage.keep_damaged().unwrap();
    storage.keep_damaged().unwrap();
    drop(storage);
    let faults = Faults::new(&files);
    let storage = FaultyLogStorage::new(&faults);
    storage.load(&blank(), CAP).unwrap();
    assert_eq!(
        faults.trace(),
        ["sync names", "report: 2 damaged copies kept"]
    );
    // Once per open, not per load.
    storage.load(&blank(), CAP).unwrap();
    assert_eq!(faults.trace().len(), 2);
}

#[test]
fn a_damaged_start_keeps_the_copy_between_its_image_and_its_empty() {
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
    // The order of the design's §6.5 step 5: the recovered state as an
    // image under a fresh number, the copy, then the empty.
    let fresh = recovered.replayed.highest_number + 1;
    storage.write_image(1, &image(fresh)).unwrap();
    storage.keep_damaged().unwrap();
    assert_eq!(files.journal(), Some(journal.clone()));
    storage.empty_journal(&mark(fresh)).unwrap();
    assert_eq!(files.damaged(), [(1, journal)]);
    let recovered = judge(&open_again(storage, &files));
    assert_eq!((recovered.last, recovered.damage()), (fresh, None));
}

/// A medium whose listing misses its newest copy, as when another copy
/// takes a number between a listing and the keep.
struct Stale(MemoryMedium);

impl Medium for Stale {
    fn take_lock(&mut self) -> Result<(), Error> {
        self.0.take_lock()
    }
    fn release_lock(&mut self) {
        self.0.release_lock();
    }
    fn read(&mut self, part: Part, max: usize) -> Result<Option<Vec<u8>>, Error> {
        self.0.read(part, max)
    }
    fn create(&mut self, part: Part) -> Result<(), Error> {
        self.0.create(part)
    }
    fn write_at(&mut self, part: Part, offset: usize, octets: &[u8]) -> Result<(), Error> {
        self.0.write_at(part, offset, octets)
    }
    fn append(&mut self, part: Part, octets: &[u8]) -> Result<(), Error> {
        self.0.append(part, octets)
    }
    fn set_len(&mut self, part: Part, len: usize) -> Result<(), Error> {
        self.0.set_len(part, len)
    }
    fn sync(&mut self, part: Part) -> Result<(), Error> {
        self.0.sync(part)
    }
    fn sync_names(&mut self) -> Result<(), Error> {
        self.0.sync_names()
    }
    fn close(&mut self, part: Part) {
        self.0.close(part);
    }
    fn damaged(&mut self) -> Result<Vec<DamagedCopy>, Error> {
        let mut copies = self.0.damaged()?;
        copies.pop();
        Ok(copies)
    }
    fn keep_damaged(&mut self, number: u32, octets: &[u8]) -> Result<bool, Error> {
        self.0.keep_damaged(number, octets)
    }
    fn remove_damaged(&mut self, number: u32) -> Result<(), Error> {
        self.0.remove_damaged(number)
    }
}

#[test]
fn a_number_taken_since_the_listing_is_passed_over_not_replaced() {
    let files = MemoryLogFiles::holding(
        files_at(2).contents().parts,
        [(1, vec![1]), (2, vec![2]), (3, vec![3])].into(),
    );
    let storage = Engine::new(Stale(MemoryMedium::new(files.clone())));
    storage.load(&blank(), CAP).unwrap();
    // The listing ends at 2, so 3 is tried first, and it is taken.
    storage.keep_damaged().unwrap();
    assert_eq!(numbers(&files), [1, 2, 3, 4]);
    assert_eq!(files.damaged()[2], (3, vec![3]));
    assert_eq!(files.damaged()[3].1, files.journal().unwrap());
    // And the storage is as usable as before.
    checkpoint(&storage, 1, 2).unwrap();
}

#[test]
fn copy_numbers_that_have_run_out_fail_the_keep_and_replace_nothing() {
    let files = MemoryLogFiles::holding(files_at(2).contents().parts, [(u32::MAX, vec![9])].into());
    let (storage, _) = open(&files);
    assert!(matches!(
        storage.keep_damaged(),
        Err(Error::LimitReached(_))
    ));
    assert_eq!(files.damaged(), [(u32::MAX, vec![9])]);
}
