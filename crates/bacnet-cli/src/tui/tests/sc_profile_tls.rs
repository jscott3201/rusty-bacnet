//! The BACnet/SC profile editor's TLS settings (#2903, #2872): the
//! key-exchange policy, the peer chain limit and the authentication policy
//! as fields, checked as the profile file and the flags check them, with
//! the editor still fitting the minimum terminal.

use super::*;
use crate::tui::app::Link;
use crate::tui::app::Overlay;
use crate::tui::app::connection::{
    AUTHENTICATION_FIELD, CHAIN_LIMIT_FIELD, Connection, KEY_EXCHANGE_FIELD, SC_LABELS,
};
use crate::tui::profile::checks::Checks;
use crate::tui::profile::service::{Reply, Request};
use crate::tui::profile::{Overrides, Profile};
use bacnet_transport::sc::{ScAuthenticationPolicy, ScKeyExchangePolicy};
use insta::assert_snapshot;

/// The widest error the editor shows in one row of an 80-column terminal.
pub(super) const ONE_ROW: usize = 72;

/// The editor on a new BACnet/SC profile with every required field filled
/// in and the others left at their defaults.
pub(super) fn editor() -> App {
    let mut app = new_app(None);
    app.link = Link::Down;
    app.overlay = Overlay::Connection;
    app.connection = Some(Connection::new(Overrides::default()));
    press(&mut app, KeyCode::Char('s'));
    for text in [
        "hub-west",
        "wss://hub.site.example:443/bacnet",
        "",
        "/etc/bacnet/site/ca.pem",
        "/etc/bacnet/site/node.pem",
        "/etc/bacnet/site/node.key",
    ] {
        type_text(&mut app, text);
        press(&mut app, KeyCode::Tab);
    }
    app
}

pub(super) fn connection(app: &App) -> &Connection {
    app.connection.as_ref().unwrap()
}

/// Replace the text of `field` with `text`.
pub(super) fn set(app: &mut App, field: usize, text: &str) {
    while connection(app).focus != field {
        press(app, KeyCode::Tab);
    }
    for _ in 0..connection(app).fields[field].len() {
        press(app, KeyCode::Backspace);
    }
    type_text(app, text);
}

/// Press Enter: the profile the editor asks to save, or its refusal.
pub(super) fn save(app: &mut App) -> Result<Profile, String> {
    let commands = press(app, KeyCode::Enter);
    match commands.as_slice() {
        [Command::Profile(Request::Save { profile, .. })] => Ok(profile.clone()),
        [] => Err(connection(app).error.clone().expect("a refusal")),
        other => panic!("expected a save or a refusal, got {other:?}"),
    }
}

/// A new profile starts from the transport's defaults, and saving it
/// unchanged keeps them.
#[test]
fn the_editor_starts_from_the_defaults() {
    let mut app = editor();
    assert_eq!(SC_LABELS[KEY_EXCHANGE_FIELD], "Key exchange");
    assert_eq!(SC_LABELS[CHAIN_LIMIT_FIELD], "Chain limit");
    assert_eq!(SC_LABELS[AUTHENTICATION_FIELD], "Auth policy");
    let fields = &connection(&app).fields;
    assert_eq!(fields.len(), SC_LABELS.len());
    assert_eq!(fields[KEY_EXCHANGE_FIELD], "prefer-hybrid");
    assert_eq!(fields[CHAIN_LIMIT_FIELD], "4");
    assert_eq!(fields[AUTHENTICATION_FIELD], "any-supported");
    let sc = save(&mut app).unwrap().sc.unwrap();
    assert_eq!(sc.key_exchange.0, ScKeyExchangePolicy::PreferHybrid);
    assert_eq!(sc.peer_chain_limit.0.get(), 4);
    assert_eq!(sc.authentication.0, ScAuthenticationPolicy::AnySupported);
}

/// Each field takes what its flag and profile key take and nothing else,
/// and each refusal fits one row at 80 columns.
#[test]
fn each_field_is_checked_as_its_flag_is() {
    for (field, wrong, says) in [
        (
            KEY_EXCHANGE_FIELD,
            &["hybrid", "Prefer-Hybrid", ""][..],
            "Key exchange: use prefer-hybrid, classical-only, hybrid-required",
        ),
        (
            CHAIN_LIMIT_FIELD,
            &["0", "17", "four", "-1", ""],
            "Chain limit: use 1 to 16 certificates",
        ),
        (
            AUTHENTICATION_FIELD,
            &["ml-dsa", "ML-DSA-Required", ""],
            "Auth policy: use any-supported, ml-dsa-required",
        ),
    ] {
        for text in wrong {
            let mut app = editor();
            set(&mut app, field, text);
            let error = save(&mut app).unwrap_err();
            assert_eq!(error, says, "{text:?}");
            assert!(error.chars().count() <= ONE_ROW, "{error}");
        }
    }

    for policy in ScKeyExchangePolicy::ALL {
        let mut app = editor();
        set(&mut app, KEY_EXCHANGE_FIELD, policy.as_str());
        let sc = save(&mut app).unwrap().sc.unwrap();
        assert_eq!(sc.key_exchange.0, *policy);
    }
    for count in ["1", "9", "16"] {
        let mut app = editor();
        set(&mut app, CHAIN_LIMIT_FIELD, count);
        let sc = save(&mut app).unwrap().sc.unwrap();
        assert_eq!(sc.peer_chain_limit.0.get().to_string(), count);
    }
}

/// `ml-dsa-required` is refused beside any key exchange but
/// `hybrid-required`, in the editor's own labels and in one row; with it,
/// both are saved.
#[test]
fn the_authentication_policy_is_held_to_its_key_exchange() {
    for key_exchange in ["prefer-hybrid", "classical-only"] {
        let mut app = editor();
        set(&mut app, KEY_EXCHANGE_FIELD, key_exchange);
        set(&mut app, AUTHENTICATION_FIELD, "ml-dsa-required");
        let error = save(&mut app).unwrap_err();
        assert_eq!(
            error,
            "Auth policy ml-dsa-required needs Key exchange hybrid-required"
        );
        assert!(error.chars().count() <= ONE_ROW, "{error}");
    }
    let mut app = editor();
    set(&mut app, KEY_EXCHANGE_FIELD, "hybrid-required");
    set(&mut app, AUTHENTICATION_FIELD, "ml-dsa-required");
    let sc = save(&mut app).unwrap().sc.unwrap();
    assert_eq!(sc.key_exchange.0, ScKeyExchangePolicy::HybridRequired);
    assert_eq!(sc.authentication.0, ScAuthenticationPolicy::MlDsaRequired);
}

/// A saved profile's settings come back into the editor, and changing one
/// drops the profile's authorization, as editing the file's key does: the
/// MCP consent covered the old value.
#[test]
fn a_changed_setting_is_authorized_again() {
    let mut saved = Profile::sc_default();
    {
        let sc = saved.sc.as_mut().unwrap();
        sc.hub_url = "wss://hub.site.example:443/bacnet".into();
        sc.ca = "/etc/bacnet/site/ca.pem".into();
        sc.cert = "/etc/bacnet/site/node.pem".into();
        sc.key = "/etc/bacnet/site/node.key".into();
        sc.assign_identity().unwrap();
        sc.key_exchange.0 = ScKeyExchangePolicy::HybridRequired;
        sc.authentication.0 = ScAuthenticationPolicy::MlDsaRequired;
        sc.peer_chain_limit.0 = bacnet_transport::sc::ScPeerChainLimit::new(3).unwrap();
    }
    saved.authorized_at_unix = Some(1_794_000_000);
    saved.authorized_safety = Some(saved.safety.clone());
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
    let fields = &connection(&app).fields;
    assert_eq!(fields[KEY_EXCHANGE_FIELD], "hybrid-required");
    assert_eq!(fields[CHAIN_LIMIT_FIELD], "3");
    assert_eq!(fields[AUTHENTICATION_FIELD], "ml-dsa-required");
    // Saved unchanged, the authorization stands.
    assert_eq!(
        save(&mut app).unwrap().authorized_at_unix,
        Some(1_794_000_000)
    );

    for (field, text) in [
        (CHAIN_LIMIT_FIELD, "5"),
        (AUTHENTICATION_FIELD, "any-supported"),
    ] {
        let mut app = open(&saved);
        set(&mut app, field, text);
        let edited = save(&mut app).unwrap();
        assert_eq!(edited.authorized_at_unix, None, "{}", SC_LABELS[field]);
        assert_eq!(edited.authorized_safety, None);
    }
    // The key exchange too: lowering it alone is refused by the pairing, so
    // it is changed together with the policy.
    let mut app = open(&saved);
    set(&mut app, KEY_EXCHANGE_FIELD, "prefer-hybrid");
    assert!(save(&mut app).is_err());
    set(&mut app, AUTHENTICATION_FIELD, "any-supported");
    assert_eq!(save(&mut app).unwrap().authorized_at_unix, None);
}

/// The keys line, one line of help for the focused field and the error fit
/// the minimum terminal beside the fields, which scroll (#2903): the two
/// past the window are counted on the border. The help follows the focus.
#[test]
fn the_editor_fits_80x24_with_its_error_and_the_focused_fields_help() {
    use crate::tui::app::connection::KEY_PINS_FIELD;
    let mut app = editor();
    set(&mut app, AUTHENTICATION_FIELD, "ml-dsa-required");
    let error = save(&mut app).unwrap_err();
    let text = screen(&mut app, 80, 24);
    for label in &SC_LABELS[..=KEY_PINS_FIELD] {
        assert!(text.contains(label), "{label} in\n{text}");
    }
    assert!(text.contains(" ↓ 2 more "), "{text}");
    assert!(text.contains(&error), "{text}");
    assert!(text.contains("Tab/Shift-Tab fields"), "{text}");
    assert!(
        text.contains("any-supported, or ml-dsa-required: ML-DSA files and hybrid-required."),
        "{text}"
    );
    assert_snapshot!("sc_profile_editor_tls_80x24", text);
    assert_snapshot!("sc_profile_editor_tls_120x40", screen(&mut app, 120, 40));

    for (field, help) in [
        (
            KEY_EXCHANGE_FIELD,
            "TLS groups: prefer-hybrid, classical-only or hybrid-required.",
        ),
        (
            CHAIN_LIMIT_FIELD,
            "Certificates the hub may present, its own included: 1 to 16.",
        ),
        (1, "Hub URLs are wss://. A failover hub needs Reconnect on."),
        (4, "Files are PEM paths; only the paths are saved."),
        (7, "Blank VMAC / UUID: generated once on save, then kept."),
        (
            SC_LABELS.len() - 1,
            "Writes: never or session (W arms). Dangerous: allows priority 6.",
        ),
    ] {
        while connection(&app).focus != field {
            press(&mut app, KeyCode::Tab);
        }
        let text = screen(&mut app, 80, 24);
        assert!(text.contains(help), "{}: {text}", SC_LABELS[field]);
        assert!(help.chars().count() <= ONE_ROW, "{help}");
    }
}

/// The preview of a resolved profile names the authentication policy, with
/// its marker when it is not the default.
#[test]
fn the_preview_shows_the_authentication_policy() {
    let preview = |policy: ScAuthenticationPolicy| {
        let mut p = Profile::sc_default();
        let sc = p.sc.as_mut().unwrap();
        sc.hub_url = "wss://hub.site.example:443/bacnet".into();
        sc.ca = "/etc/bacnet/site/ca.pem".into();
        sc.cert = "/etc/bacnet/site/node.pem".into();
        sc.key = "/etc/bacnet/site/node.key".into();
        sc.assign_identity().unwrap();
        sc.key_exchange.0 = ScKeyExchangePolicy::HybridRequired;
        sc.authentication.0 = policy;
        let mut app = new_app(None);
        app.link = Link::Down;
        app.overlay = Overlay::Connection;
        app.connection = Some(Connection::new(Overrides::default()));
        worker(
            &mut app,
            WorkerEvent::Profile(Ok(Reply::Loaded {
                name: "hub-west".into(),
                profile: p,
                checks: Checks::default(),
            })),
        );
        screen(&mut app, 120, 40)
    };
    let text = preview(ScAuthenticationPolicy::AnySupported);
    assert!(text.contains("Authentication: any-supported "), "{text}");
    assert!(
        !text.contains("Authentication: any-supported [!]"),
        "{text}"
    );
    let text = preview(ScAuthenticationPolicy::MlDsaRequired);
    assert!(
        text.contains("Authentication: ml-dsa-required [!] not the default"),
        "{text}"
    );
}

/// The Hub connection view has an "Auth" row under "Policy" only for a
/// policy other than the default, marked as the key-exchange policy's is.
#[test]
fn the_hub_connection_view_marks_a_policy_that_is_not_the_default() {
    use super::sc_screen::{PRIMARY_VMAC, connected, hub_chain, hub_tls, sc, sc_app};
    use crate::tui::app::watch::Screen;
    use crate::tui::sc::ScReport;
    use bacnet_transport::sc::ScActiveHub;
    let view = |tls: bacnet_ops::sc_report::ScTlsReport| {
        let mut app = sc_app();
        sc(
            &mut app,
            ScReport::Status(connected(ScActiveHub::Primary, PRIMARY_VMAC)),
        );
        sc(&mut app, ScReport::Chain(hub_chain(), Some(Box::new(tls))));
        app.screen = Screen::Sc;
        screen(&mut app, 120, 40)
    };
    let text = view(hub_tls());
    assert!(text.contains("│Policy    prefer-hybrid "), "{text}");
    assert!(!text.contains("│Auth "), "{text}");

    let policy = ScAuthenticationPolicy::MlDsaRequired;
    let mut tls = hub_tls();
    tls.key_exchange_policy = "hybrid-required";
    tls.authentication_policy = policy.as_str();
    tls.authentication_policy_note = bacnet_ops::sc_report::authentication_note(policy);
    let text = view(tls);
    assert!(
        text.contains("│Auth      ml-dsa-required [!] not the default"),
        "{text}"
    );
    let rows: Vec<&str> = text.lines().collect();
    let policy = rows
        .iter()
        .position(|row| row.contains("│Policy "))
        .unwrap();
    assert!(rows[policy + 1].contains("│Auth "), "{text}");
}
