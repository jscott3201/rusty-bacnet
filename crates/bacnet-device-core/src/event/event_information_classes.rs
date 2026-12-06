//! The Notification Classes one GetEventInformation request reads its
//! summaries' priorities from (#2920).
//!
//! The request builds the map once, when the first summary needs a
//! priority, with one read of each class's Notification_Class. Each summary
//! then finds its class by binary search, and each class's Priority is read
//! and checked once. Until #2920 every summary read every class's number
//! again, so a request cost objects times classes. The request holds the
//! database read guard throughout, so no class changes under the map, and a
//! new request builds a new one.

use alloc::vec::Vec;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::event::EventTransition;
use bacnet_objects::traits::BACnetObject;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use super::{EventSummaryFault, EventSummaryProblem, operational_problem, read_required};

/// One request's Notification Classes by number, built when a summary
/// first needs a priority.
pub(super) struct NotificationClasses<'db> {
    db: &'db ObjectDatabase,
    /// Sorted by class number, one entry per number.
    by_number: Option<Vec<(u32, Class<'db>)>>,
}

/// The classes that share one number.
enum Class<'db> {
    /// Exactly one class has the number: it, and its priorities once a
    /// summary has read them well formed.
    One {
        object: &'db dyn BACnetObject,
        priorities: Option<[u32; 3]>,
    },
    /// More than one class has the number, which fails every summary that
    /// names it.
    Duplicated,
}

impl<'db> NotificationClasses<'db> {
    /// The classes of `db`, not read yet.
    pub(super) fn new(db: &'db ObjectDatabase) -> Self {
        Self {
            db,
            by_number: None,
        }
    }

    /// The priorities of class `number`, which `event_object` names. A
    /// missing or duplicated class, or a malformed Priority, fails the
    /// object's summary.
    pub(super) fn priorities(
        &mut self,
        event_object: ObjectIdentifier,
        number: u32,
    ) -> Result<[u32; 3], EventSummaryProblem> {
        let db = self.db;
        let classes = self.by_number.get_or_insert_with(|| by_number(db));
        let Ok(index) = classes.binary_search_by_key(&number, |&(class, _)| class) else {
            return Err(operational_problem(
                event_object,
                EventSummaryFault::MissingClass(number),
            ));
        };
        match &mut classes[index].1 {
            Class::Duplicated => Err(operational_problem(
                event_object,
                EventSummaryFault::DuplicateClass(number),
            )),
            Class::One {
                priorities: Some(priorities),
                ..
            } => Ok(*priorities),
            Class::One { object, priorities } => {
                let read = read_priorities(*object, event_object)?;
                *priorities = Some(read);
                Ok(read)
            }
        }
    }
}

/// Every Notification Class of `db` whose number reads as an Unsigned32,
/// by number. A class whose number doesn't read is left out, as no summary
/// can name it.
///
/// Each class goes in at its place, found by binary search, rather than
/// being sorted afterwards, for flash. Against firmware-link's thumbv7m
/// reporting image before #2920 (254,248 octets of flash), a sort added
/// 2,888 octets and this adds 400.
///
/// Classes usually come in ascending order, so each is appended. One out of
/// order moves the entries after its place, so n classes in descending
/// order move about n * n / 2 entries. Measured on the host, that build
/// takes about 3.5 ms at 4,096 classes and 26 ms at 10,000, the database's
/// object cap. The configured handler, which the server and the Reporter
/// use, counts every Notification Class against its `max_objects` (4,096
/// by default), with the objects it would read, and refuses a request
/// over it before it builds anything.
fn by_number(db: &ObjectDatabase) -> Vec<(u32, Class<'_>)> {
    let identifiers = db.find_by_type(ObjectType::NOTIFICATION_CLASS);
    let mut by_number: Vec<(u32, Class<'_>)> = Vec::with_capacity(identifiers.len());
    for oid in &identifiers {
        let Some(object) = db.get(oid) else {
            continue;
        };
        let Some(number) = read_notification_class_number(object) else {
            continue;
        };
        match by_number.binary_search_by_key(&number, |&(class, _)| class) {
            Ok(index) => by_number[index].1 = Class::Duplicated,
            Err(index) => by_number.insert(
                index,
                (
                    number,
                    Class::One {
                        object,
                        priorities: None,
                    },
                ),
            ),
        }
    }
    by_number
}

fn read_notification_class_number(object: &dyn BACnetObject) -> Option<u32> {
    match object
        .read_property(PropertyIdentifier::NOTIFICATION_CLASS, None)
        .ok()?
    {
        PropertyValue::Unsigned(value) => u32::try_from(value).ok(),
        _ => None,
    }
}

/// The class's Priority, three Unsigned8 values. A fault is the summary's,
/// so it names `event_object`.
fn read_priorities(
    class: &dyn BACnetObject,
    event_object: ObjectIdentifier,
) -> Result<[u32; 3], EventSummaryProblem> {
    let PropertyValue::List(priorities) =
        read_required(class, event_object, PropertyIdentifier::PRIORITY)?
    else {
        return Err(operational_problem(
            event_object,
            EventSummaryFault::PriorityNotList,
        ));
    };
    let [offnormal, fault, normal] = priorities.as_slice() else {
        return Err(operational_problem(
            event_object,
            EventSummaryFault::PriorityNotThree,
        ));
    };

    Ok([
        read_priority_coordinate(event_object, offnormal, EventTransition::ToOffnormal)?,
        read_priority_coordinate(event_object, fault, EventTransition::ToFault)?,
        read_priority_coordinate(event_object, normal, EventTransition::ToNormal)?,
    ])
}

fn read_priority_coordinate(
    event_object: ObjectIdentifier,
    value: &PropertyValue,
    transition: EventTransition,
) -> Result<u32, EventSummaryProblem> {
    match value {
        PropertyValue::Unsigned(priority) if *priority <= 255 => Ok(*priority as u32),
        PropertyValue::Unsigned(_) => Err(operational_problem(
            event_object,
            EventSummaryFault::PriorityOver255(transition),
        )),
        _ => Err(operational_problem(
            event_object,
            EventSummaryFault::PriorityNotUnsigned(transition),
        )),
    }
}

#[cfg(test)]
#[path = "event_information_classes_tests.rs"]
mod tests;
