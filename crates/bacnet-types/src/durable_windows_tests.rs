//! What only Windows does (#3078): the publish's move is written through,
//! never replaces in a creation, keeps the old file when it fails, and
//! reaches a path past the legacy length limit. A power loss itself can't
//! be tested here; these show the call is made and answered as the module
//! says.

use super::*;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::OpenOptionsExt as _;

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

/// A failed move whose file is still at its temporary name, or that failed
/// for want of that file, did not move it.
#[test]
fn only_an_emptied_temporary_name_counts_as_moved() {
    let dir = Scratch::new();
    let there = dir.0.join(".state.1.0.tmp");
    fs::write(&there, b"new").unwrap();
    let gone = dir.0.join(".state.1.1.tmp");
    let denied = io::Error::from(io::ErrorKind::PermissionDenied);
    let missing = io::Error::from(io::ErrorKind::NotFound);
    assert!(!moved_anyway(&denied, &there));
    assert!(moved_anyway(&denied, &gone));
    assert!(!moved_anyway(&missing, &gone));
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
