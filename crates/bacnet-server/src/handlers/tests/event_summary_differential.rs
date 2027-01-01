//! The event index against a read of every object (#2920).
//!
//! GetEventInformation, GetAlarmSummary and GetEnrollmentSummary read only
//! the objects the database's event index gives them. Here a seeded run of
//! writes, faults, acknowledgments, sweeps, adds and removals goes over a
//! database of every built-in type, with two custom objects whose event
//! state moves behind a shared borrow. After each step every service, under
//! several cursors and filters, must give the octets, or the refusal, that
//! the same handler gives when it reads every object.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use bacnet_device_core::event::{
    GetEventInformationBudget, acknowledge, after_write,
    handle_get_event_information_configured_reading_every_object, sweep,
};
use bacnet_objects::catalogue::representatives;
use bacnet_objects::creation::{builtin_constructor, builtin_createable_types};
use bacnet_objects::event::{EnrollmentSummaryCapability, EventTransition};
use bacnet_objects::notification_class::NotificationClass;
use bacnet_objects::property_metadata::PropertyMetadata;
use bacnet_services::alarm_event::{GetEventInformationAck, GetEventInformationRequest};
use bacnet_services::alarm_summary::GetAlarmSummaryAck;
use bacnet_services::enrollment_summary::{GetEnrollmentSummaryAck, GetEnrollmentSummaryRequest};
use bacnet_time::Instant;
use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::enums::{
    AcknowledgmentFilter, EnrollmentSummaryEventStateFilter as StateFilter, EventType, Reliability,
};

use super::*;
use crate::handlers::{
    handle_get_alarm_summary_reading_every_object,
    handle_get_enrollment_summary_reading_every_object,
};

mod drive;

/// The steps of the run; each is followed by [`Run::compare`].
const STEPS: u32 = 2_500;

/// xorshift64*, seeded: the run is the same every time.
struct Rng(u64);

impl Rng {
    /// A generator of `oid`'s own, for a choice made inside a visit of
    /// every object: the visit's order isn't the same from run to run.
    fn of(salt: u64, oid: ObjectIdentifier) -> Self {
        let mut rng = Self((salt ^ (u64::from(u32::from_be_bytes(oid.encode())) << 20)) | 1);
        rng.next();
        rng
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap()
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

/// What a [`Hidden`] object serves, shared with the test, which changes it
/// with no borrow of the database at all.
#[derive(Default)]
struct HiddenState {
    event_state: AtomicU32,
    unacknowledged: AtomicU32,
    class: AtomicU32,
    /// Its Notify_Type doesn't read: a summary of it fails.
    broken: AtomicBool,
}

/// An event-initiating object that doesn't say where it stands, so the
/// index must read it on every request.
struct Hidden {
    oid: ObjectIdentifier,
    name: String,
    state: Arc<HiddenState>,
}

const HIDDEN_ROWS: [PropertyIdentifier; 6] = [
    PropertyIdentifier::EVENT_STATE,
    PropertyIdentifier::ACKED_TRANSITIONS,
    PropertyIdentifier::EVENT_TIME_STAMPS,
    PropertyIdentifier::NOTIFY_TYPE,
    PropertyIdentifier::EVENT_ENABLE,
    PropertyIdentifier::NOTIFICATION_CLASS,
];

fn bits(raw: u8) -> PropertyValue {
    PropertyValue::BitString {
        unused_bits: 5,
        data: vec![raw << 5],
    }
}

impl BACnetObject for Hidden {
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
        let state = &self.state;
        let unknown = Error::protocol(ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY);
        match property {
            PropertyIdentifier::EVENT_STATE => Ok(PropertyValue::Enumerated(
                state.event_state.load(Ordering::Relaxed),
            )),
            PropertyIdentifier::ACKED_TRANSITIONS => {
                let unacknowledged = state.unacknowledged.load(Ordering::Relaxed) as u8;
                Ok(bits(!unacknowledged & 0b111))
            }
            PropertyIdentifier::EVENT_TIME_STAMPS => Ok(PropertyValue::List(
                [1, 2, 3].map(PropertyValue::Unsigned).to_vec(),
            )),
            PropertyIdentifier::NOTIFY_TYPE if state.broken.load(Ordering::Relaxed) => Err(unknown),
            PropertyIdentifier::NOTIFY_TYPE => Ok(PropertyValue::Enumerated(0)),
            PropertyIdentifier::EVENT_ENABLE => Ok(bits(0b111)),
            PropertyIdentifier::NOTIFICATION_CLASS => Ok(PropertyValue::Unsigned(
                state.class.load(Ordering::Relaxed).into(),
            )),
            _ => Err(unknown),
        }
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
        crate::test_rows::read_only(&HIDDEN_ROWS)
    }

    fn event_reporting(&self) -> Option<&dyn bacnet_objects::traits::EventReporting> {
        Some(self)
    }

    fn event_reporting_mut(&mut self) -> Option<&mut dyn bacnet_objects::traits::EventReporting> {
        Some(self)
    }
}

impl bacnet_objects::traits::EventReporting for Hidden {
    fn enrollment_summary_capability(&self) -> Option<EnrollmentSummaryCapability> {
        Some(EnrollmentSummaryCapability {
            event_type: EventType::OUT_OF_RANGE,
            last_transition: Some(EventTransition::ToOffnormal),
        })
    }
}

/// An answer's octets, or how the request was refused.
type Outcome = Result<Vec<u8>, String>;

fn outcome<E: core::fmt::Debug>(result: Result<(), E>, ack: BytesMut) -> Outcome {
    result.map(|()| ack.to_vec()).map_err(|e| format!("{e:?}"))
}

fn event_information(
    db: &ObjectDatabase,
    cursor: Option<ObjectIdentifier>,
    index: bool,
) -> Outcome {
    let mut request = BytesMut::new();
    GetEventInformationRequest {
        last_received_object_identifier: cursor,
    }
    .encode(&mut request);
    let mut ack = BytesMut::new();
    let budget = GetEventInformationBudget::default();
    let result = if index {
        handle_get_event_information_configured(db, &request, &mut ack, budget)
    } else {
        handle_get_event_information_configured_reading_every_object(db, &request, &mut ack, budget)
    };
    outcome(result, ack)
}

fn alarm_summary(db: &ObjectDatabase, index: bool) -> Outcome {
    let mut ack = BytesMut::new();
    let budget = crate::server::GetAlarmSummaryBudget::default();
    let result = if index {
        handle_get_alarm_summary_budgeted(db, &mut ack, budget)
    } else {
        handle_get_alarm_summary_reading_every_object(db, &mut ack, budget)
    };
    outcome(result, ack)
}

fn enrollment_summary(
    db: &ObjectDatabase,
    request: &GetEnrollmentSummaryRequest,
    index: bool,
) -> Outcome {
    let mut encoded = BytesMut::new();
    request.encode(&mut encoded).unwrap();
    let mut ack = BytesMut::new();
    let budget = crate::server::GetEnrollmentSummaryBudget::default();
    let result = if index {
        handle_get_enrollment_summary_budgeted(db, &encoded, &mut ack, budget)
    } else {
        handle_get_enrollment_summary_reading_every_object(db, &encoded, &mut ack, budget)
    };
    outcome(result, ack)
}

/// The filters each step asks GetEnrollmentSummary with: the ones that
/// admit an object in NORMAL with nothing to acknowledge, and the ones that
/// don't, so both of the request's walks are held to the reference.
fn enrollment_requests() -> Vec<GetEnrollmentSummaryRequest> {
    let request = |acknowledgment_filter, event_state_filter, notification_class_filter| {
        GetEnrollmentSummaryRequest {
            acknowledgment_filter,
            enrollment_filter: None,
            event_state_filter,
            event_type_filter: None,
            priority_filter: None,
            notification_class_filter,
        }
    };
    use AcknowledgmentFilter as A;
    vec![
        request(A::ALL, None, None),
        request(A::ACKED, None, None),
        request(A::NOT_ACKED, None, None),
        request(A::ALL, Some(StateFilter::OFFNORMAL), None),
        request(A::ALL, Some(StateFilter::FAULT), None),
        request(A::ALL, Some(StateFilter::NORMAL), None),
        request(A::ALL, Some(StateFilter::ALL), None),
        request(A::ALL, Some(StateFilter::ACTIVE), None),
        request(A::NOT_ACKED, Some(StateFilter::ACTIVE), None),
        request(A::ACKED, Some(StateFilter::NORMAL), None),
        request(A::ALL, Some(StateFilter::ACTIVE), Some(1)),
        request(A::ALL, None, Some(2)),
    ]
}

/// What the run saw, so the test can say it wasn't vacuous.
#[derive(Default)]
struct Seen {
    cases: u32,
    refusals: u32,
    event_summaries: u32,
    alarms: u32,
    enrollments: u32,
    acknowledged: u32,
    /// Acknowledgments that left a built-in object quiet.
    acknowledged_to_quiet: u32,
    /// The object types GetEventInformation summarized at least once.
    summarized: BTreeSet<u32>,
}

struct Run {
    db: ObjectDatabase,
    rng: Rng,
    hidden: Vec<(ObjectIdentifier, Arc<HiddenState>)>,
    requests: Vec<GetEnrollmentSummaryRequest>,
    seen: Seen,
    now: u64,
}

impl Run {
    fn new(seed: u64) -> Self {
        let mut db = ObjectDatabase::new();
        for object in representatives() {
            // A second Device isn't an object a database takes.
            let _ = db.add(object);
        }
        // Class 0 is the one a new built-in object names; the catalogue
        // brings class 1.
        for number in [0, 2, 3] {
            let mut class = NotificationClass::new(number, format!("class-{number}")).unwrap();
            class.notification_class = number;
            class.ack_required = EventTransitionBits::all();
            db.add(Box::new(class)).unwrap();
        }
        let mut hidden = Vec::new();
        for (object_type, instance) in [
            (ObjectType::ANALOG_INPUT, 900),
            (ObjectType::LARGE_ANALOG_VALUE, 901),
        ] {
            let oid = ObjectIdentifier::new(object_type, instance).unwrap();
            let state = Arc::new(HiddenState::default());
            state.class.store(2, Ordering::Relaxed);
            db.add(Box::new(Hidden {
                oid,
                name: format!("hidden-{instance}"),
                state: Arc::clone(&state),
            }))
            .unwrap();
            hidden.push((oid, state));
        }
        Self {
            db,
            rng: Rng(seed),
            hidden,
            requests: enrollment_requests(),
            seen: Seen::default(),
            now: 1,
        }
    }

    fn instant(&self) -> Instant {
        Instant::from_secs(self.now)
    }

    /// Every object, in identifier order: the database's own order isn't
    /// the same from one run to the next, and this run must be.
    fn objects(&self) -> Vec<ObjectIdentifier> {
        let mut objects = self.db.list_objects();
        objects.sort_by_key(ObjectIdentifier::encode);
        objects
    }

    fn any_object(&mut self) -> ObjectIdentifier {
        let objects = self.objects();
        self.rng.pick(&objects)
    }

    /// An object that lends event reporting, most of the time.
    fn a_reporter(&mut self) -> ObjectIdentifier {
        for _ in 0..8 {
            let oid = self.any_object();
            if self
                .db
                .get(&oid)
                .is_some_and(|object| object.event_reporting().is_some())
            {
                return oid;
            }
        }
        self.any_object()
    }

    fn step(&mut self) {
        self.now += 1;
        match self.rng.below(25) {
            0..=2 => self.fault_or_clear(),
            4..=6 => self.write(),
            3 | 7 | 22..=24 => self.acknowledge(),
            8 => {
                let now = self.instant();
                sweep(&mut self.db, now, |_, _| {});
            }
            9 => self.add(),
            10 => self.remove(),
            11..=13 => self.move_hidden(),
            14 => self.visit_every_object(),
            15..=17 => self.repair(),
            18..=20 => self.drive_a_reporter(),
            _ => self.lose_or_restore_a_class(),
        }
    }

    /// Set or clear a fault through the object's own Reliability, then let
    /// its detector see it: the way any built-in reporter leaves NORMAL.
    fn fault_or_clear(&mut self) {
        let oid = self.a_reporter();
        let reliability = self.rng.pick(&[
            Reliability::NO_SENSOR,
            Reliability::NO_FAULT_DETECTED,
            Reliability::NO_FAULT_DETECTED,
            Reliability::COMMUNICATION_FAILURE,
        ]);
        if let Some(eval) = self
            .db
            .get_mut(&oid)
            .and_then(|object| object.reliability_eval())
        {
            let _ = eval.set_reliability(reliability);
        }
        let now = self.instant();
        let _ = after_write(&mut self.db, &oid, now);
    }

    /// A write of one of the properties the three services read or the
    /// detectors follow; most are refused by most objects, which is a
    /// mutable borrow all the same.
    fn write(&mut self) {
        use PropertyIdentifier as P;
        let oid = self.a_reporter();
        let class = self.rng.pick(&[0, 1, 1, 2, 2, 3, 3, 77]);
        let transitions = self.rng.pick(&[0b111, 0b111, 0b101, 0b000]);
        let (property, value) = match self.rng.below(10) {
            0 | 1 => (P::NOTIFICATION_CLASS, PropertyValue::Unsigned(class)),
            2 => (P::EVENT_ENABLE, bits(transitions)),
            3 => (
                P::NOTIFY_TYPE,
                PropertyValue::Enumerated(self.rng.below(2) as u32),
            ),
            4 => (
                P::EVENT_DETECTION_ENABLE,
                PropertyValue::Boolean(self.rng.below(4) != 0),
            ),
            5 => (P::OUT_OF_SERVICE, PropertyValue::Boolean(true)),
            6 => (
                P::PRESENT_VALUE,
                PropertyValue::Real(self.rng.pick(&[-500.0, 0.0, 500.0])),
            ),
            7 => (
                P::PRESENT_VALUE,
                PropertyValue::Enumerated(self.rng.below(2) as u32),
            ),
            8 => (
                P::LIMIT_ENABLE,
                PropertyValue::BitString {
                    unused_bits: 6,
                    data: vec![0b1100_0000],
                },
            ),
            _ => (P::ALARM_VALUE, PropertyValue::Enumerated(1)),
        };
        if let Some(object) = self.db.get_mut(&oid) {
            let _ = object.write_property(property, None, value, None);
        }
        let now = self.instant();
        let _ = after_write(&mut self.db, &oid, now);
    }

    /// Acknowledge one transition GetEventInformation reports unacknowledged.
    fn acknowledge(&mut self) {
        let Ok(ack) = event_information(&self.db, None, true) else {
            return;
        };
        let summaries = GetEventInformationAck::decode(&ack)
            .unwrap()
            .list_of_event_summaries;
        if summaries.is_empty() {
            return;
        }
        // Half the time, one back in NORMAL when there is one: its
        // acknowledgment can leave it quiet.
        let normal: Vec<_> = summaries
            .iter()
            .filter(|summary| summary.event_state == EventState::NORMAL)
            .collect();
        let summary = if !normal.is_empty() && self.rng.below(2) == 0 {
            normal[self.rng.below(normal.len())]
        } else {
            &summaries[self.rng.below(summaries.len())]
        };
        for (index, bit) in [
            EventTransitionBits::TO_OFFNORMAL,
            EventTransitionBits::TO_FAULT,
            EventTransitionBits::TO_NORMAL,
        ]
        .into_iter()
        .enumerate()
        {
            if summary.acknowledged_transitions.contains(bit) {
                continue;
            }
            let states = match index {
                0 => vec![
                    summary.event_state,
                    EventState::OFFNORMAL,
                    EventState::HIGH_LIMIT,
                    EventState::LOW_LIMIT,
                ],
                1 => vec![EventState::FAULT],
                _ => vec![EventState::NORMAL],
            };
            for state in states {
                if acknowledge(
                    &mut self.db,
                    summary.object_identifier,
                    state,
                    &summary.event_timestamps[index],
                )
                .is_ok()
                {
                    self.seen.acknowledged += 1;
                    // The case the index most has to get right: the last
                    // unacknowledged transition of an object in NORMAL,
                    // which turns it quiet under a mutable borrow.
                    let quiet = self
                        .db
                        .get(&summary.object_identifier)
                        .is_some_and(|object| {
                            object.event_standing() == bacnet_objects::traits::EventStanding::Quiet
                        });
                    self.seen.acknowledged_to_quiet += u32::from(quiet);
                    break;
                }
            }
        }
    }

    /// Create an object of a type CreateObject builds, or replace one.
    fn add(&mut self) {
        let types: Vec<ObjectType> = builtin_createable_types().collect();
        let object_type = self.rng.pick(&types);
        let instance = 1 + self.rng.below(3) as u32;
        let constructor = builtin_constructor(object_type).unwrap();
        let name = format!("made-{}-{instance}-{}", object_type.to_raw(), self.now);
        if let Ok(object) = constructor(instance, name, &[]) {
            let _ = self.db.add(object);
        }
    }

    fn remove(&mut self) {
        let oid = self.any_object();
        // The classes go and come back in `lose_or_restore_a_class`.
        if self.hidden.iter().any(|(hidden, _)| *hidden == oid)
            || oid.object_type() == ObjectType::NOTIFICATION_CLASS
        {
            return;
        }
        let _ = self.db.remove(&oid);
    }

    /// Move a hidden object's state with no borrow of the database.
    fn move_hidden(&mut self) {
        let index = self.rng.below(self.hidden.len());
        let state = &self.hidden[index].1;
        let event_state = self.rng.pick(&[
            EventState::NORMAL,
            EventState::NORMAL,
            EventState::OFFNORMAL,
            EventState::FAULT,
            EventState::HIGH_LIMIT,
        ]);
        state
            .event_state
            .store(event_state.to_raw(), Ordering::Relaxed);
        state.unacknowledged.store(
            self.rng.pick(&[0, 0, 0b001, 0b100, 0b111]),
            Ordering::Relaxed,
        );
        state
            .class
            .store(self.rng.pick(&[2, 2, 2, 3, 77]), Ordering::Relaxed);
        state
            .broken
            .store(self.rng.below(12) == 0, Ordering::Relaxed);
    }

    /// One pass over every object under the database's own visit, clearing
    /// or setting faults, then a sweep so the detectors see them.
    fn visit_every_object(&mut self) {
        let clear = self.rng.below(3) != 0;
        let salt = self.rng.next();
        self.db.for_each_object_mut(|oid, object| {
            let reliability = if clear || Rng::of(salt, oid).below(4) != 0 {
                Reliability::NO_FAULT_DETECTED
            } else {
                Reliability::NO_SENSOR
            };
            if let Some(eval) = object.reliability_eval() {
                let _ = eval.set_reliability(reliability);
            }
        });
        let now = self.instant();
        sweep(&mut self.db, now, |_, _| {});
    }

    /// Point every object at a class that exists and mend the hidden
    /// objects, so the run isn't one long refusal: a request fails for as
    /// long as one object in its answer names a class that is gone.
    fn repair(&mut self) {
        let salt = self.rng.next();
        self.db.for_each_object_mut(|oid, object| {
            let class = Rng::of(salt, oid).pick(&[0, 1, 2]);
            let _ = object.write_property(
                PropertyIdentifier::NOTIFICATION_CLASS,
                None,
                PropertyValue::Unsigned(class),
                None,
            );
        });
        for (_, state) in &self.hidden {
            state.class.store(2, Ordering::Relaxed);
            state.broken.store(false, Ordering::Relaxed);
        }
    }

    /// Take Notification Class 3 away, or put it back: objects that name it
    /// fail a request while it is gone, once they are in an answer.
    fn lose_or_restore_a_class(&mut self) {
        let oid = ObjectIdentifier::new(ObjectType::NOTIFICATION_CLASS, 3).unwrap();
        if self.db.get(&oid).is_some() {
            if self.rng.below(4) == 0 {
                let _ = self.db.remove(&oid);
            }
            return;
        }
        let mut class = NotificationClass::new(3, format!("class-3-{}", self.now)).unwrap();
        class.notification_class = 3;
        class.ack_required = EventTransitionBits::all();
        let _ = self.db.add(Box::new(class));
    }

    /// Every service, through the index and through a read of every object.
    fn compare(&mut self, step: u32) {
        let objects = self.objects();
        let mut cursors = vec![
            None,
            Some(ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 4_000_000).unwrap()),
        ];
        for _ in 0..3 {
            cursors.push(Some(self.rng.pick(&objects)));
        }
        for cursor in cursors {
            let index = event_information(&self.db, cursor, true);
            let every = event_information(&self.db, cursor, false);
            assert_eq!(
                index, every,
                "GetEventInformation from {cursor:?}, step {step}"
            );
            self.seen.cases += 1;
            match index {
                Ok(ack) => {
                    for summary in GetEventInformationAck::decode(&ack)
                        .unwrap()
                        .list_of_event_summaries
                    {
                        self.seen.event_summaries += 1;
                        self.seen
                            .summarized
                            .insert(summary.object_identifier.object_type().to_raw());
                    }
                }
                Err(_) => self.seen.refusals += 1,
            }
        }

        let index = alarm_summary(&self.db, true);
        assert_eq!(
            index,
            alarm_summary(&self.db, false),
            "GetAlarmSummary, step {step}"
        );
        self.seen.cases += 1;
        match index {
            Ok(ack) => {
                self.seen.alarms += GetAlarmSummaryAck::decode(&ack).unwrap().entries.len() as u32;
            }
            Err(_) => self.seen.refusals += 1,
        }

        for request in &self.requests {
            let index = enrollment_summary(&self.db, request, true);
            let every = enrollment_summary(&self.db, request, false);
            assert_eq!(
                index, every,
                "GetEnrollmentSummary {request:?}, step {step}"
            );
            self.seen.cases += 1;
            match index {
                Ok(ack) => {
                    self.seen.enrollments +=
                        GetEnrollmentSummaryAck::decode(&ack).unwrap().entries.len() as u32;
                }
                Err(_) => self.seen.refusals += 1,
            }
        }
    }
}

/// 18 requests at the start and after each of 2,500 steps: 45,018 answers
/// held to the read of every object, about a quarter of them refusals, with
/// summaries of every reporting object type and acknowledged transitions
/// among them.
#[test]
fn the_event_index_answers_as_a_read_of_every_object_does() {
    let mut run = Run::new(0x2920_0000_0000_0001);
    run.compare(0);
    for step in 1..=STEPS {
        run.step();
        run.compare(step);
    }
    let seen = &run.seen;
    assert_eq!(seen.cases, (STEPS + 1) * 18);
    assert!(seen.refusals > 2_000, "refusals: {}", seen.refusals);
    assert!(
        seen.refusals < seen.cases / 2,
        "refusals: {}",
        seen.refusals
    );
    assert!(seen.event_summaries > 2_000, "{}", seen.event_summaries);
    assert!(seen.alarms > 2_000, "{}", seen.alarms);
    assert!(seen.enrollments > 50_000, "{}", seen.enrollments);
    assert!(seen.acknowledged >= 10, "{}", seen.acknowledged);
    assert!(
        seen.acknowledged_to_quiet >= 5,
        "no acknowledgment left an object quiet"
    );
    // Every type that lends event reporting was summarized at least once.
    let reporters: BTreeSet<u32> = representatives()
        .iter()
        .filter(|object| object.event_reporting().is_some())
        .map(|object| object.object_identifier().object_type().to_raw())
        .collect();
    // But an Alert Enrollment: nothing in the stack commits a transition
    // on one (the object only records the source of an alert), so it never
    // leaves NORMAL.
    let alert = ObjectType::ALERT_ENROLLMENT.to_raw();
    let never: Vec<_> = reporters
        .difference(&seen.summarized)
        .filter(|&&raw| raw != alert)
        .collect();
    assert!(
        never.is_empty(),
        "never summarized: {never:?} of {reporters:?}"
    );
}
