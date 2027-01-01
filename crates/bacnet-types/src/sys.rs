//! The crate's one operating-system call, and the only module in
//! `bacnet-types` allowed to use `unsafe` (#3078): Windows' `MoveFileExW`,
//! asked to write the move through to the disk, which [`crate::durable`]
//! puts a file in place with there.
//!
//! The crate denies `unsafe_code`; this module's inner
//! `#![allow(unsafe_code)]` is its only exception, built only for Windows
//! with the `std` feature. Clippy's `undocumented_unsafe_blocks` still
//! applies inside it. The crate's `unsafe_stays_in_sys` test fails on any
//! `unsafe` token or unsafe-code allow anywhere else.

#![allow(unsafe_code)]

use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

/// Move the file at `from` to `to`, in one step, returning only once the
/// move is on the disk (`MOVEFILE_WRITE_THROUGH`). With `replace` a file at
/// `to` is replaced (`MOVEFILE_REPLACE_EXISTING`); without it the move
/// fails if anything has that name. A path holding a NUL is refused as
/// [`io::ErrorKind::InvalidInput`] before the call.
pub(crate) fn move_written_through(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    let from = wide(from)?;
    let to = wide(to)?;
    let flags = if replace {
        MOVEFILE_WRITE_THROUGH | MOVEFILE_REPLACE_EXISTING
    } else {
        MOVEFILE_WRITE_THROUGH
    };
    // SAFETY: `wide` returns each name as UTF-16 ending in its only NUL, and
    // both vectors live, unchanged, until the call returns. MoveFileExW only
    // reads the two strings and keeps no pointer to either.
    let moved = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) };
    if moved == 0 {
        // GetLastError, read before anything else can change it.
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `path` as a Windows call takes it: UTF-16 ending in its only NUL. A
/// path that has a `\\?\` or `\??\` prefix already, or that is absolute
/// and, with its NUL, shorter than [`LEGACY_MAX_PATH`], goes as it is. Any
/// other is made absolute (`GetFullPathNameW`, through std), and if that
/// is not shorter, given the `\\?\` prefix (`\\?\UNC\` for a share).
/// Both forms name the same file; the prefix lifts the limit, so a long
/// path std's own file calls reach is reached here too.
pub(crate) fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a path passed to Windows cannot hold a NUL",
        ));
    }
    let mut wide = if verbatim(&units) || (units.len() + 1 < LEGACY_MAX_PATH && absolute(&units)) {
        units
    } else {
        // GetFullPathNameW, through std: absolute, with `.` and `..` gone
        // and every `/` made `\`, which a `\\?\` path must already be.
        let full: Vec<u16> = std::path::absolute(path)?
            .as_os_str()
            .encode_wide()
            .collect();
        if full.len() + 1 < LEGACY_MAX_PATH {
            full
        } else {
            with_long_prefix(full)
        }
    };
    wide.push(0);
    Ok(wide)
}

/// The length, in UTF-16 units with the NUL, from which std gives a path
/// the `\\?\` prefix: the strictest of the legacy limits (CreateDirectoryW's
/// 248, below MAX_PATH's 260).
const LEGACY_MAX_PATH: usize = 248;

const SEP: u16 = b'\\' as u16;
const ALT_SEP: u16 = b'/' as u16;
const QUERY: u16 = b'?' as u16;
const DOT: u16 = b'.' as u16;
const COLON: u16 = b':' as u16;
/// `\\?\`
const VERBATIM: [u16; 4] = [SEP, SEP, QUERY, SEP];
/// `\??\`
const NT: [u16; 4] = [SEP, QUERY, QUERY, SEP];
/// `\\?\UNC\`
const UNC: [u16; 8] = [
    SEP,
    SEP,
    QUERY,
    SEP,
    b'U' as u16,
    b'N' as u16,
    b'C' as u16,
    SEP,
];

/// Whether `units` already bypass the legacy limit.
fn verbatim(units: &[u16]) -> bool {
    units.starts_with(&VERBATIM) || units.starts_with(&NT)
}

/// Whether `units` name a drive's root (`C:\`) or a share (`\\server`):
/// absolute, so Windows resolves them against nothing else.
fn absolute(units: &[u16]) -> bool {
    matches!(
        units,
        [drive, COLON, SEP | ALT_SEP, ..] if *drive != SEP && *drive != ALT_SEP
    ) || matches!(units, [SEP | ALT_SEP, SEP | ALT_SEP, ..])
}

/// The absolute, normalized path `full` with the prefix that lifts the
/// legacy limit: `C:\x` becomes `\\?\C:\x`, `\\server\share` becomes
/// `\\?\UNC\server\share` and `\\.\x` becomes `\\?\x`.
fn with_long_prefix(full: Vec<u16>) -> Vec<u16> {
    let all = full.as_slice();
    let (prefix, rest): (&[u16], &[u16]) = match all {
        [_, COLON, SEP, ..] => (&VERBATIM, all),
        [SEP, SEP, DOT, SEP, rest @ ..] => (&VERBATIM, rest),
        [SEP, SEP, QUERY, SEP, ..] | [SEP, QUERY, QUERY, SEP, ..] => (&[], all),
        [SEP, SEP, rest @ ..] => (&UNC, rest),
        _ => (&[], all),
    };
    let mut long = Vec::with_capacity(prefix.len() + rest.len() + 1);
    long.extend_from_slice(prefix);
    long.extend_from_slice(rest);
    long
}
