//! A refusal by the adapter hook takes the object out quietly (#2846): a
//! wrapped Schedule that the claim refuses keeps the slots it holds, and
//! nothing is queued for its targets.

use super::*;
use crate::analog::AnalogValueObject;
use crate::property_metadata::{
    PropertyConformance, PropertyMetadata, PropertyWriteCapability, check_revision,
};
use crate::schedule::{ScheduleObject, ScheduleTargetOutcome, ScheduleWrite};
use crate::traits::ScheduleRunner;
use alloc::borrow::Cow;
use alloc::sync::Arc;
use bacnet_types::calendar::SpecificDate;
use bacnet_types::constructed::BACnetObjectPropertyReference;
use bacnet_types::enums::{EngineeringUnits, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{PropertyValue, Time};
use bacnet_types::protocol_revision::ProtocolRevision;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

type Returned = Arc<Mutex<Option<Box<dyn BACnetObject>>>>;

fn av1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap()
}

fn sch1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::SCHEDULE, 1).unwrap()
}

fn reference() -> BACnetObjectPropertyReference {
    BACnetObjectPropertyReference::new(av1(), PropertyIdentifier::PRESENT_VALUE.to_raw())
}

/// SCH-1 after a pass that commanded AV-1: it holds that slot.
fn commanding_schedule() -> Box<ScheduleObject> {
    let mut schedule = ScheduleObject::new(1, "SCH-1", PropertyValue::Real(5.0)).unwrap();
    schedule
        .set_object_property_references(vec![reference()])
        .unwrap();
    let noon = Time {
        hour: 12,
        minute: 0,
        second: 0,
        hundredths: 0,
    };
    let monday = SpecificDate::new(2026, 10, 5).unwrap();
    let write = schedule
        .tick_schedule(monday, noon, &|_| false)
        .expect("the first pass writes");
    schedule.complete_schedule_write(&write, &[ScheduleTargetOutcome::Accepted]);
    Box::new(schedule)
}

/// An application's wrapper that adds a row of a property revision 24
/// introduced. The trait has no downcast, so it gives the object it wraps
/// back its own way: into `returned` when it is dropped.
struct Newer {
    wrapped: Option<Box<dyn BACnetObject>>,
    returned: Returned,
}

impl Newer {
    fn wrapped(&self) -> &dyn BACnetObject {
        self.wrapped.as_deref().expect("wrapped until dropped")
    }
}

impl Drop for Newer {
    fn drop(&mut self) {
        *self.returned.lock().unwrap() = self.wrapped.take();
    }
}

impl BACnetObject for Newer {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.wrapped().object_identifier()
    }
    fn object_name(&self) -> &str {
        self.wrapped().object_name()
    }
    fn read_property(
        &self,
        property: PropertyIdentifier,
        index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        self.wrapped().read_property(property, index)
    }
    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        index: Option<u32>,
        value: PropertyValue,
        priority: Option<u8>,
    ) -> Result<(), Error> {
        self.wrapped
            .as_mut()
            .expect("wrapped until dropped")
            .write_property(property, index, value, priority)
    }
    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        let mut rows = self.wrapped().property_metadata().into_owned();
        rows.push(PropertyMetadata::new(
            PropertyIdentifier::HIGH_END_TRIM,
            PropertyConformance::Optional,
            None,
            PropertyWriteCapability::ReadOnly,
        ));
        Cow::Owned(rows)
    }
    fn schedule_runner(&mut self) -> Option<&mut dyn ScheduleRunner> {
        self.wrapped.as_mut()?.schedule_runner()
    }
}

fn wrap(slot: &mut Box<dyn BACnetObject>, returned: &Returned) {
    let placeholder: Box<dyn BACnetObject> =
        Box::new(ScheduleObject::new(0, "", PropertyValue::Null).unwrap());
    let original = core::mem::replace(slot, placeholder);
    *slot = Box::new(Newer {
        wrapped: Some(original),
        returned: Arc::clone(returned),
    });
}

/// The NULL SCH-1 owes AV-1 for the slot it holds.
fn owed() -> (ObjectIdentifier, ScheduleWrite) {
    (
        sch1(),
        ScheduleWrite {
            value: PropertyValue::Null,
            priority: 16,
            references: vec![reference()],
            retry: false,
            relinquish: true,
        },
    )
}

/// An application wraps a Schedule and adds a revision 24 row on a device
/// that claims 22. The hook refuses and takes the wrapper out, and that is
/// all: no NULL is queued for the Schedule's target and the server is not
/// woken, so a programming error commands no output. Unwrapped and added
/// again, the Schedule still holds its slot: removing it for real owes the
/// NULL that a removal owes.
#[test]
fn a_refused_schedule_wrapper_leaves_quietly_and_keeps_its_slots() {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R22);
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&wakes);
    db.set_membership_waker_internal(Some(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    })));
    db.add(Box::new(
        AnalogValueObject::new(1, "AV-1", EngineeringUnits::DEGREES_CELSIUS).unwrap(),
    ))
    .unwrap();
    db.add(commanding_schedule()).unwrap();
    assert!(db.take_membership_work_internal().is_empty());
    let listed_before = db.database_revision();

    let returned: Returned = Arc::default();
    let AdapterRefused { error, object } = db
        .with_object_adapter(&sch1(), |slot| wrap(slot, &returned))
        .unwrap_err();
    assert!(matches!(error, Error::Revision(_)), "{error:?}");

    // Out of the database, and nothing else happened.
    assert!(db.get(&sch1()).is_none());
    assert!(db.find_by_name("SCH-1").is_none());
    assert!(db.find_by_type(ObjectType::SCHEDULE).is_empty());
    assert!(db.object_list().all(|listed| listed != sch1()));
    assert_ne!(db.database_revision(), listed_before);
    assert!(
        db.take_membership_work_internal().is_empty(),
        "nothing is owed to the Schedule's targets"
    );
    assert_eq!(wakes.load(Ordering::SeqCst), 0);

    // The caller unwraps the original and adds it: the device is as it was.
    let wrapper = object.expect("the refused wrapper");
    assert_eq!(wrapper.object_identifier(), sch1());
    drop(wrapper);
    let original = returned.lock().unwrap().take().expect("the Schedule");
    check_revision(
        ProtocolRevision::R22,
        ObjectType::SCHEDULE,
        &original.property_metadata(),
    )
    .unwrap();
    db.add(original).unwrap();
    assert!(db.take_membership_work_internal().is_empty());
    assert_eq!(db.find_by_type(ObjectType::SCHEDULE), [sch1()]);
    assert!(db.object_list().any(|listed| listed == sch1()));

    // It still holds the slot on AV-1: only a removal gives it up.
    db.remove(&sch1()).unwrap().expect("SCH-1 is in");
    assert_eq!(db.take_membership_work_internal().relinquishes, [owed()]);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
}

/// A wrapper that leaves the object under another name is still taken out
/// of the name index, which is cleared by identifier.
#[test]
fn a_refused_object_leaves_the_name_index_whatever_it_is_called() {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R22);
    db.add(commanding_schedule()).unwrap();
    let returned: Returned = Arc::default();
    let refused = db
        .with_object_adapter(&sch1(), |slot| {
            let renamed: Box<dyn BACnetObject> =
                Box::new(ScheduleObject::new(1, "other", PropertyValue::Null).unwrap());
            *slot = Box::new(Newer {
                wrapped: Some(renamed),
                returned: Arc::clone(&returned),
            });
        })
        .unwrap_err();
    assert!(refused.object.is_some());
    assert!(db.find_by_name("SCH-1").is_none());
    assert!(db.find_by_name("other").is_none());
    db.add(commanding_schedule()).unwrap();
}
