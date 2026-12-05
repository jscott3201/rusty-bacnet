//! Criterion suite: the cost of answering GetEventInformation,
//! GetAlarmSummary and GetEnrollmentSummary for a device of 4,000 objects
//! (#2920).
//!
//! Each request runs its handler on the database directly, with no
//! transport: the work the server does under its database read guard. The
//! device holds a Device object, 20 Notification Classes and 3,979 inputs
//! that report events intrinsically, each naming one of the classes. Every
//! 50th input, 80 in all (2%), is a Binary Input in alarm: OFFNORMAL, its
//! transition unacknowledged. The rest are Analog and Binary Inputs in
//! NORMAL. Every request walks all 4,000 objects; GetEventInformation
//! answers with the 80 in alarm, GetAlarmSummary with the same 80, and
//! GetEnrollmentSummary with all 3,979 inputs.
use bytes::BytesMut;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

use bacnet_device_core::event::{
    GetEventInformationBudget, after_write, handle_get_event_information_configured,
};
use bacnet_objects::DeviceIdentity;
use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::binary::BinaryInputObject;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_objects::notification_class::NotificationClass;
use bacnet_objects::traits::BACnetObject;
use bacnet_server::handlers::{handle_get_alarm_summary, handle_get_enrollment_summary};
use bacnet_services::alarm_event::{GetEventInformationAck, GetEventInformationRequest};
use bacnet_services::alarm_summary::GetAlarmSummaryAck;
use bacnet_services::enrollment_summary::{GetEnrollmentSummaryAck, GetEnrollmentSummaryRequest};
use bacnet_time::Instant;
use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::enums::{AcknowledgmentFilter, EngineeringUnits, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;

/// Notification Class objects, numbered 1 to 20.
const CLASSES: u32 = 20;
/// Inputs: with the Device and the classes, 4,000 objects, under the
/// 4,096 that each service's default budget admits.
const INPUTS: u32 = 3_979;
/// One input in this many is in alarm.
const ALARM_EVERY: u32 = 50;

fn write(object: &mut dyn BACnetObject, property: PropertyIdentifier, value: PropertyValue) {
    object.write_property(property, None, value, None).unwrap();
}

/// Event_Enable for all three transitions.
fn all_transitions() -> PropertyValue {
    PropertyValue::BitString {
        unused_bits: 5,
        data: vec![EventTransitionBits::all().to_bacnet()],
    }
}

/// The class input `index` names.
fn class_of(index: u32) -> u64 {
    u64::from(index % CLASSES + 1)
}

/// A Binary Input that alarms on ACTIVE, at `present_value`.
fn binary_input(index: u32, present_value: u32) -> BinaryInputObject {
    let mut input = BinaryInputObject::new(index + 1, format!("BI-{index}")).unwrap();
    write(
        &mut input,
        PropertyIdentifier::NOTIFICATION_CLASS,
        PropertyValue::Unsigned(class_of(index)),
    );
    write(
        &mut input,
        PropertyIdentifier::EVENT_ENABLE,
        all_transitions(),
    );
    write(
        &mut input,
        PropertyIdentifier::ALARM_VALUE,
        PropertyValue::Enumerated(1),
    );
    input.set_present_value(present_value);
    input
}

/// An Analog Input with both limits enabled, reading inside them.
fn analog_input(index: u32) -> AnalogInputObject {
    let mut input = AnalogInputObject::new(
        index + 1,
        format!("AI-{index}"),
        EngineeringUnits::DEGREES_CELSIUS,
    )
    .unwrap();
    write(
        &mut input,
        PropertyIdentifier::NOTIFICATION_CLASS,
        PropertyValue::Unsigned(class_of(index)),
    );
    for (property, value) in [
        (PropertyIdentifier::HIGH_LIMIT, 80.0f32),
        (PropertyIdentifier::LOW_LIMIT, 0.0),
        (PropertyIdentifier::DEADBAND, 1.0),
    ] {
        write(&mut input, property, PropertyValue::Real(value));
    }
    write(
        &mut input,
        PropertyIdentifier::LIMIT_ENABLE,
        PropertyValue::BitString {
            unused_bits: 6,
            data: vec![0xC0],
        },
    );
    write(
        &mut input,
        PropertyIdentifier::EVENT_ENABLE,
        all_transitions(),
    );
    input.set_present_value(20.0);
    input
}

/// The device: see the module comment. The inputs in alarm reach OFFNORMAL
/// through the intrinsic commit, so their state, Acked_Transitions and
/// timestamps are what a running device would hold.
fn device() -> ObjectDatabase {
    let mut db = ObjectDatabase::new();
    db.add(Box::new(
        DeviceObject::new(DeviceConfig {
            identity: DeviceIdentity::default().with_name("EVENT-SUMMARY-BENCH"),
            ..Default::default()
        })
        .unwrap(),
    ))
    .unwrap();
    for number in 1..=CLASSES {
        let mut class = NotificationClass::new(number, format!("NC-{number}")).unwrap();
        let base = u8::try_from(number).unwrap();
        class.priority = [base, base + 100, base + 200];
        class.ack_required = EventTransitionBits::all();
        db.add(Box::new(class)).unwrap();
    }
    let mut alarms = Vec::new();
    for index in 0..INPUTS {
        if index % ALARM_EVERY == 0 {
            let input = binary_input(index, 1);
            alarms.push(input.object_identifier());
            db.add(Box::new(input)).unwrap();
        } else if index % 2 == 0 {
            db.add(Box::new(analog_input(index))).unwrap();
        } else {
            db.add(Box::new(binary_input(index, 0))).unwrap();
        }
    }
    for oid in &alarms {
        after_write(&mut db, oid, Instant::from_secs(1))
            .expect("Time_Delay 0 commits at once")
            .expect("the commit succeeds");
    }
    assert_eq!(db.len(), 4_000);
    db
}

fn event_information_request() -> Vec<u8> {
    let mut encoded = BytesMut::new();
    GetEventInformationRequest {
        last_received_object_identifier: None,
    }
    .encode(&mut encoded);
    encoded.to_vec()
}

fn enrollment_summary_request() -> Vec<u8> {
    let mut encoded = BytesMut::new();
    GetEnrollmentSummaryRequest {
        acknowledgment_filter: AcknowledgmentFilter::ALL,
        enrollment_filter: None,
        event_state_filter: None,
        event_type_filter: None,
        priority_filter: None,
        notification_class_filter: None,
    }
    .encode(&mut encoded);
    encoded.to_vec()
}

/// The answers the measured requests must give, checked once before any
/// timing so a broken setup can't time an error.
fn check_answers(db: &ObjectDatabase, event_information: &[u8], enrollment: &[u8]) {
    let alarms = (INPUTS - 1) / ALARM_EVERY + 1;
    let mut ack = BytesMut::new();
    handle_get_event_information_configured(
        db,
        event_information,
        &mut ack,
        GetEventInformationBudget::default(),
    )
    .unwrap_or_else(|failure| panic!("GetEventInformation failed: {failure:?}"));
    let ack = GetEventInformationAck::decode(&ack).unwrap();
    assert!(!ack.more_events);
    assert_eq!(ack.list_of_event_summaries.len() as u32, alarms);
    for summary in &ack.list_of_event_summaries {
        assert!(!summary.acknowledged_transitions.is_all());
        let class =
            u32::try_from(class_of(summary.object_identifier.instance_number() - 1)).unwrap();
        assert_eq!(summary.event_priorities, [class, class + 100, class + 200]);
    }

    let mut ack = BytesMut::new();
    handle_get_alarm_summary(db, &mut ack).unwrap();
    assert_eq!(
        GetAlarmSummaryAck::decode(&ack).unwrap().entries.len() as u32,
        alarms
    );

    let mut ack = BytesMut::new();
    handle_get_enrollment_summary(db, enrollment, &mut ack).unwrap();
    assert_eq!(
        GetEnrollmentSummaryAck::decode(&ack).unwrap().entries.len() as u32,
        INPUTS
    );
}

fn bench_event_summary(c: &mut Criterion) {
    let db = device();
    let event_information = event_information_request();
    let enrollment = enrollment_summary_request();
    check_answers(&db, &event_information, &enrollment);

    let mut group = c.benchmark_group("event_summary_4000_objects");
    group.bench_function("get_event_information", |b| {
        b.iter(|| {
            let mut ack = BytesMut::with_capacity(4_096);
            handle_get_event_information_configured(
                &db,
                &event_information,
                &mut ack,
                GetEventInformationBudget::default(),
            )
            .unwrap();
            black_box(ack);
        })
    });
    group.bench_function("get_alarm_summary", |b| {
        b.iter(|| {
            let mut ack = BytesMut::with_capacity(4_096);
            handle_get_alarm_summary(&db, &mut ack).unwrap();
            black_box(ack);
        })
    });
    group.bench_function("get_enrollment_summary", |b| {
        b.iter(|| {
            let mut ack = BytesMut::with_capacity(65_536);
            handle_get_enrollment_summary(&db, &enrollment, &mut ack).unwrap();
            black_box(ack);
        })
    });
    group.finish();
}

criterion_group!(benches, bench_event_summary);
criterion_main!(benches);
