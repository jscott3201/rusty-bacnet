//! An Enumerated as the formatter shows it reads back as the same value
//! (#3046): by name, as the bare number its property's enumeration doesn't
//! name, and as `enumerated:N` where no enumeration is known (a Tags value,
//! an ANY-typed value, a proprietary property), since a bare number there
//! reads back as an Unsigned.

use bacnet_encoding::constructed::encode_daily_schedule;
use bacnet_encoding::primitives::encode_property_value;
use bacnet_types::constructed::{BACnetNameValue, BACnetTimeValue};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{PropertyValue, Time};
use bytes::BytesMut;

use super::{parse_value, parse_value_for};
use crate::format::{Datum, Floats, StateTexts, ValueFormat, name_value_text};

type O = ObjectType;
type P = PropertyIdentifier;

/// A property no revision names, as a vendor's would be.
const PROPRIETARY: P = P::from_raw(1000);

fn encode(value: &PropertyValue) -> Vec<u8> {
    let mut buf = BytesMut::new();
    encode_property_value(&mut buf, value).unwrap();
    buf.to_vec()
}

/// An Enumerated read of `property` as the CLI prints it.
fn shown(object_type: ObjectType, property: PropertyIdentifier, raw: u32) -> String {
    let texts = StateTexts::default();
    ValueFormat::new(object_type, &texts, Floats::Exact)
        .value(property, &encode(&PropertyValue::Enumerated(raw)))
}

/// `raw` shows as `text` and reads back as itself, typed for the same
/// property.
#[track_caller]
fn reads_back(object_type: ObjectType, property: PropertyIdentifier, raw: u32, text: &str) {
    assert_eq!(shown(object_type, property, raw), text);
    assert_eq!(
        parse_value_for(object_type, property, None, text),
        Ok(PropertyValue::Enumerated(raw)),
        "{object_type} {property}: {text}"
    );
}

#[test]
fn each_form_of_an_enumerated_reads_back() {
    // Named: by the property's enumeration, and a binary object's state.
    reads_back(O::ANALOG_INPUT, P::EVENT_STATE, 2, "offnormal");
    reads_back(O::BINARY_VALUE, P::PRESENT_VALUE, 1, "active");
    // Named by the enumeration the object type gives the property.
    reads_back(O::LIFE_SAFETY_POINT, P::PRESENT_VALUE, 2, "alarm");
    reads_back(O::LIFE_SAFETY_ZONE, P::ALARM_VALUES, 3, "fault");
    reads_back(O::BINARY_LIGHTING_OUTPUT, P::PRESENT_VALUE, 1, "on");
    reads_back(O::BINARY_LIGHTING_OUTPUT, P::RELINQUISH_DEFAULT, 0, "off");
    reads_back(
        O::BINARY_LIGHTING_OUTPUT,
        P::FEEDBACK_VALUE,
        4,
        "warn-relinquish",
    );
    reads_back(O::ACCESS_DOOR, P::PRESENT_VALUE, 2, "pulse-unlock");
    reads_back(O::ACCESS_DOOR, P::RELINQUISH_DEFAULT, 0, "lock");
    reads_back(O::ACCESS_DOOR, P::ALARM_VALUES, 1, "alarm");
    reads_back(O::ACCESS_DOOR, P::MASKED_ALARM_VALUES, 1, "alarm");
    reads_back(O::LOAD_CONTROL, P::PRESENT_VALUE, 2, "shed-compliant");
    // Unnamed, the enumeration known: a vendor's extension value of
    // Event_State, a life safety state, a binary state past active.
    reads_back(O::ANALOG_INPUT, P::EVENT_STATE, 600, "600");
    reads_back(O::LIFE_SAFETY_POINT, P::PRESENT_VALUE, 600, "600");
    reads_back(O::BINARY_INPUT, P::PRESENT_VALUE, 2, "2");
    reads_back(O::BINARY_LIGHTING_OUTPUT, P::PRESENT_VALUE, 600, "600");
    // Unnamed, no enumeration known: a proprietary property, a
    // Schedule's ANY-typed Present_Value, and an Enumerated where the
    // property holds a number, which a bare number would be read as.
    reads_back(O::ANALOG_INPUT, PROPRIETARY, 3, "enumerated:3");
    reads_back(O::SCHEDULE, P::PRESENT_VALUE, 1, "enumerated:1");
    reads_back(O::ANALOG_VALUE, P::PRESENT_VALUE, 3, "enumerated:3");
    reads_back(O::MULTI_STATE_VALUE, P::PRESENT_VALUE, 3, "enumerated:3");
    // Tracking_Value is a life safety state only on the life safety
    // objects; a Lighting Output's is a REAL.
    reads_back(O::LIFE_SAFETY_ZONE, P::TRACKING_VALUE, 600, "600");
    reads_back(O::LIGHTING_OUTPUT, P::TRACKING_VALUE, 600, "enumerated:600");
    // The explicit form needs no property.
    assert_eq!(
        parse_value("enumerated:3"),
        Ok(PropertyValue::Enumerated(3))
    );
    assert_eq!(parse_value("3"), Ok(PropertyValue::Unsigned(3)));
}

#[test]
fn an_object_types_enumeration_names_the_text_and_the_data() {
    let texts = StateTexts::default();
    let door = ValueFormat::new(O::ACCESS_DOOR, &texts, Floats::Exact);
    let unlock = encode(&PropertyValue::Enumerated(1));
    // A Priority_Array slot is a command too.
    assert_eq!(door.value_at(P::PRIORITY_ARRAY, Some(8), &unlock), "unlock");
    assert_eq!(
        parse_value_for(O::ACCESS_DOOR, P::PRIORITY_ARRAY, Some(8), "unlock"),
        Ok(PropertyValue::Enumerated(1))
    );
    // The JSON names a value by the same enumeration as the text.
    for (object_type, property, raw, name) in [
        (O::LIFE_SAFETY_POINT, P::PRESENT_VALUE, 2, Some("alarm")),
        (O::BINARY_LIGHTING_OUTPUT, P::PRESENT_VALUE, 1, Some("on")),
        (O::ACCESS_DOOR, P::PRESENT_VALUE, 1, Some("unlock")),
        (
            O::LOAD_CONTROL,
            P::PRESENT_VALUE,
            1,
            Some("shed-request-pending"),
        ),
        (O::BINARY_VALUE, P::PRESENT_VALUE, 1, Some("active")),
        (O::ANALOG_INPUT, P::EVENT_STATE, 2, Some("offnormal")),
        (O::ANALOG_INPUT, P::EVENT_STATE, 600, None),
        (O::SCHEDULE, P::PRESENT_VALUE, 1, None),
    ] {
        let format = ValueFormat::new(object_type, &texts, Floats::Exact);
        assert_eq!(
            format.element_data(property, &PropertyValue::Enumerated(raw)),
            Datum::Enumerated {
                value: raw,
                name: name.map(String::from),
            },
            "{object_type} {property} {raw}"
        );
    }
}

#[test]
fn a_tags_enumerated_reads_back_as_an_enumerated() {
    let texts = StateTexts::default();
    let format = ValueFormat::new(O::ANALOG_INPUT, &texts, Floats::Exact);
    let tag = BACnetNameValue {
        name: "v".into(),
        value: Some(PropertyValue::Enumerated(3)),
    };
    assert_eq!(name_value_text(&format, &tag), "\"v\"=enumerated:3");
    // The same through a read of one Tags element.
    let element = [0x0a, 0, b'v', 0x91, 3];
    let text = format.value_at(P::TAGS, Some(1), &element);
    assert_eq!(text, "\"v\"=enumerated:3");
    let value = text.strip_prefix("\"v\"=").unwrap();
    assert_eq!(parse_value(value), Ok(PropertyValue::Enumerated(3)));
}

#[test]
fn a_schedule_day_with_an_enumerated_types_back_as_json() {
    let day = vec![BACnetTimeValue {
        time: Time {
            hour: 7,
            minute: 0,
            second: 0,
            hundredths: 0,
        },
        value: PropertyValue::Enumerated(1),
    }];
    let mut octets = BytesMut::new();
    encode_daily_schedule(&mut octets, &day).unwrap();
    let texts = StateTexts::default();
    let text = ValueFormat::new(O::SCHEDULE, &texts, Floats::Exact).value_at(
        P::WEEKLY_SCHEDULE,
        Some(1),
        &octets,
    );
    assert_eq!(text, "Mon 07:00 = enumerated:1");
    // The day's value, typed back in the JSON day form.
    assert_eq!(
        parse_value_for(
            O::SCHEDULE,
            P::WEEKLY_SCHEDULE,
            Some(1),
            r#"[["07:00", "enumerated:1"]]"#
        ),
        Ok(PropertyValue::ApplicationData(octets.to_vec()))
    );
}

/// Every Enumerated the formatter shows, for every named property of every
/// named object type (and a proprietary one of each), whole or at index 1,
/// with and without an object's state texts, reads back as itself typed for
/// the same property: the formatter and the parser go by one table of which
/// properties have an enumeration, and name by it.
#[test]
fn every_enumerated_shown_reads_back_for_its_property() {
    let object_types = O::ALL_NAMED
        .iter()
        .map(|&(_, object_type)| object_type)
        .chain([O::from_raw(600)]);
    let properties: Vec<P> = P::ALL_NAMED
        .iter()
        .map(|&(_, property)| property)
        .chain([PROPRIETARY])
        .collect();
    let plain = StateTexts::default();
    let texts = StateTexts {
        active: Some("On".into()),
        inactive: Some("Off".into()),
        states: vec!["Low".into(), "High".into()],
    };
    let (mut named, mut bare, mut explicit) = (0, 0, 0);
    for object_type in object_types {
        for &property in &properties {
            for (index, texts) in [(None, &plain), (Some(1), &plain), (None, &texts)] {
                let format = ValueFormat::new(object_type, texts, Floats::Exact);
                for raw in [0, 1, 4_000_000] {
                    let octets = encode(&PropertyValue::Enumerated(raw));
                    let text = format.value_at(property, index, &octets);
                    assert_eq!(
                        parse_value_for(object_type, property, index, &text),
                        Ok(PropertyValue::Enumerated(raw)),
                        "{object_type} {property} {index:?}: {raw} shown as {text:?}"
                    );
                    if text.starts_with("enumerated:") {
                        explicit += 1;
                    } else if text == raw.to_string() {
                        bare += 1;
                    } else {
                        named += 1;
                    }
                }
            }
        }
    }
    assert!(
        named > 15_000 && bare > 3_000 && explicit > 30_000,
        "named {named}, bare {bare}, explicit {explicit}"
    );
}
