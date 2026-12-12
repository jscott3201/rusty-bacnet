//! The file backend of a BACnet/SC port's certificate storage (#2852,
//! design note §6.6): what a save leaves on disk, what a load takes, and
//! that a save the directory sync lost is a failed save.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use bacnet_types::durable::DirectorySync;
use bacnet_types::enums::ObjectType;
use bacnet_types::error::{Error, PersistenceErrorKind};
use bacnet_types::primitives::ObjectIdentifier;

use super::{FileScPortPersistence, ScPortPersistence, ScPortSnapshot};
use crate::snapshot::sc_port as format;

/// A directory of this test's own, removed when it drops.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let directory = std::env::temp_dir().join(format!(
            "rb-2852-sc-port-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        Self(directory)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The names in the directory.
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

fn port() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap()
}

fn snapshot(operational: &[u8]) -> ScPortSnapshot {
    ScPortSnapshot {
        operational_certificate: operational.to_vec(),
        issuer_certificates: [b"issuer".to_vec(), Vec::new()],
        direct_initiate: false,
        direct_accept: true,
    }
}

#[test]
fn nothing_saved_loads_as_none_and_a_save_loads_back() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    assert_eq!(store.path(), scratch.file("port"));
    assert_eq!(store.load(port()).unwrap(), None);

    store.save(port(), &snapshot(b"first")).unwrap();
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"first")));
    store.save(port(), &snapshot(b"second")).unwrap();
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"second")));
    // The file is the format's octets, and no temporary file is left.
    assert_eq!(
        fs::read(scratch.file("port")).unwrap(),
        format::encode(port(), &snapshot(b"second")).unwrap()
    );
    assert_eq!(scratch.names(), ["port"]);
}

#[test]
fn an_empty_path_is_refused() {
    let error = FileScPortPersistence::new("").unwrap_err();
    assert!(matches!(error, Error::InvalidConfig(_)), "{error}");
}

#[test]
fn a_save_creates_the_directory_it_needs() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("deeper/still/port")).unwrap();
    store.save(port(), &snapshot(b"first")).unwrap();
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"first")));
}

/// A lost directory sync fails the save: the rename may not survive a
/// power loss, and losing it would bring back what the save replaced.
#[test]
fn a_lost_directory_sync_fails_the_save() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    store.save(port(), &snapshot(b"served")).unwrap();

    let lost = |_: &Path| Err(io::Error::other("the directory sync was lost"));
    let error = store
        .save_synced_by(port(), &snapshot(b"new"), lost)
        .unwrap_err();
    assert!(
        error.to_string().contains("the directory sync was lost"),
        "{error}"
    );

    // The caller's roll-back, a save of what it serves, puts that back.
    store.save(port(), &snapshot(b"served")).unwrap();
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"served")));
    assert_eq!(scratch.names(), ["port"]);
}

/// A filesystem that cannot synchronize a directory can't make the save
/// durable either, so it fails the save too.
#[test]
fn a_directory_that_cannot_be_synchronized_fails_the_save() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    let unsupported = |_: &Path| {
        Ok(DirectorySync::Unsupported(io::Error::other(
            "no directory sync here",
        )))
    };
    let error = store
        .save_synced_by(port(), &snapshot(b"new"), unsupported)
        .unwrap_err();
    assert!(
        error.to_string().contains("no directory sync here"),
        "{error}"
    );
}

/// Windows has no directory sync std can reach: the save stands there.
#[test]
fn a_platform_without_a_directory_sync_saves() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    let none = |_: &Path| Ok(DirectorySync::NotOnThisPlatform);
    store
        .save_synced_by(port(), &snapshot(b"new"), none)
        .unwrap();
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"new")));
}

/// A save that fails before the new file is in place leaves the old file,
/// and no temporary file.
#[test]
fn a_save_that_cannot_be_written_leaves_the_old_file() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    store.save(port(), &snapshot(b"served")).unwrap();

    let too_large = snapshot(&vec![
        b'A';
        bacnet_types::sc_port::MAX_CERTIFICATE_PEM_OCTETS + 1
    ]);
    let error = store.save(port(), &too_large).unwrap_err();
    assert!(
        matches!(&error, Error::Persistence(refused)
            if refused.kind() == PersistenceErrorKind::RefusedOnEncode),
        "{error}"
    );
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"served")));
    assert_eq!(scratch.names(), ["port"]);
}

#[test]
fn a_damaged_file_is_an_error_that_names_the_file_never_an_empty_store() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    store.save(port(), &snapshot(b"served")).unwrap();

    let mut octets = fs::read(scratch.file("port")).unwrap();
    let last = octets.len() - 1;
    octets[last] ^= 0xFF;
    fs::write(scratch.file("port"), &octets).unwrap();
    let error = store.load(port()).unwrap_err();
    assert!(
        matches!(&error, Error::Persistence(refused)
            if refused.kind() == PersistenceErrorKind::Damaged),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains(&scratch.file("port").display().to_string()),
        "{error}"
    );

    // An empty file, and one of another version.
    fs::write(scratch.file("port"), b"").unwrap();
    assert!(store.load(port()).is_err());
    octets[..8].copy_from_slice(b"RBNSCP07");
    fs::write(scratch.file("port"), &octets).unwrap();
    let error = store.load(port()).unwrap_err();
    assert!(
        matches!(&error, Error::Persistence(refused)
            if refused.kind() == PersistenceErrorKind::UnknownVersion(7)),
        "{error}"
    );

    // A file past the format's size is refused without being read whole.
    fs::write(scratch.file("port"), vec![0u8; format::MAX_LEN + 4096]).unwrap();
    let error = store.load(port()).unwrap_err();
    assert!(
        matches!(&error, Error::Persistence(refused)
            if refused.kind() == PersistenceErrorKind::TooLarge),
        "{error}"
    );
}

#[test]
fn a_directory_at_the_path_is_an_error() {
    let scratch = Scratch::new();
    fs::create_dir(scratch.file("port")).unwrap();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    assert!(store.load(port()).is_err());
    assert!(store.save(port(), &snapshot(b"new")).is_err());
    assert!(scratch.file("port").is_dir());
}

/// Unix: the stored state is its owner's alone from its creation, whatever
/// the process's mask allows, and stays so when it replaces a file anyone
/// could write. Windows has no mode: the file takes its directory's
/// inherited permissions, which is the operator's to restrict.
#[cfg(unix)]
#[test]
fn the_file_is_its_owners_alone() {
    use std::os::unix::fs::PermissionsExt as _;
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    let mode = || {
        fs::metadata(scratch.file("port"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };

    store.save(port(), &snapshot(b"first")).unwrap();
    assert_eq!(mode(), 0o600);

    fs::set_permissions(scratch.file("port"), fs::Permissions::from_mode(0o666)).unwrap();
    store.save(port(), &snapshot(b"second")).unwrap();
    assert_eq!(mode(), 0o600);
}

/// Unix: a link at the path is never read through, so whoever can put a
/// link in the directory can't make the device load another file as its
/// trust; and a save replaces the link itself, leaving its target alone.
#[cfg(unix)]
#[test]
fn a_link_at_the_path_is_not_followed() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    // A sound file of the right port, somewhere else.
    let elsewhere = FileScPortPersistence::new(scratch.file("elsewhere")).unwrap();
    elsewhere.save(port(), &snapshot(b"theirs")).unwrap();
    let theirs = fs::read(scratch.file("elsewhere")).unwrap();

    std::os::unix::fs::symlink(scratch.file("elsewhere"), scratch.file("port")).unwrap();
    assert!(store.load(port()).is_err(), "a link must not load");
    // A link to nothing is not an empty store either.
    fs::remove_file(scratch.file("port")).unwrap();
    std::os::unix::fs::symlink(scratch.file("nothing"), scratch.file("port")).unwrap();
    assert!(
        store.load(port()).is_err(),
        "a dangling link must not load as empty"
    );

    fs::remove_file(scratch.file("port")).unwrap();
    std::os::unix::fs::symlink(scratch.file("elsewhere"), scratch.file("port")).unwrap();
    store.save(port(), &snapshot(b"ours")).unwrap();
    let saved = fs::symlink_metadata(scratch.file("port")).unwrap();
    assert!(saved.file_type().is_file(), "the save replaced the link");
    assert_eq!(fs::read(scratch.file("elsewhere")).unwrap(), theirs);
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"ours")));
}

/// Unix: a FIFO at the path is refused at once; opening it never waits for
/// a writer.
#[cfg(unix)]
#[test]
fn a_fifo_at_the_path_is_refused_without_waiting() {
    let scratch = Scratch::new();
    let path = scratch.file("port");
    let made = std::process::Command::new("mkfifo").arg(&path).status();
    assert!(made.is_ok_and(|status| status.success()), "mkfifo");
    let store = FileScPortPersistence::new(&path).unwrap();
    assert!(store.load(port()).is_err());
}

/// Windows: a link opens as the link, which is no regular file.
#[cfg(windows)]
#[test]
fn a_link_at_the_path_is_not_followed() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    let elsewhere = FileScPortPersistence::new(scratch.file("elsewhere")).unwrap();
    elsewhere.save(port(), &snapshot(b"theirs")).unwrap();
    // Making a link needs a privilege a test account may lack.
    if std::os::windows::fs::symlink_file(scratch.file("elsewhere"), scratch.file("port")).is_err()
    {
        return;
    }
    assert!(store.load(port()).is_err(), "a link must not load");
}
