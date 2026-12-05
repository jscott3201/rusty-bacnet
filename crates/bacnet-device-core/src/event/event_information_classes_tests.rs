//! One Notification Class map per GetEventInformation request (#2920): a
//! request reads each class's number once and each named class's Priority
//! once, however many summaries name it, and a request with no summary to
//! give a priority reads no class at all. The classes here count their own
//! reads, so the tests see the lookup without a hook in the handler. The
//! last test fills the map in descending order, each class going in at the
//! front, and looks up every number in and around it.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bacnet_objects::property_metadata::PropertyMetadata;
use bacnet_types::enums::ObjectType;

use super::super::*;
use super::NotificationClasses;

/// The reads one class has served.
#[derive(Default)]
struct Reads {
    number: AtomicUsize,
    priority: AtomicUsize,
}

impl Reads {
    fn get(&self) -> (usize, usize) {
        (
            self.number.load(Ordering::SeqCst),
            self.priority.load(Ordering::SeqCst),
        )
    }
}

/// A Notification Class that counts its Notification_Class and Priority
/// reads.
struct CountedClass {
    oid: ObjectIdentifier,
    name: String,
    number: u32,
    reads: Arc<Reads>,
}

impl BACnetObject for CountedClass {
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
        if property == PropertyIdentifier::NOTIFICATION_CLASS {
            self.reads.number.fetch_add(1, Ordering::SeqCst);
            Ok(PropertyValue::Unsigned(self.number.into()))
        } else if property == PropertyIdentifier::PRIORITY {
            self.reads.priority.fetch_add(1, Ordering::SeqCst);
            Ok(PropertyValue::List(
                priorities(self.number)
                    .map(|priority| PropertyValue::Unsigned(priority.into()))
                    .to_vec(),
            ))
        } else {
            Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::UNKNOWN_PROPERTY,
            ))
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
        crate::test_rows::read_only(&[
            PropertyIdentifier::NOTIFICATION_CLASS,
            PropertyIdentifier::PRIORITY,
        ])
    }
}

/// An event-initiating object in alarm, unacknowledged, naming `class`.
struct InAlarm {
    oid: ObjectIdentifier,
    name: String,
    class: u32,
}

impl BACnetObject for InAlarm {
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
        let bits = |bits: EventTransitionBits| PropertyValue::BitString {
            unused_bits: 5,
            data: vec![bits.to_bacnet()],
        };
        Ok(match property {
            PropertyIdentifier::EVENT_STATE => {
                PropertyValue::Enumerated(EventState::OFFNORMAL.to_raw())
            }
            PropertyIdentifier::ACKED_TRANSITIONS => {
                bits(EventTransitionBits::TO_FAULT | EventTransitionBits::TO_NORMAL)
            }
            PropertyIdentifier::EVENT_TIME_STAMPS => {
                PropertyValue::List(vec![PropertyValue::Unsigned(1); 3])
            }
            PropertyIdentifier::NOTIFY_TYPE => {
                PropertyValue::Enumerated(NotifyType::ALARM.to_raw())
            }
            PropertyIdentifier::EVENT_ENABLE => bits(EventTransitionBits::all()),
            PropertyIdentifier::NOTIFICATION_CLASS => PropertyValue::Unsigned(self.class.into()),
            _ => {
                return Err(Error::protocol(
                    ErrorClass::PROPERTY,
                    ErrorCode::UNKNOWN_PROPERTY,
                ));
            }
        })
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
        crate::test_rows::read_only(&EVENT_SUMMARY_SIGNATURE)
    }
}

/// Class `number`'s priorities, for numbers below 128: no two classes
/// alike.
fn priorities(number: u32) -> [u8; 3] {
    let base = u8::try_from(number).unwrap();
    [base, base + 64, base + 128]
}

fn input(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).unwrap()
}

/// Classes 1 to 4, and 12 objects in alarm naming classes 1 to 3 in turn:
/// class 4 is named by none. Each class's reads, by number from 1.
fn device() -> (ObjectDatabase, Vec<Arc<Reads>>) {
    let mut db = ObjectDatabase::new();
    let mut reads = Vec::new();
    for number in 1..=4 {
        let counted = Arc::new(Reads::default());
        db.add(Box::new(CountedClass {
            // Instances unlike the numbers: the map goes by number.
            oid: ObjectIdentifier::new(ObjectType::NOTIFICATION_CLASS, 100 - number).unwrap(),
            name: format!("CLASS-{number}"),
            number,
            reads: counted.clone(),
        }))
        .unwrap();
        reads.push(counted);
    }
    for instance in 1..=12 {
        db.add(Box::new(InAlarm {
            oid: input(instance),
            name: format!("IN-ALARM-{instance}"),
            class: (instance - 1) % 3 + 1,
        }))
        .unwrap();
    }
    (db, reads)
}

fn request(cursor: Option<ObjectIdentifier>) -> BytesMut {
    let mut encoded = BytesMut::new();
    GetEventInformationRequest {
        last_received_object_identifier: cursor,
    }
    .encode(&mut encoded);
    encoded
}

fn reads(classes: &[Arc<Reads>]) -> Vec<(usize, usize)> {
    classes.iter().map(|reads| reads.get()).collect()
}

#[test]
fn a_request_reads_each_class_once() {
    let (db, classes) = device();
    let mut ack = BytesMut::new();
    handle_get_event_information_configured(
        &db,
        &request(None),
        &mut ack,
        GetEventInformationBudget::default(),
    )
    .unwrap();
    // Every class's number once; the three named classes' Priority once.
    assert_eq!(reads(&classes), [(1, 1), (1, 1), (1, 1), (1, 0)]);
    let ack = GetEventInformationAck::decode(&ack).unwrap();
    assert_eq!(ack.list_of_event_summaries.len(), 12);
    for summary in &ack.list_of_event_summaries {
        let class = (summary.object_identifier.instance_number() - 1) % 3 + 1;
        assert_eq!(
            summary.event_priorities,
            priorities(class).map(u32::from),
            "{:?}",
            summary.object_identifier
        );
    }

    // The next request builds its own map: nothing is kept between them.
    handle_get_event_information(&db, &request(None), &mut BytesMut::new()).unwrap();
    assert_eq!(reads(&classes), [(2, 2), (2, 2), (2, 2), (2, 0)]);
}

#[test]
fn a_request_with_no_summary_to_project_reads_no_class() {
    let (db, classes) = device();
    let mut ack = BytesMut::new();
    handle_get_event_information(&db, &request(Some(input(12))), &mut ack).unwrap();
    assert!(
        GetEventInformationAck::decode(&ack)
            .unwrap()
            .list_of_event_summaries
            .is_empty()
    );
    assert_eq!(reads(&classes), [(0, 0); 4]);
}

/// Classes numbered 2, 4 and so on to 60, added from the highest number
/// down, so each goes in ahead of all the others in the map. Every even
/// number then finds its own class, and every odd number between them, as
/// well as 0 and 61 past either end, finds none.
#[test]
fn classes_added_in_descending_order_are_found_by_number() {
    let mut db = ObjectDatabase::new();
    let mut counts = Vec::new();
    for number in (1..=30).rev().map(|half| half * 2) {
        let counted = Arc::new(Reads::default());
        db.add(Box::new(CountedClass {
            oid: ObjectIdentifier::new(ObjectType::NOTIFICATION_CLASS, 1000 - number).unwrap(),
            name: format!("CLASS-{number}"),
            number,
            reads: counted.clone(),
        }))
        .unwrap();
        counts.push(counted);
    }

    let mut classes = NotificationClasses::new(&db);
    for number in 0..=61 {
        let found = classes.priorities(input(number), number);
        if number > 0 && number % 2 == 0 {
            assert_eq!(
                found.unwrap(),
                priorities(number).map(u32::from),
                "class {number}"
            );
        } else {
            assert!(
                matches!(
                    &found,
                    Err(EventSummaryProblem {
                        object_identifier,
                        fault: EventSummaryFault::MissingClass(missing),
                    }) if *missing == number && *object_identifier == input(number)
                ),
                "class {number}: {found:?}"
            );
        }
    }
    // One build for all the lookups, and each Priority read once.
    assert_eq!(reads(&counts), [(1, 1); 30]);
}
