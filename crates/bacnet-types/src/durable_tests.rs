//! The durable publish (#2921): placing, cleaning up, the temporary name
//! rule, the directory sync rule and the owner-only mode. What only
//! Windows does, its written-through move (#3078), is in
//! `durable_windows_tests.rs`.

use super::*;
use std::cell::Cell;

/// A directory of its own under the system's temporary directory, removed
/// as it drops.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rusty-bacnet-durable-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn join(&self, name: impl AsRef<Path>) -> PathBuf {
        self.0.join(name)
    }

    /// The names in the directory, sorted.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0)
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

/// What a successful publish answers on this platform: a synchronized
/// directory on Unix, a move written through on Windows.
fn synced(sync: &Durability) -> bool {
    if cfg!(unix) {
        matches!(sync, Durability::DirectorySynced)
    } else if cfg!(windows) {
        matches!(sync, Durability::WrittenThrough)
    } else {
        matches!(sync, Durability::NotOnThisPlatform)
    }
}

/// What a successful [`sync_parent`] answers on this platform: Windows
/// documents no flush of a directory.
fn directory_synced(sync: &Durability) -> bool {
    if cfg!(unix) {
        matches!(sync, Durability::DirectorySynced)
    } else {
        matches!(sync, Durability::NotOnThisPlatform)
    }
}

/// A publish creates the file, then replaces it whole, makes the name
/// durable each time, and leaves nothing temporary behind.
#[test]
fn a_publish_creates_then_replaces_the_file() {
    let dir = Scratch::new();
    let path = dir.join("state");
    let sync = publish(&path, b"one", Options::replace()).unwrap();
    assert!(synced(&sync), "{sync:?}");
    assert_eq!(fs::read(&path).unwrap(), b"one");
    let sync = publish(&path, b"two", Options::replace()).unwrap();
    assert!(synced(&sync), "{sync:?}");
    assert_eq!(fs::read(&path).unwrap(), b"two");
    assert_eq!(dir.names(), ["state"]);
}

/// A creation puts the new file in place (a link, or on Windows a move)
/// and drops the temporary name; one over a file that is there fails
/// before anything is in place, and leaves that file and nothing
/// temporary.
#[test]
fn a_creation_never_replaces_a_file() {
    let dir = Scratch::new();
    let path = dir.join("salt");
    let sync = publish(&path, b"first", Options::create_new()).unwrap();
    assert!(synced(&sync), "{sync:?}");
    assert_eq!(fs::read(&path).unwrap(), b"first");
    assert_eq!(dir.names(), ["salt"]);
    let error = publish(&path, b"second", Options::create_new()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    assert!(!error.in_place());
    assert_eq!(fs::read(&path).unwrap(), b"first");
    assert_eq!(dir.names(), ["salt"]);
}

/// A temporary file opened for reading only, so its write fails.
fn unwritable(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)?;
    File::open(path)
}

/// A write that fails leaves the old file as it was and no temporary file,
/// whether the publish replaces or creates.
#[test]
fn a_failed_write_leaves_the_old_file_and_no_temporary() {
    let dir = Scratch::new();
    let path = dir.join("state");
    publish(&path, b"old", Options::replace()).unwrap();
    for options in [Options::replace(), Options::create_new()] {
        let error = publish(&path, b"new", options.created_by(unwritable)).unwrap_err();
        assert!(!error.in_place(), "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(dir.names(), ["state"], "{options:?}");
    }
}

/// A rename that fails (a directory with something in it has the target's
/// name) removes the temporary file and leaves the directory as it was.
#[test]
fn a_failed_rename_leaves_no_temporary() {
    let dir = Scratch::new();
    let path = dir.join("state");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("inside"), b"kept").unwrap();
    let error = publish(&path, b"new", Options::replace()).unwrap_err();
    assert!(!error.in_place(), "{error}");
    assert_eq!(fs::read(path.join("inside")).unwrap(), b"kept");
    assert_eq!(dir.names(), ["state"]);
}

/// The temporary name is the target's behind a dot, then this process's ID
/// and a count; each call takes the next count.
#[test]
fn temporary_names_are_hidden_and_unique_to_the_process_and_call() {
    let dir = Scratch::new();
    let path = dir.join("ledger.json");
    let count = AtomicU64::new(5);
    let mut names = temporary_names(&path, &count).unwrap();
    let (one, two) = (names(), names());
    let pid = std::process::id();
    for (name, n) in [(&one, 5), (&two, 6)] {
        assert_eq!(name.path, dir.join(format!(".ledger.json.{pid}.{n}.tmp")));
        assert_eq!(name.leftover_if_taken, cfg!(any(unix, windows)));
    }
    let error = publish(Path::new(".."), b"x", Options::replace()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

/// A long target name keeps only its first 64 bytes in the temporary
/// name, so a target whose name fits (250 bytes here, under the usual 255)
/// gets a temporary file whose name fits.
#[test]
fn a_long_name_gets_a_temporary_name_that_fits() {
    let dir = Scratch::new();
    let path = dir.join("é".repeat(125));
    let count = AtomicU64::new(0);
    let mut names = temporary_names(&path, &count).unwrap();
    let name = names().path.file_name().unwrap().len();
    assert!(name <= NAME_KEPT + 37, "{name} bytes");
    publish(&path, b"new", Options::replace()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(dir.names().len(), 1);
}

/// Names handed out in turn from `names`, counting the calls; none holds
/// this process's ID, so a taken one is never removed.
fn fixed<'a>(names: &'a [PathBuf], calls: &'a Cell<usize>) -> impl FnMut() -> Candidate + 'a {
    move || {
        let path = names[calls.get().min(names.len() - 1)].clone();
        calls.set(calls.get() + 1);
        Candidate {
            path,
            leftover_if_taken: false,
        }
    }
}

/// The temporary name this process's next publish of `path` tries first,
/// with its own count from 0.
fn first_name(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap().to_str().unwrap();
    path.with_file_name(format!(".{name}.{}.0.tmp", std::process::id()))
}

/// A temporary file left by an ended process that had this one's ID, and
/// that no writer has locked, is removed when its name comes up, and the
/// name is used.
#[test]
fn a_leftover_of_this_process_id_is_cleared_and_its_name_used() {
    let dir = Scratch::new();
    let path = dir.join("state");
    fs::write(first_name(&path), b"stale").unwrap();
    let count = AtomicU64::new(0);
    let names = temporary_names(&path, &count).unwrap();
    let sync = publish_with(&path, b"new", Options::replace(), names, settle).unwrap();
    assert!(synced(&sync), "{sync:?}");
    assert_eq!(count.load(Ordering::Relaxed), 1, "the name was used");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(dir.names(), ["state"]);
}

/// A link at a name of this process's ID is never opened through: it is
/// passed over, and it and its target stay as they were.
#[cfg(unix)]
#[test]
fn a_link_at_a_leftover_name_is_passed_over_never_followed() {
    let dir = Scratch::new();
    let path = dir.join("state");
    let victim = dir.join("victim");
    fs::write(&victim, b"untouched").unwrap();
    std::os::unix::fs::symlink(&victim, first_name(&path)).unwrap();
    let count = AtomicU64::new(0);
    let names = temporary_names(&path, &count).unwrap();
    publish_with(&path, b"new", Options::replace(), names, settle).unwrap();
    assert_eq!(count.load(Ordering::Relaxed), 2, "the next name was used");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    assert!(
        fs::symlink_metadata(first_name(&path))
            .unwrap()
            .is_symlink()
    );
}

/// A live writer's temporary file, at a name another writer with this
/// process's ID tries (one in another PID namespace, or another copy of
/// this crate), is locked: that writer passes the name over and never
/// removes the file.
#[test]
fn a_live_writers_temporary_file_is_never_removed() {
    let dir = Scratch::new();
    let path = dir.join("state");
    let first = AtomicU64::new(0);
    let mut names = temporary_names(&path, &first).unwrap();
    let (live, held) = create_temporary(&Options::replace(), &path, &mut names).unwrap();
    assert_eq!(live, first_name(&path));
    let second = AtomicU64::new(0);
    let names = temporary_names(&path, &second).unwrap();
    publish_with(&path, b"new", Options::replace(), names, settle).unwrap();
    assert_eq!(second.load(Ordering::Relaxed), 2, "the next name was used");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert!(live.exists(), "the live writer's file is there still");
    // And it is that very file.
    assert!(still_at(&held, &live));
}

/// A probe's step between its open and its lock: the leftover it opened
/// goes, and a live writer's file, locked, takes the name. (On Windows the
/// leftover loses its name at once though the probe has it open: delete
/// is shared, and NTFS deletes with POSIX semantics.)
fn replaced_under_the_probe(path: &Path) {
    fs::remove_file(path).unwrap();
    fs::write(path, b"live").unwrap();
    let live = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    live.try_lock().unwrap();
    PROBE.set(Some(live));
}

/// A probe whose leftover another probe removed, and whose name a writer
/// took, in the moment between opening and locking it gets that lock (on a
/// file no longer named), but never removes the writer's file: the name
/// is passed over.
#[test]
fn a_probe_never_removes_a_file_that_took_the_name_after_it_opened() {
    let dir = Scratch::new();
    let path = dir.join("state");
    fs::write(first_name(&path), b"stale").unwrap();
    PROBE_OPENED.set(Some(replaced_under_the_probe));
    let count = AtomicU64::new(0);
    let names = temporary_names(&path, &count).unwrap();
    publish_with(&path, b"new", Options::replace(), names, settle).unwrap();
    PROBE.take();
    assert_eq!(count.load(Ordering::Relaxed), 2, "the next name was used");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(first_name(&path)).unwrap(), b"live");
}

/// Only a regular file can be a writer's temporary file: a FIFO at a name
/// of this process's ID is passed over and stays.
#[cfg(unix)]
#[test]
fn a_fifo_at_a_leftover_name_is_passed_over() {
    use std::os::unix::fs::FileTypeExt as _;
    let dir = Scratch::new();
    let path = dir.join("state");
    let made = std::process::Command::new("mkfifo")
        .arg(first_name(&path))
        .status()
        .unwrap();
    assert!(made.success(), "mkfifo: {made}");
    let count = AtomicU64::new(0);
    let names = temporary_names(&path, &count).unwrap();
    publish_with(&path, b"new", Options::replace(), names, settle).unwrap();
    assert_eq!(count.load(Ordering::Relaxed), 2, "the next name was used");
    let kept = fs::symlink_metadata(first_name(&path)).unwrap();
    assert!(kept.file_type().is_fifo());
}

/// A writer whose lock fails for another reason than a filesystem without
/// locks fails the publish at once with that error, naming the target,
/// and leaves the old file and no temporary file: no other name is tried.
#[test]
fn a_writers_failed_lock_fails_the_publish_and_leaves_nothing() {
    let dir = Scratch::new();
    let path = dir.join("state");
    publish(&path, b"old", Options::replace()).unwrap();
    WRITER_LOCK_FAILS.set(true);
    let error = publish(&path, b"new", Options::replace()).unwrap_err();
    assert!(!error.in_place());
    let message = error.to_string();
    assert!(message.contains("injected lock failure"), "{message}");
    assert!(message.contains(&path.display().to_string()), "{message}");
    assert!(lock_failed(&error.into_io_error()));
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert_eq!(dir.names(), ["state"]);
}

/// Only a filesystem without advisory locks lets a file go unlocked (a
/// writer's) or a leftover go untested (a probe's); every other lock
/// failure says nothing about the file.
#[cfg(unix)]
#[test]
fn only_a_filesystem_without_locks_counts_as_unlocked() {
    let error = io::Error::from_raw_os_error;
    for errno in [libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS] {
        assert!(lock_unsupported(&error(errno)), "errno {errno}");
    }
    assert!(lock_unsupported(&io::Error::from(
        io::ErrorKind::Unsupported
    )));
    for errno in [
        libc::ENOLCK,
        libc::EBADF,
        libc::EIO,
        libc::EINTR,
        libc::EACCES,
    ] {
        assert!(!lock_unsupported(&error(errno)), "errno {errno}");
    }
    assert!(!lock_unsupported(&io::Error::other("no errno")));
}

thread_local! {
    /// What the test creators below have done on this thread.
    static CREATED: Cell<usize> = const { Cell::new(0) };
    static PROBE: std::cell::RefCell<Option<File>> = const { std::cell::RefCell::new(None) };
}

/// A creator whose first file a probe locks before the writer can: the
/// probe's handle is kept on this thread.
fn probed_first(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    if CREATED.replace(CREATED.get() + 1) == 0 {
        let probe = File::open(path).unwrap();
        probe.try_lock().unwrap();
        PROBE.set(Some(probe));
    }
    Ok(file)
}

/// A writer that a probe locked out between creating its file and locking
/// it leaves the name to that probe: it neither removes nor places the file
/// there, and takes the next name.
#[test]
fn a_writer_probed_before_its_lock_leaves_the_name() {
    CREATED.set(0);
    let dir = Scratch::new();
    let path = dir.join("state");
    let names = [dir.join(".probed.tmp"), dir.join(".free.tmp")];
    let calls = Cell::new(0);
    let options = Options::replace().created_by(probed_first);
    publish_with(&path, b"new", options, fixed(&names, &calls), settle).unwrap();
    PROBE.take();
    assert_eq!(calls.get(), 2, "the next name was used");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(&names[0]).unwrap(), b"", "left to the probe");
}

/// A creator whose first file a probe removes, and whose name another
/// writer takes, before the writer locks it (on Windows too: the writer's
/// handle shares deletion).
fn replaced_first(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    if CREATED.replace(CREATED.get() + 1) == 0 {
        fs::remove_file(path).unwrap();
        fs::write(path, b"another writer's").unwrap();
    }
    Ok(file)
}

/// A writer whose file a probe removed before the writer locked it finds,
/// once it holds the lock, another file at the name: it leaves that file
/// alone and takes the next name.
#[test]
fn a_writer_whose_name_was_taken_before_its_lock_leaves_it() {
    CREATED.set(0);
    let dir = Scratch::new();
    let path = dir.join("state");
    let names = [dir.join(".replaced.tmp"), dir.join(".free.tmp")];
    let calls = Cell::new(0);
    let options = Options::replace().created_by(replaced_first);
    publish_with(&path, b"new", options, fixed(&names, &calls), settle).unwrap();
    assert_eq!(calls.get(), 2, "the next name was used");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(&names[0]).unwrap(), b"another writer's");
}

/// A creator that, on its second call (the try after a leftover went),
/// finds the name taken again.
fn taken_again(path: &Path) -> io::Result<File> {
    if CREATED.replace(CREATED.get() + 1) == 1 {
        fs::write(path, b"again").unwrap();
    }
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// A name taken again between its leftover's removal and the next try is
/// passed over, its new file never removed in turn.
#[test]
fn a_name_taken_again_after_its_leftover_goes_is_passed_over() {
    CREATED.set(0);
    let dir = Scratch::new();
    let path = dir.join("state");
    fs::write(first_name(&path), b"stale").unwrap();
    let count = AtomicU64::new(0);
    let names = temporary_names(&path, &count).unwrap();
    let options = Options::replace().created_by(taken_again);
    publish_with(&path, b"new", options, names, settle).unwrap();
    assert_eq!(CREATED.get(), 3, "the leftover's name twice, then the next");
    assert_eq!(count.load(Ordering::Relaxed), 2, "the next name was used");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(first_name(&path)).unwrap(), b"again");
}

/// However many leftovers of this process's ID there are, a publish never
/// runs out of names for them.
#[test]
fn leftovers_never_lock_a_file_out() {
    let dir = Scratch::new();
    let path = dir.join("state");
    let pid = std::process::id();
    for n in 0..TEMPORARY_NAMES {
        fs::write(dir.join(format!(".state.{pid}.{n}.tmp")), b"stale").unwrap();
    }
    let count = AtomicU64::new(0);
    let names = temporary_names(&path, &count).unwrap();
    publish_with(&path, b"new", Options::replace(), names, settle).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
}

/// A leftover that can't be removed (a directory with something in it)
/// leaves its name taken: passed over, and kept as it was. Windows refuses
/// the creation there as access denied, not as a name that exists.
#[test]
fn a_leftover_that_cannot_be_removed_is_passed_over() {
    let dir = Scratch::new();
    let path = dir.join("state");
    let leftover = dir.join(format!(".state.{}.0.tmp", std::process::id()));
    fs::create_dir(&leftover).unwrap();
    fs::write(leftover.join("inside"), b"kept").unwrap();
    let count = AtomicU64::new(0);
    let names = temporary_names(&path, &count).unwrap();
    publish_with(&path, b"new", Options::replace(), names, settle).unwrap();
    assert_eq!(count.load(Ordering::Relaxed), 2, "the next name was used");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(leftover.join("inside")).unwrap(), b"kept");
}

/// A directory this process can't write to fails the publish at once with
/// its own error: a refused name that nothing holds is not taken.
#[cfg(unix)]
#[test]
fn an_unwritable_directory_fails_at_once() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = Scratch::new();
    let path = dir.join("state");
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o500)).unwrap();
    if fs::write(dir.join("writable"), b"").is_ok() {
        // Root, or a file system that ignores modes: nothing to show here.
        return;
    }
    let count = AtomicU64::new(0);
    let names = temporary_names(&path, &count).unwrap();
    let result = publish_with(&path, b"new", Options::replace(), names, settle);
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700)).unwrap();
    let error = result.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    assert!(!error.in_place());
    assert_eq!(count.load(Ordering::Relaxed), 1, "one name was tried");
    assert!(dir.names().is_empty());
}

/// A file already at a temporary name is never written through or reused:
/// it stays as it was, and the publish takes the next name.
#[test]
fn a_taken_temporary_name_is_passed_over_never_followed() {
    let dir = Scratch::new();
    let path = dir.join("state");
    let victim = dir.join("victim");
    fs::write(&victim, b"untouched").unwrap();
    let taken = dir.join(".state.taken.tmp");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&victim, &taken).unwrap();
    #[cfg(not(unix))]
    fs::write(&taken, b"another writer's").unwrap();
    let names = [taken.clone(), dir.join(".state.free.tmp")];
    let calls = Cell::new(0);
    for options in [Options::replace(), Options::replace().owner_only()] {
        calls.set(0);
        let sync = publish_with(&path, b"new", options, fixed(&names, &calls), settle);
        assert!(synced(&sync.unwrap()));
        assert_eq!(calls.get(), 2, "the taken name was passed over");
    }
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    #[cfg(unix)]
    assert!(fs::symlink_metadata(&taken).unwrap().is_symlink());
    #[cfg(not(unix))]
    assert_eq!(fs::read(&taken).unwrap(), b"another writer's");
}

/// When every name it tries is taken, the publish gives up, before
/// anything is in place, and removes nothing. The error says so and is not
/// `AlreadyExists`, which a creation reads as its target being there.
#[test]
fn a_publish_gives_up_after_a_few_taken_names() {
    let dir = Scratch::new();
    let path = dir.join("state");
    let taken = dir.join(".state.taken.tmp");
    fs::write(&taken, b"another writer's").unwrap();
    let calls = Cell::new(0);
    let names = [taken.clone()];
    let error = publish_with(
        &path,
        b"new",
        Options::replace(),
        fixed(&names, &calls),
        settle,
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Other, "{error}");
    let message = error.to_string();
    assert!(
        message.starts_with("no free name for a temporary file"),
        "{message}"
    );
    assert!(message.contains(&path.display().to_string()), "{message}");
    assert!(
        message.contains(&format!("{TEMPORARY_NAMES} names")),
        "{message}"
    );
    assert!(!error.in_place());
    assert_eq!(calls.get(), TEMPORARY_NAMES);
    assert_eq!(fs::read(&taken).unwrap(), b"another writer's");
    assert!(!path.exists());
}

/// A directory sync that fails after the new file is in place is an error
/// that says so, the new file there; one the filesystem can't do is
/// reported as such, not as an error. (On Windows the step stood in for
/// here is the one that only answers that the move was written through.)
#[test]
fn a_failed_directory_sync_is_an_error_with_the_file_in_place() {
    let dir = Scratch::new();
    let path = dir.join("state");
    let count = AtomicU64::new(0);
    let mut names = temporary_names(&path, &count).unwrap();
    let error = publish_with(&path, b"new", Options::replace(), &mut names, |_| {
        Err(io::Error::other("disk gone"))
    })
    .unwrap_err();
    assert!(error.in_place());
    assert!(
        error
            .to_string()
            .starts_with("the new file is in place, but it may not survive a power loss"),
        "{error}"
    );
    assert!(error.to_string().ends_with("disk gone"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(dir.names(), ["state"]);
    let sync = publish_with(&path, b"newer", Options::replace(), &mut names, |_| {
        Ok(Durability::Unsupported(io::Error::other("no")))
    })
    .unwrap();
    assert!(matches!(sync, Durability::Unsupported(_)));
    assert_eq!(fs::read(&path).unwrap(), b"newer");
}

/// The directory sync syncs a bare name's working directory, and a
/// directory that can't be opened is an error, not "unsupported". On
/// Windows it does nothing, and says so.
#[test]
fn a_directory_sync_of_a_missing_directory_is_an_error() {
    let dir = Scratch::new();
    assert!(directory_synced(&sync_parent(&dir.join("state")).unwrap()));
    assert!(directory_synced(&sync_parent(Path::new("state")).unwrap()));
    let gone = dir.join("gone").join("state");
    if cfg!(unix) {
        let error = sync_parent(&gone).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    } else {
        assert!(directory_synced(&sync_parent(&gone).unwrap()));
    }
}

/// The one rule for a filesystem that can't sync a directory: these five
/// errnos, and nothing else.
#[cfg(unix)]
#[test]
fn the_unsupported_directory_sync_errnos() {
    let error = io::Error::from_raw_os_error;
    for errno in [
        libc::EINVAL,
        libc::ENOTSUP,
        libc::EOPNOTSUPP,
        libc::ENOSYS,
        libc::EBADF,
    ] {
        assert!(sync_unsupported(&error(errno)), "errno {errno}");
    }
    for errno in [
        libc::EIO,
        libc::ENOSPC,
        libc::EACCES,
        libc::ENOENT,
        libc::EROFS,
    ] {
        assert!(!sync_unsupported(&error(errno)), "errno {errno}");
    }
    assert!(!sync_unsupported(&io::Error::other("no errno")));
    assert!(!sync_unsupported(&io::Error::from(
        io::ErrorKind::Unsupported
    )));
}

/// With `owner_only`, the temporary file is mode 0600 from its creation,
/// before a byte is written, and the published file keeps it.
#[cfg(unix)]
#[test]
fn an_owner_only_file_is_private_from_its_creation() {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let dir = Scratch::new();
    let path = dir.join("ledger.json");
    let count = AtomicU64::new(0);
    let mut names = temporary_names(&path, &count).unwrap();
    let (temporary, file) =
        create_temporary(&Options::replace().owner_only(), &path, &mut names).unwrap();
    assert_eq!(file.metadata().unwrap().len(), 0);
    assert_eq!(mode(&temporary), 0o600);
    drop(file);
    fs::remove_file(&temporary).unwrap();
    for options in [Options::replace(), Options::create_new()] {
        let _ = fs::remove_file(&path);
        publish(&path, b"secret", options.owner_only()).unwrap();
        assert_eq!(mode(&path), 0o600, "{options:?}");
    }
}

/// Off Windows a read runs once, whatever it fails with: a Unix writer's
/// lock is advisory, so no reader meets it, and nothing waits.
#[cfg(not(windows))]
#[test]
fn off_windows_a_read_runs_once() {
    let mut tries = 0;
    let error = read_published(|| {
        tries += 1;
        Err::<(), _>(io::Error::from_raw_os_error(32))
    })
    .unwrap_err();
    assert_eq!((tries, error.raw_os_error()), (1, Some(32)));
    assert_eq!(read_published(|| Ok::<_, io::Error>(7)).unwrap(), 7);
}
