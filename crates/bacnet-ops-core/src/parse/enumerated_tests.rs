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
use crate::format::{Floats, StateTexts, ValueFormat, name_value_text};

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
    // Unnamed, the enumeration known: a vendor's extension value of
    // Event_State, a life safety state, a binary state past active.
    reads_back(O::ANALOG_INPUT, P::EVENT_STATE, 600, "600");
    reads_back(O::LIFE_SAFETY_POINT, P::PRESENT_VALUE, 600, "600");
    reads_back(O::BINARY_INPUT, P::PRESENT_VALUE, 2, "2");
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
/// named object type (and a proprietary one of each), reads back as itself
/// typed for the same property: the formatter and the parser go by one
/// table of which properties have an enumeration.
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
    let (mut named, mut bare, mut explicit) = (0, 0, 0);
    for object_type in object_types {
        for &property in &properties {
            for raw in [0, 1, 4_000_000] {
                let text = shown(object_type, property, raw);
                assert_eq!(
                    parse_value_for(object_type, property, None, &text),
                    Ok(PropertyValue::Enumerated(raw)),
                    "{object_type} {property}: {raw} shown as {text:?}"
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
    assert!(
        named > 5_000 && bare > 1_000 && explicit > 10_000,
        "named {named}, bare {bare}, explicit {explicit}"
    );
}
