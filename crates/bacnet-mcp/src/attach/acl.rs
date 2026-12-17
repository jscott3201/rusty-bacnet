//! Who a Windows access list lets at the workspace and the pipe's files
//! (#2219): the decision alone, over entries `win32.rs` has read, with no
//! system call. The lists are Windows', but the decision builds on Unix
//! too, for its tests, so they run on every platform (#2969); `win32.rs`
//! holds its constants to the system's.

use std::fmt;

/// A security identifier, as the system lays it out; shown in its usual
/// `S-1-…` form.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Sid(pub(crate) Vec<u8>);

impl fmt::Display for Sid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Revision, sub-authority count, a 48-bit big-endian authority,
        // then 32-bit little-endian sub-authorities.
        let Some((head, rest)) = self.0.split_at_checked(8) else {
            return f.write_str("S-?");
        };
        let authority = head[2..].iter().fold(0u64, |a, &b| (a << 8) | u64::from(b));
        if authority >> 32 == 0 {
            write!(f, "S-{}-{authority}", head[0])?;
        } else {
            write!(f, "S-{}-0x{authority:012X}", head[0])?;
        }
        for sub in rest.as_chunks::<4>().0 {
            write!(f, "-{}", u32::from_le_bytes(*sub))?;
        }
        Ok(())
    }
}

impl fmt::Debug for Sid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// An entry of an access or label list.
#[derive(Debug)]
pub(super) struct Ace {
    /// Allowed, denied, audit, label, or a kind with another layout.
    pub(super) kind: u8,
    /// Its inheritance flags.
    pub(super) flags: u8,
    /// Its mask and SID, for the kinds laid out as a header, a mask and a
    /// SID, which `win32.rs` reads; none for other kinds.
    pub(super) mask: Option<u32>,
    pub(super) sid: Option<Sid>,
}

/// The entry kinds this module tells apart.
pub(super) const ACCESS_ALLOWED: u8 = 0;
pub(super) const ACCESS_DENIED: u8 = 1;

/// The rights of an access mask the decision reads, as Windows numbers
/// them. On a directory the first three list it and add files and
/// directories to it; on a file they read, write and append.
pub(in crate::attach) mod rights {
    pub(in crate::attach) const LIST: u32 = 0x1;
    pub(in crate::attach) const ADD_FILE: u32 = 0x2;
    pub(in crate::attach) const ADD_SUBDIRECTORY: u32 = 0x4;
    pub(in crate::attach) const WRITE_EA: u32 = 0x10;
    pub(in crate::attach) const DELETE_CHILD: u32 = 0x40;
    pub(in crate::attach) const WRITE_ATTRIBUTES: u32 = 0x100;
    pub(in crate::attach) const DELETE: u32 = 0x0001_0000;
    pub(in crate::attach) const WRITE_DAC: u32 = 0x0004_0000;
    pub(in crate::attach) const WRITE_OWNER: u32 = 0x0008_0000;
    pub(in crate::attach) const GENERIC_ALL: u32 = 0x1000_0000;
    pub(in crate::attach) const GENERIC_WRITE: u32 = 0x4000_0000;
    pub(in crate::attach) const GENERIC_READ: u32 = 0x8000_0000;
}

/// The flag of an entry that says nothing about the directory itself and
/// only passes to what is made in it.
pub(super) const INHERIT_ONLY: u8 = 0x8;

/// The local SYSTEM account (S-1-5-18) and the local Administrators group
/// (S-1-5-32-544): they may read anything anyway, through their
/// privileges, so a file or directory open to them is still private.
const SYSTEM: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
const ADMINISTRATORS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 0x20, 0x02, 0, 0];

/// CREATOR OWNER (S-1-3-0), which an entry passed on to a new file names its
/// creator by, and OWNER RIGHTS (S-1-3-4), which is whoever owns the file or
/// directory the entry is on: for a new file, the same one.
const CREATOR_OWNER: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0];
const OWNER_RIGHTS: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 3, 4, 0, 0, 0];

/// Whether `sid` is `own`, SYSTEM or the Administrators group.
fn trusted(sid: &Sid, own: &Sid) -> bool {
    sid == own || sid.0 == SYSTEM || sid.0 == ADMINISTRATORS
}

/// A SID for a message, with its well-known name where it has one.
fn shown(sid: &Sid) -> String {
    let plain = sid.to_string();
    let name = match plain.as_str() {
        "S-1-1-0" => "Everyone",
        "S-1-5-7" => "Anonymous Logon",
        "S-1-5-11" => "Authenticated Users",
        "S-1-5-18" => "SYSTEM",
        "S-1-5-32-544" => "Administrators",
        "S-1-5-32-545" => "Users",
        "S-1-3-0" => "CREATOR OWNER",
        "S-1-3-1" => "CREATOR GROUP",
        "S-1-3-4" => "OWNER RIGHTS",
        _ => return plain,
    };
    format!("{name} ({plain})")
}

/// Who an entry names, for a message.
fn named(ace: &Ace) -> String {
    ace.sid
        .as_ref()
        .map_or_else(|| format!("an entry of kind {}", ace.kind), shown)
}

/// The salt file's owner and access list must be `own`'s: owned by it,
/// and allowing nobody but it, SYSTEM and the Administrators group
/// anything. Deny entries change nothing; an entry of a kind this module
/// can't read is taken as a grant.
pub(super) fn private_file(owner: &Sid, list: &[Ace], own: &Sid) -> Result<(), String> {
    if owner != own {
        return Err(format!("it is owned by {}", shown(owner)));
    }
    let harmless = |ace: &&Ace| {
        ace.kind == ACCESS_DENIED
            || (ace.kind == ACCESS_ALLOWED && ace.sid.as_ref().is_some_and(|s| trusted(s, own)))
    };
    match list.iter().find(|ace| !harmless(ace)) {
        Some(ace) => Err(format!("its access list has an entry for {}", named(ace))),
        None => Ok(()),
    }
}

/// What no one but the user, SYSTEM and the Administrators group may do to
/// the workspace, nor to what is made in it: list or read it, write or add
/// to it, delete it or in it, or change its attributes, access list or
/// owner.
const FORBIDDEN: u32 = rights::LIST
    | rights::ADD_FILE
    | rights::ADD_SUBDIRECTORY
    | rights::WRITE_EA
    | rights::DELETE_CHILD
    | rights::WRITE_ATTRIBUTES
    | rights::DELETE
    | rights::WRITE_DAC
    | rights::WRITE_OWNER
    | rights::GENERIC_READ
    | rights::GENERIC_WRITE
    | rights::GENERIC_ALL;

/// The workspace's owner and access list must keep others out: owned by
/// `own`, SYSTEM or the Administrators group, and granting nobody else any
/// of [`FORBIDDEN`], on the directory or, through an entry that only passes
/// on, on what is made in it (#2969): the ledger, the audit log and the
/// plan's count are made there, and take it. Reading counts as writing
/// does, since a handle open to read is enough to lock the ledger's lock
/// file or the log, which stops every write. What a passed-on entry grants
/// CREATOR OWNER or OWNER RIGHTS goes to whoever made the file, which only
/// those trusted here can. An OWNER RIGHTS entry on the directory itself
/// grants its owner, checked first (#3123): a directory Python makes with
/// mode 0o700 holds one, and its subdirectories inherit it. A deny entry
/// changes nothing; an entry of a kind this module can't read is taken as
/// a grant. The message completes "the workspace …".
pub(super) fn private_dir(owner: &Sid, list: &[Ace], own: &Sid) -> Result<(), String> {
    if !trusted(owner, own) {
        return Err(format!("is owned by {}", shown(owner)));
    }
    for ace in list {
        let passed_on = ace.flags & INHERIT_ONLY != 0;
        let ours = |sid: &Sid| {
            trusted(sid, own) || sid.0 == OWNER_RIGHTS || (passed_on && sid.0 == CREATOR_OWNER)
        };
        let harmless = ace.kind == ACCESS_DENIED
            || (ace.kind == ACCESS_ALLOWED
                && (ace.mask.is_some_and(|mask| mask & FORBIDDEN == 0)
                    || ace.sid.as_ref().is_some_and(ours)));
        if !harmless {
            let lets = match passed_on {
                false => "list or change it",
                true => "read or change what is made in it (an inherit-only entry)",
            };
            return Err(format!(
                "is open to other users: its access list lets {} {lets}",
                named(ace)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "acl_tests.rs"]
mod tests;
