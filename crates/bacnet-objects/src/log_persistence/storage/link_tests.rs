//! What the file backend will not be led into: a link under one of the
//! log's names, a file system without hard links, and directories it has
//! to make.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use bacnet_types::durable::DirectorySync;
use bacnet_types::error::Error;
use bacnet_types::sync::MutexExt as _;

use super::file_tests::{FOUR, Scratch, copies, log_at, names, names_in, open, text, unopened};
use super::tests::{
    CAP, blank, checkpoint, image, judge, limits, mark, read_all, transaction, write_image,
};
use super::*;

/// Make `link` a symbolic link to the file `target`. `false` where this
/// process may not make one (Windows without the privilege): the test
/// then has nothing to show.
fn symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).unwrap();
        true
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        false
    }
}

/// A file outside the log's directory that nothing may read or change.
struct Precious(Scratch, PathBuf);

const PRECIOUS: &[u8] = b"not the log's to touch";

impl Precious {
    fn new(label: &str) -> Self {
        let outside = Scratch::new(label);
        let path = outside.path().join("precious");
        fs::write(&path, PRECIOUS).unwrap();
        Self(outside, path)
    }

    fn untouched(&self) -> bool {
        fs::read(&self.1).unwrap() == PRECIOUS && names_in(self.0.path()) == names(&["precious"])
    }
}

fn says_not_a_file(error: &Error, name: &str) {
    let said = text(error);
    assert!(said.contains("not a regular file"), "{said}");
    assert!(said.contains(name), "{said}");
}

#[test]
fn a_link_under_any_of_the_log_s_names_refuses_the_open_and_is_not_followed() {
    for name in FOUR {
        let scratch = Scratch::new("planted-open");
        let precious = Precious::new("planted-open-target");
        if !symlink(&precious.1, &scratch.path().join(name)) {
            return;
        }
        let storage = unopened(&scratch.base());
        let error = storage.open(&blank(), limits()).unwrap_err();
        says_not_a_file(&error, name);
        assert!(precious.untouched(), "{name}");
        // Refused whole: the storage does nothing, and holds no lock.
        assert!(storage.append(&transaction(2)).is_err());
        fs::remove_file(scratch.path().join(name)).unwrap();
        let (other, _) = open(&scratch.base());
        checkpoint(&other, 0, 1).unwrap();
        assert!(precious.untouched(), "{name}");
    }
}

#[test]
fn a_link_to_nothing_under_a_slot_s_name_is_refused_and_makes_no_file() {
    let scratch = Scratch::new("dangling");
    let outside = Scratch::new("dangling-target");
    let nowhere = outside.path().join("made-by-nobody");
    if !symlink(&nowhere, &scratch.path().join("trend-7.slot1")) {
        return;
    }
    let storage = unopened(&scratch.base());
    let error = storage.open(&blank(), limits()).unwrap_err();
    says_not_a_file(&error, "trend-7.slot1");
    assert!(!nowhere.exists());
    assert!(names_in(outside.path()).is_empty());
}

/// Put a link to `target` where the log's file `name` is.
fn plant(scratch: &Scratch, name: &str, target: &Path) -> bool {
    let path = scratch.path().join(name);
    fs::remove_file(&path).unwrap();
    symlink(target, &path)
}

#[test]
fn a_link_put_in_a_slot_s_place_under_a_running_log_is_never_written_through() {
    let scratch = Scratch::new("planted-slot");
    let precious = Precious::new("planted-slot-target");
    log_at(&scratch.base(), 3);
    let (storage, _) = open(&scratch.base());
    if !plant(&scratch, "trend-7.slot1", &precious.1) {
        return;
    }
    // The truncate that begins an image is what the old two-slot rename
    // could never do to another file.
    let error = storage.begin_image(1).unwrap_err();
    says_not_a_file(&error, "trend-7.slot1");
    assert!(precious.untouched());
    let error = storage.read(LogPart::Slot1, 0, &mut [0; 8]).unwrap_err();
    says_not_a_file(&error, "trend-7.slot1");
    assert!(precious.untouched());
    // The image failed, so the log owes one: into the other slot's file,
    // which is its own, if the log so chooses.
    write_image(&storage, 0, &image(5)).unwrap();
    storage.empty_journal(&mark(5)).unwrap();
    assert!(precious.untouched());
}

#[test]
fn a_link_put_in_the_journal_s_place_under_a_running_log_is_never_written_through() {
    let scratch = Scratch::new("planted-journal");
    let precious = Precious::new("planted-journal-target");
    log_at(&scratch.base(), 3);
    let (storage, _) = open(&scratch.base());
    if !plant(&scratch, "trend-7.journal", &precious.1) {
        return;
    }
    let error = storage.append(&transaction(4)).unwrap_err();
    says_not_a_file(&error, "trend-7.journal");
    let error = storage.read(LogPart::Journal, 0, &mut [0; 8]).unwrap_err();
    says_not_a_file(&error, "trend-7.journal");
    // Nor is what it names copied out as the log's journal, or emptied.
    let error = storage.keep_damaged(CAP).unwrap_err();
    says_not_a_file(&error, "trend-7.journal");
    assert!(copies(&scratch).is_empty());
    write_image(&storage, 1, &image(5)).unwrap();
    let error = storage.empty_journal(&mark(5)).unwrap_err();
    says_not_a_file(&error, "trend-7.journal");
    assert!(precious.untouched());
}

#[test]
fn a_link_under_a_copy_s_names_is_passed_over_with_or_without_hard_links() {
    for no_links in [false, true] {
        let scratch = Scratch::new("planted-copy");
        let precious = Precious::new("planted-copy-target");
        log_at(&scratch.base(), 2);
        let journal = fs::read(scratch.path().join("trend-7.journal")).unwrap();
        // Where the first copy would go, and where the second would be
        // written before it is given its name.
        let made = symlink(
            &precious.1,
            &scratch.path().join("trend-7.journal.damaged.1"),
        ) && symlink(
            &precious.1,
            &scratch.path().join("trend-7.journal.damaged.2.partial"),
        );
        if !made {
            return;
        }
        let (storage, _) = open(&scratch.base());
        storage.hooks(|hooks| hooks.no_links = no_links);
        storage.keep_damaged(CAP).unwrap();
        storage.keep_damaged(CAP).unwrap();
        assert!(precious.untouched(), "no links: {no_links}");
        // Both numbers are passed over, and the links are still links.
        for (name, copy) in [(3, true), (4, true), (1, false), (2, false)] {
            let path = scratch
                .path()
                .join(format!("trend-7.journal.damaged.{name}"));
            if copy {
                assert_eq!(fs::read(&path).unwrap(), journal, "no links: {no_links}");
            }
            assert_eq!(
                fs::symlink_metadata(&path).is_ok_and(|found| found.is_file()),
                copy,
                "{name}, no links: {no_links}"
            );
        }
    }
}

#[test]
fn copies_are_kept_whole_on_a_file_system_without_hard_links() {
    let scratch = Scratch::new("no-links");
    log_at(&scratch.base(), 3);
    let (storage, _) = open(&scratch.base());
    storage.hooks(|hooks| hooks.no_links = true);
    let journal = fs::read(&storage.paths().journal).unwrap();
    for _ in 0..10 {
        storage.keep_damaged(CAP).unwrap();
    }
    // The same names, the same bound, and nothing else left behind.
    let kept: Vec<String> = [1, 4, 5, 6, 7, 8, 9, 10]
        .iter()
        .map(|number| format!("trend-7.journal.damaged.{number}"))
        .collect();
    assert_eq!(copies(&scratch), kept);
    assert_eq!(scratch.names().len(), FOUR.len() + MAX_DAMAGED_COPIES);
    for name in &kept {
        assert_eq!(fs::read(scratch.path().join(name)).unwrap(), journal);
    }
    // A number that is taken is passed over, not written over.
    assert!(!storage.keep_copy_as(10, 5).unwrap());
    assert_eq!(
        fs::read(scratch.path().join("trend-7.journal.damaged.10")).unwrap(),
        journal
    );
    // A bound shorter than the journal cuts the copy there.
    storage.keep_damaged(50).unwrap();
    assert_eq!(
        fs::read(scratch.path().join("trend-7.journal.damaged.11")).unwrap(),
        journal[..50]
    );
}

#[test]
fn a_copy_cut_short_without_hard_links_is_told_apart_and_cleared_by_the_next() {
    let scratch = Scratch::new("partial");
    log_at(&scratch.base(), 3);
    let (storage, _) = open(&scratch.base());
    storage.hooks(|hooks| {
        hooks.no_links = true;
        hooks.stop_copy = true;
    });
    let error = storage.keep_damaged(CAP).unwrap_err();
    assert!(
        text(&error).contains("trend-7.journal.damaged.1.partial"),
        "{error}"
    );
    // What is left is under a name that is no copy's: nothing lists it
    // as one, at this open or the next.
    assert!(
        scratch
            .names()
            .contains("trend-7.journal.damaged.1.partial")
    );
    assert!(!scratch.names().contains("trend-7.journal.damaged.1"));
    // The copy failing is no failed call: the log goes on.
    storage.append(&transaction(4)).unwrap();
    storage.sync().unwrap();
    drop(storage);

    let (storage, _) = open(&scratch.base());
    storage.hooks(|hooks| hooks.no_links = true);
    storage.keep_damaged(CAP).unwrap();
    assert_eq!(copies(&scratch), ["trend-7.journal.damaged.1"]);
    assert_eq!(scratch.names().len(), FOUR.len() + 1);
    assert_eq!(
        fs::read(scratch.path().join("trend-7.journal.damaged.1")).unwrap(),
        fs::read(&storage.paths().journal).unwrap()
    );
    assert_eq!(judge(&read_all(&storage)).last, 4);
}

/// The directories a test's stand-in for the directory sync was asked to
/// synchronize, by the path it was given.
static SYNCED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn note_sync(path: &Path) -> io::Result<DirectorySync> {
    SYNCED.locked().push(path.to_path_buf());
    Ok(DirectorySync::Synced)
}

#[test]
fn every_directory_made_has_its_own_entry_synchronized_before_the_next_is_made() {
    let scratch = Scratch::new("levels");
    let site = scratch.path().join("site");
    let base = site.join("floor").join("logs").join("trend-7");
    let storage = unopened(&base);
    storage.hooks(|hooks| hooks.sync_directory = Some(note_sync));
    storage.open(&blank(), limits()).unwrap();
    let ours: Vec<PathBuf> = SYNCED
        .locked()
        .iter()
        .filter(|path| path.starts_with(scratch.path()))
        .cloned()
        .collect();
    // Each new level, top down (a sync of a path is of the directory
    // holding it), and then the files' own directory.
    assert_eq!(
        ours,
        [
            site.clone(),
            site.join("floor"),
            site.join("floor").join("logs"),
            base.with_extension("journal"),
        ]
    );
    checkpoint(&storage, 0, 1).unwrap();
    assert_eq!(names_in(base.parent().unwrap()), names(&FOUR));
}

#[test]
fn a_directory_sync_that_really_fails_fails_the_open() {
    fn broken(_: &Path) -> io::Result<DirectorySync> {
        Err(io::Error::other("injected directory failure"))
    }
    fn cannot(_: &Path) -> io::Result<DirectorySync> {
        Ok(DirectorySync::Unsupported(io::Error::other("not here")))
    }
    for nested in [true, false] {
        let scratch = Scratch::new("directory-sync");
        let base = if nested {
            scratch.path().join("made").join("trend-7")
        } else {
            scratch.base()
        };
        let failing = unopened(&base);
        failing.hooks(|hooks| hooks.sync_directory = Some(broken));
        let error = failing.open(&blank(), limits()).unwrap_err();
        let said = text(&error);
        assert!(said.contains("synchronizing the directory"), "{said}");
        assert!(said.contains("injected directory failure"), "{said}");
        // Nothing is open, and nobody is kept out.
        assert!(failing.append(&transaction(2)).is_err());
        // One that only cannot be done is passed over, as on Windows.
        let passing = unopened(&base);
        passing.hooks(|hooks| hooks.sync_directory = Some(cannot));
        passing.open(&blank(), limits()).unwrap();
        checkpoint(&passing, 0, 1).unwrap();
    }
}
