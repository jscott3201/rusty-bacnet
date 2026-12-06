//! The RS-485 driver goes off whatever ends the transport's use of a port
//! with software direction control (#2970), driven through the transport:
//! a stop, an abort or a drop of it while its send waits at each await, a
//! panic in the send, and a failed write or drain, in Tokio and in
//! dedicated-thread execution. The line is a fake GPIO line; the GPIO port,
//! which only Linux builds, runs the same `SoftwareDirection` over its pin.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Duration, Instant, timeout};

use super::*;
use crate::mstp::codec::{Frame, FrameType};
use crate::mstp::{LoopbackSerial, MstpConfig, MstpExecutionMode, MstpTransport};
use crate::port::{ReceivedNpdu, TransportPort};

/// A guard interval no test lives to see end: a driver that goes off while
/// one runs went off because the port dropped.
const GUARD: Duration = Duration::from_secs(3_600);

/// Bounds that only catch a hang; generous, as a dedicated thread can take
/// a while to start on a loaded runner (#1912).
const HANG: Duration = Duration::from_secs(10);

/// What the station's first send meets below the direction control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FirstSend {
    /// The write never returns.
    HeldInWrite,
    /// The drain never returns.
    HeldInDrain,
    /// The drain confirms the frame, and the guard interval runs.
    HeldInGuard,
    /// The drain fails, and the wait for the frame to leave runs.
    HeldAfterFailedDrain,
    /// The write panics.
    PanicInWrite,
    /// The drain panics.
    PanicInDrain,
    /// The write fails; the drain confirms what it queued.
    FailedWrite,
    /// The drain fails.
    FailedDrain,
}

/// How the test ends the transport's use of the port.
#[derive(Clone, Copy, Debug)]
enum Exit {
    Stop,
    Abort,
    Drop,
}

/// The fake GPIO line: each switch, on (`true`) or off, with its time.
struct FakeLine(watch::Sender<Vec<(bool, Instant)>>);

impl DirectionControl for FakeLine {
    fn set_tx_mode(&self) -> Result<(), Error> {
        self.0
            .send_modify(|switches| switches.push((true, Instant::now())));
        Ok(())
    }

    fn set_rx_mode(&self) -> Result<(), Error> {
        self.0
            .send_modify(|switches| switches.push((false, Instant::now())));
        Ok(())
    }
}

/// The line's switches so far, on or off.
fn states(switches: &watch::Receiver<Vec<(bool, Instant)>>) -> Vec<bool> {
    switches.borrow().iter().map(|(on, _)| *on).collect()
}

/// The station's serial port below the direction control: a loopback line
/// whose first send meets `send`. It says when the send gets there, and
/// the test learns of its drop when `_dropped` goes.
struct Below {
    inner: LoopbackSerial,
    send: FirstSend,
    reached: mpsc::UnboundedSender<()>,
    taken: AtomicBool,
    /// The length of the last write.
    octets: Arc<AtomicU32>,
    _dropped: oneshot::Sender<()>,
}

impl Below {
    /// Whether the first send meets this step, once.
    fn take(&self, steps: &[FirstSend]) -> bool {
        let take = steps.contains(&self.send) && !self.taken.swap(true, Ordering::SeqCst);
        if take {
            let _ = self.reached.send(());
        }
        take
    }
}

impl SerialPort for Below {
    async fn write(&self, data: &[u8]) -> Result<(), Error> {
        let octets = u32::try_from(data.len()).unwrap();
        self.octets.store(octets, Ordering::SeqCst);
        if self.take(&[
            FirstSend::HeldInWrite,
            FirstSend::PanicInWrite,
            FirstSend::FailedWrite,
        ]) {
            match self.send {
                FirstSend::PanicInWrite => panic!("a bug in the send path"),
                FirstSend::FailedWrite => {
                    return Err(Error::Transport(std::io::Error::other("write failed")));
                }
                _ => return std::future::pending().await,
            }
        }
        self.inner.write(data).await
    }

    async fn drain(&self) -> Result<(), Error> {
        let steps = [
            FirstSend::HeldInDrain,
            FirstSend::HeldInGuard,
            FirstSend::HeldAfterFailedDrain,
            FirstSend::PanicInDrain,
            FirstSend::FailedDrain,
        ];
        if self.take(&steps) {
            match self.send {
                FirstSend::PanicInDrain => panic!("a bug in the send path"),
                FirstSend::HeldInDrain => return std::future::pending().await,
                FirstSend::HeldInGuard => return Ok(()),
                _ => return Err(Error::Transport(std::io::Error::other("drain failed"))),
            }
        }
        self.inner.drain().await
    }

    async fn read(&self, buf: &mut [u8]) -> Result<usize, Error> {
        self.inner.read(buf).await
    }
}

type Port = SoftwareDirection<Below, FakeLine>;

/// A started station whose first send has met what the test set.
struct Station {
    transport: MstpTransport<Port>,
    switches: watch::Receiver<Vec<(bool, Instant)>>,
    /// The length of the station's last write.
    octets: Arc<AtomicU32>,
    dropped: oneshot::Receiver<()>,
    /// Kept open: a closed line would end the node by itself.
    _peer: LoopbackSerial,
    _npdus: mpsc::Receiver<ReceivedNpdu>,
}

/// Start a station in `mode` whose first send meets `send`, and answer
/// once that send got there. A poll for master to the station makes it send
/// at once.
async fn station(
    send: FirstSend,
    guard: Duration,
    slack: Duration,
    mode: MstpExecutionMode,
) -> Station {
    let (inner, peer) = LoopbackSerial::pair();
    let (reached_tx, mut reached) = mpsc::unbounded_channel();
    let (dropped_tx, dropped) = oneshot::channel();
    let (line, switches) = watch::channel(Vec::new());
    let config = MstpConfig::default();
    let octets = Arc::new(AtomicU32::new(0));
    let below = Below {
        inner,
        send,
        reached: reached_tx,
        taken: AtomicBool::new(false),
        octets: octets.clone(),
        _dropped: dropped_tx,
    };
    let octet = octet_time(config.baud_rate).unwrap();
    let mut port = SoftwareDirection::new(below, FakeLine(line), octet, guard);
    port.io_slack = slack;
    let mut poll = Vec::new();
    Frame::new(FrameType::POLL_FOR_MASTER, config.this_station, 7, &[])
        .encode_to_sink(&mut poll)
        .unwrap();
    peer.write(&poll).await.unwrap();
    let mut transport = MstpTransport::new(port, config).with_execution_mode(mode);
    let npdus = transport.start().await.unwrap();
    timeout(HANG, reached.recv())
        .await
        .expect("the station sent nothing")
        .unwrap();
    Station {
        transport,
        switches,
        octets,
        dropped,
        _peer: peer,
        _npdus: npdus,
    }
}

/// End the transport's use of the port as `exit` does, and wait for the
/// port to go; the line's switches then.
async fn end(station: Station, exit: Exit) -> Vec<bool> {
    let Station {
        transport,
        switches,
        dropped,
        _peer,
        _npdus,
        ..
    } = station;
    match exit {
        Exit::Stop => transport.stop().await.unwrap(),
        Exit::Abort => transport.abort(),
        Exit::Drop => drop(transport),
    }
    let _ = timeout(HANG, dropped)
        .await
        .expect("the port outlived the transport's end");
    states(&switches)
}

/// A stop, an abort or a drop of the transport while its send waits in the
/// write, the drain, the guard interval or the wait after a failed drain
/// turns the driver off as the port drops: not by the guard or the wait
/// running out, which take an hour here.
#[tokio::test(start_paused = true)]
async fn a_stop_abort_or_drop_during_a_send_turns_the_driver_off() {
    for send in [
        FirstSend::HeldInWrite,
        FirstSend::HeldInDrain,
        FirstSend::HeldInGuard,
        FirstSend::HeldAfterFailedDrain,
    ] {
        for exit in [Exit::Stop, Exit::Abort, Exit::Drop] {
            let station = station(send, GUARD, GUARD, MstpExecutionMode::Tokio).await;
            assert_eq!(
                states(&station.switches),
                [true],
                "{send:?}: driver off early"
            );
            let held = Instant::now();
            let switches = end(station, exit).await;
            assert_eq!(switches, [true, false], "{send:?} {exit:?}: driver left on");
            assert!(held.elapsed() < GUARD, "{send:?} {exit:?}");
        }
    }
}

/// The same with the node on a thread of its own, which ends the task on
/// that thread's runtime.
#[tokio::test]
async fn a_stop_abort_or_drop_on_a_dedicated_thread_turns_the_driver_off() {
    for send in [
        FirstSend::HeldInWrite,
        FirstSend::HeldInDrain,
        FirstSend::HeldInGuard,
        FirstSend::HeldAfterFailedDrain,
    ] {
        for exit in [Exit::Stop, Exit::Abort, Exit::Drop] {
            let mode = MstpExecutionMode::dedicated_thread();
            let station = station(send, GUARD, GUARD, mode).await;
            assert_eq!(
                states(&station.switches),
                [true],
                "{send:?}: driver off early"
            );
            let switches = end(station, exit).await;
            assert_eq!(switches, [true, false], "{send:?} {exit:?}: driver left on");
        }
    }
}

/// A panic in the send drops the port with the node's task, and the drop
/// turns the driver off.
#[tokio::test(start_paused = true)]
async fn a_panic_in_the_send_turns_the_driver_off() {
    for send in [FirstSend::PanicInWrite, FirstSend::PanicInDrain] {
        let Station {
            transport,
            switches,
            dropped,
            _peer,
            _npdus,
            ..
        } = station(send, GUARD, GUARD, MstpExecutionMode::Tokio).await;
        let _ = timeout(HANG, dropped)
            .await
            .expect("the port outlived the panic");
        assert_eq!(states(&switches), [true, false], "{send:?}: driver left on");
        transport.stop().await.unwrap();
    }
}

/// A failed write or drain turns the driver off without anything ending
/// the node: after a failed drain, once the frame's time on the wire and
/// the margin have passed; after a write or a drain that hangs, at its
/// limit. The node counts the error and runs on: its driver goes on again
/// for its next frame, after a hang once the given-up octets have drained.
#[tokio::test(start_paused = true)]
async fn a_failed_or_hung_write_or_drain_turns_the_driver_off_and_the_node_runs_on() {
    for send in [
        FirstSend::FailedWrite,
        FirstSend::FailedDrain,
        FirstSend::HeldInWrite,
        FirstSend::HeldInDrain,
    ] {
        let mode = MstpExecutionMode::Tokio;
        let mut station = station(send, Duration::ZERO, IO_LIMIT_SLACK, mode).await;
        timeout(
            HANG,
            station.switches.wait_for(|switches| switches.len() >= 2),
        )
        .await
        .expect("the driver stayed on")
        .unwrap();
        assert_eq!(states(&station.switches)[..2], [true, false], "{send:?}");
        let (on, off) = {
            let switches = station.switches.borrow();
            (switches[0].1, switches[1].1)
        };
        // Paused time: a write that returns does so at the instant the
        // driver went on, and a limit counts from then too.
        let octets = station.octets.load(Ordering::SeqCst);
        let octet = octet_time(MstpConfig::default().baud_rate).unwrap();
        let earliest = match send {
            FirstSend::FailedWrite => on,
            FirstSend::FailedDrain => on + octet * octets + UNDRAINED_MARGIN,
            _ => on + io_limit(octet, octets, IO_LIMIT_SLACK),
        };
        assert!(off >= earliest, "{send:?}: off early");
        // Tokio timers may round up a millisecond or two, no more.
        assert!(
            off < earliest + Duration::from_millis(5),
            "{send:?}: held too long"
        );
        let diagnostics = station.transport.diagnostics().snapshot();
        assert_eq!(diagnostics.serial_write_errors, 1, "{send:?}");
        // The core counts a hang as a timeout, a failure as an I/O error.
        let hung = matches!(send, FirstSend::HeldInWrite | FirstSend::HeldInDrain);
        let mac = &diagnostics.mac;
        assert_eq!(
            (mac.transmit_timeouts, mac.transmit_io_errors),
            if hung { (1, 0) } else { (0, 1) },
            "{send:?}"
        );
        station.transport.send_broadcast(&[1, 0]).await.unwrap();
        timeout(
            HANG,
            station.switches.wait_for(|switches| switches.len() >= 3),
        )
        .await
        .expect("the node sent nothing more")
        .unwrap();
        station.transport.stop().await.unwrap();
    }
}
