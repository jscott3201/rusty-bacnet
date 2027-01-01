//! The clock rule (#2999) on the event path: `reporter_clock_tests` has the
//! COV entry points.

use super::*;
use bacnet_types::enums::EventState;

/// `seconds` after [`T0`], when the first sweep ran.
fn at(seconds: u64) -> Instant {
    ms(seconds * 1_000)
}

/// An event-path device that sweeps every `sweep` seconds.
fn sweeping(sweep: u64) -> Device {
    device(
        OutboxLimits::default(),
        0,
        vec![address_destination(false)],
        sweep,
    )
}

/// `acknowledge_local`: stamped early it leaves a look owed at the latest
/// time where it was, and its own `now` is a latest time the calls after it
/// can't go back behind.
#[test]
fn a_local_acknowledgement_stamped_early_moves_no_deadline_back() {
    let mut device = sweeping(1_000);
    for object in [alarm(), alarm2()] {
        device.raise(object, at(50));
        assert!(device.pop(at(50)).is_some(), "the transition");
    }
    device.subscribe(1, true, at(100));
    let (sent, _) = device.pop(at(100)).unwrap();
    assert!(device.ack(sent.invoke_id.unwrap(), at(100)));
    assert_eq!(device.reporter.next_deadline(), Some(at(100)), "a look");

    let mut acknowledge = |object, now| {
        let state = EventState::HIGH_LIMIT;
        device
            .reporter
            .acknowledge_local(&mut device.db, object, state, now)
            .unwrap();
        device.reporter.next_deadline()
    };
    assert_eq!(acknowledge(alarm(), at(0)), Some(at(100)));
    assert_eq!(acknowledge(alarm2(), at(105)), Some(at(105)));
    let (_, apdu) = device.pop(at(105)).expect("the acknowledgement");
    assert!(is_event(&apdu), "{apdu:?}");
}

/// `on_deadline`: a sweep due by the latest time runs though the stamp is
/// before it, and the next is a period after the latest time.
#[test]
fn a_deadline_call_stamped_early_sweeps_at_the_latest_time() {
    let mut device = sweeping(10);
    assert!(device.pop(at(25)).is_none());
    assert_eq!(device.reporter.next_deadline(), Some(at(10)));
    device
        .reporter
        .on_deadline(&mut device.db, &mut device.ids, at(5));
    assert_eq!(device.reporter.next_deadline(), Some(at(35)));
}

/// `on_cov_deadline` refused does nothing, so its `now` isn't a latest time
/// either: a later subscription lives its 300 s from its own.
#[test]
fn a_refused_cov_deadline_call_moves_no_clock() {
    let mut device = sweeping(1_000);
    let refused = device
        .reporter
        .on_cov_deadline(&device.db, &mut device.ids, at(500));
    assert!(refused.is_err());
    device.subscribe(1, false, at(100));
    assert_eq!(device.reporter.next_deadline(), Some(at(400)));
}
