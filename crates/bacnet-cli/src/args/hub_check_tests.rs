//! `--sc-hub-name-check` and `--sc-hub-key-pin` (#2855): the values each
//! takes, the transport arguments they reach, and the set the pins make.
//! Where each is refused: tests.rs, beside the other SC hardening flags.

use super::*;
use bacnet_transport::sc::{ScHubNameCheck, ScKeyPin};
use clap::error::ErrorKind;

/// A pin, for the refusal tests in tests.rs too.
pub(super) const PIN: &str =
    "spki-sha256:abababababababababababababababababababababababababababababababab";
const OTHER: &str = "spki-sha256:cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

fn parse(args: Vec<&'static str>) -> Result<Cli, clap::Error> {
    crate::parse_on_large_stack(move || {
        use clap::{CommandFactory, FromArgMatches};
        let mut matches = Cli::command().try_get_matches_from(args)?;
        let explicit_args = capture_sources(&matches)?;
        let mut cli = Cli::from_arg_matches_mut(&mut matches)?;
        cli.explicit_args = explicit_args;
        Ok(cli)
    })
}

fn args(cli: &Cli) -> crate::transport::TransportArgs {
    crate::transport::TransportArgs::from_cli(
        cli,
        std::net::Ipv4Addr::UNSPECIFIED,
        std::net::Ipv4Addr::BROADCAST,
    )
    .unwrap()
}

#[test]
fn the_hub_check_flags_reach_the_transport() {
    let plain = args(&parse(vec!["bacnet", "--sc", "discover"]).unwrap());
    assert_eq!(plain.sc_hub_name_check, ScHubNameCheck::Required);
    assert!(plain.sc_hub_key_pins.is_empty());

    for check in ScHubNameCheck::ALL {
        let cli = parse(vec![
            "bacnet",
            "--sc",
            "--sc-hub-name-check",
            check.as_str(),
            "discover",
        ]);
        assert_eq!(args(&cli.unwrap()).sc_hub_name_check, *check);
    }
    let cli = parse(vec![
        "bacnet",
        "--sc",
        "--sc-hub-name-check",
        "off",
        "--sc-hub-key-pin",
        PIN,
        "--sc-hub-key-pin",
        OTHER,
        "discover",
    ])
    .unwrap();
    let pins = args(&cli).sc_hub_key_pins;
    let expected: Vec<ScKeyPin> = [PIN, OTHER].iter().map(|p| p.parse().unwrap()).collect();
    assert_eq!(pins.as_slice(), expected);
}

#[test]
fn bad_values_and_a_bad_set_are_refused_at_parse_time() {
    for (flag, value, why) in [
        (
            "--sc-hub-name-check",
            "Off",
            "'Off' is not a hub name check: use required or off",
        ),
        (
            "--sc-hub-name-check",
            "none",
            "'none' is not a hub name check",
        ),
        (
            "--sc-hub-key-pin",
            "sha256:00",
            "a BACnet/SC key pin is spki-sha256: followed by 64 hex digits",
        ),
        (
            "--sc-hub-key-pin",
            "spki-sha256:abab",
            "a BACnet/SC key pin is spki-sha256: followed by 64 hex digits",
        ),
    ] {
        let error = parse(vec!["bacnet", "--sc", flag, value, "discover"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation, "{value}");
        assert!(error.to_string().contains(why), "{value}: {error}");
    }

    let error = parse(vec![
        "bacnet",
        "--sc",
        "--sc-hub-key-pin",
        PIN,
        "--sc-hub-key-pin",
        OTHER,
        "--sc-hub-key-pin",
        PIN,
        "discover",
    ])
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ValueValidation);
    assert!(
        error.to_string().contains(&format!(
            "--sc-hub-key-pin: the BACnet/SC hub key pin {PIN} is given twice"
        )),
        "{error}"
    );

    let nine: Vec<&'static str> = (0..9)
        .map(|i| &*Box::leak(format!("spki-sha256:{i:064x}").into_boxed_str()))
        .collect();
    let mut line = vec!["bacnet", "--sc"];
    for pin in &nine[..8] {
        line.extend(["--sc-hub-key-pin", pin]);
    }
    assert!(parse([line.clone(), vec!["discover"]].concat()).is_ok());
    line.extend(["--sc-hub-key-pin", nine[8], "discover"]);
    let error = parse(line).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ValueValidation);
    assert!(
        error.to_string().contains("at most 8 hub key pins"),
        "{error}"
    );
}
