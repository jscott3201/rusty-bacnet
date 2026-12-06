//! The session ledger: every change still in effect, with the pre-image
//! that undoes it. It is saved to `ledger.json` in the profile workspace
//! after each change, atomically, so a crash leaves it behind for the next
//! launch to list.
//!
//! An entry is written before its request goes out (state `sending`), so
//! even a kill mid-request leaves a record. Repeated writes to one slot or
//! property keep the first pre-image; a write that puts back the pre-image
//! (relinquishing a slot that was empty, say) closes the entry.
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
use std::sync::atomic::{AtomicU64, Ordering};

use bacnet_ops::DeviceAddress;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use serde::{Deserialize, Serialize};

use super::{FrontEnd, NULL, Planned, Stored, WriteSpec};

mod check;
mod fold;

pub(crate) use check::tagged;
pub use check::{Fault, MAX_ENTRIES, MAX_FILE, OpenError, Refusal, VERSION};

/// The ledger's file in the workspace.
pub const FILE: &str = "ledger.json";

/// What [`Ledger::begin`] returns for an element write that a whole-property
/// entry already covers: no entry, so settling it changes nothing.
pub(crate) const COVERED: u64 = 0;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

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
    /// The front end and principal of its latest write.
    #[serde(flatten)]
    pub origin: Origin,
}

/// Who wrote an entry: the front end, and for MCP the principal (on stdio,
/// the OS user running the server). Entries written before #2068 are the
/// TUI's, with no principal; the file leaves both out for the TUI.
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
    /// The MCP server, for `principal`.
    pub fn mcp(principal: impl Into<String>) -> Self {
        Self {
            front_end: FrontEnd::Mcp,
            principal: Some(principal.into()),
        }
    }
}

impl Entry {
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
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerFile {
    version: u32,
    entries: Vec<Entry>,
}

/// The ledger and its file.
#[derive(Debug)]
pub struct Ledger {
    path: PathBuf,
    entries: Vec<Entry>,
    /// Who the entries [`Ledger::begin`] records are written by.
    origin: Origin,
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
        Ok(Self {
            path,
            entries,
            origin: Origin::default(),
        })
    }

    /// The ledger, with the entries it records marked as `origin`'s (the
    /// TUI's otherwise).
    pub fn written_by(mut self, origin: Origin) -> Self {
        self.origin = origin;
        self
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

    /// This writer's whole-property entry for the property `spec` names, if
    /// any. Another writer's doesn't cover this one's element writes, nor
    /// fold them (#2968): each keeps its own entry, so neither's revert puts
    /// back the other's change unseen.
    fn whole_entry(&mut self, spec: &WriteSpec, place: Place) -> Option<&mut Entry> {
        let origin = &self.origin;
        self.entries
            .iter_mut()
            .find(|e| e.index.is_none() && e.same_property(spec, place) && e.origin == *origin)
    }

    /// The entry for `spec`'s target at `priority`, if any: one kept at its
    /// address first, so a later write goes on with the entry its last write
    /// made; an entry without an address only when none is (see
    /// [`begin`](Self::begin)).
    fn target(&self, spec: &WriteSpec, priority: Option<u8>, place: Place) -> Option<usize> {
        let at = |addressed: bool| {
            self.entries.iter().position(|e| {
                e.address.is_some() == addressed && e.same_target(spec, priority, place)
            })
        };
        at(true).or_else(|| at(false))
    }

    /// True when the slot `spec` names at `priority` still holds what
    /// this ledger wrote there: `current` is the slot's encoded value now.
    /// A slot someone has since overwritten is theirs, not ours. Entries
    /// are placed as [`begin`](Self::begin) places them.
    pub(crate) fn owns(
        &self,
        spec: &WriteSpec,
        priority: Option<u8>,
        current: &[u8],
        place: Place,
    ) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.same_target(spec, priority, place) && entry.written.bytes == current)
    }

    /// Record `planned` as sending, merging into an entry for the same
    /// target (whose first pre-image stays). Returns the entry's id, or
    /// [`COVERED`] when nothing is recorded.
    ///
    /// Element and whole-property writes to one array (#1801): a whole
    /// write folds the element entries before it into one entry whose
    /// pre-image is the original array, and an element write to an array
    /// with a whole entry records nothing, since that entry's pre-image
    /// already puts the element back. Both only within one writer's
    /// entries (#2968): another front end's or principal's stay apart.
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
    pub fn begin(&mut self, planned: &Planned, run: &str, at: &str, place: Place) -> u64 {
        let (spec, priority) = (&planned.spec, planned.priority);
        let address = spec.address.clone().localized(place.own);
        let seq = self.entries.iter().map(|e| e.seq).max().unwrap_or(0) + 1;
        if priority.is_none() && spec.index.is_some() && self.whole_entry(spec, place).is_some() {
            return COVERED;
        }
        if let Some(i) = self.target(spec, priority, place) {
            let entry = &mut self.entries[i];
            entry.written = planned.value.clone();
            entry.address = Some(address);
            entry.state = State::Sending;
            entry.seq = seq;
            entry.origin = self.origin.clone();
            return entry.id;
        }
        let id = self.entries.iter().map(|e| e.id).max().map_or(1, |n| n + 1);
        let spec = &planned.spec;
        let mut before = planned.before.clone();
        if priority.is_none() && spec.index.is_none() {
            let origin = self.origin.clone();
            let element =
                |e: &Entry| e.index.is_some() && e.same_property(spec, place) && e.origin == origin;
            let elements: Vec<Entry> = self
                .entries
                .iter()
                .filter(|e| element(e))
                .cloned()
                .collect();
            if !elements.is_empty() {
                before = fold::original(before.as_ref(), &elements);
                self.entries.retain(|e| !element(e));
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
            origin: self.origin.clone(),
        });
        id
    }

    /// An element write that [`begin`](Self::begin) left to this writer's
    /// whole entry ([`COVERED`]) was applied: fold its value into what that
    /// entry says was written, so a revert's read first finds the array as
    /// this ledger left it (#2968), and close the entry once the array is
    /// back as it was, as a write that restores a target does. One that
    /// doesn't fold (a resize) leaves the entry as it was, and its revert
    /// then reports the array changed.
    #[doc(hidden)]
    pub fn covered(&mut self, planned: &Planned, place: Place) {
        let Some(index) = planned.spec.index else {
            return;
        };
        let Some(whole) = self.whole_entry(&planned.spec, place) else {
            return;
        };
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

    /// The entries, latest write first: the order revert undoes them in.
    pub(crate) fn newest_first(&self) -> Vec<Entry> {
        let mut entries = self.entries.clone();
        entries.sort_by(|a, b| b.seq.cmp(&a.seq).then(b.id.cmp(&a.id)));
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

    /// The file's text, when [`open`](Self::open) would load it and it is
    /// no longer than `limit`.
    fn text(&self, limit: u64) -> Result<String, String> {
        match check::entries(&self.entries) {
            Ok(()) => {}
            Err(Refusal::Entry { id, fault }) => {
                let entry = self.entries.iter().find(|e| e.id == id);
                let label = entry.map_or_else(|| format!("entry {id}"), Entry::label);
                return Err(format!("{label} can't be recorded: {fault}"));
            }
            Err(Refusal::TooMany(_)) => {
                return Err(format!(
                    "the ledger keeps at most {MAX_ENTRIES} changes: revert some first"
                ));
            }
            Err(why) => return Err(format!("the ledger would not load again: {why}")),
        }
        let text = serde_json::to_string_pretty(&LedgerFile {
            version: VERSION,
            entries: self.entries.clone(),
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

    /// Publish `text` as the file.
    fn publish(&self, text: &str) -> Result<(), String> {
        let directory = self.path.parent().unwrap_or(Path::new("."));
        let temp = directory.join(format!(
            ".ledger-{}-{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        super::file::publish(&temp, &self.path, text, false)
            .map_err(|e| format!("cannot save {}: {e}", self.path.display()))
    }
}

#[cfg(test)]
mod load_tests;

#[cfg(test)]
mod hostile_tests;

#[cfg(test)]
mod tests {
    use bacnet_types::primitives::PropertyValue;

    use super::super::{Effect, Gate, Occupancy, Tier};
    use super::*;

    fn stored(value: f32) -> Stored {
        let mut buf = bytes::BytesMut::new();
        bacnet_encoding::primitives::encode_property_value(&mut buf, &PropertyValue::Real(value))
            .unwrap();
        Stored {
            bytes: buf.to_vec(),
            text: value.to_string(),
        }
    }

    fn planned(value: Stored, before: Option<Stored>) -> Planned {
        Planned {
            spec: WriteSpec {
                address: DeviceAddress::local(&[10, 0, 0, 100, 0xBA, 0xC0]).unwrap(),
                device: 100,
                object: ObjectIdentifier::new(ObjectType::ANALOG_OUTPUT, 1).unwrap(),
                property: PropertyIdentifier::PRESENT_VALUE,
                index: None,
                value: None,
                priority: Some(8),
            },
            priority: Some(8),
            value,
            commandable: true,
            before,
            occupancy: Occupancy::Empty,
            effect: Effect::NotPresentValue,
            out_of_service: None,
            notes: Vec::new(),
            gate: Gate::Allowed(Tier::T2),
            why: None,
        }
    }

    #[test]
    fn writes_merge_keep_the_first_pre_image_and_close_on_relinquish() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(dir.path()).unwrap();
        let backup = ledger.entries().to_vec();
        let id = ledger.begin(&planned(stored(42.0), None), "run-a", "t", Place::default());
        ledger.finish(id, Some(true), &backup);
        let backup = ledger.entries().to_vec();
        let again = ledger.begin(
            &planned(stored(43.0), Some(stored(42.0))),
            "run-a",
            "t",
            Place::default(),
        );
        assert_eq!(again, id, "merged");
        ledger.finish(again, Some(true), &backup);
        assert_eq!(ledger.entries()[0].before, None, "the first pre-image");
        assert_eq!(ledger.entries()[0].undo(), Some(Stored::null()));
        ledger.save().unwrap();
        let reloaded = Ledger::open(dir.path()).unwrap();
        assert_eq!(reloaded.entries(), ledger.entries());
        // A refused write leaves the entry as it was.
        let backup = ledger.entries().to_vec();
        let id = ledger.begin(&planned(stored(44.0), None), "run-a", "t", Place::default());
        ledger.finish(id, Some(false), &backup);
        assert_eq!(ledger.entries(), backup.as_slice());
        // Relinquishing the slot puts back its pre-image (NULL).
        let id = ledger.begin(
            &planned(Stored::null(), Some(stored(43.0))),
            "run-a",
            "t",
            Place::default(),
        );
        ledger.finish(id, Some(true), &backup);
        assert!(ledger.entries().is_empty());
    }

    fn texts(values: &[&str]) -> Stored {
        let mut buf = bytes::BytesMut::new();
        for value in values {
            let value = PropertyValue::CharacterString((*value).into());
            bacnet_encoding::primitives::encode_property_value(&mut buf, &value).unwrap();
        }
        Stored {
            bytes: buf.to_vec(),
            text: values.join(", "),
        }
    }

    /// A non-commandable write to MSV:1's State_Text, at `index` or whole.
    fn state_text(index: Option<u32>, value: &[&str], before: Option<&[&str]>) -> Planned {
        let mut planned = planned(texts(value), before.map(texts));
        planned.spec.object = ObjectIdentifier::new(ObjectType::MULTI_STATE_VALUE, 1).unwrap();
        planned.spec.property = PropertyIdentifier::STATE_TEXT;
        planned.spec.index = index;
        planned.spec.priority = None;
        (planned.priority, planned.commandable) = (None, false);
        planned
    }

    /// The reviewer's sequence on [S1, S2, S3]: `[2]` = A, then the whole
    /// array, then `[2]` = B. One entry is left, and it holds the original;
    /// once `[2]` = B is applied, it says the array now reads [X, B, Z]
    /// (#2968). A resize doesn't fold.
    #[test]
    fn element_and_whole_writes_to_one_array_revert_to_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(dir.path()).unwrap();
        let t1 = ledger.begin(
            &state_text(Some(2), &["A"], Some(&["S2"])),
            "r",
            "t",
            Place::default(),
        );
        ledger.finish(t1, Some(true), &[]);
        let whole = state_text(None, &["X", "Y", "Z"], Some(&["S1", "A", "S3"]));
        let t2 = ledger.begin(&whole, "r", "t", Place::default());
        ledger.finish(t2, Some(true), &[]);
        let element = state_text(Some(2), &["B"], Some(&["Y"]));
        let t3 = ledger.begin(&element, "r", "t", Place::default());
        assert_eq!(t3, COVERED, "the whole entry covers it");
        ledger.finish(t3, Some(true), &[]);
        let [entry] = ledger.entries() else {
            panic!("{:?}", ledger.entries());
        };
        assert_eq!(entry.index, None);
        assert_eq!(
            entry.undo().unwrap().bytes,
            texts(&["S1", "S2", "S3"]).bytes
        );
        assert_eq!(entry.written.bytes, texts(&["X", "Y", "Z"]).bytes);
        ledger.covered(&element, Place::default());
        let written = &ledger.entries()[0].written;
        assert_eq!(written.bytes, texts(&["X", "B", "Z"]).bytes);
        let resize = state_text(Some(0), &["B"], None);
        ledger.covered(&resize, Place::default());
        let entry = &ledger.entries()[0];
        assert_eq!(entry.written.bytes, texts(&["X", "B", "Z"]).bytes);
        assert_eq!(
            entry.undo().unwrap().bytes,
            texts(&["S1", "S2", "S3"]).bytes
        );
    }

    /// Another writer's element write over an agent's whole entry is its
    /// own entry, and isn't folded into the agent's (#2968): the agent's
    /// entry still says it wrote [X, Y, Z], so its revert reads the array
    /// changed. The agent's whole write after a person's element write
    /// doesn't take the person's entry in either; one writer's own element
    /// write is covered and folded, and closes the entry once the array is
    /// back as it was.
    #[test]
    fn element_and_whole_writes_fold_only_within_one_writer() {
        let dir = tempfile::tempdir().unwrap();
        let agent = Origin::mcp("agent");
        let mut ledger = Ledger::open(dir.path()).unwrap().written_by(agent.clone());
        let whole = state_text(None, &["X", "Y", "Z"], Some(&["S1", "S2", "S3"]));
        let w = ledger.begin(&whole, "r", "t", Place::default());
        ledger.finish(w, Some(true), &[]);
        let mut ledger = ledger.written_by(Origin::default());
        let element = state_text(Some(2), &["B"], Some(&["Y"]));
        let e = ledger.begin(&element, "r", "t", Place::default());
        assert_ne!(e, COVERED, "a person's element write is recorded");
        ledger.finish(e, Some(true), &[]);
        ledger.covered(&element, Place::default());
        let [theirs, ours] = ledger.entries() else {
            panic!("{:?}", ledger.entries());
        };
        assert_eq!((theirs.id, &theirs.origin), (w, &agent));
        assert_eq!(theirs.written.bytes, texts(&["X", "Y", "Z"]).bytes);
        assert_eq!((ours.id, ours.index), (e, Some(2)));
        assert_eq!(ours.origin, Origin::default());

        // The other way: a person's element entry, then an agent's whole.
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(dir.path()).unwrap();
        let element = state_text(Some(2), &["A"], Some(&["S2"]));
        let e = ledger.begin(&element, "r", "t", Place::default());
        ledger.finish(e, Some(true), &[]);
        let mut ledger = ledger.written_by(agent.clone());
        let whole = state_text(None, &["X", "Y", "Z"], Some(&["S1", "A", "S3"]));
        let w = ledger.begin(&whole, "r", "t", Place::default());
        ledger.finish(w, Some(true), &[]);
        let [kept, agents] = ledger.entries() else {
            panic!("{:?}", ledger.entries());
        };
        assert_eq!((kept.id, kept.index), (e, Some(2)), "the person's stays");
        let before = &agents.before.as_ref().unwrap().bytes;
        assert_eq!(before, &texts(&["S1", "A", "S3"]).bytes, "not folded");

        // One writer's own: covered, folded, and closed once undone.
        let middle = state_text(Some(2), &["A"], Some(&["Y"]));
        let head = state_text(Some(1), &["S1"], Some(&["X"]));
        let tail = state_text(Some(3), &["S3"], Some(&["Z"]));
        for planned in [middle, head, tail] {
            let id = ledger.begin(&planned, "r", "t", Place::default());
            assert_eq!(id, COVERED);
            ledger.finish(id, Some(true), &[]);
            ledger.covered(&planned, Place::default());
        }
        let left: Vec<u64> = ledger.entries().iter().map(|e| e.id).collect();
        assert_eq!(left, [e], "the agent's entry closed: [S1, A, S3] again");
    }

    /// A refused whole write gives back the element entries it folded; an
    /// element whose old value is unknown leaves the original unknown.
    #[test]
    fn a_refused_whole_write_unfolds_and_an_unknown_element_stays_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(dir.path()).unwrap();
        let t1 = ledger.begin(
            &state_text(Some(2), &["A"], Some(&["S2"])),
            "r",
            "t",
            Place::default(),
        );
        ledger.finish(t1, Some(true), &[]);
        let backup = ledger.entries().to_vec();
        let whole = state_text(None, &["X", "Y", "Z"], Some(&["S1", "A", "S3"]));
        let t2 = ledger.begin(&whole, "r", "t", Place::default());
        assert_eq!(ledger.entries().len(), 1, "folded");
        ledger.finish(t2, Some(false), &backup);
        assert_eq!(ledger.entries(), backup.as_slice());

        let resize = state_text(Some(0), &["4"], None);
        let t0 = ledger.begin(&resize, "r", "t", Place::default());
        ledger.finish(t0, Some(true), &[]);
        let t2 = ledger.begin(&whole, "r", "t", Place::default());
        ledger.finish(t2, Some(true), &[]);
        let [entry] = ledger.entries() else {
            panic!("{:?}", ledger.entries());
        };
        assert_eq!(entry.undo(), None, "a resize was among them");
    }

    #[test]
    fn an_unanswered_write_stays_as_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(dir.path()).unwrap();
        let id = ledger.begin(&planned(stored(42.0), None), "run-a", "t", Place::default());
        assert_eq!(ledger.entries()[0].state, State::Sending);
        ledger.finish(id, None, &[]);
        assert_eq!(ledger.entries()[0].state, State::Unknown);
    }

    #[test]
    fn a_slot_is_ours_only_while_it_holds_what_we_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(dir.path()).unwrap();
        let ours = planned(stored(42.0), None);
        let id = ledger.begin(&ours, "run-a", "t", Place::default());
        ledger.finish(id, Some(true), &[]);
        assert!(ledger.owns(&ours.spec, Some(8), &stored(42.0).bytes, Place::default()));
        assert!(
            !ledger.owns(&ours.spec, Some(8), &stored(50.0).bytes, Place::default()),
            "someone overwrote it"
        );
        assert!(!ledger.owns(&ours.spec, Some(9), &stored(42.0).bytes, Place::default()));
    }

    #[test]
    fn revert_order_follows_the_latest_write_and_abandoned_sends_settle() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(dir.path()).unwrap();
        let first = ledger.begin(&planned(stored(1.0), None), "run-a", "t", Place::default());
        let mut other = planned(stored(2.0), None);
        other.priority = Some(9);
        let second = ledger.begin(&other, "run-a", "t", Place::default());
        // Writing the first target again makes it the newest.
        ledger.begin(&planned(stored(3.0), None), "run-a", "t", Place::default());
        let order: Vec<u64> = ledger.newest_first().iter().map(|e| e.id).collect();
        assert_eq!(order, [first, second]);
        // Whoever holds the lock settles every send left without a writer,
        // its own run's included (#2068).
        let settled = ledger.settle_abandoned();
        assert_eq!(settled.len(), 2);
        assert!(ledger.entries().iter().all(|e| e.state == State::Unknown));
    }
}
