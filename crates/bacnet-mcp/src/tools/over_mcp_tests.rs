//! The tier a write takes over MCP (#2973): the table is a floor at any
//! priority, so a Present_Value off the allow-list that a device sends at
//! 16 (an Accumulator's, a vendor object's) is T3 here, where the TUI asks
//! `y`; a plain value at 16 stays T1. And what the write's confirmation
//! says of two values it shows alike (#2985), before them, and that each
//! value has a labelled line of its own (#3002), whatever it holds (#2993).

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
    let at = |what: &str| {
        shown
            .find(what)
            .unwrap_or_else(|| panic!("{what:?} in {shown}"))
    };
    assert!(at(&note) < at("  now:    \"www"), "before them: {shown}");
    preview.items[0].before = Some(Stored::null());
    let shown = message(&preview, Tier::T1, AddressStyle::Bip);
    assert!(
        shown.contains("\n  now:    NULL\n  writes: \"www") && !shown.contains(&note),
        "{shown}"
    );
}

/// Present_Value's two lines, cut alike, say they differ too, where the
/// slot written was empty and so differs plainly; and so do two values a
/// zero width joiner apart.
#[test]
fn the_confirmation_says_when_present_values_differ_past_what_it_shows() {
    let note = format!("  note: {}\n", bacnet_tool::safety::text::DIFFERS_UNSHOWN);
    let mut preview = at_16(ObjectType::CHARACTERSTRING_VALUE, Tier::T1);
    let long = |last: char| format!("\"{}{last}\"", "w".repeat(99));
    let mut says = |from: String, to: String| {
        preview.items[0].effect = Effect::Changes { from, to };
        let shown = message(&preview, Tier::T1, AddressStyle::Bip);
        assert!(shown.contains("\n  now:    NULL\n"), "{shown}");
        shown.contains(&note)
    };
    assert!(says(long('a'), long('b')));
    assert!(says("\"Fan 1\"".into(), "\"Fan\u{200d} 1\"".into()));
    assert!(!says("\"a\"".into(), long('b')));
}

/// An old value that couldn't be read is `?`, never NULL, which would read
/// as an empty slot.
#[test]
fn the_confirmation_shows_an_unread_old_value_as_a_question_mark() {
    let mut preview = at_16(ObjectType::ANALOG_VALUE, Tier::T1);
    preview.items[0].commandable = false;
    let shown = message(&preview, Tier::T1, AddressStyle::Bip);
    assert!(shown.contains("\n  now:    ?\n  writes: 1\n"), "{shown}");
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

/// Each value of the confirmation, Present_Value's two among them, is a
/// line of its own after its label, whatever a device's string holds: an
/// arrow between quotes, a line break before a label, a direction override
/// (each by its code, #2993), typographic quotes or right-to-left letters.
#[test]
fn each_value_has_a_labelled_line_of_its_own() {
    for (text, says) in [
        (r#"x" -> "safe"#, r#""x\" -> \"safe""#),
        (
            "a\n  writes: 5\u{202e}\t",
            r#""a\u{a}  writes: 5\u{202e}\u{9}""#,
        ),
        (
            "\u{5e9}\u{5dc}\u{201d} -> \u{201c}\u{5d5}",
            "\"\u{5e9}\u{5dc}\u{201d} -> \u{201c}\u{5d5}\"",
        ),
    ] {
        let mut preview = at_16(ObjectType::ANALOG_VALUE, Tier::T1);
        let item = &mut preview.items[0];
        item.before = Some(description(text));
        item.value = description("ok");
        item.effect = Effect::Changes {
            from: description(text).text,
            to: description("ok").text,
        };
        let shown = message(&preview, Tier::T1, AddressStyle::Bip);
        let lines: Vec<&str> = shown.lines().skip(1).collect();
        let now = format!("  now:    {says}");
        let present = format!("  Present_Value now:     {says}");
        assert_eq!(
            lines,
            [
                "- device 100 analog-value 1 present-value @16",
                &now,
                "  writes: \"ok\"",
                &present,
                "  Present_Value will be: \"ok\"",
                "Values are as the device reports them.",
            ],
            "{shown}"
        );
    }
}

/// No value line of the confirmation is over 80 columns, a character
/// outside ASCII counted as two, so a label inside a value never starts a
/// row of a host that wide; a value cut to that ends in `…`.
#[test]
fn a_value_keeps_to_80_columns_and_says_it_was_cut() {
    let columns = |line: &str| {
        line.chars()
            .map(|ch| if ch.is_ascii() { 1 } else { 2 })
            .sum()
    };
    for text in [
        format!("{}  writes: 5", "w".repeat(54)),
        format!("fan 1 off{}then on", " ".repeat(90)),
        "\u{4e2d}".repeat(60),
        "\u{ff8a}\u{ff9e}".repeat(60),
    ] {
        let mut preview = at_16(ObjectType::CHARACTERSTRING_VALUE, Tier::T1);
        let item = &mut preview.items[0];
        item.before = Some(description(&text));
        item.effect = Effect::Changes {
            from: description(&text).text,
            to: "\"ok\"".into(),
        };
        let shown = message(&preview, Tier::T1, AddressStyle::Bip);
        for line in shown.lines().filter(|line| line.contains(" now: ")) {
            let columns: usize = columns(line);
            assert!(columns <= 80, "{columns} columns: {line}");
            let whole = line.ends_with(&description(&text).text);
            assert!(whole || line.ends_with('…'), "{line}");
        }
        assert!(shown.contains('…'), "{shown}");
    }
}
