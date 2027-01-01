//! Criterion suite: the cost of answering GetEventInformation,
//! GetAlarmSummary and GetEnrollmentSummary for a device of 4,000 objects
//! and one of 10,000 (#2920).
//!
//! Each request runs the server's own handler on the database directly,
//! with no transport: the work the server does under its database read
//! guard, within its default limits, the object limit raised to the
//! device's size and, for the unfiltered GetEnrollmentSummary, the reply
//! limit to its answer's (#2924). The device holds a Device object, 20
//! Notification Classes and inputs that report events intrinsically (3,979
//! or 9,979), each naming one of the classes. Every 50th input (2%: 80 or 200) is a Binary Input in alarm:
//! OFFNORMAL, its transition unacknowledged. The rest are Analog and Binary
//! Inputs in NORMAL. GetEventInformation answers with the inputs in alarm,
//! GetAlarmSummary with the same, GetEnrollmentSummary asked for every
//! enrollment with all the inputs, and asked for the active ones with the
//! inputs in alarm. A request reads the objects that can be in its answer,
//! so only the unfiltered GetEnrollmentSummary reads them all.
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
use bacnet_server::handlers::{
    handle_get_alarm_summary_configured, handle_get_enrollment_summary_configured,
};
use bacnet_server::server::{GetAlarmSummaryBudget, GetEnrollmentSummaryBudget};
use bacnet_services::alarm_event::{GetEventInformationAck, GetEventInformationRequest};
use bacnet_services::alarm_summary::GetAlarmSummaryAck;
use bacnet_services::enrollment_summary::{GetEnrollmentSummaryAck, GetEnrollmentSummaryRequest};
use bacnet_time::Instant;
use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::enums::{
    AcknowledgmentFilter, EngineeringUnits, EnrollmentSummaryEventStateFilter, PropertyIdentifier,
};
use bacnet_types::primitives::PropertyValue;

/// Notification Class objects, numbered 1 to 20.
const CLASSES: u32 = 20;
/// The devices' sizes, in objects: the Device, the classes and the inputs.
const SIZES: [u32; 2] = [4_000, 10_000];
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
fn device(objects: u32) -> ObjectDatabase {
    let inputs = objects - CLASSES - 1;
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
    for index in 0..inputs {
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
    assert_eq!(db.len(), objects as usize);
    db
}

/// GetEventInformation's limits: the defaults, with the object limit
/// raised to the device's size where the default 4,096 is under it.
fn budget(db: &ObjectDatabase) -> GetEventInformationBudget {
    let default = GetEventInformationBudget::default();
    GetEventInformationBudget {
        max_objects: default.max_objects.max(db.len()),
        ..default
    }
}

/// The server's GetAlarmSummary limits, the object limit raised to the
/// device's size.
fn alarm_budget(db: &ObjectDatabase) -> GetAlarmSummaryBudget {
    let default = GetAlarmSummaryBudget::default();
    GetAlarmSummaryBudget {
        max_objects: default.max_objects.max(db.len()),
        ..default
    }
}

/// The server's GetEnrollmentSummary limits, the object limit raised to
/// the device's size and the reply limit to an entry for every object, at
/// most 20 octets each, so the unfiltered request is answered in full.
fn enrollment_budget(db: &ObjectDatabase) -> GetEnrollmentSummaryBudget {
    let default = GetEnrollmentSummaryBudget::default();
    GetEnrollmentSummaryBudget {
        max_objects: default.max_objects.max(db.len()),
        max_service_ack_bytes: default.max_service_ack_bytes.max(db.len() * 20),
    }
}

fn event_information_request() -> Vec<u8> {
    let mut encoded = BytesMut::new();
    GetEventInformationRequest {
        last_received_object_identifier: None,
    }
    .encode(&mut encoded);
    encoded.to_vec()
}

fn enrollment_summary_request(
    event_state_filter: Option<EnrollmentSummaryEventStateFilter>,
) -> Vec<u8> {
    let mut encoded = BytesMut::new();
    GetEnrollmentSummaryRequest {
        acknowledgment_filter: AcknowledgmentFilter::ALL,
        enrollment_filter: None,
        event_state_filter,
        event_type_filter: None,
        priority_filter: None,
        notification_class_filter: None,
    }
    .encode(&mut encoded)
    .unwrap();
    encoded.to_vec()
}

/// The answers the measured requests must give, checked once before any
/// timing so a broken setup can't time an error.
fn check_answers(db: &ObjectDatabase, event_information: &[u8], enrollment: [&[u8]; 2]) {
    let inputs = db.len() as u32 - CLASSES - 1;
    let alarms = (inputs - 1) / ALARM_EVERY + 1;
    let mut ack = BytesMut::new();
    handle_get_event_information_configured(db, event_information, &mut ack, budget(db))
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
    handle_get_alarm_summary_configured(db, &mut ack, alarm_budget(db)).unwrap();
    assert_eq!(
        GetAlarmSummaryAck::decode(&ack).unwrap().entries.len() as u32,
        alarms
    );

    for (request, entries) in enrollment.into_iter().zip([inputs, alarms]) {
        let mut ack = BytesMut::new();
        handle_get_enrollment_summary_configured(db, request, &mut ack, enrollment_budget(db))
            .unwrap();
        assert_eq!(
            GetEnrollmentSummaryAck::decode(&ack).unwrap().entries.len() as u32,
            entries
        );
    }
}

fn bench_event_summary(c: &mut Criterion) {
    for objects in SIZES {
        bench_device(c, objects);
    }
}

fn bench_device(c: &mut Criterion, objects: u32) {
    let db = device(objects);
    let event_information = event_information_request();
    let enrollment = enrollment_summary_request(None);
    let active = enrollment_summary_request(Some(EnrollmentSummaryEventStateFilter::ACTIVE));
    check_answers(&db, &event_information, [&enrollment, &active]);
    let budget = budget(&db);
    let alarm_budget = alarm_budget(&db);
    let enrollment_budget = enrollment_budget(&db);

    let mut group = c.benchmark_group(format!("event_summary_{objects}_objects"));
    group.bench_function("get_event_information", |b| {
        b.iter(|| {
            let mut ack = BytesMut::with_capacity(4_096);
            handle_get_event_information_configured(&db, &event_information, &mut ack, budget)
                .unwrap();
            black_box(ack);
        })
    });
    group.bench_function("get_alarm_summary", |b| {
        b.iter(|| {
            let mut ack = BytesMut::with_capacity(4_096);
            handle_get_alarm_summary_configured(&db, &mut ack, alarm_budget).unwrap();
            black_box(ack);
        })
    });
    group.bench_function("get_enrollment_summary", |b| {
        b.iter(|| {
            let mut ack = BytesMut::with_capacity(131_072);
            handle_get_enrollment_summary_configured(&db, &enrollment, &mut ack, enrollment_budget)
                .unwrap();
            black_box(ack);
        })
    });
    group.bench_function("get_enrollment_summary_active", |b| {
        b.iter(|| {
            let mut ack = BytesMut::with_capacity(4_096);
            handle_get_enrollment_summary_configured(&db, &active, &mut ack, enrollment_budget)
                .unwrap();
            black_box(ack);
        })
    });
    group.finish();
}

criterion_group!(benches, bench_event_summary);
criterion_main!(benches);
