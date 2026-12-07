//! The database tells each object the claim through the trait, so an object
//! inside a wrapper that forwards [`BACnetObject::tell_claim`] keeps in step
//! with it as a bare one does (#2882): a wrapped Schedule follows a lowered
//! claim, a wrapped Channel learns a raised one, and a refused change tells
//! every object the claim again.

use super::*;
use crate::channel::ChannelObject;
use crate::database::test_wrapper::Plain;
use crate::schedule::ScheduleObject;
use bacnet_types::enums::{ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::error::RemoteError;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

const R22: ProtocolRevision = ProtocolRevision::R22;
const R24: ProtocolRevision = ProtocolRevision::R24;
const EVERY: PropertyIdentifier = PropertyIdentifier::WRITE_EVERY_SCHEDULED_ACTION;

/// x 0.5 and y 0.25, framed in `[1]`: revision 24's xy colour.
const XY: [u8; 12] = [
    0x1E, 0x44, 0x3F, 0x00, 0x00, 0x00, 0x44, 0x3E, 0x80, 0x00, 0x00, 0x1F,
];

fn schedule(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::SCHEDULE, instance).unwrap()
}

fn channel() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::CHANNEL, 1).unwrap()
}

/// A database claiming `claimed` with Schedule `instance`, FALSE, wrapped
/// by `wrap` through the adapter hook.
fn wrapped_schedule(
    claimed: ProtocolRevision,
    instance: u32,
    wrap: fn(&mut Box<dyn BACnetObject>),
) -> ObjectDatabase {
    let mut db = ObjectDatabase::with_protocol_revision(claimed);
    let name = format!("SCH-{instance}");
    db.add(Box::new(
        ScheduleObject::new(instance, &name, PropertyValue::Null).unwrap(),
    ))
    .unwrap();
    db.with_object_adapter(&schedule(instance), wrap)
        .unwrap()
        .unwrap();
    db
}

fn every(db: &ObjectDatabase, instance: u32) -> Result<PropertyValue, Error> {
    db.get(&schedule(instance))
        .unwrap()
        .read_property(EVERY, None)
}

fn code(result: Result<impl core::fmt::Debug, Error>) -> ErrorCode {
    match result {
        Err(Error::Remote(RemoteError::Error { code, .. })) => code,
        other => panic!("expected an error, got {other:?}"),
    }
}

fn needs_24(claimed: ProtocolRevision) -> RevisionError {
    RevisionError::Property {
        object_type: ObjectType::SCHEDULE,
        property: EVERY,
        claimed,
        needs: Some(R24),
    }
}

fn refusal(result: Result<(), Error>) -> RevisionError {
    match result {
        Err(Error::Revision(error)) => error,
        other => panic!("expected a claim refusal, got {other:?}"),
    }
}

fn write_colour(db: &mut ObjectDatabase) -> Result<(), Error> {
    db.get_mut(&channel()).unwrap().write_property(
        PropertyIdentifier::PRESENT_VALUE,
        None,
        PropertyValue::ApplicationData(XY.to_vec()),
        None,
    )
}

/// The case the review found: a Schedule added at 24 and then wrapped
/// lists Write_Every_Scheduled_Action through the wrapper. Told 22 through
/// it, it drops the row, so the claim goes down, and back up.
#[test]
fn a_wrapped_schedule_follows_the_claim_down_and_up() {
    let mut db = wrapped_schedule(R24, 1, Plain::wrap);
    assert_eq!(every(&db, 1).unwrap(), PropertyValue::Boolean(false));
    db.set_protocol_revision(R22).unwrap();
    assert_eq!(code(every(&db, 1)), ErrorCode::UNKNOWN_PROPERTY);
    db.set_protocol_revision(R24).unwrap();
    assert_eq!(every(&db, 1).unwrap(), PropertyValue::Boolean(false));
}

/// A wrapper that keeps the claim from the object inside leaves it at the
/// claim it had: the database can't lower the claim past it, and says
/// which row is in the way. Telling it is the application's job.
#[test]
fn a_wrapper_that_does_not_forward_the_claim_keeps_it_from_the_object() {
    let mut db = wrapped_schedule(R24, 1, Plain::deaf);
    assert_eq!(refusal(db.set_protocol_revision(R22)), needs_24(R22));
    assert_eq!(db.protocol_revision(), R24);
    assert_eq!(every(&db, 1).unwrap(), PropertyValue::Boolean(false));
}

/// A refusal leaves every object as it was. All are told the lower claim
/// before any is judged, so the FALSE Schedules, wrapped and bare, and the
/// Channel have all taken it when the TRUE Schedule refuses; each is told
/// 24 again.
#[test]
fn a_refused_change_tells_every_object_the_claim_again() {
    let mut db = wrapped_schedule(R24, 1, Plain::wrap);
    db.add(Box::new(
        ScheduleObject::new(2, "SCH-2", PropertyValue::Null).unwrap(),
    ))
    .unwrap();
    let mut held = ScheduleObject::new(3, "SCH-3", PropertyValue::Null).unwrap();
    held.set_write_every_scheduled_action(true);
    db.add(Box::new(held)).unwrap();
    db.add(Box::new(ChannelObject::new(1, "CH-1", 1).unwrap()))
        .unwrap();

    assert_eq!(refusal(db.set_protocol_revision(R22)), needs_24(R22));
    assert_eq!(db.protocol_revision(), R24);
    for instance in [1, 2] {
        assert_eq!(
            every(&db, instance).unwrap(),
            PropertyValue::Boolean(false),
            "Schedule {instance}"
        );
    }
    assert_eq!(every(&db, 3).unwrap(), PropertyValue::Boolean(true));
    // The Channel is at 24 again: it takes the xy colour.
    write_colour(&mut db).unwrap();
}

/// A wrapped Channel learns a raised claim through its wrapper and takes
/// the colour choices; while it holds one, the claim can't go below 24.
/// Behind a wrapper that keeps the claim from it, it stays at 22 and
/// refuses them.
#[test]
fn a_wrapped_channel_learns_its_claim() {
    for forwards in [true, false] {
        let mut db = ObjectDatabase::with_protocol_revision(R22);
        db.add(Box::new(ChannelObject::new(1, "CH-1", 1).unwrap()))
            .unwrap();
        let wrap = if forwards { Plain::wrap } else { Plain::deaf };
        db.with_object_adapter(&channel(), wrap).unwrap().unwrap();
        db.set_protocol_revision(R24).unwrap();
        if !forwards {
            assert_eq!(
                code(write_colour(&mut db)),
                ErrorCode::DATATYPE_NOT_SUPPORTED
            );
            continue;
        }
        write_colour(&mut db).unwrap();
        assert_eq!(
            refusal(db.set_protocol_revision(R22)),
            RevisionError::ChannelValue {
                object: channel(),
                claimed: R22,
                needs: R24,
            }
        );
        write_colour(&mut db).unwrap();
    }
}

/// An object wrapped before it is added is told the claim through the
/// wrapper as it comes in.
#[test]
fn an_added_wrapper_passes_the_claim_in() {
    let mut wrapped: Box<dyn BACnetObject> =
        Box::new(ScheduleObject::new(1, "SCH-1", PropertyValue::Null).unwrap());
    Plain::wrap(&mut wrapped);
    let mut db = ObjectDatabase::with_protocol_revision(R24);
    db.add(wrapped).unwrap();
    assert_eq!(every(&db, 1).unwrap(), PropertyValue::Boolean(false));
}
