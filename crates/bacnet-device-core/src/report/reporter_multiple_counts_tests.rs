//! The two counts the timestamped histories make, as the reporter hands
//! them out (#2999).

use super::*;
use crate::report::ReporterCounters;
use bacnet_objects::value_types::CharacterStringValueObject;

/// A value too large for any notification to a 206-octet subscriber, in
/// two timestamped contexts and an untimestamped one: two changes lose it,
/// and one reference is left out. The counts differ, so neither can pass
/// for the other.
#[test]
fn values_too_large_to_report_are_counted_by_kind_and_taken_once() {
    let (mut device, _) = device();
    let text = ObjectIdentifier::new(ObjectType::CHARACTERSTRING_VALUE, 1).unwrap();
    let object = CharacterStringValueObject::new(1, "CSV-1").unwrap();
    device.db.add(Box::new(object)).unwrap();
    for (process, timestamped) in [(1, true), (2, true), (3, false)] {
        let reply = device.subscribe_multiple(process, false, &[(text, timestamped)], 206, T0);
        assert!(matches!(reply, Apdu::SimpleAck(_)), "{reply:?}");
        let (initial, _) = device.pop(T0).expect("the initial report");
        device.sent(&initial, T0);
    }
    let before = device.reporter.take_counters().cov;
    assert_eq!(before.timed_changes_dropped, 0);
    assert_eq!(before.untimed_references_oversized, 0);

    let value = PropertyValue::CharacterString("x".repeat(300).as_str().into());
    let object = device.db.get_mut(&text).unwrap();
    object
        .write_property(P::PRESENT_VALUE, None, value, Some(8))
        .unwrap();
    device.reporter.changed(&mut device.db, &[text], secs(1));
    while let Some((notification, _)) = device.pop(secs(1)) {
        device.sent(&notification, secs(1));
    }
    let taken = device.reporter.take_counters().cov;
    assert_eq!(taken.timed_changes_dropped, 2);
    assert_eq!(taken.untimed_references_oversized, 1);
    assert_eq!(device.reporter.take_counters(), ReporterCounters::default());
}
