//! How a publish's files are opened and what a failed lock or link on one
//! says, kept in one place because a durable log's files (`bacnet-objects`,
//! #2921) go by the same rules. [`host`](crate::host) lends them to it.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Whether a lock ([`File::try_lock`]) failed only because the filesystem
/// has no advisory locks (`ENOTSUP`, `EOPNOTSUPP`, `ENOSYS`, or what std
/// calls unsupported). Any other failure, such as `ENOLCK` from a lock
/// daemon that is down, or `EBADF` from a lock NFS won't take, says nothing
/// about the file. The stack's other lock file, a durable log's (#2921),
/// reads a failed lock by it too.
pub fn lock_unsupported(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Unsupported || errno_in(error, UNSUPPORTED_ERRNOS)
}

/// Whether a hard link (the last step on Unix of a publish with
/// [`Options::create_new`](crate::durable::Options::create_new))
/// failed only because the filesystem has none: FAT and exFAT answer
/// `EPERM` on Linux, and an unsupported errno elsewhere on Unix. Never
/// elsewhere: on Windows that step is a move, which needs no links, so no
/// failure of a creation there means the filesystem lacks them.
pub fn link_unsupported(error: &io::Error) -> bool {
    #[cfg(unix)]
    return lock_unsupported(error) || errno_in(error, &[libc::EPERM]);
    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

/// The errnos that say a filesystem can't do what was asked.
#[cfg(unix)]
const UNSUPPORTED_ERRNOS: &[i32] = &[libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS];
#[cfg(not(unix))]
const UNSUPPORTED_ERRNOS: &[i32] = &[];

fn errno_in(error: &io::Error, errnos: &[i32]) -> bool {
    error
        .raw_os_error()
        .is_some_and(|errno| errnos.contains(&errno))
}

/// Make `options` open the file at a path as itself: not through a link,
/// without waiting on a FIFO, and never as a controlling terminal. On
/// Windows a link then opens as the link, so the caller checks that what
/// it got is a regular file.
pub(crate) fn no_follow(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // FILE_FLAG_OPEN_REPARSE_POINT: a link opens as itself.
        options.custom_flags(0x0020_0000);
    }
    options
}

/// The file at `path`, opened as `options` say and as itself, for reading
/// and writing its contents: never through a link, which opens as the link
/// (Windows) or not at all (Unix), so the caller checks that what it got
/// is a regular file. On Windows a file can be a reparse point without
/// being a link (deduplicated, compressed by the system, a cloud file's
/// placeholder), and opened as itself it would be its stub: such a file is
/// opened again the ordinary way. Between the two opens the name could be
/// given to a link, which std has no means to rule out. `options` must not
/// truncate.
pub fn open_as_itself(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    let file = no_follow(options).open(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
        /// FILE_ATTRIBUTE_REPARSE_POINT.
        const REPARSE_POINT: u32 = 0x0400;
        let found = file.metadata()?;
        // std calls symbolic links and junctions links; any other
        // reparse point is a file with its data somewhere else.
        if !found.file_type().is_symlink() && found.file_attributes() & REPARSE_POINT != 0 {
            drop(file);
            return options.custom_flags(0).open(path);
        }
    }
    Ok(file)
}
