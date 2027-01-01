use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Waker};

use tokio::sync::Semaphore;
use tokio::time::{Duration, Instant, advance};

use super::*;

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Tx,
    WriteAccepted,
    DrainStarted,
    /// A drain began with the driver off: one for a frame given up on.
    DrainIdle,
    TxComplete,
    Rx,
    Read,
}

#[derive(Default)]
struct MockDirection {
    events: std::sync::Mutex<Vec<(Event, Instant)>>,
    tx: AtomicBool,
    fail_tx: AtomicBool,
    fail_rx: AtomicBool,
}

impl MockDirection {
    fn record(&self, event: Event) {
        self.events.lock().unwrap().push((event, Instant::now()));
    }

    fn assert_events(&self, expected: &[Event]) {
        let events = self.events.lock().unwrap();
        assert_eq!(
            events.iter().map(|(e, _)| e).collect::<Vec<_>>(),
            expected.iter().collect::<Vec<_>>()
        );
    }

    fn driving(&self) -> bool {
        self.tx.load(Ordering::SeqCst)
    }
}

impl DirectionControl for MockDirection {
    fn set_tx_mode(&self) -> Result<(), Error> {
        self.tx.store(true, Ordering::SeqCst);
        self.record(Event::Tx);
        if self.fail_tx.load(Ordering::SeqCst) {
            return Err(Error::Transport(std::io::Error::other("set TX failed")));
        }
        Ok(())
    }

    fn set_rx_mode(&self) -> Result<(), Error> {
        if self.fail_rx.load(Ordering::SeqCst) {
            return Err(Error::Transport(std::io::Error::other("set RX failed")));
        }
        self.tx.store(false, Ordering::SeqCst);
        self.record(Event::Rx);
        Ok(())
    }
}

/// A line the test keeps a handle on while the port owns it.
impl<T: DirectionControl> DirectionControl for Arc<T> {
    fn set_tx_mode(&self) -> Result<(), Error> {
        (**self).set_tx_mode()
    }

    fn set_rx_mode(&self) -> Result<(), Error> {
        (**self).set_rx_mode()
    }
}

struct MockSerial {
    direction: Arc<MockDirection>,
    complete: Semaphore,
    /// Holds each write until a permit is added, when set.
    hold_write: Option<Semaphore>,
    fail_write: bool,
    fail_drain: AtomicBool,
    /// How long a failing drain takes to fail.
    drain_takes: Duration,
    /// Fail drains as a port without one does.
    no_drain: bool,
}

impl MockSerial {
    fn new(fail_write: bool) -> Self {
        Self {
            direction: Arc::new(MockDirection::default()),
            complete: Semaphore::new(0),
            hold_write: None,
            fail_write,
            fail_drain: AtomicBool::new(false),
            drain_takes: Duration::ZERO,
            no_drain: false,
        }
    }
}

impl SerialPort for MockSerial {
    async fn write(&self, _data: &[u8]) -> Result<(), Error> {
        assert!(self.direction.driving());
        self.direction.record(Event::WriteAccepted);
        if let Some(hold) = &self.hold_write {
            hold.acquire().await.unwrap().forget();
        }
        if self.fail_write {
            Err(Error::Transport(std::io::Error::other(
                "partial write failed",
            )))
        } else {
            Ok(())
        }
    }

    async fn drain(&self) -> Result<(), Error> {
        self.direction.record(if self.direction.driving() {
            Event::DrainStarted
        } else {
            Event::DrainIdle
        });
        if self.no_drain {
            return Err(Error::Transport(std::io::ErrorKind::Unsupported.into()));
        }
        if self.fail_drain.load(Ordering::SeqCst) {
            if !self.drain_takes.is_zero() {
                tokio::time::sleep(self.drain_takes).await;
            }
            return Err(Error::Transport(std::io::Error::other("drain failed")));
        }
        self.complete.acquire().await.unwrap().forget();
        self.direction.record(Event::TxComplete);
        Ok(())
    }

    async fn read(&self, buf: &mut [u8]) -> Result<usize, Error> {
        assert!(!self.direction.driving());
        self.direction.record(Event::Read);
        buf[0] = 42;
        Ok(1)
    }
}

/// One octet's time on the line in these tests.
const OCTET: Duration = Duration::from_millis(1);

type TestPort = SoftwareDirection<MockSerial, Arc<MockDirection>>;

/// A software-direction port over `serial` with the guard interval `guard`,
/// and its line.
fn direction_port(serial: MockSerial, guard: Duration) -> (TestPort, Arc<MockDirection>) {
    let line = serial.direction.clone();
    (
        SoftwareDirection::new(serial, line.clone(), OCTET, guard),
        line,
    )
}

fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

#[tokio::test(start_paused = true)]
async fn gpio_holds_de_until_tx_complete_then_starts_guard_interval() {
    for guard_us in [0, 2_000] {
        let (port, line) = direction_port(MockSerial::new(false), Duration::from_micros(guard_us));
        let mut write = pin!(port.write(&[1, 2, 3]));
        assert!(poll_once(write.as_mut()).is_pending());
        line.assert_events(&[Event::Tx, Event::WriteAccepted, Event::DrainStarted]);

        // Even a long delay after driver acceptance, short of the limit,
        // does not establish completion.
        advance(io_limit(OCTET, 3, IO_LIMIT_SLACK) - Duration::from_millis(2)).await;
        assert!(poll_once(write.as_mut()).is_pending());
        assert!(line.driving());
        port.inner.complete.add_permits(1);
        let completed_at = Instant::now();
        if guard_us > 0 {
            assert!(poll_once(write.as_mut()).is_pending());
            advance(Duration::from_micros(guard_us - 1)).await;
            assert!(poll_once(write.as_mut()).is_pending());
            assert!(line.driving());
            // Tokio timers may round up; lower-bound safety is the invariant.
            advance(Duration::from_millis(2)).await;
        }
        assert!(matches!(poll_once(write.as_mut()), Poll::Ready(Ok(()))));
        line.assert_events(&[
            Event::Tx,
            Event::WriteAccepted,
            Event::DrainStarted,
            Event::TxComplete,
            Event::Rx,
        ]);
        let events = line.events.lock().unwrap();
        assert!(events.last().unwrap().1 >= completed_at + Duration::from_micros(guard_us));
    }
}

#[tokio::test]
async fn gpio_partial_write_error_drains_before_restoring_rx() {
    let (port, line) = direction_port(MockSerial::new(true), Duration::ZERO);
    let mut write = pin!(port.write(&[1]));
    assert!(poll_once(write.as_mut()).is_pending());
    assert!(line.driving());
    port.inner.complete.add_permits(1);
    assert!(
        matches!(poll_once(write.as_mut()), Poll::Ready(Err(Error::Transport(e))) if e.to_string() == "partial write failed")
    );
    line.assert_events(&[
        Event::Tx,
        Event::WriteAccepted,
        Event::DrainStarted,
        Event::TxComplete,
        Event::Rx,
    ]);
}

/// A failed drain leaves completion unknown: DE stays asserted for the
/// frame's time on the wire from its write's return, plus the margin and
/// the guard interval, then goes off, and the drain's error is returned.
/// The frame is over then, so a read doesn't drain it again (#2970).
#[tokio::test(start_paused = true)]
async fn gpio_failed_drain_deasserts_de_once_the_frame_can_have_left() {
    for (fail_write, guard_us) in [(false, 0), (false, 2_000), (true, 0)] {
        let guard = Duration::from_micros(guard_us);
        let (port, line) = direction_port(MockSerial::new(fail_write), guard);
        port.inner.fail_drain.store(true, Ordering::SeqCst);
        let written = Instant::now();
        let mut write = pin!(port.write(&[1, 2, 3]));
        assert!(poll_once(write.as_mut()).is_pending());
        let hold = OCTET * 3 + UNDRAINED_MARGIN + guard;
        advance(hold - Duration::from_micros(1)).await;
        assert!(poll_once(write.as_mut()).is_pending());
        assert!(line.driving());
        // Tokio timers may round up; lower-bound safety is the invariant.
        advance(Duration::from_millis(2)).await;
        assert!(
            matches!(poll_once(write.as_mut()), Poll::Ready(Err(Error::Transport(e))) if e.to_string() == "drain failed")
        );
        assert!(!line.driving());
        line.assert_events(&[
            Event::Tx,
            Event::WriteAccepted,
            Event::DrainStarted,
            Event::Rx,
        ]);
        assert!(line.events.lock().unwrap().last().unwrap().1 >= written + hold);
        assert_eq!(port.read(&mut [0]).await.unwrap(), 1);
        line.assert_events(&[
            Event::Tx,
            Event::WriteAccepted,
            Event::DrainStarted,
            Event::Rx,
            Event::Read,
        ]);
    }
}

/// The wait after a failed drain counts from the write's return: a write
/// the driver took slowly may still have the whole frame queued then.
#[tokio::test(start_paused = true)]
async fn gpio_failed_drain_counts_the_frame_from_its_writes_return() {
    let mut serial = MockSerial::new(false);
    serial.hold_write = Some(Semaphore::new(0));
    serial.fail_drain.store(true, Ordering::SeqCst);
    let (port, line) = direction_port(serial, Duration::ZERO);
    let mut write = pin!(port.write(&[1, 2, 3]));
    assert!(poll_once(write.as_mut()).is_pending());
    advance(Duration::from_millis(50)).await;
    port.inner.hold_write.as_ref().unwrap().add_permits(1);
    assert!(poll_once(write.as_mut()).is_pending());
    let hold = OCTET * 3 + UNDRAINED_MARGIN;
    advance(hold - Duration::from_micros(1)).await;
    assert!(poll_once(write.as_mut()).is_pending());
    assert!(line.driving());
    advance(Duration::from_millis(2)).await;
    assert!(matches!(poll_once(write.as_mut()), Poll::Ready(Err(_))));
    assert!(!line.driving());
}

#[tokio::test]
async fn gpio_cancelled_drain_is_recovered_before_reading() {
    let (port, line) = direction_port(MockSerial::new(false), Duration::ZERO);
    {
        let mut write = pin!(port.write(&[1]));
        assert!(poll_once(write.as_mut()).is_pending());
    }
    assert!(line.driving());
    port.inner.complete.add_permits(1);
    let mut buf = [0];
    assert_eq!(port.read(&mut buf).await.unwrap(), 1);
    line.assert_events(&[
        Event::Tx,
        Event::WriteAccepted,
        Event::DrainStarted,
        Event::DrainStarted,
        Event::TxComplete,
        Event::Rx,
        Event::Read,
    ]);
}

#[tokio::test]
async fn gpio_serializes_concurrent_writes_through_drain() {
    let (port, line) = direction_port(MockSerial::new(false), Duration::ZERO);
    let mut first = pin!(port.write(&[1]));
    let mut second = pin!(port.write(&[2]));
    assert!(poll_once(first.as_mut()).is_pending());
    assert!(poll_once(second.as_mut()).is_pending());
    line.assert_events(&[Event::Tx, Event::WriteAccepted, Event::DrainStarted]);
    port.inner.complete.add_permits(1);
    assert!(matches!(poll_once(first.as_mut()), Poll::Ready(Ok(()))));
    assert!(poll_once(second.as_mut()).is_pending());
    assert!(line.driving());
    port.inner.complete.add_permits(1);
    assert!(matches!(poll_once(second.as_mut()), Poll::Ready(Ok(()))));
    line.assert_events(&[
        Event::Tx,
        Event::WriteAccepted,
        Event::DrainStarted,
        Event::TxComplete,
        Event::Rx,
        Event::Tx,
        Event::WriteAccepted,
        Event::DrainStarted,
        Event::TxComplete,
        Event::Rx,
    ]);
}

#[tokio::test]
async fn gpio_direction_errors_are_reported_and_recoverable() {
    let (port, line) = direction_port(MockSerial::new(false), Duration::ZERO);
    line.fail_tx.store(true, Ordering::SeqCst);
    assert!(
        matches!(port.write(&[1]).await, Err(Error::Transport(e)) if e.to_string() == "set TX failed")
    );
    line.assert_events(&[Event::Tx, Event::Rx]);

    line.fail_tx.store(false, Ordering::SeqCst);
    line.fail_rx.store(true, Ordering::SeqCst);
    port.inner.complete.add_permits(1);
    assert!(
        matches!(port.write(&[1]).await, Err(Error::Transport(e)) if e.to_string() == "set RX failed")
    );
    assert!(line.driving());
    line.fail_rx.store(false, Ordering::SeqCst);
    port.inner.complete.add_permits(1);
    port.read(&mut [0]).await.unwrap();
    assert!(!line.driving());
}

/// A port dropped with a frame pending, at any await of its write, turns
/// the driver off: no later call would, and a drop can't wait (#2970). One
/// dropped idle leaves the line alone.
#[tokio::test(start_paused = true)]
async fn gpio_drop_with_a_frame_pending_deasserts_de() {
    #[derive(Debug, Clone, Copy)]
    enum At {
        Write,
        Drain,
        Guard,
        FailedDrain,
    }
    for at in [At::Write, At::Drain, At::Guard, At::FailedDrain] {
        let mut serial = MockSerial::new(false);
        if let At::Write = at {
            serial.hold_write = Some(Semaphore::new(0));
        }
        serial
            .fail_drain
            .store(matches!(at, At::FailedDrain), Ordering::SeqCst);
        let guard = Duration::from_secs(3_600);
        let (port, line) = direction_port(serial, guard);
        if let At::Guard = at {
            port.inner.complete.add_permits(1);
        }
        {
            let mut write = pin!(port.write(&[1, 2, 3]));
            assert!(poll_once(write.as_mut()).is_pending(), "{at:?}");
        }
        // Cancelling the write alone leaves the frame to the next call.
        assert!(line.driving(), "{at:?}");
        drop(port);
        assert!(!line.driving(), "{at:?}: the driver was left on");
        assert_eq!(line.events.lock().unwrap().last().unwrap().0, Event::Rx);
    }

    let (port, line) = direction_port(MockSerial::new(false), Duration::ZERO);
    port.inner.complete.add_permits(1);
    port.write(&[1]).await.unwrap();
    drop(port);
    line.assert_events(&[
        Event::Tx,
        Event::WriteAccepted,
        Event::DrainStarted,
        Event::TxComplete,
        Event::Rx,
    ]);
}

/// A drop tries again to turn off a driver a failed switch left on, after
/// a frame or after a switch to transmit that failed but may have changed
/// the line; one that fails again is logged, not a panic.
#[tokio::test]
async fn gpio_drop_retries_a_failed_switch_to_receive() {
    for (tx_fails, fails_again) in [(false, false), (false, true), (true, false)] {
        let (port, line) = direction_port(MockSerial::new(false), Duration::ZERO);
        line.fail_tx.store(tx_fails, Ordering::SeqCst);
        line.fail_rx.store(true, Ordering::SeqCst);
        port.inner.complete.add_permits(1);
        assert!(port.write(&[1]).await.is_err());
        assert!(line.driving());
        line.fail_rx.store(fails_again, Ordering::SeqCst);
        drop(port);
        assert_eq!(line.driving(), fails_again, "{tx_fails} {fails_again}");
    }
}

/// The octet time a GPIO port holds a failed drain by is the core's, and
/// a rate the transport refuses is refused here too.
#[test]
fn gpio_octet_time_is_the_cores() {
    let ten_bits = |baud: u64| Duration::from_micros((10_000_000_u64).div_ceil(baud));
    for baud in crate::mstp::STANDARD_BAUD_RATES {
        assert_eq!(octet_time(baud).unwrap(), ten_bits(baud.into()), "{baud}");
    }
    for baud in [0, 1_200] {
        let error = octet_time(baud).unwrap_err();
        assert!(matches!(error, Error::InvalidConfig(_)), "{error:?}");
        assert!(error.to_string().contains("baud_rate"), "{error}");
    }
}

#[tokio::test]
async fn custom_backend_without_drain_never_claims_tx_complete() {
    /// A backend that leaves `drain` at the trait's default.
    struct NoDrain;
    impl SerialPort for NoDrain {
        async fn write(&self, _data: &[u8]) -> Result<(), Error> {
            Ok(())
        }
        async fn read(&self, _buf: &mut [u8]) -> Result<usize, Error> {
            Ok(0)
        }
    }
    assert!(matches!(NoDrain.drain().await,
        Err(Error::Transport(e)) if e.kind() == std::io::ErrorKind::Unsupported));
}

/// A port without its inner port's drain, timed by the wire instead.
#[cfg(unix)]
struct WithoutDrain<S>(S);

#[cfg(unix)]
impl<S: SerialPort> SerialPort for WithoutDrain<S> {
    async fn write(&self, data: &[u8]) -> Result<(), Error> {
        self.0.write(data).await
    }

    async fn read(&self, buf: &mut [u8]) -> Result<usize, Error> {
        self.0.read(buf).await
    }

    fn echo(&self) -> Echo {
        self.0.echo()
    }
}

/// A native port declared with an echo, on a line that returns every
/// octet: the station drops its own polls and keeps polling address after
/// address. Had its poll echo reached the core, POLL_FOR_MASTER would have
/// taken it for an unexpected frame and stopped (Clause 9.5.6.8). The
/// station's drain is left out: on a pseudo-terminal pair, `tcdrain` can
/// wait for the peer's echo to be read, which only happens after it.
#[cfg(unix)]
#[tokio::test]
async fn unix_serial_with_echo_drops_its_own_frames() {
    use crate::mstp::codec::{FrameType, decode_frame};
    use crate::mstp::{MstpConfig, MstpTransport};
    use crate::port::TransportPort;

    let (stream, peer) = SerialStream::pair().unwrap();
    let serial = TokioSerialPort {
        inner: Arc::new(Mutex::new(stream)),
        echo: Echo::None,
    }
    .with_echo(Echo::full());
    assert_eq!(serial.echo(), Echo::full());
    let config = MstpConfig {
        this_station: 3,
        max_master: 7,
        max_info_frames: 1,
        baud_rate: 38_400,
        ..MstpConfig::default()
    };
    let mut transport = MstpTransport::new(WithoutDrain(serial), config);
    let diagnostics = transport.diagnostics();
    let _npdus = transport.start().await.unwrap();
    let (mut from_station, mut to_station) = tokio::io::split(peer);
    let mut polls = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut buf = [0u8; 64];
        let mut pending = Vec::new();
        while polls.len() < 3 {
            let count = from_station.read(&mut buf).await.unwrap();
            // The line returns what the station sent, as its transceiver would.
            to_station.write_all(&buf[..count]).await.unwrap();
            pending.extend_from_slice(&buf[..count]);
            while let Ok((frame, consumed)) = decode_frame(&pending) {
                polls.push((frame.header.frame_type, frame.header.destination));
                pending.drain(..consumed);
            }
        }
    })
    .await
    .expect("the station stopped polling");
    assert_eq!(
        polls,
        [
            (FrameType::POLL_FOR_MASTER, 4),
            (FrameType::POLL_FOR_MASTER, 5),
            (FrameType::POLL_FOR_MASTER, 6)
        ]
    );
    let counts = diagnostics.snapshot();
    assert_eq!(counts.mac.own_address_frames, 0);
    assert_eq!(counts.mac.parser_errors, 0);
    transport.stop().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn unix_serial_drain_uses_the_native_backend() {
    let (stream, mut peer) = SerialStream::pair().unwrap();
    let serial = TokioSerialPort {
        inner: Arc::new(Mutex::new(stream)),
        echo: Echo::None,
    };
    serial.write(&[1, 2, 3]).await.unwrap();
    serial.drain().await.unwrap();
    let mut received = [0; 3];
    peer.read_exact(&mut received).await.unwrap();
    assert_eq!(received, [1, 2, 3]);
    // A pseudo-terminal exercises the syscall path, not physical UART timing.
}

#[cfg(unix)]
#[tokio::test]
async fn native_serial_execution_modes_share_host_timing_harness() {
    use crate::mstp::{MstpExecutionMode, execution_tests::execution_timing_harness};

    // Native pseudo-terminals exercise the backend used for UART and USB ports;
    // split reads model host chunking, not physical RS-485 timing.
    for baud in [9600, 38400, 76800] {
        for chunked in [false, true] {
            for software_direction in [false, true] {
                let mut baseline = None;
                for mode in [
                    MstpExecutionMode::Tokio,
                    MstpExecutionMode::dedicated_thread(),
                ] {
                    let (stream, peer) = SerialStream::pair().unwrap();
                    let serial = TokioSerialPort {
                        inner: Arc::new(Mutex::new(stream)),
                        echo: Echo::None,
                    };
                    let peer = TokioSerialPort {
                        inner: Arc::new(Mutex::new(peer)),
                        echo: Echo::None,
                    };
                    let wire = if software_direction {
                        // Exercise the existing software-direction/drain boundary
                        // with native I/O, without requiring a physical GPIO line.
                        let mut serial = SoftwareDirection::new(
                            serial,
                            MockDirection::default(),
                            octet_time(baud).unwrap(),
                            Duration::ZERO,
                        );
                        // Real time on a loaded runner: no frame is given up.
                        serial.io_slack = Duration::from_secs(10);
                        execution_timing_harness(serial, peer, Some(mode), baud, chunked).await
                    } else {
                        execution_timing_harness(serial, peer, Some(mode), baud, chunked).await
                    };
                    match &baseline {
                        None => baseline = Some(wire),
                        Some(expected) => assert_eq!(&wire, expected),
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockedIo {
    Read,
    Write,
    Drain,
}

struct GatedSerial {
    inner: crate::mstp::LoopbackSerial,
    operation: BlockedIo,
    entered: tokio::sync::mpsc::UnboundedSender<std::thread::ThreadId>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    blocked_once: AtomicBool,
}

impl GatedSerial {
    fn block(&self, operation: BlockedIo) {
        if operation == self.operation && !self.blocked_once.swap(true, Ordering::SeqCst) {
            self.entered.send(std::thread::current().id()).unwrap();
            // A finite guard makes accidental execution on the app thread fail
            // the test instead of deadlocking the test runner indefinitely.
            // It is generous (#1912): on the dedicated thread it also spans
            // the test's own steps up to the release, which a loaded runner
            // can stretch.
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }
    }
}

impl SerialPort for GatedSerial {
    async fn read(&self, buf: &mut [u8]) -> Result<usize, Error> {
        self.block(BlockedIo::Read);
        self.inner.read(buf).await
    }

    async fn write(&self, data: &[u8]) -> Result<(), Error> {
        self.block(BlockedIo::Write);
        self.inner.write(data).await
    }

    async fn drain(&self) -> Result<(), Error> {
        self.block(BlockedIo::Drain);
        self.inner.drain().await
    }
}

#[tokio::test]
async fn dedicated_blocking_io_keeps_app_responsive_and_stop_waits_for_release() {
    use crate::mstp::codec::{Frame, FrameType};
    use crate::mstp::{LoopbackSerial, MstpConfig, MstpExecutionMode, MstpTransport};
    use crate::port::TransportPort;

    for operation in [BlockedIo::Read, BlockedIo::Write, BlockedIo::Drain] {
        let (inner, peer) = LoopbackSerial::pair();
        let (entered, mut events) = tokio::sync::mpsc::unbounded_channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let line = Arc::new(MockDirection::default());
        let gated = GatedSerial {
            inner,
            operation,
            entered,
            release: std::sync::Mutex::new(blocked),
            blocked_once: AtomicBool::new(false),
        };
        let mut serial = SoftwareDirection::new(
            gated,
            line.clone(),
            octet_time(9_600).unwrap(),
            Duration::ZERO,
        );
        // The gate holds the I/O past the limit; this isn't a hang.
        serial.io_slack = Duration::from_secs(60);
        let mut incoming = Vec::new();
        Frame::new(FrameType::POLL_FOR_MASTER, 0, 7, &[])
            .encode_to_sink(&mut incoming)
            .unwrap();
        peer.write(&incoming).await.unwrap();
        let mut transport = MstpTransport::new(serial, MstpConfig::default())
            .with_execution_mode(MstpExecutionMode::dedicated_thread());
        let _npdus = transport.start().await.unwrap();
        // These bounds only catch a hang, so they are generous (#1912): a
        // loaded runner can take over a second to spawn and schedule the I/O
        // thread. nextest's slow-timeout stays the backstop.
        let thread = tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_ne!(thread, std::thread::current().id());
        transport.send_broadcast(&[1, 0]).await.unwrap();
        {
            let stop = transport.stop();
            tokio::pin!(stop);
            // The short window is the claim, not a hang guard: stop must
            // still be pending while the I/O is gated. Load can only make a
            // broken stop slip past it, never fail a correct one.
            tokio::select! {
                _ = &mut stop => panic!("stop completed while backend I/O was blocked"),
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
            // The app's current-thread runtime made progress while MAC I/O blocked.
            release.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(10), stop)
                .await
                .unwrap()
                .unwrap();
        }
        // The queue went with the task; a send after stop is refused.
        assert!(transport.send_broadcast(&[1, 0]).await.is_err());
        // The port went with it, its driver off (#2970).
        assert!(!line.driving(), "{operation:?}");
    }
}

#[test]
fn available_ports_lists_device_names() {
    match available_ports() {
        Ok(ports) => {
            for name in &ports {
                assert!(!name.is_empty());
                #[cfg(unix)]
                assert!(name.starts_with("/dev/"), "{name}");
            }
        }
        // Only a system without sysfs's tty class may fail to list, as an
        // operating system error.
        Err(error) => {
            assert!(
                cfg!(target_os = "linux") && !std::path::Path::new("/sys/class/tty").is_dir(),
                "{error}"
            );
            assert!(
                matches!(&error, Error::Transport(io) if io.kind() == std::io::ErrorKind::NotFound),
                "{error:?}"
            );
            assert!(error.to_string().contains("/sys/class/tty"), "{error}");
        }
    }
}

/// A port that can't be opened is a transport error of the failure's kind,
/// whose text names the port and then gives the operating system's reason
/// (#1833).
#[tokio::test]
async fn a_port_that_does_not_open_is_a_transport_error_naming_it() {
    let path = std::env::temp_dir()
        .join("rusty-bacnet-missing-serial")
        .join("serial");
    let port_name = path.to_string_lossy().into_owned();
    let config = SerialConfig {
        port_name: port_name.clone(),
        baud_rate: 38_400,
    };
    let Err(error) = TokioSerialPort::open(&config) else {
        panic!("{port_name} opened");
    };
    let Error::Transport(io) = &error else {
        panic!("{error:?}");
    };
    // `NotFound` everywhere: the serial library's conversion keeps Unix's
    // ENOENT, and makes Windows' path-not-found (no device to it) the same.
    assert_eq!(io.kind(), std::io::ErrorKind::NotFound, "{io}");
    let text = io.to_string();
    assert!(
        text.starts_with(&format!("Serial open failed for {port_name}: ")),
        "{text}"
    );
}

/// A GPIO failure is a transport error of the OS error's kind where the
/// GPIO library keeps the code, and `Other` where it doesn't (#1833).
#[cfg(feature = "serial-gpio")]
#[test]
fn a_gpio_failure_keeps_the_os_errors_kind() {
    let denied = gpiocdev::Error::from(std::io::Error::from_raw_os_error(libc::EACCES));
    let none = gpiocdev::Error::NoGpioChips();
    for (error, kind) in [
        (denied, std::io::ErrorKind::PermissionDenied),
        (none, std::io::ErrorKind::Other),
    ] {
        let Error::Transport(io) = gpio_error(error, "GPIO request failed") else {
            panic!("not a transport error");
        };
        assert_eq!(io.kind(), kind, "{io}");
        assert!(io.to_string().starts_with("GPIO request failed: "), "{io}");
    }
}

mod deadline_tests;
