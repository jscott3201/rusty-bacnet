//! A requested write turned into a preview, from the properties read just
//! before it: the value to send, the pre-image, the slot's occupancy, what
//! Present_Value will do, and the confirmation tier. Pure: no I/O. What a
//! write at a priority does is `bacnet-ops`' analysis
//! ([`bacnet_ops::write::commands`], [`bacnet_ops::write::effect`]), the
//! one [`Device::preview_write`](bacnet_ops::Device::preview_write) makes;
//! the ledger's part (whose command a slot holds) and the tiers are the
//! tool's.
//!
//! Tiers (`docs/design/tui.md` section 5): the stronger of a write's
//! priority's tier and the table's for its object type and property
//! ([`tiers`], #2973); with no priority, the table's alone:
//!
//! | Change | Tier |
//! |---|---|
//! | a property on the allow-list, at priority 9 to 16 or with none | T1 |
//! | priorities 3, 4, 7 and 8; relinquishing another commander's slot; a batch; at any priority, a property on neither list | T2 |
//! | priorities 1, 2 and 5 (life safety and critical equipment, Table 19-1); at any priority, the named group with a commanding or safety effect | T3 |
//! | priority 6, kept for minimum on and off times (Clause 19.2.3) | blocked, or T3 with `dangerous = true` |
//!
//! A write that reaches a File its device's BACnet/SC ports name, or any
//! File when they couldn't be learned, is raised to the strongest group,
//! for a person only, by what the desk read before it
//! ([`certs`](super::certs), #3117).

use bacnet_encoding::primitives::encode_property_value;
use bacnet_ops::format::{Floats, RawRow, StateTexts, ValueFormat, decode_all};
use bacnet_ops::write::{commands, effect};
use bacnet_ops::{DeviceAddress, Priority};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use bytes::BytesMut;

use super::ledger::Entry;
use super::tiers::Reach;
use super::{Effect, Gate, Occupancy, Planned, Preview, Stored, Tier, WriteSpec, tiers};

/// What is read before a write, besides the target property.
pub(crate) const PRE_READ: [PropertyIdentifier; 4] = [
    PropertyIdentifier::PRESENT_VALUE,
    PropertyIdentifier::PRIORITY_ARRAY,
    PropertyIdentifier::RELINQUISH_DEFAULT,
    PropertyIdentifier::OUT_OF_SERVICE,
];

/// What was read before one write: the [`PRE_READ`] properties (and the
/// whole target property, for a write without an array index) as rows,
/// for an indexed write the element itself, or why it couldn't be, and for
/// a write that reaches a File's contents whether its device's ports make
/// it for a person only.
#[derive(Debug, Clone, Default)]
pub(crate) struct PreRead {
    /// The properties read by name.
    pub(crate) rows: Vec<RawRow>,
    /// The element an indexed write targets, as read just before it.
    /// `None` for a write without an index.
    pub(crate) element: Option<Result<Vec<u8>, String>>,
    /// Why the write is for a person only by what its device's BACnet/SC
    /// ports name ([`certs::judged`](super::certs::judged), #3117); `None`
    /// leaves it to the table.
    pub(crate) person_only: Option<&'static str>,
}

impl From<Vec<RawRow>> for PreRead {
    fn from(rows: Vec<RawRow>) -> Self {
        Self {
            rows,
            ..Self::default()
        }
    }
}

/// Why a write to an array's length (index 0) has no pre-image.
#[doc(hidden)]
pub const RESIZE: &str = "a resize can't be reverted";

/// Why a write whose old value, as read, doesn't decode has no pre-image:
/// the ledger keeps only what it can load again (#2985).
#[doc(hidden)]
pub const UNDECODED: &str = "the old value read doesn't decode, so this can't be reverted";

/// Why priority 6 is refused.
pub(crate) const PRIORITY_6: &str = "priority 6 is reserved for minimum on and off times \
     (Clause 19.2.3); a profile with dangerous = true allows it";

/// Why priorities 1, 2, 5 and 6 are T3.
const SAFETY_PRIORITY: &str = "this commands a life-safety, critical or reserved priority";

/// Why priorities 3, 4, 7 and 8 are T2.
const HIGH_PRIORITY: &str = "priorities 3, 4, 7 and 8 outrank the 9 to 16 routine writes use";

/// Why relinquishing another commander's slot is T2.
const OTHERS_SLOT: &str = "this relinquishes a slot another commander holds";

/// Why a batch is at least T2.
const BATCH: &str = "a WritePropertyMultiple batch is at least T2";

/// The revert of `entries`, all to the device at `address`, as a preview
/// of the writes that put their pre-images back, for a person to confirm
/// (#2185): each at the tier of the write it undoes, at least T1, listed
/// newest first, the order the desk sends them in ([`Entry::revert_order`],
/// #3050), whatever order `entries` come in. `None`
/// when they span devices (two instances, or an entry that went to another
/// address) or there are none; an entry whose old value is unknown is left
/// out, as revert leaves it. An entry written before #2560 keeps no
/// address: the caller names where its device is now. Addresses compare,
/// and the preview names its address, in their local form on a client
/// whose own network is numbered `own` ([`DeviceAddress::localized`]).
pub fn undo_preview(
    entries: &[Entry],
    address: &DeviceAddress,
    own: Option<u16>,
) -> Option<Preview> {
    let device = entries.first()?.device;
    let address = &address.clone().localized(own);
    if entries.iter().any(|e| {
        e.device != device
            || e.address
                .as_ref()
                .is_some_and(|at| at.clone().localized(own) != *address)
    }) {
        return None;
    }
    let mut entries: Vec<&Entry> = entries.iter().collect();
    entries.sort_by_key(|entry| entry.revert_order());
    let items: Vec<Planned> = entries
        .into_iter()
        .filter_map(|entry| {
            let (undo, object) = (entry.undo()?, entry.object()?);
            let relinquish = undo.bytes == super::NULL;
            let occupancy = undo_occupancy(entry);
            let property = entry.property();
            let (gate, why) = undo_gate(entry)?;
            let person_only = tiers::reach(object.object_type(), property).person_only();
            Some(Planned {
                spec: WriteSpec {
                    address: address.clone(),
                    device,
                    object,
                    property,
                    index: entry.index,
                    value: (!relinquish).then(|| undo.text.clone()),
                    priority: entry.priority,
                },
                priority: entry.priority,
                gate,
                why,
                person_only,
                value: undo,
                commandable: entry.commandable,
                before: Some(entry.written.clone()),
                occupancy,
                effect: Effect::NotPresentValue,
                out_of_service: None,
                notes: vec!["puts back the value from before the write".into()],
            })
        })
        .collect();
    let (gate, why) = overall(&items, false);
    Some(Preview {
        address: address.clone(),
        device,
        items,
        batch: false,
        reverts: true,
        gate,
        why,
    })
}

/// The tier of putting `entry`'s old value back, and why when it is above
/// T1 (#2968): a revert is a write, so it takes the tier of the write that
/// does it, the planner's for its object type, property and priority, its
/// slot counted as ours. It is planned as `dangerous`, since a priority 6
/// entry was written so, and undoing it is T3. `None` when the old value
/// is unknown or the object doesn't parse: nothing is sent then.
pub fn undo_gate(entry: &Entry) -> Option<(Gate, Option<&'static str>)> {
    let (undo, object) = (entry.undo()?, entry.object()?);
    let target = (object.object_type(), entry.property());
    let relinquish = undo.bytes == super::NULL;
    let occupancy = undo_occupancy(entry);
    Some(gate(target, entry.priority, relinquish, occupancy, true))
}

/// The slot an entry's revert writes: ours (what the entry wrote) for a
/// commandable write; none to hold for another property.
fn undo_occupancy(entry: &Entry) -> Occupancy {
    if entry.commandable {
        Occupancy::Ours
    } else {
        Occupancy::NotCommandable
    }
}

/// The tier of one write to `target` (its object type and property), and
/// why when it is above T1: the stronger of its priority's tier (a
/// priority stays only on a commandable Present_Value) and the table's
/// ([`tiers::reach`]), which is a floor at any priority (#2973). A device
/// that shows a Priority_Array for an Accumulator's or an Access Door's
/// Present_Value doesn't lower its tier; a plain value at 9 to 16 stays
/// T1. The named group gives its own reason at any priority; otherwise
/// the stronger side's reason, the priority's on a tie.
pub(crate) fn gate(
    (object_type, property): (ObjectType, PropertyIdentifier),
    priority: Option<u8>,
    relinquish: bool,
    occupancy: Occupancy,
    dangerous: bool,
) -> (Gate, Option<&'static str>) {
    let reach = tiers::reach(object_type, property);
    reached(reach, priority, relinquish, occupancy, dangerous)
}

/// [`gate`] for a write that reaches `reach`: the table's, or the
/// strongest group's when what the desk read raised it (#3117).
fn reached(
    reach: Reach,
    priority: Option<u8>,
    relinquish: bool,
    occupancy: Occupancy,
    dangerous: bool,
) -> (Gate, Option<&'static str>) {
    let (tier, why) = match priority {
        Some(6) if !dangerous => return (Gate::Blocked(PRIORITY_6.into()), None),
        _ if reach.commanding() => (Tier::T3, reach.why()),
        Some(1 | 2 | 5 | 6) => (Tier::T3, Some(SAFETY_PRIORITY)),
        Some(3 | 4 | 7 | 8) => (Tier::T2, Some(HIGH_PRIORITY)),
        Some(_) if relinquish && occupancy == Occupancy::Other => (Tier::T2, Some(OTHERS_SLOT)),
        Some(_) | None => (Tier::T1, None),
    };
    let (tier, why) = if reach.tier() > tier {
        (reach.tier(), reach.why())
    } else {
        (tier, why)
    };
    (Gate::Allowed(tier), why)
}

/// The tier of a whole change, and why: its strongest write's, at least T2
/// for a batch; blocked when any write is.
pub(crate) fn overall(items: &[Planned], batch: bool) -> (Gate, Option<&'static str>) {
    let (mut tier, mut why) = (Tier::T1, None);
    for item in items {
        match &item.gate {
            Gate::Blocked(reason) => {
                return (Gate::Blocked(format!("{}: {reason}", item.label())), None);
            }
            Gate::Allowed(t) if *t > tier => (tier, why) = (*t, item.why),
            Gate::Allowed(_) => {}
        }
    }
    if batch && tier < Tier::T2 {
        (tier, why) = (Tier::T2, Some(BATCH));
    }
    (Gate::Allowed(tier), why)
}

/// Why a batch names one target twice, if it does: the same (object,
/// property, index), or an element and the whole of one array. A
/// WritePropertyMultiple error names its first failed write by that
/// triple alone, with no priority, so a repeat would make the failed write
/// ambiguous and could leave an applied one untracked. An element and its
/// whole array would share one ledger entry before the device answers
/// either (#2988): a refusal of one could leave the other applied with no
/// entry, or an entry whose revert finds neither value.
pub(crate) fn repeated_target(specs: &[&WriteSpec]) -> Option<String> {
    let why = |spec: &WriteSpec, how: &str| {
        let object = bacnet_ops::label::object_label(spec.object);
        let property = bacnet_ops::label::kebab(spec.property);
        format!("a batch writes each property once; {object} {property} {how}")
    };
    specs.iter().enumerate().find_map(|(i, spec)| {
        let same = |e: &&&WriteSpec| (e.object, e.property) == (spec.object, spec.property);
        let earlier: Vec<Option<u32>> = specs[..i].iter().filter(same).map(|e| e.index).collect();
        if earlier.contains(&spec.index) {
            Some(why(spec, "appears twice"))
        } else if earlier
            .iter()
            .any(|index| index.is_none() != spec.index.is_none())
        {
            let how = "appears as an element and as the whole array: write them one at a time";
            Some(why(spec, how))
        } else {
            None
        }
    })
}

/// Build the preview of `specs` from `reads`, one per spec. `ours` says
/// whether the ledger wrote what a slot holds now (its encoded value).
pub(crate) fn preview(
    specs: &[WriteSpec],
    reads: &[PreRead],
    ours: impl Fn(&WriteSpec, Option<u8>, &[u8]) -> bool,
    dangerous: bool,
    batch: bool,
) -> Result<Preview, String> {
    let first = specs.first().ok_or("nothing to write")?;
    let (address, device) = (first.address.clone(), first.device);
    if let Some(why) = repeated_target(&specs.iter().collect::<Vec<_>>()) {
        return Err(why);
    }
    let items = specs
        .iter()
        .zip(reads)
        .map(|(spec, read)| plan(spec, read, &ours, dangerous))
        .collect::<Result<Vec<_>, _>>()?;
    let (gate, why) = overall(&items, batch);
    Ok(Preview {
        address,
        device,
        items,
        batch,
        reverts: false,
        gate,
        why,
    })
}

fn raw(rows: &[RawRow], property: PropertyIdentifier) -> Option<&[u8]> {
    rows.iter()
        .find(|(p, _)| *p == property)
        .and_then(|(_, value)| value.as_deref().ok())
}

fn first(data: &[u8]) -> Option<PropertyValue> {
    decode_all(data)?.into_iter().next()
}

/// Give a typed number the datatype the property already holds:
/// `parse_value_for` reads `42` as Unsigned, which an analog Present_Value
/// would refuse as the wrong datatype.
pub(crate) fn coerce(value: PropertyValue, like: Option<&PropertyValue>) -> PropertyValue {
    use PropertyValue as V;
    match (like, value) {
        (Some(V::Real(_)), V::Unsigned(n)) => V::Real(n as f32),
        (Some(V::Real(_)), V::Signed(n)) => V::Real(n as f32),
        (Some(V::Double(_)), V::Unsigned(n)) => V::Double(n as f64),
        (Some(V::Double(_)), V::Signed(n)) => V::Double(f64::from(n)),
        (Some(V::Double(_)), V::Real(n)) => V::Double(f64::from(n)),
        (Some(V::Enumerated(_)), V::Unsigned(n)) if n <= u64::from(u32::MAX) => {
            V::Enumerated(n as u32)
        }
        (Some(V::Signed(_)), V::Unsigned(n)) if n <= i32::MAX as u64 => V::Signed(n as i32),
        (_, value) => value,
    }
}

/// `value` encoded, with its text. Previews keep every digit of a float
/// ([`Floats::Exact`]): what is shown is what is sent.
fn stored(
    format: &ValueFormat<'_>,
    property: PropertyIdentifier,
    value: &PropertyValue,
) -> Result<Stored, String> {
    let mut buf = BytesMut::new();
    encode_property_value(&mut buf, value).map_err(|e| format!("cannot encode the value: {e}"))?;
    Ok(Stored {
        text: super::text::value(format, property, &buf),
        bytes: buf.to_vec(),
    })
}

/// One write's preview.
fn plan(
    spec: &WriteSpec,
    read: &PreRead,
    ours: &impl Fn(&WriteSpec, Option<u8>, &[u8]) -> bool,
    dangerous: bool,
) -> Result<Planned, String> {
    let rows = read.rows.as_slice();
    let texts = StateTexts::from_rows(rows);
    let format = ValueFormat::new(spec.object.object_type(), &texts, Floats::Exact);
    let present_value = spec.property == PropertyIdentifier::PRESENT_VALUE && spec.index.is_none();
    // No Priority_Array (or an error reading it) means not commandable. One
    // that was read but isn't 16 values can't be previewed honestly.
    let slots = match raw(rows, PropertyIdentifier::PRIORITY_ARRAY) {
        None => None,
        Some(bytes) => match commands(bytes) {
            Some(slots) => Some(slots),
            None if present_value => {
                return Err(
                    "the Priority_Array was read but isn't 16 values; refusing to write".into(),
                );
            }
            _ => None,
        },
    };
    let commandable = present_value && slots.is_some();
    // An indexed write's pre-image is the element, read on its own; when
    // that read failed the pre-image is unknown, and the note says why.
    // Index 0 is the array's length: writing it resizes the array, which
    // putting the old length back would not undo.
    let (current, unknown) = match (spec.index, &read.element) {
        (None, _) => (raw(rows, spec.property), None),
        (Some(0), _) => (None, Some(RESIZE.to_string())),
        (Some(_), Some(Ok(bytes))) => (Some(bytes.as_slice()), None),
        (Some(_), Some(Err(why))) => (
            None,
            Some(format!(
                "the element's old value could not be read ({why}), so this can't be reverted"
            )),
        ),
        (Some(_), None) => (
            None,
            Some("the element's old value was not read, so this can't be reverted".into()),
        ),
    };
    let default = raw(rows, PropertyIdentifier::RELINQUISH_DEFAULT);
    let mut notes = Vec::new();
    let value = match &spec.value {
        None => PropertyValue::Null,
        Some(text) => {
            let like = current.or(default).and_then(first);
            let typed = bacnet_ops::parse::parse_value_for(
                spec.object.object_type(),
                spec.property,
                spec.index,
                text,
            )?;
            coerce(typed, like.as_ref())
        }
    };
    // A typed `null` is a relinquish too, and is treated as one.
    let relinquish = value == PropertyValue::Null;
    if relinquish && !commandable {
        return Err(
            "relinquishing (NULL) needs a commandable Present_Value (one with a Priority_Array)"
                .into(),
        );
    }
    let value = stored(&format, spec.property, &value)?;
    let out_of_service = match raw(rows, PropertyIdentifier::OUT_OF_SERVICE).and_then(first) {
        Some(PropertyValue::Boolean(on)) => Some(on),
        _ => None,
    };
    let default_text =
        default.map(|d| super::text::value(&format, PropertyIdentifier::RELINQUISH_DEFAULT, d));
    let (priority, before, occupancy, effect) = match slots {
        Some(slots) if commandable => {
            let priority = match spec.priority {
                Some(level) => Priority::new(level).map_err(|refused| refused.to_string())?,
                None => Priority::LOWEST,
            };
            let before = match &slots[priority.index()] {
                PropertyValue::Null => None,
                held => Some(stored(&format, PropertyIdentifier::PRESENT_VALUE, held)?),
            };
            let occupancy = match &before {
                None => Occupancy::Empty,
                Some(held) if ours(spec, Some(priority.get()), &held.bytes) => Occupancy::Ours,
                Some(_) => Occupancy::Other,
            };
            let default = default_text.as_deref();
            let effect = effect(&format, &slots, priority, &value.bytes, default);
            (Some(priority.get()), before, occupancy, effect)
        }
        _ => {
            if spec.priority.is_some() {
                notes.push("not commandable: the priority is not sent (Clause 19.2.1)".into());
            }
            // The ledger keeps only an old value it can load again
            // (#2985): one that doesn't decode can't be put back.
            let before = match current {
                Some(bytes) if super::ledger::tagged(bytes).is_ok() => Some(Stored {
                    text: super::text::value(&format, spec.property, bytes),
                    bytes: bytes.to_vec(),
                }),
                Some(_) => {
                    notes.push(UNDECODED.into());
                    None
                }
                None => {
                    notes.push(unknown.clone().unwrap_or_else(|| {
                        "the old value could not be read, so this can't be reverted".into()
                    }));
                    None
                }
            };
            let effect = if spec.property == PropertyIdentifier::PRESENT_VALUE {
                if out_of_service == Some(false) {
                    notes.push(
                        "Out_Of_Service is FALSE: a device usually refuses this write".into(),
                    );
                }
                Effect::Changes {
                    from: before.as_ref().map_or("?".into(), |b| b.text.clone()),
                    to: value.text.clone(),
                }
            } else {
                Effect::NotPresentValue
            };
            (None, before, Occupancy::NotCommandable, effect)
        }
    };
    if occupancy == Occupancy::Other {
        notes.push(
            "the slot holds another commander's value; the write replaces it and they are not told"
                .into(),
        );
    }
    let reach = match read.person_only {
        Some(why) => Reach::PersonOnly(why),
        None => tiers::reach(spec.object.object_type(), spec.property),
    };
    let (gate, why) = reached(reach, priority, relinquish, occupancy, dangerous);
    Ok(Planned {
        spec: spec.clone(),
        priority,
        value,
        commandable,
        before,
        occupancy,
        effect,
        out_of_service,
        notes,
        gate,
        why,
        person_only: reach.person_only(),
    })
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "plan_batch_tests.rs"]
mod batch_tests;

#[cfg(test)]
#[path = "plan_undo_tests.rs"]
mod undo_tests;

#[cfg(test)]
#[path = "plan_person_tests.rs"]
mod person_tests;
