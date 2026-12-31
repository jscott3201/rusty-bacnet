//! A write's confirmation covers only what was shown (#3050), as a
//! revert's does (#3021): the dialog lists every item it sends, in the
//! order the worker sends them, as many to a page as the terminal holds,
//! with what the write is, the page line and the tier's keys pinned. Its
//! confirming key, whichever the tier takes (Enter, `y`, or the device
//! instance typed and Enter), sends nothing until every page has been
//! drawn whole. `writem` from the command bar here; an attached agent's
//! batch in `mcp_approve_pages`.

use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use ratatui::crossterm::event::KeyCode;

use super::site::{ClientLimits, Server, Site};
use super::writes::{modal, options, preview, writes_sent};
use super::*;
use crate::tui::app::Overlay;
use crate::tui::app::safety::{CONFIRM_GUARD, Modal};
use crate::tui::profile::Safety;
use crate::tui::safety::{
    Change, Effect, Gate, Occupancy, Planned, Preview, SafetyCommand, SafetyEvent, Stored, Tier,
    WriteSpec,
};

/// The lab's device instance.
const LAB: u32 = 100;

/// A Description of 56 characters naming item `n`: its value fills
/// a line at 80 columns, and twenty of them fit one WritePropertyMultiple of the
/// lab's 1476 octets.
pub(super) fn long(n: u32) -> String {
    format!("item {n:02} {}", "x".repeat(48))
}

/// `text` as a Description: its octets and the formatter's text.
fn description(text: &str) -> Stored {
    let mut bytes = bytes::BytesMut::new();
    let value = PropertyValue::CharacterString(text.into());
    bacnet_encoding::primitives::encode_property_value(&mut bytes, &value).unwrap();
    Stored {
        bytes: bytes.to_vec(),
        text: format!("\"{text}\""),
    }
}

/// A write of [`long`]`(n)` to AV:`n`'s Description, over an empty one.
fn described(n: u32, tier: Tier) -> Planned {
    let address = bacnet_ops::DeviceAddress::local(&[10, 0, 0, 100, 0xBA, 0xC0]).unwrap();
    Planned {
        spec: WriteSpec {
            address,
            device: LAB,
            object: ObjectIdentifier::new(ObjectType::ANALOG_VALUE, n).unwrap(),
            property: PropertyIdentifier::DESCRIPTION,
            index: None,
            value: None,
            priority: None,
        },
        priority: None,
        value: description(&long(n)),
        commandable: false,
        before: Some(description("")),
        occupancy: Occupancy::Empty,
        effect: Effect::NotPresentValue,
        out_of_service: None,
        notes: Vec::new(),
        gate: Gate::Allowed(tier),
        why: None,
        person_only: None,
    }
}

/// An armed app showing, as confirmation 1, a batch of `count` [`described`]
/// writes at `tier`.
fn confirming(count: u32, tier: Tier) -> App {
    let items = (1..=count).map(|n| described(n, tier)).collect();
    showing(items, count > 1, tier)
}

/// An armed app showing `items` as confirmation 1, as one batch or one
/// WriteProperty, at `tier`.
fn showing(items: Vec<Planned>, batch: bool, tier: Tier) -> App {
    let mut app = connected_app();
    let ready = SafetyEvent::Ready {
        policy: Safety::default(),
        workspace: true,
        run: "this-run".into(),
        ledger: Vec::new(),
        refused: None,
    };
    worker(&mut app, WorkerEvent::Safety(ready));
    let armed = SafetyEvent::Armed { minutes: 15 };
    worker(&mut app, WorkerEvent::Safety(armed));
    let address = bacnet_ops::DeviceAddress::local(&[10, 0, 0, 100, 0xBA, 0xC0]).unwrap();
    let preview = Preview {
        address,
        device: LAB,
        items,
        batch,
        reverts: false,
        gate: Gate::Allowed(tier),
        why: None,
    };
    let opened = app.now;
    app.overlay = Overlay::Safety(Box::new(Modal::Confirm {
        req: 1,
        change: Change::Write(Box::new(preview)),
        typed: String::new(),
        error: None,
        opened,
    }));
    app
}

/// The tier's key line, and the key that confirms at it once the instance
/// (at T3) is typed.
fn keys(tier: Tier) -> (&'static str, KeyCode) {
    match tier {
        Tier::T1 => ("T1: Enter sends it | Esc cancels", KeyCode::Enter),
        Tier::T2 => ("T2: press y to send it | Esc cancels", KeyCode::Char('y')),
        Tier::T3 => (
            "Type the device instance (100) and Enter to send: ",
            KeyCode::Enter,
        ),
    }
}

/// The frame, after which the dialog's key guard has passed.
fn read(app: &mut App, width: u16, height: u16) -> String {
    let shown = screen(app, width, height);
    app.now += CONFIRM_GUARD;
    shown
}

/// `key` on the dialog sends nothing and leaves it open.
pub(super) fn refused(app: &mut App, key: KeyCode, what: &str) {
    let commands = press(app, key);
    assert!(commands.is_empty(), "{what}: {commands:?}");
    assert!(
        matches!(modal(app), Some(Modal::Confirm { .. })),
        "{what}: {:?}",
        app.overlay
    );
}

/// Draw each page 80 x `height` until every one has been shown, checking
/// that each holds `pinned` and that `key` before then sends nothing; the
/// items listed, by instance, in the order shown. A page that never
/// counts fails it once `PgDn` has had a turn past the last.
pub(super) fn page_through(app: &mut App, height: u16, pinned: &[&str], key: KeyCode) -> Vec<u32> {
    let mut listed = Vec::new();
    for page in 1.. {
        let shown = read(app, 80, height);
        for line in pinned {
            assert!(
                shown.contains(line),
                "{line:?} on page {page} at 80x{height}\n{shown}"
            );
        }
        listed.extend(
            (1..=40u32)
                .filter(|n| shown.contains(&format!("device {LAB} analog-value {n} description"))),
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
        refused(app, key, &format!("page {page} at 80x{height}"));
        press(app, KeyCode::PageDown);
    }
    listed
}

/// The preview a command sends, if it is one.
fn executed(commands: &[Command]) -> Option<&Preview> {
    match commands {
        [Command::Safety(SafetyCommand::Execute { req: 1, preview })] => Some(preview),
        _ => None,
    }
}

/// Twelve long Descriptions at 80x24, at each tier: the dialog pages, with
/// the write's line and the tier's keys on every page; every item is
/// listed once, in the order sent; and the tier's confirming key sends
/// nothing until the last page has been drawn, saying until then how many
/// pages have been. At T3 the instance typed on the first page stays.
#[test]
fn each_tiers_key_waits_for_the_last_page() {
    for tier in [Tier::T1, Tier::T2, Tier::T3] {
        let mut app = confirming(12, tier);
        let (line, key) = keys(tier);
        read(&mut app, 80, 24);
        if tier == Tier::T3 {
            type_text(&mut app, "100");
        }
        refused(&mut app, key, &format!("{tier:?} on the first page"));
        let shown = screen(&mut app, 80, 24);
        assert!(
            shown.contains("Page 1 of ") && shown.contains("see every page first (1 of "),
            "{tier:?}:\n{shown}"
        );
        let head = "One WritePropertyMultiple of 12 write(s) to device 100";
        let listed = page_through(&mut app, 24, &[head, line], key);
        assert_eq!(listed, (1..=12).collect::<Vec<u32>>(), "{tier:?}");
        let commands = press(&mut app, key);
        let sent = executed(&commands).unwrap_or_else(|| panic!("{tier:?}: {commands:?}"));
        assert_eq!(sent.items.len(), 12, "{tier:?}");
    }
}

/// Twenty long Descriptions, from the TUI's floor of 24 rows to 40: at
/// every height the write's line and the keys stay in view on every page,
/// paging reaches every item, and `y` sends only after the last.
#[test]
fn every_height_keeps_the_keys_in_view() {
    let (line, key) = keys(Tier::T2);
    let head = "One WritePropertyMultiple of 20 write(s) to device 100";
    for height in 24..=40 {
        let mut app = confirming(20, Tier::T2);
        let listed = page_through(&mut app, height, &[head, line], key);
        assert_eq!(listed, (1..=20).collect::<Vec<u32>>(), "80x{height}");
        let commands = press(&mut app, key);
        assert!(executed(&commands).is_some(), "80x{height}: {commands:?}");
    }
}

/// One T3 write whose rows outrun the room at 80x24 (its value, a change
/// to Present_Value and sixteen notes, as a long agent's request might
/// carry): its only page never counts, the page line asks for a larger
/// screen, the keys stay in view, and the typed instance's Enter sends
/// nothing. At 80x40 it fits, and Enter sends it.
#[test]
fn a_write_taller_than_the_room_never_confirms() {
    let item = Planned {
        effect: Effect::Changes {
            from: long(1),
            to: long(2),
        },
        notes: (1..=16).map(|n| format!("note {n}")).collect(),
        ..described(1, Tier::T3)
    };
    let mut app = showing(vec![item], false, Tier::T3);
    let (line, key) = keys(Tier::T3);
    let shown = read(&mut app, 80, 24);
    for want in [
        "The screen is too small to show entry 1; enlarge it.",
        "One WriteProperty to device 100",
        line,
    ] {
        assert!(shown.contains(want), "{want:?} in\n{shown}");
    }
    assert!(!shown.contains("note 16"), "cut short:\n{shown}");
    type_text(&mut app, "100");
    refused(&mut app, key, "taller than the room");
    let shown = read(&mut app, 80, 40);
    assert!(
        shown.contains("note 16") && !shown.contains("too small"),
        "{shown}"
    );
    let commands = press(&mut app, key);
    assert!(executed(&commands).is_some(), "{commands:?}");
}

/// The lab as `count` analog values, discovered, with a write session
/// armed on a workspace in `dir`.
pub(super) async fn points(dir: &std::path::Path, count: u32) -> Site {
    let server = Server {
        database: Some(super::lab::large_database(LAB, count)),
        ..Server::bare(100, LAB)
    };
    let options = options(dir, Safety::default(), false);
    let mut site = Site::start_with_options(vec![server], ClientLimits::default(), options).await;
    site.pump_until(|app| app.safety.policy.is_some()).await;
    site.who_is("", 1).await;
    super::writes::arm(&mut site).await;
    site
}

/// Acceptance: a `writem` of twelve long Descriptions pages at 80x24, `y`
/// sends nothing until its last page has been drawn, and then sends the
/// twelve in the order listed, as one WritePropertyMultiple.
#[tokio::test(start_paused = true)]
async fn a_long_writem_pages_and_y_waits_for_the_last() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = points(dir.path(), 12).await;
    let specs: Vec<String> = (1..=12)
        .map(|n| format!("av:{n} description \"{}\"", long(n)))
        .collect();
    site.press(KeyCode::Char(':')).await;
    type_text(&mut site.app, &format!("writem {LAB} {}", specs.join(" ")));
    site.press(KeyCode::Enter).await;
    site.pump_until(|app| !matches!(modal(app), Some(Modal::Waiting { .. })))
        .await;
    let batch = preview(&site.app);
    assert_eq!(batch.gate, Gate::Allowed(Tier::T2));
    let objects: Vec<u32> = batch
        .items
        .iter()
        .map(|i| i.spec.object.instance_number())
        .collect();
    assert_eq!(objects, (1..=12).collect::<Vec<u32>>(), "sent as typed");
    read(&mut site.app, 80, 24);
    refused(&mut site.app, KeyCode::Char('y'), "the first page");
    let (line, key) = keys(Tier::T2);
    let head = "One WritePropertyMultiple of 12 write(s) to device 100";
    let listed = page_through(&mut site.app, 24, &[head, line], key);
    assert_eq!(listed, objects, "every item, in the order sent");
    assert_eq!(writes_sent(&site), 0);
    site.press(key).await;
    site.pump_until(|app| matches!(modal(app), Some(Modal::Result(_))))
        .await;
    assert_eq!(writes_sent(&site), 1);
    let db = site.server(0).database().read().await;
    for n in 1..=12 {
        let object = ObjectIdentifier::new(ObjectType::ANALOG_VALUE, n).unwrap();
        let value = (db.get(&object).unwrap())
            .read_property(PropertyIdentifier::DESCRIPTION, None)
            .unwrap();
        assert_eq!(value, PropertyValue::CharacterString(long(n)), "AV:{n}");
    }
    drop(db);
    site.stop().await;
}
