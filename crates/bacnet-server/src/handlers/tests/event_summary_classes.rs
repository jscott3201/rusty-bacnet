//! The answers of GetEventInformation, GetAlarmSummary and
//! GetEnrollmentSummary for one device with several Notification Classes,
//! objects in several event states, and objects that name a missing or a
//! duplicated class (#2920). They pin what a request answers, not how it
//! finds the classes, so a change to the lookup must leave them alone.
//!
//! GetEventInformation answers in object-identifier order, which the test
//! pins. The two summaries answer in the database's own order, which isn't
//! fixed between runs, so their entries are compared sorted.

use bacnet_objects::event::{EnrollmentSummaryCapability, EventTransition};
use bacnet_objects::notification_class::NotificationClass;
use bacnet_objects::property_metadata::PropertyMetadata;
use bacnet_services::alarm_event::{EventSummary, GetEventInformationAck};
use bacnet_services::alarm_summary::{AlarmSummaryEntry, GetAlarmSummaryAck};
use bacnet_services::enrollment_summary::{
    EnrollmentSummaryEntry, GetEnrollmentSummaryAck, GetEnrollmentSummaryRequest,
};
use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::enums::{AcknowledgmentFilter, EventType, NotifyType};
use bacnet_types::error::RemoteError;
use std::borrow::Cow;

use bacnet_device_core::event::{EventSummaryFault, GetEventInformationBudget};

use super::*;

/// An object that serves all three services: the six properties
/// GetEventInformation reads, and an enrollment-summary capability.
struct Reporting {
    oid: ObjectIdentifier,
    name: String,
    advertised: Vec<PropertyIdentifier>,
    values: Vec<(PropertyIdentifier, PropertyValue)>,
    capability: Option<EnrollmentSummaryCapability>,
}

/// What one [`Reporting`] object holds.
#[derive(Clone, Copy)]
struct State {
    instance: u32,
    event_state: EventState,
    acknowledged: EventTransitionBits,
    notify_type: NotifyType,
    event_enable: EventTransitionBits,
    class: u32,
    event_type: EventType,
    last_transition: Option<EventTransition>,
}

impl Reporting {
    fn new(state: State) -> Self {
        let State { instance, .. } = state;
        Self {
            oid: input(instance),
            name: format!("REPORTING-{instance}"),
            advertised: vec![
                PropertyIdentifier::EVENT_STATE,
                PropertyIdentifier::ACKED_TRANSITIONS,
                PropertyIdentifier::EVENT_TIME_STAMPS,
                PropertyIdentifier::NOTIFY_TYPE,
                PropertyIdentifier::EVENT_ENABLE,
                PropertyIdentifier::NOTIFICATION_CLASS,
            ],
            values: vec![
                (
                    PropertyIdentifier::EVENT_STATE,
                    PropertyValue::Enumerated(state.event_state.to_raw()),
                ),
                (
                    PropertyIdentifier::ACKED_TRANSITIONS,
                    bits(state.acknowledged),
                ),
                (
                    PropertyIdentifier::EVENT_TIME_STAMPS,
                    PropertyValue::List(
                        timestamps(instance)
                            .map(|sequence| PropertyValue::Unsigned(sequence.into()))
                            .to_vec(),
                    ),
                ),
                (
                    PropertyIdentifier::NOTIFY_TYPE,
                    PropertyValue::Enumerated(state.notify_type.to_raw()),
                ),
                (PropertyIdentifier::EVENT_ENABLE, bits(state.event_enable)),
                (
                    PropertyIdentifier::NOTIFICATION_CLASS,
                    PropertyValue::Unsigned(state.class.into()),
                ),
            ],
            capability: Some(EnrollmentSummaryCapability {
                event_type: state.event_type,
                last_transition: state.last_transition,
            }),
        }
    }

    /// The same object with Event_Detection_Enable advertised and false.
    fn detection_disabled(mut self) -> Self {
        self.advertised
            .push(PropertyIdentifier::EVENT_DETECTION_ENABLE);
        self.values.push((
            PropertyIdentifier::EVENT_DETECTION_ENABLE,
            PropertyValue::Boolean(false),
        ));
        self
    }
}

impl BACnetObject for Reporting {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.oid
    }

    fn object_name(&self) -> &str {
        &self.name
    }

    fn read_property(
        &self,
        property: PropertyIdentifier,
        _array_index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        self.values
            .iter()
            .find(|(candidate, _)| *candidate == property)
            .map(|(_, value)| value.clone())
            .ok_or(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::UNKNOWN_PROPERTY,
            ))
    }

    fn write_property(
        &mut self,
        _property: PropertyIdentifier,
        _array_index: Option<u32>,
        _value: PropertyValue,
        _priority: Option<u8>,
    ) -> Result<(), Error> {
        Err(Error::protocol(
            ErrorClass::PROPERTY,
            ErrorCode::WRITE_ACCESS_DENIED,
        ))
    }

    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        crate::test_rows::read_only(&self.advertised)
    }

    fn event_reporting(&self) -> Option<&dyn bacnet_objects::traits::EventReporting> {
        Some(self)
    }

    fn event_reporting_mut(&mut self) -> Option<&mut dyn bacnet_objects::traits::EventReporting> {
        Some(self)
    }
}

impl bacnet_objects::traits::EventReporting for Reporting {
    fn enrollment_summary_capability(&self) -> Option<EnrollmentSummaryCapability> {
        self.capability
    }
}

fn input(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).unwrap()
}

fn bits(bits: EventTransitionBits) -> PropertyValue {
    PropertyValue::BitString {
        unused_bits: 5,
        data: vec![bits.to_bacnet()],
    }
}

/// Object `instance`'s three event timestamps, as sequence numbers of its
/// own so every summary is told apart.
fn timestamps(instance: u32) -> [u16; 3] {
    let base = u16::try_from(instance * 10).unwrap();
    [base + 1, base + 2, base + 3]
}

/// Each class's priorities, by class number: no two alike, so a summary
/// given the wrong class's priorities shows it.
fn priorities(class: u32) -> [u8; 3] {
    let base = u8::try_from(class * 10).unwrap();
    [base, base + 1, base + 2]
}

fn class(instance: u32, number: u32) -> NotificationClass {
    let mut class = NotificationClass::new(instance, format!("NC-{instance}")).unwrap();
    class.notification_class = number;
    class.priority = priorities(number);
    class
}

const UNACKED_OFFNORMAL: EventTransitionBits =
    EventTransitionBits::TO_FAULT.union(EventTransitionBits::TO_NORMAL);
const UNACKED_NORMAL: EventTransitionBits =
    EventTransitionBits::TO_OFFNORMAL.union(EventTransitionBits::TO_FAULT);

/// The event-initiating objects of [`device`], by instance from 1: one
/// object per row of the three services' selection rules.
fn reporting_states() -> [State; 6] {
    let all = EventTransitionBits::all();
    [
        // In alarm, unacknowledged: in all three answers.
        State {
            instance: 1,
            event_state: EventState::OFFNORMAL,
            acknowledged: UNACKED_OFFNORMAL,
            notify_type: NotifyType::ALARM,
            event_enable: all,
            class: 1,
            event_type: EventType::CHANGE_OF_STATE,
            last_transition: Some(EventTransition::ToOffnormal),
        },
        // NORMAL and acknowledged: in GetEnrollmentSummary only.
        State {
            instance: 2,
            event_state: EventState::NORMAL,
            acknowledged: all,
            notify_type: NotifyType::EVENT,
            event_enable: all,
            class: 2,
            event_type: EventType::OUT_OF_RANGE,
            last_transition: Some(EventTransition::ToNormal),
        },
        // FAULT, acknowledged.
        State {
            instance: 3,
            event_state: EventState::FAULT,
            acknowledged: all,
            notify_type: NotifyType::ALARM,
            event_enable: EventTransitionBits::TO_FAULT,
            class: 3,
            event_type: EventType::OUT_OF_RANGE,
            last_transition: Some(EventTransition::ToFault),
        },
        // Off normal but an event, not an alarm: not in GetAlarmSummary.
        State {
            instance: 4,
            event_state: EventState::HIGH_LIMIT,
            acknowledged: UNACKED_OFFNORMAL,
            notify_type: NotifyType::EVENT,
            event_enable: all,
            class: 2,
            event_type: EventType::OUT_OF_RANGE,
            last_transition: Some(EventTransition::ToOffnormal),
        },
        // Back to NORMAL with the return unacknowledged: active for
        // GetEventInformation, not in alarm.
        State {
            instance: 5,
            event_state: EventState::NORMAL,
            acknowledged: UNACKED_NORMAL,
            notify_type: NotifyType::ALARM,
            event_enable: all,
            class: 1,
            event_type: EventType::CHANGE_OF_STATE,
            last_transition: Some(EventTransition::ToNormal),
        },
        // Detection off, naming a class that doesn't exist: in no answer,
        // and no service looks its class up.
        State {
            instance: 6,
            event_state: EventState::LOW_LIMIT,
            acknowledged: UNACKED_OFFNORMAL,
            notify_type: NotifyType::ALARM,
            event_enable: all,
            class: 99,
            event_type: EventType::OUT_OF_RANGE,
            last_transition: Some(EventTransition::ToOffnormal),
        },
    ]
}

/// Classes 1 to 3, each the class of its own instance, the reporting
/// objects, and one object that reports no events.
fn device() -> ObjectDatabase {
    let mut db = ObjectDatabase::new();
    for number in [3, 1, 2] {
        db.add(Box::new(class(number, number))).unwrap();
    }
    for state in reporting_states() {
        let object = Reporting::new(state);
        let object = if state.instance == 6 {
            object.detection_disabled()
        } else {
            object
        };
        db.add(Box::new(object)).unwrap();
    }
    let mut quiet = Reporting::new(reporting_states()[0]);
    quiet.oid = input(7);
    quiet.name = "QUIET-7".into();
    quiet.advertised.clear();
    quiet.capability = None;
    db.add(Box::new(quiet)).unwrap();
    db
}

/// Object 0, in alarm, unacknowledged, naming class 7, which no class has.
/// It sorts first, so a cursor at it skips it.
fn missing_class_object() -> Reporting {
    Reporting::new(State {
        instance: 0,
        event_state: EventState::OFFNORMAL,
        acknowledged: UNACKED_OFFNORMAL,
        notify_type: NotifyType::ALARM,
        event_enable: EventTransitionBits::all(),
        class: 7,
        event_type: EventType::CHANGE_OF_STATE,
        last_transition: Some(EventTransition::ToOffnormal),
    })
}

fn event_summary(state: State) -> EventSummary {
    EventSummary {
        object_identifier: input(state.instance),
        event_state: state.event_state,
        acknowledged_transitions: state.acknowledged,
        event_timestamps: timestamps(state.instance).map(BACnetTimeStamp::SequenceNumber),
        notify_type: state.notify_type,
        event_enable: state.event_enable,
        event_priorities: priorities(state.class).map(u32::from),
    }
}

/// [`device`]'s GetEventInformation answer: objects 1, 3, 4 and 5, each
/// with its own class's priorities.
fn expected_event_information() -> BytesMut {
    let states = reporting_states();
    let mut encoded = BytesMut::new();
    GetEventInformationAck {
        list_of_event_summaries: [0, 2, 3, 4].map(|row| event_summary(states[row])).to_vec(),
        more_events: false,
    }
    .encode(&mut encoded)
    .unwrap();
    encoded
}

/// [`device`]'s GetAlarmSummary entries: objects 1 and 3.
fn expected_alarms() -> Vec<AlarmSummaryEntry> {
    let states = reporting_states();
    [0, 2]
        .map(|row| AlarmSummaryEntry {
            object_identifier: input(states[row].instance),
            alarm_state: states[row].event_state,
            acknowledged_transitions: states[row].acknowledged,
        })
        .to_vec()
}

/// [`device`]'s GetEnrollmentSummary entries: objects 1 to 5, each with
/// its class's priority for its latest transition.
fn expected_enrollments() -> Vec<EnrollmentSummaryEntry> {
    reporting_states()[..5]
        .iter()
        .map(|state| EnrollmentSummaryEntry {
            object_identifier: input(state.instance),
            event_type: state.event_type,
            event_state: state.event_state,
            priority: priorities(state.class)[state.last_transition.unwrap().index()],
            notification_class: Some(state.class),
        })
        .collect()
}

/// GetEventInformation's ACK from `cursor`, through the unbounded handler
/// and the configured one, which must agree.
fn event_information(
    db: &ObjectDatabase,
    cursor: Option<ObjectIdentifier>,
) -> Result<BytesMut, EventInformationFailure> {
    let mut request = BytesMut::new();
    bacnet_services::alarm_event::GetEventInformationRequest {
        last_received_object_identifier: cursor,
    }
    .encode(&mut request);
    let mut unbounded = BytesMut::new();
    let unbounded_result = handle_get_event_information(db, &request, &mut unbounded);
    let mut configured = BytesMut::new();
    let configured_result = handle_get_event_information_configured(
        db,
        &request,
        &mut configured,
        GetEventInformationBudget::default(),
    );
    match (&unbounded_result, &configured_result) {
        (Ok(()), Ok(())) => assert_eq!(unbounded, configured),
        (Err(error), Err(EventInformationFailure::Projection(problem))) => {
            assert_operational_problem(error);
            assert_operational_problem(&problem.to_error());
        }
        (unbounded, configured) => panic!("unbounded {unbounded:?}, configured {configured:?}"),
    }
    configured_result.map(|()| configured)
}

/// GetAlarmSummary's entries, sorted, through the plain handler and the
/// budgeted one, which must agree.
fn alarms(db: &ObjectDatabase) -> Vec<AlarmSummaryEntry> {
    let mut plain = BytesMut::new();
    handle_get_alarm_summary(db, &mut plain).unwrap();
    let mut budgeted = BytesMut::new();
    handle_get_alarm_summary_budgeted(
        db,
        &mut budgeted,
        crate::server::GetAlarmSummaryBudget::default(),
    )
    .unwrap();
    assert_eq!(plain, budgeted);
    let mut entries = GetAlarmSummaryAck::decode(&plain).unwrap().entries;
    entries.sort_by_key(|entry| entry.object_identifier.encode());
    entries
}

/// GetEnrollmentSummary's entries for every enrollment, sorted, through the
/// plain handler and the budgeted one, which must agree.
fn enrollments(db: &ObjectDatabase) -> Result<Vec<EnrollmentSummaryEntry>, Error> {
    let mut request = BytesMut::new();
    GetEnrollmentSummaryRequest {
        acknowledgment_filter: AcknowledgmentFilter::ALL,
        enrollment_filter: None,
        event_state_filter: None,
        event_type_filter: None,
        priority_filter: None,
        notification_class_filter: None,
    }
    .encode(&mut request);
    let mut plain = BytesMut::new();
    let plain_result = handle_get_enrollment_summary(db, &request, &mut plain);
    let mut budgeted = BytesMut::new();
    let budgeted_result = handle_get_enrollment_summary_budgeted(
        db,
        &request,
        &mut budgeted,
        crate::server::GetEnrollmentSummaryBudget::default(),
    );
    match (&plain_result, budgeted_result) {
        (Ok(()), Ok(())) => assert_eq!(plain, budgeted),
        (Err(plain), Err(EnrollmentSummaryFailure::Service(budgeted))) => {
            assert_eq!(format!("{plain:?}"), format!("{budgeted:?}"))
        }
        (plain, budgeted) => panic!("plain {plain:?}, budgeted {budgeted:?}"),
    }
    plain_result?;
    let mut entries = GetEnrollmentSummaryAck::decode(&plain).unwrap().entries;
    entries.sort_by_key(|entry| entry.object_identifier.encode());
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

#[test]
fn several_classes_each_summary_carries_its_own_class() {
    let db = device();
    assert_eq!(
        event_information(&db, None).unwrap(),
        expected_event_information()
    );
    assert_eq!(alarms(&db), expected_alarms());
    assert_eq!(enrollments(&db).unwrap(), expected_enrollments());
}

/// An object naming a class that doesn't exist fails GetEventInformation
/// with MissingClass when the request reaches it, and not when the cursor
/// is past it. GetAlarmSummary reads no class; GetEnrollmentSummary fails.
#[test]
fn a_missing_class_fails_the_requests_that_read_it() {
    let mut db = device();
    db.add(Box::new(missing_class_object())).unwrap();

    let Err(EventInformationFailure::Projection(problem)) = event_information(&db, None) else {
        panic!("a missing class must fail the request");
    };
    assert_eq!(problem.object_identifier, input(0));
    assert!(
        matches!(problem.fault, EventSummaryFault::MissingClass(7)),
        "{:?}",
        problem.fault
    );
    assert_eq!(
        event_information(&db, Some(input(0))).unwrap(),
        expected_event_information()
    );

    let mut expected = vec![AlarmSummaryEntry {
        object_identifier: input(0),
        alarm_state: EventState::OFFNORMAL,
        acknowledged_transitions: UNACKED_OFFNORMAL,
    }];
    expected.extend(expected_alarms());
    assert_eq!(alarms(&db), expected);

    assert_operational_problem(&enrollments(&db).unwrap_err());
}

/// Two classes with the number object 2 names fail GetEventInformation at
/// object 2 with DuplicateClass. GetEnrollmentSummary finds a class by its
/// instance, so the second class changes nothing there; nor does a
/// duplicated number no object names change anything.
#[test]
fn a_duplicated_class_fails_only_where_an_object_names_it() {
    let mut db = device();
    db.add(Box::new(class(8, 2))).unwrap();
    let Err(EventInformationFailure::Projection(problem)) = event_information(&db, None) else {
        panic!("a duplicated class must fail the request");
    };
    assert_eq!(problem.object_identifier, input(2));
    assert!(
        matches!(problem.fault, EventSummaryFault::DuplicateClass(2)),
        "{:?}",
        problem.fault
    );
    assert_eq!(alarms(&db), expected_alarms());
    assert_eq!(enrollments(&db).unwrap(), expected_enrollments());

    let mut unnamed = device();
    unnamed.add(Box::new(class(10, 25))).unwrap();
    unnamed.add(Box::new(class(11, 25))).unwrap();
    assert_eq!(
        event_information(&unnamed, None).unwrap(),
        expected_event_information()
    );
    assert_eq!(alarms(&unnamed), expected_alarms());
    assert_eq!(enrollments(&unnamed).unwrap(), expected_enrollments());
}

/// GetEventInformation finds a class by its Notification_Class value, not
/// its instance: renumbering class 3 to 4, and class 9 to 3, gives object 3
/// class 9's priorities.
#[test]
fn event_information_finds_a_class_by_its_number() {
    let mut db = device();
    db.get_mut(&ObjectIdentifier::new(ObjectType::NOTIFICATION_CLASS, 3).unwrap())
        .unwrap()
        .write_property(
            PropertyIdentifier::NOTIFICATION_CLASS,
            None,
            PropertyValue::Unsigned(4),
            None,
        )
        .unwrap();
    let mut renumbered = class(9, 3);
    renumbered.priority = [90, 91, 92];
    db.add(Box::new(renumbered)).unwrap();

    let states = reporting_states();
    let mut summaries = [0, 2, 3, 4].map(|row| event_summary(states[row]));
    summaries[1].event_priorities = [90, 91, 92];
    let mut expected = BytesMut::new();
    GetEventInformationAck {
        list_of_event_summaries: summaries.to_vec(),
        more_events: false,
    }
    .encode(&mut expected)
    .unwrap();
    assert_eq!(event_information(&db, None).unwrap(), expected);
    // GetEnrollmentSummary still finds class 3 by its instance.
    assert_eq!(enrollments(&db).unwrap(), expected_enrollments());
}
