//! What GetEventInformation, GetAlarmSummary and GetEnrollmentSummary
//! answer for the built-in objects that are in no alarm, and as one moves
//! into and out of an answer (#2920).
//!
//! An object in NORMAL with every transition acknowledged is in no
//! GetEventInformation or GetAlarmSummary answer, but each request still
//! checks it: GetEventInformation and GetEnrollmentSummary resolve its
//! Notification Class and fail when they can't. These tests pin that, so a
//! request that stops reading such objects must keep giving the same
//! answers and the same refusals.

use bacnet_device_core::event::{EventSummaryFault, GetEventInformationBudget, after_write};
use bacnet_objects::binary::BinaryInputObject;
use bacnet_objects::notification_class::NotificationClass;
use bacnet_services::alarm_event::{GetEventInformationAck, GetEventInformationRequest};
use bacnet_services::alarm_summary::GetAlarmSummaryAck;
use bacnet_services::enrollment_summary::{GetEnrollmentSummaryAck, GetEnrollmentSummaryRequest};
use bacnet_time::Instant;
use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::enums::{AcknowledgmentFilter, EnrollmentSummaryEventStateFilter};

use super::*;

fn analog_input(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).unwrap()
}

fn binary_input(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::BINARY_INPUT, instance).unwrap()
}

/// The objects GetEventInformation summarizes from `cursor`, through the
/// configured handler with its default limits.
fn event_information(
    db: &ObjectDatabase,
    cursor: Option<ObjectIdentifier>,
) -> Result<Vec<ObjectIdentifier>, EventInformationFailure> {
    let mut request = BytesMut::new();
    GetEventInformationRequest {
        last_received_object_identifier: cursor,
    }
    .encode(&mut request);
    let mut ack = BytesMut::new();
    handle_get_event_information_configured(
        db,
        &request,
        &mut ack,
        GetEventInformationBudget::default(),
    )?;
    let ack = GetEventInformationAck::decode(&ack).unwrap();
    assert!(!ack.more_events);
    Ok(ack
        .list_of_event_summaries
        .iter()
        .map(|summary| summary.object_identifier)
        .collect())
}

/// The objects GetAlarmSummary lists, sorted.
fn alarms(db: &ObjectDatabase) -> Vec<ObjectIdentifier> {
    let mut ack = BytesMut::new();
    handle_get_alarm_summary_budgeted(
        db,
        &mut ack,
        crate::server::GetAlarmSummaryBudget::default(),
    )
    .unwrap();
    let mut objects: Vec<_> = GetAlarmSummaryAck::decode(&ack)
        .unwrap()
        .entries
        .iter()
        .map(|entry| entry.object_identifier)
        .collect();
    objects.sort_by_key(ObjectIdentifier::encode);
    objects
}

/// The objects and event states GetEnrollmentSummary lists for the two
/// filters, sorted.
fn enrollments(
    db: &ObjectDatabase,
    acknowledgment_filter: AcknowledgmentFilter,
    event_state_filter: Option<EnrollmentSummaryEventStateFilter>,
) -> Result<Vec<(ObjectIdentifier, EventState)>, Error> {
    let mut request = BytesMut::new();
    GetEnrollmentSummaryRequest {
        acknowledgment_filter,
        enrollment_filter: None,
        event_state_filter,
        event_type_filter: None,
        priority_filter: None,
        notification_class_filter: None,
    }
    .encode(&mut request);
    let mut ack = BytesMut::new();
    match handle_get_enrollment_summary_budgeted(
        db,
        &request,
        &mut ack,
        crate::server::GetEnrollmentSummaryBudget::default(),
    ) {
        Ok(()) => {}
        Err(EnrollmentSummaryFailure::Service(error)) => return Err(error),
        Err(failure) => panic!("{failure:?}"),
    }
    let mut entries: Vec<_> = GetEnrollmentSummaryAck::decode(&ack)
        .unwrap()
        .entries
        .iter()
        .map(|entry| (entry.object_identifier, entry.event_state))
        .collect();
    entries.sort_by_key(|(object, _)| object.encode());
    Ok(entries)
}

fn assert_operational_problem(error: &Error) {
    assert!(
        matches!(
            error,
            Error::Remote(RemoteError::Error { class, code })
                if *class == ErrorClass::DEVICE && *code == ErrorCode::OPERATIONAL_PROBLEM
        ),
        "{error:?}"
    );
}

fn write(
    db: &mut ObjectDatabase,
    oid: ObjectIdentifier,
    property: PropertyIdentifier,
    value: PropertyValue,
) {
    db.get_mut(&oid)
        .unwrap()
        .write_property(property, None, value, None)
        .unwrap();
}

/// A Binary Input that names class 1 and alarms on ACTIVE, reading ACTIVE.
fn alarming_binary_input(instance: u32) -> BinaryInputObject {
    let mut input = BinaryInputObject::new(instance, format!("BI-{instance}")).unwrap();
    for (property, value) in [
        (
            PropertyIdentifier::NOTIFICATION_CLASS,
            PropertyValue::Unsigned(1),
        ),
        (
            PropertyIdentifier::EVENT_ENABLE,
            PropertyValue::BitString {
                unused_bits: 5,
                data: vec![EventTransitionBits::all().to_bacnet()],
            },
        ),
        (
            PropertyIdentifier::ALARM_VALUE,
            PropertyValue::Enumerated(1),
        ),
    ] {
        input.write_property(property, None, value, None).unwrap();
    }
    input.set_present_value(1);
    input
}

/// Commit the transition `oid`'s detector proposes now.
fn commit(db: &mut ObjectDatabase, oid: ObjectIdentifier) {
    after_write(db, &oid, Instant::from_secs(1))
        .expect("Time_Delay 0 proposes at once")
        .expect("the commit succeeds");
}

/// An Analog Input as it is built names class 0, in NORMAL with nothing to
/// acknowledge. With no Notification Class 0 it fails GetEventInformation
/// when the request reaches it, and GetEnrollmentSummary under every
/// filter, the ones that would leave it out included. GetAlarmSummary
/// reads no class. Adding the class clears both.
#[test]
fn a_quiet_built_in_object_naming_a_missing_class_fails_the_requests_that_resolve_it() {
    let mut db = ObjectDatabase::new();
    db.add(Box::new(
        AnalogInputObject::new(1, "AI-1", EngineeringUnits::DEGREES_CELSIUS).unwrap(),
    ))
    .unwrap();

    let Err(EventInformationFailure::Projection(problem)) = event_information(&db, None) else {
        panic!("a quiet object's missing class must fail the request");
    };
    assert_eq!(problem.object_identifier, analog_input(1));
    assert!(
        matches!(problem.fault, EventSummaryFault::MissingClass(0)),
        "{:?}",
        problem.fault
    );
    // A cursor at the object is past it, so nothing checks it.
    assert_eq!(event_information(&db, Some(analog_input(1))).unwrap(), []);
    assert_eq!(alarms(&db), []);
    for (acknowledgment, event_state) in [
        (AcknowledgmentFilter::ALL, None),
        (AcknowledgmentFilter::NOT_ACKED, None),
        (
            AcknowledgmentFilter::ALL,
            Some(EnrollmentSummaryEventStateFilter::ACTIVE),
        ),
    ] {
        assert_operational_problem(&enrollments(&db, acknowledgment, event_state).unwrap_err());
    }

    db.add(Box::new(NotificationClass::new(0, "NC-0").unwrap()))
        .unwrap();
    assert_eq!(event_information(&db, None).unwrap(), []);
    assert_eq!(alarms(&db), []);
    assert_eq!(
        enrollments(&db, AcknowledgmentFilter::ALL, None).unwrap(),
        [(analog_input(1), EventState::NORMAL)]
    );
    assert_eq!(
        enrollments(&db, AcknowledgmentFilter::NOT_ACKED, None).unwrap(),
        []
    );
    assert_eq!(
        enrollments(
            &db,
            AcknowledgmentFilter::ALL,
            Some(EnrollmentSummaryEventStateFilter::ACTIVE)
        )
        .unwrap(),
        []
    );
}

/// One Binary Input beside a quiet one, through a commit to OFFNORMAL,
/// event detection turned off and on again, a second commit, and removal:
/// each step's answers from all three services.
#[test]
fn a_built_in_object_enters_and_leaves_the_answers_as_its_state_moves() {
    let active = Some(EnrollmentSummaryEventStateFilter::ACTIVE);
    let mut db = ObjectDatabase::new();
    // The class asks for acknowledgments, so a commit leaves its transition
    // unacknowledged.
    let mut class = NotificationClass::new(1, "NC-1").unwrap();
    class.ack_required = EventTransitionBits::all();
    db.add(Box::new(class)).unwrap();
    let mut quiet = alarming_binary_input(2);
    quiet.set_present_value(0);
    db.add(Box::new(quiet)).unwrap();
    db.add(Box::new(alarming_binary_input(1))).unwrap();
    let (moving, quiet) = (binary_input(1), binary_input(2));
    let both_normal = [(moving, EventState::NORMAL), (quiet, EventState::NORMAL)];
    let in_alarm = [(moving, EventState::OFFNORMAL), (quiet, EventState::NORMAL)];

    // Added reading ACTIVE, but no transition committed yet.
    assert_eq!(event_information(&db, None).unwrap(), []);
    assert_eq!(alarms(&db), []);
    assert_eq!(
        enrollments(&db, AcknowledgmentFilter::ALL, None).unwrap(),
        both_normal
    );

    for round in 0..2 {
        commit(&mut db, moving);
        assert_eq!(event_information(&db, None).unwrap(), [moving], "{round}");
        assert_eq!(event_information(&db, Some(moving)).unwrap(), []);
        assert_eq!(alarms(&db), [moving]);
        assert_eq!(
            enrollments(&db, AcknowledgmentFilter::ALL, None).unwrap(),
            in_alarm
        );
        assert_eq!(
            enrollments(&db, AcknowledgmentFilter::NOT_ACKED, None).unwrap(),
            [(moving, EventState::OFFNORMAL)]
        );
        assert_eq!(
            enrollments(&db, AcknowledgmentFilter::ALL, active).unwrap(),
            [(moving, EventState::OFFNORMAL)]
        );

        // Detection off puts the event properties back and takes the
        // object out of every answer, GetEnrollmentSummary's included.
        write(
            &mut db,
            moving,
            PropertyIdentifier::EVENT_DETECTION_ENABLE,
            PropertyValue::Boolean(false),
        );
        assert_eq!(event_information(&db, None).unwrap(), []);
        assert_eq!(alarms(&db), []);
        assert_eq!(
            enrollments(&db, AcknowledgmentFilter::ALL, None).unwrap(),
            [(quiet, EventState::NORMAL)]
        );

        // Detection on again: NORMAL until the next commit.
        write(
            &mut db,
            moving,
            PropertyIdentifier::EVENT_DETECTION_ENABLE,
            PropertyValue::Boolean(true),
        );
        assert_eq!(event_information(&db, None).unwrap(), []);
        assert_eq!(alarms(&db), []);
        assert_eq!(
            enrollments(&db, AcknowledgmentFilter::ALL, None).unwrap(),
            both_normal
        );
    }

    commit(&mut db, moving);
    assert_eq!(event_information(&db, None).unwrap(), [moving]);
    db.remove(&moving).unwrap();
    assert_eq!(event_information(&db, None).unwrap(), []);
    assert_eq!(alarms(&db), []);
    assert_eq!(
        enrollments(&db, AcknowledgmentFilter::ALL, None).unwrap(),
        [(quiet, EventState::NORMAL)]
    );

    // Added again in alarm, the object answers as it did.
    db.add(Box::new(alarming_binary_input(1))).unwrap();
    commit(&mut db, moving);
    assert_eq!(event_information(&db, None).unwrap(), [moving]);
    assert_eq!(alarms(&db), [moving]);
}
