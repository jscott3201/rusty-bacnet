//! A revert's confirmation covers only what was shown (#3021). The
//! ledger's light `y` reverts the person's own T1 changes with no armed
//! session, and anyone who can write the ledger file can make an entry
//! look like one: its dialog lists every change it sends, newest first as
//! they go (by sequence number, then id), each with its target, the value
//! it wrote and the value its revert sends, the values as the formatter
//! made them from their bytes and cleaned as the dialogs clean a device's
//! text. Each device's group in an armed revert-all lists its entries the
//! same way, the ones that set its tier first. Both page, with what the
//! dialog is, the page line and the keys pinned, and take their confirming
//! key only once every page has been drawn.

use bacnet_ops::format::{Floats, StateTexts, ValueFormat};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use insta::assert_snapshot;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use super::*;
use crate::tui::app::Overlay;
use crate::tui::app::safety::{CONFIRM_GUARD, Modal};
use crate::tui::profile::Safety;
use crate::tui::safety::ledger::{Entry, State};
use crate::tui::safety::revert::light;
use crate::tui::safety::{Gate, SafetyCommand, SafetyEvent, Stored, Tier};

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

/// Eight changes, each the light `y`'s: slots over nothing and over
/// another commander's value (that one an earlier run's, its answer never
/// come), Descriptions holding control characters (one through the
/// formatter, one in the text as a hand-edited file could hold it), one
/// whose old value is unknown, and two of one sequence number, which go
/// by id. Kept oldest first, the order a file needn't keep.
fn eight() -> Vec<Entry> {
    let mut raw = text("old");
    raw.text = "\"raw\u{1b}]0;x\u{7}\"".into();
    let unanswered = Entry {
        run: "earlier".into(),
        state: State::Unknown,
        ..change(3, (AO, 2, PV), Some(16), (real(60.0), Some(real(55.0))))
    };
    let tied = Entry {
        seq: 7,
        ..change(8, (AO, 6, PV), Some(14), (real(3.0), None))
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
        tied,
    ]
}

/// A connected app over `ledger`, armed when `armed`.
fn opened(ledger: Vec<Entry>, armed: bool) -> App {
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
    if armed {
        worker(
            &mut app,
            WorkerEvent::Safety(SafetyEvent::Armed { minutes: 15 }),
        );
    }
    // A ledger an earlier run left opens at once; close it.
    if matches!(&app.overlay, Overlay::Safety(_)) {
        press(&mut app, KeyCode::Esc);
    }
    app
}

/// A connected app over `ledger`, at the light `y`'s dialog: `u`, then
/// `R` with every change light.
fn asking(ledger: Vec<Entry>) -> App {
    assert!(ledger.iter().all(light), "each is the light y's");
    let mut app = opened(ledger, false);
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

/// The ids a revert command sends, if `commands` is one.
fn reverted(commands: &[Command]) -> Option<Vec<u64>> {
    match commands {
        [Command::Safety(SafetyCommand::Revert { entries, .. })] => {
            Some(entries.iter().map(|e| e.id).collect())
        }
        _ => None,
    }
}

/// On one page, the dialog lists all eight, newest first and the tied
/// pair by id, each with its target, the value it wrote and the value
/// its revert sends (NULL for a slot over nothing, the other commander's
/// value back, nothing for an unknown old value) and where it stands. A
/// control character shows by its code (the formatter's) or as a space
/// (the dialog's own cleaning), never as itself.
#[test]
fn the_light_y_shows_what_each_revert_sends() {
    let mut app = asking(eight());
    let shown = read(&mut app, 120, 40);
    let order = [
        "device 100 analog-output 6 present-value @14",
        "device 100 analog-output 5 present-value @9",
        "  before: 41.5",
        "  after:  NULL",
        "  before: \"new\"",
        "  after:  nothing is sent (its old value is unknown)",
        "  before: \"ok\"",
        "  after:  \"raw ]0;x \"",
        r#"  before: "a\u{9}b\u{1b}[2J""#,
        "  after:  \"Zone 2\"",
        "device 100 analog-output 2 present-value @16 [no answer] [earlier run]",
        "  before: 60",
        "  after:  55",
        "device 100 analog-value 1 present-value @13",
        "device 100 analog-output 1 present-value @12",
        "y reverts them all | Esc no",
    ];
    // Each after the one before it: two changes go back to NULL.
    order.iter().fold(0, |from, line| {
        let at = shown[from..].find(line);
        from + line.len() + at.unwrap_or_else(|| panic!("{line:?} in order in\n{shown}"))
    });
    assert!(!shown.contains("Page "), "one page: no page line");
    assert_snapshot!("light_revert_120x40", shown);
    assert!(
        !shown.chars().any(|c| c.is_control() && c != '\n'),
        "{shown}"
    );
    assert_eq!(
        reverted(&press(&mut app, KeyCode::Char('y'))).map(|ids| ids.len()),
        Some(8)
    );
}

/// Forty changes whose values fill a line each, at 80x24: the count, the
/// page line and the keys stay in view on every page, paging reaches every
/// change newest first, and `y` reverts only once the last page has been
/// drawn, saying until then how many have been. Every terminal height
/// keeps the count and the keys too, however the entries fall on a page.
#[test]
fn a_long_ledger_pages_and_y_waits_for_the_last() {
    let (wrote, old) = ("w".repeat(80), "o".repeat(80));
    let ledger: Vec<Entry> = (1..=40u32)
        .map(|n| {
            let values = (text(&wrote), Some(text(&old)));
            change(n.into(), (AO, n, DESCRIPTION), None, values)
        })
        .collect();
    let mut app = asking(ledger.clone());
    for height in 24..=40 {
        let shown = screen(&mut app, 80, height);
        for line in ["Revert 40 change(s)", "Page 1 of ", "y reverts them all"] {
            assert!(shown.contains(line), "{line:?} at 80x{height}\n{shown}");
        }
    }
    let mut app = asking(ledger);
    let mut listed = Vec::new();
    let mut pages = 0;
    loop {
        let shown = read(&mut app, 80, 24);
        for line in [
            "Revert 40 change(s), newest first",
            "y reverts them all | Esc no",
        ] {
            assert!(shown.contains(line), "{line:?} on\n{shown}");
        }
        pages += 1;
        assert!(shown.contains(&format!("Page {pages} of ")), "{shown}");
        listed.extend(
            (1..=40u32)
                .rev()
                .filter(|n| shown.contains(&format!("analog-output {n} description"))),
        );
        if shown.contains("every page shown") {
            break;
        }
        assert!(reverted(&press(&mut app, KeyCode::Char('y'))).is_none());
        let refused = screen(&mut app, 80, 24);
        let said = format!("see every page first ({pages} of ");
        assert!(refused.contains(&said), "{said:?} on\n{refused}");
        press(&mut app, KeyCode::PageDown);
    }
    assert!(pages > 1, "paged");
    assert_eq!(listed, (1..=40u32).rev().collect::<Vec<_>>());
    // A page back: every page has still been seen.
    press(&mut app, KeyCode::PageUp);
    screen(&mut app, 80, 24);
    let ids = reverted(&press(&mut app, KeyCode::Char('y'))).unwrap();
    assert_eq!(ids.len(), 40);
}

/// A change reported while the dialog is open starts its pages over: what
/// was seen of the ledger before covers nothing after, and its key guard
/// starts again too.
#[test]
fn a_ledger_reported_since_is_shown_again() {
    let ledger: Vec<Entry> = (1..=40u32)
        .map(|n| change(n.into(), (AO, n, PV), Some(16), (real(1.0), None)))
        .collect();
    let mut app = asking(ledger.clone());
    page_through(&mut app, &[]);
    worker(&mut app, WorkerEvent::Safety(SafetyEvent::Ledger(ledger)));
    assert!(reverted(&press(&mut app, KeyCode::Char('y'))).is_none());
    assert!(read(&mut app, 80, 24).contains("Page 1 of "));
    assert!(reverted(&press(&mut app, KeyCode::Char('y'))).is_none());
    let said = screen(&mut app, 80, 24);
    assert!(said.contains("see every page first (1 of "), "{said}");
}

/// A `y` typed ahead of the light dialog never counts: not before its
/// first frame (`R y`, or `r y` at the exit guard), nor until its key
/// guard has passed after it, as a confirmation's Enter or `y` doesn't.
#[test]
fn a_y_typed_ahead_never_counts() {
    let mut app = asking(eight());
    assert!(
        reverted(&press(&mut app, KeyCode::Char('y'))).is_none(),
        "not drawn"
    );
    screen(&mut app, 120, 40);
    assert!(
        reverted(&press(&mut app, KeyCode::Char('y'))).is_none(),
        "just drawn"
    );
    app.now += CONFIRM_GUARD;
    assert_eq!(
        reverted(&press(&mut app, KeyCode::Char('y'))).map(|ids| ids.len()),
        Some(8)
    );

    let mut app = opened(eight(), false);
    for code in [KeyCode::Char('c'), KeyCode::Char('c')] {
        press_with(&mut app, code, KeyModifiers::CONTROL);
    }
    assert!(press(&mut app, KeyCode::Char('r')).is_empty());
    assert!(
        reverted(&press(&mut app, KeyCode::Char('y'))).is_none(),
        "r y typed ahead"
    );
    assert!(matches!(
        shown_modal(&app),
        Some(Modal::Ledger { confirm: true, .. })
    ));
}

/// An armed revert-all's group of thirty, its oldest change the one at
/// priority 6 that makes it T3: at 80x24 that change is listed first, the
/// tier's line and the typed instance stay in view on every page, and the
/// instance typed takes only once every page has been drawn.
#[test]
fn a_device_group_pages_and_its_instance_waits_for_the_last() {
    let mut ledger = vec![change(1, (AO, 1, PV), Some(6), (real(9.0), None))];
    ledger.extend((2..=30u32).map(|n| change(n.into(), (AO, n, PV), Some(8), (real(1.0), None))));
    let mut app = opened(ledger, true);
    press(&mut app, KeyCode::Char('u'));
    press(&mut app, KeyCode::Char('R'));
    let Some(Modal::Confirm { change, .. }) = shown_modal(&app) else {
        panic!("{:?}", app.overlay);
    };
    assert_eq!(change.gate(), Gate::Allowed(Tier::T3));
    let first = screen(&mut app, 80, 24);
    let [tier_setter, newest] =
        ["analog-output 1 present-value @6", "analog-output 30 "].map(|label| {
            first
                .find(label)
                .unwrap_or_else(|| panic!("{label} in\n{first}"))
        });
    assert!(tier_setter < newest, "the tier's own first:\n{first}");
    app.now += CONFIRM_GUARD;
    type_text(&mut app, "100");
    press(&mut app, KeyCode::Enter);
    assert!(matches!(shown_modal(&app), Some(Modal::Confirm { .. })));
    let mut pages = 0;
    loop {
        let shown = screen(&mut app, 80, 24);
        pages += 1;
        for line in [
            "T3: ",
            "Type the device instance (100) and Enter to send: 100_",
            "Revert 30 change(s) on device 100",
        ] {
            assert!(shown.contains(line), "{line:?} on page {pages}\n{shown}");
        }
        if pages == 1 {
            assert!(shown.contains("see every page first (1 of "), "{shown}");
        }
        if shown.contains("every page shown") {
            break;
        }
        press(&mut app, KeyCode::PageDown);
    }
    assert!(pages > 1, "paged");
    let ids = reverted(&press(&mut app, KeyCode::Enter)).expect("sent once all were shown");
    assert_eq!(ids.len(), 30);
}

/// The frame, after which the dialog's key guard has passed.
fn read(app: &mut App, width: u16, height: u16) -> String {
    let shown = screen(app, width, height);
    app.now += CONFIRM_GUARD;
    shown
}

/// Draw each page at 80x24 until every one has been shown, checking that
/// each holds `pinned` and that an early `y` sends nothing; the entries
/// each page listed, by instance, in the order shown. A page that never
/// counts fails it once `PgDn` has had a turn past the last.
fn page_through(app: &mut App, pinned: &[&str]) -> Vec<Vec<u32>> {
    let mut listed = Vec::new();
    for page in 1.. {
        let shown = read(app, 80, 24);
        for line in pinned {
            assert!(shown.contains(line), "{line:?} on page {page}\n{shown}");
        }
        listed.push(
            (1..=60u32)
                .rev()
                .filter(|n| {
                    shown.contains(&format!("analog-output {n} description"))
                        || shown.contains(&format!("analog-output {n} present-value"))
                })
                .collect(),
        );
        let Some(line) = shown.lines().find(|line| line.contains("Page ")) else {
            break;
        };
        if line.contains("every page shown") {
            break;
        }
        let pages: usize = (line.split(" of ").nth(1))
            .and_then(|rest| rest.split(':').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("a page count in {line}"));
        assert!(
            page <= pages,
            "page {page} of {pages} never counts:\n{line}"
        );
        assert!(
            reverted(&press(app, KeyCode::Char('y'))).is_none(),
            "page {page}"
        );
        press(app, KeyCode::PageDown);
    }
    listed
}

/// A revert that left twelve changes reopens the ledger with a line for
/// each; `R` again puts that notice above the light `y`'s list, held to
/// three rows and a count, so at 80x24 the list keeps fourteen rows a
/// page (four changes), every change is listed, and `y` reverts once
/// each page has been drawn whole. With the notice held to three rows, a
/// page with no rows for its changes is out of reach at 80x24; the guard
/// behind that is drawn below the floor in `paged::tests`.
#[test]
fn a_long_notice_leaves_the_list_its_room() {
    let ledger: Vec<Entry> = (1..=12u32)
        .map(|n| {
            change(
                n.into(),
                (AO, n, DESCRIPTION),
                None,
                (text("v"), Some(text("u"))),
            )
        })
        .collect();
    let mut app = asking(ledger.clone());
    page_through(&mut app, &[]);
    let [Command::Safety(SafetyCommand::Revert { req, .. })] =
        &press(&mut app, KeyCode::Char('y'))[..]
    else {
        panic!("a revert");
    };
    // Labels of their own, so the notice never reads as a listed entry.
    let left = (1..=12)
        .map(|n| bacnet_tool::safety::desk::Sent {
            label: format!("change {n}"),
            outcome: crate::tui::safety::Outcome::Timeout,
            entry: Some(n),
            audit: None,
        })
        .collect();
    let failed = 12;
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Reverted {
            req: *req,
            failed,
            left,
        }),
    );
    assert!(matches!(
        shown_modal(&app),
        Some(Modal::Ledger {
            notice: Some(_),
            confirm: false
        })
    ));
    press(&mut app, KeyCode::Char('R'));
    let shown = screen(&mut app, 80, 24);
    for (line, held) in [("change 2: ", true), ("change 3: ", false)] {
        assert_eq!(shown.contains(line), held, "{line:?} in\n{shown}");
    }
    let pinned = [
        "Reverted; 12 change(s) left.",
        "…and 10 more line(s).",
        "Revert 12 change(s), newest first",
        "y reverts them all | Esc no",
    ];
    let listed = page_through(&mut app, &pinned);
    assert_eq!(listed.iter().map(Vec::len).collect::<Vec<_>>(), [4, 4, 4]);
    let listed: Vec<u32> = listed.concat();
    assert_eq!(listed, (1..=12u32).rev().collect::<Vec<_>>());
    let ids = reverted(&press(&mut app, KeyCode::Char('y'))).expect("every page shown");
    assert_eq!(ids.len(), 12);
}

/// The exit guard's `r` over changes the light `y` reverts opens the
/// same paged dialog, so it too sends only what was shown: nothing goes
/// on `r`, Esc goes back to the guard, a change reported since is shown
/// again first, and `y` after the last page reverts every change and then
/// quits.
#[test]
fn the_exit_guards_revert_pages_too() {
    let long = |n: u32| {
        let values = (text(&"w".repeat(80)), Some(text(&"o".repeat(80))));
        change(n.into(), (AO, n, DESCRIPTION), None, values)
    };
    let mut app = opened((1..=20).map(long).collect(), false);
    // The second Ctrl-C quits, through the guard.
    for _ in 0..2 {
        press_with(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    }
    assert!(matches!(shown_modal(&app), Some(Modal::ExitGuard(None))));
    assert!(
        press(&mut app, KeyCode::Char('r')).is_empty(),
        "nothing on r"
    );
    assert!(matches!(
        shown_modal(&app),
        Some(Modal::Ledger { confirm: true, .. })
    ));
    assert!(
        reverted(&press(&mut app, KeyCode::Char('y'))).is_none(),
        "never drawn"
    );
    press(&mut app, KeyCode::Esc);
    assert!(matches!(shown_modal(&app), Some(Modal::ExitGuard(None))));
    assert!(press(&mut app, KeyCode::Char('r')).is_empty());
    let keys = ["Revert 20 change(s)", "y reverts them all"];
    assert_eq!(page_through(&mut app, &keys).concat().len(), 20);
    // A change lands while the dialog is up: shown before `y` takes.
    let ledger: Vec<Entry> = (1..=21).map(long).collect();
    worker(&mut app, WorkerEvent::Safety(SafetyEvent::Ledger(ledger)));
    read(&mut app, 80, 24);
    assert!(reverted(&press(&mut app, KeyCode::Char('y'))).is_none());
    let keys = ["Revert 21 change(s)", "y reverts them all"];
    assert_eq!(page_through(&mut app, &keys).concat().len(), 21);
    let [Command::Safety(SafetyCommand::Revert { req, entries })] =
        &press(&mut app, KeyCode::Char('y'))[..]
    else {
        panic!("a revert");
    };
    assert_eq!(entries.len(), 21);
    assert!(!app.quit, "not before it is answered");
    let left = Vec::new();
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Reverted {
            req: *req,
            failed: 0,
            left,
        }),
    );
    assert!(app.quit, "reverted, then quit");
}

fn shown_modal(app: &App) -> Option<&Modal> {
    match &app.overlay {
        Overlay::Safety(modal) => Some(modal),
        _ => None,
    }
}
