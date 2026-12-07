//! An exclusive advisory lock on a profile workspace's ledger, so two
//! sessions on one profile (two terminals, say) can't both change it.
//!
//! The lock is `std::fs::File::try_lock` on `ledger.lock`: `flock` on Unix
//! and `LockFileEx` on Windows. The holder writes its front end and process
//! id into the file (`tui 4242`); another process reads them to say who
//! holds the lock, `bacnet tui (pid 4242)`, where the platform lets it read
//! a locked file (Windows does not).
//!
//! Beside it, `serving.lock` marks a profile served (#2979): a TUI session
//! and `bacnet mcp serve` hold it shared from before they build the
//! profile's transport until it has stopped, since that transport, the
//! profile's own address or identity on the network, is up all that time,
//! idle or not, while a server takes `ledger.lock` only for each write and
//! a TUI that lost it holds none. A one-shot write, which builds that same
//! transport, takes it exclusive ([`alone`]) and so is refused meanwhile.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// The lock file in the workspace.
pub const FILE: &str = "ledger.lock";

/// The held lock; dropping it releases the lock.
#[derive(Debug)]
pub struct WorkspaceLock {
    _file: File,
}

/// Take the workspace's lock for `front_end` (`tui`, later `mcp`), or say
/// who holds it.
pub fn lock(workspace: &Path, front_end: &str) -> Result<WorkspaceLock, String> {
    let path = workspace.join(FILE);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => {
            // Best effort: it only helps the message another process shows.
            let _ = file
                .set_len(0)
                .and_then(|()| write!(file, "{front_end} {}", std::process::id()))
                .and_then(|()| file.flush());
            Ok(WorkspaceLock { _file: file })
        }
        Err(TryLockError::WouldBlock) => {
            let holder = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| holder(&text));
            Err(match holder {
                Some((front_end, pid)) => {
                    format!("this profile's ledger is in use by bacnet {front_end} (pid {pid})")
                }
                None => "this profile's ledger is in use by another bacnet process".into(),
            })
        }
        Err(TryLockError::Error(error)) => Err(format!("cannot lock {}: {error}", path.display())),
    }
}

/// The marker a server on the profile holds, shared, for its whole run.
pub const SERVING: &str = "serving.lock";

/// A hold on a workspace's serving marker, shared ([`serving`]) or
/// exclusive ([`alone`]); dropping it lets go.
#[derive(Debug)]
pub struct Marker {
    _file: File,
}

/// Mark `workspace`'s profile served for as long as the hold lives, as a
/// TUI session and `bacnet mcp serve` do from before they build its
/// transport until it has stopped. Any number hold it at once, and the
/// TUI's and the server's desks open beside it; only a one-shot write that
/// has the profile to itself ([`alone`]) refuses it.
pub fn serving(workspace: &Path) -> Result<Marker, String> {
    let (file, path) = marker(workspace)?;
    match file.try_lock_shared() {
        Ok(()) => Ok(Marker { _file: file }),
        Err(TryLockError::WouldBlock) => Err(format!(
            "a one-shot bacnet write is running on this profile (it holds {}); try again once it \
             ends",
            path.display()
        )),
        Err(TryLockError::Error(error)) => Err(format!("cannot lock {}: {error}", path.display())),
    }
}

/// Have `workspace`'s profile to itself for as long as the hold lives, as
/// a one-shot write does: the transport it builds is the profile's own,
/// which a session on the profile ([`serving`]) has up, idle or not.
pub fn alone(workspace: &Path) -> Result<Marker, String> {
    let (file, path) = marker(workspace)?;
    match file.try_lock() {
        Ok(()) => Ok(Marker { _file: file }),
        Err(TryLockError::WouldBlock) => Err(format!(
            "a bacnet TUI or MCP server is connected on this profile, idle or not, with the \
             profile's own transport (it holds {}); end that session first",
            path.display()
        )),
        Err(TryLockError::Error(error)) => Err(format!("cannot lock {}: {error}", path.display())),
    }
}

/// The serving marker in `workspace`, opened (made if missing).
fn marker(workspace: &Path) -> Result<(File, PathBuf), String> {
    let path = workspace.join(SERVING);
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map(|file| (file, path.clone()))
        .map_err(|e| format!("cannot open {}: {e}", path.display()))
}

/// The front end and process id a lock file names: `tui 4242`, or a bare
/// id, which earlier releases wrote and only the TUI took.
fn holder(text: &str) -> Option<(String, u32)> {
    let mut words = text.split_whitespace();
    let (front_end, pid) = match (words.next()?, words.next(), words.next()) {
        (pid, None, None) => ("tui", pid),
        (front_end, Some(pid), None) => (front_end, pid),
        _ => return None,
    };
    let valid = !front_end.is_empty()
        && front_end
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch == '-');
    valid
        .then(|| pid.parse().ok())
        .flatten()
        .map(|pid| (front_end.to_string(), pid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_holder_is_refused_until_the_first_lets_go() {
        let dir = tempfile::tempdir().unwrap();
        let first = lock(dir.path(), "tui").unwrap();
        let refused = lock(dir.path(), "mcp").unwrap_err();
        assert!(refused.contains("in use"), "{refused}");
        // Windows does not let another handle read a locked file.
        #[cfg(unix)]
        assert!(
            refused.contains(&format!("bacnet tui (pid {})", std::process::id())),
            "{refused}"
        );
        drop(first);
        lock(dir.path(), "mcp").unwrap();
    }

    /// Servers share the marker; a one-shot write is refused while any
    /// holds it, and a server while the write has it, until each lets go.
    #[test]
    fn servers_share_the_marker_and_a_one_shot_has_it_alone() {
        let dir = tempfile::tempdir().unwrap();
        let first = serving(dir.path()).unwrap();
        let second = serving(dir.path()).unwrap();
        let refused = alone(dir.path()).unwrap_err();
        assert!(refused.contains("connected on this profile"), "{refused}");
        drop(first);
        assert!(alone(dir.path()).is_err(), "one server still holds it");
        drop(second);
        let write = alone(dir.path()).unwrap();
        let refused = serving(dir.path()).unwrap_err();
        assert!(refused.contains("one-shot bacnet write"), "{refused}");
        assert!(alone(dir.path()).is_err(), "one write at a time");
        drop(write);
        serving(dir.path()).unwrap();
    }

    #[test]
    fn the_holder_is_read_back() {
        assert_eq!(holder("tui 42\n"), Some(("tui".into(), 42)));
        assert_eq!(holder("mcp 7"), Some(("mcp".into(), 7)));
        assert_eq!(
            holder("42"),
            Some(("tui".into(), 42)),
            "an earlier release's file"
        );
        assert_eq!(holder(""), None);
        assert_eq!(holder("tui"), None);
        assert_eq!(holder("TUI 42"), None);
        assert_eq!(holder("tui 42 extra"), None);
    }
}
