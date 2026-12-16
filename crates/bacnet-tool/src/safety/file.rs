//! Writing a workspace file atomically: a complete, synced temporary file
//! published over the old one, so a crash leaves either the old file or
//! the new one, never half of either. The publish itself is the stack's
//! one ([`bacnet_types::durable`]); this adds the tool's rules for its
//! files.

use std::path::Path;

use bacnet_types::durable::{self, Durability, Options};

/// Publish `text` as `path`: through a new temporary file beside it, 0600
/// from its creation on Unix and synced, then a rename, or with `create` a
/// hard link, so a concurrent creation never overwrites. Profiles, the
/// session ledger and the MCP plan grant's write count are saved this way.
/// The temporary file is named, locked and cleaned up as
/// [`durable::publish`] says.
///
/// The directory is synced after the publish too, so the new name survives
/// a power loss; on Windows the rename itself is written through to the
/// disk instead. A filesystem that can't sync a directory (some network and
/// FUSE mounts) counts as synced, with one warning a process. Any other
/// failure of that sync is an error that says the new file is already in
/// place ([`in_place`] tells it apart): it is there now, but may not
/// survive a power loss. Every earlier failure leaves the previous file as
/// it was.
pub fn publish(path: &Path, text: &str, create: bool) -> std::io::Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(error) = testing::unwritten() {
        return Err(error);
    }
    let options = if create {
        Options::create_new()
    } else {
        Options::replace()
    };
    let synced = match durable::publish(path, text.as_bytes(), options.owner_only()) {
        Ok(synced) => Ok(synced),
        Err(error) if error.in_place() => Err(error.into_io_error()),
        Err(error) => return Err(error.into_io_error()),
    };
    after_sync(path, synced).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            InPlace(format!(
                "the new file is in place, but it may not survive a power loss: {error}"
            )),
        )
    })
}

/// Whether `error` came from [`publish`] after the new file was in place:
/// only the directory sync failed.
pub fn in_place(error: &std::io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<InPlace>())
}

/// A failed directory sync after the publish.
#[derive(Debug)]
struct InPlace(String);

impl std::fmt::Display for InPlace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InPlace {}

/// Sync the directory holding `path`, so a rename or link into it is
/// durable: what [`publish`] does after it publishes on Unix, for a caller
/// that finds the file already in place (a retried save). A filesystem
/// that can't sync a directory counts as synced, with one warning a
/// process. Microsoft documents no flush of a directory, so on Windows it
/// does nothing, and a file a failed publish left in place stays not known
/// to survive a power loss.
pub fn sync_parent(path: &Path) -> std::io::Result<()> {
    after_sync(path, durable::sync_parent(path))
}

/// What the directory sync for `path` came to, by the tool's rule: a
/// filesystem that can't sync a directory warns once a process and counts
/// as synced; a failure is returned. The `test-support` seam fails it.
fn after_sync(path: &Path, synced: std::io::Result<Durability>) -> std::io::Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(error) = testing::injected() {
        return Err(error);
    }
    match synced? {
        Durability::DirectorySynced
        | Durability::WrittenThrough
        | Durability::NotOnThisPlatform => Ok(()),
        Durability::Unsupported(error) => {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                let directory = path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                tracing::warn!(
                    "{} can't sync a directory ({error}); saves there are atomic but may not \
                     survive a power loss",
                    directory.display()
                );
            });
            Ok(())
        }
    }
}

/// A seam for other crates' tests (the `test-support` feature): fail this
/// thread's publishes or directory syncs, on every platform, as a full disk
/// or a disk error would. Not a stable API.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod testing {
    use std::cell::{Cell, RefCell};

    type Fails = Box<dyn FnMut() -> bool>;

    thread_local! {
        static FAIL: Cell<bool> = const { Cell::new(false) };
        static UNWRITTEN: RefCell<Option<Fails>> = const { RefCell::new(None) };
    }

    /// Fail each publish on this thread that `fails` picks, before anything
    /// is written, as a full disk does; it is asked once a publish, in
    /// order, so it can count them. `None` stops.
    pub fn fail_publishes(fails: Option<Fails>) {
        UNWRITTEN.with(|f| *f.borrow_mut() = fails);
    }

    pub(super) fn unwritten() -> Option<std::io::Error> {
        UNWRITTEN
            .with(|f| f.borrow_mut().as_mut().is_some_and(|fails| fails()))
            .then(|| std::io::Error::other("injected publish failure"))
    }

    /// Make the directory syncs that follow on this thread fail, or stop.
    pub fn fail_directory_syncs(fail: bool) {
        FAIL.with(|f| f.set(fail));
    }

    pub(super) fn injected() -> Option<std::io::Error> {
        FAIL.with(Cell::get)
            .then(|| std::io::Error::other("injected directory sync failure"))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// A publish replaces the file and leaves no temporary file, after a
    /// link and after a rename; the file is the owner's alone on Unix.
    #[test]
    fn a_publish_replaces_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.json");
        publish(&path, "one", true).unwrap();
        publish(&path, "two", false).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{mode:o}");
        }
        let error = publish(&path, "three", true).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(!in_place(&error), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// A filesystem that can't sync a directory counts as synced; any
    /// other failure of the sync is an error saying the new file is in
    /// place, and it is.
    #[test]
    fn an_unsupported_directory_sync_counts_as_synced() {
        let path = Path::new("ledger.json");
        let unsupported = Durability::Unsupported(std::io::Error::other("not here"));
        after_sync(path, Ok(unsupported)).unwrap();
        after_sync(path, Ok(Durability::DirectorySynced)).unwrap();
        after_sync(path, Ok(Durability::WrittenThrough)).unwrap();
        let failed = after_sync(path, Err(std::io::Error::other("disk gone")));
        assert_eq!(failed.unwrap_err().to_string(), "disk gone");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.json");
        testing::fail_directory_syncs(true);
        let failed = publish(&path, "two", false);
        let synced = sync_parent(&path);
        testing::fail_directory_syncs(false);
        let error = failed.unwrap_err();
        assert!(in_place(&error), "{error}");
        assert!(error.to_string().contains("in place"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        assert!(!in_place(&synced.unwrap_err()), "a bare sync isn't marked");
        assert!(!in_place(&std::io::Error::other("before the publish")));
        sync_parent(&path).unwrap();
    }
}
