//! The clock rule (#2999; rule 2 of `docs/design/sans-io-cores.md`): a `now`
//! earlier than the latest one passed in is taken as that latest one, at
//! each entry point that takes a `now`. Each test makes one call stamped
//! earlier than the reporter's latest time, at a moment where the stamp and
//! the latest time lead to different outcomes, and pins the outcome of the
//! latest time: no lifetime, hold-off or resend runs from the stamp, and
//! the next deadline comes no earlier.
//!
//! The confirmed notifications here time out after 3 s, are resent once and
//! fail after 6 s, which is also the hold-off after a failure; the table
//! ends a report 9 s after it began.

use super::*;
use crate::read::ReadOverlay;
use crate::report::LocalValue;
use bacnet_encoding::apdu::ErrorPdu;
use bacnet_objects::traits::BACnetObject;
use bacnet_types::enums::{ErrorClass, ErrorCode};

/// `seconds` after [`T0`]. Every stamp that steps back is `at(0)`.
fn at(seconds: u64) -> Instant {
    T0 + Duration::from_secs(seconds)
}

/// A device with one confirmed subscription, made at `at(100)`, and the
/// first notification to it handed out then: its token and invoke ID.
fn notified() -> (Device, Token, u8) {
    let mut device = Device::new(OutboxLimits::default());
    device.subscribe(1, true, at(100));
    let (sent, _) = device.pop(at(100)).expect("the first notification");
    let id = sent.invoke_id.expect("confirmed");
    (device, sent.token, id)
}

/// The report `notified` handed out failed at `at(100)`, whatever the stamp
/// said: a change is held off until `at(106)`.
fn held_off_from_the_latest_time(device: &mut Device) {
    assert_eq!(device.reporter.counters().failed, 1);
    device.write(P::OUT_OF_SERVICE, PropertyValue::Boolean(true), at(105));
    assert!(device.pop(at(105)).is_none(), "5 s after it failed");
    device.write(P::PRESENT_VALUE, PropertyValue::Real(30.0), at(106));
    assert!(device.pop(at(106)).is_some(), "6 s after it failed");
}

/// `handle`: a subscription lives its full 300 s from the latest time.
#[test]
fn a_request_stamped_early_subscribes_from_the_latest_time() {
    let mut device = Device::new(OutboxLimits::default());
    device.subscribe(1, false, at(100));
    device.subscribe(2, false, at(0));
    let ends: Vec<_> = device
        .reporter
        .table()
        .entries()
        .map(|entry| entry.expires_at)
        .collect();
    assert_eq!(ends, [Some(at(400)); 2]);
    // A renewal stamped early doesn't shorten one either.
    device.subscribe(1, false, at(0));
    assert_eq!(device.reporter.next_deadline(), Some(at(400)));
}

/// `changed`: the report a change begins runs from the latest time. Begun
/// at its stamp it would be past its cutoff and never leave the outbox.
#[test]
fn a_change_stamped_early_is_reported_from_the_latest_time() {
    let (mut device, _, id) = notified();
    assert!(device.ack(id, at(100)));
    device.deadline();
    assert!(device.pop(at(100)).is_none(), "nothing changed yet");
    let sensor = device.db.get_mut(&ai()).unwrap();
    sensor
        .write_property(P::OUT_OF_SERVICE, None, PropertyValue::Boolean(true), None)
        .unwrap();
    device.reporter.changed(&mut device.db, &[ai()], at(0));
    let (sent, _) = device.pop(at(100)).expect("the change");
    assert!(sent.invoke_id.is_some());
    assert_eq!(device.reporter.next_deadline(), Some(at(103)));
}

/// `apply_local`, through `update`: as `changed`.
#[test]
fn a_local_write_stamped_early_is_reported_from_the_latest_time() {
    let (mut device, _, id) = notified();
    assert!(device.ack(id, at(100)));
    device.deadline();
    assert!(device.pop(at(100)).is_none(), "nothing changed yet");
    let value = LocalValue::Real(30.0);
    let applied = device
        .reporter
        .update(&mut device.db, ai(), value, at(0))
        .unwrap();
    assert_eq!(applied, crate::write::Applied::Written);
    let (_, apdu) = device.pop(at(100)).expect("the change");
    assert_eq!(Device::reported_pv(&apdu), PropertyValue::Real(30.0));
    assert_eq!(device.reporter.next_deadline(), Some(at(103)));
}

/// `reply`: an Error holds the subscription off for 6 s from the latest
/// time.
#[test]
fn a_refusal_stamped_early_holds_off_from_the_latest_time() {
    let (mut device, _, invoke_id) = notified();
    let mut apdu = BytesMut::new();
    let error = Apdu::Error(ErrorPdu {
        invoke_id,
        service_choice: ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION,
        error_class: ErrorClass::SERVICES,
        error_code: ErrorCode::SERVICE_REQUEST_DENIED,
        error_data: Bytes::new(),
    });
    encode_apdu(&mut apdu, &error).unwrap();
    let from = peer_address(&peer());
    assert!(device.reporter.reply(&from, &apdu, &mut device.ids, at(0)));
    held_off_from_the_latest_time(&mut device);
}

/// `reply`: the look an Ack owes is due at the latest time, not at the
/// stamp.
#[test]
fn an_ack_stamped_early_owes_its_look_at_the_latest_time() {
    let (mut device, _, id) = notified();
    assert!(device.ack(id, at(0)));
    assert_eq!(device.reporter.next_deadline(), Some(at(100)));
}

/// The notification `notified` handed out is overdue at `at(103)`, which a
/// write to another object made the latest time: `pass`, stamped early,
/// makes it due to be resent.
fn times_out_at_the_latest_time(pass: fn(&mut Device, Instant)) {
    let (mut device, token, _) = notified();
    device.write_to(
        ai2(),
        P::OUT_OF_SERVICE,
        PropertyValue::Boolean(true),
        at(103),
    );
    pass(&mut device, at(0));
    assert_eq!(device.reporter.next_deadline(), Some(at(103)));
    let (again, _) = device.pop(at(103)).expect("the resend");
    assert_eq!(again.token, token);
    assert_eq!(device.reporter.counters().resent, 1);
}

/// `on_deadline`.
#[test]
fn a_deadline_call_stamped_early_times_out_at_the_latest_time() {
    times_out_at_the_latest_time(|device, now| {
        device
            .reporter
            .on_deadline(&mut device.db, &mut device.ids, now);
    });
}

/// `on_cov_deadline`.
#[test]
fn a_cov_deadline_call_stamped_early_times_out_at_the_latest_time() {
    times_out_at_the_latest_time(|device, now| {
        device
            .reporter
            .on_cov_deadline(&device.db, &mut device.ids, now)
            .unwrap();
    });
}

/// `delivered`: a send the host reports failed holds the subscription off
/// for 6 s from the latest time.
#[test]
fn a_failed_send_stamped_early_holds_off_from_the_latest_time() {
    let (mut device, token, _) = notified();
    device
        .reporter
        .delivered(token, Delivery::Failed, &mut device.ids, at(0));
    held_off_from_the_latest_time(&mut device);
}

/// `pop`: a first send and a resend each wait their 3 s from the latest
/// time.
#[test]
fn a_pop_stamped_early_times_its_send_from_the_latest_time() {
    let mut device = Device::new(OutboxLimits::default());
    device.subscribe(1, true, at(100));
    assert!(device.pop(at(0)).is_some());
    assert_eq!(device.reporter.next_deadline(), Some(at(103)));
    device.deadline();
    assert!(device.pop(at(0)).is_some(), "the resend");
    assert_eq!(device.reporter.counters().resent, 1);
    assert_eq!(device.reporter.next_deadline(), Some(at(106)));
}

/// `overlay`: a list read stamped early leaves out a subscription that
/// expired by the latest time, though no pass has removed it yet, and the
/// read moves no clock.
#[test]
fn an_overlay_stamped_early_reads_at_the_latest_time() {
    let mut device = Device::new(OutboxLimits::default());
    device.subscribe(1, false, at(0));
    let octets = |device: &Device, now| {
        let id = ObjectIdentifier::new(ObjectType::DEVICE, 9).unwrap();
        let overlay = device.reporter.overlay(&device.db, now);
        let served = overlay.view(device.db.get(&id).unwrap()).unwrap();
        match served.read_property(P::ACTIVE_COV_SUBSCRIPTIONS, None) {
            Ok(PropertyValue::ApplicationData(octets)) => octets.len(),
            other => panic!("{other:?}"),
        }
    };
    assert!(octets(&device, at(299)) > 0);
    assert_eq!(octets(&device, at(300)), 0, "expired");
    assert!(octets(&device, at(299)) > 0, "a read moves no clock");
    assert!(device.pop(at(300)).is_some());
    assert_eq!(device.reporter.table().len(), 1, "no pass yet");
    assert_eq!(octets(&device, at(299)), 0, "expired at the latest time");
}
