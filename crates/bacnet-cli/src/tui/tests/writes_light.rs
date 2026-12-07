//! The ledger's light `y` (#3021): with no armed session it reverts the
//! person's own T1 changes, and anyone who can write the ledger file can
//! make an entry look like one. So its dialog says what each revert
//! sends: the target, the value the change wrote and the value its revert
//! sends, newest first, the first five and a count of the rest, every
//! value as the formatter made it from its bytes and cleaned as the
//! dialogs clean a device's text.

use bacnet_ops::format::{Floats, StateTexts, ValueFormat};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use insta::assert_snapshot;
use ratatui::crossterm::event::KeyCode;

use super::*;
use crate::tui::app::Overlay;
use crate::tui::app::safety::Modal;
use crate::tui::profile::Safety;
use crate::tui::safety::ledger::{Entry, State};
use crate::tui::safety::revert::light;
use crate::tui::safety::{SafetyEvent, Stored};

const AO: u32 = 1;
const AV: u32 = 2;
const PV: u32 = 85;
const DESCRIPTION: u32 = 28;

/// `value` of `property` as the ledger keeps it: its octets, and the text
/// the value formatter makes from them.
fn stored(property: u32, value: PropertyValue) -> Stored {
    let mut bytes = bytes::BytesMut::new();
    bacnet_encoding::primitives::encode_property_value(&mut bytes, &value).unwrap();
    let texts = StateTexts::default();
    let format = ValueFormat::new(ObjectType::ANALOG_OUTPUT, &texts, Floats::Exact);
    let property = PropertyIdentifier::from_raw(property);
    let text = bacnet_tool::safety::text::value(&format, property, &bytes);
    Stored {
        bytes: bytes.to_vec(),
        text,
    }
}

fn real(value: f32) -> Stored {
    stored(PV, PropertyValue::Real(value))
}

fn text(value: &str) -> Stored {
    stored(DESCRIPTION, PropertyValue::CharacterString(value.into()))
}

/// The person's change `seq` this run (its id too): `written` to
/// `(object type, instance, property)` at `priority`, over `before`.
fn change(
    seq: u64,
    (object_type, instance, property): (u32, u32, u32),
    priority: Option<u8>,
    (written, before): (Stored, Option<Stored>),
) -> Entry {
    Entry {
        id: seq,
        run: "this-run".into(),
        at: "2026-12-07T12:00:00.000Z".into(),
        device: 100,
        address: Some("10.0.0.100:47808".parse().unwrap()),
        object_type,
        instance,
        property,
        index: None,
        priority,
        commandable: priority.is_some(),
        before,
        written,
        state: State::Applied,
        kept: false,
        seq,
        origin: Default::default(),
    }
}

/// Seven changes, each the light `y`'s: slots over nothing and over
/// another commander's value (that one an earlier run's, its answer never
/// come), Descriptions holding control characters (one through the
/// formatter, one in the text as a hand-edited file could hold it), and
/// one whose old value is unknown.
fn seven() -> Vec<Entry> {
    let mut raw = text("old");
    raw.text = "\"raw\u{1b}]0;x\u{7}\"".into();
    let unanswered = Entry {
        run: "earlier".into(),
        state: State::Unknown,
        ..change(3, (AO, 2, PV), Some(16), (real(60.0), Some(real(55.0))))
    };
    vec![
        change(1, (AO, 1, PV), Some(12), (real(42.0), None)),
        change(2, (AV, 1, PV), Some(13), (real(7.0), None)),
        unanswered,
        change(
            4,
            (AO, 1, DESCRIPTION),
            None,
            (text("a\tb\u{1b}[2J"), Some(text("Zone 2"))),
        ),
        change(5, (AO, 3, DESCRIPTION), None, (text("ok"), Some(raw))),
        change(6, (AO, 4, DESCRIPTION), None, (text("new"), None)),
        change(7, (AO, 5, PV), Some(9), (real(41.5), None)),
    ]
}

/// A connected app over `ledger`, at the light `y`'s dialog: `u`, then
/// `R` with every change light.
fn asking(ledger: Vec<Entry>) -> App {
    assert!(ledger.iter().all(light), "each is the light y's");
    let mut app = connected_app();
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Ready {
            policy: Safety::default(),
            workspace: true,
            run: "this-run".into(),
            ledger,
            refused: None,
        }),
    );
    press(&mut app, KeyCode::Char('u'));
    assert!(
        press(&mut app, KeyCode::Char('R')).is_empty(),
        "nothing yet"
    );
    let Overlay::Safety(modal) = &app.overlay else {
        panic!("{:?}", app.overlay);
    };
    assert!(matches!(**modal, Modal::Ledger { confirm: true, .. }));
    app
}

/// The dialog lists the newest five, each with its target, the value it
/// wrote and the value its revert sends (NULL for a slot over nothing,
/// the other commander's value back, nothing for an unknown old value)
/// and where it stands, and counts the two older ones. A control character shows by its code
/// (the formatter's) or as a space (the dialog's own cleaning), never as
/// itself.
#[test]
fn the_light_y_shows_what_each_revert_sends() {
    let mut app = asking(seven());
    let shown = screen(&mut app, 120, 40);
    assert_snapshot!("light_revert_120x40", shown);
    for line in [
        "device 100 analog-output 5 present-value @9",
        "  wrote 41.5; sends NULL",
        "  wrote \"new\"; sends nothing (its old value is unknown)",
        "  wrote \"ok\"; sends \"raw ]0;x \"",
        r#"  wrote "a\u{9}b\u{1b}[2J"; sends "Zone 2""#,
        "device 100 analog-output 2 present-value @16 [no answer] [earlier run]",
        "  wrote 60; sends 55",
        "...and 2 older change(s); Esc, then u, lists them all.",
        "y reverts them all | Esc no",
    ] {
        assert!(shown.contains(line), "{line:?} in\n{shown}");
    }
    // The two oldest are counted, not listed.
    assert!(!shown.contains("analog-value 1"), "{shown}");
    assert!(!shown.contains("@12"), "{shown}");
    assert!(
        !shown.chars().any(|c| c.is_control() && c != '\n'),
        "{shown}"
    );
}

/// However long the ledger, the dialog lists five and keeps its keys in
/// view on a small terminal.
#[test]
fn a_long_ledger_keeps_the_keys_in_view() {
    let ledger: Vec<Entry> = (1..=40u32)
        .map(|n| change(n.into(), (AO, n, PV), Some(16), (real(1.0), None)))
        .collect();
    let mut app = asking(ledger);
    let shown = screen(&mut app, 80, 24);
    assert_eq!(shown.matches("  wrote 1; sends NULL").count(), 5, "{shown}");
    assert!(
        shown.contains("analog-output 40 "),
        "the newest first: {shown}"
    );
    assert!(shown.contains("...and 35 older change(s)"), "{shown}");
    assert!(shown.contains("y reverts them all | Esc no"), "{shown}");
}
