//! Write sessions in `update` alone, with the worker's reports scripted:
//! arming and its form, expiry on the app's clock, the flags-only refusal,
//! the exit guard on a double Ctrl-C and its revert-all ending with the
//! session, the leftover ledger at launch, and a change whose two values
//! show alike, and a string that holds what looks like two values.

use insta::assert_snapshot;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use super::*;
use crate::tui::app::Overlay;
use crate::tui::app::safety::{CONFIRM_GUARD, Modal};
use crate::tui::profile::Safety;
use crate::tui::safety::ledger::{Entry, State, testing};
use crate::tui::safety::{Change, Level, SafetyCommand, SafetyEvent, Stored};

fn ready(app: &mut App, workspace: bool, ledger: Vec<Entry>) {
    worker(
        app,
        WorkerEvent::Safety(SafetyEvent::Ready {
            policy: Safety::default(),
            workspace,
            run: "this-run".into(),
            ledger,
            refused: None,
        }),
    );
}

fn entry(run: &str) -> Entry {
    Entry {
        id: 1,
        run: run.into(),
        at: "2026-10-18T12:00:00.000Z".into(),
        device: 100,
        address: Some("10.0.0.100:47808".parse().unwrap()),
        object_type: 1,
        instance: 1,
        property: 85,
        index: None,
        priority: Some(8),
        commandable: true,
        before: None,
        written: Stored {
            bytes: vec![0x44, 0x42, 0x28, 0x00, 0x00],
            text: "42".into(),
        },
        state: State::Applied,
        kept: false,
        seq: 1,
        origin: Default::default(),
    }
}

#[test]
fn arming_shows_the_form_then_a_red_countdown() {
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    press(&mut app, KeyCode::Char('W'));
    type_text(&mut app, "ticket 7");
    assert_snapshot!("arm_form_80x24", screen(&mut app, 80, 24));
    let commands = press(&mut app, KeyCode::Enter);
    assert_eq!(
        commands,
        [Command::Safety(SafetyCommand::Arm {
            reason: "ticket 7".into(),
            minutes: 15
        })]
    );
    assert_eq!(app.level(), Level::ReadOnly, "until the worker confirms");
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Armed { minutes: 15 }),
    );
    assert_eq!(app.level(), Level::Armed { dangerous: false });
    app.flash = None;
    let text = screen(&mut app, 80, 24);
    assert!(text.contains("WRITE 15:00"), "{text}");
    // The bar is red, not only labelled.
    app.color = true;
    let terminal = render(&mut app, 80, 24);
    assert_eq!(
        terminal.backend().buffer()[(1, 0)].bg,
        ratatui::style::Color::Red
    );
}

#[test]
fn a_write_session_disarms_at_expiry() {
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    press(&mut app, KeyCode::Char('W'));
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Backspace);
    type_text(&mut app, "1");
    press(&mut app, KeyCode::Enter);
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Armed { minutes: 1 }),
    );
    let start = app.now;
    tick(&mut app, start + Duration::from_secs(59));
    assert_eq!(app.level(), Level::Armed { dangerous: false });
    let now = start + Duration::from_secs(60);
    let log_generation = app.log.generation();
    let commands = update(
        &mut app,
        Action::Tick {
            now,
            dropped: 0,
            log_generation,
        },
    );
    assert_eq!(
        commands,
        [Command::Safety(SafetyCommand::Disarm { expired: true })]
    );
    assert_eq!(app.level(), Level::ReadOnly);
    assert!(app.flash.as_ref().unwrap().text.contains("expired"));
}

#[test]
fn a_flags_only_session_cannot_arm() {
    let mut app = connected_app();
    ready(&mut app, false, Vec::new());
    assert!(press(&mut app, KeyCode::Char('W')).is_empty());
    assert_eq!(app.overlay, Overlay::None);
    assert!(app.flash.as_ref().unwrap().text.contains("need a profile"));
}

#[test]
fn a_double_ctrl_c_goes_through_the_exit_guard() {
    let mut app = connected_app();
    ready(&mut app, true, vec![entry("this-run")]);
    press_with(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    press_with(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(!app.quit);
    assert!(matches!(&app.overlay, Overlay::Safety(m) if matches!(**m, Modal::ExitGuard(_))));
    // Keep and log: the worker records it and the TUI quits.
    let commands = press(&mut app, KeyCode::Char('k'));
    assert_eq!(commands, [Command::Safety(SafetyCommand::Keep)]);
    assert!(app.quit);
}

#[test]
fn ctrl_c_on_a_preview_declines_it() {
    use crate::tui::safety::{Gate, Preview, Tier};
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    let preview = Box::new(Preview {
        address: bacnet_ops::DeviceAddress::local(&[10, 0, 0, 100, 0xBA, 0xC0]).unwrap(),
        device: 100,
        items: Vec::new(),
        batch: false,
        reverts: false,
        gate: Gate::Allowed(Tier::T1),
        why: None,
    });
    app.overlay = Overlay::Safety(Box::new(Modal::Confirm {
        req: 1,
        change: Change::Write(preview.clone()),
        typed: String::new(),
        error: None,
        opened: app.now,
    }));
    let commands = press_with(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(
        commands,
        [Command::Safety(SafetyCommand::Declined {
            change: Change::Write(preview),
            ended: false,
        })]
    );
    assert_eq!(app.overlay, Overlay::None);
}

/// An armed app showing a T1 preview opened now.
fn confirming() -> App {
    use crate::tui::safety::{Gate, Preview, Tier};
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Armed { minutes: 15 }),
    );
    app.overlay = Overlay::Safety(Box::new(Modal::Confirm {
        req: 1,
        change: Change::Write(Box::new(Preview {
            address: bacnet_ops::DeviceAddress::local(&[10, 0, 0, 100, 0xBA, 0xC0]).unwrap(),
            device: 100,
            items: Vec::new(),
            batch: false,
            reverts: false,
            gate: Gate::Allowed(Tier::T1),
            why: None,
        })),
        typed: String::new(),
        error: None,
        opened: app.now,
    }));
    app
}

#[test]
fn enter_right_after_a_preview_opens_is_ignored() {
    let mut app = confirming();
    assert!(
        press(&mut app, KeyCode::Enter).is_empty(),
        "a repeating key"
    );
    advance(&mut app, CONFIRM_GUARD);
    let commands = press(&mut app, KeyCode::Enter);
    assert!(matches!(
        commands.as_slice(),
        [Command::Safety(SafetyCommand::Execute { req: 1, .. })]
    ));
}

/// The guard reads the wall clock, not the app's frame clock: the frame
/// clock racing ahead (as a stalled frame timer might report) doesn't let a
/// key through before 300 ms have really passed since the first frame.
#[test]
fn the_guard_runs_on_the_wall_clock() {
    use crate::tui::app::safety::WALL;
    WALL.set(true);
    let mut app = confirming();
    render(&mut app, 120, 40);
    app.now += Duration::from_secs(5);
    let commands = press(&mut app, KeyCode::Enter);
    WALL.set(false);
    assert!(commands.is_empty(), "{commands:?}");
}

#[test]
fn a_preview_left_unconfirmed_expires_as_declined() {
    use crate::tui::app::safety::PREVIEW_LIFETIME;
    let mut app = confirming();
    let start = app.now;
    tick(&mut app, start + PREVIEW_LIFETIME - Duration::from_secs(1));
    assert!(matches!(&app.overlay, Overlay::Safety(_)));
    let log_generation = app.log.generation();
    let commands = update(
        &mut app,
        Action::Tick {
            now: start + PREVIEW_LIFETIME,
            dropped: 0,
            log_generation,
        },
    );
    assert!(matches!(
        commands.as_slice(),
        [Command::Safety(SafetyCommand::Declined { .. })]
    ));
    assert_eq!(app.overlay, Overlay::None);
}

#[test]
fn an_empty_ledger_quits_at_once() {
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    press(&mut app, KeyCode::Char('q'));
    assert!(app.quit);
}

#[test]
fn entries_from_an_earlier_run_open_the_ledger_at_launch() {
    let mut app = connected_app();
    let mut kept = entry("earlier-run");
    kept.id = 2;
    kept.kept = true;
    ready(
        &mut app,
        true,
        vec![entry("earlier-run"), kept, entry("this-run")],
    );
    assert_eq!(app.safety.leftovers(), 2);
    assert!(
        matches!(&app.overlay, Overlay::Safety(m) if matches!(**m, Modal::Ledger { notice: Some(_), .. }))
    );
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("[earlier run]"), "{text}");
    assert!(text.contains("[kept, earlier run]"), "{text}");
}

/// A one-shot write's entry is from a run of its own (#2979). Settled, it
/// is listed, marked as the CLI's, but raises no notice, so a script's
/// writes don't greet every session (lead decision); one still sending,
/// or whose answer never came, does.
#[test]
fn a_settled_cli_entry_raises_no_notice_and_an_unsettled_one_does() {
    use crate::tui::safety::ledger::Origin;
    let cli = |state| Entry {
        origin: Origin::cli("ops"),
        state,
        ..entry("a-cli-run")
    };
    let mut app = connected_app();
    ready(&mut app, true, vec![cli(State::Applied)]);
    assert_eq!(app.safety.leftovers(), 0);
    assert_eq!(app.overlay, Overlay::None);
    press(&mut app, KeyCode::Char('u'));
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("[cli: \"ops\"]"), "{text}");
    for state in [State::Sending, State::Unknown] {
        let mut app = connected_app();
        ready(&mut app, true, vec![cli(state)]);
        assert_eq!(app.safety.leftovers(), 1, "{state:?}");
        assert!(
            matches!(&app.overlay, Overlay::Safety(m) if matches!(**m, Modal::Ledger { notice: Some(_), .. })),
            "{state:?}"
        );
    }
}

/// An MCP agent's change, saved to the profile's ledger by the shared
/// desk, is listed when the TUI opens the profile afterwards, marked with
/// its front end and principal (#2068, acceptance 7).
#[test]
fn an_agents_entries_are_listed_and_marked_as_mcp() {
    use crate::tui::safety::ledger::{Ledger, Origin};
    use crate::tui::safety::{Effect, Gate, Occupancy, Planned, Tier, WriteSpec};
    use bacnet_types::enums::{ObjectType, PropertyIdentifier};
    use bacnet_types::primitives::ObjectIdentifier;
    let dir = tempfile::tempdir().unwrap();
    let planned = Planned {
        spec: WriteSpec {
            address: bacnet_ops::DeviceAddress::local(&[10, 0, 0, 100, 0xBA, 0xC0]).unwrap(),
            device: 100,
            object: ObjectIdentifier::new(ObjectType::ANALOG_OUTPUT, 1).unwrap(),
            property: PropertyIdentifier::PRESENT_VALUE,
            index: None,
            value: Some("42".into()),
            priority: Some(12),
        },
        priority: Some(12),
        value: entry("mcp-run").written,
        commandable: true,
        before: None,
        occupancy: Occupancy::Empty,
        effect: Effect::NotPresentValue,
        out_of_service: None,
        notes: Vec::new(),
        gate: Gate::Allowed(Tier::T1),
        why: None,
        person_only: None,
    };
    let mut ledger = Ledger::open(dir.path()).unwrap();
    let id = testing::begin(
        &mut ledger,
        &planned,
        "mcp-run",
        "2026-10-29T12:00:00.000Z",
        bacnet_tool::safety::ledger::Place::default(),
        &Origin::mcp("agent-user"),
    );
    testing::finish(&mut ledger, id, Some(true), &[]);
    ledger.save().unwrap();
    let file = std::fs::read_to_string(dir.path().join("ledger.json")).unwrap();
    assert!(file.contains("\"front_end\": \"mcp\""), "{file}");
    let mut app = connected_app();
    let mut entries = Ledger::open(dir.path()).unwrap().entries().to_vec();
    // A later release's front end is no writer here, so it is named
    // rather than taken for the person's (#2988), quoted as the file says.
    let mut named = entry("earlier-run");
    (named.id, named.seq) = (2, 2);
    named.origin.front_end = bacnet_tool::safety::FrontEnd::Other("later".into());
    named.origin.principal = Some("someone".into());
    entries.push(named);
    ready(&mut app, true, entries);
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("[earlier run] [mcp:"), "{text}");
    assert!(text.contains("\"agent-user\"]"), "{text}");
    assert!(text.contains("[earlier run] [\"later\":"), "{text}");
    assert!(text.contains("\"someone\"]"), "{text}");
}

/// A Description of a hundred characters, `last` the last: shown alike
/// to another's in the dialog's 80.
fn long(last: u8) -> Stored {
    let mut bytes = vec![0x75, 101, 0x00];
    bytes.extend([b'w'; 99]);
    bytes.push(last);
    let text = format!("\"{}{}\"", "w".repeat(99), char::from(last));
    Stored { bytes, text }
}

/// `change` in its confirmation dialog, `width` columns wide.
fn shown(app: &mut App, change: Change, width: u16) -> String {
    let opened = app.now;
    app.overlay = Overlay::Safety(Box::new(Modal::Confirm {
        req: 1,
        change,
        typed: String::new(),
        error: None,
        opened,
    }));
    screen(app, width, 40)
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

/// A revert of AO:1's Description from `written` back to `before`.
fn revert(written: Stored, before: Stored) -> Change {
    use crate::tui::safety::Tier;
    use crate::tui::safety::revert::{Group, Revert};
    let entry = Entry {
        property: 28,
        priority: None,
        commandable: false,
        before: Some(before),
        written,
        ..entry("this-run")
    };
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
        let text = shown(&mut app, change, 200);
        assert!(text.contains(DIFFERS_UNSHOWN), "{text}");
    }
    for change in [
        write(Stored::null(), long(b'b')),
        revert(long(b'b'), Stored::null()),
    ] {
        let text = shown(&mut app, change, 200);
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

/// A device's string holding ` -> ` between quotes shows as one value on
/// the dialogs' two-value lines, its quotes escaped, never as two (#2993);
/// a tab, an escape and a right-to-left override in one show by their
/// codes, not as a space or nothing.
#[test]
fn a_string_cant_imitate_a_two_value_line() {
    let mut app = connected_app();
    ready(&mut app, true, Vec::new());
    let device = description(r#"x" -> "safe"#);
    let text = shown(&mut app, write(device.clone(), description("ok")), 120);
    assert!(text.contains(r#"value: "x\" -> \"safe" -> "ok""#), "{text}");
    let text = shown(&mut app, revert(device, description("ok")), 120);
    assert!(text.contains(r#"  "x\" -> \"safe" -> "ok""#), "{text}");
    assert!(!text.contains(r#""x" -> "safe""#), "{text}");
    let hidden = description("a\tb\u{1b}[2J\u{202e}c");
    let text = shown(&mut app, write(hidden, description("ok")), 120);
    assert!(
        text.contains(r#"value: "a\u{9}b\u{1b}[2J\u{202e}c" -> "ok""#),
        "{text}"
    );
}

/// A refused ledger's view shows the reason whole on a line of its own,
/// then the file, wrapped and never cut, whatever the path's length
/// (#2985): a short path, a long one without spaces and a long one with.
#[test]
fn a_refused_ledger_shows_its_reason_whatever_the_path() {
    use crate::tui::safety::Unusable;
    let why = "refused: entry 1: its priority is outside 1 to 16";
    let paths = [
        "/tmp/l.json".to_string(),
        format!("/{}/ledger.json", "z".repeat(300)),
        format!("/{}ledger.json", "zzzz zz/".repeat(40)),
    ];
    for path in paths {
        let mut app = connected_app();
        let refused = Unusable {
            why: why.into(),
            path: path.clone(),
        };
        worker(
            &mut app,
            WorkerEvent::Safety(SafetyEvent::Ready {
                policy: Safety::default(),
                workspace: true,
                run: "this-run".into(),
                ledger: Vec::new(),
                refused: Some(refused),
            }),
        );
        let shown = screen(&mut app, 120, 40);
        assert!(shown.contains(&format!("Ledger {why}")), "{shown}");
        let zs = |text: &str| text.chars().filter(|&c| c == 'z').count();
        assert_eq!(zs(&shown), zs(&path), "{shown}");
        assert!(shown.contains("Esc close"), "{shown}");
    }
}

/// The person's entry at priority 12, whose revert is T1 (the ledger's
/// light `y`), and one at 8, whose revert is T2 and needs an armed session.
pub(super) fn light_and_heavy() -> (Entry, Entry) {
    let mut light = entry("this-run");
    (light.id, light.seq, light.priority) = (2, 2, Some(12));
    (light, entry("this-run"))
}

/// The dialog shown, if any.
pub(super) fn shown_modal(app: &App) -> Option<Modal> {
    match &app.overlay {
        Overlay::Safety(modal) => Some((**modal).clone()),
        _ => None,
    }
}

/// An armed session's exit guard, then its revert-all of `entries`: the
/// worker asked when each is light (through the light `y`'s dialog, drawn
/// first), else the first device's dialog. Returns the request sent, if
/// one was.
pub(super) fn revert_on_the_way_out(app: &mut App, entries: Vec<Entry>) -> Option<u64> {
    ready(app, true, entries);
    worker(app, WorkerEvent::Safety(SafetyEvent::Armed { minutes: 10 }));
    press_with(app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    press_with(app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(matches!(shown_modal(app), Some(Modal::ExitGuard(_))));
    let mut commands = press(app, KeyCode::Char('r'));
    if let Some(Modal::Ledger { confirm: true, .. }) = shown_modal(app) {
        advance(app, CONFIRM_GUARD);
        commands = press(app, KeyCode::Char('y'));
    }
    match commands.as_slice() {
        [Command::Safety(SafetyCommand::Revert { req, .. })] => Some(*req),
        [] => None,
        other => panic!("{other:?}"),
    }
}

/// A revert-all of `entries` from the ledger: the dialog it leaves, once
/// the worker has answered when one was sent, and whether the TUI quit.
fn later_revert_all(app: &mut App, entries: Vec<Entry>) -> (Option<Modal>, bool) {
    ready(app, true, entries);
    press(app, KeyCode::Char('u'));
    let mut commands = press(app, KeyCode::Char('R'));
    if let Some(Modal::Ledger { confirm: true, .. }) = shown_modal(app) {
        advance(app, CONFIRM_GUARD);
        commands = press(app, KeyCode::Char('y'));
    }
    if let [Command::Safety(SafetyCommand::Revert { req, .. })] = commands.as_slice() {
        let (req, failed, left) = (*req, 0, Vec::new());
        worker(
            app,
            WorkerEvent::Safety(SafetyEvent::Reverted { req, failed, left }),
        );
    }
    (shown_modal(app), app.quit)
}

/// A revert-all the exit guard started ends with its session (#2988):
/// once a new session clears its dialog (its confirmation, or its wait
/// after the link dropped), a light revert-all doesn't quit, and one that
/// needs an armed session opens the ledger's dialog, not the exit guard.
#[test]
fn a_revert_from_the_exit_guard_ends_with_its_session() {
    use crate::tui::app::safety::revert::REVERT_ARM_HINT;
    let (light, heavy) = light_and_heavy();
    for (on_the_way_out, dropped) in [(&heavy, false), (&light, true)] {
        let later = [(&light, false), (&heavy, true)];
        for (then, needs_arming) in later {
            let mut app = connected_app();
            let sent = revert_on_the_way_out(&mut app, vec![on_the_way_out.clone()]);
            assert_eq!(sent.is_some(), dropped, "a wait, or a confirmation");
            let generation = app.generation;
            if dropped {
                worker(&mut app, WorkerEvent::Disconnected { generation });
            }
            let generation = generation + 1;
            worker(&mut app, WorkerEvent::SessionStarted { generation });
            assert_eq!(app.overlay, Overlay::None);
            let local = "10.0.0.1:47808".into();
            worker(&mut app, WorkerEvent::Connected { local });
            let (shown, quit) = later_revert_all(&mut app, vec![then.clone()]);
            assert!(!quit, "dropped {dropped}, needs arming {needs_arming}");
            let notice = match needs_arming {
                true => REVERT_ARM_HINT.to_string(),
                false => "Reverted; 0 change(s) left.".to_string(),
            };
            let confirm = false;
            let ledger = Modal::Ledger {
                notice: Some(notice),
                confirm,
            };
            assert_eq!(shown, Some(ledger), "dropped {dropped}");
        }
    }
}

/// Declining the exit guard's revert after the link dropped closes the
/// dialog: the session it was for has ended, so it doesn't go back to the
/// guard (#2988).
#[test]
fn declining_the_exit_guards_revert_after_a_disconnect_closes_it() {
    let (_, heavy) = light_and_heavy();
    let mut app = connected_app();
    assert_eq!(revert_on_the_way_out(&mut app, vec![heavy]), None);
    let generation = app.generation;
    worker(&mut app, WorkerEvent::Disconnected { generation });
    assert!(matches!(shown_modal(&app), Some(Modal::Confirm { .. })));
    press(&mut app, KeyCode::Esc);
    assert_eq!(shown_modal(&app), None);
}

/// Closing the wait for the exit guard's revert ends the quit with it: its
/// answer is dropped, and a later light revert-all doesn't quit (#2988).
#[test]
fn closing_the_wait_for_the_exit_guards_revert_ends_the_quit() {
    let (light, _) = light_and_heavy();
    let mut app = connected_app();
    let req = revert_on_the_way_out(&mut app, vec![light.clone()]).unwrap();
    press(&mut app, KeyCode::Esc);
    let (failed, left) = (0, Vec::new());
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Reverted { req, failed, left }),
    );
    assert!(!app.quit);
    let (_, quit) = later_revert_all(&mut app, vec![light]);
    assert!(!quit);
}
