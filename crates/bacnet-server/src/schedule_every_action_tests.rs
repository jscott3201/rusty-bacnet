//! Write_Every_Scheduled_Action through the server's Schedule pass (#2853):
//! with it TRUE, an action that repeats the value, and an entry a change of
//! the Device's clock brings back into effect, reach the referenced object
//! again; with it FALSE they don't. A counter on the target shows each
//! write that arrives, not only what the Schedule thinks it sent.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bacnet_objects::DeviceIdentity;
use bacnet_objects::property_metadata::PropertyMetadata;
use bacnet_objects::schedule::ScheduleObject;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::constructed::{BACnetObjectPropertyReference, BACnetTimeValue};
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::Error;
use bacnet_types::protocol_revision::ProtocolRevision;

use super::tests::SettableClock;
use super::*;
use crate::server::{BACnetServer, ServerConfig};

#[path = "schedule_every_action_cases_tests.rs"]
mod cases;

/// AV-2, which counts each Present_Value write that reaches it.
struct CountingTarget {
    writes: Arc<AtomicUsize>,
    present_value: f32,
}

fn av2() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 2).unwrap()
}

impl BACnetObject for CountingTarget {
    fn object_identifier(&self) -> ObjectIdentifier {
        av2()
    }

    fn object_name(&self) -> &str {
        "AV-2"
    }

    fn read_property(
        &self,
        property: PropertyIdentifier,
        _array_index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        match property {
            PropertyIdentifier::OBJECT_IDENTIFIER => Ok(PropertyValue::ObjectIdentifier(av2())),
            PropertyIdentifier::OBJECT_NAME => Ok(PropertyValue::CharacterString("AV-2".into())),
            PropertyIdentifier::OBJECT_TYPE => {
                Ok(PropertyValue::Enumerated(ObjectType::ANALOG_VALUE.to_raw()))
            }
            PropertyIdentifier::PRESENT_VALUE => Ok(PropertyValue::Real(self.present_value)),
            _ => Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::UNKNOWN_PROPERTY,
            )),
        }
    }

    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        _array_index: Option<u32>,
        value: PropertyValue,
        _priority: Option<u8>,
    ) -> Result<(), Error> {
        match (property, value) {
            (PropertyIdentifier::PRESENT_VALUE, PropertyValue::Real(value)) => {
                self.present_value = value;
                self.writes.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            _ => Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::WRITE_ACCESS_DENIED,
            )),
        }
    }

    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        crate::test_rows::rows(
            &[PropertyIdentifier::PRESENT_VALUE],
            &[PropertyIdentifier::PRESENT_VALUE],
        )
    }
}

fn at(hour: u8, minute: u8) -> Time {
    Time {
        hour,
        minute,
        second: 0,
        hundredths: 0,
    }
}

/// A Schedule commanding AV-2, default 18.0, 21.0 on Mondays from 08:00
/// and 21.0 again from 12:00, with Write_Every_Scheduled_Action `every`.
fn schedule(every: bool) -> ScheduleObject {
    let mut schedule = ScheduleObject::new(1, "SCH-1", PropertyValue::Real(18.0)).unwrap();
    let entry = |hour| BACnetTimeValue {
        time: at(hour, 0),
        value: PropertyValue::Real(21.0),
    };
    schedule
        .set_weekly_schedule(0, vec![entry(8), entry(12)])
        .unwrap();
    schedule
        .add_object_property_reference(BACnetObjectPropertyReference::new(
            av2(),
            PropertyIdentifier::PRESENT_VALUE.to_raw(),
        ))
        .unwrap();
    schedule.set_write_every_scheduled_action(every);
    schedule
}

/// The identity of a device claiming 24, and its database holding AV-2,
/// counting into `writes`, and [`schedule`]`(every)`.
fn device(every: bool, writes: &Arc<AtomicUsize>) -> (DeviceIdentity, ObjectDatabase) {
    device_with(every, writes, |_| {})
}

/// [`device`], with `adjust` made to the Schedule before it is added.
fn device_with(
    every: bool,
    writes: &Arc<AtomicUsize>,
    adjust: impl FnOnce(&mut ScheduleObject),
) -> (DeviceIdentity, ObjectDatabase) {
    let identity = DeviceIdentity::new(2853, 0)
        .unwrap()
        .with_protocol_revision(ProtocolRevision::R24);
    let mut db = identity.build_database().unwrap();
    db.add(Box::new(CountingTarget {
        writes: Arc::clone(writes),
        present_value: 0.0,
    }))
    .unwrap();
    let mut schedule = schedule(every);
    adjust(&mut schedule);
    db.add(Box::new(schedule)).unwrap();
    (identity, db)
}

/// Monday 14 September 2026 at `hour`:`minute`.
fn set(clock: &SettableClock, hour: u8, minute: u8) {
    clock.set(2026, 9, 14, hour, minute);
}

/// Passes made with [`tick_schedules`] on a Monday: the writes AV-2 counts
/// after each step, under each setting.
#[tokio::test]
async fn a_repeated_action_and_a_clock_change_reach_the_target_under_true_only() {
    for every in [false, true] {
        let writes = Arc::new(AtomicUsize::new(0));
        let (_, mut db) = device(every, &writes);
        let clock = SettableClock::at(2026, 9, 14, 7, 0);
        db.set_clock_reader(Some(clock.clone()));
        let db = Arc::new(RwLock::new(db));
        let mut counted = Vec::new();
        for (hour, minute) in [
            (7, 0),   // entering the period: the default, 18.0
            (8, 0),   // 21.0
            (11, 0),  // the same entry
            (12, 0),  // 21.0 again from a new entry
            (12, 30), // the same entry
            (10, 0),  // the clock set back: the 08:00 entry again
            (11, 30), // the same entry
        ] {
            set(&clock, hour, minute);
            tick_schedules(&db).await;
            counted.push(writes.load(Ordering::SeqCst));
        }
        let expected: &[usize] = if every {
            &[1, 2, 2, 3, 3, 4, 4]
        } else {
            &[1, 2, 2, 2, 2, 2, 2]
        };
        assert_eq!(counted, expected, "Write_Every_Scheduled_Action {every}");
    }
}

/// CreateObject of a Schedule takes Write_Every_Scheduled_Action as an
/// initial value at a claim of 24, the database having told the new object
/// its claim before the values apply; at 22 the property is unknown and
/// nothing is created.
#[test]
fn create_object_takes_the_property_as_an_initial_value_from_24() {
    use bacnet_services::common::BACnetPropertyValue;
    use bacnet_services::object_mgmt::{CreateObjectRequest, ObjectSpecifier};
    use bytes::BytesMut;

    let sch = ObjectIdentifier::new(ObjectType::SCHEDULE, 7).unwrap();
    let mut request = BytesMut::new();
    CreateObjectRequest {
        object_specifier: ObjectSpecifier::Identifier(sch),
        list_of_initial_values: vec![BACnetPropertyValue {
            property_identifier: PropertyIdentifier::WRITE_EVERY_SCHEDULED_ACTION,
            property_array_index: None,
            value: vec![0x11], // application-tagged Boolean TRUE
            priority: None,
        }],
    }
    .encode(&mut request)
    .unwrap();
    for claimed in [ProtocolRevision::R22, ProtocolRevision::R24] {
        let mut db = ObjectDatabase::with_protocol_revision(claimed);
        let created =
            crate::handlers::handle_create_object(&mut db, &request, &mut BytesMut::new());
        if claimed == ProtocolRevision::R24 {
            created.unwrap();
            assert_eq!(
                db.get(&sch)
                    .unwrap()
                    .read_property(PropertyIdentifier::WRITE_EVERY_SCHEDULED_ACTION, None)
                    .unwrap(),
                PropertyValue::Boolean(true)
            );
        } else {
            let Err(Error::Structured { class, code, .. }) = created else {
                panic!("expected a refusal naming the value, got {created:?}");
            };
            assert_eq!(
                (class, code),
                (ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY)
            );
            assert!(db.get(&sch).is_none());
        }
    }
}

/// The running server's own pass, once a minute: the repeated action and
/// the entry a clock change brings in reach AV-2 within a minute, under
/// TRUE only.
#[tokio::test(start_paused = true)]
async fn the_running_servers_pass_writes_every_action_under_true_only() {
    for every in [false, true] {
        let writes = Arc::new(AtomicUsize::new(0));
        let (identity, db) = device(every, &writes);
        // Clockless, so the machine's own time never reaches the Schedule:
        // a start with the system clock let the task's first pass run on
        // it, which on a Monday from 08:00 UTC already wrote the 08:00
        // value and hid the write this test counts.
        let config = ServerConfig {
            device: identity,
            ..ServerConfig::default()
        };
        let mut server = BACnetServer::start_clockless(config, db, TestTransport::new())
            .await
            .unwrap();
        // The task's first pass runs here and, with no clock, writes nothing.
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(writes.load(Ordering::SeqCst), 0);
        let clock = SettableClock::at(2026, 9, 14, 7, 0);
        server
            .database()
            .write()
            .await
            .set_clock_reader(Some(clock.clone()));
        // The next pass, at 07:00, writes the default.
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut counted = vec![writes.load(Ordering::SeqCst)];
        for (hour, minute) in [(8, 0), (12, 0), (12, 1), (10, 0)] {
            set(&clock, hour, minute);
            tokio::time::sleep(Duration::from_secs(60)).await;
            counted.push(writes.load(Ordering::SeqCst));
        }
        let expected: &[usize] = if every {
            &[1, 2, 3, 3, 4]
        } else {
            &[1, 2, 2, 2, 2]
        };
        assert_eq!(counted, expected, "Write_Every_Scheduled_Action {every}");
        server.stop().await.unwrap();
    }
}
