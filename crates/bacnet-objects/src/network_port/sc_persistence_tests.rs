//! The file backend of a BACnet/SC port's certificate storage (#2852,
//! design note §6.6): what a save leaves on disk, what a load takes, and
//! that a save the directory sync lost is a failed save.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use bacnet_types::durable::Durability;
use bacnet_types::enums::ObjectType;
use bacnet_types::error::{Error, PersistenceErrorKind, Refusal};
use bacnet_types::primitives::ObjectIdentifier;

use super::{
    FileScPortPersistence, ScPortOrigin, ScPortPersistence, ScPortSaveError, ScPortSnapshot,
};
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
        // Whatever the process's mask leaves: the store refuses a
        // directory its group or others can write to.
        #[cfg(unix)]
        set_mode(&directory, 0o700);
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

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn refused_with(error: &Error, text: &str) -> bool {
    matches!(error, Error::InvalidConfig(_)) && error.to_string().contains(text)
}

/// A save as the platform makes it: a synchronized directory on Unix, a
/// rename written through on Windows (#3078).
fn save(store: &FileScPortPersistence, snapshot: &ScPortSnapshot) -> Result<(), ScPortSaveError> {
    store.save(port(), snapshot)
}

fn port() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap()
}

fn snapshot(operational: &[u8]) -> ScPortSnapshot {
    ScPortSnapshot {
        certificates_origin: ScPortOrigin::Changed,
        operational_certificate: operational.to_vec(),
        issuer_certificates: [b"issuer".to_vec(), Vec::new()],
        settings_origin: ScPortOrigin::Configured,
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

    save(&store, &snapshot(b"first")).unwrap();
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"first")));
    save(&store, &snapshot(b"second")).unwrap();
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"second")));
    // The file is the format's octets, and no temporary file is left.
    assert_eq!(
        fs::read(scratch.file("port")).unwrap(),
        format::encode(port(), &snapshot(b"second")).unwrap()
    );
    assert_eq!(scratch.names(), ["port"]);
}

#[test]
fn an_empty_path_and_one_that_names_no_file_are_refused() {
    for path in ["", "/", "state/.."] {
        let error = FileScPortPersistence::new(path).unwrap_err();
        assert!(
            matches!(error, Error::InvalidConfig(_)),
            "{path:?}: {error}"
        );
    }
}

/// The certificates are public, but a log line that prints a snapshot
/// should not carry kilobytes of them: lengths and settings only.
#[test]
fn debug_output_gives_lengths_not_certificates() {
    let saved = ScPortSnapshot::new(
        ScPortOrigin::Configured,
        b"OPERATIONAL-TEXT".to_vec(),
        [b"ISSUER-TEXT".to_vec(), Vec::new()],
        ScPortOrigin::Changed,
        true,
        false,
    );
    let text = format!("{saved:?} {saved:#?}");
    assert!(!text.contains("TEXT"), "{text}");
    // No list of octets either.
    assert!(!text.contains("79"), "{text}");
    assert_eq!(
        format!("{saved:?}"),
        "ScPortSnapshot { certificates_origin: Configured, operational_certificate_octets: 16, \
         issuer_certificate_octets: [11, 0], settings_origin: Changed, direct_initiate: true, \
         direct_accept: false }"
    );
}

/// The reason of a save that storage said it can never make durable.
fn never(saved: Result<(), ScPortSaveError>) -> String {
    match saved {
        Err(ScPortSaveError::NeverDurable(why)) => why.to_string(),
        other => panic!("{other:?}"),
    }
}

/// The error of a save that failed, and that another may not.
fn failed(saved: Result<(), ScPortSaveError>) -> Error {
    match saved {
        Err(ScPortSaveError::Failed(error)) => error,
        other => panic!("{other:?}"),
    }
}

/// The one decision about durability: only a synchronized directory, or a
/// rename written through (Windows), is durable. A filesystem that can't
/// synchronize a directory never will be, and neither will a platform with
/// no step that makes a name durable: each says so, with the cause.
#[test]
fn only_a_durable_name_counts_as_saved() {
    use super::file::durable;
    assert!(durable(Durability::DirectorySynced).is_ok());
    assert!(durable(Durability::WrittenThrough).is_ok());
    let why = never(durable(Durability::NotOnThisPlatform));
    assert!(why.contains("on this platform"), "{why}");
    let unsupported = Durability::Unsupported(io::Error::other("no sync"));
    let why = never(durable(unsupported));
    assert!(
        why.contains("can't synchronize a directory: no sync"),
        "{why}"
    );
}

/// Both cases say what happened, and a request that the save was made for
/// is refused with the storage's own error where there is one.
#[test]
fn a_failed_save_keeps_its_error_and_storage_that_never_can_its_reason() {
    let error = ScPortSaveError::from(io::Error::other("the disk is full"));
    assert_eq!(error.to_string(), "transport error: the disk is full");
    assert!(matches!(Error::from(error), Error::Transport(_)));
    let error = ScPortSaveError::NeverDurable(Refusal::new("the medium is a ROM"));
    assert_eq!(
        error.to_string(),
        "no save here can be made durable: the medium is a ROM"
    );
    let error = Error::from(error);
    assert!(refused_with(&error, "the medium is a ROM"), "{error}");
}

#[test]
fn a_save_creates_the_directory_it_needs() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("deeper/still/port")).unwrap();
    save(&store, &snapshot(b"first")).unwrap();
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"first")));
    // Unix: each directory it made is its owner's alone.
    #[cfg(unix)]
    for made in ["deeper", "deeper/still"] {
        assert_eq!(mode(&scratch.file(made)), 0o700, "{made}");
    }
}

/// A lost directory sync fails the save: the rename may not survive a
/// power loss, and losing it would bring back what the save replaced. The
/// directory can be synchronized, so the next save may do it.
#[test]
fn a_lost_directory_sync_fails_the_save() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    save(&store, &snapshot(b"served")).unwrap();

    let lost = |_: &Path| Err(io::Error::other("the directory sync was lost"));
    let error = failed(store.save_synced_by(port(), &snapshot(b"new"), lost));
    assert!(
        error.to_string().contains("the directory sync was lost"),
        "{error}"
    );

    // The caller's roll-back, a save of what it serves, puts that back.
    save(&store, &snapshot(b"served")).unwrap();
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"served")));
    assert_eq!(scratch.names(), ["port"]);
}

/// A filesystem that cannot synchronize a directory can't make any save
/// durable, so the save says that of the storage.
#[test]
fn a_directory_that_cannot_be_synchronized_fails_the_save() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    let unsupported = |_: &Path| {
        Ok(Durability::Unsupported(io::Error::other(
            "no directory sync here",
        )))
    };
    let why = never(store.save_synced_by(port(), &snapshot(b"new"), unsupported));
    assert!(why.contains("no directory sync here"), "{why}");
}

/// A platform with no step that makes a name durable (neither Unix nor
/// Windows) can't make any save durable either, and says so too.
#[test]
fn a_platform_without_a_durable_rename_fails_the_save() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    let none = |_: &Path| Ok(Durability::NotOnThisPlatform);
    let why = never(store.save_synced_by(port(), &snapshot(b"new"), none));
    assert!(why.contains("on this platform"), "{why}");
}

/// Windows (#3078): the backend's own save is durable, its rename written
/// through, and creates the directory it needs.
#[cfg(windows)]
#[test]
fn a_save_is_written_through() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("deeper/port")).unwrap();
    store.save(port(), &snapshot(b"new")).unwrap();
    assert_eq!(scratch.names(), ["deeper"]);
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"new")));
}

/// Windows: a file another process holds open, shared with nobody, can't
/// be replaced. That save fails for now, not for good, and the file the
/// device serves stays.
#[cfg(windows)]
#[test]
fn a_held_file_fails_the_save_and_stays() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    save(&store, &snapshot(b"served")).unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(scratch.file("port"))
        .unwrap();
    failed(save(&store, &snapshot(b"new")));
    drop(held);
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"served")));
    assert_eq!(scratch.names(), ["port"]);
}

/// A save that fails before the new file is in place leaves the old file,
/// and no temporary file.
#[test]
fn a_save_that_cannot_be_written_leaves_the_old_file() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    save(&store, &snapshot(b"served")).unwrap();

    let too_large = snapshot(&vec![
        b'A';
        bacnet_types::sc_port::MAX_CERTIFICATE_PEM_OCTETS + 1
    ]);
    let error = failed(save(&store, &too_large));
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
    save(&store, &snapshot(b"served")).unwrap();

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
    assert!(save(&store, &snapshot(b"new")).is_err());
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

    save(&store, &snapshot(b"first")).unwrap();
    assert_eq!(mode(), 0o600);

    fs::set_permissions(scratch.file("port"), fs::Permissions::from_mode(0o666)).unwrap();
    save(&store, &snapshot(b"second")).unwrap();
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
    save(&elsewhere, &snapshot(b"theirs")).unwrap();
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
    save(&store, &snapshot(b"ours")).unwrap();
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
    save(&elsewhere, &snapshot(b"theirs")).unwrap();
    // Making a link needs a privilege a test account may lack.
    if std::os::windows::fs::symlink_file(scratch.file("elsewhere"), scratch.file("port")).is_err()
    {
        return;
    }
    assert!(store.load(port()).is_err(), "a link must not load");
}

/// Unix: whoever can write the file chooses the device's trust anchors, so
/// a file its group or others can write to is refused, never loaded. A
/// save puts a file of the owner's alone in its place. Windows has no
/// mode: the directory's access control list is the operator's to keep.
#[cfg(unix)]
#[test]
fn a_file_others_can_write_is_refused() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    save(&store, &snapshot(b"served")).unwrap();

    for open in [0o620, 0o602, 0o666] {
        set_mode(&scratch.file("port"), open);
        let error = store.load(port()).unwrap_err();
        assert!(
            refused_with(&error, "must be writable by its owner alone"),
            "{open:o}: {error}"
        );
        assert!(error.to_string().contains("port"), "{error}");
    }
    // Readable by others is fine: the contents are public.
    set_mode(&scratch.file("port"), 0o644);
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"served")));

    set_mode(&scratch.file("port"), 0o666);
    save(&store, &snapshot(b"again")).unwrap();
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"again")));
}

/// Unix: whoever can write the directory can replace the file, so a
/// directory its group or others can write to is refused by a load (also
/// when it holds no file: an attacker's removal must not read as "nothing
/// saved") and by a save, which then writes nothing.
#[cfg(unix)]
#[test]
fn a_directory_others_can_write_is_refused() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    let text = "must be in a directory only its owner can write to";

    for open in [0o770, 0o702, 0o1777] {
        set_mode(&scratch.0, open);
        let error = store.load(port()).unwrap_err();
        assert!(refused_with(&error, text), "{open:o}, no file: {error}");
        // The mode can be put right, so another save may succeed.
        let error = failed(save(&store, &snapshot(b"new")));
        assert!(refused_with(&error, text), "{open:o}, save: {error}");
        assert!(scratch.names().is_empty(), "{open:o}: a refused save wrote");
    }

    set_mode(&scratch.0, 0o700);
    save(&store, &snapshot(b"served")).unwrap();
    set_mode(&scratch.0, 0o770);
    let error = store.load(port()).unwrap_err();
    assert!(refused_with(&error, text), "with a file: {error}");
    // Readable and searchable by others is fine.
    set_mode(&scratch.0, 0o755);
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"served")));
    set_mode(&scratch.0, 0o700);
}

/// Unix: a directory that is not there holds nothing; that is the first
/// start, before any save.
#[cfg(unix)]
#[test]
fn a_directory_that_is_not_there_holds_nothing() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("absent/port")).unwrap();
    assert_eq!(store.load(port()).unwrap(), None);
    assert!(!scratch.file("absent").exists(), "a load makes nothing");
}

/// Unix: a file of another user is refused. The test has no second user to
/// give a file to, so it reads one of root's (`/etc/passwd`, in root's
/// directory, which passes) and is skipped when it runs as root itself.
#[cfg(unix)]
#[test]
fn a_file_of_another_user_is_refused() {
    use std::os::unix::fs::MetadataExt as _;
    let scratch = Scratch::new();
    let me = fs::metadata(&scratch.0).unwrap().uid();
    let theirs = Path::new("/etc/passwd");
    let Ok(metadata) = fs::metadata(theirs) else {
        return;
    };
    if me == 0 || metadata.uid() == me {
        return;
    }
    let store = FileScPortPersistence::new(theirs).unwrap();
    let error = store.load(port()).unwrap_err();
    assert!(
        refused_with(&error, "must belong to the user the device runs as"),
        "{error}"
    );
}

/// Unix: the two rules on their own, for the owners a test can't make.
#[cfg(unix)]
#[test]
fn the_owner_and_mode_rules() {
    use super::file::unix::{directory_fault, file_fault};
    const ME: u32 = 501;
    const OTHER: u32 = 502;

    // A directory: its owner's alone to write, and mine or root's.
    assert_eq!(directory_fault(0o40700, ME, ME), None);
    assert_eq!(directory_fault(0o40755, ME, ME), None);
    assert_eq!(directory_fault(0o40755, 0, ME), None);
    assert_eq!(directory_fault(0o40700, 0, 0), None);
    for open in [0o40775, 0o40757, 0o41777, 0o40720, 0o40702] {
        assert!(directory_fault(open, ME, ME).is_some(), "{open:o}");
        assert!(directory_fault(open, 0, ME).is_some(), "{open:o}, root's");
    }
    assert!(directory_fault(0o40700, OTHER, ME).is_some());
    assert!(directory_fault(0o40700, ME, 0).is_some(), "root reads mine");

    // A file: regular, mine (root's is not mine), its owner's to write.
    assert_eq!(file_fault(true, 0o100600, ME, ME), None);
    assert_eq!(file_fault(true, 0o100644, ME, ME), None);
    assert_eq!(file_fault(true, 0o100400, 0, 0), None);
    assert!(file_fault(false, 0o600, ME, ME).is_some());
    assert!(file_fault(true, 0o100600, OTHER, ME).is_some());
    assert!(file_fault(true, 0o100600, 0, ME).is_some());
    assert!(file_fault(true, 0o100600, ME, 0).is_some());
    for open in [0o100620, 0o100602, 0o100666] {
        assert!(file_fault(true, open, ME, ME).is_some(), "{open:o}");
    }
}

fn second_port() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap()
}

/// A save through the store as `save` makes one, for `port`.
fn save_for(store: &FileScPortPersistence, port: ObjectIdentifier, operational: &[u8]) {
    let synced = |_: &Path| Ok(Durability::DirectorySynced);
    store
        .save_synced_by(port, &snapshot(operational), synced)
        .unwrap();
}

/// `new`'s file serves one port: the first that loads or saves through
/// it. A second port is refused, saying to give it a file of its own,
/// and once given one each port loads back only its own state. A path or
/// a port named twice is refused.
#[test]
fn a_second_port_is_given_a_file_of_its_own() {
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    save_for(&store, port(), b"third");
    for refused in [
        store.load(second_port()).unwrap_err(),
        failed(store.save_synced_by(second_port(), &snapshot(b"x"), |_| {
            Ok(Durability::DirectorySynced)
        })),
    ] {
        assert!(refused_with(&refused, "with_port"), "{refused}");
    }
    let named = store
        .clone()
        .with_port(second_port(), scratch.file("port-2"));
    let store = named.unwrap();
    assert_eq!(store.path_of(second_port()), scratch.file("port-2"));
    assert_eq!(store.load(second_port()).unwrap(), None);
    save_for(&store, second_port(), b"second");
    assert_eq!(
        store.load(second_port()).unwrap(),
        Some(snapshot(b"second"))
    );
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"third")));
    assert_eq!(scratch.names(), ["port", "port-2"]);

    let other = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 4).unwrap();
    let shared = store.clone().with_port(other, scratch.file("port-2"));
    assert!(refused_with(&shared.unwrap_err(), "another port"));
    // Another spelling of the same file is the same file.
    fs::create_dir(scratch.file("sub")).unwrap();
    for spelled in [
        scratch.0.join(".").join("port-2"),
        scratch.0.join("sub").join("..").join("port-2"),
    ] {
        let shared = store.clone().with_port(other, &spelled);
        assert!(
            refused_with(&shared.unwrap_err(), "another port"),
            "{spelled:?}"
        );
    }
    let twice = store.with_port(second_port(), scratch.file("port-4"));
    assert!(refused_with(&twice.unwrap_err(), "one file"));
}

/// Each file's lock is held across its save: a second save for the same
/// port, through a clone, waits for the first to end, while a save for
/// the other port, on its own file, goes ahead.
#[test]
fn each_port_s_file_has_a_lock_of_its_own() {
    use std::sync::mpsc;
    use std::time::Duration;
    let scratch = Scratch::new();
    let store = FileScPortPersistence::new(scratch.file("port")).unwrap();
    let store = store
        .with_port(second_port(), scratch.file("port-2"))
        .unwrap();
    let in_the_save = |port: ObjectIdentifier| {
        let (done, ended) = mpsc::channel();
        let store = store.clone();
        std::thread::spawn(move || {
            save_for(&store, port, b"behind");
            done.send(()).unwrap();
        });
        ended
    };
    let mut waiting = None;
    let held = |_: &Path| {
        let other = in_the_save(second_port());
        other
            .recv_timeout(Duration::from_secs(10))
            .expect("the other port's save waited");
        let same = in_the_save(port());
        let started = same.recv_timeout(Duration::from_millis(200));
        assert!(
            started.is_err(),
            "a second save of the port overlapped the first"
        );
        waiting = Some(same);
        Ok(Durability::DirectorySynced)
    };
    store
        .save_synced_by(port(), &snapshot(b"first"), held)
        .unwrap();
    let waiting = waiting.unwrap();
    waiting
        .recv_timeout(Duration::from_secs(10))
        .expect("the second save ran");
    assert_eq!(store.load(port()).unwrap(), Some(snapshot(b"behind")));
}
