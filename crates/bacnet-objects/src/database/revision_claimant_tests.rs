//! An application object that keeps the claim (#2882): `check_addable`
//! gives its own refusal, as `add` does, and a refused change survives an
//! object that won't take its claim back.

use super::*;
use crate::property_metadata::PropertyMetadata;
use crate::schedule::ScheduleObject;
use alloc::borrow::Cow;
use bacnet_types::enums::{ErrorClass, ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

const R22: ProtocolRevision = ProtocolRevision::R22;
const R23: ProtocolRevision = ProtocolRevision::R23;
const R24: ProtocolRevision = ProtocolRevision::R24;

fn av9() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 9).unwrap()
}

/// Takes no claim above the one it holds and none below `floor`, nothing
/// of which shows in its rows. Unless `honest`, it answers
/// [`BACnetObject::check_claim`] yes whatever being told says.
struct Claimant {
    held: ProtocolRevision,
    floor: ProtocolRevision,
    honest: bool,
}

impl Claimant {
    fn refusal(&self, claimed: ProtocolRevision) -> Result<(), RevisionError> {
        if claimed > self.held || claimed < self.floor {
            return Err(RevisionError::Property {
                object_type: ObjectType::ANALOG_VALUE,
                property: PropertyIdentifier::PRESENT_VALUE,
                claimed,
                needs: None,
            });
        }
        Ok(())
    }
}

impl BACnetObject for Claimant {
    fn object_identifier(&self) -> ObjectIdentifier {
        av9()
    }

    fn object_name(&self) -> &str {
        "AV-9"
    }

    fn read_property(&self, _: PropertyIdentifier, _: Option<u32>) -> Result<PropertyValue, Error> {
        Err(Error::protocol(
            ErrorClass::PROPERTY,
            ErrorCode::UNKNOWN_PROPERTY,
        ))
    }

    fn write_property(
        &mut self,
        _: PropertyIdentifier,
        _: Option<u32>,
        _: PropertyValue,
        _: Option<u8>,
    ) -> Result<(), Error> {
        Err(Error::protocol(
            ErrorClass::PROPERTY,
            ErrorCode::WRITE_ACCESS_DENIED,
        ))
    }

    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        crate::test_rows::read_only(&[])
    }

    fn check_claim(&self, claimed: ProtocolRevision) -> Result<(), RevisionError> {
        if !self.honest {
            return Ok(());
        }
        self.refusal(claimed)
    }

    fn tell_claim(
        &mut self,
        claimed: ProtocolRevision,
        _: &ClaimToken,
    ) -> Result<(), RevisionError> {
        self.refusal(claimed)?;
        self.held = claimed;
        Ok(())
    }
}

fn claimant(floor: ProtocolRevision, honest: bool) -> Box<dyn BACnetObject> {
    Box::new(Claimant {
        held: R24,
        floor,
        honest,
    })
}

fn held(db: &ObjectDatabase) -> ProtocolRevision {
    db.stored_as::<Claimant>(&av9()).expect("held").held
}

/// An object that refuses a claim nothing in its rows shows is refused by
/// `check_addable` as by `add`, so the check still gives every refusal
/// `add` gives (#2752).
#[test]
fn check_addable_asks_the_object_whether_it_takes_the_claim() {
    for (claimed, takes) in [(R22, false), (R23, true), (R24, true)] {
        let mut db = ObjectDatabase::with_protocol_revision(claimed);
        let object = claimant(R23, true);
        assert_eq!(
            db.check_addable(object.as_ref()).is_ok(),
            takes,
            "{claimed:?}"
        );
        assert_eq!(db.add(object).is_ok(), takes, "{claimed:?}");
    }
}

/// One that says yes and then refuses being told is refused by `add`
/// after `check_addable` took it, and is not held: the one way past the
/// check, and the object's own doing.
#[test]
fn an_object_going_back_on_its_answer_is_refused_at_the_tell() {
    let mut db = ObjectDatabase::with_protocol_revision(R22);
    let object = claimant(R23, false);
    db.check_addable(object.as_ref()).unwrap();
    assert!(matches!(db.add(object), Err(Error::Revision(_))));
    assert!(db.get(&av9()).is_none());
}

/// A change refused by a TRUE Schedule after the claimant took the lower
/// claim tells every object the old one again. The claimant won't take it
/// back: that is logged, it keeps the lower one, and the database and the
/// Schedule go back to 24 without a panic.
#[test]
fn a_refused_change_survives_an_object_that_wont_take_its_claim_back() {
    let mut db = ObjectDatabase::with_protocol_revision(R24);
    db.add(claimant(R22, true)).unwrap();
    let mut every = ScheduleObject::new(1, "SCH-1", PropertyValue::Null).unwrap();
    every.set_write_every_scheduled_action(true);
    db.add(Box::new(every)).unwrap();

    assert!(matches!(
        db.set_protocol_revision(R22),
        Err(Error::Revision(RevisionError::Property { .. }))
    ));
    assert_eq!(db.protocol_revision(), R24);
    assert_eq!(held(&db), R22);
    let schedule = ObjectIdentifier::new(ObjectType::SCHEDULE, 1).unwrap();
    assert_eq!(
        db.stored_as::<ScheduleObject>(&schedule)
            .unwrap()
            .protocol_revision(),
        R24
    );
}
