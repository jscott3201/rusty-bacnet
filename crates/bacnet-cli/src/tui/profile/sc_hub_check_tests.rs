//! #2855: the hub name check and the hub key pins as profile keys under
//! `[sc]`, as flags over a named profile, and as preview warnings.

use super::sc_tests::sc_profile;
use super::store::Store;
use super::*;
use bacnet_transport::sc::{ScHubKeyPins, ScHubNameCheck, ScKeyPin};

const PIN: &str = "spki-sha256:abababababababababababababababababababababababababababababababab";
const OTHER: &str = "spki-sha256:cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

fn cli(args: &[&str]) -> crate::args::Cli {
    super::tests::cli(args)
}

fn pins(pins: &[&str]) -> ScHubKeyPins {
    ScHubKeyPins::new(pins.iter().map(|pin| pin.parse::<ScKeyPin>().unwrap())).unwrap()
}

/// The defaults (required, no pin) are left out of the file, so an older
/// profile and its MCP consent are unchanged; `off` and pins are written,
/// read back, reach the transport arguments and change the consent's link.
/// A bad name, a bad pin, a pin given twice and a ninth pin are refused on
/// load.
#[test]
fn the_hub_check_is_a_profile_key() {
    let files = tempfile::tempdir().unwrap();
    let mut p = sc_profile(files.path(), "wss://hub.example");
    p.sc_mut().assign_identity().unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path().into());
    let path = root.path().join("profiles/site.toml");
    let consented = p.link();

    store.save("site", &p, true).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("hub_name_check"), "{text}");
    assert!(!text.contains("hub_key_pins"), "{text}");
    let args = p.transport_args().unwrap();
    assert_eq!(args.sc_hub_name_check, ScHubNameCheck::Required);
    assert!(args.sc_hub_key_pins.is_empty());

    p.sc_mut().hub_name_check = sc::HubNameCheck(ScHubNameCheck::Off);
    p.sc_mut().hub_key_pins = sc::HubKeyPins(pins(&[PIN, OTHER]));
    store.save("site", &p, false).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("hub_name_check = \"off\""), "{text}");
    assert!(
        text.contains(&format!(
            "hub_key_pins = [\n    \"{PIN}\",\n    \"{OTHER}\",\n]"
        )),
        "{text}"
    );
    assert_eq!(store.load("site").unwrap(), p);
    let args = p.transport_args().unwrap();
    assert_eq!(args.sc_hub_name_check, ScHubNameCheck::Off);
    assert_eq!(args.sc_hub_key_pins, pins(&[PIN, OTHER]));
    assert_ne!(p.link(), consented, "a new hub check is authorized again");

    let written = format!("hub_key_pins = [\n    \"{PIN}\",\n    \"{OTHER}\",\n]");
    let nine: Vec<String> = (0..9)
        .map(|i| format!("\"spki-sha256:{i:064x}\""))
        .collect();
    for (from, to, why) in [
        (
            "hub_name_check = \"off\"".to_owned(),
            "hub_name_check = \"none\"".to_owned(),
            "'none' is not a hub name check: use required or off".to_owned(),
        ),
        (
            written.clone(),
            "hub_key_pins = [\"sha256:00\"]".to_owned(),
            "a BACnet/SC key pin is spki-sha256: followed by 64 hex digits".to_owned(),
        ),
        (
            written.clone(),
            format!("hub_key_pins = [\"{PIN}\", \"{PIN}\"]"),
            format!("the BACnet/SC hub key pin {PIN} is given twice"),
        ),
        (
            written.clone(),
            format!("hub_key_pins = [{}]", nine.join(", ")),
            "at most 8 hub key pins".to_owned(),
        ),
    ] {
        assert!(text.contains(&from), "{from}: {text}");
        std::fs::write(&path, text.replace(&from, &to)).unwrap();
        let error = store.load("site").unwrap_err();
        assert!(error.contains(&why), "{to}: {error}");
    }
    let eight = format!("hub_key_pins = [{}]", nine[..8].join(", "));
    std::fs::write(&path, text.replace(&written, &eight)).unwrap();
    assert_eq!(
        store.load("site").unwrap().sc.unwrap().hub_key_pins.0.len(),
        8
    );
}

/// The flags override a named profile; the pins given replace the
/// profile's rather than adding to them. A profile that is not an SC one
/// refuses either flag.
#[test]
fn the_hub_check_flags_override_a_named_profile() {
    let files = tempfile::tempdir().unwrap();
    let mut p = sc_profile(files.path(), "wss://hub.example");
    p.sc_mut().hub_name_check = sc::HubNameCheck(ScHubNameCheck::Off);
    p.sc_mut().hub_key_pins = sc::HubKeyPins(pins(&[PIN]));
    let resolve = |flags: &[&str]| {
        let mut args = vec!["bacnet"];
        args.extend_from_slice(flags);
        args.extend(["tui", "--profile", "site"]);
        let sc = Overrides::from_cli(&cli(&args))
            .unwrap()
            .resolve(&p)
            .unwrap()
            .sc
            .unwrap();
        (sc.hub_name_check.0, sc.hub_key_pins.0)
    };
    assert_eq!(resolve(&[]), (ScHubNameCheck::Off, pins(&[PIN])));
    assert_eq!(
        resolve(&["--sc-hub-name-check", "required"]),
        (ScHubNameCheck::Required, pins(&[PIN]))
    );
    assert_eq!(
        resolve(&["--sc-hub-key-pin", OTHER]),
        (ScHubNameCheck::Off, pins(&[OTHER]))
    );
    for flags in [
        ["--sc", "--sc-hub-name-check", "off", "discover"],
        ["--sc", "--sc-hub-key-pin", PIN, "discover"],
    ] {
        let mut line = vec!["bacnet"];
        line.extend(flags);
        assert!(overrides::has_transport_flags(&cli(&line)), "{line:?}");
    }
    for (flag, value) in [("--sc-hub-name-check", "off"), ("--sc-hub-key-pin", PIN)] {
        let flags = cli(&["bacnet", flag, value, "tui", "--profile", "site"]);
        let error = Overrides::from_cli(&flags)
            .unwrap()
            .resolve(&Profile::default())
            .unwrap_err();
        assert!(error.contains("SC flags"), "{flag}: {error}");
    }
}

/// The preview asks for the check turned off to be confirmed, and for the
/// lack of a pin beside it; a pin leaves only the first. The default adds
/// neither. The warnings come from the credential lint, an `sc-tls` part.
#[cfg(feature = "sc-tls")]
#[test]
fn the_preview_warns_of_a_check_turned_off() {
    let files = tempfile::tempdir().unwrap();
    let mut p = sc_profile(files.path(), "wss://hub.example");
    let warned = |p: &Profile| -> Vec<String> {
        checks::inspect(p)
            .warnings
            .into_iter()
            .filter(|w| w.starts_with("Hub name check off") || w.starts_with("No key pin"))
            .collect()
    };
    assert!(warned(&p).is_empty());
    p.sc_mut().hub_name_check = sc::HubNameCheck(ScHubNameCheck::Off);
    let both = warned(&p);
    assert_eq!(both.len(), 2, "{both:?}");
    assert!(both[1].contains("could pose as the hub"), "{both:?}");
    let checks = checks::inspect(&p);
    assert!(checks.unconfirmed(&[]).is_err(), "confirmed with y first");
    assert!(checks.unconfirmed(&checks.warnings).is_ok());
    p.sc_mut().hub_key_pins = sc::HubKeyPins(pins(&[PIN]));
    let one = warned(&p);
    assert_eq!(one.len(), 1, "{one:?}");
    assert!(one[0].starts_with("Hub name check off"), "{one:?}");
}
