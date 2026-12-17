//! Tests of the write preview: occupancy, effects, tiers and refusals.

use bacnet_ops::format::PropertyError;
use bacnet_types::enums::{ErrorClass, ErrorCode, ObjectType};
use bacnet_types::error::RemoteError;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::Bytes;

use super::*;

fn encoded(values: &[PropertyValue]) -> Vec<u8> {
    let mut buf = BytesMut::new();
    for value in values {
        encode_property_value(&mut buf, value).unwrap();
    }
    buf.to_vec()
}

/// AO:1 of the lab: 55 at priority 10, Relinquish_Default 0.
fn ao1() -> Vec<RawRow> {
    let mut slots = vec![PropertyValue::Null; 16];
    slots[9] = PropertyValue::Real(55.0);
    vec![
        (
            PropertyIdentifier::PRESENT_VALUE,
            Ok(Bytes::from(encoded(&[PropertyValue::Real(55.0)]))),
        ),
        (
            PropertyIdentifier::PRIORITY_ARRAY,
            Ok(Bytes::from(encoded(&slots))),
        ),
        (
            PropertyIdentifier::RELINQUISH_DEFAULT,
            Ok(Bytes::from(encoded(&[PropertyValue::Real(0.0)]))),
        ),
        (
            PropertyIdentifier::OUT_OF_SERVICE,
            Ok(Bytes::from(encoded(&[PropertyValue::Boolean(false)]))),
        ),
    ]
}

fn spec(value: Option<&str>, priority: u8) -> WriteSpec {
    WriteSpec {
        address: DeviceAddress::local(&[10, 0, 0, 100, 0xBA, 0xC0]).unwrap(),
        device: 100,
        object: ObjectIdentifier::new(ObjectType::ANALOG_OUTPUT, 1).unwrap(),
        property: PropertyIdentifier::PRESENT_VALUE,
        index: None,
        value: value.map(str::to_string),
        priority: Some(priority),
    }
}

fn one(spec: WriteSpec) -> Planned {
    let preview = preview(&[spec], &[ao1().into()], |_, _, _| false, false, false).unwrap();
    preview.items.into_iter().next().unwrap()
}

#[test]
fn a_weaker_priority_leaves_present_value_alone() {
    let planned = one(spec(Some("42"), 12));
    let ten = bacnet_ops::Priority::new(10).ok();
    assert_eq!(planned.effect, Effect::Unchanged { held_by: ten });
    assert_eq!(planned.occupancy, Occupancy::Empty);
    assert_eq!(planned.gate, Gate::Allowed(Tier::T1));
    // The integer was sent as the REAL the object holds.
    assert_eq!(planned.value.bytes, encoded(&[PropertyValue::Real(42.0)]));
}

#[test]
fn a_preview_keeps_every_digit_of_a_float() {
    // The screens round to six digits; a preview shows what is sent.
    let planned = one(spec(Some("72.12345"), 8));
    assert_eq!(planned.value.text, "72.12345");
    assert_eq!(
        planned.effect,
        Effect::Changes {
            from: "55".into(),
            to: "72.12345".into()
        }
    );
}

#[test]
fn a_binary_preview_names_the_states() {
    let mut slots = vec![PropertyValue::Null; 16];
    slots[7] = PropertyValue::Enumerated(1);
    let rows = vec![
        (
            PropertyIdentifier::PRESENT_VALUE,
            Ok(Bytes::from(encoded(&[PropertyValue::Enumerated(1)]))),
        ),
        (
            PropertyIdentifier::PRIORITY_ARRAY,
            Ok(Bytes::from(encoded(&slots))),
        ),
        (
            PropertyIdentifier::RELINQUISH_DEFAULT,
            Ok(Bytes::from(encoded(&[PropertyValue::Enumerated(0)]))),
        ),
    ];
    let spec = WriteSpec {
        object: ObjectIdentifier::new(ObjectType::BINARY_OUTPUT, 1).unwrap(),
        value: None,
        ..spec(None, 8)
    };
    let preview = preview(&[spec], &[rows.into()], |_, _, _| true, false, false).unwrap();
    assert_eq!(
        preview.items[0].effect,
        Effect::Changes {
            from: "active".into(),
            to: "inactive".into()
        }
    );
}

#[test]
fn priority_8_changes_present_value_and_needs_t2() {
    let planned = one(spec(Some("42"), 8));
    assert_eq!(
        planned.effect,
        Effect::Changes {
            from: "55".into(),
            to: "42".into()
        }
    );
    assert_eq!(planned.gate, Gate::Allowed(Tier::T2));
    assert_eq!(planned.before, None, "slot 8 was empty");
}

/// AO:1's Present_Value, the target of the priority tests.
const AO_PV: (ObjectType, PropertyIdentifier) =
    (ObjectType::ANALOG_OUTPUT, PropertyIdentifier::PRESENT_VALUE);

#[test]
fn tiers_follow_the_priority() {
    let tier = |p| gate(AO_PV, Some(p), false, Occupancy::Empty, false).0;
    for p in [1, 2, 5] {
        assert_eq!(tier(p), Gate::Allowed(Tier::T3), "priority {p}");
    }
    for p in [3, 4, 7, 8] {
        assert_eq!(tier(p), Gate::Allowed(Tier::T2), "priority {p}");
    }
    for p in 9..=16 {
        assert_eq!(tier(p), Gate::Allowed(Tier::T1), "priority {p}");
    }
    assert!(matches!(tier(6), Gate::Blocked(_)));
    assert_eq!(
        gate(AO_PV, Some(6), false, Occupancy::Empty, true).0,
        Gate::Allowed(Tier::T3),
        "dangerous allows it at T3"
    );
    let (relinquish, why) = gate(AO_PV, Some(12), true, Occupancy::Other, false);
    assert_eq!(
        relinquish,
        Gate::Allowed(Tier::T2),
        "relinquishing someone else's slot"
    );
    assert!(why.unwrap().contains("another commander"), "{why:?}");
    let (oos, why) = gate(
        (
            ObjectType::ANALOG_OUTPUT,
            PropertyIdentifier::OUT_OF_SERVICE,
        ),
        None,
        false,
        Occupancy::NotCommandable,
        false,
    );
    assert_eq!(oos, Gate::Allowed(Tier::T2));
    assert!(why.unwrap().contains("Out_Of_Service"), "{why:?}");
}

/// A write with no priority takes its tier from the object type and
/// property (#2973), and the strongest group stays T3 even when a device
/// shows a Priority_Array for it.
#[test]
fn with_no_priority_the_table_decides() {
    let no_priority = |object_type, property| {
        gate(
            (object_type, property),
            None,
            false,
            Occupancy::NotCommandable,
            false,
        )
    };
    let (command, why) = no_priority(ObjectType::COMMAND, PropertyIdentifier::PRESENT_VALUE);
    assert_eq!(command, Gate::Allowed(Tier::T3));
    assert!(why.unwrap().contains("action list"), "{why:?}");
    let (claimed, _) = gate(
        (ObjectType::COMMAND, PropertyIdentifier::PRESENT_VALUE),
        Some(16),
        false,
        Occupancy::Empty,
        false,
    );
    assert_eq!(claimed, Gate::Allowed(Tier::T3), "a claimed Priority_Array");
    let (limit, why) = no_priority(ObjectType::ANALOG_VALUE, PropertyIdentifier::HIGH_LIMIT);
    assert_eq!(limit, Gate::Allowed(Tier::T3));
    assert!(why.is_some());
    let (plain, why) = no_priority(ObjectType::ANALOG_VALUE, PropertyIdentifier::PRESENT_VALUE);
    assert_eq!((plain, why), (Gate::Allowed(Tier::T1), None));
    let (unlisted, why) = no_priority(ObjectType::ANALOG_VALUE, PropertyIdentifier::RELIABILITY);
    assert_eq!(unlisted, Gate::Allowed(Tier::T2));
    assert!(why.is_some());
}

/// The named group holds T3 at any priority (#2973): a device that shows
/// a Priority_Array for an Access Door's or a Schedule's Present_Value
/// doesn't lower its tier to the priority's. A plain value at a priority
/// keeps the priority's tier; an unlisted one keeps the table's T2.
#[test]
fn the_named_group_is_t3_at_any_priority() {
    let at = |object_type, priority| {
        let target = (object_type, PropertyIdentifier::PRESENT_VALUE);
        gate(target, priority, false, Occupancy::Empty, false)
    };
    for object_type in [ObjectType::ACCESS_DOOR, ObjectType::SCHEDULE] {
        for priority in [None, Some(16), Some(9)] {
            let (gate, why) = at(object_type, priority);
            assert_eq!(
                gate,
                Gate::Allowed(Tier::T3),
                "{object_type:?} {priority:?}"
            );
            assert!(why.is_some());
        }
    }
    assert_eq!(
        at(ObjectType::ANALOG_VALUE, Some(16)),
        (Gate::Allowed(Tier::T1), None)
    );
    assert_eq!(
        at(ObjectType::ACCUMULATOR, Some(16)).0,
        Gate::Allowed(Tier::T2)
    );
    // Through the whole preview: a Schedule whose device reports a
    // Priority_Array goes at priority 16, at T3.
    let spec = WriteSpec {
        object: ObjectIdentifier::new(ObjectType::SCHEDULE, 1).unwrap(),
        ..spec(Some("42"), 16)
    };
    let shown = preview(&[spec], &[ao1().into()], |_, _, _| false, false, false).unwrap();
    assert_eq!(shown.items[0].priority, Some(16), "commandable");
    assert_eq!(shown.gate, Gate::Allowed(Tier::T3));
    assert!(
        shown.why.is_some_and(|why| why.contains("Schedule")),
        "{:?}",
        shown.why
    );
}

/// The table is a floor at any priority (#2973): a device that shows a
/// Priority_Array for an Accumulator's or a vendor type's Present_Value
/// sends it at 16, and it is still T2, with the table's reason; a plain
/// value at 16 stays T1, and priority 8 is T2 either way. On a tie the
/// priority's reason stands: the table replaces it only when stronger.
#[test]
fn the_table_is_a_floor_at_any_priority() {
    let vendor = ObjectType::from_raw(130);
    for object_type in [ObjectType::ACCUMULATOR, vendor] {
        let spec = WriteSpec {
            object: ObjectIdentifier::new(object_type, 1).unwrap(),
            ..spec(Some("42"), 16)
        };
        let shown = preview(&[spec], &[ao1().into()], |_, _, _| false, false, false).unwrap();
        assert_eq!(shown.items[0].priority, Some(16), "commandable");
        assert_eq!(shown.gate, Gate::Allowed(Tier::T2), "{object_type:?}");
        assert!(
            shown.why.is_some_and(|why| why.contains("allow-list")),
            "{:?}",
            shown.why
        );
        let target = (object_type, PropertyIdentifier::PRESENT_VALUE);
        for priority in [Some(9), Some(16), Some(8)] {
            let (gate, why) = gate(target, priority, false, Occupancy::Empty, false);
            assert_eq!(
                gate,
                Gate::Allowed(Tier::T2),
                "{object_type:?} {priority:?}"
            );
            let reason = if priority == Some(8) {
                "outrank"
            } else {
                "allow-list"
            };
            assert!(why.is_some_and(|why| why.contains(reason)), "{why:?}");
        }
    }
    let plain = one(spec(Some("42"), 16));
    assert_eq!((plain.gate, plain.why), (Gate::Allowed(Tier::T1), None));
}

/// AV:1 with no Priority_Array: Present_Value 20, High_Limit 30.
fn av1() -> Vec<RawRow> {
    vec![
        (
            PropertyIdentifier::PRESENT_VALUE,
            Ok(Bytes::from(encoded(&[PropertyValue::Real(20.0)]))),
        ),
        (
            PropertyIdentifier::HIGH_LIMIT,
            Ok(Bytes::from(encoded(&[PropertyValue::Real(30.0)]))),
        ),
        (
            PropertyIdentifier::OUT_OF_SERVICE,
            Ok(Bytes::from(encoded(&[PropertyValue::Boolean(true)]))),
        ),
    ]
}

/// A write with no priority to `property` of `object`, over [`av1`]'s rows.
fn unprioritized(object: ObjectType, property: PropertyIdentifier, value: &str) -> Preview {
    let spec = WriteSpec {
        object: ObjectIdentifier::new(object, 1).unwrap(),
        property,
        priority: None,
        ..spec(Some(value), 16)
    };
    preview(&[spec], &[av1().into()], |_, _, _| false, false, false).unwrap()
}

#[test]
fn a_plain_value_with_no_priority_stays_t1() {
    let plain = unprioritized(
        ObjectType::ANALOG_VALUE,
        PropertyIdentifier::PRESENT_VALUE,
        "21",
    );
    assert!(!plain.items[0].commandable);
    assert_eq!(plain.items[0].priority, None);
    assert_eq!((plain.gate, plain.why), (Gate::Allowed(Tier::T1), None));
}

#[test]
fn an_alarm_limit_is_not_t1() {
    let limit = unprioritized(
        ObjectType::ANALOG_VALUE,
        PropertyIdentifier::HIGH_LIMIT,
        "40",
    );
    assert_eq!(limit.gate, Gate::Allowed(Tier::T3));
    assert_eq!(limit.why, limit.items[0].why);
    assert!(limit.why.is_some());
}

#[test]
fn a_command_objects_present_value_is_t3() {
    let command = unprioritized(ObjectType::COMMAND, PropertyIdentifier::PRESENT_VALUE, "1");
    assert_eq!(command.gate, Gate::Allowed(Tier::T3));
    let why = command.why.unwrap();
    assert!(why.contains("action list"), "{why}");
}

#[test]
fn relinquishing_the_slot_in_control_falls_back_and_marks_another_writer() {
    let planned = one(spec(None, 10));
    assert_eq!(planned.occupancy, Occupancy::Other);
    assert_eq!(planned.gate, Gate::Allowed(Tier::T2));
    assert_eq!(
        planned.effect,
        Effect::Changes {
            from: "55".into(),
            to: "0".into()
        }
    );
    assert_eq!(planned.before.unwrap().text, "55");
    let ours = preview(
        &[spec(None, 10)],
        &[ao1().into()],
        |_, _, _| true,
        false,
        false,
    )
    .unwrap();
    assert_eq!(ours.items[0].occupancy, Occupancy::Ours);
    assert_eq!(ours.gate, Gate::Allowed(Tier::T1));
}

/// `spec` for AO:2, a second object with the same rows.
fn other(value: Option<&str>, priority: u8) -> WriteSpec {
    WriteSpec {
        object: ObjectIdentifier::new(ObjectType::ANALOG_OUTPUT, 2).unwrap(),
        ..spec(value, priority)
    }
}

#[test]
fn a_batch_takes_its_strongest_tier_and_any_block() {
    let batch = preview(
        &[spec(Some("1"), 12), other(Some("2"), 13)],
        &[ao1().into(), ao1().into()],
        |_, _, _| false,
        false,
        true,
    )
    .unwrap();
    assert_eq!(batch.gate, Gate::Allowed(Tier::T2));
    assert_eq!(
        batch.why,
        Some(BATCH),
        "two T1 writes: the batch's own reason"
    );
    let blocked = preview(
        &[spec(Some("1"), 12), other(Some("2"), 6)],
        &[ao1().into(), ao1().into()],
        |_, _, _| false,
        false,
        true,
    )
    .unwrap();
    assert!(matches!(blocked.gate, Gate::Blocked(_)));
}

/// A WPM error names the failed write without its priority, so one
/// property twice (at two priorities) would be ambiguous.
#[test]
fn a_batch_may_not_name_one_property_twice() {
    let error = preview(
        &[spec(Some("1"), 8), spec(Some("2"), 9)],
        &[ao1().into(), ao1().into()],
        |_, _, _| false,
        false,
        true,
    )
    .unwrap_err();
    assert!(error.contains("appears twice"), "{error}");
}

#[test]
fn a_typed_null_is_a_relinquish() {
    // Slot 10 holds another commander's 55: relinquishing it is T2.
    let planned = one(spec(Some("null"), 10));
    assert_eq!(planned.value.bytes, super::super::NULL);
    assert_eq!(planned.gate, Gate::Allowed(Tier::T2));
    let mut description = spec(Some("null"), 12);
    description.property = PropertyIdentifier::DESCRIPTION;
    assert!(
        preview(
            &[description],
            &[ao1().into()],
            |_, _, _| false,
            false,
            false
        )
        .is_err()
    );
}

#[test]
fn a_slot_is_ours_only_by_its_current_value() {
    let fifty_five = encoded(&[PropertyValue::Real(55.0)]);
    let ours = |_: &WriteSpec, _: Option<u8>, now: &[u8]| now == fifty_five.as_slice();
    let planned = preview(&[spec(None, 10)], &[ao1().into()], ours, false, false).unwrap();
    assert_eq!(planned.items[0].occupancy, Occupancy::Ours);
    let wrote_other = |_: &WriteSpec, _: Option<u8>, now: &[u8]| now == [0x44, 0, 0, 0, 0];
    let planned = preview(
        &[spec(None, 10)],
        &[ao1().into()],
        wrote_other,
        false,
        false,
    )
    .unwrap();
    assert_eq!(planned.items[0].occupancy, Occupancy::Other);
    assert_eq!(planned.gate, Gate::Allowed(Tier::T2));
}

#[test]
fn a_priority_array_that_does_not_decode_refuses_the_write() {
    let mut rows = ao1();
    rows[1].1 = Ok(Bytes::from(encoded(&vec![PropertyValue::Null; 4])));
    let error = preview(
        &[spec(Some("1"), 12)],
        &[rows.clone().into()],
        |_, _, _| false,
        false,
        false,
    )
    .unwrap_err();
    assert!(error.contains("Priority_Array"), "{error}");
    rows[1].1 = Ok(Bytes::from_static(&[0xFF]));
    assert!(
        preview(
            &[spec(Some("1"), 12)],
            &[rows.into()],
            |_, _, _| false,
            false,
            false
        )
        .is_err()
    );
    // An error reading it means not commandable.
    let mut rows = ao1();
    rows[1].1 = Err(PropertyError::Remote(RemoteError::Error {
        class: ErrorClass::PROPERTY,
        code: ErrorCode::UNKNOWN_PROPERTY,
    }));
    let planned = preview(
        &[spec(Some("1"), 12)],
        &[rows.into()],
        |_, _, _| false,
        false,
        false,
    )
    .unwrap();
    assert!(!planned.items[0].commandable);
}

#[test]
fn a_non_commandable_property_keeps_its_old_value_as_the_pre_image() {
    let mut rows = ao1();
    rows.push((
        PropertyIdentifier::DESCRIPTION,
        Ok(Bytes::from(encoded(&[PropertyValue::CharacterString(
            "old".into(),
        )]))),
    ));
    let mut description = spec(Some("\"new\""), 12);
    description.property = PropertyIdentifier::DESCRIPTION;
    let planned = preview(
        &[description],
        &[rows.into()],
        |_, _, _| false,
        false,
        false,
    )
    .unwrap()
    .items
    .remove(0);
    assert_eq!(planned.priority, None);
    assert_eq!(planned.before.unwrap().text, "\"old\"");
    assert_eq!(planned.effect, Effect::NotPresentValue);
    let mut relinquish = spec(None, 12);
    relinquish.property = PropertyIdentifier::DESCRIPTION;
    assert!(
        preview(
            &[relinquish],
            &[ao1().into()],
            |_, _, _| false,
            false,
            false
        )
        .is_err()
    );
}

/// `state-text[2]` of MSV:1, with `element` as the element's read.
fn state_text(element: Option<Result<Vec<u8>, String>>) -> Planned {
    let spec = WriteSpec {
        object: ObjectIdentifier::new(ObjectType::MULTI_STATE_VALUE, 1).unwrap(),
        property: PropertyIdentifier::STATE_TEXT,
        index: Some(2),
        priority: None,
        ..spec(Some("\"Low\""), 12)
    };
    // The rows hold no State_Text: an indexed write reads its element alone.
    let read = PreRead {
        element,
        ..PreRead::default()
    };
    preview(&[spec], &[read], |_, _, _| false, false, false)
        .unwrap()
        .items
        .remove(0)
}

#[test]
fn an_indexed_write_keeps_the_element_as_its_pre_image() {
    let old = encoded(&[PropertyValue::CharacterString("State 2".into())]);
    let planned = state_text(Some(Ok(old.clone())));
    let before = planned.before.expect("the element's old value");
    assert_eq!(before.bytes, old);
    assert_eq!(before.text, "\"State 2\"");
    assert!(planned.notes.is_empty(), "{:?}", planned.notes);
}

#[test]
fn an_unreadable_element_leaves_the_pre_image_unknown_and_says_why() {
    let planned = state_text(Some(Err("PROPERTY:INVALID_ARRAY_INDEX".into())));
    assert_eq!(planned.before, None);
    assert!(
        planned
            .notes
            .iter()
            .any(|n| n.contains("INVALID_ARRAY_INDEX") && n.contains("can't be reverted")),
        "{:?}",
        planned.notes
    );
    assert_eq!(state_text(None).before, None, "never read");
}

/// An old value that doesn't decode (a string cut short) is no pre-image:
/// the ledger keeps only what it can load again (#2985), so the write
/// can't be reverted, and the note says why.
#[test]
fn an_old_value_that_does_not_decode_is_no_pre_image() {
    let planned = state_text(Some(Ok(vec![0x75, 0x05, 0x00])));
    assert_eq!(planned.before, None);
    assert!(
        planned.notes.iter().any(|n| n == UNDECODED),
        "{:?}",
        planned.notes
    );
}

/// Index 0 is the array's length: a resize, never reverted, even with
/// the old length in hand.
#[test]
fn writing_index_0_is_a_resize_with_no_pre_image() {
    let spec = WriteSpec {
        object: ObjectIdentifier::new(ObjectType::MULTI_STATE_VALUE, 1).unwrap(),
        property: PropertyIdentifier::STATE_TEXT,
        index: Some(0),
        priority: None,
        ..spec(Some("4"), 12)
    };
    let read = PreRead {
        element: Some(Ok(encoded(&[PropertyValue::Unsigned(3)]))),
        ..PreRead::default()
    };
    let planned = preview(&[spec], &[read], |_, _, _| false, false, false)
        .unwrap()
        .items
        .remove(0);
    assert_eq!(planned.before, None);
    assert!(
        planned.notes.iter().any(|n| n == RESIZE),
        "{:?}",
        planned.notes
    );
}

/// #2098: a DateTime Value's Priority_Array, as the server's object encodes
/// it, is sixteen slots, so a commanded write previews instead of refusing,
/// and names the date-time in control.
#[test]
fn a_date_time_value_previews_its_commanded_slot() {
    use bacnet_objects::traits::BACnetObject;
    use bacnet_objects::value_types::DateTimeValueObject;
    use bacnet_types::primitives::{Date, Time};

    let date = Date {
        year: 126,
        month: 10,
        day: 25,
        day_of_week: Date::UNSPECIFIED,
    };
    let time = Time {
        hour: 7,
        minute: 30,
        second: 0,
        hundredths: 0,
    };
    let set = PropertyValue::List(vec![PropertyValue::Date(date), PropertyValue::Time(time)]);
    let mut object = DateTimeValueObject::new(1, "DTV-1").unwrap();
    object
        .write_property(
            PropertyIdentifier::PRESENT_VALUE,
            None,
            set.clone(),
            Some(10),
        )
        .unwrap();
    let read = |property| {
        let value = object.read_property(property, None).unwrap();
        let mut buf = BytesMut::new();
        encode_property_value(&mut buf, &value).unwrap();
        (property, Ok(buf.freeze()))
    };
    let plain = {
        let mut buf = BytesMut::new();
        encode_property_value(&mut buf, &set).unwrap();
        buf.to_vec()
    };
    let rows: Vec<RawRow> = vec![
        read(PropertyIdentifier::PRESENT_VALUE),
        read(PropertyIdentifier::PRIORITY_ARRAY),
        read(PropertyIdentifier::RELINQUISH_DEFAULT),
    ];
    let dtv = |text, priority| WriteSpec {
        object: ObjectIdentifier::new(ObjectType::DATETIME_VALUE, 1).unwrap(),
        ..spec(Some(text), priority)
    };
    let plan = |spec| {
        let read = PreRead::from(rows.clone());
        preview(
            &[spec],
            &[read],
            |_, _, held: &[u8]| held == plain,
            false,
            false,
        )
        .unwrap()
        .items
        .remove(0)
    };
    let planned = plan(dtv("2026-10-26 08:00", 8));
    assert!(planned.commandable);
    assert_eq!(
        planned.effect,
        Effect::Changes {
            from: "2026-10-25 07:30".into(),
            to: "2026-10-26 08:00".into()
        }
    );
    assert_eq!(planned.occupancy, Occupancy::Empty);
    // Over the held slot: the pre-image is the bare Date and Time a revert
    // writes back to Present_Value, not the slot's context-tagged choice.
    let planned = plan(dtv("2026-10-26 08:00", 10));
    let before = planned.before.expect("the slot is held");
    assert_eq!(before.bytes, plain);
    assert_eq!(before.text, "2026-10-25 07:30");
    assert_eq!(planned.occupancy, Occupancy::Ours);
}

/// The value written and Relinquish_Default, as the preview shows them,
/// are made as the ledger makes any value's text (#2985): a string of 600
/// characters shows its start, after how many of its octets were read.
#[test]
fn a_long_written_value_and_default_show_their_start() {
    let start = |letter: &str| format!("(first 512 of 605 octets) \"{}…", letter.repeat(172));
    let long = format!("\"{}\"", "q".repeat(600));
    let planned = one(spec(Some(&long), 8));
    assert_eq!(planned.value.text, start("q"));
    let mut rows = ao1();
    let default = PropertyValue::CharacterString("d".repeat(600));
    rows[2].1 = Ok(Bytes::from(encoded(&[default])));
    let preview = preview(
        &[spec(None, 10)],
        &[rows.into()],
        |_, _, _| false,
        false,
        false,
    );
    let planned = preview.unwrap().items.remove(0);
    let to = start("d");
    assert_eq!(
        planned.effect,
        Effect::Changes {
            from: "55".into(),
            to
        }
    );
}

/// An old value read during a session is shown no longer than the ledger
/// keeps a value (#2985): a State_Text of 300 strings, read whole, is kept
/// whole and shown as its first strings, cut and marked.
#[test]
fn a_long_old_value_is_kept_whole_and_shown_cut() {
    let mut bytes = Vec::new();
    for _ in 0..300 {
        bytes.extend([0x75, 21, 0x00]);
        bytes.extend([b's'; 20]);
    }
    let planned = state_text(Some(Ok(bytes.clone())));
    let before = planned.before.expect("kept");
    assert_eq!(before.bytes, bytes);
    let count = before.text.chars().count();
    assert!(count <= crate::safety::text::MAX_TEXT, "{count}");
    assert!(before.text.starts_with("(first "), "{}", before.text);
}
