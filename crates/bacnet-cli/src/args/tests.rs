use super::*;
use bacnet_types::primitives::{Date, Time};
use clap::error::ErrorKind;

// The derived parser's debug-build frames nearly fill a 1 MiB test thread,
// so parse where `main` does: on a thread with a larger stack (#953).
fn parse<const N: usize>(args: [&'static str; N]) -> Result<Cli, clap::Error> {
    crate::parse_on_large_stack(move || {
        use clap::{CommandFactory, FromArgMatches};
        let mut matches = Cli::command().try_get_matches_from(args)?;
        let explicit_args = capture_sources(&matches)?;
        let command_name = matches.subcommand_name().map(str::to_owned);
        let mut cli = Cli::from_arg_matches_mut(&mut matches)?;
        cli.explicit_args = explicit_args;
        cli.command_name = command_name;
        Ok(cli)
    })
}

/// The checks `main` makes, in its order (`sc-check`'s own, then
/// [`capture_sources`]), for a command line of any length, on the same
/// large stack as [`parse`], without building the [`Cli`].
fn parse_vec(args: &[&'static str]) -> Result<(), clap::Error> {
    let args = args.to_vec();
    crate::parse_on_large_stack(move || {
        use clap::CommandFactory;
        let matches = Cli::command().try_get_matches_from(args)?;
        crate::sc_check::validate(&matches)?;
        capture_sources(&matches).map(drop)
    })
}

/// `--foreign-bbmd`, `--ttl` and `--renewal` reach the transport's
/// foreign-device configuration (#938); `--ttl` also serves `register`,
/// given before or after it.
#[test]
fn the_foreign_device_flags_reach_the_transport() {
    let cli = parse([
        "bacnet",
        "--foreign-bbmd",
        "192.0.2.10",
        "--renewal",
        "20",
        "discover",
        "--ttl",
        "60",
    ])
    .unwrap();
    let args =
        crate::transport::TransportArgs::from_cli(&cli, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST)
            .unwrap();
    let foreign = args.foreign_device.unwrap();
    assert_eq!(
        (foreign.bbmd, foreign.ttl),
        ((Ipv4Addr::new(192, 0, 2, 10), 0xBAC0).into(), 60)
    );
    assert_eq!(
        foreign.renewal_interval,
        Some(std::time::Duration::from_secs(20))
    );

    let cli = parse(["bacnet", "register", "192.0.2.10"]).unwrap();
    assert_eq!((cli.ttl, &cli.foreign_bbmd), (300, &None));
    let args =
        crate::transport::TransportArgs::from_cli(&cli, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST)
            .unwrap();
    assert!(args.foreign_device.is_none());
    let cli = parse(["bacnet", "register", "192.0.2.10", "--ttl", "45"]).unwrap();
    assert_eq!(cli.ttl, 45);
}

/// `--foreign-bbmd` takes a host name, with or without a port (#2308); a
/// value in neither form is refused before anything starts.
#[test]
fn the_foreign_bbmd_may_be_a_host_name() {
    let named = |host: &str, port| bacnet_transport::bip::ForeignBbmd::Name {
        host: host.into(),
        port,
    };
    for (value, bbmd) in [
        ("bbmd.example", named("bbmd.example", 0xBAC0)),
        ("bbmd.example:47809", named("bbmd.example", 47809)),
    ] {
        let cli = parse(["bacnet", "--foreign-bbmd", value, "discover"]).unwrap();
        assert_eq!(
            cli.foreign_bbmd,
            Some(crate::foreign::ForeignBbmdArg::Bip(bbmd.clone()))
        );
        let args = crate::transport::TransportArgs::from_cli(
            &cli,
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::BROADCAST,
        )
        .unwrap();
        assert_eq!(args.foreign_device.unwrap().bbmd, bbmd);
    }
    for value in ["bb md", "bbmd:0", "0.0.0.0", "999.1.1.1"] {
        let error = parse(["bacnet", "--foreign-bbmd", value, "discover"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation, "{value}");
    }
}

/// With `--ipv6`, `--foreign-bbmd` takes an IPv6 address or a host name
/// for B/IPv6 (#2365); each transport refuses the other's addresses, and
/// B/IPv6 takes no `--renewal`.
#[test]
fn the_foreign_bbmd_of_a_bip6_session() {
    use bacnet_transport::bip6::Bip6ForeignBbmd;
    // The B/IPv6 registration the flags ask for, or why they're refused.
    macro_rules! bip6 {
        ($($arg:expr),*) => {{
            let cli = parse(["bacnet", $($arg,)* "discover"]).unwrap();
            crate::transport::TransportArgs::from_cli(&cli, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST)
                .map(|args| args.bip6_foreign_device.map(|config| config.bbmd))
        }};
    }
    assert_eq!(
        bip6!("--ipv6", "--foreign-bbmd", "bbmd.example"),
        Ok(Some(Bip6ForeignBbmd::Name {
            host: "bbmd.example".into(),
            port: 0xBAC0
        }))
    );
    assert_eq!(
        bip6!("--ipv6", "--foreign-bbmd", "[2001:db8::10]:47809"),
        Ok(Some("[2001:db8::10]:47809".parse().unwrap()))
    );
    for (refused, why) in [
        (
            bip6!("--foreign-bbmd", "[2001:db8::10]:47809"),
            "add --ipv6",
        ),
        (
            bip6!("--ipv6", "--foreign-bbmd", "192.0.2.1"),
            "IPv4 address",
        ),
        (
            bip6!(
                "--ipv6",
                "--foreign-bbmd",
                "bbmd.example",
                "--renewal",
                "20"
            ),
            "--renewal applies only to B/IP",
        ),
        (bip6!("--ipv6", "--foreign-bbmd", "[fe80::1]"), "link-local"),
    ] {
        let error = refused.unwrap_err();
        assert!(error.contains(why), "{error}");
    }
}

/// `--nat-global-address` (#1943) reaches the TUI's transport arguments
/// and leaves the registration alone; it needs `--foreign-bbmd`, a port
/// and a unicast address.
#[test]
fn the_nat_global_address_is_checked_and_reaches_the_args() {
    let cli = parse([
        "bacnet",
        "--foreign-bbmd",
        "192.0.2.10",
        "--nat-global-address",
        "203.0.113.7:61000",
        "discover",
    ])
    .unwrap();
    let args =
        crate::transport::TransportArgs::from_cli(&cli, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST)
            .unwrap();
    assert_eq!(
        args.nat_global_address,
        Some(SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 7), 61000))
    );
    let foreign = args.foreign_device.unwrap();
    assert_eq!(foreign.bbmd, (Ipv4Addr::new(192, 0, 2, 10), 0xBAC0).into());

    let error = parse([
        "bacnet",
        "--nat-global-address",
        "203.0.113.7:61000",
        "discover",
    ])
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
    assert!(
        error.to_string().contains("requires --foreign-bbmd"),
        "{error}"
    );
    // A named profile may hold the BBMD.
    parse([
        "bacnet",
        "--nat-global-address",
        "203.0.113.7:61000",
        "tui",
        "--profile",
        "site",
    ])
    .unwrap();

    for (value, why) in [
        ("203.0.113.7", "not an IPv4 ip:port"),
        ("[2001:db8::1]:61000", "not an IPv4 ip:port"),
        ("203.0.113.7:0", "needs a nonzero port"),
        ("0.0.0.0:61000", "is not a unicast address"),
        ("224.0.0.1:61000", "is not a unicast address"),
        ("255.255.255.255:61000", "is not a unicast address"),
    ] {
        let error = parse([
            "bacnet",
            "--foreign-bbmd",
            "192.0.2.10",
            "--nat-global-address",
            value,
            "discover",
        ])
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation, "{value}");
        assert!(error.to_string().contains(why), "{value}: {error}");
    }
}

/// The SC reconnect flags (#1831): `--sc-failover-url` brings the
/// default reconnect policy, as `--sc-reconnect` does alone; neither
/// leaves reconnect off; the connect timeout is checked at parse time.
#[test]
fn the_sc_reconnect_flags_reach_the_transport() {
    let args = |cli: &Cli| {
        crate::transport::TransportArgs::from_cli(cli, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST)
    };
    let cli = parse([
        "bacnet",
        "--sc",
        "--sc-url",
        "wss://hub.example",
        "--sc-failover-url",
        "wss://hub2.example",
        "--sc-connect-timeout",
        "2500",
        "discover",
    ])
    .unwrap();
    let sc = args(&cli).unwrap();
    assert_eq!(sc.sc_failover_url.as_deref(), Some("wss://hub2.example"));
    assert_eq!(
        sc.sc_reconnect.map(|p| p.max_retries),
        Some(bacnet_transport::sc::ScReconnectConfig::default().max_retries)
    );
    assert_eq!(sc.sc_connect_timeout_ms, Some(2500));
    let cli = parse(["bacnet", "--sc", "--sc-reconnect", "discover"]).unwrap();
    assert!(args(&cli).unwrap().sc_reconnect.is_some());
    let cli = parse(["bacnet", "--sc", "discover"]).unwrap();
    let plain = args(&cli).unwrap();
    assert!(plain.sc_reconnect.is_none() && plain.sc_connect_timeout_ms.is_none());
    // #2871: the key-exchange policy, by the transport's names; the default
    // prefers a hybrid.
    use bacnet_transport::sc::ScKeyExchangePolicy as Policy;
    assert_eq!(plain.sc_key_exchange, Policy::PreferHybrid);
    for policy in Policy::ALL {
        let cli = parse([
            "bacnet",
            "--sc",
            "--sc-key-exchange",
            policy.as_str(),
            "discover",
        ]);
        assert_eq!(args(&cli.unwrap()).unwrap().sc_key_exchange, *policy);
    }
    // #2889: the peer chain limit, 1 to 16 and 4 by default.
    use bacnet_transport::sc::ScPeerChainLimit as Limit;
    assert_eq!(plain.sc_peer_chain_limit, Limit::DEFAULT);
    for count in ["1", "3", "16"] {
        let cli = parse(["bacnet", "--sc", "--sc-peer-chain-limit", count, "discover"]);
        let limit = args(&cli.unwrap()).unwrap().sc_peer_chain_limit;
        assert_eq!(limit.to_string(), count);
    }
    for (count, why) in [
        ("0", "must be from 1 to 16 certificates, got 0"),
        ("17", "must be from 1 to 16 certificates, got 17"),
        ("four", "'four' is not a number of certificates"),
    ] {
        let error = parse_vec(&["bacnet", "--sc", "--sc-peer-chain-limit", count]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation, "{count}");
        assert!(error.to_string().contains(why), "{count}: {error}");
    }
    let error = parse(["bacnet", "--sc-key-exchange", "hybrid", "discover"]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("use prefer-hybrid, classical-only, hybrid-required"),
        "{error}"
    );
    let same = parse([
        "bacnet",
        "--sc-url",
        "wss://hub.example",
        "--sc-failover-url",
        "WSS://Hub.Example/",
        "discover",
    ])
    .unwrap();
    assert!(args(&same).err().unwrap().contains("differ"), "normalized");
    for bad in ["0", "600001", "soon"] {
        let error = parse(["bacnet", "--sc-connect-timeout", bad, "discover"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation, "{bad}");
    }
}

/// Off BACnet/SC a hardening setting would do nothing, so its flag is
/// refused, the default's value included (#2871, #2889): on B/IP, on
/// B/IPv6, and in a terminal session without a named profile, plain
/// `bacnet` included. The flag is a transport flag, so such a session reads
/// no profile and runs B/IP on the flags alone. A named profile may be an SC
/// one, so it parses, and resolving one that is not refuses the flag
/// (tui/profile/sc_tests.rs).
#[test]
fn the_sc_hardening_flags_are_refused_off_sc() {
    for (flag, value, default) in [
        ("--sc-key-exchange", "hybrid-required", "prefer-hybrid"),
        ("--sc-peer-chain-limit", "3", "4"),
        ("--sc-hub-name-check", "off", "required"),
        (
            "--sc-hub-key-pin",
            super::hub_check_tests::PIN,
            super::hub_check_tests::PIN,
        ),
    ] {
        let line = |before: &[&'static str], setting: &'static str, after: &[&'static str]| {
            let mut line = vec!["bacnet"];
            line.extend_from_slice(before);
            line.extend([flag, setting]);
            line.extend_from_slice(after);
            line
        };
        for refused in [
            line(&[], value, &["discover"]),
            line(&["discover"], default, &[]),
            line(&["--ipv6"], value, &["discover"]),
            line(&[], value, &["tui", "--no-profile"]),
            line(&[], value, &["tui"]),
            line(&[], value, &[]),
        ] {
            let error = parse_vec(&refused).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::ArgumentConflict, "{refused:?}");
            let what = format!("{flag} applies only to BACnet/SC");
            assert!(error.to_string().contains(&what), "{error}");
        }
        for accepted in [
            line(&[], value, &["tui", "--profile", "site"]),
            line(&["--sc"], value, &["tui", "--no-profile"]),
            line(&["--sc"], value, &["tui"]),
            line(&["--sc"], value, &[]),
        ] {
            assert!(parse_vec(&accepted).is_ok(), "{accepted:?}");
        }
    }
}

/// `find` takes the name as a word or with `--name`, never both and
/// never neither, each a usage error (#1872).
#[test]
fn find_takes_its_name_as_a_word_or_a_flag() {
    let name = |cli: Cli| match cli.command {
        Some(Command::Find {
            name, name_flag, ..
        }) => name.or(name_flag),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        name(parse(["bacnet", "find", "AHU-1"]).unwrap()).as_deref(),
        Some("AHU-1")
    );
    assert_eq!(
        name(parse(["bacnet", "find", "--name", "AHU-1"]).unwrap()).as_deref(),
        Some("AHU-1")
    );
    assert_eq!(
        name(parse(["bacnet", "whohas", "Zone Temp", "--wait", "5"]).unwrap()).as_deref(),
        Some("Zone Temp")
    );
    let both = parse(["bacnet", "find", "AHU-1", "--name", "AHU-2"]).unwrap_err();
    assert_eq!(both.kind(), ErrorKind::ArgumentConflict);
    assert_eq!(both.exit_code(), 2);
    let neither = parse(["bacnet", "find"]).unwrap_err();
    assert_eq!(neither.kind(), ErrorKind::MissingRequiredArgument);
    assert_eq!(neither.exit_code(), 2);
}

/// The guard classifies by canonical name, so an alias resolves to it;
/// the guard flags go on either side of the subcommand (#972).
#[test]
fn aliases_give_the_canonical_name_and_guard_flags_are_global() {
    let cli = parse(["bacnet", "wp", "10.0.0.1", "av:1", "pv", "1"]).unwrap();
    assert_eq!(cli.command_name.as_deref(), Some("write"));
    assert_eq!(cli.policy(), crate::core::guard::Policy::default());
    let cli = parse([
        "bacnet",
        "--allow-write",
        "dcc",
        "10.0.0.1",
        "enable",
        "--yes",
    ])
    .unwrap();
    assert_eq!(cli.command_name.as_deref(), Some("control"));
    assert!(cli.allow_write && cli.yes);
    assert_eq!(parse(["bacnet"]).unwrap().command_name, None);
}

#[test]
fn tui_takes_fps_and_log_file_and_global_flags() {
    let cli = parse([
        "bacnet",
        "tui",
        "--fps",
        "5",
        "--log-file",
        "tui.log",
        "-i",
        "10.0.0.5",
    ])
    .unwrap();
    assert_eq!(cli.interface, Some(Ipv4Addr::new(10, 0, 0, 5)));
    let Some(Command::Tui { fps, log_file, .. }) = cli.command else {
        panic!("expected Tui");
    };
    assert_eq!(fps, 5);
    assert_eq!(log_file, Some(PathBuf::from("tui.log")));

    let Some(Command::Tui { fps, log_file, .. }) = parse(["bacnet", "tui"]).unwrap().command else {
        panic!("expected Tui");
    };
    assert_eq!((fps, log_file), (20, None));
    for bad in ["0", "61"] {
        let error = parse(["bacnet", "tui", "--fps", bad]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation);
    }
}

#[test]
fn ack_alarm_and_alias_require_both_timestamp_flags() {
    for command in ["ack-alarm", "ack"] {
        let missing_both =
            parse(["bacnet", command, "127.0.0.1", "ai:1", "--state", "1"]).unwrap_err();
        assert_eq!(missing_both.kind(), ErrorKind::MissingRequiredArgument);

        let missing_ack_time = parse([
            "bacnet",
            command,
            "127.0.0.1",
            "ai:1",
            "--state",
            "1",
            "--timestamp",
            "sequence:9",
        ])
        .unwrap_err();
        assert_eq!(missing_ack_time.kind(), ErrorKind::MissingRequiredArgument);
    }
}

#[test]
fn ack_alarm_clap_uses_lossless_shared_timestamp_parser() {
    let cli = parse([
        "bacnet",
        "ack",
        "127.0.0.1",
        "ai:1",
        "--state",
        "3",
        "--source",
        "operator",
        "--timestamp",
        "time:1,2,3,4",
        "--ack-time",
        "datetime:2026,9,2,3;5,6,7,8",
    ])
    .unwrap();
    let Some(Command::AckAlarm {
        state,
        source,
        timestamp,
        ack_time,
        ..
    }) = cli.command
    else {
        panic!("expected AckAlarm");
    };
    assert_eq!(state, 3);
    assert_eq!(source, "operator");
    assert_eq!(
        timestamp,
        BACnetTimeStamp::Time(Time {
            hour: 1,
            minute: 2,
            second: 3,
            hundredths: 4,
        })
    );
    assert_eq!(
        ack_time,
        BACnetTimeStamp::DateTime {
            date: Date {
                year: 126,
                month: 9,
                day: 2,
                day_of_week: 3,
            },
            time: Time {
                hour: 5,
                minute: 6,
                second: 7,
                hundredths: 8,
            },
        }
    );
}

#[test]
fn ack_alarm_clap_reports_shared_parser_error_before_execution() {
    let error = parse([
        "bacnet",
        "ack-alarm",
        "127.0.0.1",
        "ai:1",
        "--state",
        "1",
        "--timestamp",
        "time:24,0,0,0",
        "--ack-time",
        "sequence:1",
    ])
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ValueValidation);
    assert!(
        error
            .to_string()
            .contains("BACnetTimeStamp hour must be 0..=23 or 255 (unspecified), got 24")
    );
}

/// `control`/`dcc` and `reinit` refuse a `--password` over 20 characters
/// at parse time, before anything is resolved or sent, without echoing
/// it (#2085). Twenty multi-octet characters pass.
#[test]
fn device_passwords_over_the_limit_are_refused_at_parse_time() {
    const TWENTY: &str = "éééééééééééééééééééé";
    const TWENTY_ONE: &str = "ééééééééééééééééééééé";
    assert_eq!(TWENTY.chars().count(), 20);
    assert_eq!(TWENTY_ONE.chars().count(), 21);
    for head in [
        ["bacnet", "control", "10.0.0.1", "enable"],
        ["bacnet", "dcc", "10.0.0.1", "enable"],
        ["bacnet", "reinit", "10.0.0.1", "warmstart"],
    ] {
        let [a, b, c, d] = head;
        let cli = parse([a, b, c, d, "--password", TWENTY]).unwrap();
        let Some(Command::Control { mut password, .. } | Command::Reinit { mut password, .. }) =
            cli.command
        else {
            panic!("unexpected command for {head:?}");
        };
        password
            .resolve(&mut password::ProcessPasswords::new())
            .unwrap();
        assert_eq!(password.value(), Some(TWENTY));

        let error = parse([a, b, c, d, "--password", TWENTY_ONE]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation, "{head:?}");
        let text = error.to_string();
        assert!(text.contains("20-character limit"), "{text}");
        assert!(!text.contains("éé"), "the password leaked: {text}");

        // An empty one is refused too: leave it out instead (#2094).
        let error = parse([a, b, c, d, "--password", ""]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation, "{head:?}");
        assert!(error.to_string().contains("is empty"), "{error}");
    }
}

/// #2871, #2889: `--sc-key-exchange` and `--sc-peer-chain-limit` are
/// refused by every command that makes no BACnet/SC connection from the
/// command line, `--sc` or not, so neither is accepted and then dropped.
/// Each `mcp` action: `serve --passive` builds no client, `serve --profile`
/// takes the transport from the profile only, `serve` alone needs a
/// profile, and `connect` and `authorize` build no link; the refusal names
/// the profile key that sets it there. `capture` and `mstp-ports` open no
/// BACnet link, and `sc-check` without `--connect`, which is offline,
/// refuses each with its other transport options (`sc-check --connect`
/// takes both: tests/sc_check_connect.rs).
#[test]
fn the_sc_hardening_flags_are_refused_where_no_sc_link_is_made() {
    for [flag, value, key] in [
        ["--sc-key-exchange", "hybrid-required", "key_exchange"],
        ["--sc-peer-chain-limit", "3", "peer_chain_limit"],
        ["--sc-hub-name-check", "off", "hub_name_check"],
        [
            "--sc-hub-key-pin",
            super::hub_check_tests::PIN,
            "hub_key_pins",
        ],
    ] {
        for (command, args) in [
            ("mcp", &["mcp", "serve", "--stdio", "--passive"][..]),
            ("mcp", &["mcp", "serve", "--stdio", "--profile", "site"]),
            ("mcp", &["mcp", "serve", "--stdio"]),
            ("mcp", &["mcp", "connect"]),
            ("mcp", &["mcp", "connect", "--profile", "site"]),
            ("mcp", &["mcp", "authorize", "--profile", "site"]),
            ("capture", &["capture", "--read", "frames.pcap"]),
            ("mstp-ports", &["mstp-ports"]),
        ] {
            for sc in [&[][..], &["--sc"]] {
                let line: Vec<&'static str> = ["bacnet"]
                    .iter()
                    .chain(sc)
                    .chain(&[flag, value])
                    .chain(args)
                    .copied()
                    .collect();
                let error = parse_vec(&line).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::ArgumentConflict, "{line:?}");
                let text = error.to_string();
                let what = format!("{flag} does nothing with `bacnet {command}`");
                assert!(text.contains(&what), "{line:?}: {text}");
                assert_eq!(
                    text.contains(&format!("from its profile's `{key}`")),
                    command == "mcp",
                    "{text}"
                );
            }
            // Without the flag each line parses.
            let line: Vec<&'static str> = ["bacnet"].iter().chain(args).copied().collect();
            assert!(parse_vec(&line).is_ok(), "{line:?}");
        }
        let error =
            parse_vec(&["bacnet", flag, value, "sc-check", "--sc-cert", "node.pem"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
        let offline =
            format!("{flag} is a transport option and cannot be used with offline sc-check");
        assert!(error.to_string().contains(&offline), "{error}");
    }
    assert!(parse_vec(&["bacnet", "sc-check", "--sc-cert", "node.pem"]).is_ok());
}
