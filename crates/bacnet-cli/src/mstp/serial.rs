//! What the `serial` feature adds: opening the system's serial port, a
//! one-shot command's station on it, and the ports `mstp-ports` lists.

use bacnet_client::client::BACnetClient;
use bacnet_transport::mstp::{MstpDiagnostics, MstpTransport};
use bacnet_types::error::Error;

use super::{MstpArgs, build_client_on};
use crate::output::OutputFormat;

/// The serial port type the CLI opens.
pub(crate) type Serial = bacnet_transport::mstp_serial::TokioSerialPort;

/// Check `mstp`'s settings, then open its serial port. A port that
/// doesn't open is the transport's error, which names the port (#1833).
pub(crate) fn open_serial(mstp: &MstpArgs) -> Result<Serial, Error> {
    use bacnet_transport::mstp_serial::SerialConfig;
    mstp.validate()
        .map_err(|why| Error::InvalidConfig(bacnet_types::error::Refusal::text(why)))?;
    mstp.config().validate()?;
    Serial::open(&SerialConfig {
        port_name: mstp.port.clone(),
        baud_rate: mstp.baud,
    })
}

/// Open `args.mstp`'s serial port, after checking its settings, and join
/// the trunk there.
pub(crate) async fn build_client(
    args: &crate::transport::TransportArgs,
    thread: &bacnet_transport::mstp::MstpThreadConfig,
) -> Result<(BACnetClient<MstpTransport<Serial>>, MstpDiagnostics), Error> {
    let mstp = args
        .mstp
        .as_ref()
        .ok_or_else(|| Error::invalid_config("--mstp is required for MS/TP"))?;
    let serial = open_serial(mstp)?;
    let mode = crate::mstp_thread::mode(thread);
    build_client_on(serial, mstp, args.timeout_ms, args.min_interval_ms, mode).await
}

/// The platform whose port names [`choose_ports`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Platform {
    /// macOS: a call-out (`/dev/cu.*`) and a dial-in (`/dev/tty.*`) device
    /// for every port.
    MacOs,
    /// Linux: kernel names, and stable ones under `/dev/serial/by-id`.
    Linux,
    /// Windows: `COMn`.
    Windows,
    /// Anything else: listed as reported.
    Other,
}

impl Platform {
    /// The platform this build runs on.
    const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Other
        }
    }
}

/// A port as the system lists it, for [`choose_ports`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct Listed {
    /// Its name.
    name: String,
    /// Whether the system reports it as a USB device.
    usb: bool,
    /// Whether the system reports it as a Bluetooth service.
    bluetooth: bool,
    /// For a stable link (Linux's `/dev/serial/by-id`), the device it
    /// resolves to: that device is the same adapter, so it isn't offered
    /// again under its kernel name.
    target: Option<String>,
}

/// Names of macOS ports that are never an RS-485 line: the Bluetooth
/// services and the debug console every Mac lists. Matched without case.
const MACOS_SYSTEM_PORTS: [&str; 3] = ["bluetooth", "blth", "debug-console"];

/// The ports to offer for `listed` on `platform`, without repeats, the
/// likeliest first, each group in the order listed.
///
/// - macOS: only call-out devices (`/dev/cu.*`, which open without waiting
///   for carrier; each has a dial-in `/dev/tty.*` twin), without Bluetooth
///   services or the debug console; USB adapters first.
/// - Linux: the stable `/dev/serial/by-id` names, then USB adapters
///   (`ttyUSB*`, `ttyACM*` or reported as USB), then the rest. A device a
///   by-id link resolves to is offered once, by the link's name (#1928).
/// - Windows: USB adapters, then the rest, each by COM number.
fn choose_ports(listed: Vec<Listed>, platform: Platform) -> Vec<String> {
    let linked: std::collections::HashSet<String> = listed
        .iter()
        .filter_map(|port| port.target.clone())
        .collect();
    let mut targets = std::collections::HashSet::new();
    let mut ports: Vec<Listed> = listed
        .into_iter()
        .filter(|port| platform != Platform::MacOs || offered_on_macos(port))
        // The kernel name of a linked device, and a second link to it.
        .filter(|port| match &port.target {
            Some(target) => targets.insert(target.clone()),
            None => !linked.contains(&port.name),
        })
        .collect();
    ports.sort_by_key(|port| rank(port, platform));
    dedup(ports.into_iter().map(|port| port.name).collect())
}

/// The links in `dir` (Linux's `/dev/serial/by-id`), sorted by name, each
/// with the device it resolves to; a dangling link has none.
#[cfg(target_os = "linux")]
fn linked_ports(dir: &std::path::Path) -> Vec<Listed> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut ports: Vec<Listed> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            // A dangling link names an adapter that is gone: not offered.
            let target = super::resolve(&path.to_string_lossy())?;
            Some(Listed {
                target: Some(target),
                name: path.to_string_lossy().into_owned(),
                usb: false,
                bluetooth: false,
            })
        })
        .collect();
    ports.sort_by(|a, b| a.name.cmp(&b.name));
    ports
}

/// Whether a macOS port is one to offer: a call-out device that isn't a
/// Bluetooth service or the debug console.
fn offered_on_macos(port: &Listed) -> bool {
    let lower = port.name.to_ascii_lowercase();
    port.name.starts_with("/dev/cu.")
        && !port.bluetooth
        && !MACOS_SYSTEM_PORTS.iter().any(|name| lower.contains(name))
}

/// How likely a port is the one to pick on `platform`, lower first.
fn rank(port: &Listed, platform: Platform) -> (u8, u32) {
    let name = port.name.as_str();
    match platform {
        Platform::MacOs => (u8::from(!port.usb), 0),
        Platform::Linux if port.target.is_some() || name.starts_with("/dev/serial/by-id/") => {
            (0, 0)
        }
        Platform::Linux
            if port.usb || name.starts_with("/dev/ttyUSB") || name.starts_with("/dev/ttyACM") =>
        {
            (1, 0)
        }
        Platform::Linux => (2, 0),
        Platform::Windows => {
            let number = name.strip_prefix("COM").and_then(|n| n.parse().ok());
            (u8::from(!port.usb), number.unwrap_or(u32::MAX))
        }
        Platform::Other => (0, 0),
    }
}

/// `names` without repeats, each kept where it first appears.
fn dedup(names: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    names
        .into_iter()
        .filter(|name| seen.insert(name.clone()))
        .collect()
}

/// The serial ports the operating system reports, as [`choose_ports`]
/// offers them on this platform. On Linux the stable `/dev/serial/by-id`
/// names come first, in place of the kernel names they point to.
pub(crate) fn list_ports() -> Result<Vec<String>, String> {
    use bacnet_transport::mstp_serial::{PortKind, available_port_infos};
    let mut listed = Vec::new();
    #[cfg(target_os = "linux")]
    listed.extend(linked_ports(std::path::Path::new("/dev/serial/by-id")));
    let ports = available_port_infos().map_err(|e| e.to_string())?;
    listed.extend(ports.into_iter().map(|port| Listed {
        usb: port.kind == PortKind::Usb,
        bluetooth: port.kind == PortKind::Bluetooth,
        name: port.name,
        target: None,
    }));
    Ok(choose_ports(listed, Platform::current()))
}

/// Run a one-shot command over MS/TP.
pub(crate) async fn run(
    cli: &crate::args::Cli,
    args: &crate::transport::TransportArgs,
    format: OutputFormat,
) -> crate::CliResult {
    let thread = crate::mstp_thread::from_cli(cli);
    let (client, _diagnostics) = build_client(args, &thread).await?;
    crate::run(client, cli, format).await
}

#[cfg(test)]
#[path = "serial_tests.rs"]
mod tests;
