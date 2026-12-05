//! `--sc-authentication` (#2872): the two names it takes, the transport
//! argument it reaches, the pairing with `--sc-key-exchange`, and where it
//! is refused because it would do nothing.

use super::*;
use bacnet_transport::sc::{ScAuthenticationPolicy as Policy, ScKeyExchangePolicy};
use clap::error::ErrorKind;

/// The checks `main` makes on a command line, in its order.
fn check(args: &[&'static str]) -> Result<(), clap::Error> {
    let args = args.to_vec();
    crate::parse_on_large_stack(move || {
        use clap::CommandFactory;
        let matches = Cli::command().try_get_matches_from(args)?;
        crate::sc_check::validate(&matches)?;
        capture_sources(&matches).map(drop)
    })
}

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

fn transport(cli: &Cli) -> crate::transport::TransportArgs {
    crate::transport::TransportArgs::from_cli(
        cli,
        std::net::Ipv4Addr::UNSPECIFIED,
        std::net::Ipv4Addr::BROADCAST,
    )
    .unwrap()
}

/// Both names parse and reach the transport arguments; the default is
/// `any-supported`; any other name lists the two.
#[test]
fn the_flag_takes_the_transports_names_and_reaches_the_transport() {
    let plain = parse(vec!["bacnet", "--sc", "discover"]).unwrap();
    assert_eq!(transport(&plain).sc_authentication, Policy::AnySupported);

    let cli = parse(vec![
        "bacnet",
        "--sc",
        "--sc-authentication",
        "any-supported",
        "discover",
    ])
    .unwrap();
    assert_eq!(transport(&cli).sc_authentication, Policy::AnySupported);

    let cli = parse(vec![
        "bacnet",
        "--sc",
        "--sc-key-exchange",
        "hybrid-required",
        "--sc-authentication",
        "ml-dsa-required",
        "discover",
    ])
    .unwrap();
    let args = transport(&cli);
    assert_eq!(args.sc_authentication, Policy::MlDsaRequired);
    assert_eq!(args.sc_key_exchange, ScKeyExchangePolicy::HybridRequired);

    for wrong in ["ml-dsa", "ML-DSA-Required", "mldsa-required", ""] {
        let error =
            check(&["bacnet", "--sc", "--sc-authentication", wrong, "discover"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation, "{wrong:?}");
        assert!(
            error
                .to_string()
                .contains("is not an authentication policy: use any-supported, ml-dsa-required"),
            "{error}"
        );
    }
}

/// `ml-dsa-required` without `--sc-key-exchange hybrid-required` is refused
/// before anything is read or dialled, and the refusal names the flag and
/// the value it needs. The default policy pairs with every key exchange.
#[test]
fn ml_dsa_required_needs_hybrid_required() {
    let line = |key_exchange: Option<&'static str>, policy: &'static str| {
        let mut line = vec!["bacnet", "--sc"];
        if let Some(key_exchange) = key_exchange {
            line.extend(["--sc-key-exchange", key_exchange]);
        }
        line.extend(["--sc-authentication", policy, "discover"]);
        line
    };
    for (key_exchange, named) in [
        (None, "prefer-hybrid"),
        (Some("prefer-hybrid"), "prefer-hybrid"),
        (Some("classical-only"), "classical-only"),
    ] {
        let error = check(&line(key_exchange, "ml-dsa-required")).unwrap_err();
        assert_eq!(
            error.kind(),
            ErrorKind::ArgumentConflict,
            "{key_exchange:?}"
        );
        let text = error.to_string();
        assert!(
            text.contains(
                "--sc-authentication ml-dsa-required needs --sc-key-exchange hybrid-required"
            ),
            "{text}"
        );
        assert!(
            text.contains(&format!("the key-exchange policy here is {named}")),
            "{text}"
        );
    }
    assert!(check(&line(Some("hybrid-required"), "ml-dsa-required")).is_ok());
    for key_exchange in [
        None,
        Some("prefer-hybrid"),
        Some("classical-only"),
        Some("hybrid-required"),
    ] {
        assert!(
            check(&line(key_exchange, "any-supported")).is_ok(),
            "{key_exchange:?}"
        );
    }
    // The flag order does not matter.
    assert!(
        check(&[
            "bacnet",
            "--sc",
            "--sc-authentication",
            "ml-dsa-required",
            "--sc-key-exchange",
            "hybrid-required",
            "discover",
        ])
        .is_ok()
    );
}

/// Two cases leave the pairing to a later check of the same rule: a named
/// profile may set the key exchange itself (the resolved profile is
/// checked, tui/profile/sc_tests.rs), and offline `sc-check` makes no
/// connection. `sc-check --connect` dials, so it is checked here.
#[test]
fn the_pairing_is_checked_where_a_connection_is_made() {
    assert!(
        check(&[
            "bacnet",
            "--sc-authentication",
            "ml-dsa-required",
            "tui",
            "--profile",
            "site",
        ])
        .is_ok()
    );
    let files = [
        "--sc-cert",
        "node.pem",
        "--sc-ca",
        "ca.pem",
        "--sc-key",
        "node.key",
    ];
    let offline: Vec<&'static str> = [
        "bacnet",
        "--sc-authentication",
        "ml-dsa-required",
        "sc-check",
    ]
    .into_iter()
    .chain(files)
    .collect();
    assert!(check(&offline).is_ok(), "{offline:?}");

    let dial = [
        "--sc-url",
        "wss://hub.example",
        "--sc-vmac",
        "020000000042",
        "--sc-device-uuid",
        "00000000000000000000000000000042",
    ];
    let connect = |key_exchange: &[&'static str]| -> Vec<&'static str> {
        ["bacnet", "--sc-authentication", "ml-dsa-required"]
            .into_iter()
            .chain(key_exchange.iter().copied())
            .chain(["sc-check", "--connect"])
            .chain(files)
            .chain(dial)
            .collect()
    };
    let error = check(&connect(&[])).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
    assert!(
        error
            .to_string()
            .contains("needs --sc-key-exchange hybrid-required"),
        "{error}"
    );
    assert!(check(&connect(&["--sc-key-exchange", "hybrid-required"])).is_ok());
}

/// Off BACnet/SC, and in every command that makes no BACnet/SC connection
/// from the command line, the flag would do nothing and is refused, the
/// default's value included; `mcp` names the profile key that sets it.
#[test]
fn the_flag_is_refused_where_it_would_do_nothing() {
    for refused in [
        &["bacnet", "--sc-authentication", "any-supported", "discover"][..],
        &[
            "bacnet",
            "--ipv6",
            "--sc-authentication",
            "any-supported",
            "discover",
        ],
        &[
            "bacnet",
            "--sc-authentication",
            "any-supported",
            "tui",
            "--no-profile",
        ],
        &["bacnet", "--sc-authentication", "any-supported"],
        // Refused as off BACnet/SC before the pairing is looked at.
        &[
            "bacnet",
            "--sc-authentication",
            "ml-dsa-required",
            "discover",
        ],
    ] {
        let error = check(refused).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ArgumentConflict, "{refused:?}");
        assert!(
            error
                .to_string()
                .contains("--sc-authentication applies only to BACnet/SC"),
            "{error}"
        );
    }
    for (command, args) in [
        ("mcp", &["mcp", "serve", "--stdio", "--passive"][..]),
        ("mcp", &["mcp", "serve", "--stdio", "--profile", "site"]),
        ("mcp", &["mcp", "connect"]),
        ("mcp", &["mcp", "authorize", "--profile", "site"]),
        ("capture", &["capture", "--read", "frames.pcap"]),
        ("mstp-ports", &["mstp-ports"]),
    ] {
        for sc in [&[][..], &["--sc"]] {
            let line: Vec<&'static str> = ["bacnet"]
                .iter()
                .chain(sc)
                .chain(&["--sc-authentication", "any-supported"])
                .chain(args)
                .copied()
                .collect();
            let error = check(&line).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::ArgumentConflict, "{line:?}");
            let text = error.to_string();
            assert!(
                text.contains(&format!(
                    "--sc-authentication does nothing with `bacnet {command}`"
                )),
                "{line:?}: {text}"
            );
            assert_eq!(
                text.contains(
                    "takes the authentication policy from its profile's `authentication`"
                ),
                command == "mcp",
                "{text}"
            );
        }
    }
    // An MS/TP run has no use for it either.
    let error = check(&[
        "bacnet",
        "--mstp",
        "/dev/ttyUSB0",
        "--mstp-mac",
        "3",
        "--sc-authentication",
        "any-supported",
        "discover",
    ])
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
}
