//! The BACnet/SC profile editor's hub fields (#2903, from #2855): the hub
//! name check and the hub key pins, checked by the profile loader's own
//! parsers, a pin taken from a certificate file as `sc-check` computes it,
//! and the field list scrolling at the minimum terminal.

use super::sc_profile_tls::{ONE_ROW, connection, editor, save, set};
use super::*;
use crate::tui::app::Link;
use crate::tui::app::Overlay;
use crate::tui::app::connection::{Connection, KEY_PINS_FIELD, NAME_CHECK_FIELD, SC_LABELS};
use crate::tui::profile::checks::Checks;
use crate::tui::profile::mcp::McpSection;
use crate::tui::profile::service::Reply;
use crate::tui::profile::{Overrides, Profile};
use bacnet_transport::sc::ScHubNameCheck;
use insta::assert_snapshot;

/// A pin no key here has, and another.
const PIN: &str = "spki-sha256:abababababababababababababababababababababababababababababababab";
const OTHER: &str = "spki-sha256:cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

/// The off warning the editor shows under the name check.
const OFF_WARNING: &str = "! Off: the hub is then trusted by its key pins, or by the CA alone.";

fn focus(app: &mut App, field: usize) {
    while connection(app).focus != field {
        press(app, KeyCode::Tab);
    }
}

/// [`save`], then the coordinator's answer that the file was not written,
/// so the editor stays open and takes keys again.
fn save_open(app: &mut App) -> Result<Profile, String> {
    let saved = save(app)?;
    worker(app, WorkerEvent::Profile(Err("not written".into())));
    Ok(saved)
}

/// The rows of a frame, without their quotes.
fn rows(text: &str) -> Vec<&str> {
    text.lines().map(|row| row.trim_matches('"')).collect()
}

/// `text` without white space, borders and quotes, so text wrapped over
/// several rows of a dialog reads as one run.
fn squeezed(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_whitespace() && !"│┌┐└┘─\"".contains(*ch))
        .collect()
}

/// The defaults show as the profile file has them and save unchanged; the
/// name check takes `required` and `off`, by the flag's parser, and nothing
/// else. Off shows the one-line warning under the field and saves with no
/// dialog of its own.
#[test]
fn the_name_check_takes_the_transports_names() {
    let mut app = editor();
    assert_eq!(SC_LABELS[NAME_CHECK_FIELD], "Name check");
    assert_eq!(SC_LABELS[KEY_PINS_FIELD], "Hub key pins");
    assert_eq!(connection(&app).fields[NAME_CHECK_FIELD], "required");
    assert_eq!(connection(&app).fields[KEY_PINS_FIELD], "");
    let sc = save(&mut app).unwrap().sc.unwrap();
    assert_eq!(sc.hub_name_check.0, ScHubNameCheck::Required);
    assert!(sc.hub_key_pins.0.is_empty());

    for wrong in ["none", "Off", "REQUIRED", "", "off "] {
        let mut app = editor();
        set(&mut app, NAME_CHECK_FIELD, wrong);
        let error = save(&mut app).unwrap_err();
        assert_eq!(error, "Name check: use required, off", "{wrong:?}");
        assert!(error.chars().count() <= ONE_ROW, "{error}");
    }

    let mut app = editor();
    set(&mut app, NAME_CHECK_FIELD, "off");
    let text = screen(&mut app, 80, 24);
    let shown = rows(&text);
    let at = shown
        .iter()
        .position(|row| row.contains("> Name check    off_"))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(shown[at + 1].contains(OFF_WARNING), "{text}");
    assert!(OFF_WARNING.chars().count() + 2 <= ONE_ROW);
    // Enter saves at once: the preview asks before each dial.
    let sc = save_open(&mut app).unwrap().sc.unwrap();
    assert_eq!(sc.hub_name_check.0, ScHubNameCheck::Off);
    // Required again, the warning goes.
    set(&mut app, NAME_CHECK_FIELD, "required");
    assert!(!screen(&mut app, 80, 24).contains(OFF_WARNING));
}

/// The pins field goes through the profile loader's parser: a pin with a
/// sign, of the wrong length or prefix, a pin given twice and a ninth are
/// refused on the error line; up to eight, separated by commas or spaces,
/// are saved in the order given.
#[test]
fn bad_pins_are_refused_as_the_profile_file_refuses_them() {
    let hex = |digits: &str| format!("spki-sha256:{digits}");
    let nine: Vec<String> = (0..9).map(|i| format!("spki-sha256:{i:064x}")).collect();
    for (text, says) in [
        (
            hex(&format!("+{}", "a".repeat(63))),
            "Hub key pins: pin 1 is not spki-sha256: and 64 hex digits".to_owned(),
        ),
        (
            format!("{PIN}, {}", hex(&format!("-{}", "b".repeat(63)))),
            "Hub key pins: pin 2 is not spki-sha256: and 64 hex digits".to_owned(),
        ),
        (
            hex(&"a".repeat(63)),
            "Hub key pins: pin 1 is not spki-sha256: and 64 hex digits".to_owned(),
        ),
        (
            format!("{PIN} {}", hex(&"a".repeat(65))),
            "Hub key pins: pin 2 is not spki-sha256: and 64 hex digits".to_owned(),
        ),
        (
            format!("sha256:{}", "a".repeat(64)),
            "Hub key pins: pin 1 is not spki-sha256: and 64 hex digits".to_owned(),
        ),
        (
            format!("{PIN}, {OTHER}, {PIN}"),
            format!("the BACnet/SC hub key pin {PIN} is given twice"),
        ),
        (
            nine.join(", "),
            "a BACnet/SC node takes at most 8 hub key pins; more were given".to_owned(),
        ),
    ] {
        let mut app = editor();
        set(&mut app, KEY_PINS_FIELD, &text);
        assert_eq!(connection(&app).fields[KEY_PINS_FIELD], text, "typed whole");
        let error = save(&mut app).unwrap_err();
        assert_eq!(error, says, "{text}");
        // The refusal shows in full at the minimum terminal.
        let shown = screen(&mut app, 80, 24);
        assert!(
            squeezed(&shown).contains(&squeezed(&says)),
            "{says}\n{shown}"
        );
    }

    let pins = |sc: &crate::tui::profile::sc::Sc| -> Vec<String> {
        sc.hub_key_pins
            .0
            .as_slice()
            .iter()
            .map(ToString::to_string)
            .collect()
    };
    for text in [
        format!("{PIN},{OTHER}"),
        format!("{PIN} {OTHER}"),
        format!(" {PIN} ,, {OTHER} "),
        format!(
            "{}, {}",
            PIN.to_uppercase().replace("SPKI-SHA256", "spki-sha256"),
            OTHER
        ),
    ] {
        let mut app = editor();
        set(&mut app, KEY_PINS_FIELD, &text);
        let sc = save(&mut app).unwrap().sc.unwrap();
        assert_eq!(pins(&sc), [PIN, OTHER], "{text}");
    }
    let mut app = editor();
    set(&mut app, KEY_PINS_FIELD, &nine[..8].join(", "));
    let sc = save(&mut app).unwrap().sc.unwrap();
    assert_eq!(pins(&sc), nine[..8]);
}

/// A saved profile's hub fields come back into the editor. Changing either
/// drops the profile's authorization and its MCP consent, as editing the
/// file's key does, since both covered the old value; saved unchanged, both
/// stand.
#[test]
fn a_changed_hub_check_is_authorized_again() {
    let mut saved = Profile::sc_default();
    {
        let sc = saved.sc.as_mut().unwrap();
        sc.hub_url = "wss://hub.site.example:443/bacnet".into();
        sc.ca = "/etc/bacnet/site/ca.pem".into();
        sc.cert = "/etc/bacnet/site/node.pem".into();
        sc.key = "/etc/bacnet/site/node.key".into();
        sc.assign_identity().unwrap();
        sc.hub_key_pins = crate::tui::profile::sc::HubKeyPins::parse([PIN]).unwrap();
    }
    saved.authorized_at_unix = Some(1_794_000_000);
    saved.authorized_safety = Some(saved.safety.clone());
    let mut mcp = McpSection::default();
    mcp.authorize(1_794_000_000, saved.link());
    saved.mcp = Some(Box::new(mcp));
    assert!(saved.mcp.as_ref().unwrap().authorized());
    let open = |saved: &Profile| {
        let mut app = new_app(None);
        app.link = Link::Down;
        app.overlay = Overlay::Connection;
        app.connection = Some(Connection::new(Overrides::default()));
        worker(
            &mut app,
            WorkerEvent::Profile(Ok(Reply::Loaded {
                name: "hub-west".into(),
                profile: saved.clone(),
                checks: Checks::default(),
            })),
        );
        press(&mut app, KeyCode::Char('e'));
        app
    };

    let mut app = open(&saved);
    assert_eq!(connection(&app).fields[NAME_CHECK_FIELD], "required");
    assert_eq!(connection(&app).fields[KEY_PINS_FIELD], PIN);
    let kept = save(&mut app).unwrap();
    assert_eq!(kept.authorized_at_unix, Some(1_794_000_000));
    assert!(kept.mcp.unwrap().authorized(), "unchanged, consent stands");

    for (field, text) in [
        (NAME_CHECK_FIELD, "off".to_owned()),
        (KEY_PINS_FIELD, format!("{PIN}, {OTHER}")),
        (KEY_PINS_FIELD, String::new()),
    ] {
        let mut app = open(&saved);
        set(&mut app, field, &text);
        let edited = save(&mut app).unwrap();
        let label = SC_LABELS[field];
        assert_eq!(edited.authorized_at_unix, None, "{label} {text:?}");
        assert_eq!(edited.authorized_safety, None, "{label}");
        let mcp = edited.mcp.unwrap();
        assert!(!mcp.authorized(), "{label} {text:?}: MCP consent again");
        assert_eq!(mcp.authorized_transport, None, "{label}");
    }
}

/// What the editor saves, the profile store writes and reads back as it
/// was: the name check and the pins, in their order. The editor opened on
/// the profile read back shows both as saved.
#[test]
fn the_hub_fields_come_back_from_the_store_as_saved() {
    use crate::tui::profile::service::Service;
    use crate::tui::profile::store::Store;
    let root = tempfile::tempdir().unwrap();
    let service = Service::new(Ok(Store::new(root.path().into())), Overrides::default());
    let mut app = editor();
    set(&mut app, NAME_CHECK_FIELD, "off");
    set(&mut app, KEY_PINS_FIELD, &format!("{OTHER} {PIN}"));
    let saved = save(&mut app).unwrap();
    service.save("hub-west", saved.clone(), true, None).unwrap();
    let Reply::Loaded {
        profile: loaded, ..
    } = service.load("hub-west").unwrap()
    else {
        panic!("expected the profile");
    };
    let (was, now) = (saved.sc.unwrap(), loaded.sc.clone().unwrap());
    assert_eq!(now.hub_name_check, was.hub_name_check);
    assert_eq!(now.hub_name_check.0, ScHubNameCheck::Off);
    assert_eq!(now.hub_key_pins, was.hub_key_pins);
    let pins: Vec<String> = now
        .hub_key_pins
        .0
        .as_slice()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(pins, [OTHER, PIN]);

    let mut app = new_app(None);
    app.link = Link::Down;
    app.overlay = Overlay::Connection;
    app.connection = Some(Connection::new(Overrides::default()));
    worker(
        &mut app,
        WorkerEvent::Profile(Ok(Reply::Loaded {
            name: "hub-west".into(),
            profile: loaded,
            checks: Checks::default(),
        })),
    );
    press(&mut app, KeyCode::Char('e'));
    assert_eq!(connection(&app).fields[NAME_CHECK_FIELD], "off");
    assert_eq!(
        connection(&app).fields[KEY_PINS_FIELD],
        format!("{OTHER}, {PIN}")
    );
}

/// At 80x24 the nineteen fields scroll, keeping the focused one in view,
/// and the title, the keys, the help and the error always show; the border
/// counts the fields out of view. At 120x40 they all fit. Snapshots at both
/// sizes with the editor at each end.
#[test]
fn the_field_list_scrolls_to_each_end_at_80x24_and_fits_120x40() {
    let mut app = editor();
    set(&mut app, NAME_CHECK_FIELD, "off");
    focus(&mut app, 0);
    let top = screen(&mut app, 80, 24);
    assert!(top.contains("Create a BACnet/SC profile"), "{top}");
    assert!(top.contains("> Name          hub-west_"), "{top}");
    assert!(!top.contains("Dangerous"), "{top}");
    assert!(!top.contains(" ↑ "), "{top}");
    assert!(top.contains(" ↓ 2 more "), "{top}");
    assert_snapshot!("sc_profile_editor_top_80x24", top);
    let wide = screen(&mut app, 120, 40);
    for label in SC_LABELS {
        assert!(wide.contains(label), "{label}: {wide}");
    }
    assert!(!wide.contains(" more "), "{wide}");
    assert_snapshot!("sc_profile_editor_top_120x40", wide);

    focus(&mut app, SC_LABELS.len() - 1);
    let bottom = screen(&mut app, 80, 24);
    assert!(bottom.contains("Create a BACnet/SC profile"), "{bottom}");
    assert!(bottom.contains("> Dangerous     false_"), "{bottom}");
    assert!(bottom.contains(OFF_WARNING), "{bottom}");
    assert!(!bottom.contains("Hub URL"), "{bottom}");
    assert!(bottom.contains(" ↑ 2 more "), "{bottom}");
    assert!(!bottom.contains(" ↓ "), "{bottom}");
    assert_snapshot!("sc_profile_editor_bottom_80x24", bottom);
    assert_snapshot!("sc_profile_editor_bottom_120x40", screen(&mut app, 120, 40));

    // Each field in turn, with an error over several rows: its row, its
    // warning, the title, the keys and the error all show.
    let error = format!("the BACnet/SC hub key pin {PIN} is given twice");
    for (field, label) in SC_LABELS.iter().enumerate() {
        focus(&mut app, field);
        app.connection.as_mut().unwrap().error = Some(error.clone());
        let text = screen(&mut app, 80, 24);
        assert!(text.contains(&format!("> {label}")), "{label}: {text}");
        assert!(
            text.contains("Create a BACnet/SC profile"),
            "{label}: {text}"
        );
        assert!(text.contains("Tab/Shift-Tab fields"), "{label}: {text}");
        assert!(
            squeezed(&text).contains(&squeezed(&error)),
            "{label}: {text}"
        );
        if field == NAME_CHECK_FIELD {
            assert!(text.contains(OFF_WARNING), "{text}");
        }
        // The status bar keeps its row.
        assert!(rows(&text)[0].contains("disconnected"), "{label}: {text}");
    }
    // Moving back up from the end scrolls back.
    focus(&mut app, 0);
    assert_eq!(screen(&mut app, 80, 24), top);
}

/// Ctrl-F on the pins field asks for a hub certificate file; Enter asks the
/// coordinator for its pin, and the pin added is the one `sc-check` prints
/// for that file, with a line naming the certificate's subject. A pin
/// listed already, a file that is not a certificate, one that is missing
/// and a directory are refused on the error line. Esc goes back to the
/// fields, and Ctrl-F elsewhere asks for nothing.
#[cfg(feature = "sc-tls")]
#[test]
fn a_pin_from_a_certificate_file_is_the_one_sc_check_prints() {
    use crate::tui::profile::service::{Request, key_pin};
    use bacnet_test_pki::{Ca, Spec, Usage};
    use bacnet_transport::sc::ScKeyPin;
    let files = tempfile::tempdir().unwrap();
    let ca = Ca::new();
    let hub = ca.leaf(
        Spec::names(["hub.site.example"])
            .common_name("hub west")
            .usage(Usage::ServerAuth),
    );
    let pem = files.path().join("hub.pem");
    // A chain file: the hub's own certificate first, then its CA's.
    std::fs::write(&pem, hub.chain_pem() + &ca.pem()).unwrap();

    // The pin and subject as `bacnet sc-check --json --sc-cert FILE` prints
    // them.
    let (printed, subject) = {
        let path = pem.clone();
        let cli = crate::parse_on_large_stack(move || {
            <crate::args::Cli as clap::Parser>::parse_from([
                std::ffi::OsString::from("bacnet"),
                "sc-check".into(),
                "--json".into(),
                "--sc-cert".into(),
                path.into_os_string(),
            ])
        });
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let format = crate::output::OutputFormat::Json;
        crate::sc_check::execute(&cli, None, false, format, &mut out, &mut err);
        let doc: serde_json::Value = serde_json::from_slice(&out).unwrap();
        let first = &doc["inspection"]["certificates"][0];
        let text = |value: &serde_json::Value| value.as_str().unwrap().to_owned();
        (
            text(&first["spki_sha256"]),
            text(&first["metadata"]["subject"]),
        )
    };
    assert!(subject.contains("hub west"), "{subject}");
    let ask = |app: &mut App, path: &std::path::Path| {
        focus(app, KEY_PINS_FIELD);
        press_with(app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        assert_eq!(connection(app).pin_file.as_deref(), Some(""));
        type_text(app, &path.display().to_string());
        let commands = press(app, KeyCode::Enter);
        let [Command::Profile(Request::KeyPin(asked))] = commands.as_slice() else {
            panic!("expected a key pin request, got {commands:?}");
        };
        assert_eq!(asked, path);
        // The coordinator's answer.
        worker(app, WorkerEvent::KeyPin(key_pin(asked)));
    };

    let mut app = editor();
    set(&mut app, KEY_PINS_FIELD, OTHER);
    ask(&mut app, &pem);
    assert_eq!(connection(&app).pin_file, None);
    assert_eq!(connection(&app).error, None);
    let added = format!("Hub key pins: added the pin of {subject}");
    assert_eq!(connection(&app).notice.as_deref(), Some(added.as_str()));
    assert_eq!(
        connection(&app).fields[KEY_PINS_FIELD],
        format!("{OTHER}, {printed}")
    );
    let shown = screen(&mut app, 80, 24);
    assert!(squeezed(&shown).contains(&squeezed(&added)), "{shown}");
    // The next key clears it.
    press(&mut app, KeyCode::Tab);
    assert_eq!(connection(&app).notice, None);
    let sc = save_open(&mut app).unwrap().sc.unwrap();
    assert_eq!(
        sc.hub_key_pins.0.as_slice(),
        [OTHER.parse().unwrap(), printed.parse::<ScKeyPin>().unwrap()]
    );

    // The same file again adds nothing.
    let before = connection(&app).fields[KEY_PINS_FIELD].clone();
    ask(&mut app, &pem);
    assert_eq!(connection(&app).fields[KEY_PINS_FIELD], before);
    let error = connection(&app).error.clone().unwrap();
    assert_eq!(
        error,
        "Hub key pins: that certificate's pin is listed already"
    );

    // A file with no certificate, and a missing one: refused, the field
    // unchanged and the path kept to fix.
    let key = files.path().join("hub.key");
    std::fs::write(&key, hub.key().pem()).unwrap();
    ask(&mut app, &key);
    let error = connection(&app).error.clone().unwrap();
    assert!(error.contains("No certificate was found"), "{error}");
    assert_eq!(connection(&app).fields[KEY_PINS_FIELD], before);
    assert!(connection(&app).pin_file.is_some());
    press(&mut app, KeyCode::Esc);
    let missing = files.path().join("missing.pem");
    ask(&mut app, &missing);
    let error = connection(&app).error.clone().unwrap();
    assert_eq!(
        error,
        format!("Hub certificate file {} does not exist", missing.display())
    );
    assert_eq!(connection(&app).fields[KEY_PINS_FIELD], before);
    press(&mut app, KeyCode::Esc);
    ask(&mut app, files.path());
    let error = connection(&app).error.clone().unwrap();
    assert!(error.ends_with(" is not a regular file"), "{error}");
    assert_eq!(connection(&app).fields[KEY_PINS_FIELD], before);

    // Esc leaves the path, then the editor.
    press(&mut app, KeyCode::Esc);
    assert_eq!(connection(&app).pin_file, None);
    assert!(app.connection.as_ref().unwrap().screen == crate::tui::app::connection::Screen::Edit);
    // Elsewhere, Ctrl-F asks for nothing and types nothing.
    focus(&mut app, NAME_CHECK_FIELD);
    press_with(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    assert_eq!(connection(&app).pin_file, None);
    assert_eq!(connection(&app).fields[NAME_CHECK_FIELD], "required");
}

/// The path is typed on the help's row, with what Enter and Esc do on the
/// keys' row; nothing is read until Enter.
#[test]
fn the_path_prompt_takes_the_help_row() {
    let mut app = editor();
    focus(&mut app, KEY_PINS_FIELD);
    press_with(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    type_text(&mut app, "/etc/bacnet/site/hub.pem");
    let text = screen(&mut app, 80, 24);
    assert!(
        text.contains("Hub certificate file: /etc/bacnet/site/hub.pem_"),
        "{text}"
    );
    assert!(
        text.contains("Enter adds the pin of this file's certificate | Esc back to fields"),
        "{text}"
    );
    assert!(!text.contains("Tab/Shift-Tab fields"), "{text}");
    assert_snapshot!("sc_profile_editor_pin_file_80x24", text);
    // Tab stays in the prompt; an empty path is refused without a request.
    press(&mut app, KeyCode::Tab);
    assert_eq!(connection(&app).focus, KEY_PINS_FIELD);
    for _ in 0.."/etc/bacnet/site/hub.pem".len() {
        press(&mut app, KeyCode::Backspace);
    }
    assert!(press(&mut app, KeyCode::Enter).is_empty());
    assert_eq!(
        connection(&app).error.as_deref(),
        Some("Type the path of the hub's certificate file")
    );
}
