//! MS/TP in the CLI (#969): the `--mstp` flags and their checks, the client
//! that joins the trunk as a master station, and `mstp-ports`.
//!
//! The flags are always there, so a build without the `serial` feature can
//! say how to get it. Joining a trunk is a deliberate act: `--mstp` is the
//! intent, and `--mstp-mac` has no default, since two masters with one MAC
//! break the token ring for every station on it.

use std::io::Write;

use bacnet_ops::format::json;

use crate::output::OutputFormat;

// Joining a trunk, which the one-shot commands (`serial`) and the terminal
// UI do.
#[cfg(any(feature = "serial", feature = "tui"))]
mod join;
#[cfg(any(feature = "serial", feature = "tui"))]
pub(crate) use join::build_client_on;

// Opening the system's serial ports, joining over `--mstp` and listing the
// ports.
#[cfg(feature = "serial")]
pub(crate) mod serial;
#[cfg(feature = "serial")]
pub(crate) use serial::{list_ports, run};

/// The baud rates an MS/TP port may run at (Clause 9.2.3).
pub(crate) const BAUD_RATES: [u32; 6] = bacnet_transport::mstp::STANDARD_BAUD_RATES;

/// `--mstp-baud`'s default: the host tools' rate, the Python bindings' and
/// `bacnet_ops::Client::mstp`'s too.
pub(crate) const DEFAULT_BAUD: u32 = bacnet_transport::mstp::HOST_BAUD_RATE;

/// The highest MAC a master station may have, and Max_Master's limit.
pub(crate) const MAX_MASTER_MAC: u8 = 127;

/// `--mstp-baud`: one of [`BAUD_RATES`].
pub(crate) fn parse_baud(text: &str) -> Result<u32, String> {
    text.parse::<u32>()
        .ok()
        .filter(|rate| BAUD_RATES.contains(rate))
        .ok_or_else(|| {
            "must be one of 9600, 19200, 38400, 57600, 76800 or 115200 (Clause 9.2.3)".into()
        })
}

/// `--mstp-mac`: a master station's MAC, 0 to 127.
pub(crate) fn parse_master_mac(text: &str) -> Result<u8, String> {
    parse_up_to_127(text, "a master station's MAC")
}

/// `--mstp-max-master`: Max_Master, 0 to 127.
pub(crate) fn parse_max_master(text: &str) -> Result<u8, String> {
    parse_up_to_127(text, "Max_Master")
}

fn parse_up_to_127(text: &str, what: &str) -> Result<u8, String> {
    text.parse::<u8>()
        .ok()
        .filter(|value| *value <= MAX_MASTER_MAC)
        .ok_or_else(|| format!("{what} must be 0 to 127"))
}

/// `--mstp-max-info-frames`: frames per token use, 1 to 255.
pub(crate) fn parse_max_info_frames(text: &str) -> Result<u8, String> {
    text.parse::<u8>()
        .ok()
        .filter(|value| *value >= 1)
        .ok_or_else(|| "must be 1 to 255".into())
}

/// The global flags of the other transports, which MS/TP has no use for:
/// B/IP's interface, port, broadcast and foreign-device settings, B/IPv6's
/// and BACnet/SC's.
const OTHER_TRANSPORT_FLAGS: [&str; 28] = [
    "interface",
    "port",
    "broadcast",
    "foreign_bbmd",
    "bip_multicast",
    "bip_multicast_ttl",
    "bip_multicast_port",
    "ttl",
    "renewal",
    "nat_global_address",
    "ipv6",
    "ipv6_interface",
    "device_instance",
    "sc",
    "sc_url",
    "sc_failover_url",
    "sc_reconnect",
    "sc_connect_timeout",
    "sc_key_exchange",
    "sc_authentication",
    "sc_peer_chain_limit",
    "sc_hub_name_check",
    "sc_hub_key_pin",
    "sc_ca",
    "sc_cert",
    "sc_key",
    "sc_vmac",
    "sc_device_uuid",
];

/// Why `--mstp` needs `--mstp-mac`.
const NEEDS_MAC: &str =
    "--mstp needs --mstp-mac (0 to 127): a station address no other device on the trunk uses";

/// Why a MAC above Max_Master is refused.
const ABOVE_MAX_MASTER: &str = "no station would ever pass this one the token";

/// The flag checks that take two flags, at parse time, so they fail as a
/// usage error (exit status 2, nothing on stdout), on whichever side of the
/// subcommand each flag is: `--mstp` needs a port name, `--mstp-mac`, and no
/// other transport's flags; the MAC may not be above `--mstp-max-master`;
/// and the other MS/TP flags need `--mstp`.
pub(crate) fn check_matches(matches: &clap::ArgMatches) -> Result<(), clap::Error> {
    use clap::error::ErrorKind;
    let given = |id: &str| matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine);
    let monitor = matches
        .subcommand_matches("tui")
        .and_then(|tui| tui.get_one::<String>("mstp_monitor"));
    if let Some(port) = monitor {
        return check_monitor(port, given);
    }
    if matches.get_one::<String>("mstp").is_none() {
        // The terminal UI can join a trunk from a profile or the monitor,
        // and a one-shot write from its profile (#2979), where the thread
        // flags apply too.
        let tui = matches!(matches.subcommand_name(), None | Some("tui"))
            || ["write", "writem"].into_iter().any(|name| {
                (matches.subcommand_matches(name))
                    .is_some_and(|write| write.get_one::<String>("profile").is_some())
            });
        // Clap's `requires` misses a global flag given after the subcommand.
        let given = [
            "mstp_baud",
            "mstp_mac",
            "mstp_max_master",
            "mstp_max_info_frames",
        ]
        .into_iter()
        .chain(crate::mstp_thread::FLAGS.into_iter().filter(|_| !tui))
        .find(|id| given(id));
        return match given {
            Some(id) => Err(clap::Error::raw(
                ErrorKind::MissingRequiredArgument,
                format!(
                    "--{} requires --mstp PORT{}\n",
                    id.replace('_', "-"),
                    if MONITOR_FLAGS.contains(&id) || crate::mstp_thread::FLAGS.contains(&id) {
                        " (or tui --mstp-monitor PORT)"
                    } else {
                        ""
                    }
                ),
            )),
            None => Ok(()),
        };
    }
    // Clap's `conflicts_with` misses these too when they sit on the other
    // side of the subcommand, and MS/TP would ignore them without a word.
    if let Some(id) = OTHER_TRANSPORT_FLAGS.iter().find(|id| given(id)) {
        return Err(clap::Error::raw(
            ErrorKind::ArgumentConflict,
            format!(
                "--{} cannot be used with --mstp: it belongs to another transport\n",
                id.replace('_', "-")
            ),
        ));
    }
    if matches
        .get_one::<String>("mstp")
        .is_some_and(|port| port.trim().is_empty())
    {
        return Err(clap::Error::raw(
            ErrorKind::ValueValidation,
            "--mstp needs a serial port name (see `bacnet mstp-ports`)\n",
        ));
    }
    let Some(&mac) = matches.get_one::<u8>("mstp_mac") else {
        return Err(clap::Error::raw(
            ErrorKind::MissingRequiredArgument,
            format!("{NEEDS_MAC}\n"),
        ));
    };
    let max_master = matches
        .get_one::<u8>("mstp_max_master")
        .copied()
        .unwrap_or(MAX_MASTER_MAC);
    if mac > max_master {
        return Err(clap::Error::raw(
            ErrorKind::ValueValidation,
            format!(
                "--mstp-mac {mac} is above --mstp-max-master {max_master}: {ABOVE_MAX_MASTER}\n"
            ),
        ));
    }
    Ok(())
}

/// The MS/TP flags the monitor (`tui --mstp-monitor`) takes: the line's
/// baud rate, and the Max_Info_Frames to join with.
const MONITOR_FLAGS: [&str; 2] = ["mstp_baud", "mstp_max_info_frames"];

/// `tui --mstp-monitor PORT`'s checks, on either side of the subcommand: a
/// port name, and no flag of another transport, of `--mstp`, or for the
/// station address and Max_Master, which the join wizard proposes.
fn check_monitor(port: &str, given: impl Fn(&str) -> bool) -> Result<(), clap::Error> {
    use clap::error::ErrorKind;
    if port.trim().is_empty() {
        return Err(clap::Error::raw(
            ErrorKind::ValueValidation,
            "--mstp-monitor needs a serial port name (see `bacnet mstp-ports`)\n",
        ));
    }
    let conflict = |text: String| Err(clap::Error::raw(ErrorKind::ArgumentConflict, text));
    if given("mstp") {
        return conflict(
            "--mstp cannot be used with --mstp-monitor: monitor first, then join from \
             the MS/TP screen (J)\n"
                .into(),
        );
    }
    if let Some(id) = ["mstp_mac", "mstp_max_master"]
        .into_iter()
        .find(|id| given(id))
    {
        return conflict(format!(
            "--{} cannot be used with --mstp-monitor: the join wizard (J) proposes it\n",
            id.replace('_', "-")
        ));
    }
    if let Some(id) = OTHER_TRANSPORT_FLAGS.iter().find(|id| given(id)) {
        return conflict(format!(
            "--{} cannot be used with --mstp-monitor: it belongs to another transport\n",
            id.replace('_', "-")
        ));
    }
    Ok(())
}

/// The MS/TP settings of one run: from the flags, or from a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MstpArgs {
    /// The serial port's name, as `mstp-ports` lists it.
    pub(crate) port: String,
    /// One of [`BAUD_RATES`].
    pub(crate) baud: u32,
    /// This station's MAC, 0 to 127.
    pub(crate) mac: u8,
    /// Max_Master, at least `mac`.
    pub(crate) max_master: u8,
    /// Max_Info_Frames, 1 to 255.
    pub(crate) max_info_frames: u8,
}

impl MstpArgs {
    /// The flags' settings, `None` without `--mstp`. Clap has checked them
    /// already, each flag's range and then [`check_matches`].
    pub(crate) fn from_cli(cli: &crate::args::Cli) -> Result<Option<Self>, String> {
        let Some(port) = cli.mstp.clone() else {
            return Ok(None);
        };
        let mac = cli.mstp_mac.ok_or(NEEDS_MAC)?;
        let args = Self {
            port,
            baud: cli.mstp_baud,
            mac,
            max_master: cli.mstp_max_master,
            max_info_frames: cli.mstp_max_info_frames,
        };
        args.validate()?;
        Ok(Some(args))
    }

    /// The checks the flags' parsers make, for settings from a profile, and
    /// the cross-field ones: the port named, and the MAC within Max_Master.
    /// Messages name the profile's keys.
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.port.trim().is_empty() {
            return Err("the MS/TP serial port is required (see `bacnet mstp-ports`)".into());
        }
        let checks = [
            parse_baud(&self.baud.to_string()).map(drop),
            parse_master_mac(&self.mac.to_string()).map(drop),
            parse_max_master(&self.max_master.to_string()).map(drop),
            parse_max_info_frames(&self.max_info_frames.to_string()).map(drop),
        ];
        for (check, flag) in
            checks
                .into_iter()
                .zip(["baud", "mac", "max_master", "max_info_frames"])
        {
            check.map_err(|error| format!("{flag} {error}"))?;
        }
        if self.mac > self.max_master {
            return Err(format!(
                "mac {} is above max_master {}: {ABOVE_MAX_MASTER}",
                self.mac, self.max_master
            ));
        }
        Ok(())
    }
}

/// The device `name` resolves to (a link followed), or `None` when it
/// doesn't exist.
#[cfg(any(feature = "tui", all(feature = "serial", target_os = "linux")))]
pub(crate) fn resolve(name: &str) -> Option<String> {
    std::fs::canonicalize(name)
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
}

/// `names` without repeats by the device each `resolve`s to, so a by-id
/// link and the kernel name it points to count once (#1928); each is kept
/// where it first appears, and a name that doesn't resolve is compared as
/// written.
#[cfg(feature = "tui")]
pub(crate) fn dedup_resolved(
    names: Vec<String>,
    resolve: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    names
        .into_iter()
        .filter(|name| seen.insert(resolve(name).unwrap_or_else(|| name.clone())))
        .collect()
}

/// Without the `serial` feature there is nothing to list ports with.
#[cfg(not(feature = "serial"))]
pub(crate) fn list_ports() -> Result<Vec<String>, String> {
    Err(NO_SERIAL.into())
}

/// The advice for a build without the `serial` feature, which the terminal
/// UI gives too.
#[cfg(any(not(feature = "serial"), feature = "tui"))]
pub(crate) const NO_SERIAL: &str = "MS/TP requires the 'serial' feature. Rebuild with:\n  \
     cargo install bacnet-cli --features serial";

/// `bacnet mstp-ports`: the serial ports to pass to `--mstp`, as a JSON
/// array of names (possibly empty) or one name a line. Returns the exit
/// status; a failure leaves `out` empty.
pub(crate) fn ports_cmd(
    listed: Result<Vec<String>, String>,
    format: OutputFormat,
    out: &mut impl Write,
    err: &mut impl Write,
) -> u8 {
    let ports = match listed {
        Ok(ports) => ports,
        Err(error) => {
            let _ = writeln!(err, "Error: {error}");
            return 1;
        }
    };
    let written = match format {
        OutputFormat::Json => json::write(&mut *out, &ports, json::Layout::Pretty)
            .map_err(std::io::Error::other)
            .and_then(|()| writeln!(out)),
        OutputFormat::Table if ports.is_empty() => writeln!(out, "No serial ports found."),
        OutputFormat::Table => ports.iter().try_for_each(|port| writeln!(out, "{port}")),
    };
    u8::from(written.is_err())
}

/// Without the `serial` feature, say how to get it.
#[cfg(not(feature = "serial"))]
pub(crate) async fn run(
    _cli: &crate::args::Cli,
    _args: &crate::transport::TransportArgs,
    _format: OutputFormat,
) -> crate::CliResult {
    eprintln!("Error: {NO_SERIAL}");
    std::process::exit(1);
}

#[cfg(test)]
#[path = "mstp_tests.rs"]
mod tests;
