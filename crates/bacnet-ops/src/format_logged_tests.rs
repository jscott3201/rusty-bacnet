//! `format::LogColumns::read_state_texts`, an async reader, run under
//! Tokio. The formatter's other tests are `bacnet-ops-core`'s, which has
//! no runtime.

use bacnet_encoding::constructed::encode_device_object_property_reference;
use bacnet_types::constructed::BACnetDeviceObjectPropertyReference;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::BytesMut;
use std::ops::ControlFlow;

use crate::format::{
    Floats, LogColumns, LoggedProperty, MAX_STATE_TEXT_OBJECTS, StateTexts, ValueFormat,
};

fn reference(
    object_type: ObjectType,
    instance: u32,
    property: PropertyIdentifier,
) -> BACnetDeviceObjectPropertyReference {
    BACnetDeviceObjectPropertyReference::new_local(
        ObjectIdentifier::new(object_type, instance).unwrap(),
        property.to_raw(),
    )
}

/// References encoded back to back, as a whole read of the property
/// carries them.
fn encoded(references: &[BACnetDeviceObjectPropertyReference]) -> Vec<u8> {
    let mut buf = BytesMut::new();
    for reference in references {
        encode_device_object_property_reference(&mut buf, reference);
    }
    buf.to_vec()
}

fn state_column(object_type: ObjectType, instance: u32) -> Option<LoggedProperty> {
    Some(LoggedProperty {
        object: ObjectIdentifier::new(object_type, instance).unwrap(),
        property: PropertyIdentifier::PRESENT_VALUE,
        index: None,
        device: None,
    })
}

/// Column `index` of `columns`, as text, named with its state texts.
fn named(columns: &LogColumns, index: usize, value: &PropertyValue) -> String {
    ValueFormat::new(
        ObjectType::TREND_LOG,
        columns.state_texts(index),
        Floats::Exact,
    )
    .logged(columns.column(index), value)
}

/// A binary and a multi-state column are named with their objects' state
/// texts; a state outside a short State_Text, an empty text and a column
/// without texts keep today's names (#2122).
#[tokio::test]
async fn state_texts_name_binary_and_multi_state_columns() {
    let mut columns: LogColumns = [
        state_column(ObjectType::BINARY_VALUE, 1),
        state_column(ObjectType::MULTI_STATE_VALUE, 1),
        state_column(ObjectType::MULTI_STATE_INPUT, 2),
    ]
    .into_iter()
    .collect();
    columns
        .read_state_texts(Some(5), |object| async move {
            ControlFlow::Continue(match object.object_type() {
                ObjectType::BINARY_VALUE => StateTexts {
                    active: Some("Running".into()),
                    inactive: Some(String::new()),
                    states: Vec::new(),
                },
                ObjectType::MULTI_STATE_VALUE => StateTexts {
                    states: vec!["Off".into(), "Lo\nw".into(), "x".repeat(200)],
                    ..StateTexts::default()
                },
                // A refused read.
                _ => StateTexts::default(),
            })
        })
        .await;
    let enumerated = PropertyValue::Enumerated;
    assert_eq!(named(&columns, 0, &enumerated(1)), "active (Running)");
    assert_eq!(named(&columns, 0, &enumerated(0)), "inactive", "empty text");
    // Control characters in a device's text show as spaces.
    assert_eq!(named(&columns, 1, &PropertyValue::Unsigned(2)), "2 (Lo w)");
    assert_eq!(named(&columns, 1, &PropertyValue::Unsigned(1)), "1 (Off)");
    // Past the end of State_Text, and state 0, which no text names.
    assert!(named(&columns, 1, &PropertyValue::Unsigned(3)).starts_with("3 (xxx"));
    assert_eq!(named(&columns, 1, &PropertyValue::Unsigned(4)), "4");
    assert_eq!(named(&columns, 1, &PropertyValue::Unsigned(0)), "0");
    assert_eq!(named(&columns, 2, &PropertyValue::Unsigned(2)), "2");
    // The typed form keeps the formatter's own names: no device text.
    let typed = ValueFormat::new(ObjectType::TREND_LOG, columns.state_texts(0), Floats::Exact)
        .logged_data(columns.column(0), &enumerated(1));
    assert!(!typed.may_hold_device_text(), "{typed:?}");
    // Shown cleaned and cut; kept raw for a front end that cleans its own.
    let cut = "x".repeat(crate::format::MAX_NAME_CHARS);
    assert_eq!(columns.state_texts(1).states, ["Off", "Lo w", cut.as_str()]);
    assert_eq!(columns.raw_state_texts(1).states[1], "Lo\nw");
    assert_eq!(columns.raw_state_texts(1).states[2], "x".repeat(200));
    assert_eq!(columns.raw_state_texts(2), &StateTexts::default());
    assert_eq!(columns.state_texts(9), &StateTexts::default());
}

/// Texts are read only for state columns, once an object, on the log's own
/// device, for at most MAX_STATE_TEXT_OBJECTS objects, and a break ends
/// the reading (#2122).
#[tokio::test]
async fn state_texts_are_read_once_an_object_within_the_cap() {
    let on = |device| {
        Some(LoggedProperty {
            device,
            ..state_column(ObjectType::BINARY_INPUT, 3).unwrap()
        })
    };
    let mut wanted: Vec<Option<LoggedProperty>> = vec![
        state_column(ObjectType::MULTI_STATE_VALUE, 1),
        // The same object again, a non-state property, a non-state object,
        // an empty member, and a binary input on this device and another.
        state_column(ObjectType::MULTI_STATE_VALUE, 1),
        Some(LoggedProperty {
            property: PropertyIdentifier::STATUS_FLAGS,
            ..state_column(ObjectType::MULTI_STATE_VALUE, 2).unwrap()
        }),
        state_column(ObjectType::ANALOG_VALUE, 1),
        None,
        on(Some(5)),
        on(Some(6)),
    ];
    wanted.extend((10..20).map(|instance| state_column(ObjectType::BINARY_VALUE, instance)));
    let oid = |object_type, instance| ObjectIdentifier::new(object_type, instance).unwrap();

    let mut asked = Vec::new();
    let mut columns: LogColumns = wanted.iter().copied().collect();
    columns
        .read_state_texts(Some(5), |object| {
            asked.push(object);
            async { ControlFlow::Continue(StateTexts::default()) }
        })
        .await;
    assert_eq!(asked.len(), MAX_STATE_TEXT_OBJECTS, "{asked:?}");
    assert_eq!(asked[0], oid(ObjectType::MULTI_STATE_VALUE, 1));
    assert_eq!(asked[1], oid(ObjectType::BINARY_INPUT, 3));
    assert_eq!(asked[2], oid(ObjectType::BINARY_VALUE, 10));

    // A log device the client doesn't know reads only unqualified ones.
    let mut asked = Vec::new();
    let mut columns: LogColumns = wanted.iter().copied().collect();
    columns
        .read_state_texts(None, |object| {
            asked.push(object);
            async { ControlFlow::Continue(StateTexts::default()) }
        })
        .await;
    assert!(
        !asked.contains(&oid(ObjectType::BINARY_INPUT, 3)),
        "{asked:?}"
    );

    // A break ends the reading, and the columns read before it keep their
    // texts.
    let mut columns: LogColumns = wanted.iter().copied().collect();
    let mut calls = 0;
    columns
        .read_state_texts(Some(5), |_| {
            calls += 1;
            let first = calls == 1;
            async move {
                if first {
                    ControlFlow::Continue(StateTexts {
                        states: vec!["Off".into()],
                        ..StateTexts::default()
                    })
                } else {
                    ControlFlow::Break(())
                }
            }
        })
        .await;
    assert_eq!(calls, 2);
    assert_eq!(columns.state_texts(0).states, ["Off"]);
    assert_eq!(columns.state_texts(1).states, ["Off"], "the same object");
    assert_eq!(columns.state_texts(5), &StateTexts::default());

    // No state column: nothing is read.
    let mut plain = LogColumns::decode(&encoded(&[reference(
        ObjectType::ANALOG_INPUT,
        1,
        PropertyIdentifier::PRESENT_VALUE,
    )]));
    plain
        .read_state_texts(Some(5), |_| async {
            panic!("an analog column has no state texts")
        })
        .await;
}
