//! What [`Ledger::open`](super::Ledger::open) takes for a ledger (#2985).
//!
//! The ledger is a file on disk that a revert trusts: an entry names the
//! device and the address to write to, the object, property, element and
//! slot, and the value to put back. Anyone who can write the file can put
//! anything there, so it is read as hostile input and refused whole when it
//! isn't a ledger this release could have written: not a regular file,
//! larger than [`MAX_FILE`], not the ledger's JSON (cut short, followed by
//! anything, a field missing or of the wrong type, an address that doesn't
//! parse), another format than [`VERSION`], more than [`MAX_ENTRIES`]
//! entries, an id used twice, or an entry no write could have left
//! ([`Fault`]). A refused file is left as it is and nothing is reverted from
//! it. Nothing is written over it either: a desk that can't open its ledger
//! records no write, so it sends none, and the file waits for a person to
//! repair it or move it aside.
//!
//! The writer keeps to the same rules: the ledger checks its entries and
//! its size before each save, and a write it couldn't record so is refused
//! before it is sent. The file this release writes is one it loads.

use std::collections::HashSet;
use std::fmt;
use std::fs::OpenOptions;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use bacnet_encoding::constructed::validate_tlv_sequence;
use bacnet_ops::Priority;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::ObjectIdentifier;
use serde::Deserialize;

use super::{COVERED, Entry, LedgerFile};

/// The ledger's format: the only one this release reads, and the one it
/// writes. Every release so far has written it.
pub const VERSION: u32 = 1;

/// The most entries a ledger keeps, each a change still in effect. A write
/// that would record more is refused (revert some first), and a file with
/// more is refused.
pub const MAX_ENTRIES: usize = 10_000;

/// The largest ledger file read, in bytes: 32 MiB.
///
/// An entry for one value written to a property or a slot takes under 600
/// bytes of the file, so [`MAX_ENTRIES`] of them take under 6 MB. The rest
/// is room for entries that hold whole arrays and lists, whose old and new
/// values can each run to hundreds of kilobytes. The file is read and
/// parsed whole, so this also bounds what a load can cost.
pub const MAX_FILE: u64 = 32 << 20;

/// The largest file a write is recorded into: half of [`MAX_FILE`]. What
/// is done to the entries after their write is recorded (an applied
/// element write folded into its array's entry, say) can make the file
/// longer, but never by as much as the other half, so a ledger the writer
/// saves never passes [`MAX_FILE`].
pub(super) const RECORD_LIMIT: u64 = MAX_FILE / 2;

/// The largest entry id or sequence number: the largest integer that every
/// JSON reader keeps exactly. The next id is one more, so it can't overflow.
const MAX_ID: u64 = (1 << 53) - 1;

/// Why [`Ledger::open`](super::Ledger::open) gave no ledger. Either way the
/// file is left as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OpenError {
    /// The file couldn't be read.
    Unreadable {
        /// The file.
        path: PathBuf,
        /// What the system said.
        error: String,
    },
    /// The file was read and isn't a ledger this release could have
    /// written: nothing is reverted from it.
    Refused {
        /// The file.
        path: PathBuf,
        /// Why.
        why: Refusal,
    },
}

impl OpenError {
    /// The file.
    pub fn path(&self) -> &Path {
        match self {
            Self::Unreadable { path, .. } | Self::Refused { path, .. } => path,
        }
    }

    /// Why the file was refused, when it was read and refused.
    pub fn refusal(&self) -> Option<&Refusal> {
        match self {
            Self::Refused { why, .. } => Some(why),
            Self::Unreadable { .. } => None,
        }
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { path, error } => {
                write!(f, "cannot read {}: {error}", path.display())
            }
            Self::Refused { path, why } => write!(
                f,
                "the ledger {} was refused ({why}): it is left as it is, nothing is reverted \
                 from it and no write is recorded until it is repaired or moved aside",
                path.display()
            ),
        }
    }
}

impl std::error::Error for OpenError {}

/// Why a ledger file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    /// Not a regular file: a directory, a device or a pipe.
    NotAFile,
    /// Larger than [`MAX_FILE`].
    TooLarge {
        /// Its size, in bytes.
        bytes: u64,
    },
    /// Not the ledger's JSON: not UTF-8, cut short, followed by anything, a
    /// field missing or of the wrong type, or an address that doesn't
    /// parse. The parser's message, with its line and column.
    Malformed(String),
    /// A format other than [`VERSION`].
    Version(u32),
    /// More than [`MAX_ENTRIES`] entries.
    TooMany(usize),
    /// Two entries with this id.
    Duplicate(u64),
    /// An entry no write could have left.
    Entry {
        /// Its id.
        id: u64,
        /// What is wrong with it.
        fault: Fault,
    },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAFile => f.write_str("not a regular file"),
            Self::TooLarge { bytes } => {
                write!(
                    f,
                    "{bytes} bytes, more than the {MAX_FILE} a ledger may take"
                )
            }
            Self::Malformed(error) => write!(f, "not a ledger: {error}"),
            Self::Version(version) => {
                write!(f, "format {version}; this release reads format {VERSION}")
            }
            Self::TooMany(count) => {
                write!(
                    f,
                    "{count} entries, more than the {MAX_ENTRIES} a ledger keeps"
                )
            }
            Self::Duplicate(id) => write!(f, "two entries have id {id}"),
            Self::Entry { id, fault } => write!(f, "entry {id}: {fault}"),
        }
    }
}

/// What makes an entry one that no write could have left.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fault {
    /// Id 0, which marks an element write that an array's entry covers, or
    /// an id past 2^53 - 1.
    Id,
    /// A sequence number past 2^53 - 1.
    Sequence,
    /// A device instance past 4194303.
    Device,
    /// An object type past 1023, or an instance past 4194303.
    Object,
    /// `all`, `required` or `optional`, which name a set of properties to
    /// read (Clause 21, BACnetPropertyIdentifier), never one to write.
    Property,
    /// A priority outside 1 to 16.
    Priority,
    /// A write to a priority slot without a priority, or a priority on a
    /// write to no slot.
    Slot,
    /// A write to a priority slot other than one to Present_Value, whole.
    SlotTarget,
    /// An old value for element 0, the array's length: a resize has none,
    /// since writing the old length back wouldn't undo it.
    Resize,
    /// The value written isn't a well-formed run of tagged values.
    Written(String),
    /// The old value isn't a well-formed run of tagged values.
    Before(String),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Id => f.write_str("its id is 0 or past 2^53 - 1"),
            Self::Sequence => f.write_str("its sequence number is past 2^53 - 1"),
            Self::Device => f.write_str("its device instance is past 4194303"),
            Self::Object => f.write_str("its object type or instance is out of range"),
            Self::Property => f.write_str("all, required and optional can't be written"),
            Self::Priority => f.write_str("its priority is outside 1 to 16"),
            Self::Slot => {
                f.write_str("a slot write needs a priority, and only a slot write has one")
            }
            Self::SlotTarget => f.write_str("only Present_Value, whole, is written to a slot"),
            Self::Resize => f.write_str("a resize (element 0) has no old value to put back"),
            Self::Written(error) => write!(f, "the value written doesn't decode: {error}"),
            Self::Before(error) => write!(f, "the old value doesn't decode: {error}"),
        }
    }
}

/// The text of the ledger file at `path`, or `None` when there is none
/// yet. The file is opened once, without waiting on a pipe put in its
/// place; its kind and size are read from the open file, and no more than
/// [`MAX_FILE`] bytes are read, whatever its size says.
pub(super) fn read(path: &Path) -> Result<Option<String>, OpenError> {
    let unreadable = |error: std::io::Error| OpenError::Unreadable {
        path: path.to_path_buf(),
        error: error.to_string(),
    };
    let refused = |why| OpenError::Refused {
        path: path.to_path_buf(),
        why,
    };
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A pipe opens at once, to be refused below, rather than wait for
        // a writer; a regular file reads as it would without the flag.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error)),
    };
    let metadata = file.metadata().map_err(unreadable)?;
    if !metadata.is_file() {
        return Err(refused(Refusal::NotAFile));
    }
    if metadata.len() > MAX_FILE {
        let bytes = metadata.len();
        return Err(refused(Refusal::TooLarge { bytes }));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    let read = bytes.len() as u64;
    if read > MAX_FILE {
        // It grew while it was read.
        return Err(refused(Refusal::TooLarge { bytes: read }));
    }
    match String::from_utf8(bytes) {
        Ok(text) => Ok(Some(text)),
        Err(_) => Err(refused(Refusal::Malformed("not UTF-8 text".into()))),
    }
}

/// The entries of `text`, a ledger file's, or why it is refused. The
/// format is read first, so a later release's file is refused for its
/// format, whatever its entries look like.
pub(super) fn parse(text: &str) -> Result<Vec<Entry>, Refusal> {
    #[derive(Deserialize)]
    struct Format {
        version: u32,
    }
    let malformed = |error: serde_json::Error| Refusal::Malformed(error.to_string());
    let format: Format = serde_json::from_str(text).map_err(malformed)?;
    if format.version != VERSION {
        return Err(Refusal::Version(format.version));
    }
    let file: LedgerFile = serde_json::from_str(text).map_err(malformed)?;
    entries(&file.entries)?;
    Ok(file.entries)
}

/// Why `entries` aren't a ledger's, if they aren't: too many, an id used
/// twice, or an entry no write could have left.
pub(super) fn entries(entries: &[Entry]) -> Result<(), Refusal> {
    if entries.len() > MAX_ENTRIES {
        return Err(Refusal::TooMany(entries.len()));
    }
    let mut ids = HashSet::with_capacity(entries.len());
    for one in entries {
        entry(one).map_err(|fault| Refusal::Entry { id: one.id, fault })?;
        if !ids.insert(one.id) {
            return Err(Refusal::Duplicate(one.id));
        }
    }
    Ok(())
}

/// Why no write could have left `entry`, if none could. The target is
/// one the planner plans: an object identifier in range on a device
/// instance in range, a property that names one property, a slot only for
/// Present_Value, whole, at a priority from 1 to 16, and no old value for
/// a resize. Both values are runs of tagged values, as a read returns one
/// and a write carries one ([`validate_tlv_sequence`]: matched context
/// tags, nested no deeper than the encoder allows, and well-formed
/// application values in any defined character set).
pub(super) fn entry(entry: &Entry) -> Result<(), Fault> {
    use PropertyIdentifier as P;
    if entry.id == COVERED || entry.id > MAX_ID {
        return Err(Fault::Id);
    }
    if entry.seq > MAX_ID {
        return Err(Fault::Sequence);
    }
    if entry.device > ObjectIdentifier::MAX_INSTANCE {
        return Err(Fault::Device);
    }
    if entry.object().is_none() {
        return Err(Fault::Object);
    }
    let property = entry.property();
    if matches!(property, P::ALL | P::REQUIRED | P::OPTIONAL) {
        return Err(Fault::Property);
    }
    if let Some(priority) = entry.priority {
        Priority::new(priority).map_err(|_| Fault::Priority)?;
    }
    if entry.commandable != entry.priority.is_some() {
        return Err(Fault::Slot);
    }
    if entry.commandable && (property != P::PRESENT_VALUE || entry.index.is_some()) {
        return Err(Fault::SlotTarget);
    }
    if entry.index == Some(0) && entry.before.is_some() {
        return Err(Fault::Resize);
    }
    tagged(&entry.written.bytes).map_err(Fault::Written)?;
    if let Some(before) = &entry.before {
        tagged(&before.bytes).map_err(Fault::Before)?;
    }
    Ok(())
}

/// Why `bytes` aren't a run of tagged values a ledger keeps, if they
/// aren't: the encoding crate's own check ([`validate_tlv_sequence`]) of
/// matched context tags within its nesting limit and well-formed
/// application values, in any character set the standard defines. The
/// planner asks it of an old value read from a device, and keeps the
/// value only when it passes.
pub(crate) fn tagged(bytes: &[u8]) -> Result<(), String> {
    validate_tlv_sequence(bytes, "ledger value").map_err(|error| error.to_string())
}
