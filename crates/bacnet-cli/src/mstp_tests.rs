//! The MS/TP flags and their checks, the join dialog's port list and
//! `mstp-ports`' output (#969).

use super::*;

/// Parse a command line on a large stack, as `main` does (#953).
fn parse<const N: usize>(args: [&'static str; N]) -> Result<crate::args::Cli, clap::Error> {
    crate::parse_on_large_stack(move || {
        use clap::{CommandFactory, FromArgMatches};
        let mut matches = crate::args::Cli::command().try_get_matches_from(args)?;
        crate::args::capture_sources(&matches)?;
        crate::args::Cli::from_arg_matches_mut(&mut matches)
    })
}

/// [`parse`] for a command line built at run time.
fn parse_vec(args: Vec<&'static str>) -> Result<crate::args::Cli, clap::Error> {
    crate::parse_on_large_stack(move || {
        use clap::{CommandFactory, FromArgMatches};
        let mut matches = crate::args::Cli::command().try_get_matches_from(args)?;
        crate::args::capture_sources(&matches)?;
        crate::args::Cli::from_arg_matches_mut(&mut matches)
    })
}

#[test]
fn each_flag_names_its_allowed_values() {
    for rate in BAUD_RATES {
        assert_eq!(parse_baud(&rate.to_string()), Ok(rate));
    }
    for bad in ["0", "12345", "4800", "230400", "fast"] {
        let error = parse_baud(bad).unwrap_err();
        assert!(error.contains("9600, 19200, 38400, 57600, 76800 or 115200"));
    }
    assert_eq!(parse_master_mac("0"), Ok(0));
    assert_eq!(parse_master_mac("127"), Ok(127));
    for bad in ["128", "254", "-1", "x"] {
        assert!(
            parse_master_mac(bad).unwrap_err().contains("0 to 127"),
            "{bad}"
        );
    }
    assert_eq!(parse_max_master("127"), Ok(127));
    assert!(parse_max_master("128").unwrap_err().contains("0 to 127"));
    assert_eq!(parse_max_info_frames("1"), Ok(1));
    assert_eq!(parse_max_info_frames("255"), Ok(255));
    for bad in ["0", "256"] {
        assert!(parse_max_info_frames(bad).unwrap_err().contains("1 to 255"));
    }
}

/// `tui --mstp-monitor PORT` takes the baud rate and Max_Info_Frames from
/// either side of the subcommand, and refuses `--mstp`, the flags the join
/// wizard proposes, other transports' flags and a profile (#970).
#[test]
fn the_monitor_flag_takes_baud_and_refuses_what_it_proposes() {
    let cli = parse([
        "bacnet",
        "--mstp-baud",
        "19200",
        "tui",
        "--mstp-monitor",
        "/dev/ttyUSB1",
        "--mstp-max-info-frames",
        "3",
    ])
    .unwrap();
    let Some(crate::args::Command::Tui { mstp_monitor, .. }) = &cli.command else {
        panic!("expected tui");
    };
    assert_eq!(mstp_monitor.as_deref(), Some("/dev/ttyUSB1"));
    assert_eq!((cli.mstp_baud, cli.mstp_max_info_frames), (19_200, 3));
    for (args, diagnostic) in [
        (
            vec![
                "bacnet",
                "--mstp",
                "/dev/x",
                "tui",
                "--mstp-monitor",
                "/dev/y",
            ],
            "--mstp cannot be used with --mstp-monitor",
        ),
        (
            vec![
                "bacnet",
                "tui",
                "--mstp-monitor",
                "/dev/y",
                "--mstp-mac",
                "3",
            ],
            "--mstp-mac cannot be used with --mstp-monitor: the join wizard (J) proposes it",
        ),
        (
            vec![
                "bacnet",
                "--mstp-max-master",
                "9",
                "tui",
                "--mstp-monitor",
                "/dev/y",
            ],
            "--mstp-max-master cannot be used with --mstp-monitor",
        ),
        (
            vec!["bacnet", "tui", "--mstp-monitor", "/dev/y", "--sc"],
            "--sc cannot be used with --mstp-monitor: it belongs to another transport",
        ),
        (
            vec!["bacnet", "tui", "--mstp-monitor", " "],
            "--mstp-monitor needs a serial port name",
        ),
        (
            vec![
                "bacnet",
                "tui",
                "--mstp-monitor",
                "/dev/y",
                "--profile",
                "lab",
            ],
            "cannot be used with",
        ),
        (
            vec!["bacnet", "discover", "--mstp-baud", "9600"],
            "--mstp-baud requires --mstp PORT (or tui --mstp-monitor PORT)",
        ),
    ] {
        let error = parse_vec(args.clone()).unwrap_err().to_string();
        assert!(error.contains(diagnostic), "{args:?}: {error}");
    }
}

#[test]
fn the_flags_reach_the_transport_settings() {
    let cli = parse([
        "bacnet",
        "--mstp",
        "/dev/ttyUSB0",
        "--mstp-mac",
        "3",
        "discover",
        "--mstp-baud",
        "76800",
        "--mstp-max-master",
        "10",
        "--mstp-max-info-frames",
        "4",
    ])
    .unwrap();
    let args = crate::transport::TransportArgs::from_cli(
        &cli,
        std::net::Ipv4Addr::UNSPECIFIED,
        std::net::Ipv4Addr::BROADCAST,
    )
    .unwrap();
    let mstp = args.mstp.unwrap();
    assert_eq!(
        mstp,
        MstpArgs {
            port: "/dev/ttyUSB0".into(),
            baud: 76_800,
            mac: 3,
            max_master: 10,
            max_info_frames: 4,
        }
    );
    // The defaults, with only the port and MAC given.
    let cli = parse(["bacnet", "--mstp", "COM3", "--mstp-mac", "0", "discover"]).unwrap();
    assert_eq!(
        (cli.mstp_baud, cli.mstp_max_master, cli.mstp_max_info_frames),
        (38_400, 127, 1)
    );
}

/// Two-flag checks fail at parse time, as usage errors.
#[test]
fn the_cross_flag_checks_are_usage_errors() {
    use clap::error::ErrorKind;
    let error = parse(["bacnet", "--mstp", "/dev/x", "discover"]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
    assert!(
        error.to_string().contains("--mstp-mac (0 to 127)"),
        "{error}"
    );
    let error = parse([
        "bacnet",
        "--mstp",
        "/dev/x",
        "--mstp-mac",
        "9",
        "--mstp-max-master",
        "5",
        "discover",
    ])
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ValueValidation);
    assert!(
        error.to_string().contains("above --mstp-max-master 5"),
        "{error}"
    );
    let error = parse(["bacnet", "--mstp-mac", "9", "discover"]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
    // Another transport's flag, before or after the subcommand, on the
    // same side as --mstp or the other one: refused, never dropped.
    let mstp = ["--mstp", "/dev/x", "--mstp-mac", "1"];
    for other in [
        &["--sc"][..],
        &["--ipv6"],
        &["--foreign-bbmd", "192.0.2.10"],
        &["-i", "10.0.0.5"],
        &["--sc-url", "wss://hub:443"],
        &["--ttl", "60"],
        &["--nat-global-address", "203.0.113.7:61000"],
        &["-p", "47809"],
        &["--device-instance", "5"],
    ] {
        let shapes = [
            [&["bacnet"][..], &mstp, other, &["discover"]].concat(),
            [&["bacnet"][..], other, &["discover"], &mstp].concat(),
            [&["bacnet"][..], &mstp, &["discover"], other].concat(),
            [&["bacnet"][..], &["discover"], other, &mstp].concat(),
        ];
        for line in shapes {
            let error = parse_vec(line.clone()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::ArgumentConflict, "{line:?}");
            assert!(
                error.to_string().contains("cannot be used with --mstp"),
                "{error}"
            );
        }
    }
    for empty in ["", " "] {
        let error = parse_vec(vec![
            "bacnet",
            "--mstp",
            empty,
            "--mstp-mac",
            "1",
            "discover",
        ])
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation);
        assert!(
            error.to_string().contains("needs a serial port name"),
            "{error}"
        );
    }
    assert!(parse(["bacnet", "discover"]).unwrap().mstp.is_none());
    // The other transports' flags are still fine without --mstp.
    assert!(parse_vec(vec!["bacnet", "--sc", "discover", "--ttl", "60"]).is_ok());
}

/// A profile's settings get the flags' checks, naming its keys.
#[test]
fn settings_from_elsewhere_are_checked_too() {
    let good = MstpArgs {
        port: "/dev/ttyUSB0".into(),
        baud: 38_400,
        mac: 3,
        max_master: 127,
        max_info_frames: 1,
    };
    assert_eq!(good.validate(), Ok(()));
    for (bad, expected) in [
        (
            MstpArgs {
                port: " ".into(),
                ..good.clone()
            },
            "serial port is required",
        ),
        (
            MstpArgs {
                baud: 1200,
                ..good.clone()
            },
            "baud must be one of",
        ),
        (
            MstpArgs {
                mac: 128,
                max_master: 127,
                ..good.clone()
            },
            "mac a master station's MAC must be 0 to 127",
        ),
        (
            MstpArgs {
                mac: 9,
                max_master: 5,
                ..good.clone()
            },
            "mac 9 is above max_master 5",
        ),
        (
            MstpArgs {
                max_info_frames: 0,
                ..good.clone()
            },
            "max_info_frames must be 1 to 255",
        ),
    ] {
        let error = bad.validate().unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}

/// The join dialog's list: a kernel name and a by-id link to the same
/// device count once, as the first one listed, over a fake
/// `/dev/serial/by-id` and `/dev`.
#[cfg(all(unix, feature = "tui"))]
#[test]
fn the_join_dialog_offers_each_device_once() {
    let root = tempfile::tempdir().unwrap();
    let dev = root.path().join("dev");
    let by_id = dev.join("serial/by-id");
    std::fs::create_dir_all(&by_id).unwrap();
    std::fs::write(dev.join("ttyUSB0"), b"").unwrap();
    std::fs::write(dev.join("ttyACM0"), b"").unwrap();
    std::os::unix::fs::symlink("../../ttyUSB0", by_id.join("usb-FTDI-A10K-if00-port0")).unwrap();
    std::os::unix::fs::symlink("../../ttyACM0", by_id.join("usb-Arduino-if00")).unwrap();
    // The kernel's name, as the system lists it (canonical, like `/dev`).
    let usb0 = std::fs::canonicalize(dev.join("ttyUSB0")).unwrap();
    let text = |path: &std::path::Path| path.to_string_lossy().into_owned();

    // The configured kernel name first, and the listed link to it dropped
    // as the same port.
    let configured = text(&usb0);
    let ports = vec![
        configured.clone(),
        text(&by_id.join("usb-FTDI-A10K-if00-port0")),
        text(&by_id.join("usb-Arduino-if00")),
        "/dev/ttyNOWHERE9".into(),
        "/dev/ttyNOWHERE9".into(),
    ];
    assert_eq!(
        dedup_resolved(ports, resolve),
        [
            configured,
            text(&by_id.join("usb-Arduino-if00")),
            "/dev/ttyNOWHERE9".into(),
        ]
    );
}

#[test]
fn mstp_ports_prints_an_array_or_a_line_each_and_fails_on_stderr_only() {
    let run = |listed: Result<Vec<String>, String>, format| {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let status = ports_cmd(listed, format, &mut out, &mut err);
        (
            status,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    };
    let (status, out, _) = run(Ok(vec![]), OutputFormat::Json);
    assert_eq!((status, out.as_str()), (0, "[]\n"));
    let ports = vec!["/dev/cu.a".to_string(), "COM3".to_string()];
    let (status, out, _) = run(Ok(ports.clone()), OutputFormat::Json);
    assert_eq!(status, 0);
    assert_eq!(serde_json::from_str::<Vec<String>>(&out).unwrap(), ports);
    let (_, out, _) = run(Ok(ports), OutputFormat::Table);
    assert_eq!(out, "/dev/cu.a\nCOM3\n");
    let (_, out, _) = run(Ok(vec![]), OutputFormat::Table);
    assert_eq!(out, "No serial ports found.\n");
    let (status, out, err) = run(Err("no listing".into()), OutputFormat::Json);
    assert_eq!((status, out.as_str()), (1, ""));
    assert_eq!(err, "Error: no listing\n");
}
