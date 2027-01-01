//! An exclusive advisory lock on a profile workspace's ledger, so two
//! sessions on one profile (two terminals, say) can't both change it.
//!
//! The lock is `std::fs::File::try_lock` on `ledger.lock`: `flock` on Unix
//! and `LockFileEx` on Windows. The holder writes its front end and process
//! id into the file (`tui 4242`); another process reads them to say who
//! holds the lock, `bacnet tui (pid 4242)`, where the platform lets it read
//! a locked file (Windows does not).
//!
//! Beside it, `serving.lock` marks a profile served (#2979), by one front
//! end at a time (#3038). A TUI session and `bacnet mcp serve` hold it
//! exclusive ([`serving`]) from before they build the profile's transport
//! until it has stopped, since that transport, the profile's own address or
//! identity on the network, is up all that time, idle or not, and a second
//! one would contend for it (on BACnet/SC each would drop the other's hub
//! connection in turn; on B/IP the second bind fails). A one-shot write,
//! which builds that same transport, holds it too, so it is refused beside
//! either and neither starts while it runs. A server takes `ledger.lock`
//! only for each write and a TUI that lost it holds none, so the marker is
//! a file of its own. Its holder names itself in it as in `ledger.lock`.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read as _, Write as _};
use std::path::Path;

use super::FrontEnd;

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
    let mut file = open(&path)?;
    match file.try_lock() {
        Ok(()) => {
            sign(&mut file, front_end);
            Ok(WorkspaceLock { _file: file })
        }
        Err(TryLockError::WouldBlock) => Err(match read_holder(&file) {
            Some((front_end, pid)) => {
                format!("this profile's ledger is in use by bacnet {front_end} (pid {pid})")
            }
            None => "this profile's ledger is in use by another bacnet process".into(),
        }),
        Err(TryLockError::Error(error)) => Err(format!("cannot lock {}: {error}", path.display())),
    }
}

/// The marker the one front end serving the profile holds for its run.
pub const SERVING: &str = "serving.lock";

/// A hold on a workspace's serving marker ([`serving`]); dropping it lets
/// go.
#[derive(Debug)]
pub struct Marker {
    _file: File,
}

/// Serve `workspace`'s profile as `front_end`, and no other front end, for
/// as long as the hold lives: a TUI session and `bacnet mcp serve` from
/// before they build its transport until that has stopped, a one-shot
/// write (`cli`) for the whole command. Another that asks meanwhile is
/// refused, told which front end holds it and its process id, or on
/// Windows, which can't read a locked file, only that another bacnet
/// process does. The holder's own desks (the TUI's for its session, the
/// server's for each write) open beside it without asking.
pub fn serving(workspace: &Path, front_end: &FrontEnd) -> Result<Marker, String> {
    let path = workspace.join(SERVING);
    let mut file = open(&path)?;
    match file.try_lock() {
        Ok(()) => {
            sign(&mut file, front_end.name());
            Ok(Marker { _file: file })
        }
        Err(TryLockError::WouldBlock) => {
            let holder = match read_holder(&file) {
                Some((front_end, pid)) => format!("{} (pid {pid})", described(&front_end)),
                None => {
                    "another bacnet process (a TUI session, bacnet mcp serve or a one-shot write)"
                        .into()
                }
            };
            Err(format!(
                "this profile is served by {holder}, with the profile's own transport (it holds \
                 {}); try again once that ends",
                path.display()
            ))
        }
        Err(TryLockError::Error(error)) => Err(format!("cannot lock {}: {error}", path.display())),
    }
}

/// A front end, named in a refusal by what was run to start it.
fn described(front_end: &str) -> String {
    match front_end {
        "tui" => "bacnet tui".into(),
        "mcp" => "bacnet mcp serve".into(),
        "cli" => "a one-shot bacnet write".into(),
        other => format!("bacnet {other}"),
    }
}

/// The lock file at `path`, opened (made if missing, never cut short). Its
/// holder rewrites it, so on Unix it is never opened through a symbolic
/// link, which the front ends never make (one there was planted), and a
/// new one is owner-only, as the MCP listener's lock is. The audit log's
/// lock file is opened so too.
pub(super) fn open(path: &Path) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path).map_err(|error| {
        // Linux and macOS say ELOOP for a link refused so; the BSDs say
        // otherwise, and there it reads as a failed open, still unfollowed.
        #[cfg(unix)]
        {
            if error.raw_os_error() == Some(libc::ELOOP) {
                return format!(
                    "cannot open {}: it is a symbolic link, which a lock file never is",
                    path.display()
                );
            }
        }
        format!("cannot open {}: {error}", path.display())
    })
}

/// Write `front_end` and this process's id into the lock `file` just taken.
/// Best effort: it only helps the message another process shows.
fn sign(file: &mut File, front_end: &str) {
    let _ = file
        .set_len(0)
        .and_then(|()| write!(file, "{front_end} {}", std::process::id()))
        .and_then(|()| file.flush());
}

/// The most of a lock file a refusal reads: what a front end writes
/// (`tui 4242`) is far shorter, so nothing it wrote is cut.
const HOLDER_BYTES: u64 = 64;

/// The front end and process id the lock `file` names, read through the
/// handle just opened, where it can be read: not on Windows while another
/// process holds it.
fn read_holder(file: &File) -> Option<(String, u32)> {
    let mut text = String::new();
    file.take(HOLDER_BYTES).read_to_string(&mut text).ok()?;
    holder(&text)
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
#[path = "lock_tests.rs"]
mod tests;
