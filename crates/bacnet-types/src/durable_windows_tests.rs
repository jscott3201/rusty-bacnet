//! What only Windows does (#3078): the publish's move is written through,
//! never replaces in a creation, waits a while for a target another handle
//! holds with the temporary file locked throughout, keeps the old file
//! when it fails, and reaches a path past the legacy length limit. A
//! power loss itself can't be tested here; these show the call is made and
//! answered as the module says. The waits between a held move's tries are
//! stood in for ([`ON_PAUSE`]): recorded, never slept.

use super::*;
use std::cell::RefCell;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::rc::Rc;
use std::time::Duration;

/// Stand in for the waits between a held move's tries on this thread:
/// each is recorded instead of slept, and `at_first` runs at the first.
/// The stand-in goes when the returned guard drops.
fn stand_in_for_waits(at_first: impl FnOnce() + 'static) -> Waits {
    let waits = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&waits);
    let mut at_first = Some(at_first);
    ON_PAUSE.set(Some(Box::new(move |wait| {
        seen.borrow_mut().push(wait);
        if let Some(at_first) = at_first.take() {
            at_first();
        }
    })));
    Waits(waits)
}

/// The waits a stand-in recorded; dropping it ends the stand-in.
struct Waits(Rc<RefCell<Vec<Duration>>>);

impl Waits {
    fn taken(&self) -> Vec<Duration> {
        self.0.borrow().clone()
    }
}

impl Drop for Waits {
    fn drop(&mut self) {
        ON_PAUSE.set(None);
    }
}

/// A directory of its own under the system's temporary directory, removed
/// as it drops.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rusty-bacnet-durable-windows-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// The names in `dir`, sorted.
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A replace and a creation each answer that the move was written
/// through, and a replace takes the place of the file there.
#[test]
fn a_publish_is_written_through_and_replaces_the_file() {
    let dir = Scratch::new();
    let path = dir.0.join("state");
    for options in [
        Options::create_new(),
        Options::replace(),
        Options::replace(),
    ] {
        let durability = publish(&path, b"contents", options).unwrap();
        assert!(
            matches!(durability, Durability::WrittenThrough),
            "{durability:?}"
        );
    }
    publish(&path, b"newer", Options::replace()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"newer");
    assert_eq!(Scratch::names_in(&dir.0), ["state"]);
    // The directory step alone still has nothing to do here.
    assert!(matches!(
        sync_parent(&path).unwrap(),
        Durability::NotOnThisPlatform
    ));
}

/// A target another handle holds open, shared with nobody, can't be
/// replaced: the publish fails before anything is in place, keeps the old
/// file and removes its temporary file. Once the handle goes, it can.
#[test]
fn a_held_target_is_kept_and_the_temporary_file_goes() {
    let dir = Scratch::new();
    let path = dir.0.join("state");
    publish(&path, b"old", Options::replace()).unwrap();
    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let _waits = stand_in_for_waits(|| {});
    for options in [Options::replace(), Options::create_new()] {
        let error = publish(&path, b"new", options).unwrap_err();
        assert!(!error.in_place(), "{options:?}: {error}");
        assert_eq!(Scratch::names_in(&dir.0), ["state"], "{options:?}");
    }
    drop(held);
    assert_eq!(fs::read(&path).unwrap(), b"old");
    publish(&path, b"new", Options::replace()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
}

/// A reader that has the target open the way std opens a file (sharing
/// it, deletion included) refuses a written-through move that would
/// replace it, as it would not refuse std's own rename. One that closes
/// within the waits lets the save land.
#[test]
fn a_reader_that_closes_while_the_move_waits_lets_the_save_land() {
    let dir = Scratch::new();
    let path = dir.0.join("state");
    publish(&path, b"old", Options::replace()).unwrap();
    let reader = File::open(&path).unwrap();
    let waits = stand_in_for_waits(move || drop(reader));
    let durability = publish(&path, b"new", Options::replace()).unwrap();
    assert!(matches!(durability, Durability::WrittenThrough));
    // A scanner may refuse a try too; the reader refused the first.
    assert_eq!(
        waits.taken().first(),
        Some(&HELD_RETRY_WAITS[0]),
        "the first try was refused"
    );
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(Scratch::names_in(&dir.0), ["state"]);
}

/// A reader that never closes: every wait is spent, about a second in
/// all, then the save fails as refused, before anything is in place. The
/// old file stays, and the temporary file goes.
#[test]
fn a_reader_that_stays_fails_the_save_after_the_waits() {
    let dir = Scratch::new();
    let path = dir.0.join("state");
    publish(&path, b"old", Options::replace()).unwrap();
    let reader = File::open(&path).unwrap();
    let waits = stand_in_for_waits(|| {});
    let error = publish(&path, b"new", Options::replace()).unwrap_err();
    assert!(!error.in_place(), "{error}");
    let error = error.into_io_error();
    assert!(held_open(&error), "{error}");
    assert_eq!(waits.taken(), HELD_RETRY_WAITS);
    let total: Duration = HELD_RETRY_WAITS.iter().sum();
    assert!(
        (Duration::from_millis(900)..=Duration::from_millis(1000)).contains(&total),
        "{total:?}"
    );
    assert_eq!(Scratch::names_in(&dir.0), ["state"]);
    drop(reader);
    assert_eq!(fs::read(&path).unwrap(), b"old");
}

/// Two writers that share one ID and count (two copies of this crate in
/// one program, or programs in separate PID namespaces) pick the same
/// temporary name. While the first waits for a reader of the target, the
/// other's probe finds that name's file locked and passes it over, so
/// neither moves or removes the other's file: the other lands first, and
/// the first, once the reader goes, lands its own bytes. The other writer
/// runs on a thread of its own, with real waits, should it meet any.
#[test]
fn a_waiting_writer_keeps_its_file_from_another_writer_with_its_id() {
    let dir = Scratch::new();
    let path = dir.0.join("state");
    publish(&path, b"old", Options::replace()).unwrap();
    let reader = File::open(&path).unwrap();
    let other = Rc::new(RefCell::new(None));
    let landed = Rc::clone(&other);
    let target = path.clone();
    let waits = stand_in_for_waits(move || {
        drop(reader);
        let published = std::thread::spawn(move || {
            let count = AtomicU64::new(0);
            let names = temporary_names(&target, &count).unwrap();
            publish_with(&target, b"other", Options::replace(), names, settle)
        })
        .join()
        .unwrap();
        *landed.borrow_mut() = Some(published);
    });
    let count = AtomicU64::new(0);
    let names = temporary_names(&path, &count).unwrap();
    let durability = publish_with(&path, b"first", Options::replace(), names, settle).unwrap();
    assert!(matches!(durability, Durability::WrittenThrough));
    assert!(
        !waits.taken().is_empty(),
        "the reader refused the first try"
    );
    let other = other
        .borrow_mut()
        .take()
        .expect("the other writer ran during the wait");
    assert!(matches!(other, Ok(Durability::WrittenThrough)), "{other:?}");
    assert_eq!(fs::read(&path).unwrap(), b"first");
    assert_eq!(Scratch::names_in(&dir.0), ["state"]);
}

/// A probe of a writer with this one's ID, at any wait between the move's
/// tries, finds the temporary file locked by the writer's own handle and
/// leaves it at its name, contents and all; once the reader of the target
/// goes, the move lands them.
#[test]
fn a_probe_at_any_wait_finds_the_file_locked_and_leaves_it() {
    let dir = Scratch::new();
    let path = dir.0.join("state");
    publish(&path, b"old", Options::replace()).unwrap();
    let mut reader = Some(File::open(&path).unwrap());
    let probes = Rc::new(std::cell::Cell::new(0));
    let probed = Rc::clone(&probes);
    let at = dir.0.clone();
    ON_PAUSE.set(Some(Box::new(move |_| {
        let names = Scratch::names_in(&at);
        let temporary = at.join(names.iter().find(|name| *name != "state").unwrap());
        assert!(
            !clear_leftover(&temporary),
            "a probe took a live writer's file"
        );
        // Read back it can't be: the writer's lock refuses other handles.
        assert_eq!(fs::metadata(&temporary).unwrap().len(), 3);
        probed.set(probed.get() + 1);
        if probed.get() == 3 {
            reader.take();
        }
    })));
    let published = publish(&path, b"new", Options::replace());
    ON_PAUSE.set(None);
    assert!(
        matches!(published, Ok(Durability::WrittenThrough)),
        "{published:?}"
    );
    assert_eq!(probes.get(), 3);
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(Scratch::names_in(&dir.0), ["state"]);
}

/// A temporary file that something takes from its name while the move
/// waits (here a rename, which frees the name at once) fails the save with
/// an error that says so, not one that reads as the target's directory
/// missing; the old file stays.
#[test]
fn a_temporary_file_gone_from_its_name_fails_with_its_own_error() {
    let dir = Scratch::new();
    let path = dir.0.join("state");
    publish(&path, b"old", Options::replace()).unwrap();
    let reader = File::open(&path).unwrap();
    let at = dir.0.clone();
    let _waits = stand_in_for_waits(move || {
        drop(reader);
        let names = Scratch::names_in(&at);
        let temporary = at.join(names.iter().find(|name| *name != "state").unwrap());
        fs::rename(temporary, at.join("elsewhere")).unwrap();
    });
    let error = publish(&path, b"new", Options::replace()).unwrap_err();
    assert!(!error.in_place(), "{error}");
    assert!(
        error.to_string().contains("was gone from its name"),
        "{error}"
    );
    assert_ne!(error.kind(), io::ErrorKind::NotFound, "{error}");
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert_eq!(Scratch::names_in(&dir.0), ["elsewhere", "state"]);
}

/// Another file put at the temporary name while the move waits (the
/// writer's own file renamed away first) is never moved and never
/// removed: the check before the next try finds the name holding another
/// file, and the publish fails with the temporary file gone. The target
/// keeps its old contents.
#[test]
fn a_file_put_at_the_temporary_name_while_the_move_waits_is_never_moved() {
    let dir = Scratch::new();
    let path = dir.0.join("state");
    publish(&path, b"old", Options::replace()).unwrap();
    let reader = File::open(&path).unwrap();
    let at = dir.0.clone();
    let _waits = stand_in_for_waits(move || {
        drop(reader);
        let names = Scratch::names_in(&at);
        let temporary = at.join(names.iter().find(|name| *name != "state").unwrap());
        fs::rename(&temporary, at.join("elsewhere")).unwrap();
        fs::write(&temporary, b"another writer's").unwrap();
    });
    let error = publish(&path, b"new", Options::replace()).unwrap_err();
    assert!(!error.in_place(), "{error}");
    assert!(
        error.to_string().contains("was gone from its name"),
        "{error}"
    );
    assert_eq!(fs::read(&path).unwrap(), b"old");
    let names = Scratch::names_in(&dir.0);
    assert_eq!(names.len(), 3, "{names:?}");
    let other = names
        .iter()
        .find(|name| name.starts_with(".state."))
        .unwrap();
    assert_eq!(fs::read(dir.0.join(other)).unwrap(), b"another writer's");
}

/// A read-only target refuses the move however long it waits, so the
/// publish fails at once: no waits, the temporary file gone, the old file
/// as it was.
#[test]
fn a_read_only_target_fails_the_save_without_waiting() {
    let dir = Scratch::new();
    let path = dir.0.join("state");
    publish(&path, b"old", Options::replace()).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions.clone()).unwrap();
    let waits = stand_in_for_waits(|| {});
    let error = publish(&path, b"new", Options::replace()).unwrap_err();
    assert!(!error.in_place(), "{error}");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    assert!(waits.taken().is_empty(), "{:?}", waits.taken());
    assert_eq!(Scratch::names_in(&dir.0), ["state"]);
    assert_eq!(fs::read(&path).unwrap(), b"old");
    // Writable again, so the scratch directory can go. On Windows this
    // clears the read-only attribute alone.
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&path, permissions).unwrap();
}

/// A creation's move never replaces anything: not a file, and not a
/// directory, each answered as a name that is taken.
#[test]
fn a_creation_never_replaces_a_file_or_a_directory() {
    let dir = Scratch::new();
    let file = dir.0.join("salt");
    fs::write(&file, b"first").unwrap();
    let directory = dir.0.join("nonce");
    fs::create_dir(&directory).unwrap();
    for path in [&file, &directory] {
        let error = publish(path, b"second", Options::create_new()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert!(!error.in_place());
    }
    assert_eq!(fs::read(&file).unwrap(), b"first");
    assert!(directory.is_dir());
    assert_eq!(Scratch::names_in(&dir.0), ["nonce", "salt"]);
}

/// A move that fails once it has moved the file leaves the new file in
/// place, so the publish says so: in place, and not known to be durable.
#[test]
fn a_move_that_fails_after_moving_is_in_place() {
    let dir = Scratch::new();
    let path = dir.0.join("state");
    publish(&path, b"old", Options::replace()).unwrap();
    MOVED_THEN_FAILED.set(true);
    let error = publish(&path, b"new", Options::replace()).unwrap_err();
    assert!(error.in_place(), "{error}");
    let message = error.to_string();
    assert!(
        message.starts_with("the new file is in place, but it may not survive a power loss"),
        "{message}"
    );
    assert!(
        message.ends_with("injected failure after the move"),
        "{message}"
    );
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(Scratch::names_in(&dir.0), ["state"]);
}

/// A failed move counts as having moved the file only when its temporary
/// name is empty, it did not fail for want of that file, and the target
/// holds the new contents: not when another writer removed the temporary
/// file and the target holds something else, or nothing.
#[test]
fn only_an_emptied_temporary_name_and_the_new_contents_count_as_moved() {
    let dir = Scratch::new();
    let there = dir.0.join(".state.1.0.tmp");
    fs::write(&there, b"new").unwrap();
    let gone = dir.0.join(".state.1.1.tmp");
    let target = dir.0.join("state");
    fs::write(&target, b"new").unwrap();
    let denied = io::Error::from(io::ErrorKind::PermissionDenied);
    let missing = io::Error::from(io::ErrorKind::NotFound);
    assert!(!moved_anyway(&denied, &there, &target, b"new"));
    assert!(moved_anyway(&denied, &gone, &target, b"new"));
    assert!(!moved_anyway(&missing, &gone, &target, b"new"));
    assert!(!moved_anyway(&denied, &gone, &target, b"other"));
    assert!(!moved_anyway(&denied, &gone, &target, b"new, longer"));
    fs::remove_file(&target).unwrap();
    assert!(!moved_anyway(&denied, &gone, &target, b"new"));
}

/// A directory deeper than the legacy limit allows (std reaches it with
/// the `\\?\` prefix): a publish there reaches it too, both ways.
#[test]
fn a_path_past_the_legacy_limit_is_reached() {
    let dir = Scratch::new();
    let mut deep = dir.0.clone();
    while deep.as_os_str().len() < 320 {
        deep.push("a-directory-name-of-forty-characters-xx");
    }
    fs::create_dir_all(&deep).unwrap();
    let path = deep.join("state");
    assert!(path.as_os_str().encode_wide().count() > 260);
    publish(&path, b"first", Options::create_new()).unwrap();
    publish(&path, b"second", Options::replace()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"second");
    assert_eq!(Scratch::names_in(&deep), ["state"]);
}

/// The path as the call gets it: ending in its only NUL; a short absolute
/// path as given, and a short relative one made absolute; a long one
/// absolute, normalized and with the prefix that lifts the limit, a
/// share's as `\\?\UNC\`; one that has a prefix already as it is. A NUL
/// inside is refused.
#[test]
fn the_wide_path_is_what_windows_takes() {
    let text = |wide: Vec<u16>| {
        assert_eq!(wide.last(), Some(&0));
        String::from_utf16(&wide[..wide.len() - 1]).unwrap()
    };
    let wide = |path: &str| text(crate::sys::wide(Path::new(path)).unwrap());
    assert_eq!(wide(r"C:\dir\state"), r"C:\dir\state");
    let relative = wide("relative/state");
    assert!(
        relative.ends_with(r"\relative\state") && !relative.starts_with(r"\\?\"),
        "{relative}"
    );
    assert_eq!(
        std::path::absolute("relative/state").unwrap(),
        Path::new(&relative)
    );
    let long = "x".repeat(300);
    assert_eq!(
        wide(&format!(r"C:\dir\.\{long}\..\{long}/state")),
        format!(r"\\?\C:\dir\{long}\state")
    );
    assert_eq!(
        wide(&format!(r"\\server\share\{long}")),
        format!(r"\\?\UNC\server\share\{long}")
    );
    let verbatim = format!(r"\\?\C:\{long}\.");
    assert_eq!(wide(&verbatim), verbatim);
    let deep = wide(&format!("{long}/state"));
    assert!(deep.starts_with(r"\\?\"), "{deep}");
    assert!(deep.ends_with(&format!(r"\{long}\state")), "{deep}");
    let error = crate::sys::wide(Path::new("a\0b")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

/// A read refused with either code a publish's handle gives (its lock, or
/// its sharing only deletion) is tried again after the first wait, and
/// passes once the handle has let go.
#[test]
fn a_read_a_publish_still_has_is_tried_again() {
    use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};
    for code in [ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION] {
        let mut tries = 0;
        let mut waits = Vec::new();
        let read = read_published_with(
            || {
                tries += 1;
                if tries == 1 {
                    Err(io::Error::from_raw_os_error(code as i32))
                } else {
                    Ok("read")
                }
            },
            |wait| waits.push(wait),
        );
        assert_eq!(read.unwrap(), "read", "{code}");
        assert_eq!((tries, waits), (2, vec![READ_RETRY_WAITS[0]]), "{code}");
    }
}

/// Any other failure is returned at once, and one of the two codes that
/// outlasts every wait (100 ms in all) is returned as it is.
#[test]
fn any_other_failure_and_the_last_are_returned_as_they_are() {
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_LOCK_VIOLATION,
    };
    for code in [ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND] {
        let mut tries = 0;
        let mut waits = Vec::new();
        let error = read_published_with(
            || {
                tries += 1;
                Err::<(), _>(io::Error::from_raw_os_error(code as i32))
            },
            |wait| waits.push(wait),
        )
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(code as i32));
        assert_eq!((tries, waits), (1, Vec::new()), "{code}");
    }
    let mut tries = 0;
    let mut waits = Vec::new();
    let error = read_published_with(
        || {
            tries += 1;
            Err::<(), _>(io::Error::from_raw_os_error(ERROR_LOCK_VIOLATION as i32))
        },
        |wait| waits.push(wait),
    )
    .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(ERROR_LOCK_VIOLATION as i32));
    assert_eq!(tries, READ_RETRY_WAITS.len() + 1);
    assert_eq!(waits, READ_RETRY_WAITS);
    assert_eq!(waits.iter().sum::<Duration>(), Duration::from_millis(100));
}

/// What a reader meets while a publish's handle still has the new file,
/// and that it reads the file once the handle lets go: a read fails while
/// the file is locked (an open passes, as std's handles share everything),
/// and an open fails while a handle that shares only deletion has it.
#[test]
fn a_reader_meets_the_lock_and_the_sharing_and_reads_once_they_go() {
    use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE;
    let scratch = Scratch::new();
    let path = scratch.0.join("state");
    fs::write(&path, b"new").unwrap();

    let locked = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    locked.lock().unwrap();
    let error = fs::read(&path).unwrap_err();
    assert_eq!(
        error.raw_os_error(),
        Some(ERROR_LOCK_VIOLATION as i32),
        "{error}"
    );
    let mut locked = Some(locked);
    let read = read_published_with(
        || fs::read(&path),
        |_| {
            if let Some(file) = locked.take() {
                file.unlock().unwrap();
            }
        },
    );
    assert_eq!(read.unwrap(), b"new");

    let shared = OpenOptions::new()
        .write(true)
        .share_mode(FILE_SHARE_DELETE)
        .open(&path)
        .unwrap();
    let error = fs::read(&path).unwrap_err();
    assert_eq!(
        error.raw_os_error(),
        Some(ERROR_SHARING_VIOLATION as i32),
        "{error}"
    );
    let mut shared = Some(shared);
    let read = read_published_with(|| fs::read(&path), |_| drop(shared.take()));
    assert_eq!(read.unwrap(), b"new");
}
