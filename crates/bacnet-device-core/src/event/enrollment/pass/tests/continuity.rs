//! Repository-local D4 observation-continuity policy (#305).

use super::super::*;
use super::integration::{
    ReferenceValueObject, indexed_reference_value, setup_qualified_reference,
};
use bacnet_objects::analog::{AnalogInputObject, AnalogValueObject};
use bacnet_objects::binary::BinaryInputObject;
use bacnet_objects::event_enrollment::{
    EventEnrollmentEvalState, EventEnrollmentObject, EventEnrollmentPending,
};
use bacnet_objects::host::EventNumbers;
use bacnet_objects::property_metadata::PropertyMetadata;
use bacnet_objects::traits::BACnetObject;
use bacnet_objects::traits::EnrollmentEval;
use bacnet_types::constructed::{
    BACnetDeviceObjectPropertyReference, BACnetEventParameter, BACnetPropertyStates,
    ChangeOfValueCriteria, FaultParameters,
};
use bacnet_types::enums::EngineeringUnits;
use bacnet_types::error::Error;
use std::borrow::Cow;
use std::sync::atomic::Ordering;

const CELSIUS: EngineeringUnits = EngineeringUnits::DEGREES_CELSIUS;

fn stale_state() -> EventEnrollmentEvalState {
    EventEnrollmentEvalState {
        pending: Some(EventEnrollmentPending {
            state: EventState::HIGH_LIMIT,
            remaining: 1,
            condition: 7,
            params_fingerprint: 11,
        }),
        cov_baseline: Some(PropertyValue::Real(33.0)),
        last_offnormal_value: Some(2),
    }
}

fn reference_value(oid: ObjectIdentifier, property: PropertyIdentifier) -> PropertyValue {
    super::integration::reference_value(oid, property.to_raw(), None, None)
}

fn retarget(
    db: &mut ObjectDatabase,
    enrollment_oid: ObjectIdentifier,
    target_oid: ObjectIdentifier,
    property: PropertyIdentifier,
) {
    let mut enrollment = db.remove(&enrollment_oid).unwrap().unwrap();
    enrollment
        .write_property(
            PropertyIdentifier::OBJECT_PROPERTY_REFERENCE,
            None,
            reference_value(target_oid, property),
            None,
        )
        .unwrap();
    db.add(enrollment).unwrap();
}

fn set_input_value(object: &mut dyn BACnetObject, value: PropertyValue) {
    object
        .write_property(
            PropertyIdentifier::OUT_OF_SERVICE,
            None,
            PropertyValue::Boolean(true),
            None,
        )
        .unwrap();
    object
        .write_property_from(
            PropertyIdentifier::PRESENT_VALUE,
            None,
            value,
            None,
            &crate::event::enrollment::pass::tests::helpers::test_origin(),
        )
        .unwrap();
}

#[derive(Debug, PartialEq)]
struct PublicSnapshot {
    reliability: PropertyValue,
    event_state: PropertyValue,
    acked_transitions: PropertyValue,
    event_time_stamps: PropertyValue,
    next_sequence: u16,
}

fn public_snapshot(db: &mut ObjectDatabase, oid: ObjectIdentifier) -> PublicSnapshot {
    let object = db.get(&oid).unwrap();
    let reliability = object
        .read_property(PropertyIdentifier::RELIABILITY, None)
        .unwrap();
    let event_state = object
        .read_property(PropertyIdentifier::EVENT_STATE, None)
        .unwrap();
    let acked_transitions = object
        .read_property(PropertyIdentifier::ACKED_TRANSITIONS, None)
        .unwrap();
    let event_time_stamps = object
        .read_property(PropertyIdentifier::EVENT_TIME_STAMPS, None)
        .unwrap();
    PublicSnapshot {
        reliability,
        event_state,
        acked_transitions,
        event_time_stamps,
        next_sequence: db.reserve_event_sequence_number().number(),
    }
}

fn assert_observation_gap(
    report: &EventEnrollmentEvaluationReport,
    enrollment_oid: ObjectIdentifier,
) {
    assert!(report.transitions.is_empty());
    assert!(report.reliability_results.is_empty());
    assert!(
        report
            .diagnostics
            .contains(&EventEnrollmentEvaluationDiagnostic {
                enrollment_oid,
                stage: EventEnrollmentEvaluationStage::Reliability,
                outcome: EventEnrollmentEvaluationOutcome::ObservationUnavailable,
            })
    );
}

fn eval_state(db: &ObjectDatabase, oid: ObjectIdentifier) -> EventEnrollmentEvalState {
    db.get(&oid)
        .unwrap()
        .enrollment_eval()
        .unwrap()
        .eval_state()
}

fn assert_private_reset(db: &ObjectDatabase, enrollment_oid: ObjectIdentifier) {
    let enrollment = db.get(&enrollment_oid).unwrap();
    assert_eq!(
        enrollment.enrollment_eval().map(|e| e.eval_state()),
        Some(EventEnrollmentEvalState::default())
    );
    assert_eq!(
        enrollment.enrollment_eval().and_then(|e| e.eval_source()),
        Some(None)
    );
}

fn add_out_of_range_enrollment(
    db: &mut ObjectDatabase,
    instance: u32,
    target_oid: ObjectIdentifier,
    delay: u32,
) -> ObjectIdentifier {
    let mut enrollment = EventEnrollmentObject::new(
        instance,
        format!("EE-continuity-{instance}"),
        EventType::OUT_OF_RANGE,
    )
    .unwrap();
    enrollment
        .set_object_property_reference(Some(BACnetDeviceObjectPropertyReference::new_local(
            target_oid,
            PropertyIdentifier::PRESENT_VALUE.to_raw(),
        )))
        .unwrap();
    enrollment.set_event_parameters(BACnetEventParameter::OutOfRange {
        time_delay: delay,
        low_limit: 20.0,
        high_limit: 80.0,
        deadband: 2.0,
    });
    enrollment.set_event_enable(EventTransitionBits::all());
    let oid = enrollment.object_identifier();
    db.add(Box::new(enrollment)).unwrap();
    oid
}

#[test]
fn removed_same_target_clears_all_continuity_and_restarts_full_delay() {
    let mut db = ObjectDatabase::new();
    let mut target = AnalogInputObject::new(320, "AI-remove-restore", CELSIUS).unwrap();
    target.set_present_value(90.0);
    let target_oid = target.object_identifier();
    db.add(Box::new(target)).unwrap();
    let enrollment_oid = add_out_of_range_enrollment(&mut db, 320, target_oid, 3);
    let enrollment = db.get_mut(&enrollment_oid).unwrap();
    enrollment
        .enrollment_eval_mut()
        .unwrap()
        .set_eval_state(stale_state())
        .unwrap();
    enrollment
        .enrollment_eval_mut()
        .unwrap()
        .set_eval_source(Some((target_oid, PropertyIdentifier::PRESENT_VALUE, None)))
        .unwrap();

    let removed = db.remove(&target_oid).unwrap().unwrap();
    let before = public_snapshot(&mut db, enrollment_oid);
    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert_private_reset(&db, enrollment_oid);
    assert_eq!(public_snapshot(&mut db, enrollment_oid), before);

    db.add(removed).unwrap();
    for pass in 1..=3 {
        assert!(
            evaluate_event_enrollments(&mut db, 1).is_empty(),
            "restored pass {pass} must run the fresh delay"
        );
    }
    assert_eq!(
        evaluate_event_enrollments(&mut db, 1)[0].change.to,
        EventState::HIGH_LIMIT
    );
}

#[test]
fn cov_restore_and_valid_retarget_each_establish_a_fresh_baseline() {
    let mut db = ObjectDatabase::new();
    let mut first = AnalogInputObject::new(321, "AI-COV-first", CELSIUS).unwrap();
    first.set_present_value(10.0);
    let first_oid = first.object_identifier();
    db.add(Box::new(first)).unwrap();
    let mut second = AnalogInputObject::new(322, "AI-COV-second", CELSIUS).unwrap();
    second.set_present_value(100.0);
    let second_oid = second.object_identifier();
    db.add(Box::new(second)).unwrap();

    let mut enrollment = ReferenceValueObject::new_for_event_type(
        Some(reference_value(
            first_oid,
            PropertyIdentifier::PRESENT_VALUE,
        )),
        EventType::CHANGE_OF_VALUE,
    );
    enrollment
        .inner
        .set_event_parameters(BACnetEventParameter::ChangeOfValue {
            time_delay: 0,
            criteria: ChangeOfValueCriteria::ReferencedPropertyIncrement(5.0),
        });
    let enrollment_oid = enrollment.object_identifier();
    db.add(Box::new(enrollment)).unwrap();
    assert!(evaluate_event_enrollments(&mut db, 1).is_empty());

    let mut removed = db.remove(&first_oid).unwrap().unwrap();
    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert_private_reset(&db, enrollment_oid);
    set_input_value(removed.as_mut(), PropertyValue::Real(30.0));
    db.add(removed).unwrap();

    assert!(evaluate_event_enrollments(&mut db, 1).is_empty());
    assert_eq!(
        eval_state(&db, enrollment_oid).cov_baseline,
        Some(PropertyValue::Real(30.0))
    );

    retarget(
        &mut db,
        enrollment_oid,
        second_oid,
        PropertyIdentifier::PRESENT_VALUE,
    );
    assert!(evaluate_event_enrollments(&mut db, 1).is_empty());
    let enrollment = db.get(&enrollment_oid).unwrap();
    assert_eq!(
        enrollment
            .enrollment_eval()
            .map(|e| e.eval_state())
            .unwrap()
            .cov_baseline,
        Some(PropertyValue::Real(100.0))
    );
    assert_eq!(
        enrollment.enrollment_eval().and_then(|e| e.eval_source()),
        Some(Some((second_oid, PropertyIdentifier::PRESENT_VALUE, None)))
    );
}

#[test]
fn change_of_state_does_not_reuse_pre_gap_last_offnormal_identity() {
    let mut db = ObjectDatabase::new();
    let mut target = BinaryInputObject::new(323, "BI-COS-continuity").unwrap();
    target.set_present_value(1);
    let target_oid = target.object_identifier();
    db.add(Box::new(target)).unwrap();
    let mut enrollment =
        EventEnrollmentObject::new(323, "EE-COS-continuity", EventType::CHANGE_OF_STATE).unwrap();
    enrollment
        .set_object_property_reference(Some(BACnetDeviceObjectPropertyReference::new_local(
            target_oid,
            PropertyIdentifier::PRESENT_VALUE.to_raw(),
        )))
        .unwrap();
    enrollment.set_event_parameters(BACnetEventParameter::ChangeOfState {
        time_delay: 0,
        list_of_values: vec![
            BACnetPropertyStates::BinaryValue(1),
            BACnetPropertyStates::BinaryValue(0),
        ],
    });
    enrollment.set_event_enable(EventTransitionBits::all());
    let enrollment_oid = enrollment.object_identifier();
    db.add(Box::new(enrollment)).unwrap();
    assert_eq!(evaluate_event_enrollments(&mut db, 1).len(), 1);

    let mut removed = db.remove(&target_oid).unwrap().unwrap();
    set_input_value(removed.as_mut(), PropertyValue::Enumerated(0));
    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert_private_reset(&db, enrollment_oid);
    db.add(removed).unwrap();

    let restored = evaluate_event_enrollments_report(&mut db, 1);
    assert!(restored.transitions.is_empty());
    assert_eq!(eval_state(&db, enrollment_oid).last_offnormal_value, None);
}

#[test]
fn retarget_to_missing_then_restore_clears_old_owner_and_restarts_delay() {
    let mut db = ObjectDatabase::new();
    let mut target = AnalogInputObject::new(324, "AI-retarget-missing", CELSIUS).unwrap();
    target.set_present_value(90.0);
    let target_oid = target.object_identifier();
    db.add(Box::new(target)).unwrap();
    let enrollment = ReferenceValueObject::new(Some(reference_value(
        target_oid,
        PropertyIdentifier::PRESENT_VALUE,
    )));
    let enrollment_oid = enrollment.object_identifier();
    db.add(Box::new(enrollment)).unwrap();
    assert!(evaluate_event_enrollments(&mut db, 1).is_empty());
    assert!(evaluate_event_enrollments(&mut db, 1).is_empty());

    let missing_oid = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 325).unwrap();
    retarget(
        &mut db,
        enrollment_oid,
        missing_oid,
        PropertyIdentifier::PRESENT_VALUE,
    );
    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert_private_reset(&db, enrollment_oid);

    retarget(
        &mut db,
        enrollment_oid,
        target_oid,
        PropertyIdentifier::PRESENT_VALUE,
    );
    assert!(evaluate_event_enrollments(&mut db, 1).is_empty());
    assert!(evaluate_event_enrollments(&mut db, 1).is_empty());
    assert_eq!(evaluate_event_enrollments(&mut db, 1).len(), 1);
}

#[test]
fn foreign_target_gap_clears_private_continuity_without_public_transition() {
    let (mut db, enrollment_oid, target_oid) = setup_qualified_reference(&[100], 200);
    let enrollment = db.get_mut(&enrollment_oid).unwrap();
    enrollment
        .enrollment_eval_mut()
        .unwrap()
        .set_eval_state(stale_state())
        .unwrap();
    enrollment
        .enrollment_eval_mut()
        .unwrap()
        .set_eval_source(Some((target_oid, PropertyIdentifier::PRESENT_VALUE, None)))
        .unwrap();
    let before = public_snapshot(&mut db, enrollment_oid);
    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert_private_reset(&db, enrollment_oid);
    assert_eq!(public_snapshot(&mut db, enrollment_oid), before);
}

struct ObservationTarget {
    inner: AnalogValueObject,
    fail_reliability: bool,
    fail_indexed_value: bool,
}

impl ObservationTarget {
    fn new(instance: u32, fail_reliability: bool, fail_indexed_value: bool) -> Self {
        let mut inner =
            AnalogValueObject::new(instance, format!("AV-gap-{instance}"), CELSIUS).unwrap();
        inner
            .write_property_from(
                PropertyIdentifier::PRESENT_VALUE,
                None,
                PropertyValue::Real(90.0),
                Some(1),
                &crate::event::enrollment::pass::tests::helpers::test_origin(),
            )
            .unwrap();
        Self {
            inner,
            fail_reliability,
            fail_indexed_value,
        }
    }
}

impl BACnetObject for ObservationTarget {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.inner.object_identifier()
    }

    fn object_name(&self) -> &str {
        self.inner.object_name()
    }

    fn read_property(
        &self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        // Transient failures of the object's own, not protocol refusals:
        // any local error the pass doesn't read as an answer does, and this
        // one alloc-only builds have (#1833).
        if self.fail_reliability && property == PropertyIdentifier::RELIABILITY {
            return Err(Error::state(
                bacnet_types::error::Lifecycle::NotRunning,
                "transient Reliability read",
            ));
        }
        if self.fail_indexed_value
            && property == PropertyIdentifier::PRIORITY_ARRAY
            && array_index.is_some()
        {
            return Err(Error::state(
                bacnet_types::error::Lifecycle::NotRunning,
                "transient indexed observation",
            ));
        }
        self.inner.read_property(property, array_index)
    }

    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: PropertyValue,
        priority: Option<u8>,
    ) -> Result<(), Error> {
        self.inner.write_property_from(
            property,
            array_index,
            value,
            priority,
            &crate::event::enrollment::pass::tests::helpers::test_origin(),
        )
    }

    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        self.inner.property_metadata()
    }
}

fn add_custom_enrollment_with_stale_state(
    db: &mut ObjectDatabase,
    reference: PropertyValue,
    source: (ObjectIdentifier, PropertyIdentifier, Option<u32>),
) -> (
    ObjectIdentifier,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    let mut enrollment = ReferenceValueObject::new(Some(reference));
    enrollment.inner.set_eval_state(stale_state()).unwrap();
    enrollment.inner.set_eval_source(Some(source)).unwrap();
    let writes = enrollment.state_write_count.clone();
    let oid = enrollment.object_identifier();
    db.add(Box::new(enrollment)).unwrap();
    (oid, writes)
}

#[test]
fn transient_indexed_read_resets_once_and_preserves_public_coordinates() {
    let mut db = ObjectDatabase::new();
    let target = ObservationTarget::new(326, false, true);
    let target_oid = target.object_identifier();
    db.add(Box::new(target)).unwrap();
    let source = (target_oid, PropertyIdentifier::PRIORITY_ARRAY, Some(1));
    let (enrollment_oid, writes) = add_custom_enrollment_with_stale_state(
        &mut db,
        indexed_reference_value(target_oid, 1),
        source,
    );
    let before = public_snapshot(&mut db, enrollment_oid);

    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert_private_reset(&db, enrollment_oid);
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert_eq!(public_snapshot(&mut db, enrollment_oid), before);
}

#[test]
fn transient_monitored_reliability_read_clears_continuity() {
    let mut db = ObjectDatabase::new();
    let target = ObservationTarget::new(327, true, false);
    let target_oid = target.object_identifier();
    db.add(Box::new(target)).unwrap();
    let source = (target_oid, PropertyIdentifier::PRESENT_VALUE, None);
    let (enrollment_oid, writes) = add_custom_enrollment_with_stale_state(
        &mut db,
        reference_value(target_oid, PropertyIdentifier::PRESENT_VALUE),
        source,
    );

    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert_private_reset(&db, enrollment_oid);
    assert_eq!(writes.load(Ordering::SeqCst), 1);
}

#[test]
fn missing_fault_status_flags_observation_clears_continuity() {
    let mut db = ObjectDatabase::new();
    let mut target = AnalogInputObject::new(328, "AI-fault-flags", CELSIUS).unwrap();
    target.set_present_value(90.0);
    let target_oid = target.object_identifier();
    db.add(Box::new(target)).unwrap();
    let flags_oid = ObjectIdentifier::new(ObjectType::BINARY_INPUT, 328).unwrap();
    let mut enrollment =
        EventEnrollmentObject::new(328, "EE-fault-flags", EventType::OUT_OF_RANGE).unwrap();
    enrollment
        .set_object_property_reference(Some(BACnetDeviceObjectPropertyReference::new_local(
            target_oid,
            PropertyIdentifier::PRESENT_VALUE.to_raw(),
        )))
        .unwrap();
    enrollment.set_event_parameters(BACnetEventParameter::OutOfRange {
        time_delay: 0,
        low_limit: 20.0,
        high_limit: 80.0,
        deadband: 2.0,
    });
    enrollment.set_fault_parameters(Some(FaultParameters::FaultStatusFlags {
        reference: BACnetDeviceObjectPropertyReference::new_local(
            flags_oid,
            PropertyIdentifier::STATUS_FLAGS.to_raw(),
        ),
    }));
    enrollment
        .enrollment_eval_mut()
        .unwrap()
        .set_eval_state(stale_state())
        .unwrap();
    enrollment
        .enrollment_eval_mut()
        .unwrap()
        .set_eval_source(Some((target_oid, PropertyIdentifier::PRESENT_VALUE, None)))
        .unwrap();
    let enrollment_oid = enrollment.object_identifier();
    db.add(Box::new(enrollment)).unwrap();

    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert_private_reset(&db, enrollment_oid);
}

#[test]
fn floating_setpoint_gap_overwrites_queued_ownership_and_resets_once() {
    let mut db = ObjectDatabase::new();
    let mut monitored = AnalogInputObject::new(329, "AI-floating-gap", CELSIUS).unwrap();
    monitored.set_present_value(65.0);
    let monitored_oid = monitored.object_identifier();
    db.add(Box::new(monitored)).unwrap();
    let missing_setpoint = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 330).unwrap();
    let mut enrollment = ReferenceValueObject::new_for_event_type(
        Some(reference_value(
            monitored_oid,
            PropertyIdentifier::PRESENT_VALUE,
        )),
        EventType::FLOATING_LIMIT,
    );
    enrollment
        .inner
        .set_event_parameters(BACnetEventParameter::FloatingLimit {
            time_delay: 2,
            setpoint_reference: BACnetDeviceObjectPropertyReference::new_local(
                missing_setpoint,
                PropertyIdentifier::PRESENT_VALUE.to_raw(),
            ),
            low_diff_limit: 10.0,
            high_diff_limit: 10.0,
            deadband: 2.0,
        });
    enrollment.inner.set_eval_state(stale_state()).unwrap();
    enrollment
        .inner
        .set_eval_source(Some((monitored_oid, PropertyIdentifier::DESCRIPTION, None)))
        .unwrap();
    let writes = enrollment.state_write_count.clone();
    let enrollment_oid = enrollment.object_identifier();
    db.add(Box::new(enrollment)).unwrap();
    let before = public_snapshot(&mut db, enrollment_oid);

    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert_private_reset(&db, enrollment_oid);
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert_eq!(public_snapshot(&mut db, enrollment_oid), before);
}

#[test]
fn ownerless_floating_gap_discards_staged_ownership_without_source_write() {
    let mut db = ObjectDatabase::new();
    let mut monitored = AnalogInputObject::new(333, "AI-ownerless-floating-gap", CELSIUS).unwrap();
    monitored.set_present_value(65.0);
    let monitored_oid = monitored.object_identifier();
    db.add(Box::new(monitored)).unwrap();
    let missing_setpoint = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 334).unwrap();
    let mut enrollment = ReferenceValueObject::new_for_event_type(
        Some(reference_value(
            monitored_oid,
            PropertyIdentifier::PRESENT_VALUE,
        )),
        EventType::FLOATING_LIMIT,
    );
    enrollment
        .inner
        .set_event_parameters(BACnetEventParameter::FloatingLimit {
            time_delay: 2,
            setpoint_reference: BACnetDeviceObjectPropertyReference::new_local(
                missing_setpoint,
                PropertyIdentifier::PRESENT_VALUE.to_raw(),
            ),
            low_diff_limit: 10.0,
            high_diff_limit: 10.0,
            deadband: 2.0,
        });
    enrollment.inner.set_eval_state(stale_state()).unwrap();
    enrollment.source_writable.store(false, Ordering::SeqCst);
    let writes = enrollment.state_write_count.clone();
    let enrollment_oid = enrollment.object_identifier();
    db.add(Box::new(enrollment)).unwrap();
    let before = public_snapshot(&mut db, enrollment_oid);

    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert_private_reset(&db, enrollment_oid);
    assert!(!report.diagnostics.iter().any(|diagnostic| {
        diagnostic.stage == EventEnrollmentEvaluationStage::EvaluationSource
            && diagnostic.outcome == EventEnrollmentEvaluationOutcome::Rejected
    }));
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert!(!db.enrollment_eval_state_invalidated(&enrollment_oid));
    assert_eq!(public_snapshot(&mut db, enrollment_oid), before);
}

#[test]
fn rejected_gap_resets_remain_visible_alongside_observation_diagnostic() {
    let mut db = ObjectDatabase::new();
    let mut enrollment = ReferenceValueObject::new(None);
    let stale_source = (
        ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 331).unwrap(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    );
    enrollment.inner.set_eval_state(stale_state()).unwrap();
    enrollment
        .inner
        .set_eval_source(Some(stale_source))
        .unwrap();
    enrollment.source_writable.store(false, Ordering::SeqCst);
    enrollment.state_writable.store(false, Ordering::SeqCst);
    let writes = enrollment.state_write_count.clone();
    let enrollment_oid = enrollment.object_identifier();
    db.add(Box::new(enrollment)).unwrap();

    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert!(
        report
            .diagnostics
            .contains(&EventEnrollmentEvaluationDiagnostic {
                enrollment_oid,
                stage: EventEnrollmentEvaluationStage::EvaluationSource,
                outcome: EventEnrollmentEvaluationOutcome::Rejected,
            })
    );
    assert!(
        report
            .diagnostics
            .contains(&EventEnrollmentEvaluationDiagnostic {
                enrollment_oid,
                stage: EventEnrollmentEvaluationStage::EvaluationState,
                outcome: EventEnrollmentEvaluationOutcome::Rejected,
            })
    );
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert!(db.enrollment_eval_state_invalidated(&enrollment_oid));
}

#[test]
fn ownerless_gap_skips_redundant_rejected_source_reset() {
    let mut db = ObjectDatabase::new();
    let mut enrollment = ReferenceValueObject::new(None);
    enrollment.inner.set_eval_state(stale_state()).unwrap();
    enrollment.source_writable.store(false, Ordering::SeqCst);
    let writes = enrollment.state_write_count.clone();
    let enrollment_oid = enrollment.object_identifier();
    db.add(Box::new(enrollment)).unwrap();

    let report = evaluate_event_enrollments_report(&mut db, 1);
    assert_observation_gap(&report, enrollment_oid);
    assert_private_reset(&db, enrollment_oid);
    assert!(!report.diagnostics.iter().any(|diagnostic| {
        diagnostic.stage == EventEnrollmentEvaluationStage::EvaluationSource
            && diagnostic.outcome == EventEnrollmentEvaluationOutcome::Rejected
    }));
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert!(!db.enrollment_eval_state_invalidated(&enrollment_oid));
}

#[path = "continuity_configuration.rs"]
mod configuration;
