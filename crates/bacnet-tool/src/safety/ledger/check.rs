//! What [`Ledger::open`](super::Ledger::open) takes for a ledger (#2985).
//!
//! The ledger is a file on disk that a revert trusts: an entry names the
//! device and the address to write to, the object, property, element and
//! slot, and the value to put back. Anyone who can write the file can put
//! anything there, so it is read as hostile input and refused whole when it
//! isn't a ledger this release could have written: not a regular file,
//! larger than [`MAX_FILE`], not the ledger's JSON (cut short, followed by
//! anything, a field missing, unknown or of the wrong type, an address that
//! doesn't parse), another format than [`VERSION`], more than [`MAX_ENTRIES`]
//! entries, an id used twice, an entry no write could have left, or two of
//! one writer's that one write would have joined ([`Fault`]). A refused file is left as it is and nothing is reverted from
//! it. Nothing is written over it either: a desk that can't open its ledger
//! records no write, so it sends none, and the file waits for a person to
//! repair it or move it aside.
//!
//! The writer keeps to the same rules: the ledger checks its entries and
//! its size before each save, and a write it couldn't record so is refused
//! before it is sent. The file this release writes is one it loads.
//!
//! Two allowances, made for the files releases before #2985 wrote, still
//! hold: an old value a device returned for a property with no slot that
//! isn't a well-formed value (but is a run of tags) loads as unknown, so
//! that entry can't be reverted but the rest can; and nothing the file says
//! about a value is shown: each value's text is made again from its bytes,
//! so what a person or agent approves is what would be sent. Those
//! releases wrote format 1, which is read now only when it holds no entry
//! ([`VERSION`]).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::OpenOptions;
use std::io::Read;
use std::path::{Path, PathBuf};

use bacnet_encoding::constructed::validate_tlv_sequence;
use bacnet_encoding::tags::extract_context_value;
use bacnet_ops::format::{Floats, StateTexts, ValueFormat};
use bacnet_ops::{DeviceAddress, Priority};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use serde::Deserialize;
use serde_json::error::Category;

use super::super::{FrontEnd, Stored, text};
use super::{COVERED, Entry, LedgerFile, Origin, State};

/// The ledger's format: the one this release reads and writes.
///
/// Format 2 (#2988) keeps each writer's entries apart, so an entry's old
/// value is what its own writer replaced; one writer holds a second entry
/// for a target only after another writer's change to it. Format 1, which every
/// release up to 0.16 wrote, merged one writer's write into another's entry
/// and gave it to the later writer, so its entries can't be told apart from
/// such merges: a format 1 file with entries is refused
/// ([`Refusal::Version`]), and one with none, which holds nothing to read
/// otherwise, loads as an empty ledger.
///
/// A later release that writes a key this one doesn't know (in the file,
/// an entry or a value) must raise it: this release refuses an unknown key
/// as malformed (#2985), and only a file of another version is refused
/// for its format, which is read before anything else.
pub const VERSION: u32 = 2;

/// The format of ledgers up to 0.16, read only when it holds no entries.
const MERGED: u32 = 1;

/// The most entries a ledger keeps, each a change still in effect. A write
/// that would record more is refused (revert some first), and a file with
/// more is refused.
pub const MAX_ENTRIES: usize = 10_000;

/// The largest ledger file read, in bytes: 32 MiB.
///
/// An entry for one value written to a property or a slot takes under 600
/// bytes of the file, so [`MAX_ENTRIES`] of them take under 6 MB. The rest
/// is room for entries that hold whole arrays and lists, whose old and new
/// values can each run to hundreds of kilobytes. The file is read whole and
/// parsed with no key it doesn't know, so a load holds under five times
/// the file's size (`tests/ledger_memory.rs` pins the multiple).
pub const MAX_FILE: u64 = 32 << 20;

/// The largest property identifier: 22 bits.
const MAX_PROPERTY: u32 = (1 << 22) - 1;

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
    /// Not a regular file: a directory, a device, a pipe or a symbolic
    /// link.
    NotAFile,
    /// Larger than [`MAX_FILE`].
    TooLarge {
        /// Its size, in bytes.
        bytes: u64,
    },
    /// Not UTF-8 text.
    NotText,
    /// Not the ledger's JSON: cut short, followed by anything, a field
    /// missing, unknown or of the wrong type, or an address that doesn't
    /// parse. What kind of fault and where, never what the file holds
    /// there, so the refusal stays short whatever the file says.
    Malformed {
        /// The kind of fault.
        what: &'static str,
        /// Its line, from 1.
        line: usize,
        /// Its column, from 1.
        column: usize,
    },
    /// A format other than [`VERSION`]: a later release's, or format 1
    /// with entries, which may each hold two writers' changes.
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
            Self::NotText => f.write_str("not UTF-8 text"),
            Self::Malformed { what, line, column } => {
                write!(f, "not a ledger: {what} at line {line}, column {column}")
            }
            Self::Version(MERGED) => write!(
                f,
                "format {MERGED}, written by bacnet 0.16 or earlier, whose entries may each hold \
                 two writers' changes; this release reads format {VERSION}: revert them with the \
                 release that wrote the file"
            ),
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
    /// read (Clause 21, BACnetPropertyIdentifier), never one to write; or
    /// a property identifier past 22 bits.
    Property,
    /// Array index 4294967295, which no array reaches.
    Index,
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
    /// The value written isn't a well-formed run of tagged values: the
    /// encoder's word on it, cut short.
    Written(String),
    /// The old value isn't a well-formed run of tagged values (for a
    /// write to a slot), or isn't a run of tags at all: the encoder's word
    /// on it, cut short.
    Before(String),
    /// Its writer is one no release writes as (#2988): the TUI with a
    /// principal, MCP without one, or a principal or front end name that
    /// is empty, longer than 256 bytes or holds a control character.
    Writer(&'static str),
    /// Its writer has an earlier entry for the same target with no other
    /// writer's entry for it in between (#2988): one write would have
    /// gone on with the other.
    Twice(u64),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Id => f.write_str("its id is 0 or past 2^53 - 1"),
            Self::Sequence => f.write_str("its sequence number is past 2^53 - 1"),
            Self::Device => f.write_str("its device instance is past 4194303"),
            Self::Object => f.write_str("its object type or instance is out of range"),
            Self::Property => f.write_str(
                "its property is all, required or optional, which can't be written, or past \
                 4194303",
            ),
            Self::Index => f.write_str("its array index is 4294967295"),
            Self::Priority => f.write_str("its priority is outside 1 to 16"),
            Self::Slot => {
                f.write_str("a slot write needs a priority, and only a slot write has one")
            }
            Self::SlotTarget => f.write_str("only Present_Value, whole, is written to a slot"),
            Self::Resize => f.write_str("a resize (element 0) has no old value to put back"),
            Self::Written(error) => write!(f, "the value written doesn't decode: {error}"),
            Self::Before(error) => write!(f, "the old value doesn't decode: {error}"),
            Self::Writer(why) => write!(f, "its writer can't be: {why}"),
            Self::Twice(earlier) => write!(
                f,
                "its writer's entry {earlier} is for the same target with no other writer's \
                 entry between them, so one write would have gone on with the other"
            ),
        }
    }
}

/// The text of the ledger file at `path`, or `None` when there is none
/// yet. The file is opened once, without waiting on a pipe put in its
/// place and without following a symbolic link in its place (on unix; the
/// workspace directory may itself be a link); its kind and size are read
/// from the open file, and no more than [`MAX_FILE`] bytes are read,
/// whatever its size says.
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
        // a writer; a regular file reads as it would without the flag. A
        // link in the file's place isn't followed: the writer never makes
        // one (it renames a new file over the old), so one was planted.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return missing(path).map_err(unreadable);
        }
        // Linux and macOS say ELOOP for a link refused so; FreeBSD and
        // NetBSD say EMLINK and EFTYPE, so there the file reads as
        // unreadable rather than refused: still never followed or used.
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(refused(Refusal::NotAFile));
        }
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
    let bytes = bounded(file, metadata.len())
        .map_err(unreadable)?
        .map_err(refused)?;
    match String::from_utf8(bytes) {
        Ok(text) => Ok(Some(text)),
        Err(_) => Err(refused(Refusal::NotText)),
    }
}

/// What a ledger file at `path` that isn't found means: none yet when the
/// nearest folder above it that exists is a directory (a workspace not
/// made yet included), and unreadable when it is a file. Unix says a path
/// through a file isn't a directory, which reads as unreadable at once;
/// Windows says it isn't found, so the folders are looked at here, for
/// the one answer on both.
pub(super) fn missing(path: &Path) -> std::io::Result<Option<String>> {
    for folder in path.ancestors().skip(1) {
        match std::fs::metadata(folder) {
            Ok(metadata) if metadata.is_dir() => return Ok(None),
            Ok(_) => {
                let what = format!("{} is not a directory", folder.display());
                return Err(std::io::Error::new(std::io::ErrorKind::NotADirectory, what));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

/// The bytes of `file`, whose size said `size`, read to its end but never
/// more than one byte past [`MAX_FILE`]: one that holds more by then grew
/// while it was read, and is refused as too large. The buffer is reserved
/// for what the size said, and one byte more to see the end.
pub(super) fn bounded(file: impl Read, size: u64) -> std::io::Result<Result<Vec<u8>, Refusal>> {
    let reserve = usize::try_from(size.min(MAX_FILE)).unwrap_or(0) + 1;
    let mut bytes = Vec::with_capacity(reserve);
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    let read = bytes.len() as u64;
    if read > MAX_FILE {
        return Ok(Err(Refusal::TooLarge { bytes: read }));
    }
    Ok(Ok(bytes))
}

/// The entries of `text`, a ledger file's, or why it is refused. The
/// format is read first, so a later release's file is refused for its
/// format, whatever its entries look like; a format 1 file is read only
/// as far as whether it holds any entry ([`merged`]). A slot-less entry's
/// old value that isn't a well-formed value, but is a run of tags, loads as
/// unknown ([`unknown_old_value`]); then each value's text is made from its
/// bytes ([`shown`]).
pub(super) fn parse(text: &str) -> Result<Vec<Entry>, Refusal> {
    #[derive(Deserialize)]
    struct Format {
        version: u32,
    }
    let format: Format = serde_json::from_str(text).map_err(malformed)?;
    if format.version == MERGED {
        return merged(text);
    }
    if format.version != VERSION {
        return Err(Refusal::Version(format.version));
    }
    let mut file: LedgerFile = serde_json::from_str(text).map_err(malformed)?;
    for entry in &mut file.entries {
        unknown_old_value(entry);
    }
    entries(&file.entries)?;
    for entry in &mut file.entries {
        shown(entry);
    }
    Ok(file.entries)
}

/// A format 1 file (#2988): no entries when it holds none, the file's two
/// keys and nothing else, and refused for its format otherwise, its entries
/// unread. Such an entry may hold one writer's old value under another
/// writer's name, which format 2 can't say, so none is taken in.
fn merged(text: &str) -> Result<Vec<Entry>, Refusal> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Merged {
        #[serde(rename = "version")]
        _version: u32,
        entries: Vec<serde::de::IgnoredAny>,
    }
    let file: Merged = serde_json::from_str(text).map_err(malformed)?;
    match file.entries.is_empty() {
        true => Ok(Vec::new()),
        false => Err(Refusal::Version(MERGED)),
    }
}

/// The parser's error as a refusal: its kind, line and column, and none of
/// its message, which quotes what the file holds.
fn malformed(error: serde_json::Error) -> Refusal {
    let what = match error.classify() {
        Category::Io => "a read error",
        Category::Syntax => "not JSON",
        Category::Data => "a field missing, unknown or of the wrong type or value",
        Category::Eof => "cut short",
    };
    Refusal::Malformed {
        what,
        line: error.line(),
        column: error.column(),
    }
}

/// An entry's old value kept as unknown, when it is one a device returned
/// for a write with no slot (an older release kept it as it came) and
/// isn't a well-formed value ([`tagged`]) but is a run of tags
/// ([`structural`]): such an entry is left by a revert, saying the old
/// value is unknown, and the rest of the ledger loads. An old value that
/// isn't even a run of tags is left for [`entry`] to refuse.
fn unknown_old_value(entry: &mut Entry) {
    let Some(before) = &entry.before else {
        return;
    };
    if entry.commandable || tagged(&before.bytes).is_ok() || !structural(&before.bytes) {
        return;
    }
    tracing::warn!(
        "ledger entry {}: the old value doesn't decode, so it is kept as unknown and the \
         change can't be reverted",
        entry.id
    );
    entry.before = None;
}

/// Whether `bytes` are a run of tags at all: each tag well formed, its
/// contents within the bytes, and each opening tag closed by its own,
/// nested no deeper than the encoder walks. The encoder's walk of a
/// context-tagged value ([`extract_context_value`]) checks just that, so
/// the bytes are framed in a context tag of their own for it, and must
/// end where that frame closes.
fn structural(bytes: &[u8]) -> bool {
    let mut framed = Vec::with_capacity(bytes.len() + 2);
    framed.push(0x0E);
    framed.extend_from_slice(bytes);
    framed.push(0x0F);
    matches!(extract_context_value(&framed, 1, 0), Ok((_, end)) if end == framed.len())
}

/// Each of `entry`'s values shown as its bytes read, by the formatter the
/// planner uses, with no state texts and cut as [`text::value`] cuts it:
/// the text the file gave them isn't kept, since nothing ties it to the
/// bytes. A state's name a device gave (a multi-state value's text) shows
/// as its number after a reload; the name, which the device may have
/// changed since anyway, is a read away.
pub(super) fn shown(entry: &mut Entry) {
    let texts = StateTexts::default();
    let object_type = ObjectType::from_raw(entry.object_type);
    let format = ValueFormat::new(object_type, &texts, Floats::Exact);
    let property = entry.property();
    entry.written.text = text::value(&format, property, &entry.written.bytes);
    if let Some(before) = &mut entry.before {
        before.text = text::value(&format, property, &before.bytes);
    }
}

/// Why `entries` aren't a ledger's, if they aren't: too many, an id used
/// twice, an entry no write could have left, or two entries of one writer
/// that one write would have joined ([`apart`]).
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
    apart(entries)
}

/// The two latest of a run of entries by distinct writers, each with its
/// place in the revert order.
#[derive(Default)]
struct Latest<'a> {
    first: Option<(Who<'a>, usize)>,
    second: Option<(Who<'a>, usize)>,
}

/// A writer as the checks compare them: front end name and principal.
type Who<'a> = (&'a str, Option<&'a str>);

impl<'a> Latest<'a> {
    fn add(&mut self, who: Who<'a>, at: usize) {
        match self.first {
            Some((first, _)) if first == who => self.first = Some((who, at)),
            _ => (self.second, self.first) = (self.first, Some((who, at))),
        }
    }

    /// True when a writer other than `who` added one after `since`.
    fn other_since(&self, who: Who<'a>, since: usize) -> bool {
        [self.first, self.second]
            .into_iter()
            .flatten()
            .any(|(by, at)| by != who && at > since)
    }
}

/// Two entries of one writer this release has for the same target (the
/// same device and address, object, property, index and priority) need an
/// entry by another writer between them in the revert order that a revert
/// of either could undo (#2988): [`Ledger::begin`](super::Ledger::begin)
/// goes on with a writer's entry until another writer's comes after it.
/// One array (or slot) at a time, in the revert order, keeping for each
/// element, for whole writes and for the array as a whole the two latest
/// writers.
fn apart(entries: &[Entry]) -> Result<(), Refusal> {
    let array = |e: &Entry| (e.device, e.object_type, e.instance, e.property, e.priority);
    let mut order: Vec<&Entry> = entries.iter().collect();
    order.sort_by_key(|e| (array(e), e.seq, e.id));
    for group in order.chunk_by(|a, b| array(a) == array(b)) {
        apart_in(group)?;
    }
    Ok(())
}

/// [`apart`] for the entries of one array, in the revert order.
fn apart_in(group: &[&Entry]) -> Result<(), Refusal> {
    let (mut any, mut whole) = (Latest::default(), Latest::default());
    let mut elements: HashMap<u32, Latest> = HashMap::new();
    // Each writer's latest entry for each target: where it is in the
    // order, and its id.
    type Target<'a> = (Who<'a>, Option<&'a DeviceAddress>, Option<u32>);
    let mut last: HashMap<Target, (usize, u64)> = HashMap::new();
    for (at, entry) in group.iter().enumerate() {
        let origin = &entry.origin;
        let who = (origin.front_end.name(), origin.principal.as_deref());
        let target = (who, entry.address.as_ref(), entry.index);
        if origin.known()
            && let Some(&(since, earlier)) = last.get(&target)
        {
            let crossed = match entry.index {
                Some(index) => {
                    whole.other_since(who, since)
                        || elements
                            .get(&index)
                            .is_some_and(|l| l.other_since(who, since))
                }
                None => any.other_since(who, since),
            };
            if !crossed {
                let (id, fault) = (entry.id, Fault::Twice(earlier));
                return Err(Refusal::Entry { id, fault });
            }
        }
        last.insert(target, (at, entry.id));
        any.add(who, at);
        match entry.index {
            Some(index) => elements.entry(index).or_default().add(who, at),
            None => whole.add(who, at),
        }
    }
    Ok(())
}

/// The most bytes of a principal or a front end's name an entry holds.
const MAX_NAME: usize = 256;

/// Why no release writes as `origin`, if none does. A later release's
/// front end loads, as nobody's ([`Origin::known`]); the TUI with a
/// principal, MCP without one and a name no OS user or front end has are
/// refused, never taken for some writer.
fn writer(origin: &Origin) -> Result<(), Fault> {
    let named = |text: &str| {
        !text.is_empty() && text.len() <= MAX_NAME && !text.chars().any(char::is_control)
    };
    let principal = origin.principal.as_deref();
    match (&origin.front_end, principal) {
        (FrontEnd::Tui, None) => Ok(()),
        (FrontEnd::Tui, Some(_)) => Err(Fault::Writer("the TUI's entries name no principal")),
        (FrontEnd::Mcp, None) => Err(Fault::Writer("an MCP entry names its principal")),
        (FrontEnd::Other(name), _) if !named(name) => Err(Fault::Writer(
            "a front end's name is 1 to 256 bytes with no control character",
        )),
        (_, Some(principal)) if !named(principal) => Err(Fault::Writer(
            "a principal is 1 to 256 bytes with no control character",
        )),
        _ => Ok(()),
    }
}

/// Why no write could have left `entry`, if none could. The target is
/// one the planner plans: an object identifier in range on a device
/// instance in range, a property in range that names one property, an
/// array index short of 4294967295, a slot only for Present_Value, whole,
/// at a priority from 1 to 16, and no old value for a resize. Both values
/// are runs of tagged values, as a read returns one and a write carries
/// one ([`validate_tlv_sequence`]: matched context tags, nested no deeper
/// than the encoder allows, and well-formed application values in any
/// defined character set).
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
    if entry.property > MAX_PROPERTY || matches!(property, P::ALL | P::REQUIRED | P::OPTIONAL) {
        return Err(Fault::Property);
    }
    if entry.index == Some(u32::MAX) {
        return Err(Fault::Index);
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
    writer(&entry.origin)
}

/// Why `bytes` aren't a run of tagged values a ledger keeps, if they
/// aren't: the encoding crate's own check ([`validate_tlv_sequence`]) of
/// matched context tags within its nesting limit and well-formed
/// application values, in any character set the standard defines. Its
/// word on them is an offset and fixed text, never the octets, so a
/// refusal that carries it stays short. The planner asks it of an old
/// value read from a device, and keeps the value only when it passes.
pub(crate) fn tagged(bytes: &[u8]) -> Result<(), String> {
    validate_tlv_sequence(bytes, "ledger value").map_err(|error| error.to_string())
}

/// An entry as the file holds it, read field by field into an [`Entry`]:
/// with no flattened part, which would keep every key it doesn't know in
/// memory while it reads, and refusing a key it doesn't know (no release
/// has written another).
///
/// A later release that adds a key to it must raise [`VERSION`]: this
/// release refuses a key it doesn't know, and refuses a file of another
/// version for its format, before reading anything else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EntryFile {
    id: u64,
    run: String,
    at: String,
    device: u32,
    #[serde(default)]
    address: Option<DeviceAddress>,
    object_type: u32,
    instance: u32,
    property: u32,
    #[serde(default)]
    index: Option<u32>,
    #[serde(default)]
    priority: Option<u8>,
    commandable: bool,
    before: Option<Stored>,
    written: Stored,
    state: State,
    #[serde(default)]
    kept: bool,
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    front_end: FrontEnd,
    #[serde(default)]
    principal: Option<String>,
}

impl From<EntryFile> for Entry {
    fn from(file: EntryFile) -> Self {
        Self {
            id: file.id,
            run: file.run,
            at: file.at,
            device: file.device,
            address: file.address,
            object_type: file.object_type,
            instance: file.instance,
            property: file.property,
            index: file.index,
            priority: file.priority,
            commandable: file.commandable,
            before: file.before,
            written: file.written,
            state: file.state,
            kept: file.kept,
            seq: file.seq,
            origin: Origin {
                front_end: file.front_end,
                principal: file.principal,
            },
        }
    }
}
