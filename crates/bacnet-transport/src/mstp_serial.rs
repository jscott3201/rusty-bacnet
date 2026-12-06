//! Real serial port adapters for MS/TP using `tokio-serial`.
//!
//! Provides three RS-485 direction control modes:
//!
//! - **Auto** (`TokioSerialPort`): Hardware handles direction switching.
//!   Works with USB-RS485 adapters (FTDI, CH340, CP2102) that toggle
//!   direction automatically.
//!
//! - **Kernel RS-485** (`TokioSerialPort::enable_kernel_rs485`): Uses the
//!   Linux `TIOCSRS485` ioctl so the kernel toggles the UART's RTS pin
//!   around each transmission. Zero userspace overhead. Requires DE/RE
//!   wired to the UART's RTS pin.
//!
//! - **GPIO** (`GpioDirectionPort`): Toggles an arbitrary GPIO pin for
//!   DE/RE control via the Linux GPIO character device (`/dev/gpiochipN`).
//!   Use this for RS-485 hats (like the Seeed Studio RS-485 Shield) where
//!   DE/RE is wired to a GPIO pin rather than the UART's RTS.
//!
//! [`ReceiveOnlyPort`] opens a port for the receive-only MS/TP monitor
//! ([`crate::mstp::monitor`]): it can't transmit, and it uses none of the
//! direction controls above. [`available_ports`] lists the ports to choose
//! from.

use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use tokio_serial::SerialStream;

use bacnet_types::error::Error;
#[cfg(feature = "serial-gpio")]
use bacnet_types::sync::MutexExt;

use crate::io_context::context;
use crate::mstp::{Echo, SerialPort};

#[cfg(any(target_os = "linux", test))]
mod kernel_rs485;
mod receive_only;
pub use receive_only::ReceiveOnlyPort;

/// Configuration for a serial port connection.
pub struct SerialConfig {
    /// Serial port device name (e.g., "/dev/ttyUSB0" on Linux, "/dev/cu.usbserial-xxx" on macOS).
    pub port_name: String,
    /// Baud rate. Common MS/TP values: 9600, 19200, 38400, 76800.
    pub baud_rate: u32,
}

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            port_name: "/dev/ttyUSB0".into(),
            baud_rate: 76800,
        }
    }
}

/// The names of the serial ports the operating system reports, for
/// [`SerialConfig::port_name`]: [`available_port_infos`]' names.
///
/// # Errors
///
/// As [`available_port_infos`].
pub fn available_ports() -> Result<Vec<String>, Error> {
    Ok(available_port_infos()?
        .into_iter()
        .map(|port| port.name)
        .collect())
}

/// What kind of device the operating system says a serial port is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PortKind {
    /// A USB device, such as a USB RS-485 adapter.
    Usb,
    /// A PCI device.
    Pci,
    /// A Bluetooth serial service.
    Bluetooth,
    /// Anything else, or not known: a built-in UART, a pseudo-terminal, a
    /// platform's debug console.
    Unknown,
}

/// A serial port the operating system reports: its name, for
/// [`SerialConfig::port_name`], and what kind of device it is.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PortInfo {
    /// The port's name: `/dev/ttyUSB0`, `/dev/cu.usbserial-1420`, `COM3`.
    pub name: String,
    /// What kind of device it is.
    pub kind: PortKind,
}

/// The serial ports the operating system reports, with their kinds.
///
/// macOS lists them through IOKit, both the call-out (`/dev/cu.*`) and the
/// dial-in (`/dev/tty.*`) device of each; Windows through SetupAPI and the
/// registry; and Linux from sysfs (`/sys/class/tty`), so a port that another
/// program has open is listed too. An empty list means the system reports
/// no serial port.
///
/// # Errors
///
/// [`Error::Transport`] if the operating system can't be asked, with the
/// [`std::io::ErrorKind`] of the failure.
pub fn available_port_infos() -> Result<Vec<PortInfo>, Error> {
    // serialport panics when sysfs has no tty class (a chroot without /sys, say).
    #[cfg(target_os = "linux")]
    if !std::path::Path::new("/sys/class/tty").is_dir() {
        return Err(Error::Transport(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "serial port listing failed: /sys/class/tty doesn't exist",
        )));
    }
    match tokio_serial::available_ports() {
        Ok(ports) => Ok(ports
            .into_iter()
            .map(|port| PortInfo {
                kind: match port.port_type {
                    tokio_serial::SerialPortType::UsbPort(_) => PortKind::Usb,
                    tokio_serial::SerialPortType::PciPort => PortKind::Pci,
                    tokio_serial::SerialPortType::BluetoothPort => PortKind::Bluetooth,
                    tokio_serial::SerialPortType::Unknown => PortKind::Unknown,
                },
                name: port.port_name,
            })
            .collect()),
        Err(error) => {
            let error = std::io::Error::from(error);
            Err(Error::Transport(std::io::Error::new(
                error.kind(),
                format!("serial port listing failed: {error}"),
            )))
        }
    }
}

/// A real serial port implementing the MS/TP [`SerialPort`] trait.
///
/// Wraps `tokio_serial::SerialStream` for async RS-485 I/O. By default,
/// assumes the hardware handles direction switching automatically (USB
/// RS-485 adapters).
// The method exists only on Linux, so the link does too: a link to it would
// be broken in docs built for any other platform.
#[cfg_attr(
    target_os = "linux",
    doc = " On Linux, call [`enable_kernel_rs485`](Self::enable_kernel_rs485)"
)]
#[cfg_attr(
    not(target_os = "linux"),
    doc = " On Linux, call `enable_kernel_rs485`"
)]
/// to use kernel-managed RTS direction control.
///
/// Whether the port hears its own frames is a matter of wiring, which the
/// port cannot detect: it reports [`Echo::None`] unless built
/// [`with_echo`](Self::with_echo). Kernel RS-485 as configured here leaves
/// the kernel's receive-during-transmit flag off, so drivers that honour it
/// suppress the echo; a USB adapter whose transceiver keeps its receiver on
/// returns every octet it sends and needs [`Echo::full`].
pub struct TokioSerialPort {
    inner: Arc<Mutex<SerialStream>>,
    echo: Echo,
}

impl TokioSerialPort {
    /// Open a serial port with the given configuration.
    ///
    /// A port that can't be opened is an [`Error::Transport`] of the
    /// failure's kind, whose text names the port and gives the operating
    /// system's reason. `NotFound` is a port that isn't there, or one another
    /// program holds (on Windows also one this user may not open): the
    /// serial library reports each as no device, so the text tells which.
    pub fn open(config: &SerialConfig) -> Result<Self, Error> {
        let builder = tokio_serial::new(&config.port_name, config.baud_rate);
        let stream = SerialStream::open(&builder).map_err(|e| {
            // The serial library's own conversion keeps the kind (#1833).
            let what = format!("Serial open failed for {}", config.port_name);
            Error::Transport(context(e.into(), what))
        })?;
        Ok(Self {
            inner: Arc::new(Mutex::new(stream)),
            echo: Echo::None,
        })
    }

    /// Declare what the port's receiver hears while it transmits (see
    /// [`Echo`]); the MS/TP transport drops an echo it is told about.
    pub fn with_echo(mut self, echo: Echo) -> Self {
        self.echo = echo;
        self
    }

    /// Enable Linux kernel RS-485 mode via `TIOCSRS485` ioctl.
    ///
    /// The kernel will automatically toggle the UART's RTS pin to control
    /// the RS-485 transceiver direction. This is zero-overhead — no
    /// userspace GPIO toggling needed. Requires DE/RE wired to the UART's
    /// RTS pin (e.g., GPIO17 on Raspberry Pi).
    ///
    /// # Parameters
    /// - `invert_rts`: If true, RTS is LOW during transmission (for
    ///   transceivers with active-low DE).
    /// - `delay_before_send_us`: Microseconds to wait after asserting RTS
    ///   before transmitting. Covers transceiver enable time.
    /// - `delay_after_send_us`: Microseconds to wait after the last byte
    ///   before deasserting RTS. Covers last-byte drain time.
    ///
    /// Delays must be multiples of 1000 microseconds (zero is valid), because
    /// Linux represents them in whole milliseconds. Other values are rejected
    /// before any ioctl; delays are never rounded.
    ///
    /// The port's current settings are read first (`TIOCGRS485`); if that
    /// fails, nothing is changed. After setting the configuration,
    /// `TIOCGRS485` must confirm RS-485 is enabled with the requested RTS
    /// polarity and delays. A failed set, a failed readback or a
    /// driver-sanitized mismatch writes the earlier settings back and
    /// returns an error that says whether that worked; nothing is retried.
    #[cfg(target_os = "linux")]
    pub fn enable_kernel_rs485(
        &self,
        invert_rts: bool,
        delay_before_send_us: u32,
        delay_after_send_us: u32,
    ) -> Result<(), Error> {
        let stream = self.inner.try_lock().map_err(|_| {
            // The running transport holds the port: a holder of one.
            Error::limit_reached("Cannot enable RS-485: serial port is in use")
        })?;

        kernel_rs485::configure(
            invert_rts,
            delay_before_send_us,
            delay_after_send_us,
            // The lock guard keeps the serial stream and its fd alive.
            |request, config| crate::sys::serial::rs485_ioctl(&stream, request, config),
        )
    }
}

impl SerialPort for TokioSerialPort {
    async fn write(&self, data: &[u8]) -> Result<(), Error> {
        let mut stream = self.inner.lock().await;
        stream
            .write_all(data)
            .await
            .map_err(|e| Error::Transport(context(e, "Serial write failed")))
    }

    #[cfg(unix)]
    async fn drain(&self) -> Result<(), Error> {
        // The synchronous Write implementation reaches tcdrain on Unix and
        // propagates its result. Do not run this blocking wait on a Tokio worker.
        // The owned guard keeps the stream alive and exclusive even if the
        // awaiting future is cancelled while the blocking task is running.
        // The failure keeps its kind (#1833): one the OS reports as
        // `Unsupported` reads as a port without a drain, as the trait's
        // default does, so the frame is held to its wire time and the pad.
        let mut stream = self.inner.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || std::io::Write::flush(&mut *stream))
            .await
            .map_err(|e| Error::Transport(context(e.into(), "Serial drain task failed")))?
            .map_err(|e| Error::Transport(context(e, "Serial drain failed")))
    }

    async fn read(&self, buf: &mut [u8]) -> Result<usize, Error> {
        let mut stream = self.inner.lock().await;
        stream
            .read(buf)
            .await
            .map_err(|e| Error::Transport(context(e, "Serial read failed")))
    }

    fn echo(&self) -> Echo {
        self.echo
    }
}

// ---------------------------------------------------------------------------
// GPIO direction control wrapper
// ---------------------------------------------------------------------------

/// Turns an RS-485 transceiver's driver on (transmit) and off (receive).
#[cfg(any(feature = "serial-gpio", test))]
trait DirectionControl: Send + Sync + 'static {
    fn set_tx_mode(&self) -> Result<(), Error>;
    fn set_rx_mode(&self) -> Result<(), Error>;
}

/// Added to a frame's time on the wire where its end can't be confirmed (a
/// drain that failed, an inner port with none): how late its first octet
/// can leave after the write returned. A native UART starts at once; a USB
/// adapter waits for its next bus frame
/// ([`USB_TRANSMIT_LATENCY_PAD`](crate::mstp::USB_TRANSMIT_LATENCY_PAD)).
///
/// On a native UART the frame has ended at its wire time, so the driver
/// stays on up to this margin past its end. Above 9600 baud that is longer
/// than the 40 bit times a station waits before it answers, so a quick
/// answer's first octets can meet this driver still on and be lost. That is
/// accepted because the margin applies only where the end is unknown:
/// ending sooner would cut a USB adapter's frame short, and a lost answer
/// costs no more than a lost frame, one retry.
#[cfg(any(feature = "serial-gpio", test))]
const UNDRAINED_MARGIN: std::time::Duration = crate::mstp::USB_TRANSMIT_LATENCY_PAD;

/// What a write or a drain is given beyond the frame's own time before it
/// counts as hung ([`io_limit`]).
#[cfg(any(feature = "serial-gpio", test))]
const IO_LIMIT_SLACK: std::time::Duration = std::time::Duration::from_millis(100);

/// How long the write or the drain of a frame of `octets` may take before
/// the driver goes off without it: the frame's time on the wire, plus
/// [`UNDRAINED_MARGIN`], plus `slack`.
///
/// A working port does either within the wire time and the margin: the
/// write hands the octets to an output buffer the last frame's drain left
/// empty, and the drain returns once the last one has left. The slack
/// leaves room for an OS that reports the end late (a USB adapter's
/// transmitter-empty state is polled; a blocking-pool thread starts late on
/// a loaded host), the same for a frame of any length, so a good frame
/// isn't cut short. Past that the port has hung, and the trunk comes before
/// the frame: the driver stays on over an idle line for about the margin
/// and the slack past the frame's end, whatever its length, well under the
/// 500 ms of silence after which the other stations take the token as lost.
#[cfg(any(feature = "serial-gpio", test))]
fn io_limit(
    octet_time: std::time::Duration,
    octets: u32,
    slack: std::time::Duration,
) -> std::time::Duration {
    octet_time
        .saturating_mul(octets)
        .saturating_add(UNDRAINED_MARGIN)
        .saturating_add(slack)
}

/// A write or a drain that ran out of time, as a transport error of kind
/// `TimedOut`: this side's own link didn't carry the frame (#1833). `then`
/// says what became of the driver.
#[cfg(any(feature = "serial-gpio", test))]
fn timed_out(what: &str, limit: std::time::Duration, then: &str) -> Error {
    Error::Transport(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        format!("serial {what} took longer than {limit:?}; {then}"),
    ))
}

/// What a timed-out write or drain of a frame did with the driver.
#[cfg(any(feature = "serial-gpio", test))]
const TURNED_OFF: &str = "the RS-485 driver was turned off";

/// A frame the driver is on for, or was given up on.
#[cfg(any(feature = "serial-gpio", test))]
#[derive(Clone, Copy, Debug)]
struct Pending {
    /// When its write ended, however it ended (while the write runs, when it
    /// began); for a frame given up on, when that happened.
    written: tokio::time::Instant,
    /// Its length in octets.
    octets: u32,
}

/// What the direction control knows of the line, under one lock with the
/// I/O.
#[cfg(any(feature = "serial-gpio", test))]
#[derive(Default)]
struct Line {
    /// Set from just before the driver goes on until it is off again: what
    /// the drop reads to know whether to turn it off.
    pending: Option<Pending>,
    /// A frame whose write or drain ran out of time. The driver is off, but
    /// its octets may still wait in the OS's output buffer, and the next
    /// frame's driver would send them first: that frame waits until they
    /// have gone.
    abandoned: Option<Pending>,
}

/// Stamps the pending frame with the time its write ended, however it
/// ends: returned, failed, timed out or cancelled. A later failed drain
/// counts the frame's wire time from then.
#[cfg(any(feature = "serial-gpio", test))]
struct WriteEnd<'a>(&'a mut Line);

#[cfg(any(feature = "serial-gpio", test))]
impl Drop for WriteEnd<'_> {
    fn drop(&mut self) {
        if let Some(frame) = &mut self.0.pending {
            frame.written = tokio::time::Instant::now();
        }
    }
}

/// A serial port whose transceiver direction is switched in software: the
/// driver goes on just before each write, and off
///
/// - once a drain confirms the frame has left and the guard interval has
///   run;
/// - after a failed drain, or with an inner port that has none, once the
///   frame's time on the wire, counted from its write's end, plus
///   [`UNDRAINED_MARGIN`] and the guard interval has passed; the drain's
///   error, if any, is returned after that;
/// - at once when the write or the drain runs past [`io_limit`]; the error
///   is of kind `TimedOut`, and the next frame's driver waits until a drain
///   (with the driver off) says the given-up frame has left;
/// - at once when the port drops with a frame pending, whatever ended its
///   use: a stop, an abort, the node's end on an error, a panic. A frame cut
///   short costs the trunk less than a driver left on.
///
/// A cancelled write leaves the driver on while the port lives: the next
/// read, write or drain finishes the frame first. Direction changes are
/// serialized with the I/O.
#[cfg(any(feature = "serial-gpio", test))]
struct SoftwareDirection<S: SerialPort, D: DirectionControl> {
    inner: S,
    control: D,
    line: Mutex<Line>,
    octet_time: std::time::Duration,
    post_tx_delay: std::time::Duration,
    /// [`io_limit`]'s slack: [`IO_LIMIT_SLACK`], or longer in tests that
    /// hold a write or a drain on purpose.
    io_slack: std::time::Duration,
}

#[cfg(any(feature = "serial-gpio", test))]
impl<S: SerialPort, D: DirectionControl> SoftwareDirection<S, D> {
    fn new(
        inner: S,
        control: D,
        octet_time: std::time::Duration,
        post_tx_delay: std::time::Duration,
    ) -> Self {
        Self {
            inner,
            control,
            line: Mutex::new(Line::default()),
            octet_time,
            post_tx_delay,
            io_slack: IO_LIMIT_SLACK,
        }
    }

    /// The time `octets` take on the wire, plus [`UNDRAINED_MARGIN`].
    fn undrained(&self, octets: u32) -> std::time::Duration {
        self.octet_time
            .saturating_mul(octets)
            .saturating_add(UNDRAINED_MARGIN)
    }

    /// The inner port's drain of a frame of `octets`, bounded by
    /// [`io_limit`]: the bound as the error if it ran out of time.
    async fn drain_within(&self, octets: u32) -> Result<Result<(), Error>, std::time::Duration> {
        let limit = io_limit(self.octet_time, octets, self.io_slack);
        tokio::time::timeout(limit, self.inner.drain())
            .await
            .map_err(|_| limit)
    }

    /// Turn the driver off once the pending frame, if any, has left.
    async fn finish_transmit(&self, line: &mut Line) -> Result<(), Error> {
        let Some(frame) = line.pending else {
            return Ok(());
        };
        let drained = match self.drain_within(frame.octets).await {
            Ok(Ok(())) => {
                // This is a transceiver guard interval AFTER confirmed
                // completion, never an estimate of how long queued bytes take
                // to reach the wire.
                if !self.post_tx_delay.is_zero() {
                    tokio::time::sleep(self.post_tx_delay).await;
                }
                return self.release(line);
            }
            // A port without a drain is timed by the wire, and the frame is
            // over then.
            Ok(Err(Error::Transport(error))) if error.kind() == std::io::ErrorKind::Unsupported => {
                Ok(())
            }
            Ok(Err(error)) => Err(error),
            Err(limit) => {
                // Hung: the driver goes off now; what is still queued goes
                // nowhere while it is off.
                line.abandoned = Some(Pending {
                    written: tokio::time::Instant::now(),
                    octets: frame.octets,
                });
                self.release(line)?;
                return Err(timed_out("drain", limit, TURNED_OFF));
            }
        };
        // Completion is unknown. Every octet has left by the frame's wire
        // time after its write ended; the driver goes off then.
        let hold = self
            .undrained(frame.octets)
            .saturating_add(self.post_tx_delay);
        tokio::time::sleep_until(frame.written + hold).await;
        self.release(line)?;
        drained
    }

    /// Wait, with the driver off, for a frame given up on to leave the OS's
    /// output buffer, so the next frame's driver doesn't send it first. A
    /// port without a drain is given the frame's wire time from when it was
    /// given up; a drain that fails or runs out of time again refuses the
    /// next frame, and the driver stays off.
    async fn settle_abandoned(&self, line: &mut Line) -> Result<(), Error> {
        let Some(frame) = line.abandoned else {
            return Ok(());
        };
        match self.drain_within(frame.octets).await {
            Ok(Ok(())) => {}
            Ok(Err(Error::Transport(error))) if error.kind() == std::io::ErrorKind::Unsupported => {
                tokio::time::sleep_until(frame.written + self.undrained(frame.octets)).await;
            }
            Ok(Err(error)) => return Err(error),
            Err(limit) => {
                return Err(timed_out(
                    "drain of a given-up frame",
                    limit,
                    "the RS-485 driver stays off",
                ));
            }
        }
        line.abandoned = None;
        Ok(())
    }

    /// Turn the driver off; the frame is no longer pending once it is.
    fn release(&self, line: &mut Line) -> Result<(), Error> {
        self.control.set_rx_mode()?;
        line.pending = None;
        Ok(())
    }
}

#[cfg(any(feature = "serial-gpio", test))]
impl<S: SerialPort, D: DirectionControl> SerialPort for SoftwareDirection<S, D> {
    async fn write(&self, data: &[u8]) -> Result<(), Error> {
        let mut line = self.line.lock().await;
        self.finish_transmit(&mut line).await?;
        self.settle_abandoned(&mut line).await?;
        let octets = u32::try_from(data.len()).unwrap_or(u32::MAX);
        // Pending before the switch, which may change the line even when it
        // reports an error: a drop from here on turns the driver off.
        line.pending = Some(Pending {
            written: tokio::time::Instant::now(),
            octets,
        });
        if let Err(error) = self.control.set_tx_mode() {
            // No write was attempted, so restoring RX cannot truncate output.
            self.release(&mut line)?;
            return Err(error);
        }
        let limit = io_limit(self.octet_time, octets, self.io_slack);
        let written = {
            // The driver has every octet once this ends, or never will:
            // either way the frame has left by its wire time from then.
            let _end = WriteEnd(&mut line);
            tokio::time::timeout(limit, self.inner.write(data)).await
        };
        let Ok(result) = written else {
            // Hung: what the write queued stays in the OS's buffer, and
            // goes nowhere while the driver is off.
            line.abandoned = line.pending;
            self.release(&mut line)?;
            return Err(timed_out("write", limit, TURNED_OFF));
        };
        // A failed write can still have queued bytes. Drain those before RX too.
        self.finish_transmit(&mut line).await?;
        result
    }

    async fn drain(&self) -> Result<(), Error> {
        let mut line = self.line.lock().await;
        self.finish_transmit(&mut line).await
    }

    async fn read(&self, buf: &mut [u8]) -> Result<usize, Error> {
        let mut line = self.line.lock().await;
        self.finish_transmit(&mut line).await?;
        self.inner.read(buf).await
    }

    /// The inner port's: whether the receiver hears the line while DE is
    /// asserted depends on how its enable is wired, which the inner port
    /// declares.
    fn echo(&self) -> Echo {
        self.inner.echo()
    }
}

#[cfg(any(feature = "serial-gpio", test))]
impl<S: SerialPort, D: DirectionControl> Drop for SoftwareDirection<S, D> {
    /// No later call can finish a pending frame and a drop can't wait for
    /// one, so the driver goes off now. This runs before the fields drop:
    /// before the GPIO line is released and the inner port closes.
    fn drop(&mut self) {
        if self.line.get_mut().pending.is_none() {
            return;
        }
        match self.control.set_rx_mode() {
            Ok(()) => {
                tracing::debug!("RS-485 driver turned off: port dropped with a frame pending")
            }
            Err(error) => tracing::warn!("RS-485 driver may be left on as the port drops: {error}"),
        }
    }
}

/// One octet's time on the line at `baud_rate`, as the MS/TP core reckons
/// it. Refused as [`MstpConfig::validate`](crate::mstp::MstpConfig::validate)
/// refuses it where Clause 9 timing can't use the rate.
#[cfg(any(feature = "serial-gpio", test))]
fn octet_time(baud_rate: u32) -> Result<std::time::Duration, Error> {
    let config = crate::mstp::MstpConfig {
        baud_rate,
        ..crate::mstp::MstpConfig::default()
    }
    .core_config()?;
    Ok(config.octet_time().into())
}

/// RS-485 direction control via a GPIO pin on the Linux GPIO character device.
///
/// Wraps any [`SerialPort`] implementation and toggles a GPIO pin for
/// DE/RE (Driver Enable / Receiver Enable) control around each write.
///
/// # Usage
///
/// ```no_run
/// use bacnet_transport::mstp_serial::{GpioDirectionPort, TokioSerialPort, SerialConfig};
///
/// let config = SerialConfig {
///     port_name: "/dev/ttyS0".into(),
///     baud_rate: 76800,
/// };
/// let serial = TokioSerialPort::open(&config).unwrap();
///
/// // Seeed Studio RS-485 Shield: GPIO18 on /dev/gpiochip0, active-high
/// let port =
///     GpioDirectionPort::new(serial, "/dev/gpiochip0", 18, true, config.baud_rate).unwrap();
/// ```
///
/// The pin is set to receive mode (DE deasserted) on creation, and back to
/// it after each write once the inner port's [`SerialPort::drain`]
/// confirms the frame has left. If the drain fails, or the inner port has
/// none, DE goes off once the frame's time on the wire at the baud rate,
/// plus 4 ms and the post-transmit delay, has passed since its write ended;
/// a failed drain's error is returned then. A write or a drain that takes
/// longer than the frame's wire time plus 4 ms plus 100 ms is given up: DE
/// goes off at once, the error is of kind `TimedOut`, and the
/// next frame waits, DE off, until a drain says the given-up octets have
/// left the OS's buffer. Dropping the port with a frame pending, as a
/// transport's stop or abort does, deasserts DE at once: the frame may be
/// cut short, but the trunk is not held. A write that is only cancelled
/// leaves DE asserted until the next read, write or drain finishes the
/// frame, or the port drops.
#[cfg(feature = "serial-gpio")]
pub struct GpioDirectionPort<S: SerialPort> {
    port: SoftwareDirection<S, GpioLine>,
}

/// The GPIO line wired to the transceiver's DE/RE.
#[cfg(feature = "serial-gpio")]
struct GpioLine {
    gpio: std::sync::Mutex<gpiocdev::Request>,
    line: u32,
    active_high: bool,
}

/// A GPIO failure as a transport error (#1833), of the OS error's kind where
/// the GPIO library keeps its code at the surface (opening the chip), and
/// `Other` where the code sits inside a uAPI call's error, whose type this
/// crate can't name.
#[cfg(feature = "serial-gpio")]
fn gpio_error(error: gpiocdev::Error, what: impl Into<String>) -> Error {
    let kind = match &error {
        gpiocdev::Error::Os(errno) if errno.0 != 0 => {
            std::io::Error::from_raw_os_error(errno.0).kind()
        }
        _ => std::io::ErrorKind::Other,
    };
    Error::Transport(context(std::io::Error::new(kind, error), what))
}

#[cfg(feature = "serial-gpio")]
impl<S: SerialPort> GpioDirectionPort<S> {
    /// Create a new GPIO direction-controlled serial port.
    ///
    /// # Parameters
    /// - `inner`: The underlying serial port for data I/O.
    /// - `gpio_chip`: Path to the GPIO chip device (e.g., "/dev/gpiochip0").
    /// - `line`: GPIO line number for DE/RE control (e.g., 18).
    /// - `active_high`: If true, GPIO HIGH enables the transmitter (most
    ///   common — MAX485 DE pin is active-high). If false, GPIO LOW enables TX.
    /// - `baud_rate`: The line's baud rate. It must match the rate the
    ///   serial port was opened at; nothing checks it yet (#2989). Frames
    ///   are timed at this rate: after a failed drain DE stays asserted for
    ///   the frame's time on the wire (plus a margin) and no longer, and a
    ///   write or drain is given that plus 100 ms before it is given up, so
    ///   a rate well above the port's can cut long frames short.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] for a `baud_rate` that
    /// [`MstpConfig::validate`](crate::mstp::MstpConfig::validate) refuses,
    /// before the line is requested; [`Error::Transport`] if the GPIO line
    /// can't be requested.
    pub fn new(
        inner: S,
        gpio_chip: &str,
        line: u32,
        active_high: bool,
        baud_rate: u32,
    ) -> Result<Self, Error> {
        Self::with_post_tx_delay(inner, gpio_chip, line, active_high, baud_rate, 0)
    }

    /// Create with an explicit post-TX delay in microseconds.
    ///
    /// After the inner port confirms transmit completion, the wrapper waits
    /// this additional transceiver guard interval before switching to RX.
    /// Zero adds no guard interval. This delay is not a substitute for drain
    /// and must fit the link's driver-release timing budget. It is added to
    /// the wait after a failed drain, and for an inner port without one,
    /// too. The other parameters and the errors are [`Self::new`]'s.
    pub fn with_post_tx_delay(
        inner: S,
        gpio_chip: &str,
        line: u32,
        active_high: bool,
        baud_rate: u32,
        post_tx_delay_us: u64,
    ) -> Result<Self, Error> {
        use gpiocdev::line::Value;

        let octet_time = octet_time(baud_rate)?;

        // Start in RX mode (DE deasserted).
        let rx_value = if active_high {
            Value::Inactive
        } else {
            Value::Active
        };

        let request = gpiocdev::Request::builder()
            .on_chip(gpio_chip)
            .with_line(line)
            .as_output(rx_value)
            .with_consumer("bacnet-mstp")
            .request()
            .map_err(|e| {
                gpio_error(
                    e,
                    format!("GPIO request failed for {gpio_chip} line {line}"),
                )
            })?;

        tracing::info!(
            "GPIO direction control: {gpio_chip} line {line} (active_high={active_high})"
        );

        let control = GpioLine {
            gpio: std::sync::Mutex::new(request),
            line,
            active_high,
        };
        Ok(Self {
            port: SoftwareDirection::new(
                inner,
                control,
                octet_time,
                std::time::Duration::from_micros(post_tx_delay_us),
            ),
        })
    }
}

#[cfg(feature = "serial-gpio")]
impl DirectionControl for GpioLine {
    /// Set the transceiver to transmit mode (DE asserted).
    fn set_tx_mode(&self) -> Result<(), Error> {
        use gpiocdev::line::Value;
        let value = if self.active_high {
            Value::Active
        } else {
            Value::Inactive
        };
        self.gpio
            .locked()
            .set_value(self.line, value)
            .map_err(|e| gpio_error(e, "GPIO set TX mode failed"))
    }

    /// Set the transceiver to receive mode (DE deasserted).
    fn set_rx_mode(&self) -> Result<(), Error> {
        use gpiocdev::line::Value;
        let value = if self.active_high {
            Value::Inactive
        } else {
            Value::Active
        };
        self.gpio
            .locked()
            .set_value(self.line, value)
            .map_err(|e| gpio_error(e, "GPIO set RX mode failed"))
    }
}

#[cfg(feature = "serial-gpio")]
impl<S: SerialPort> SerialPort for GpioDirectionPort<S> {
    async fn write(&self, data: &[u8]) -> Result<(), Error> {
        self.port.write(data).await
    }

    async fn drain(&self) -> Result<(), Error> {
        self.port.drain().await
    }

    async fn read(&self, buf: &mut [u8]) -> Result<usize, Error> {
        self.port.read(buf).await
    }

    fn echo(&self) -> Echo {
        self.port.echo()
    }
}

#[cfg(all(test, unix))]
mod monitor_tests;
#[cfg(test)]
mod release_tests;
#[cfg(test)]
mod tests;
