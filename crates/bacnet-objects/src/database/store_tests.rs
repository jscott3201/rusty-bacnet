//! The event index: which objects a walk gives as their standing moves,
//! and that every built-in type's standing agrees with what it serves.

use alloc::borrow::Cow;

use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::enums::{EventState, ObjectType, PropertyIdentifier as P};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use crate::catalogue::representatives;
use crate::database::ObjectDatabase;
use crate::property_metadata::{
    PropertyConformance::RequiredRead, PropertyMetadata, PropertyWriteCapability::Always,
};
use crate::traits::{BACnetObject, EventStanding};

const ROWS: [PropertyMetadata; 3] = [
    PropertyMetadata::new(P::EVENT_STATE, RequiredRead, None, Always),
    PropertyMetadata::new(P::NOTIFY_TYPE, RequiredRead, None, Always),
    PropertyMetadata::new(P::ACKED_TRANSITIONS, RequiredRead, None, Always),
];

/// How a [`Reporter`] answers [`BACnetObject::event_standing`].
#[derive(Clone, Copy)]
enum Says {
    /// From its Event_State, as a built-in reporter does.
    ItsState,
    /// The default.
    Unknown,
    /// Silent, whatever its state: an object with no event properties.
    Silent,
}

/// A Large Analog Value whose Event_State a write sets.
struct Reporter {
    oid: ObjectIdentifier,
    name: String,
    event_state: EventState,
    says: Says,
}

fn reporter(instance: u32, says: Says) -> Box<Reporter> {
    Box::new(Reporter {
        oid: oid(instance),
        name: format!("reporter-{instance}"),
        event_state: EventState::NORMAL,
        says,
    })
}

fn oid(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::LARGE_ANALOG_VALUE, instance).unwrap()
}

impl BACnetObject for Reporter {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.oid
    }

    fn object_name(&self) -> &str {
        &self.name
    }

    fn read_property(&self, property: P, _: Option<u32>) -> Result<PropertyValue, Error> {
        match (property, self.says) {
            (_, Says::Silent) => Err(crate::common::unknown_property_error()),
            (P::EVENT_STATE, _) => Ok(PropertyValue::Enumerated(self.event_state.to_raw())),
            (P::ACKED_TRANSITIONS, _) => Ok(PropertyValue::BitString {
                unused_bits: 5,
                data: vec![EventTransitionBits::all().to_bacnet()],
            }),
            _ => Err(crate::common::unknown_property_error()),
        }
    }

    fn write_property(
        &mut self,
        _: P,
        _: Option<u32>,
        value: PropertyValue,
        _: Option<u8>,
    ) -> Result<(), Error> {
        let PropertyValue::Enumerated(raw) = value else {
            return Err(crate::common::invalid_data_type_error());
        };
        self.event_state = EventState::from_raw(raw);
        Ok(())
    }

    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        match self.says {
            Says::Silent => Cow::Borrowed(&[]),
            _ => Cow::Borrowed(&ROWS),
        }
    }

    fn event_standing(&self) -> EventStanding {
        match self.says {
            Says::ItsState => EventStanding::of(self.event_state, EventTransitionBits::all()),
            Says::Unknown => EventStanding::Unknown,
            Says::Silent => EventStanding::Silent,
        }
    }
}

/// Set `instance`'s Event_State through a mutable borrow from the database.
fn set(db: &mut ObjectDatabase, instance: u32, state: EventState) {
    db.get_mut(&oid(instance))
        .unwrap()
        .write_property(
            P::EVENT_STATE,
            None,
            PropertyValue::Enumerated(state.to_raw()),
            None,
        )
        .unwrap();
}

/// The instances a walk gives, in the order it gives them.
fn walk(db: &ObjectDatabase, with_quiet: bool) -> Vec<u32> {
    let walk = db.event_walk(with_quiet);
    let len = walk.len();
    let instances: Vec<u32> = walk.map(|oid| oid.instance_number()).collect();
    assert_eq!(instances.len(), len, "the walk's length is exact");
    // The objects themselves are the walk's, in its order, whichever way
    // the store gathers them.
    let objects: Vec<u32> = db
        .event_objects(with_quiet)
        .into_iter()
        .map(|(oid, object)| {
            assert_eq!(object.object_identifier(), oid);
            oid.instance_number()
        })
        .collect();
    assert_eq!(objects, instances);
    instances
}

fn database(objects: impl IntoIterator<Item = (u32, Says)>) -> ObjectDatabase {
    let mut db = ObjectDatabase::new();
    for (instance, says) in objects {
        db.add(reporter(instance, says)).unwrap();
    }
    db
}

/// An object borrowed mutably is in every walk until the next borrow of
/// another object settles it; from then on it is in the walk its state
/// gives it.
#[test]
fn a_borrowed_object_is_walked_until_another_borrow_settles_it() {
    let mut db = database([(1, Says::ItsState), (2, Says::ItsState)]);
    assert_eq!(walk(&db, false), []);
    assert_eq!(walk(&db, true), [1, 2]);

    // 1 goes active under its borrow: pending, so walked at once.
    set(&mut db, 1, EventState::OFFNORMAL);
    assert_eq!(walk(&db, false), [1]);
    assert_eq!(walk(&db, true), [1, 2]);

    // Borrowing 2 settles 1 as Active; 2, unchanged, is pending.
    set(&mut db, 2, EventState::NORMAL);
    assert_eq!(walk(&db, false), [1, 2]);
    assert_eq!(walk(&db, true), [1, 2]);

    // 1 back to NORMAL: still walked while pending; 2 settled as Quiet.
    set(&mut db, 1, EventState::NORMAL);
    assert_eq!(walk(&db, false), [1]);

    // Borrowing 2 settles 1 as Quiet, and 2 is pending.
    set(&mut db, 2, EventState::NORMAL);
    assert_eq!(walk(&db, false), [2]);
    assert_eq!(walk(&db, true), [1, 2]);
}

/// A repeated borrow of one object keeps it pending, whatever it does.
#[test]
fn repeated_borrows_of_one_object_keep_it_walked() {
    let mut db = database([(1, Says::ItsState), (2, Says::ItsState)]);
    for state in [
        EventState::OFFNORMAL,
        EventState::NORMAL,
        EventState::FAULT,
        EventState::NORMAL,
    ] {
        set(&mut db, 1, state);
        assert_eq!(walk(&db, false), [1]);
    }
    // A borrow that finds no object settles the last one all the same.
    assert!(db.get_mut(&oid(9)).is_none());
    assert_eq!(walk(&db, false), []);
}

/// A visit of every object settles each as the visit of it ends.
#[test]
fn visiting_every_object_settles_each() {
    let mut db = database((1..=5).rev().map(|instance| (instance, Says::ItsState)));
    set(&mut db, 3, EventState::OFFNORMAL);
    db.for_each_object_mut(|oid, object| {
        let state = if oid.instance_number() % 2 == 0 {
            EventState::HIGH_LIMIT
        } else {
            EventState::NORMAL
        };
        object
            .write_property(
                P::EVENT_STATE,
                None,
                PropertyValue::Enumerated(state.to_raw()),
                None,
            )
            .unwrap();
    });
    assert_eq!(walk(&db, false), [2, 4]);
    assert_eq!(walk(&db, true), [1, 2, 3, 4, 5]);
}

/// A visit that panics part-way leaves the object it was on walked: it is
/// pending from before the visit, so a caught panic can't hide an alarm
/// the visit raised.
#[cfg(feature = "std")]
#[test]
fn a_visit_that_panics_leaves_its_object_walked() {
    let mut db = database((1..=5).map(|instance| (instance, Says::ItsState)));
    // Settle the last add.
    set(&mut db, 1, EventState::NORMAL);
    set(&mut db, 2, EventState::NORMAL);
    assert_eq!(walk(&db, false), [2]);
    let mut raised = None;
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        db.for_each_object_mut(|oid, object| {
            if raised.is_none() && oid.instance_number() != 2 {
                object
                    .write_property(
                        P::EVENT_STATE,
                        None,
                        PropertyValue::Enumerated(EventState::OFFNORMAL.to_raw()),
                        None,
                    )
                    .unwrap();
                raised = Some(oid.instance_number());
                panic!("the visit fails after its write");
            }
        });
    }));
    assert!(caught.is_err());
    let raised = raised.unwrap();
    assert!(walk(&db, false).contains(&raised));
    // The next borrow of another object settles it where its state puts it.
    set(&mut db, 2, EventState::NORMAL);
    assert_eq!(walk(&db, false), [raised.min(2), raised.max(2)]);
    set(&mut db, raised, EventState::NORMAL);
    assert_eq!(walk(&db, false), [raised]);
}

/// A walk of few objects looks each up; one of most of the store, or with
/// the quiet objects, passes over the store once. Both give the walk.
#[test]
fn the_objects_of_a_walk_are_the_same_gathered_either_way() {
    let mut db = database((1..=40).rev().map(|instance| (instance, Says::ItsState)));
    set(&mut db, 40, EventState::NORMAL);
    for active in 1..=40 {
        // `walk` compares the two at each size: 1 of 40 up to 40 of 40.
        set(&mut db, active, EventState::FAULT);
        let walked = walk(&db, false);
        assert!(walked.len() == active as usize || walked.len() == active as usize + 1);
        assert_eq!(walk(&db, true), (1..=40).collect::<Vec<_>>());
    }
}

/// Unknown objects are always walked, Silent ones only while pending, and a
/// walk comes in identifier order however the objects were added.
#[test]
fn a_walk_merges_its_lists_in_identifier_order() {
    let mut db = database([
        (9, Says::Unknown),
        (7, Says::ItsState),
        (8, Says::Silent),
        (2, Says::ItsState),
        (5, Says::Unknown),
        (1, Says::Silent),
    ]);
    assert_eq!(walk(&db, false), [5, 9]);
    assert_eq!(walk(&db, true), [2, 5, 7, 9]);
    set(&mut db, 7, EventState::LOW_LIMIT);
    assert_eq!(walk(&db, false), [5, 7, 9]);
    // The Silent object is pending: walked, between its neighbours.
    set(&mut db, 8, EventState::NORMAL);
    assert_eq!(walk(&db, false), [5, 7, 8, 9]);
    assert_eq!(walk(&db, true), [2, 5, 7, 8, 9]);
    set(&mut db, 1, EventState::NORMAL);
    assert_eq!(walk(&db, false), [1, 5, 7, 9]);
}

/// Adding, replacing and removing move an object in and out of the lists,
/// pending or not.
#[test]
fn adds_replacements_and_removals_keep_the_lists() {
    let mut db = database([(1, Says::ItsState), (2, Says::ItsState)]);
    let mut active = reporter(3, Says::ItsState);
    active.event_state = EventState::OFFNORMAL;
    db.add(active).unwrap();
    assert_eq!(walk(&db, false), [3]);

    // Replaced by a quiet object while pending and active.
    set(&mut db, 3, EventState::FAULT);
    db.add(reporter(3, Says::ItsState)).unwrap();
    assert_eq!(walk(&db, false), []);
    assert_eq!(walk(&db, true), [1, 2, 3]);

    // Replaced by one that doesn't say.
    db.add(reporter(2, Says::Unknown)).unwrap();
    assert_eq!(walk(&db, false), [2]);

    // Removed while pending, and removed while listed.
    set(&mut db, 1, EventState::OFFNORMAL);
    assert!(db.remove(&oid(1)).unwrap().is_some());
    assert_eq!(walk(&db, false), [2]);
    assert!(db.remove(&oid(2)).unwrap().is_some());
    assert!(db.remove(&oid(3)).unwrap().is_some());
    assert_eq!(walk(&db, true), []);
    assert!(db.is_empty());
}

/// Every built-in type says where it stands, and says so truthfully: one
/// that lends event reporting answers from its state, and every other one
/// answers Silent and indeed has no event properties. The database's debug
/// check of each answer runs as each is added.
#[test]
fn every_built_in_type_says_where_it_stands() {
    let mut db = ObjectDatabase::with_protocol_revision(
        bacnet_types::protocol_revision::ProtocolRevision::R24,
    );
    let mut quiet = 0;
    for object in representatives() {
        let kind = object.object_identifier().object_type();
        let standing = object.event_standing();
        let rows = object.property_metadata();
        let event_rows = [P::EVENT_STATE, P::ACKED_TRANSITIONS, P::NOTIFY_TYPE]
            .iter()
            .all(|&property| crate::property_metadata::has_property(&rows, property));
        // A Silent object has no event properties (a Loop serves
        // Event_State alone, which puts it in no answer).
        assert!(
            standing != EventStanding::Silent || !event_rows,
            "{kind:?}: an object with the event properties isn't Silent"
        );
        if cfg!(feature = "event-reporting") {
            let expected = if object.event_reporting().is_some() {
                EventStanding::Quiet
            } else {
                EventStanding::Silent
            };
            assert_eq!(standing, expected, "{kind:?}");
            assert_eq!(event_rows, standing == EventStanding::Quiet, "{kind:?}");
        } else {
            // Without the feature a reporter keeps the default answer.
            assert!(
                matches!(standing, EventStanding::Silent | EventStanding::Unknown),
                "{kind:?}"
            );
        }
        drop(rows);
        if kind != ObjectType::DEVICE {
            db.add(object).unwrap();
            quiet += usize::from(standing == EventStanding::Quiet);
        }
    }
    // None is walked until its state moves, but for the one object the last
    // add left pending (it judges references to the object added); the
    // reporters are quiet.
    if cfg!(feature = "event-reporting") {
        assert!(db.event_walk(false).len() <= 1);
        assert!(quiet >= 10, "{quiet}");
    }
    let walked = db.event_walk(true).len();
    assert!(walked >= quiet, "{walked} {quiet}");
}
