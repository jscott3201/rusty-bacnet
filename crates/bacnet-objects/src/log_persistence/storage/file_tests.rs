//! The file backend on real files: which names exist after the first
//! open, that images and the emptied journal are written where they are,
//! what an error says, and the damaged copies' names.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use bacnet_types::error::Error;

use super::tests::{CAP, blank, checkpoint, image, judge, mark, transaction};
use super::*;
use crate::snapshot::journal::{self, DamageCause};

/// A directory of the test's own, removed when the test ends.
pub(super) struct Scratch(PathBuf);

impl Scratch {
    pub(super) fn new(label: &str) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let directory = std::env::temp_dir().join(format!(
            "rb-log-storage-{label}-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        Self(directory)
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    /// The base path of the test's log.
    pub(super) fn base(&self) -> PathBuf {
        self.0.join("trend-7")
    }

    /// The names in the directory.
    fn names(&self) -> BTreeSet<String> {
        names_in(&self.0)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn names_in(directory: &Path) -> BTreeSet<String> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// A storage beside `base`, loaded, and what it found.
pub(super) fn open(base: &Path) -> (FileLogStorage, StoredLog) {
    let storage = FileLogStorage::new(base).unwrap();
    let stored = storage.load(&blank(), CAP).unwrap();
    (storage, stored)
}

/// A log opened for the first time beside `base` and taken to
/// transaction `last`, then closed.
fn log_at(base: &Path, last: u64) {
    let (storage, _) = open(base);
    checkpoint(&storage, 0, 1).unwrap();
    for number in 2..=last {
        storage.append(&transaction(number)).unwrap();
    }
    storage.sync().unwrap();
}

const FOUR: [&str; 4] = [
    "trend-7.journal",
    "trend-7.lock",
    "trend-7.slot0",
    "trend-7.slot1",
];

fn text(error: &Error) -> String {
    error.to_string()
}

#[test]
fn an_empty_base_path_is_refused() {
    assert!(matches!(
        FileLogStorage::new(""),
        Err(Error::InvalidConfig(_))
    ));
}

#[test]
fn the_paths_are_the_base_path_with_four_endings() {
    let storage = FileLogStorage::new("logs/trend-7").unwrap();
    let paths = storage.paths();
    assert_eq!(
        paths.slots,
        [
            PathBuf::from("logs/trend-7.slot0"),
            PathBuf::from("logs/trend-7.slot1")
        ]
    );
    assert_eq!(paths.journal, PathBuf::from("logs/trend-7.journal"));
    assert_eq!(paths.lock, PathBuf::from("logs/trend-7.lock"));
    // Nothing is touched before the first load.
    assert!(!Path::new("logs").exists());
}

#[test]
fn every_name_exists_once_the_first_load_returns() {
    let scratch = Scratch::new("names");
    let (storage, stored) = open(&scratch.base());
    assert_eq!(stored, StoredLog::default());
    assert_eq!(scratch.names(), names(&FOUR));
    let paths = storage.paths();
    assert_eq!(fs::read(&paths.slots[0]).unwrap(), b"");
    assert_eq!(fs::read(&paths.slots[1]).unwrap(), b"");
    assert_eq!(fs::read(&paths.journal).unwrap(), blank());
    assert_eq!(fs::read(&paths.lock).unwrap(), b"");

    // And nothing a log does afterwards adds or removes one.
    checkpoint(&storage, 0, 1).unwrap();
    storage.append(&transaction(2)).unwrap();
    storage.sync().unwrap();
    storage.append(&transaction(3)).unwrap();
    storage.append(&transaction(4)[..7]).unwrap();
    let whole = TRANSACTIONS_OFFSET + transaction(2).len() + transaction(3).len();
    storage.cut_journal(whole).unwrap();
    checkpoint(&storage, 1, 3).unwrap();
    storage.append(&transaction(4)).unwrap();
    storage.sync().unwrap();
    assert_eq!(scratch.names(), names(&FOUR));
    drop(storage);
    assert_eq!(scratch.names(), names(&FOUR));
}

#[test]
fn a_missing_directory_is_made() {
    let scratch = Scratch::new("directory");
    let base = scratch.path().join("site").join("logs").join("trend-7");
    let (storage, _) = open(&base);
    checkpoint(&storage, 0, 1).unwrap();
    assert_eq!(names_in(base.parent().unwrap()), names(&FOUR));
}

#[test]
fn what_was_stored_is_what_the_next_open_loads() {
    let scratch = Scratch::new("reopen");
    log_at(&scratch.base(), 4);
    let (storage, stored) = open(&scratch.base());
    assert_eq!(stored.slots, [Some(image(1)), None]);
    let mut journal = blank().to_vec();
    journal[journal::MARK_OFFSET..].copy_from_slice(&mark(1));
    for number in 2..=4 {
        journal.extend_from_slice(&transaction(number));
    }
    assert_eq!(stored.journal, Some(journal));
    assert_eq!(judge(&stored).last, 4);

    // A second load, as a checkpoint's, reads what was appended since,
    // synchronized or not.
    storage.append(&transaction(5)).unwrap();
    assert_eq!(judge(&storage.load(&blank(), CAP).unwrap()).last, 5);
    checkpoint(&storage, 1, 5).unwrap();
    storage.append(&transaction(6)).unwrap();
    storage.sync().unwrap();
    drop(storage);
    let (_, stored) = open(&scratch.base());
    assert_eq!(stored.slots, [Some(image(1)), Some(image(5))]);
    let recovered = judge(&stored);
    assert_eq!((recovered.last, recovered.image_slot), (6, Some(1)));
    assert_eq!(recovered.damage(), None);
}

/// The file's identity, where the platform's std gives one.
fn identity(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let metadata = fs::metadata(path).unwrap();
        Some((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn read_from_start(file: &mut File) -> Vec<u8> {
    let mut octets = Vec::new();
    file.seek(SeekFrom::Start(0)).unwrap();
    file.read_to_end(&mut octets).unwrap();
    octets
}

#[test]
fn the_journal_is_emptied_where_it_is_with_another_handle_open() {
    let scratch = Scratch::new("empty");
    log_at(&scratch.base(), 4);
    let (storage, _) = open(&scratch.base());
    let journal_path = storage.paths().journal.clone();
    // Opened before the empty, and held across it: on Windows a file
    // replaced under its name could not be while this is open, and on
    // Unix this would go on reading the old file.
    let mut reader = File::open(&journal_path).unwrap();
    let before = read_from_start(&mut reader);
    assert_eq!(judge_journal(&before), 4);
    let file = identity(&journal_path);

    checkpoint(&storage, 1, 4).unwrap();
    let mut emptied = blank().to_vec();
    emptied[journal::MARK_OFFSET..].copy_from_slice(&mark(4));
    assert_eq!(read_from_start(&mut reader), emptied);
    assert_eq!(fs::read(&journal_path).unwrap(), emptied);
    assert_eq!(identity(&journal_path), file);
    assert_eq!(scratch.names(), names(&FOUR));

    // Appends after the empty land in the same file.
    storage.append(&transaction(5)).unwrap();
    storage.sync().unwrap();
    emptied.extend_from_slice(&transaction(5));
    assert_eq!(read_from_start(&mut reader), emptied);
    assert_eq!(identity(&journal_path), file);
}

/// The last transaction of a journal that follows the first image.
fn judge_journal(journal: &[u8]) -> u64 {
    judge(&StoredLog {
        slots: [Some(image(1)), None],
        journal: Some(journal.to_vec()),
    })
    .last
}

#[test]
fn an_image_is_written_into_its_slot_s_own_file() {
    let scratch = Scratch::new("image");
    log_at(&scratch.base(), 2);
    let (storage, _) = open(&scratch.base());
    let paths = storage.paths().clone();
    let files = [identity(&paths.slots[0]), identity(&paths.slots[1])];
    let mut reader = File::open(&paths.slots[0]).unwrap();
    storage.write_image(1, &image(2)).unwrap();
    // A longer image over a shorter one, and a shorter over a longer.
    let long = vec![0x5A; 300];
    storage.write_image(0, &long).unwrap();
    assert_eq!(read_from_start(&mut reader), long);
    storage.write_image(0, &image(3)).unwrap();
    assert_eq!(read_from_start(&mut reader), image(3));
    assert_eq!(fs::read(&paths.slots[1]).unwrap(), image(2));
    assert_eq!(
        [identity(&paths.slots[0]), identity(&paths.slots[1])],
        files
    );
    assert_eq!(scratch.names(), names(&FOUR));
}

#[test]
fn a_cut_shortens_the_journal_s_own_file() {
    let scratch = Scratch::new("cut");
    log_at(&scratch.base(), 3);
    let (storage, _) = open(&scratch.base());
    let journal_path = storage.paths().journal.clone();
    let file = identity(&journal_path);
    let whole = fs::read(&journal_path).unwrap();
    storage.append(&transaction(4)[..10]).unwrap();
    assert_eq!(fs::read(&journal_path).unwrap().len(), whole.len() + 10);
    storage.cut_journal(whole.len()).unwrap();
    assert_eq!(fs::read(&journal_path).unwrap(), whole);
    assert_eq!(identity(&journal_path), file);
    storage.append(&transaction(4)).unwrap();
    storage.sync().unwrap();
    drop(storage);
    assert_eq!(judge(&open(&scratch.base()).1).last, 4);
}

#[test]
fn an_error_names_the_file_and_the_step() {
    let scratch = Scratch::new("errors");
    log_at(&scratch.base(), 2);
    let (storage, _) = open(&scratch.base());
    let paths = storage.paths().clone();

    // A slot taken away while the log runs: nothing makes the name again.
    fs::remove_file(&paths.slots[1]).unwrap();
    let error = storage.write_image(1, &image(2)).unwrap_err();
    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    let error = text(&error);
    assert!(error.contains("opening"), "{error}");
    assert!(error.contains("trend-7.slot1"), "{error}");
    assert!(!paths.slots[1].exists());

    // That was a failed call: the engine's own refusal names the log.
    let error = text(&storage.append(&transaction(3)).unwrap_err());
    assert!(error.contains("trend-7"), "{error}");
    assert!(error.contains("takes no append"), "{error}");
}

#[test]
fn a_journal_taken_away_fails_the_append_and_the_next_start_makes_it_again() {
    let scratch = Scratch::new("journal-gone");
    log_at(&scratch.base(), 3);
    let (storage, _) = open(&scratch.base());
    let journal_path = storage.paths().journal.clone();
    fs::remove_file(&journal_path).unwrap();
    let error = text(&storage.append(&transaction(4)).unwrap_err());
    assert!(error.contains("opening"), "{error}");
    assert!(error.contains("trend-7.journal"), "{error}");
    assert!(!journal_path.exists());
    drop(storage);

    // Beside an image, a missing journal is reported as missing and not
    // made at the load; the empty that follows the new image makes it.
    let (storage, stored) = open(&scratch.base());
    assert_eq!(stored.journal, None);
    assert!(judge(&stored).lost_journal());
    assert!(!journal_path.exists());
    checkpoint(&storage, 1, 5).unwrap();
    storage.append(&transaction(6)).unwrap();
    storage.sync().unwrap();
    drop(storage);
    assert_eq!(scratch.names(), names(&FOUR));
    let recovered = judge(&open(&scratch.base()).1);
    assert_eq!((recovered.last, recovered.damage()), (6, None));
}

#[test]
fn a_load_that_fails_names_the_file_and_holds_no_lock() {
    let scratch = Scratch::new("failed-load");
    // A directory where the journal should be: it can't be read as one.
    let blocked = scratch.base().with_extension("journal");
    fs::create_dir(&blocked).unwrap();
    let storage = FileLogStorage::new(scratch.base()).unwrap();
    let error = storage.load(&blank(), CAP).unwrap_err();
    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    assert!(text(&error).contains("trend-7.journal"), "{error}");
    // No path's length or platform's wording is assumed past this point.

    // The storage that failed is still alive, and keeps nobody out.
    fs::remove_dir(&blocked).unwrap();
    let (other, stored) = open(&scratch.base());
    assert_eq!(stored, StoredLog::default());
    drop(other);
    // And it can load once the trouble is gone.
    assert_eq!(
        storage.load(&blank(), CAP).unwrap().journal,
        Some(blank().to_vec())
    );
}

fn copies(scratch: &Scratch) -> Vec<String> {
    let mut copies: Vec<(u32, String)> = scratch
        .names()
        .into_iter()
        .filter_map(|name| {
            let number = name
                .strip_prefix("trend-7.journal.damaged.")?
                .parse()
                .ok()?;
            Some((number, name))
        })
        .collect();
    copies.sort();
    copies.into_iter().map(|(_, name)| name).collect()
}

#[test]
fn damaged_copies_are_numbered_files_beside_the_journal() {
    let scratch = Scratch::new("copies");
    log_at(&scratch.base(), 3);
    let (storage, _) = open(&scratch.base());
    let journal = fs::read(&storage.paths().journal).unwrap();
    storage.keep_damaged().unwrap();
    storage.append(&transaction(4)).unwrap();
    storage.keep_damaged().unwrap();
    assert_eq!(
        copies(&scratch),
        ["trend-7.journal.damaged.1", "trend-7.journal.damaged.2"]
    );
    let copy = |number: u32| {
        fs::read(
            scratch
                .path()
                .join(format!("trend-7.journal.damaged.{number}")),
        )
        .unwrap()
    };
    assert_eq!(copy(1), journal);
    assert_eq!(copy(2), [journal.clone(), transaction(4)].concat());
    // The journal is as it was, and no temporary file is left.
    assert_eq!(scratch.names().len(), FOUR.len() + 2);
    assert_eq!(
        judge_journal(&fs::read(&storage.paths().journal).unwrap()),
        4
    );

    // At the bound: the first and the seven most recent.
    for _ in 0..7 {
        storage.keep_damaged().unwrap();
    }
    let kept: Vec<String> = [1, 3, 4, 5, 6, 7, 8, 9]
        .iter()
        .map(|number| format!("trend-7.journal.damaged.{number}"))
        .collect();
    assert_eq!(copies(&scratch), kept);
    assert_eq!(copy(1), journal);
    drop(storage);
    // A new open counts on from the highest number.
    let (storage, _) = open(&scratch.base());
    storage.keep_damaged().unwrap();
    assert_eq!(
        copies(&scratch).last().unwrap(),
        "trend-7.journal.damaged.10"
    );
    assert_eq!(copies(&scratch).len(), MAX_DAMAGED_COPIES);
}

#[test]
fn keeping_a_copy_never_replaces_a_file_and_never_leaves_the_directory() {
    let outer = Scratch::new("strays");
    let directory = outer.path().join("logs");
    fs::create_dir(&directory).unwrap();
    let base = directory.join("trend-7");
    log_at(&base, 2);
    // Names that look like copies and are not: none is counted, replaced
    // or removed.
    let strays = [
        "trend-7.journal.damaged.01",
        "trend-7.journal.damaged.0",
        "trend-7.journal.damaged.-3",
        "trend-7.journal.damaged.+3",
        "trend-7.journal.damaged.4294967296",
        "trend-7.journal.damaged.2.tmp",
        "trend-7.journal.damaged",
        "trend-70.journal.damaged.1",
        "other.journal.damaged.5",
    ];
    for stray in strays {
        fs::write(directory.join(stray), stray).unwrap();
    }
    // A directory under a copy's name keeps its number taken.
    fs::create_dir(directory.join("trend-7.journal.damaged.3")).unwrap();
    fs::write(
        directory.join("trend-7.journal.damaged.3").join("inside"),
        b"x",
    )
    .unwrap();

    let (storage, _) = open(&base);
    for _ in 0..12 {
        storage.keep_damaged().unwrap();
    }
    for stray in strays {
        assert_eq!(fs::read(directory.join(stray)).unwrap(), stray.as_bytes());
    }
    assert!(
        directory
            .join("trend-7.journal.damaged.3")
            .join("inside")
            .exists()
    );
    let kept: BTreeSet<String> = names_in(&directory)
        .into_iter()
        .filter(|name| {
            !strays.contains(&name.as_str())
                && !FOUR.contains(&name.as_str())
                && name != "trend-7.journal.damaged.3"
        })
        .collect();
    // Twelve copies from 4 on, the first of them and the last seven kept.
    let expected: BTreeSet<String> = [4, 9, 10, 11, 12, 13, 14, 15]
        .iter()
        .map(|number| format!("trend-7.journal.damaged.{number}"))
        .collect();
    assert_eq!(kept, expected);
    // Nothing was written outside the log's directory.
    assert_eq!(names_in(outer.path()), names(&["logs"]));

    // The step itself refuses a number that is taken, by a file or by
    // anything else.
    assert!(!storage.keep_copy_as(4, b"new").unwrap());
    // (How a directory in the way is reported differs by platform; the
    // engine never tries a number its listing shows.)
    if cfg!(unix) {
        assert!(!storage.keep_copy_as(3, b"new").unwrap());
    }
    assert_ne!(
        fs::read(directory.join("trend-7.journal.damaged.4")).unwrap(),
        b"new"
    );
    assert!(storage.keep_copy_as(16, b"new").unwrap());
}

#[cfg(unix)]
#[test]
fn a_link_under_a_copy_s_name_is_left_alone_and_so_is_what_it_names() {
    let scratch = Scratch::new("link");
    log_at(&scratch.base(), 2);
    let outside = Scratch::new("link-target");
    let target = outside.path().join("precious");
    fs::write(&target, b"keep me").unwrap();
    std::os::unix::fs::symlink(&target, scratch.path().join("trend-7.journal.damaged.2")).unwrap();
    let (storage, _) = open(&scratch.base());
    for _ in 0..12 {
        storage.keep_damaged().unwrap();
    }
    assert_eq!(fs::read(&target).unwrap(), b"keep me");
    assert!(
        fs::symlink_metadata(scratch.path().join("trend-7.journal.damaged.2"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(copies(&scratch).len(), MAX_DAMAGED_COPIES + 1);
}

#[test]
fn a_damaged_journal_is_copied_then_emptied_in_its_own_file() {
    let scratch = Scratch::new("damage");
    log_at(&scratch.base(), 4);
    let journal_path = scratch.base().with_extension("journal");
    let mut journal = fs::read(&journal_path).unwrap();
    let broken = TRANSACTIONS_OFFSET + transaction(2).len() + 3;
    journal[broken] ^= 0x40;
    fs::write(&journal_path, &journal).unwrap();
    let file = identity(&journal_path);

    let (storage, stored) = open(&scratch.base());
    let recovered = judge(&stored);
    assert_eq!(recovered.last, 2);
    assert_eq!(recovered.damage(), Some(DamageCause::HeaderChecksum));
    let fresh = recovered.replayed.highest_number + 1;
    storage.write_image(1, &image(fresh)).unwrap();
    storage.keep_damaged().unwrap();
    storage.empty_journal(&mark(fresh)).unwrap();
    storage.append(&transaction(fresh + 1)).unwrap();
    storage.sync().unwrap();
    drop(storage);

    assert_eq!(
        fs::read(scratch.path().join("trend-7.journal.damaged.1")).unwrap(),
        journal
    );
    assert_eq!(identity(&journal_path), file);
    let recovered = judge(&open(&scratch.base()).1);
    assert_eq!((recovered.last, recovered.damage()), (fresh + 1, None));
}
