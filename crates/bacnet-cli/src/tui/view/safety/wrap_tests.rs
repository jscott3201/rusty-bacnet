//! No row of a confirmation starts inside a value or a name (#3002),
//! whatever characters it holds: each line of the write dialog and of both
//! reverts, wrapped as ratatui draws it, is one row. Random texts of the
//! characters whose widths are counted in more than one way.

use bacnet_tool::safety::Stored;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;

use super::*;
use crate::tui::safety::ledger::{Origin, State};
use crate::tui::safety::{Effect, Gate, Occupancy, Planned, Tier, WriteSpec};

/// How many texts a run draws; `VALUE_LINE_CASES` sets another count.
const CASES: usize = 1_000;

/// Joining, combining, wide, right-to-left and half-width characters, the
/// joiner, a flag's and an emoji's parts, spaces and a label's own.
const AWKWARD: &str = "a \"\\:5\u{644}\u{627}\u{5e9}\u{4e2d}\u{1f468}\u{200d}\u{1f469}\u{1f3fd}\
     \u{1f1fa}\u{1f1f8}\u{301}\u{ff8a}\u{ff9e}\u{ff9f}\u{a0}\u{2003}\u{3000}\u{20e3}#\u{fe0f}\
     \u{e33}\u{e01}\u{1100}\u{1161}\u{11a8}\u{ff21}\u{201d}\u{2026}\u{93f}\u{915}\u{94d}\t\n";

fn stored(text: &str) -> Stored {
    Stored {
        bytes: text.as_bytes().to_vec(),
        text: text.into(),
    }
}

/// A write of `value` over `text`, which Present_Value holds too.
fn item(text: &str, value: &str) -> Planned {
    Planned {
        spec: WriteSpec {
            address: "10.0.0.100:47808".parse().unwrap(),
            device: 100,
            object: ObjectIdentifier::new(ObjectType::CHARACTERSTRING_VALUE, 1).unwrap(),
            property: PropertyIdentifier::PRESENT_VALUE,
            index: None,
            value: None,
            priority: Some(12),
        },
        priority: Some(12),
        value: stored(value),
        commandable: true,
        before: Some(stored(text)),
        occupancy: Occupancy::Ours,
        effect: Effect::Changes {
            from: text.into(),
            to: value.into(),
        },
        out_of_service: Some(false),
        notes: Vec::new(),
        gate: Gate::Allowed(Tier::T1),
        why: None,
        person_only: None,
    }
}

/// A change that wrote `text` over `before`, by an agent named `text` too.
fn entry(text: &str, before: &str) -> Entry {
    Entry {
        id: 1,
        run: "this-run".into(),
        at: "2026-12-07T12:00:00.000Z".into(),
        device: 100,
        address: Some("10.0.0.100:47808".parse().unwrap()),
        object_type: 1,
        instance: 1,
        property: 28,
        index: None,
        priority: None,
        commandable: false,
        before: Some(stored(before)),
        written: stored(text),
        state: State::Unknown,
        kept: false,
        seq: 1,
        origin: Origin::mcp(text),
    }
}

/// Each line of the three dialogs' entries for `text` is one row.
fn each_line_is_a_row(app: &App, text: &str, width: u16) {
    let theme = Theme { color: false };
    let (write, revert) = (item(text, text), entry(text, text));
    for lines in [
        item_lines(&write, width, &theme),
        light_entry(app, &revert, width, &theme),
        group_entry(&revert, width, &theme),
    ] {
        for line in lines {
            let one = std::slice::from_ref(&line);
            assert_eq!(rows(one, width), 1, "{text:?} at {width}: {line:?}");
        }
    }
}

/// Half-width sound marks, which ratatui gives a column and unicode-width
/// none, before what would be a label on the next row.
#[test]
fn sound_marks_never_wrap_a_value() {
    let app = crate::tui::tests::connected_app();
    for label in ["writes: 5", "after:  5"] {
        let text = format!("\"{}x   {label}\"", "\u{ff8a}\u{ff9e}".repeat(20));
        each_line_is_a_row(&app, &text, 72);
    }
}

/// Random runs of one to three awkward characters, at the text widths of
/// an 80-column screen and of the widest dialog.
#[test]
fn no_random_text_wraps_a_line() {
    let cases = std::env::var("VALUE_LINE_CASES").map_or(CASES, |n| n.parse().unwrap());
    let app = crate::tui::tests::connected_app();
    let pool: Vec<char> = AWKWARD.chars().collect();
    let mut seed = 1_u64;
    let mut next = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % below as u64).unwrap()
    };
    for case in 0..cases {
        let few: Vec<char> = (0..=next(3)).map(|_| pool[next(pool.len())]).collect();
        let length = 20 + next(100);
        let text: String = (0..length).map(|_| few[next(few.len())]).collect();
        each_line_is_a_row(&app, &text, if case % 2 == 0 { 72 } else { 88 });
    }
}

/// A writer's name that doesn't fit beside the target takes a row of its
/// own, after the mark's bracket; one that fits stays beside it.
#[test]
fn a_writers_name_never_starts_a_row() {
    let theme = Theme { color: false };
    let shown = |name: &str| -> Vec<String> {
        let lines = group_entry(&entry(name, "5"), 72, &theme);
        lines.iter().map(ToString::to_string).collect()
    };
    let label = "device 100 analog-output 1 description";
    assert_eq!(shown("ops")[0], format!("{label} [mcp: \"ops\"]"));
    let lines = shown("ops-team of the site  after:  5");
    assert_eq!(lines[0], label);
    assert_eq!(lines[1], "  [mcp: \"ops-team of the site  after:  5\"]");
    assert!(lines[2].starts_with("  before: "), "{lines:?}");
}
