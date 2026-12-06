//! What a database already holds, against its claim (#2846): an object
//! the adapter hook left in a slot, and a Channel's colour value when the
//! claim is lowered.

use super::*;

/// The adapter hook can put any object in a slot, so what it leaves is
/// held to the claim. A trimmed output swapped in below 24 is refused and
/// does not stay: the database holds nothing under the identifier, so the
/// row is never served, and the refused object comes back to the caller.
/// One that fits stays.
#[test]
fn an_adapter_that_leaves_newer_rows_is_refused_and_taken_out() {
    let plain = || Box::new(LightingOutputObject::new(1, "LO-trim").unwrap());
    let oid = plain().object_identifier();
    for claimed in [R22, R23] {
        let mut db = ObjectDatabase::with_protocol_revision(claimed);
        db.add(plain()).unwrap();
        let before = db.database_revision();
        let crate::database::AdapterRefused { error, object } = db
            .with_object_adapter(&oid, |slot| *slot = Box::new(trimmed_output()))
            .unwrap_err();
        assert_eq!(
            revision_error(Err(error)),
            RevisionError::Property {
                object_type: ObjectType::LIGHTING_OUTPUT,
                property: PropertyIdentifier::HIGH_END_TRIM,
                claimed,
                needs: Some(R24),
            }
        );
        // Nothing serves the row: the object is out, as a removed one is.
        assert!(db.get(&oid).is_none());
        assert!(db.find_by_name("LO-trim").is_none());
        assert!(db.find_by_type(ObjectType::LIGHTING_OUTPUT).is_empty());
        assert!(db.object_list().all(|listed| listed != oid));
        assert_ne!(db.database_revision(), before);
        for (_, object) in db.iter_objects() {
            check_revision(
                claimed,
                object.object_identifier().object_type(),
                &object.property_metadata(),
            )
            .unwrap();
        }
        // The caller has what the callback left, to put right and add.
        let object = object.expect("the refused object");
        assert_eq!(
            object
                .read_property(PropertyIdentifier::HIGH_END_TRIM, None)
                .unwrap(),
            PropertyValue::Real(90.0)
        );
        assert!(db.add(object).is_err());
        db.add(plain()).unwrap();
        assert_eq!(
            db.with_object_adapter(&oid, |slot| *slot = plain())
                .unwrap(),
            Some(())
        );
    }
    let mut db = ObjectDatabase::with_protocol_revision(R24);
    db.add(plain()).unwrap();
    db.with_object_adapter(&oid, |slot| *slot = Box::new(trimmed_output()))
        .unwrap();
    assert!(db.get(&oid).is_some());
    // A refusal before the callback takes nothing out.
    let missing = ObjectIdentifier::new(ObjectType::LIGHTING_OUTPUT, 77).unwrap();
    assert_eq!(db.with_object_adapter(&missing, |_| ()).unwrap(), None);
}

/// A Channel holding a colour value keeps its database at 24: lowering the
/// claim is refused, naming the Channel, until it holds another value.
#[test]
fn a_channel_holding_a_colour_value_keeps_the_claim_from_being_lowered() {
    use crate::channel::ChannelObject;
    // x 0.5 and y 0.25 in `[1]`, and STEP_UP_CCT by 100 K in `[2]`.
    let xy: &[u8] = &[
        0x1E, 0x44, 0x3F, 0x00, 0x00, 0x00, 0x44, 0x3E, 0x80, 0x00, 0x00, 0x1F,
    ];
    let command: &[u8] = &[0x2E, 0x09, 0x04, 0x59, 0x64, 0x2F];
    let channel = ObjectIdentifier::new(ObjectType::CHANNEL, 3).unwrap();
    for colour in [xy, command] {
        let mut db = ObjectDatabase::with_protocol_revision(R24);
        db.add(Box::new(ChannelObject::new(3, "CH-3", 1).unwrap()))
            .unwrap();
        let write = |db: &mut ObjectDatabase, value| {
            db.get_mut(&channel).unwrap().write_property(
                PropertyIdentifier::PRESENT_VALUE,
                None,
                value,
                None,
            )
        };
        write(&mut db, PropertyValue::ApplicationData(colour.to_vec())).unwrap();
        for lower in [R22, R23] {
            let refused = revision_error(db.set_protocol_revision(lower));
            assert_eq!(
                refused,
                RevisionError::ChannelValue {
                    object: channel,
                    claimed: lower,
                    needs: R24,
                }
            );
            assert!(
                refused
                    .to_string()
                    .contains("Channel 3 holds a colour value")
            );
            assert_eq!(db.protocol_revision(), R24);
            assert_eq!(
                db.get(&channel)
                    .unwrap()
                    .read_property(PropertyIdentifier::PRESENT_VALUE, None)
                    .unwrap(),
                PropertyValue::ApplicationData(colour.to_vec())
            );
        }
        // Taken out holding the colour, it does not go into a lower device.
        let held = db.remove(&channel).unwrap().unwrap();
        let lower = ObjectDatabase::with_protocol_revision(R23);
        assert_eq!(
            revision_error(lower.check_addable(held.as_ref())),
            RevisionError::ChannelValue {
                object: channel,
                claimed: R23,
                needs: R24,
            }
        );
        db.add(held).unwrap();
        // Another value, and the claim goes down.
        write(&mut db, PropertyValue::Real(1.0)).unwrap();
        db.set_protocol_revision(R22).unwrap();
        assert!(write(&mut db, PropertyValue::ApplicationData(colour.to_vec())).is_err());
    }
}
