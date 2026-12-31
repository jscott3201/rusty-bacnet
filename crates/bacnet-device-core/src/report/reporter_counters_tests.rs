//! The reporter's counts are drained (#2999; rule 10 of
//! `docs/design/sans-io-cores.md`): a take returns what was counted since
//! the last one and starts again from zero, a look takes nothing, and a
//! count that reached `u32::MAX` stays there until it is taken.

use super::*;
use crate::report::ReporterCounters;

/// A device that made one subscription and sent its first notification.
fn reported() -> (Device, usize) {
    let mut device = Device::new(OutboxLimits::default());
    device.subscribe(1, false, T0);
    let mut out = BytesMut::new();
    let popped = device
        .reporter
        .pop(&NoBindings, &mut device.ids, T0, &mut out);
    let sent = popped.expect("the first notification");
    device
        .reporter
        .delivered(sent.token, Delivery::Sent, &mut device.ids, T0);
    (device, out.len())
}

#[test]
fn a_take_returns_the_counts_once_and_starts_again_from_zero() {
    let (mut device, octets) = reported();
    let taken = device.reporter.take_counters();
    let mut expected = ReporterCounters::default();
    expected.cov.subscriptions_created = 1;
    expected.cov.notifications_sent = 1;
    expected.cov.notifications_unconfirmed = 1;
    expected.cov.notification_bytes_sent = u32::try_from(octets).unwrap();
    assert_eq!(taken, expected);
    assert_eq!(
        device.reporter.take_counters(),
        ReporterCounters::default(),
        "taken once"
    );

    // What comes after a take is counted from zero, and the live
    // subscriptions are the table's to say.
    device.subscribe(2, false, T0);
    let taken = device.reporter.take_counters();
    assert_eq!(taken.cov.subscriptions_created, 1);
    assert_eq!(taken.cov.notifications_sent, 0);
    assert_eq!(device.reporter.table().len(), 2);
}

#[test]
fn a_look_takes_nothing() {
    let (mut device, _) = reported();
    let looked = device.reporter.counters();
    assert_eq!(looked.cov.notifications_sent, 1);
    assert_eq!(device.reporter.counters(), looked, "a second look");
    assert_eq!(device.reporter.take_counters(), looked, "then the take");
    assert_eq!(device.reporter.counters(), ReporterCounters::default());
}

/// The three ways a count reaches the reporter: from the table, from a
/// notification's octets, and one at a time.
#[test]
fn counts_stay_at_the_maximum_until_taken() {
    let mut device = Device::new(OutboxLimits::default());
    device.reporter.counters.cov.subscriptions_created = u32::MAX;
    device.reporter.counters.cov.notification_bytes_sent = u32::MAX - 1;
    device.reporter.counters.cov.notifications_sent = u32::MAX;
    device.subscribe(1, false, T0);
    device.pop(T0).expect("the first notification");
    let taken = device.reporter.take_counters().cov;
    assert_eq!(taken.subscriptions_created, u32::MAX);
    assert_eq!(taken.notification_bytes_sent, u32::MAX);
    assert_eq!(taken.notifications_sent, u32::MAX);
    assert_eq!(taken.notifications_unconfirmed, 1);

    device.subscribe(2, false, T0);
    assert_eq!(device.reporter.take_counters().cov.subscriptions_created, 1);
}
