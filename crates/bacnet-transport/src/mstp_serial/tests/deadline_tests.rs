//! Where a frame's end isn't confirmed (#2970): a write or a drain that
//! hangs, an inner port without a drain, a drain that fails late, and a
//! write cancelled part way. Paused time throughout; a tick past each
//! bound allows for the timer rounding up.

use super::*;

/// One tick past a bound: Tokio timers may round up a millisecond.
const PAST: Duration = Duration::from_millis(2);

/// Just short of a bound.
const SHORT: Duration = Duration::from_micros(1);

fn assert_timed_out<T: std::fmt::Debug>(poll: Poll<Result<T, Error>>) {
    assert!(
        matches!(&poll, Poll::Ready(Err(Error::Transport(e))) if e.kind() == std::io::ErrorKind::TimedOut),
        "{poll:?}"
    );
}

fn assert_drain_failed<T: std::fmt::Debug>(poll: Poll<Result<T, Error>>) {
    assert!(
        matches!(&poll, Poll::Ready(Err(Error::Transport(e))) if e.to_string() == "drain failed"),
        "{poll:?}"
    );
}

/// The margin is the 4 ms the docs give, and a write or a drain is given
/// the frame's wire time plus the margin plus 100 ms.
#[test]
fn gpio_margin_and_limits_are_the_documented_ones() {
    let ms = Duration::from_millis;
    assert_eq!(UNDRAINED_MARGIN, ms(4));
    assert_eq!(IO_LIMIT_SLACK, ms(100));
    assert_eq!(io_limit(OCTET, 0, IO_LIMIT_SLACK), ms(104));
    assert_eq!(io_limit(OCTET, 3, IO_LIMIT_SLACK), ms(107));
    assert_eq!(io_limit(OCTET, 100, IO_LIMIT_SLACK), ms(204));
    // 501 octets at 9600 baud, 1042 µs each.
    let octet = octet_time(9_600).unwrap();
    assert_eq!(
        io_limit(octet, 501, IO_LIMIT_SLACK),
        Duration::from_micros(626_042)
    );
}

/// A drain that never returns is given up at the frame's limit: the driver
/// goes off then and not before, the error is `TimedOut`, and the frame is
/// given up as of then. The next frame's driver goes on only once a drain,
/// with it off, says the given-up octets have left.
#[tokio::test(start_paused = true)]
async fn gpio_a_hung_drain_turns_the_driver_off_at_its_limit() {
    let ms = Duration::from_millis;
    for (octets, limit) in [(3, ms(107)), (100, ms(204))] {
        let (port, line) = direction_port(MockSerial::new(false), Duration::ZERO);
        let frame = vec![0; octets];
        let on = Instant::now();
        {
            let mut write = pin!(port.write(&frame));
            assert!(poll_once(write.as_mut()).is_pending());
            advance(limit - SHORT).await;
            assert!(poll_once(write.as_mut()).is_pending());
            assert!(line.driving(), "{octets}: off before the limit");
            advance(PAST).await;
            assert_timed_out(poll_once(write.as_mut()));
        }
        let given_up = Instant::now();
        assert!(!line.driving(), "{octets}: left on");
        assert!(line.events.lock().unwrap().last().unwrap().1 >= on + limit);
        {
            let state = port.line.lock().await;
            assert!(state.pending.is_none());
            assert_eq!(state.abandoned.map(|frame| frame.written), Some(given_up));
        }
        port.inner.complete.add_permits(2);
        port.write(&[1]).await.unwrap();
        line.assert_events(&[
            Event::Tx,
            Event::WriteAccepted,
            Event::DrainStarted,
            Event::Rx,
            Event::DrainIdle,
            Event::TxComplete,
            Event::Tx,
            Event::WriteAccepted,
            Event::DrainStarted,
            Event::TxComplete,
            Event::Rx,
        ]);
        assert!(port.line.lock().await.abandoned.is_none());
    }
}

/// A write that never returns is given up at the frame's limit from the
/// driver going on. While a drain, the driver off, fails or runs out of
/// time, the next frame is refused and the driver stays off; once one
/// confirms, the frame goes.
#[tokio::test(start_paused = true)]
async fn gpio_a_hung_write_turns_the_driver_off_and_holds_the_next_frame() {
    let mut serial = MockSerial::new(false);
    serial.hold_write = Some(Semaphore::new(0));
    let (port, line) = direction_port(serial, Duration::ZERO);
    let limit = io_limit(OCTET, 3, IO_LIMIT_SLACK);
    {
        let mut write = pin!(port.write(&[1, 2, 3]));
        assert!(poll_once(write.as_mut()).is_pending());
        advance(limit - SHORT).await;
        assert!(poll_once(write.as_mut()).is_pending());
        assert!(line.driving(), "off before the limit");
        advance(PAST).await;
        assert_timed_out(poll_once(write.as_mut()));
    }
    assert!(!line.driving(), "left on");
    line.assert_events(&[Event::Tx, Event::WriteAccepted, Event::Rx]);

    port.inner.fail_drain.store(true, Ordering::SeqCst);
    assert_drain_failed(poll_once(pin!(port.write(&[4]))));
    port.inner.fail_drain.store(false, Ordering::SeqCst);
    {
        let mut write = pin!(port.write(&[4]));
        assert!(poll_once(write.as_mut()).is_pending());
        advance(limit + PAST).await;
        assert_timed_out(poll_once(write.as_mut()));
    }
    assert!(!line.driving(), "on for a refused frame");
    line.assert_events(&[
        Event::Tx,
        Event::WriteAccepted,
        Event::Rx,
        Event::DrainIdle,
        Event::DrainIdle,
    ]);

    port.inner.complete.add_permits(2);
    port.inner.hold_write.as_ref().unwrap().add_permits(1);
    port.write(&[4]).await.unwrap();
    line.assert_events(&[
        Event::Tx,
        Event::WriteAccepted,
        Event::Rx,
        Event::DrainIdle,
        Event::DrainIdle,
        Event::DrainIdle,
        Event::TxComplete,
        Event::Tx,
        Event::WriteAccepted,
        Event::DrainStarted,
        Event::TxComplete,
        Event::Rx,
    ]);
}

/// An inner port without a drain is timed by the wire: the driver goes off
/// once the frame's time on the wire, the margin and the guard interval
/// have passed since its write ended, and the write succeeds. The frame is
/// over then, so the port's own drain has nothing left to wait for.
#[tokio::test(start_paused = true)]
async fn gpio_without_a_drain_times_the_frame_by_the_wire() {
    let guard = Duration::from_millis(2);
    let mut serial = MockSerial::new(false);
    serial.no_drain = true;
    let (port, line) = direction_port(serial, guard);
    {
        let mut write = pin!(port.write(&[1, 2, 3]));
        assert!(poll_once(write.as_mut()).is_pending());
        advance(OCTET * 3 + UNDRAINED_MARGIN + guard - SHORT).await;
        assert!(poll_once(write.as_mut()).is_pending());
        assert!(line.driving(), "off before the frame can have left");
        advance(PAST).await;
        assert!(matches!(poll_once(write.as_mut()), Poll::Ready(Ok(()))));
    }
    assert!(!line.driving());
    port.drain().await.unwrap();
    line.assert_events(&[
        Event::Tx,
        Event::WriteAccepted,
        Event::DrainStarted,
        Event::Rx,
    ]);
}

/// Without a drain to ask, the frame after a given-up one waits, the
/// driver off, for the given-up frame's wire time and the margin from when
/// it was given up, not from when the next write began.
#[tokio::test(start_paused = true)]
async fn gpio_without_a_drain_waits_out_a_given_up_frame() {
    let mut serial = MockSerial::new(false);
    serial.no_drain = true;
    serial.hold_write = Some(Semaphore::new(0));
    let (port, line) = direction_port(serial, Duration::ZERO);
    {
        let mut write = pin!(port.write(&[1, 2, 3]));
        assert!(poll_once(write.as_mut()).is_pending());
        advance(io_limit(OCTET, 3, IO_LIMIT_SLACK) + PAST).await;
        assert_timed_out(poll_once(write.as_mut()));
    }
    let later = Duration::from_millis(3);
    advance(later).await;
    port.inner.hold_write.as_ref().unwrap().add_permits(1);
    let mut next = pin!(port.write(&[4]));
    assert!(poll_once(next.as_mut()).is_pending());
    advance(OCTET * 3 + UNDRAINED_MARGIN - later - SHORT).await;
    assert!(poll_once(next.as_mut()).is_pending());
    assert!(
        !line.driving(),
        "on while the given-up frame can still be queued"
    );
    advance(PAST).await;
    assert!(poll_once(next.as_mut()).is_pending());
    assert!(line.driving());
    advance(OCTET + UNDRAINED_MARGIN + PAST).await;
    assert!(matches!(poll_once(next.as_mut()), Poll::Ready(Ok(()))));
    line.assert_events(&[
        Event::Tx,
        Event::WriteAccepted,
        Event::Rx,
        Event::DrainIdle,
        Event::Tx,
        Event::WriteAccepted,
        Event::DrainStarted,
        Event::Rx,
    ]);
}

/// The wait after a failed drain counts from the write's end, not from the
/// failure: a drain that fails late doesn't add its own time to the hold.
#[tokio::test(start_paused = true)]
async fn gpio_a_drain_that_fails_late_releases_at_the_frames_end() {
    let mut serial = MockSerial::new(false);
    serial.drain_takes = Duration::from_millis(5);
    serial.fail_drain.store(true, Ordering::SeqCst);
    let (port, line) = direction_port(serial, Duration::ZERO);
    let mut write = pin!(port.write(&[1, 2, 3]));
    assert!(poll_once(write.as_mut()).is_pending());
    advance(OCTET * 3 + UNDRAINED_MARGIN - SHORT).await;
    assert!(poll_once(write.as_mut()).is_pending());
    assert!(line.driving(), "off before the frame can have left");
    advance(PAST).await;
    assert_drain_failed(poll_once(write.as_mut()));
    assert!(!line.driving(), "held for the drain's time again");
}

/// A write cancelled before it returned counts its frame from the
/// cancellation, since it could queue octets until it was dropped: a later
/// failed drain holds the driver for the frame's wire time and the margin
/// from then, not from the write's start.
#[tokio::test(start_paused = true)]
async fn gpio_a_cancelled_write_counts_the_frame_from_its_cancellation() {
    let mut serial = MockSerial::new(false);
    serial.hold_write = Some(Semaphore::new(0));
    serial.fail_drain.store(true, Ordering::SeqCst);
    let (port, line) = direction_port(serial, Duration::ZERO);
    {
        let mut write = pin!(port.write(&[1, 2, 3]));
        assert!(poll_once(write.as_mut()).is_pending());
        advance(Duration::from_millis(50)).await;
        assert!(poll_once(write.as_mut()).is_pending());
    }
    assert!(line.driving());
    let mut buf = [0];
    let mut read = pin!(port.read(&mut buf));
    assert!(poll_once(read.as_mut()).is_pending());
    advance(OCTET * 3 + UNDRAINED_MARGIN - SHORT).await;
    assert!(poll_once(read.as_mut()).is_pending());
    assert!(line.driving(), "off before the frame can have left");
    advance(PAST).await;
    assert_drain_failed(poll_once(read.as_mut()));
    assert!(!line.driving());
}
