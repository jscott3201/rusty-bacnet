//! The tier a write takes over MCP (#2973): the table is a floor at any
//! priority, so a Present_Value off the allow-list that a device sends at
//! 16 (an Accumulator's, a vendor object's) is T3 here, where the TUI asks
//! `y`; a plain value at 16 stays T1. And what the write's confirmation
//! says of two values it shows alike (#2985), and of a string that would
//! imitate its two values (#2993).

use bacnet_ops::DeviceAddress;
use bacnet_ops::target::AddressStyle;
use bacnet_tool::safety::{Effect, Gate, Occupancy, Planned, Preview, Stored, Tier, WriteSpec};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;

use super::write::{message, over_mcp};

/// A one-write preview of `object_type`'s Present_Value at priority 16,
/// planned at `tier`.
fn at_16(object_type: ObjectType, tier: Tier) -> Preview {
    let address = DeviceAddress::local(&[10, 0, 0, 1, 0xBA, 0xC0]).unwrap();
    let item = Planned {
        spec: WriteSpec {
            address: address.clone(),
            device: 100,
            object: ObjectIdentifier::new(object_type, 1).unwrap(),
            property: PropertyIdentifier::PRESENT_VALUE,
            index: None,
            value: Some("1".into()),
            priority: Some(16),
        },
        priority: Some(16),
        value: Stored {
            bytes: vec![0x44, 0x3F, 0x80, 0x00, 0x00],
            text: "1".into(),
        },
        commandable: true,
        before: None,
        occupancy: Occupancy::Empty,
        effect: Effect::NotPresentValue,
        out_of_service: None,
        notes: Vec::new(),
        gate: Gate::Allowed(tier),
        why: None,
        person_only: None,
    };
    Preview {
        address,
        device: 100,
        items: vec![item],
        batch: false,
        reverts: false,
        gate: Gate::Allowed(tier),
        why: None,
    }
}

#[test]
fn a_raised_present_value_at_16_is_t3_over_mcp() {
    for object_type in [ObjectType::ACCUMULATOR, ObjectType::from_raw(130)] {
        let mut preview = at_16(object_type, Tier::T2);
        assert_eq!(
            over_mcp(&mut preview, Tier::T2),
            Tier::T3,
            "{object_type:?}"
        );
        assert_eq!(preview.gate, Gate::Allowed(Tier::T3));
        assert!(
            preview.why.is_some_and(|why| why.contains("allow-list")),
            "the table's reason: {:?}",
            preview.why
        );
    }
    let mut plain = at_16(ObjectType::ANALOG_VALUE, Tier::T1);
    assert_eq!(over_mcp(&mut plain, Tier::T1), Tier::T1);
    assert_eq!((plain.gate, plain.why), (Gate::Allowed(Tier::T1), None));
}

/// A write whose old and new values show alike in the confirmation, each
/// cut before they differ, says they differ (#2985); one shown apart
/// doesn't.
#[test]
fn the_confirmation_says_when_values_differ_past_what_it_shows() {
    let mut preview = at_16(ObjectType::ANALOG_VALUE, Tier::T1);
    let long = |last: u8| Stored {
        bytes: vec![last],
        text: format!("\"{}{}\"", "w".repeat(99), char::from(last)),
    };
    preview.items[0].before = Some(long(b'a'));
    preview.items[0].value = long(b'b');
    let note = format!("note: {}", bacnet_tool::safety::text::DIFFERS_UNSHOWN);
    let shown = message(&preview, Tier::T1, AddressStyle::Bip);
    assert!(shown.contains(&note), "{shown}");
    preview.items[0].before = Some(Stored::null());
    let shown = message(&preview, Tier::T1, AddressStyle::Bip);
    assert!(
        shown.contains(": NULL -> \"www") && !shown.contains(&note),
        "{shown}"
    );
}

/// A Description of `text` as the planner keeps it: its octets, and the
/// text made from them.
fn description(text: &str) -> Stored {
    use bacnet_ops::format::{Floats, StateTexts, ValueFormat};
    use bacnet_types::primitives::PropertyValue;
    let mut bytes = bytes::BytesMut::new();
    let value = PropertyValue::CharacterString(text.into());
    bacnet_encoding::primitives::encode_property_value(&mut bytes, &value).unwrap();
    let texts = StateTexts::default();
    let format = ValueFormat::new(ObjectType::ANALOG_VALUE, &texts, Floats::Exact);
    let property = PropertyIdentifier::DESCRIPTION;
    let text = bacnet_tool::safety::text::value(&format, property, &bytes);
    Stored {
        bytes: bytes.to_vec(),
        text,
    }
}

/// A device's string holding ` -> ` between quotes shows as one value in
/// the confirmation, its quotes escaped (#2993), and a right-to-left
/// override in one by its code, which the envelope's cleaning would
/// otherwise drop unseen.
#[test]
fn a_string_cant_imitate_the_confirmations_two_values() {
    let mut preview = at_16(ObjectType::ANALOG_VALUE, Tier::T1);
    preview.items[0].before = Some(description(r#"x" -> "safe"#));
    preview.items[0].value = description("ok");
    let shown = message(&preview, Tier::T1, AddressStyle::Bip);
    assert!(shown.contains(r#": "x\" -> \"safe" -> "ok""#), "{shown}");
    preview.items[0].before = Some(description("Fan\u{202e}1\t2"));
    let shown = message(&preview, Tier::T1, AddressStyle::Bip);
    assert!(
        shown.contains(r#": "Fan\u{202e}1\u{9}2" -> "ok""#),
        "{shown}"
    );
}
