//! The durable publish (#2921): placing, cleaning up, the temporary name
//! rule, the directory sync rule and the owner-only mode.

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

    fn join(&self, name: &str) -> PathBuf {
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

/// What a successful directory sync is on this platform.
fn synced(sync: &DirectorySync) -> bool {
    if cfg!(unix) {
        matches!(sync, DirectorySync::Synced)
    } else {
        matches!(sync, DirectorySync::NotOnThisPlatform)
    }
}

/// A publish creates the file, then replaces it whole, syncs the
/// directory each time, and leaves nothing temporary behind.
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

/// A creation links the new file into place and drops the temporary name;
/// one over a file that is there fails before anything is in place, and
/// leaves that file and nothing temporary.
#[test]
fn a_creation_never_replaces_a_file() {
    let dir = Scratch::new();
    let path = dir.join("salt");
    publish(&path, b"first", Options::create_new()).unwrap();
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
    let mut names = temporary_names(&path).unwrap();
    let (one, two) = (names(), names());
    assert_ne!(one, two);
    for name in [&one, &two] {
        assert_eq!(name.parent(), Some(dir.0.as_path()));
        let name = name.file_name().unwrap().to_str().unwrap();
        let prefix = format!(".ledger.json.{}.", std::process::id());
        let count = name
            .strip_prefix(&prefix)
            .and_then(|n| n.strip_suffix(".tmp"));
        assert!(count.is_some_and(|n| n.parse::<u64>().is_ok()), "{name}");
    }
    let error = publish(Path::new(".."), b"x", Options::replace()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

/// Names handed out in turn from `names`, counting the calls.
fn fixed<'a>(names: &'a [PathBuf], calls: &'a Cell<usize>) -> impl FnMut() -> PathBuf + 'a {
    move || {
        let name = names[calls.get().min(names.len() - 1)].clone();
        calls.set(calls.get() + 1);
        name
    }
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
        let sync = publish_with(&path, b"new", options, fixed(&names, &calls), sync_parent);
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

/// When every name it tries is taken, the publish gives up with the
/// last one's error, before anything is in place, and removes nothing.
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
        sync_parent,
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert!(!error.in_place());
    assert_eq!(calls.get(), TEMPORARY_NAMES);
    assert_eq!(fs::read(&taken).unwrap(), b"another writer's");
    assert!(!path.exists());
}

/// A directory sync that fails after the new file is in place is an error
/// that says so, the new file there; one the filesystem can't do is
/// reported as such, not as an error.
#[test]
fn a_failed_directory_sync_is_an_error_with_the_file_in_place() {
    let dir = Scratch::new();
    let path = dir.join("state");
    let mut names = temporary_names(&path).unwrap();
    let error = publish_with(&path, b"new", Options::replace(), &mut names, |_| {
        Err(io::Error::other("disk gone"))
    })
    .unwrap_err();
    assert!(error.in_place());
    assert!(
        error.to_string().starts_with("the new file is in place"),
        "{error}"
    );
    assert!(error.to_string().ends_with("disk gone"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(dir.names(), ["state"]);
    let sync = publish_with(&path, b"newer", Options::replace(), &mut names, |_| {
        Ok(DirectorySync::Unsupported(io::Error::other("no")))
    })
    .unwrap();
    assert!(matches!(sync, DirectorySync::Unsupported(_)));
    assert_eq!(fs::read(&path).unwrap(), b"newer");
}

/// The directory sync syncs a bare name's working directory, and a
/// directory that can't be opened is an error, not "unsupported".
#[test]
fn a_directory_sync_of_a_missing_directory_is_an_error() {
    let dir = Scratch::new();
    assert!(synced(&sync_parent(&dir.join("state")).unwrap()));
    assert!(synced(&sync_parent(Path::new("state")).unwrap()));
    let gone = dir.join("gone").join("state");
    if cfg!(unix) {
        let error = sync_parent(&gone).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    } else {
        assert!(synced(&sync_parent(&gone).unwrap()));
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
    let mut names = temporary_names(&path).unwrap();
    let (temporary, file) = create_temporary(&Options::replace().owner_only(), &mut names).unwrap();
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
