//! The MS/TP link of the `.mstp(...)` constructors (#2617, #2930), and its
//! keywords' reader.

use bacnet_endpoint::link::MstpLink;
use bacnet_transport::mstp::{Echo, MstpConfig};
use bacnet_transport::mstp_serial::{SerialConfig, TokioSerialPort};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use super::NodeLink;
use crate::mstp_py::MstpTiming;

/// The serial port a link runs on: the operating system's, or one a test
/// injects.
#[cfg(test)]
pub(crate) type LinkSerial = super::test_serial::TestSerial;
#[cfg(not(test))]
pub(crate) type LinkSerial = TokioSerialPort;

/// The MS/TP link keywords as given.
pub(crate) struct MstpLinkKeywords<'a> {
    pub(crate) serial_port: &'a str,
    pub(crate) mac: u8,
    pub(crate) baud: u32,
    pub(crate) max_master: u8,
    pub(crate) max_info_frames: u8,
    pub(crate) extended_frames: bool,
    pub(crate) echo: bool,
    pub(crate) echo_grace_ms: Option<u32>,
    pub(crate) timing: MstpTiming,
}

/// An MS/TP link's settings, checked without opening the serial port.
#[derive(Clone)]
pub(crate) struct MstpLinkSettings {
    serial_port: String,
    /// A test's serial port, in place of the operating system's; shared by
    /// every copy of the settings, so a built node takes one too.
    #[cfg(test)]
    serial_opener: std::sync::Arc<std::sync::OnceLock<super::test_serial::SerialOpener>>,
    config: MstpConfig,
    /// What the port hears while it sends (#1663).
    echo: Echo,
}

impl MstpLinkKeywords<'_> {
    /// Check the keywords, opening nothing.
    pub(crate) fn parse(self) -> PyResult<MstpLinkSettings> {
        crate::mstp_py::validate_mstp_config(
            "",
            Some(self.serial_port),
            self.baud,
            self.mac,
            self.max_master,
            self.max_info_frames,
        )?;
        let echo = crate::mstp_py::port_echo("", self.echo, self.echo_grace_ms)?;
        let config = self.timing.apply(MstpConfig {
            this_station: self.mac,
            max_master: self.max_master,
            max_info_frames: self.max_info_frames,
            baud_rate: self.baud,
            extended_frames: self.extended_frames,
            ..MstpConfig::default()
        });
        crate::mstp_py::check_config(&config)?;
        Ok(MstpLinkSettings {
            serial_port: self.serial_port.to_string(),
            #[cfg(test)]
            serial_opener: Default::default(),
            config,
            echo,
        })
    }
}

/// The MS/TP link keywords, checked without opening the serial port.
#[allow(clippy::too_many_arguments)]
pub(crate) fn mstp_link(
    _py: Python<'_>,
    serial_port: &str,
    mac: u8,
    baud: u32,
    max_master: u8,
    max_info_frames: u8,
    extended_frames: bool,
    echo: bool,
    echo_grace_ms: Option<u32>,
    transmit_latency_pad_ms: Option<u32>,
    usage_timeout_ms: Option<u32>,
    reply_timeout_ms: Option<u32>,
) -> PyResult<NodeLink> {
    MstpLinkKeywords {
        serial_port,
        mac,
        baud,
        max_master,
        max_info_frames,
        extended_frames,
        echo,
        echo_grace_ms,
        timing: MstpTiming {
            transmit_latency_pad_ms,
            usage_timeout_ms,
            reply_timeout_ms,
        },
    }
    .parse()
    .map(|link| NodeLink::Mstp(Box::new(link)))
}

impl MstpLinkSettings {
    /// The link configuration the keywords describe.
    #[cfg(test)]
    pub(crate) fn config(&self) -> &MstpConfig {
        &self.config
    }

    #[cfg(test)]
    pub(crate) fn echo(&self) -> Echo {
        self.echo
    }

    /// Open `opener`'s port at each start from now on.
    #[cfg(test)]
    pub(crate) fn inject_serial(&self, opener: super::test_serial::SerialOpener) {
        assert!(self.serial_opener.set(opener).is_ok(), "injected twice");
    }

    /// This node's station.
    pub(crate) fn station(&self) -> u8 {
        self.config.this_station
    }

    /// The largest APDU the link carries: 480 octets with standard frames,
    /// 1476 with extended ones.
    pub(crate) fn capacity(&self) -> u16 {
        self.config.max_apdu_length()
    }

    /// Refuse a `max_apdu` the link's frames can't carry.
    pub(crate) fn check_max_apdu(&self, max_apdu: u16) -> PyResult<()> {
        let bound = self.capacity();
        if max_apdu <= bound {
            return Ok(());
        }
        let hint = if self.config.extended_frames {
            ""
        } else {
            " (extended_frames=True carries up to 1476)"
        };
        Err(PyValueError::new_err(format!(
            "max_apdu {max_apdu} exceeds MS/TP transport bound {bound}{hint}"
        )))
    }

    /// Open the serial port, declaring the echo the keywords asked for, so
    /// the declared echo can't be lost between the two. A port that doesn't
    /// open is BacnetTransportError (#1833).
    pub(crate) fn open_serial(&self) -> PyResult<LinkSerial> {
        let serial_config = SerialConfig {
            port_name: self.serial_port.clone(),
            baud_rate: self.config.baud_rate,
        };
        let real = || TokioSerialPort::open(&serial_config).map_err(crate::errors::to_py_err);
        #[cfg(not(test))]
        let serial = real()?;
        #[cfg(test)]
        let serial = match self.serial_opener.get() {
            Some(open) => open(&serial_config)?,
            None => LinkSerial::Real(real()?),
        };
        Ok(serial.with_echo(self.echo))
    }

    /// Open the serial port as the link these settings describe.
    pub(crate) fn open(&self) -> PyResult<MstpLink<LinkSerial>> {
        Ok(MstpLink::from_config(
            self.open_serial()?,
            self.config.clone(),
        ))
    }
}
