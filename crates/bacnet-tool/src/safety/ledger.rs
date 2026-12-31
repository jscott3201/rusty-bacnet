//! The session ledger: every change still in effect, with the pre-image
//! that undoes it. It is saved to `ledger.json` in the profile workspace
//! after each change, atomically, so a crash leaves it behind for the next
//! launch to list.
//!
//! An entry is written before its request goes out (state `sending`), so
//! even a kill mid-request leaves a record. One writer's repeated writes to
//! one slot or property keep the first pre-image; a write that puts it back
//! (relinquishing a slot that was empty, say) closes the entry.
//!
//! Each writer keeps its own entries per target (#2988): the person at the
//! TUI, each MCP principal (every agent one OS user runs shares that
//! user's principal), and each OS user's one-shot `bacnet write` and
//! `writem` (#2979). Every call that records or asks whose an entry is
//! names its writer ([`Origin`]); an entry is a writer's only when its
//! origin is that writer's exactly, so one with a front end or principal no
//! writer here has is nobody's (a file naming the TUI with a principal, or
//! MCP without one, is refused on load). A write never merges into another
//! writer's entry, nor into its own once another writer's change came after
//! that entry (it starts a fresh one), so one writer's revert puts back only
//! what that writer changed, and a slot another writer commanded is never
//! counted as ours. A revert waits while an entry for the same target was
//! written after its own ([`Ledger::newer`]), naming another writer's
//! ([`Ledger::later`]).
//!
//! An entry keeps the address its write went to and the device's instance
//! (#2560): a revert goes back to that address, so two devices sharing an
//! instance keep their entries apart, and a local device needs no Who-Is
//! after a restart. A file written before then has entries with an instance
//! and no address; they still load, and a revert finds their device
//! through the instance, as it did. A later write merges with one only
//! when that instance's one claim in the discovery table is at the write's
//! address; otherwise the two are kept apart.
//!
//! The file is read as hostile input (#2985, `check`): one this release
//! couldn't have written is refused whole ([`OpenError`]), left as it is,
//! and nothing is reverted from it; the desk that can't open it records no
//! write, so it is never written over.

use std::path::{Path, PathBuf};

use bacnet_ops::DeviceAddress;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use serde::{Deserialize, Serialize};

use super::audit::utc_now;
use super::{FrontEnd, NULL, Planned, Stored, WriteSpec, run_id};

mod check;
mod fold;

pub(crate) use check::tagged;
pub use check::{Fault, MAX_ENTRIES, MAX_FILE, OpenError, Refusal, VERSION};

/// The ledger's file in the workspace.
pub const FILE: &str = "ledger.json";

/// What [`Ledger::begin`] returns for an element write that a whole-property
/// entry already covers: no entry, so settling it changes nothing.
pub(crate) const COVERED: u64 = 0;

/// How [`Ledger::begin`] and the ledger's slot check place a write's
/// device among the entries (#2560).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Place {
    /// The client's own network's number, once known: an address kept in
    /// routed form on it is the local station
    /// ([`DeviceAddress::localized`]).
    pub own: Option<u16>,
    /// The entries kept without an address for the write's instance are
    /// this device: the discovery table's one claim to the instance is at
    /// the write's address.
    pub unaddressed: bool,
}

/// Where an entry stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// The request is out; no answer yet.
    Sending,
    /// Acknowledged.
    Applied,
    /// No answer came, so it may be in effect.
    Unknown,
}

/// One change in effect. Read from the file through `check::EntryFile`
/// (#2985), field by field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "check::EntryFile")]
pub struct Entry {
    /// Unique within the file.
    pub id: u64,
    /// The process run that made it.
    pub run: String,
    /// When it was first written, UTC.
    pub at: String,
    /// Device instance.
    pub device: u32,
    /// Where the device answered the write: a revert goes there. `None`
    /// for an entry written before #2560, whose device a revert finds
    /// through its instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<DeviceAddress>,
    /// Object type, raw.
    pub object_type: u32,
    /// Object instance.
    pub instance: u32,
    /// Property, raw.
    pub property: u32,
    /// Array index.
    #[serde(default)]
    pub index: Option<u32>,
    /// The priority slot, for a commandable write.
    #[serde(default)]
    pub priority: Option<u8>,
    /// Written to a priority slot.
    pub commandable: bool,
    /// What undoes it: the slot's old value (`None`: it was NULL) or the
    /// property's old value (`None`: unknown, so it can't be undone).
    pub before: Option<Stored>,
    /// What was written last.
    pub written: Stored,
    /// Where it stands.
    pub state: State,
    /// An earlier session chose to keep it on exit.
    #[serde(default)]
    pub kept: bool,
    /// Order of the latest write to it across the ledger: revert goes
    /// from the highest down.
    #[serde(default)]
    pub seq: u64,
    /// The writer whose entry it is: every write merged into it was theirs
    /// (#2988).
    #[serde(flatten)]
    pub origin: Origin,
}

/// Who wrote an entry: the front end, and for MCP and the one-shot CLI the
/// principal (the OS user running the server, on stdio or attached to the
/// TUI, or the command). The TUI's person has no principal; the file
/// leaves both out for the TUI.
///
/// Two origins are one writer only when they are equal: an entry whose
/// front end or principal no writer here has (a later release's front end,
/// an MCP entry without a principal) is nobody's, never taken for the
/// TUI's or an agent's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    /// The front end.
    #[serde(default, skip_serializing_if = "FrontEnd::is_tui")]
    pub front_end: FrontEnd,
    /// The principal, where the front end has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal: Option<String>,
}

impl Origin {
    /// The person at the TUI.
    pub fn tui() -> Self {
        Self::default()
    }

    /// The MCP server, for `principal`.
    pub fn mcp(principal: impl Into<String>) -> Self {
        Self {
            front_end: FrontEnd::Mcp,
            principal: Some(principal.into()),
        }
    }

    /// The one-shot `bacnet write` and `writem`, for `principal`, the OS
    /// user who ran them (#2979).
    pub fn cli(principal: impl Into<String>) -> Self {
        Self {
            front_end: FrontEnd::Cli,
            principal: Some(principal.into()),
        }
    }

    /// True for the person at the TUI, exactly: a TUI entry that names a
    /// principal isn't one this release writes, and is nobody's.
    pub fn is_tui(&self) -> bool {
        *self == Self::tui()
    }

    /// The rule for writers this origin breaks, if it breaks one (#2988):
    /// the TUI names no principal, MCP and the CLI name one, and a principal or a
    /// front end's name is 1 to 256 bytes with no control character. The
    /// ledger refuses a file or a save with an entry by such an origin
    /// ([`Fault::Writer`]), so a front end checks its writer before it
    /// starts.
    pub fn broken_rule(&self) -> Option<&'static str> {
        check::broken_rule(self)
    }

    /// True for a writer this release has: the person at the TUI, or an
    /// MCP or CLI principal that names someone (an empty one is no one's).
    pub fn known(&self) -> bool {
        self.is_tui()
            || (matches!(self.front_end, FrontEnd::Mcp | FrontEnd::Cli)
                && self.principal.as_ref().is_some_and(|p| !p.is_empty()))
    }

    /// The mark an entry carries in a list, beside its target: `None` for
    /// the person at the TUI, else the front end and the principal, each
    /// cut and quoted as in [`who`](Self::who), such as `mcp: "ops"` or
    /// `cli: "ops"`.
    pub fn mark(&self) -> Option<String> {
        if self.is_tui() {
            return None;
        }
        let front_end = match self.front_end {
            FrontEnd::Mcp => "mcp".to_string(),
            FrontEnd::Cli => "cli".to_string(),
            ref other => shown(other.name()),
        };
        Some(match &self.principal {
            Some(principal) => format!("{front_end}: {}", shown(principal)),
            None => front_end,
        })
    }

    /// The writer in a message: `the person at the TUI`, or the front end
    /// and the principal, each quoted as a shown string is
    /// ([`bacnet_ops::quoted`]) and the principal cut to its first
    /// [`WHO_CHARS`] characters, since the file may hold any text there.
    pub fn who(&self) -> String {
        if self.is_tui() {
            return "the person at the TUI".into();
        }
        let front_end = match self.front_end {
            FrontEnd::Mcp => "MCP".to_string(),
            FrontEnd::Cli => "CLI".to_string(),
            ref other => format!("front end {}", shown(other.name())),
        };
        match &self.principal {
            Some(principal) => format!("{front_end} principal {}", shown(principal)),
            None => format!("{front_end} with no principal"),
        }
    }
}

/// The most characters of a principal or front end name [`Origin::who`]
/// and [`Origin::mark`] show.
pub const WHO_CHARS: usize = 40;

/// `text` from the file, cut to [`WHO_CHARS`] characters (a mark says it
/// was) and quoted as a shown string is ([`bacnet_ops::quoted`]), so no
/// text it holds reads as the words or marks around it.
fn shown(text: &str) -> String {
    let cut: String = text.chars().take(WHO_CHARS).collect();
    let more = if cut.len() < text.len() { "…" } else { "" };
    format!("{}{more}", bacnet_ops::quoted::quote(&cut))
}

impl Entry {
    /// Its place in a revert, as a sort key: the latest write first, by
    /// sequence number and then id. The desk undoes entries in this order
    /// ([`Desk::revert`](super::desk::Desk::revert)), and a list that
    /// claims the send order sorts by it too (a revert's preview,
    /// [`undo_preview`](super::plan::undo_preview), the TUI's light
    /// revert, MCP's stdio confirmation and its digest), so what it lists
    /// is how it goes (#3050). The TUI's armed revert-all lists the entries
    /// that set a group's tier first, and says it is not the send order.
    pub fn revert_order(&self) -> std::cmp::Reverse<(u64, u64)> {
        std::cmp::Reverse((self.seq, self.id))
    }

    /// The object.
    pub fn object(&self) -> Option<ObjectIdentifier> {
        ObjectIdentifier::new(ObjectType::from_raw(self.object_type), self.instance).ok()
    }

    /// The property.
    pub fn property(&self) -> PropertyIdentifier {
        PropertyIdentifier::from_raw(self.property)
    }

    /// `device 100 analog-output 1 present-value @8`.
    pub fn label(&self) -> String {
        match self.object() {
            Some(object) => super::label(
                self.device,
                object,
                self.property(),
                self.index,
                self.priority,
            ),
            None => format!("device {} object {}", self.device, self.object_type),
        }
    }

    /// The value and priority that undo it: the old slot value or NULL at
    /// the slot, or the old property value. `None` when the old value is
    /// unknown.
    pub fn undo(&self) -> Option<Stored> {
        match (&self.before, self.commandable) {
            (Some(before), _) => Some(before.clone()),
            (None, true) => Some(Stored::null()),
            (None, false) => None,
        }
    }

    /// True when this entry is for the device `spec` writes to: the same
    /// instance, at its address (both in their local form, so one kept in
    /// routed form on the client's own network is the local station). An
    /// entry from before #2560 has no address, and is that device only when
    /// `place.unaddressed` says so: when the discovery table's one claim to
    /// the instance is at `spec`'s address, where its revert would go too.
    /// Otherwise it may have been another device sharing the instance, and
    /// is kept apart.
    fn same_device(&self, spec: &WriteSpec, place: Place) -> bool {
        self.device == spec.device
            && match &self.address {
                Some(at) => {
                    at.clone().localized(place.own) == spec.address.clone().localized(place.own)
                }
                None => place.unaddressed,
            }
    }

    fn same_target(&self, spec: &WriteSpec, priority: Option<u8>, place: Place) -> bool {
        self.same_device(spec, place)
            && self.object_type == spec.object.object_type().to_raw()
            && self.instance == spec.object.instance_number()
            && self.property == spec.property.to_raw()
            && self.index == spec.index
            && self.priority == priority
    }

    /// A non-commandable entry on the property `spec` names, at any index.
    fn same_property(&self, spec: &WriteSpec, place: Place) -> bool {
        self.priority.is_none()
            && self.same_device(spec, place)
            && self.object_type == spec.object.object_type().to_raw()
            && self.instance == spec.object.instance_number()
            && self.property == spec.property.to_raw()
    }

    /// The entry is for the property `spec` names of its device instance,
    /// at any address, index and priority.
    fn on_property(&self, spec: &WriteSpec) -> bool {
        self.device == spec.device
            && self.object_type == spec.object.object_type().to_raw()
            && self.instance == spec.object.instance_number()
            && self.property == spec.property.to_raw()
    }

    /// Both entries are non-commandable writes to one property of one
    /// device instance. Their addresses aren't compared: [`Ledger::finish`]
    /// asks only of the element entries a whole write folded, which it
    /// placed itself.
    fn same_array(&self, other: &Entry) -> bool {
        self.priority.is_none()
            && other.priority.is_none()
            && (self.device, self.object_type, self.instance, self.property)
                == (
                    other.device,
                    other.object_type,
                    other.instance,
                    other.property,
                )
    }

    /// True when `writer` wrote it: its origin is `writer`'s exactly, and
    /// `writer` is one this release has ([`Origin::known`]), so an origin
    /// nobody here writes as owns nothing.
    pub fn by(&self, writer: &Origin) -> bool {
        self.origin == *writer && writer.known()
    }

    /// True when a revert of one of the two could put back what the other
    /// wrote: the same device instance, object, property and priority (or
    /// none), at the same index or one of them whole. Addresses aren't
    /// compared, so a device sharing the instance counts too, and a revert
    /// never guesses that two entries are apart.
    fn overlaps(&self, other: &Entry) -> bool {
        (self.device, self.object_type, self.instance, self.property)
            == (
                other.device,
                other.object_type,
                other.instance,
                other.property,
            )
            && self.priority == other.priority
            && (self.index == other.index || self.index.is_none() || other.index.is_none())
    }

    /// The device is back at the pre-image.
    fn undone(&self) -> bool {
        match &self.before {
            Some(before) => before.bytes == self.written.bytes,
            None => self.commandable && self.written.bytes == NULL,
        }
    }
}

/// The file: its format and its entries.
///
/// A later release that adds a key to it must raise [`VERSION`]: this
/// release refuses a key it doesn't know, and refuses a file of another
/// version for its format, before reading anything else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerFile {
    #[serde(rename = "version")]
    _version: u32,
    entries: Vec<Entry>,
}

/// [`LedgerFile`] as it is written, its entries borrowed.
#[derive(Serialize)]
struct Written<'a> {
    version: u32,
    entries: &'a [&'a Entry],
}

/// The position of the newest of `found` (positions and entries), in the
/// revert order: by sequence number, then by id.
fn newest<'a>(found: impl Iterator<Item = (usize, &'a Entry)>) -> Option<usize> {
    found.max_by_key(|(_, e)| (e.seq, e.id)).map(|(i, _)| i)
}

/// The ledger and its file. It has no writer of its own: each call that
/// records a write or asks whose a slot is names the writer (#2988).
#[derive(Debug)]
pub struct Ledger {
    path: PathBuf,
    entries: Vec<Entry>,
}

impl Ledger {
    /// Load the ledger in `workspace`; none yet is an empty one. A file
    /// this release couldn't have written is refused (see `check`): it is
    /// left as it is, and the error names it and says why.
    pub fn open(workspace: &Path) -> Result<Self, OpenError> {
        let path = workspace.join(FILE);
        let entries = match check::read(&path)? {
            Some(text) => check::parse(&text).map_err(|why| OpenError::Refused {
                path: path.clone(),
                why,
            })?,
            None => Vec::new(),
        };
        Ok(Self { path, entries })
    }

    /// The entries, oldest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// True when an entry kept without an address names the device
    /// `instance`: only then does [`begin`](Self::begin) or
    /// [`owns`](Self::owns) need to know where its device is.
    pub(crate) fn has_unaddressed(&self, instance: u32) -> bool {
        self.entries
            .iter()
            .any(|e| e.address.is_none() && e.device == instance)
    }

    /// The position of `writer`'s newest whole-property entry for the
    /// property `spec` names, if any. Another writer's doesn't cover this
    /// one's element writes, nor fold them (#2968): each keeps its own
    /// entry, so neither's revert puts back the other's change unseen.
    fn whole(&self, spec: &WriteSpec, place: Place, writer: &Origin) -> Option<usize> {
        let whole = |e: &Entry| e.index.is_none() && e.same_property(spec, place) && e.by(writer);
        newest(self.entries.iter().enumerate().filter(|(_, e)| whole(e)))
    }

    /// The position of `writer`'s newest entry for `spec`'s target at
    /// `priority`, if any: one kept at its address first, so a later write
    /// goes on with the entry its last write made; an entry without an
    /// address only when none is (see [`begin`](Self::begin)). Another
    /// writer's entry for the target is never it (#2988).
    fn target(
        &self,
        spec: &WriteSpec,
        priority: Option<u8>,
        place: Place,
        writer: &Origin,
    ) -> Option<usize> {
        let at = |addressed: bool| {
            newest(self.entries.iter().enumerate().filter(|(_, e)| {
                e.address.is_some() == addressed
                    && e.by(writer)
                    && e.same_target(spec, priority, place)
            }))
        };
        at(true).or_else(|| at(false))
    }

    /// True when the slot `spec` names at `priority` still holds what
    /// `writer` wrote there: `current` is the slot's encoded value now, and
    /// `writer`'s entry that wrote it has no entry written after it for the
    /// slot. A slot someone has since overwritten is theirs, and so is one
    /// another writer of this ledger commanded (#2988): relinquishing it is
    /// relinquishing another commander's slot. Entries are placed as
    /// [`begin`](Self::begin) places them.
    pub(crate) fn owns(
        &self,
        spec: &WriteSpec,
        priority: Option<u8>,
        current: &[u8],
        place: Place,
        writer: &Origin,
    ) -> bool {
        self.entries.iter().any(|entry| {
            entry.by(writer)
                && entry.same_target(spec, priority, place)
                && entry.written.bytes == current
                && self.newer(entry).is_none()
        })
    }

    /// The newest entry, by any writer, that a revert of `entry` could
    /// undo and that was written after it: the target overlaps (as for
    /// [`later`](Self::later)) and it comes later in the revert order.
    /// `entry` reverts only once that one is gone, so reverts go newest
    /// first (#2988).
    pub fn newer(&self, entry: &Entry) -> Option<&Entry> {
        self.entries
            .iter()
            .filter(|other| (other.seq, other.id) > (entry.seq, entry.id))
            .filter(|other| other.overlaps(entry))
            .max_by_key(|other| (other.seq, other.id))
    }

    /// The newest entry by another writer than `entry`'s that a revert of
    /// `entry` could undo: one for the same target (the same device, object,
    /// property and priority, and the same element or either one whole, at
    /// any address) written after `entry`'s latest write. Putting `entry`'s
    /// old value back would put back what was there before that write too,
    /// so the revert waits until that entry is reverted (#2988).
    ///
    /// Two entries of an origin no writer here has are each another's: one
    /// writer is never assumed where none can be named. Later is later in
    /// the revert order: by sequence number, then by id.
    pub fn later(&self, entry: &Entry) -> Option<&Entry> {
        let same = |other: &Entry| other.origin == entry.origin && entry.origin.known();
        self.entries
            .iter()
            .filter(|other| (other.seq, other.id) > (entry.seq, entry.id) && !same(other))
            .filter(|other| other.overlaps(entry))
            .max_by_key(|other| (other.seq, other.id))
    }

    /// Record `planned` as sending by `writer`, merging into `writer`'s
    /// newest entry for the same target (whose first pre-image stays).
    /// Returns the entry's id, or [`COVERED`] when nothing is recorded.
    ///
    /// Each writer keeps its own entries (#2988): a write to a target
    /// another writer has an entry for gets an entry of its own, whose
    /// pre-image is what the other writer left there, so each revert puts
    /// back only what its writer changed. A writer's write goes on with its
    /// own entry only while no other writer's entry that overlaps it came
    /// after it ([`later`](Self::later)), nor any entry at another address
    /// (one device written at two addresses); otherwise it starts a fresh
    /// entry from what is there now, so a writer may hold several entries
    /// for one target, another change between each two. Reverting newest
    /// first then unwinds them in turn, and the older one waits.
    ///
    /// Element and whole-property writes to one array (#1801): a whole
    /// write folds the element entries before it into one entry whose
    /// pre-image is the original array, and an element write to an array
    /// whose newest entry by this writer is a whole one records nothing,
    /// since that entry's pre-image already puts the element back. Both
    /// only within one writer's entries (#2968), and only up to another
    /// writer's change: an element entry another entry came after isn't
    /// folded, and a whole entry another writer's entry came after covers
    /// nothing more.
    ///
    /// Addresses are kept and compared in their local form (`place.own`).
    /// An entry written before #2560 has no address. It merges with this
    /// write only when `place.unaddressed` (the discovery table's one claim
    /// to the device's instance is at the write's address, so the entry,
    /// which a revert would find there too, is this device's) and no entry
    /// at the address is for the target: it then keeps that address. An
    /// entry at the address takes the write first, so the old entry keeps
    /// the oldest pre-image and the oldest place in the revert order, and
    /// reverting newest first ends with it. Otherwise the two are kept
    /// apart.
    #[doc(hidden)]
    pub fn begin(
        &mut self,
        planned: &Planned,
        run: &str,
        at: &str,
        place: Place,
        writer: &Origin,
    ) -> u64 {
        let (spec, priority) = (&planned.spec, planned.priority);
        let address = spec.address.clone().localized(place.own);
        let seq = self.entries.iter().map(|e| e.seq).max().unwrap_or(0) + 1;
        let whole_write = priority.is_none() && spec.index.is_none();
        let element = |e: &Entry| e.index.is_some() && e.same_property(spec, place) && e.by(writer);
        // The writer's newest entry this write would go on with: its own
        // for the target, or for an element the whole array's when that is
        // newer. Not once another writer's entry came after it (#2988), nor
        // an entry of any writer's at another address (the writer's own
        // there, written since): going on would put this entry above it in
        // the revert order, whose revert then finds this write, not its own.
        let own = self.target(spec, priority, place, writer);
        let whole = (priority.is_none() && spec.index.is_some())
            .then(|| self.whole(spec, place, writer))
            .flatten();
        let key = |i: usize| (self.entries[i].seq, self.entries[i].id);
        let elsewhere = |i: usize| {
            let entry = &self.entries[i];
            self.entries.iter().any(|other| {
                (other.seq, other.id) > (entry.seq, entry.id)
                    && other.overlaps(entry)
                    && other.address != entry.address
            })
        };
        let going_on = [own, whole]
            .into_iter()
            .flatten()
            .max_by_key(|&i| key(i))
            .filter(|&i| self.later(&self.entries[i]).is_none() && !elsewhere(i));
        if let Some(i) = going_on {
            if Some(i) == whole {
                return COVERED;
            }
            let after = key(i);
            let entry = &mut self.entries[i];
            entry.written = planned.value.clone();
            entry.address = Some(address);
            entry.state = State::Sending;
            entry.seq = seq;
            let id = entry.id;
            // The writer's element writes since its whole entry, which no
            // other writer's entry came after, are written over now.
            if whole_write {
                self.entries
                    .retain(|e| !(element(e) && (e.seq, e.id) > after));
            }
            return id;
        }
        let id = self.entries.iter().map(|e| e.id).max().map_or(1, |n| n + 1);
        let spec = &planned.spec;
        let mut before = planned.before.clone();
        if whole_write {
            // Only those no entry came after: another writer's change
            // over one stays below this entry, with that entry.
            let folds = |e: &Entry| element(e) && self.newer(e).is_none();
            let elements: Vec<Entry> = self.entries.iter().filter(|e| folds(e)).cloned().collect();
            if !elements.is_empty() {
                before = fold::original(before.as_ref(), &elements);
                let gone: Vec<u64> = elements.iter().map(|e| e.id).collect();
                self.entries.retain(|e| !gone.contains(&e.id));
            }
        }
        self.entries.push(Entry {
            id,
            run: run.into(),
            at: at.into(),
            device: spec.device,
            address: Some(address),
            object_type: spec.object.object_type().to_raw(),
            instance: spec.object.instance_number(),
            property: spec.property.to_raw(),
            index: spec.index,
            priority: planned.priority,
            commandable: planned.commandable,
            before,
            written: planned.value.clone(),
            state: State::Sending,
            kept: false,
            seq,
            origin: writer.clone(),
        });
        id
    }

    /// [`begin`](Self::begin) each of `items`, one preview's writes, for
    /// this run from now: their entries' ids, in order.
    pub(crate) fn begin_all(
        &mut self,
        items: &[Planned],
        place: Place,
        writer: &Origin,
    ) -> Vec<u64> {
        let at = utc_now();
        items
            .iter()
            .map(|item| self.begin(item, run_id(), &at, place, writer))
            .collect()
    }

    /// Why [`save_recorded`](Self::save_recorded) would refuse this ledger
    /// once `items`, one preview's writes by `writer`, are recorded in it,
    /// if it would: the same check, over the entries as they would be,
    /// while nothing changes here. One item it can't record refuses them
    /// all, as the save does. Asked when writes are planned, before anyone
    /// confirms them (#3332).
    pub(crate) fn recordable(
        &self,
        items: &[Planned],
        place: Place,
        writer: &Origin,
    ) -> Result<(), String> {
        let (kept, trial) = self.trial(items, place, writer);
        let entries: Vec<&Entry> = kept.into_iter().chain(&trial.entries).collect();
        text(&entries, check::RECORD_LIMIT).map(drop)
    }

    /// This ledger as [`begin_all`](Self::begin_all) of `items` would leave
    /// it, without a copy of it all: the entries it wouldn't touch, and a
    /// ledger of the rest with `items` recorded. [`begin`](Self::begin)
    /// reads and changes only entries for the property it writes, whatever
    /// their priority or index, and takes the next id and sequence number,
    /// so the entries holding the last of each go with those.
    fn trial(&self, items: &[Planned], place: Place, writer: &Origin) -> (Vec<&Entry>, Self) {
        let last_id = self.entries.iter().map(|e| e.id).max();
        let last_seq = self.entries.iter().max_by_key(|e| e.seq).map(|e| e.id);
        let touched = |e: &Entry| {
            [last_id, last_seq].contains(&Some(e.id))
                || items.iter().any(|item| e.on_property(&item.spec))
        };
        let (touched, kept): (Vec<&Entry>, Vec<&Entry>) =
            self.entries.iter().partition(|e| touched(e));
        let mut trial = Self {
            path: PathBuf::new(),
            entries: touched.into_iter().cloned().collect(),
        };
        trial.begin_all(items, place, writer);
        (kept, trial)
    }

    /// An element write by `writer` that [`begin`](Self::begin) left to
    /// that writer's whole entry ([`COVERED`]) was applied: fold its value
    /// into what that entry says was written, so a revert's read first finds
    /// the array as this ledger left it (#2968), and close the entry once
    /// the array is back as it was, as a write that restores a target does.
    /// One that doesn't fold (a resize) leaves the entry as it was, and its
    /// revert then reports the array changed.
    ///
    /// Its place in the revert order stays: [`begin`](Self::begin) leaves
    /// a write to it only while no other writer's entry came after it, and
    /// the writer's own element entries after it, for other elements,
    /// revert first, before its read finds the array as it wrote it.
    #[doc(hidden)]
    pub fn covered(&mut self, planned: &Planned, place: Place, writer: &Origin) {
        let Some(index) = planned.spec.index else {
            return;
        };
        let Some(at) = self.whole(&planned.spec, place, writer) else {
            return;
        };
        let whole = &mut self.entries[at];
        let Some(written) = fold::written(whole, index, &planned.value) else {
            return;
        };
        whole.written = written;
        let id = whole.id;
        self.entries.retain(|e| e.id != id || !e.undone());
    }

    /// Settle entry `id`: applied, refused (put `backup`'s version of it
    /// back, or drop it if it is new), or unknown.
    #[doc(hidden)]
    pub fn finish(&mut self, id: u64, applied: Option<bool>, backup: &[Entry]) {
        match applied {
            Some(false) => {
                let failed = self.entries.iter().find(|e| e.id == id).cloned();
                let old = backup.iter().find(|e| e.id == id).cloned();
                self.entries.retain(|e| e.id != id);
                if let Some(old) = old {
                    self.entries.push(old);
                }
                // A refused whole write gives back the element entries it folded.
                if let Some(whole) = failed.filter(|e| e.index.is_none() && e.priority.is_none()) {
                    let folded: Vec<Entry> = backup
                        .iter()
                        .filter(|e| e.index.is_some() && e.same_array(&whole))
                        .filter(|e| !self.entries.iter().any(|kept| kept.id == e.id))
                        .cloned()
                        .collect();
                    self.entries.extend(folded);
                }
                self.entries.sort_by_key(|e| e.id);
            }
            Some(true) => {
                if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
                    entry.state = State::Applied;
                }
                self.entries.retain(|e| e.id != id || !e.undone());
            }
            None => {
                if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
                    entry.state = State::Unknown;
                }
            }
        }
    }

    /// The entries, latest write first: the order revert undoes them in
    /// ([`Entry::revert_order`]).
    pub(crate) fn newest_first(&self) -> Vec<Entry> {
        let mut entries = self.entries.clone();
        entries.sort_by_key(Entry::revert_order);
        entries
    }

    /// Entries left mid-request (`sending`), whatever run wrote them: they
    /// become `unknown`. Only the holder of the workspace's lock calls
    /// this, and a writer in flight in any process holds that lock until
    /// it has settled (the TUI for its whole session, MCP for each write),
    /// so an entry still `sending` here has no writer left: its session
    /// ended, or its task failed, before the answer. Returns them.
    pub(crate) fn settle_abandoned(&mut self) -> Vec<Entry> {
        let mut settled = Vec::new();
        for entry in &mut self.entries {
            if entry.state == State::Sending {
                entry.state = State::Unknown;
                settled.push(entry.clone());
            }
        }
        settled
    }

    /// Drop entry `id`, once undone.
    pub(crate) fn remove(&mut self, id: u64) {
        self.entries.retain(|e| e.id != id);
    }

    /// Mark every entry as kept on exit.
    pub fn keep_all(&mut self) {
        for entry in &mut self.entries {
            entry.kept = true;
        }
    }

    /// Write the file: a complete, synced temporary file renamed over it.
    /// Refused, with the file left as it was, when [`open`](Self::open)
    /// would refuse what it would write.
    pub fn save(&self) -> Result<(), String> {
        let text = self.text(MAX_FILE)?;
        self.publish(&text)
    }

    /// [`save`](Self::save), just after [`begin`](Self::begin) recorded
    /// writes that haven't gone out yet: refused too when the file would
    /// pass half of [`MAX_FILE`], so the writes are refused before anything
    /// is sent. What happens to their entries after (an applied element
    /// write folded into its array's entry, say) never takes the file past
    /// [`MAX_FILE`] then.
    pub(crate) fn save_recorded(&self) -> Result<(), String> {
        let text = self.text(check::RECORD_LIMIT)?;
        self.publish(&text)
    }

    /// What the file holds of the writes `ids`, which never went, read back
    /// once saving the ledger without them has failed: the end of a sentence
    /// for the person. Their `sending` rows are there when an earlier save
    /// put them in place and failed after (#2969).
    pub(crate) fn file_after_failure(&self, ids: &[u64]) -> &'static str {
        let sending = |e: &Entry| e.state == State::Sending && ids.contains(&e.id);
        match self.path.parent().map(Self::open) {
            Some(Ok(held)) if !held.entries.iter().any(sending) => "; its file is as it was",
            Some(Ok(_)) => {
                "; its file could not be put back and still lists this as sending, though it \
                 never went"
            }
            _ => "; its file could not be put back or read, so it may list this as sending",
        }
    }

    /// The file's text, when [`open`](Self::open) would load it and it is
    /// no longer than `limit`.
    fn text(&self, limit: u64) -> Result<String, String> {
        text(&self.entries.iter().collect::<Vec<_>>(), limit)
    }

    /// Publish `text` as the file.
    fn publish(&self, text: &str) -> Result<(), String> {
        super::file::publish(&self.path, text, false)
            .map_err(|e| format!("cannot save {}: {e}", self.path.display()))
    }
}

/// The file `entries` make, when [`Ledger::open`] would load it and it is
/// no longer than `limit`, or why it can't be written: what each save
/// checks, and what planning a write asks before anyone confirms it.
fn text(entries: &[&Entry], limit: u64) -> Result<String, String> {
    match check::entries(entries.iter().copied()) {
        Ok(()) => {}
        Err(Refusal::Entry { id, fault }) => {
            let entry = entries.iter().find(|e| e.id == id);
            let label = entry.map_or_else(|| format!("entry {id}"), |e| e.label());
            return Err(format!("{label} can't be recorded: {fault}"));
        }
        Err(Refusal::TooMany(_)) => {
            return Err(format!(
                "the ledger keeps at most {MAX_ENTRIES} changes: revert some first"
            ));
        }
        Err(why) => return Err(format!("the ledger would not load again: {why}")),
    }
    let text = serde_json::to_string_pretty(&Written {
        version: VERSION,
        entries,
    })
    .map_err(|e| format!("cannot encode the ledger: {e}"))?;
    if text.len() as u64 > limit {
        return Err(format!(
            "the ledger would take {} bytes, more than {limit}: revert some changes first",
            text.len()
        ));
    }
    Ok(text)
}

#[cfg(test)]
mod load_tests;

#[cfg(test)]
mod recordable_tests;

#[cfg(test)]
mod hostile_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod writer_tests;

#[cfg(test)]
mod model_tests;

#[cfg(test)]
mod writer_load_tests;

#[cfg(test)]
mod address_writer_tests;
