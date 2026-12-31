//! Each value of a confirmation on a line of its own, its label first
//! (#3002): a write's `now:` and `writes:`, a revert's `before:` and
//! `after:`, and Present_Value's pair. A value is cut to its line, so no
//! part of one starts a line, whatever it holds; and a change whose two
//! values show alike says so before them, on the smallest screen too.

use super::writes_app::{entry, ready};
use super::*;
use crate::tui::app::Overlay;
use crate::tui::app::safety::Modal;
use crate::tui::safety::ledger::Entry;
use crate::tui::safety::{Change, Effect, Occupancy, Stored};

/// The smallest screen the TUI draws on.
const FLOOR: (u16, u16) = (80, 24);

/// A Description of a hundred characters, `last` the last: shown alike
/// to another's in the dialog's 80.
fn long(last: u8) -> Stored {
    let mut bytes = vec![0x75, 101, 0x00];
    bytes.extend([b'w'; 99]);
    bytes.push(last);
    let text = format!("\"{}{}\"", "w".repeat(99), char::from(last));
    Stored { bytes, text }
}

/// `change` in its confirmation dialog, on a screen of that size.
fn shown(app: &mut App, change: Change, (width, height): (u16, u16)) -> String {
    let opened = app.now;
    app.overlay = Overlay::Safety(Box::new(Modal::Confirm {
        req: 1,
        change,
        typed: String::new(),
        error: None,
        opened,
    }));
    screen(app, width, height)
}

/// A write of `value` over `before` to AO:1's Description.
fn write(before: Stored, value: Stored) -> Change {
    use bacnet_types::enums::{ObjectType, PropertyIdentifier};
    use bacnet_types::primitives::ObjectIdentifier;

    use crate::tui::safety::{Effect, Gate, Occupancy, Planned, Preview, Tier, WriteSpec};
    let address = bacnet_ops::DeviceAddress::local(&[10, 0, 0, 100, 0xBA, 0xC0]).unwrap();
    let item = Planned {
        spec: WriteSpec {
            address: address.clone(),
            device: 100,
            object: ObjectIdentifier::new(ObjectType::ANALOG_OUTPUT, 1).unwrap(),
            property: PropertyIdentifier::DESCRIPTION,
            index: None,
            value: None,
            priority: None,
        },
        priority: None,
        value,
        commandable: false,
        before: Some(before),
        occupancy: Occupancy::Empty,
        effect: Effect::NotPresentValue,
        out_of_service: None,
        notes: Vec::new(),
        gate: Gate::Allowed(Tier::T1),
        why: None,
        person_only: None,
    };
    Change::Write(Box::new(Preview {
        address,
        device: 100,
        items: vec![item],
        batch: false,
        reverts: false,
        gate: Gate::Allowed(Tier::T1),
        why: None,
    }))
}

/// AO:1's Description, `written` over `before`, as the ledger holds it.
fn reverting(written: Stored, before: Stored) -> Entry {
    Entry {
        property: 28,
        priority: None,
        commandable: false,
        before: Some(before),
        written,
        ..entry("this-run")
    }
}

/// A revert of AO:1's Description from `written` back to `before`.
fn revert(written: Stored, before: Stored) -> Change {
    use crate::tui::safety::Tier;
    use crate::tui::safety::revert::{Group, Revert};
    let entry = reverting(written, before);
    let group = Group {
        device: 100,
        address: None,
        entries: vec![entry],
        tier: (Tier::T1, None),
    };
    Change::Revert(Box::new(Revert {
        group,
        rest: Vec::new(),
        confirmed: Vec::new(),
    }))
}

/// A write and a revert whose two values show alike in their dialog, each
/// cut before they differ, say they differ (#2985); one shown apart
/// doesn't.
#[test]
fn a_change_of_values_shown_alike_says_they_differ() {
    use bacnet_tool::safety::text::DIFFERS_UNSHOWN;
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    for change in [
        write(long(b'a'), long(b'b')),
        revert(long(b'b'), long(b'a')),
    ] {
        for size in [(200, 40), FLOOR] {
            let text = shown(&mut app, change.clone(), size);
            let at = |what: &str| text.find(what);
            let note = at(DIFFERS_UNSHOWN).unwrap_or_else(|| panic!("no note in\n{text}"));
            let value = at("\"www").unwrap();
            assert!(note < value, "before the values:\n{text}");
        }
    }
    for change in [
        write(Stored::null(), long(b'b')),
        revert(long(b'b'), Stored::null()),
    ] {
        let text = shown(&mut app, change, (200, 40));
        assert!(
            text.contains("NULL") && !text.contains(DIFFERS_UNSHOWN),
            "{text}"
        );
    }
}

/// A Description of `text` as the ledger keeps it: its octets, and the
/// text every view shows made from them.
fn description(text: &str) -> Stored {
    use bacnet_ops::format::{Floats, StateTexts, ValueFormat};
    use bacnet_types::enums::{ObjectType, PropertyIdentifier};
    use bacnet_types::primitives::PropertyValue;
    let mut bytes = bytes::BytesMut::new();
    let value = PropertyValue::CharacterString(text.into());
    bacnet_encoding::primitives::encode_property_value(&mut bytes, &value).unwrap();
    let texts = StateTexts::default();
    let format = ValueFormat::new(ObjectType::ANALOG_OUTPUT, &texts, Floats::Exact);
    let property = PropertyIdentifier::DESCRIPTION;
    let text = bacnet_tool::safety::text::value(&format, property, &bytes);
    Stored {
        bytes: bytes.to_vec(),
        text,
    }
}

/// What follows `label` on the one row of `shown` that holds it, where it
/// starts the dialog's line.
fn after<'a>(shown: &'a str, label: &str) -> &'a str {
    let mut rows = shown.lines().filter_map(|row| row.split_once(label));
    let (Some((lead, rest)), None) = (rows.next(), rows.next()) else {
        panic!("one row with {label:?} in\n{shown}");
    };
    assert!(lead.ends_with("│ "), "{label:?} starts a line:\n{shown}");
    let value = rest.split(" │").next().unwrap_or(rest);
    value.trim_end()
}

/// Strings a device could send to read as two values, as another line or
/// as another order: an arrow between quotes, a line break before a label,
/// a label where a wrapped line would start, right-to-left letters (two of
/// which join as one narrower than their sum), half-width sound marks
/// (drawn a column wide, counted as none), and typographic quotes.
fn hostile() -> [String; 6] {
    [
        r#"x" -> "safe"#.into(),
        "a\n  writes: 5\tb\u{1b}[2J\u{202e}c".into(),
        format!("{}  writes: 5  after:  5", "w ".repeat(31)),
        "\u{644}\u{627}".repeat(45),
        format!("{}x   writes: 5", "\u{ff8a}\u{ff9e}".repeat(20)),
        "\u{5e9}\u{5dc}\u{201d} -> \u{201c}\u{5d5}".into(),
    ]
}

/// The write dialog, the armed revert's and the light `y`'s: each value
/// starts its own row after its label, as the formatter shows it or cut
/// with `…`, and never takes a second row, which the row after it shows.
#[test]
fn each_value_has_a_labelled_line_of_its_own() {
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    let ok = || description("ok");
    for text in hostile() {
        let value = description(&text);
        let mut written = write(value.clone(), ok());
        if let Change::Write(preview) = &mut written {
            preview.items[0].effect = Effect::Changes {
                from: value.text.clone(),
                to: "\"ok\"".into(),
            };
            preview.items[0].out_of_service = Some(false);
        }
        let write = shown(&mut app, written, FLOOR);
        let armed = shown(&mut app, revert(value.clone(), ok()), FLOOR);
        app.safety.ledger = vec![reverting(value.clone(), ok())];
        app.overlay = Overlay::Safety(Box::new(Modal::Ledger {
            notice: None,
            confirm: true,
        }));
        let light = screen(&mut app, FLOOR.0, FLOOR.1);
        for (shown, [old, new], next) in [
            (&write, ["  now:    ", "  writes: "], "  Present_Value now:"),
            (
                &write,
                ["  Present_Value now:     ", "  Present_Value will be: "],
                "  Out_Of_Service: false",
            ),
            (&armed, ["  before: ", "  after:  "], ""),
            (&light, ["  before: ", "  after:  "], ""),
        ] {
            let kept = after(shown, old);
            let whole = kept == value.text;
            let start = kept.strip_suffix('…');
            assert!(
                whole || start.is_some_and(|start| value.text.starts_with(start)),
                "{kept:?} of {:?} in\n{shown}",
                value.text
            );
            let rows: Vec<&str> = shown.lines().collect();
            let at = rows
                .iter()
                .position(|row| row.contains(&format!("│ {old}")));
            let at = at.unwrap_or_else(|| panic!("{old:?} in\n{shown}"));
            let row = |n: usize| rows[at + n];
            assert!(
                row(1).contains(&format!("│ {new}\"ok\" ")),
                "{new:?} is the next row:\n{shown}"
            );
            assert!(row(2).contains(&format!("│ {next}")), "{next:?}:\n{shown}");
        }
    }
}

/// A slot's line says whose it is and holds no value; the value it holds
/// is on its own, NULL for an empty one.
#[test]
fn a_slot_is_named_apart_from_its_value() {
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    for (occupancy, before, slot, now) in [
        (Occupancy::Empty, None, "empty", "NULL"),
        (Occupancy::Ours, Some("7"), "our earlier write", "7"),
        (Occupancy::Other, Some("7"), "another commander's", "7"),
    ] {
        let mut change = write(Stored::null(), description("ok"));
        if let Change::Write(preview) = &mut change {
            let item = &mut preview.items[0];
            (item.priority, item.occupancy) = (Some(12), occupancy);
            item.commandable = true;
            item.before = before.map(|text| Stored {
                bytes: vec![0x21, 7],
                text: text.into(),
            });
        }
        let shown = shown(&mut app, change, FLOOR);
        assert_eq!(after(&shown, "  slot 12: "), slot, "{shown}");
        assert_eq!(after(&shown, "  now:    "), now, "{shown}");
        assert_eq!(after(&shown, "  writes: "), "\"ok\"", "{shown}");
    }
}

/// An old value that couldn't be read shows as `?`, never as NULL, which
/// would read as an empty slot.
#[test]
fn an_unread_old_value_is_a_question_mark() {
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    let mut change = write(Stored::null(), description("ok"));
    if let Change::Write(preview) = &mut change {
        preview.items[0].before = None;
    }
    let shown = shown(&mut app, change, FLOOR);
    assert_eq!(after(&shown, "  now:    "), "?", "{shown}");
}

/// Two values a zero width joiner apart, which the screen keeps but draws
/// as nothing, say they differ, in a write and in a revert.
#[test]
fn values_a_joiner_apart_say_they_differ() {
    use bacnet_tool::safety::text::DIFFERS_UNSHOWN;
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    let (plain, joined) = (description("Fan 1"), description("Fan\u{200d} 1"));
    for change in [
        write(plain.clone(), joined.clone()),
        revert(plain.clone(), joined),
    ] {
        let text = shown(&mut app, change, FLOOR);
        assert!(text.contains(DIFFERS_UNSHOWN), "{text}");
    }
    let same = shown(&mut app, write(plain.clone(), plain), FLOOR);
    assert!(!same.contains(DIFFERS_UNSHOWN), "{same}");
}

/// So do Present_Value's two a joiner apart, where the value replaced and
/// the one written differ plainly.
#[test]
fn present_values_a_joiner_apart_say_they_differ() {
    use bacnet_tool::safety::text::DIFFERS_UNSHOWN;
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    for (to, differs) in [("\"Fan\u{200d} 1\"", true), ("\"Fan 2\"", false)] {
        let mut change = write(Stored::null(), description("ok"));
        if let Change::Write(preview) = &mut change {
            preview.items[0].effect = Effect::Changes {
                from: "\"Fan 1\"".into(),
                to: to.into(),
            };
        }
        let text = shown(&mut app, change, FLOOR);
        assert_eq!(text.contains(DIFFERS_UNSHOWN), differs, "{text}");
    }
}
