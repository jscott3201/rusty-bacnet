use super::integration::{ReferenceValueObject, indexed_reference_value};
use super::*;
use bacnet_encoding::primitives::decode_timestamp_choice;
use bacnet_objects::analog::AnalogValueObject;
use bacnet_objects::host::EventNumbers;
use bacnet_objects::notification_class::NotificationClass;
use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::constructed::FaultParameters;
use bacnet_types::enums::{EngineeringUnits, Reliability};
use bacnet_types::primitives::BACnetTimeStamp;
use std::sync::atomic::Ordering;

fn reliability(db: &ObjectDatabase, oid: ObjectIdentifier) -> Reliability {
    let PropertyValue::Enumerated(raw) = db
        .get(&oid)
        .unwrap()
        .read_property(PropertyIdentifier::RELIABILITY, None)
        .unwrap()
    else {
        panic!("Reliability must be Enumerated");
    };
    Reliability::from_raw(raw)
}

fn timestamp_at(db: &ObjectDatabase, oid: ObjectIdentifier, index: u32) -> BACnetTimeStamp {
    let PropertyValue::ApplicationData(bytes) = db
        .get(&oid)
        .unwrap()
        .read_property(PropertyIdentifier::EVENT_TIME_STAMPS, Some(index))
        .unwrap()
    else {
        panic!("Event_Time_Stamps slot must be encoded application data");
    };
    let (timestamp, end) = decode_timestamp_choice(&bytes, 0).unwrap();
    assert_eq!(end, bytes.len());
    timestamp
}

fn acked_transitions(db: &ObjectDatabase, oid: ObjectIdentifier) -> EventTransitionBits {
    let PropertyValue::BitString { data, .. } = db
        .get(&oid)
        .unwrap()
        .read_property(PropertyIdentifier::ACKED_TRANSITIONS, None)
        .unwrap()
    else {
        panic!("Acked_Transitions must be BitString");
    };
    EventTransitionBits::from_bacnet(&data)
}

#[test]
fn source_rejection_does_not_suppress_changed_reliability_fault_reentry() {
    let mut db = ObjectDatabase::new();
    let mut notification_class = NotificationClass::new(32, "NC-reliability-source").unwrap();
    notification_class.ack_required = EventTransitionBits::TO_FAULT;
    db.add(Box::new(notification_class)).unwrap();

    let mut target = AnalogValueObject::new(
        307,
        "AV-reliability-source",
        EngineeringUnits::DEGREES_CELSIUS,
    )
    .unwrap();
    target
        .write_property_from(
            PropertyIdentifier::PRESENT_VALUE,
            None,
            PropertyValue::Real(-1.0),
            Some(1),
            &crate::event::enrollment::pass::tests::helpers::test_origin(),
        )
        .unwrap();
    let target_oid = target.object_identifier();
    db.add(Box::new(target)).unwrap();

    let mut enrollment = ReferenceValueObject::new(Some(indexed_reference_value(target_oid, 1)));
    enrollment.source_writable.store(false, Ordering::SeqCst);
    enrollment
        .inner
        .set_fault_parameters(Some(FaultParameters::FaultOutOfRange {
            min_normal: 0.0,
            max_normal: 10.0,
        }));
    enrollment
        .inner
        .write_property(
            PropertyIdentifier::NOTIFICATION_CLASS,
            None,
            PropertyValue::Unsigned(32),
            None,
        )
        .unwrap();
    let enrollment_oid = enrollment.object_identifier();
    db.add(Box::new(enrollment)).unwrap();

    let first = evaluate_event_enrollments_report(&mut db, 1);
    assert_eq!(first.reliability_results.len(), 1);
    assert_eq!(
        first.reliability_results[0].new_reliability,
        Reliability::UNDER_RANGE
    );
    assert!(
        first
            .diagnostics
            .contains(&EventEnrollmentEvaluationDiagnostic {
                enrollment_oid,
                stage: EventEnrollmentEvaluationStage::EvaluationSource,
                outcome: EventEnrollmentEvaluationOutcome::Rejected,
            })
    );
    assert_eq!(
        timestamp_at(&db, enrollment_oid, 2),
        BACnetTimeStamp::SequenceNumber(0)
    );
    assert_eq!(
        acked_transitions(&db, enrollment_oid),
        EventTransitionBits::TO_OFFNORMAL | EventTransitionBits::TO_NORMAL
    );

    // Leave the TO_FAULT bit acknowledged: a FAULT re-entry that owes none.
    crate::event::enrollment::pass::tests::helpers::commit_event_state(
        db.get_mut(&enrollment_oid).unwrap(),
        EventState::FAULT,
        false,
    );
    db.get_mut(&target_oid)
        .unwrap()
        .write_property_from(
            PropertyIdentifier::PRESENT_VALUE,
            None,
            PropertyValue::Real(11.0),
            Some(1),
            &crate::event::enrollment::pass::tests::helpers::test_origin(),
        )
        .unwrap();

    let second = evaluate_event_enrollments_report(&mut db, 1);
    assert_eq!(second.reliability_results.len(), 1);
    assert_eq!(
        second.reliability_results[0].previous_reliability,
        Reliability::UNDER_RANGE
    );
    assert_eq!(
        second.reliability_results[0].new_reliability,
        Reliability::OVER_RANGE
    );
    assert_eq!(
        second.reliability_results[0].state_change,
        EventStateChange {
            from: EventState::FAULT,
            to: EventState::FAULT,
        }
    );
    assert!(
        second
            .diagnostics
            .contains(&EventEnrollmentEvaluationDiagnostic {
                enrollment_oid,
                stage: EventEnrollmentEvaluationStage::EvaluationSource,
                outcome: EventEnrollmentEvaluationOutcome::Rejected,
            })
    );
    assert_eq!(reliability(&db, enrollment_oid), Reliability::OVER_RANGE);
    assert_eq!(
        timestamp_at(&db, enrollment_oid, 2),
        BACnetTimeStamp::SequenceNumber(1)
    );
    assert_eq!(
        acked_transitions(&db, enrollment_oid),
        EventTransitionBits::TO_OFFNORMAL | EventTransitionBits::TO_NORMAL
    );
    assert_eq!(db.reserve_event_sequence_number().number(), 2);
}
