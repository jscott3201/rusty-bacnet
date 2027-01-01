//! What GetEventInformation, GetAlarmSummary and GetEnrollmentSummary
//! answer for the built-in objects that are in no alarm, and as one moves
//! into and out of an answer (#2920).
//!
//! An object in NORMAL with every transition acknowledged is in no
//! GetEventInformation or GetAlarmSummary answer, and in no
//! GetEnrollmentSummary answer whose filters leave such objects out. A
//! request reads only the objects that can be in its answer, so it doesn't
//! resolve that object's Notification Class and a missing one doesn't fail
//! it. Once the object leaves NORMAL the request reads it and fails as any
//! request does on an object it can't summarize.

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
    .encode(&mut request)
    .unwrap();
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

/// A Binary Input naming class 5, which doesn't exist, in NORMAL with
/// nothing to acknowledge: GetEventInformation and GetAlarmSummary answer
/// without it, and so does GetEnrollmentSummary under the filters that
/// leave it out. An unfiltered GetEnrollmentSummary has it in its answer
/// and fails. Once it goes to OFFNORMAL every request that summarizes it
/// fails, until the class is there.
#[test]
fn a_missing_class_fails_only_the_requests_whose_answer_has_the_object() {
    let active = Some(EnrollmentSummaryEventStateFilter::ACTIVE);
    let mut db = ObjectDatabase::new();
    let mut input = alarming_binary_input(1);
    input
        .write_property(
            PropertyIdentifier::NOTIFICATION_CLASS,
            None,
            PropertyValue::Unsigned(5),
            None,
        )
        .unwrap();
    db.add(Box::new(input)).unwrap();
    let input = binary_input(1);

    assert_eq!(event_information(&db, None).unwrap(), []);
    assert_eq!(alarms(&db), []);
    assert_eq!(
        enrollments(&db, AcknowledgmentFilter::NOT_ACKED, None).unwrap(),
        []
    );
    assert_eq!(
        enrollments(&db, AcknowledgmentFilter::ALL, active).unwrap(),
        []
    );
    assert_operational_problem(&enrollments(&db, AcknowledgmentFilter::ALL, None).unwrap_err());

    // In OFFNORMAL the object is in every answer, and its class is needed.
    commit(&mut db, input);
    let Err(EventInformationFailure::Projection(problem)) = event_information(&db, None) else {
        panic!("an object in alarm naming a missing class must fail the request");
    };
    assert_eq!(problem.object_identifier, input);
    assert!(
        matches!(problem.fault, EventSummaryFault::MissingClass(5)),
        "{:?}",
        problem.fault
    );
    // A cursor at the object is past it, so nothing reads it.
    assert_eq!(event_information(&db, Some(input)).unwrap(), []);
    // GetAlarmSummary reads no class.
    assert_eq!(alarms(&db), [input]);
    for (acknowledgment, event_state) in [
        (AcknowledgmentFilter::ALL, None),
        (AcknowledgmentFilter::NOT_ACKED, None),
        (AcknowledgmentFilter::ALL, active),
    ] {
        assert_operational_problem(&enrollments(&db, acknowledgment, event_state).unwrap_err());
    }

    let mut class = NotificationClass::new(5, "NC-5").unwrap();
    class.ack_required = EventTransitionBits::all();
    db.add(Box::new(class)).unwrap();
    assert_eq!(event_information(&db, None).unwrap(), [input]);
    assert_eq!(alarms(&db), [input]);
    // Committed with no class to ask for an acknowledgment, so acknowledged.
    assert_eq!(
        enrollments(&db, AcknowledgmentFilter::NOT_ACKED, None).unwrap(),
        []
    );
    for (acknowledgment, event_state) in [
        (AcknowledgmentFilter::ALL, None),
        (AcknowledgmentFilter::ALL, active),
    ] {
        assert_eq!(
            enrollments(&db, acknowledgment, event_state).unwrap(),
            [(input, EventState::OFFNORMAL)]
        );
    }
}

/// A quiet object naming a missing class doesn't fail a
/// GetEnrollmentSummary whose notification-class or event-type filter
/// leaves it out: both are known from the object, before its class is
/// resolved. A filter that keeps it still fails over the class.
#[test]
fn a_quiet_object_left_out_by_a_class_or_type_filter_fails_nothing() {
    let mut db = ObjectDatabase::new();
    db.add(Box::new(
        AnalogInputObject::new(1, "AI-1", EngineeringUnits::DEGREES_CELSIUS).unwrap(),
    ))
    .unwrap();
    let ask = |notification_class_filter, event_type_filter| {
        let mut request = BytesMut::new();
        GetEnrollmentSummaryRequest {
            acknowledgment_filter: AcknowledgmentFilter::ALL,
            enrollment_filter: None,
            event_state_filter: None,
            event_type_filter,
            priority_filter: None,
            notification_class_filter,
        }
        .encode(&mut request)
        .unwrap();
        let mut ack = BytesMut::new();
        handle_get_enrollment_summary_budgeted(
            &db,
            &request,
            &mut ack,
            crate::server::GetEnrollmentSummaryBudget::default(),
        )
        .map(|()| GetEnrollmentSummaryAck::decode(&ack).unwrap().entries.len())
    };
    use bacnet_types::enums::EventType;
    // The input names class 0, which doesn't exist, and reports OUT_OF_RANGE.
    assert_eq!(ask(Some(1), None).unwrap(), 0);
    assert_eq!(ask(None, Some(EventType::CHANGE_OF_STATE)).unwrap(), 0);
    assert!(matches!(
        ask(Some(0), None),
        Err(EnrollmentSummaryFailure::Service(_))
    ));
    assert!(matches!(
        ask(None, Some(EventType::OUT_OF_RANGE)),
        Err(EnrollmentSummaryFailure::Service(_))
    ));
    assert!(matches!(
        ask(None, None),
        Err(EnrollmentSummaryFailure::Service(_))
    ));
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
