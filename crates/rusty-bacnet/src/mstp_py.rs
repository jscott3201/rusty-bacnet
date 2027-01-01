//! The checks of the MS/TP link keywords, and the serial ports there are.

use std::time::Duration;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use bacnet_transport::mstp::{Echo, MstpConfig};
use bacnet_transport::mstp_serial;
use bacnet_types::error::Error;

const SUPPORTED_MSTP_BAUD_RATES: [u32; 6] = bacnet_transport::mstp::STANDARD_BAUD_RATES;

fn is_supported_mstp_baud(rate: u32) -> bool {
    SUPPORTED_MSTP_BAUD_RATES.contains(&rate)
}

/// Check the station and baud keywords without opening the serial device.
pub(crate) fn validate_mstp_config(
    baud: u32,
    mac: u8,
    max_master: u8,
    max_info_frames: u8,
) -> PyResult<()> {
    let refused = |text| Err(PyValueError::new_err(text));
    if !is_supported_mstp_baud(baud) {
        return refused("baud must be one of 9600, 19200, 38400, 57600, 76800, or 115200");
    }
    if mac > 127 {
        return refused("mac must be in 0..=127");
    }
    if max_master > 127 {
        return refused("max_master must be in 0..=127");
    }
    if mac > max_master {
        return refused("mac must be <= max_master");
    }
    if max_info_frames == 0 {
        return refused("max_info_frames must be in 1..=255");
    }
    Ok(())
}

/// The timing keywords of an MS/TP link, in milliseconds: the
/// transmit-latency pad for a port without a drain (#1654), T_usage_timeout
/// and T_reply_timeout (#1655). `None` keeps [`MstpConfig::default`]'s.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MstpTiming {
    pub(crate) transmit_latency_pad_ms: Option<u32>,
    pub(crate) usage_timeout_ms: Option<u32>,
    pub(crate) reply_timeout_ms: Option<u32>,
}

impl MstpTiming {
    /// `config` with the timings given here; the others are kept.
    pub(crate) fn apply(&self, config: MstpConfig) -> MstpConfig {
        let ms = |value: u32| Duration::from_millis(u64::from(value));
        MstpConfig {
            transmit_latency_pad: self
                .transmit_latency_pad_ms
                .map_or(config.transmit_latency_pad, ms),
            usage_timeout: self.usage_timeout_ms.map_or(config.usage_timeout, ms),
            reply_timeout: self.reply_timeout_ms.map_or(config.reply_timeout, ms),
            ..config
        }
    }
}

/// Check a configuration as the transport's start does, before a port
/// opens: ValueError with the transport's message, which names the field.
pub(crate) fn check_config(config: &MstpConfig) -> PyResult<()> {
    config
        .validate()
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// What the port's receiver hears while it transmits, as the `echo` and
/// `echo_grace_ms` keywords declare it (#1653). A grace needs the echo on,
/// and must not be zero, which [`Echo::validate`] refuses too.
pub(crate) fn port_echo(echo: bool, echo_grace_ms: Option<u32>) -> PyResult<Echo> {
    let echo = match (echo, echo_grace_ms) {
        (false, None) => Echo::None,
        (false, Some(_)) => {
            return Err(PyValueError::new_err("echo_grace_ms needs echo=True"));
        }
        (true, None) => Echo::full(),
        (true, Some(grace)) => Echo::Full {
            grace: Duration::from_millis(u64::from(grace)),
        },
    };
    echo.validate()
        .map_err(|_| PyValueError::new_err("echo_grace_ms must be at least 1"))?;
    Ok(echo)
}

/// List the serial ports the operating system reports, as names to pass as
/// `serial_port=` to the `.mstp(...)` constructors.
///
/// macOS lists them through IOKit, Windows through SetupAPI and the registry,
/// and Linux from sysfs. Raises OSError (or the subclass for the failure's
/// kind) if the operating system can't be asked.
#[pyfunction]
pub fn list_serial_ports(py: Python<'_>) -> PyResult<Vec<String>> {
    py.detach(mstp_serial::available_ports)
        .map_err(|error| match error {
            Error::Transport(io) => PyErr::from(io),
            other => crate::errors::to_py_err(other),
        })
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::node::links::mstp::{MstpLinkKeywords, MstpLinkSettings};

    const SUPPORTED_MSTP_BAUD_ERROR: &str =
        "baud must be one of 9600, 19200, 38400, 57600, 76800, or 115200";

    /// The settings of a link on `serial_port`, its other keywords at their
    /// defaults but for what `change` sets.
    fn link(
        serial_port: &str,
        change: impl FnOnce(&mut MstpLinkKeywords<'_>),
    ) -> PyResult<MstpLinkSettings> {
        let mut keywords = MstpLinkKeywords {
            serial_port,
            mac: 1,
            baud: 38_400,
            max_master: 127,
            max_info_frames: 1,
            extended_frames: false,
            echo: false,
            echo_grace_ms: None,
            timing: MstpTiming::default(),
        };
        change(&mut keywords);
        keywords.parse()
    }

    /// The text of the ValueError `link` raises for `change`.
    fn refusal(change: impl FnOnce(&mut MstpLinkKeywords<'_>)) -> String {
        Python::initialize();
        let refused = link("intentionally-nonexistent-serial-device", change);
        let error = refused.err().expect("the keywords were taken");
        Python::attach(|py| {
            assert!(error.is_instance_of::<PyValueError>(py), "{error}");
            error.value(py).to_string()
        })
    }

    #[test]
    fn rejects_invalid_configuration_before_open() {
        for baud in [0, 12_345] {
            assert_eq!(refusal(|link| link.baud = baud), SUPPORTED_MSTP_BAUD_ERROR);
        }
        assert_eq!(refusal(|link| link.mac = 128), "mac must be in 0..=127");
        assert_eq!(
            refusal(|link| link.max_master = 128),
            "max_master must be in 0..=127"
        );
        assert_eq!(
            refusal(|link| (link.mac, link.max_master) = (4, 3)),
            "mac must be <= max_master"
        );
        assert_eq!(
            refusal(|link| link.max_info_frames = 0),
            "max_info_frames must be in 1..=255"
        );
    }

    /// Every Python owner of an MS/TP port starts from the host tools' rate
    /// (#2560): its baud keyword's default, written as a literal in
    /// each `#[pyo3(signature)]` so `help()` shows it, is
    /// `bacnet_transport::mstp::HOST_BAUD_RATE`.
    #[test]
    fn the_mstp_baud_defaults_are_the_host_rate() {
        use pyo3::types::PyAnyMethods;
        Python::initialize();
        Python::attach(|py| {
            let inspect = py.import("inspect").unwrap();
            let owners = [
                py.get_type::<crate::client::BACnetClient>(),
                py.get_type::<crate::server::BACnetServer>(),
                py.get_type::<crate::node::PyBACnetNode>(),
            ];
            for class in owners {
                let owner = class.getattr("mstp").unwrap();
                let default = inspect
                    .call_method1("signature", (&owner,))
                    .unwrap()
                    .getattr("parameters")
                    .unwrap()
                    .get_item("baud")
                    .unwrap()
                    .getattr("default")
                    .unwrap()
                    .extract::<u32>()
                    .unwrap();
                assert_eq!(default, bacnet_transport::mstp::HOST_BAUD_RATE, "{owner}");
            }
        });
    }

    #[test]
    fn accepts_all_supported_baud_rates() {
        for baud in SUPPORTED_MSTP_BAUD_RATES {
            assert!(link("port", |link| link.baud = baud).is_ok(), "baud {baud}");
        }
    }

    fn missing_serial_path() -> String {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir()
            .join(format!("rusty-bacnet-missing-{unique}"))
            .join("serial-device")
            .to_string_lossy()
            .into_owned()
    }

    /// A pad or timeout outside what the transport takes is a ValueError
    /// naming the field, raised before the port opens.
    #[test]
    fn timing_keywords_are_checked_before_open() {
        let cases = [
            (Some(16), None, None, "transmit_latency_pad"),
            (None, Some(19), None, "usage_timeout"),
            (None, Some(36), None, "usage_timeout"),
            (None, None, Some(254), "reply_timeout"),
            (None, None, Some(301), "reply_timeout"),
        ];
        for (pad, usage, reply, field) in cases {
            let message = refusal(|link| {
                link.timing = MstpTiming {
                    transmit_latency_pad_ms: pad,
                    usage_timeout_ms: usage,
                    reply_timeout_ms: reply,
                };
            });
            assert!(message.contains(field), "{message}");
        }
    }

    /// A valid configuration gets as far as opening the port, which isn't
    /// there: `BacnetTransportError`, an `OSError` whose `errno` is
    /// `ENOENT` and whose `strerror` names the port (#1833).
    #[test]
    fn valid_configuration_reaches_serial_open() {
        Python::initialize();
        let path = missing_serial_path();
        let result = link(&path, |link| {
            link.baud = 115_200;
            link.max_info_frames = 255;
            link.extended_frames = true;
            (link.echo, link.echo_grace_ms) = (true, Some(25));
            link.timing = MstpTiming {
                transmit_latency_pad_ms: Some(15),
                usage_timeout_ms: Some(20),
                reply_timeout_ms: Some(255),
            };
        })
        .unwrap()
        .open_serial();
        let err = match result {
            Ok(_) => panic!("nonexistent serial device unexpectedly opened"),
            Err(err) => err,
        };
        Python::attach(|py| {
            let value = err.value(py);
            assert_eq!(value.get_type().name().unwrap(), "BacnetTransportError");
            assert!(err.is_instance_of::<crate::errors::BacnetError>(py));
            assert!(err.is_instance_of::<pyo3::exceptions::PyOSError>(py));
            let errno: i32 = value.getattr("errno").unwrap().extract().unwrap();
            let enoent: i32 = py
                .import("errno")
                .and_then(|module| module.getattr("ENOENT"))
                .and_then(|code| code.extract())
                .unwrap();
            assert_eq!(errno, enoent);
            let message: String = value.getattr("strerror").unwrap().extract().unwrap();
            let named = format!("Serial open failed for {path}: ");
            assert!(message.starts_with(&named), "{message}");
            assert_eq!(
                message.matches("Serial open failed").count(),
                1,
                "{message}"
            );
        });
    }

    /// A pseudo-terminal from Python's `os.openpty`: both descriptors, and
    /// the path of the side a serial port opens. The tests that use one are
    /// Linux only: the serial backend's baud-rate ioctl refuses a
    /// pseudo-terminal on macOS.
    #[cfg(target_os = "linux")]
    fn pseudo_terminal() -> ((i32, i32), String) {
        Python::initialize();
        Python::attach(|py| -> PyResult<((i32, i32), String)> {
            let os = py.import("os")?;
            let fds: (i32, i32) = os.call_method0("openpty")?.extract()?;
            let path: String = os.call_method1("ttyname", (fds.1,))?.extract()?;
            Ok((fds, path))
        })
        .unwrap()
    }

    #[cfg(target_os = "linux")]
    fn close(fds: (i32, i32)) {
        Python::attach(|py| -> PyResult<()> {
            let os = py.import("os")?;
            os.call_method1("close", (fds.0,))?;
            os.call_method1("close", (fds.1,))?;
            Ok(())
        })
        .unwrap();
    }

    /// The serial stream registers with the reactor of the runtime it opens
    /// in, so a port opens inside one.
    #[cfg(target_os = "linux")]
    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// The port the keywords open declares the echo they ask for, its grace
    /// included.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_opened_port_declares_the_echo() {
        use bacnet_transport::mstp::SerialPort;

        let (fds, path) = pseudo_terminal();
        let runtime = runtime();
        let _context = runtime.enter();
        let cases = [
            (false, None, Echo::None),
            (true, None, Echo::full()),
            (
                true,
                Some(25),
                Echo::Full {
                    grace: Duration::from_millis(25),
                },
            ),
        ];
        for (echo, grace, expected) in cases {
            let link = link(&path, |link| {
                (link.echo, link.echo_grace_ms) = (echo, grace);
            });
            let serial = link.unwrap().open_serial().unwrap();
            assert_eq!(serial.echo(), expected, "{echo} {grace:?}");
        }
        close(fds);
    }

    /// The echo reaches the running transport. A pseudo-terminal returns
    /// nothing the station sends, so a station built with `echo` counts
    /// its first frame's echo missing once the grace has passed; without
    /// the echo declared, nothing would count it.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_built_transport_waits_for_the_declared_echo() {
        use bacnet_transport::port::TransportPort;

        let (fds, path) = pseudo_terminal();
        let link = link(&path, |link| {
            (link.echo, link.echo_grace_ms) = (true, Some(10));
        })
        .unwrap();
        let counted = runtime().block_on(async {
            let node = bacnet_transport::link::LinkNode::silent();
            let mut transport = link.open().unwrap().open_now(node).unwrap().transport;
            let diagnostics = transport.diagnostics();
            let _npdus = transport.start().await.unwrap();
            // The first frame, a Poll For Master, goes out once T_no_token
            // has passed, about half a second after the start.
            let counted = tokio::time::timeout(Duration::from_secs(5), async {
                while diagnostics.snapshot().echo_missing == 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .is_ok();
            transport.stop().await.unwrap();
            counted
        });
        close(fds);
        assert!(counted, "the station never counted an echo missing");
    }
}
