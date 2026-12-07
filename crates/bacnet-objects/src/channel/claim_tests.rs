//! The Channel's value under the claimed Protocol_Revision (#2846): the
//! two colour choices are revision 24's, and are refused below it.

use super::*;
use crate::database::ObjectDatabase;
use crate::traits::ClaimToken;

const R22: ProtocolRevision = ProtocolRevision::R22;
const R23: ProtocolRevision = ProtocolRevision::R23;
const R24: ProtocolRevision = ProtocolRevision::R24;

/// A lighting command, framed in `[0]`: revision 22's constructed choice.
const LIGHTING: [u8; 9] = [0x0E, 0x09, 0x01, 0x1C, 0x42, 0x48, 0x00, 0x00, 0x0F];

/// x 0.5 and y 0.25, framed in `[1]`.
const XY: [u8; 12] = [
    0x1E, 0x44, 0x3F, 0x00, 0x00, 0x00, 0x44, 0x3E, 0x80, 0x00, 0x00, 0x1F,
];

/// STEP_UP_CCT by 100 K, framed in `[2]`.
const STEP_UP: [u8; 6] = [0x2E, 0x09, 0x04, 0x59, 0x64, 0x2F];

fn oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::CHANNEL, 1).unwrap()
}

fn database(claimed: ProtocolRevision) -> ObjectDatabase {
    let mut db = ObjectDatabase::with_protocol_revision(claimed);
    db.add(Box::new(ChannelObject::new(1, "CH-1", 1).unwrap()))
        .unwrap();
    db
}

fn write(db: &mut ObjectDatabase, octets: &[u8]) -> Result<(), Error> {
    db.get_mut(&oid()).unwrap().write_property(
        PropertyIdentifier::PRESENT_VALUE,
        None,
        PropertyValue::ApplicationData(octets.to_vec()),
        None,
    )
}

fn present_value(db: &ObjectDatabase) -> PropertyValue {
    db.get(&oid())
        .unwrap()
        .read_property(PropertyIdentifier::PRESENT_VALUE, None)
        .unwrap()
}

fn unsupported() -> Error {
    Error::protocol(ErrorClass::PROPERTY, ErrorCode::DATATYPE_NOT_SUPPORTED)
}

/// Below 24 a write of either colour choice is refused and leaves the
/// value as it was; the lighting command, a primitive and NULL still go in.
#[test]
fn a_channel_below_24_refuses_the_colour_choices() {
    for claimed in [R22, R23] {
        let mut db = database(claimed);
        write(&mut db, &LIGHTING).unwrap();
        for colour in [&XY[..], &STEP_UP[..]] {
            assert_eq!(
                write(&mut db, colour).unwrap_err().to_string(),
                unsupported().to_string(),
                "{claimed}"
            );
            assert_eq!(
                present_value(&db),
                PropertyValue::ApplicationData(LIGHTING.to_vec()),
                "nothing newer than the claim is held, so none is served"
            );
        }
        db.get_mut(&oid())
            .unwrap()
            .write_property(
                PropertyIdentifier::PRESENT_VALUE,
                None,
                PropertyValue::Real(1.0),
                None,
            )
            .unwrap();
    }
}

/// At 24 both are taken and read back as written.
#[test]
fn a_channel_at_24_takes_and_serves_the_colour_choices() {
    let mut db = database(R24);
    for colour in [&XY[..], &STEP_UP[..]] {
        write(&mut db, colour).unwrap();
        assert_eq!(
            present_value(&db),
            PropertyValue::ApplicationData(colour.to_vec())
        );
    }
}

/// The Channel follows its database: 22 on its own, the database's claim
/// from the add, and a new claim when the database is given one.
#[test]
fn a_channel_takes_its_claim_from_the_database() {
    let mut alone = ChannelObject::new(1, "CH-1", 1).unwrap();
    assert_eq!(alone.protocol_revision(), R22);
    let colour = PropertyValue::ApplicationData(XY.to_vec());
    assert_eq!(
        alone
            .write_property(PropertyIdentifier::PRESENT_VALUE, None, colour, None)
            .unwrap_err()
            .to_string(),
        unsupported().to_string()
    );

    let mut db = database(R22);
    write(&mut db, &XY).unwrap_err();
    db.set_protocol_revision(R24).unwrap();
    write(&mut db, &XY).unwrap();
    // A malformed colour is still an encoding error, at any claim.
    for claimed in [R22, R24] {
        let mut db = database(claimed);
        assert_eq!(
            write(&mut db, &[0x1E, 0x44, 0x3F, 0x1F])
                .unwrap_err()
                .to_string(),
            common::invalid_data_encoding_error().to_string()
        );
    }
}

/// Told a claim through the trait, as a wrapper passes it on, the Channel
/// holds to it, and refuses one without the choice it holds.
#[test]
fn a_channel_holds_to_the_claim_it_is_told() {
    let colour = || PropertyValue::ApplicationData(XY.to_vec());
    let mut channel = ChannelObject::new(1, "CH-1", 1).unwrap();
    let write = |channel: &mut ChannelObject, value| {
        channel.write_property(PropertyIdentifier::PRESENT_VALUE, None, value, None)
    };
    write(&mut channel, colour()).unwrap_err();
    channel.tell_claim(R24, &ClaimToken::new()).unwrap();
    assert_eq!(channel.protocol_revision(), R24);
    write(&mut channel, colour()).unwrap();
    // Holding the colour, it can't be told a claim without that choice.
    for lower in [R22, R23] {
        // Asked first, it refuses what being told refuses.
        assert!(matches!(
            channel.check_claim(lower),
            Err(RevisionError::ChannelValue { .. })
        ));
        match channel.tell_claim(lower, &ClaimToken::new()) {
            Err(RevisionError::ChannelValue {
                object,
                claimed,
                needs,
            }) => assert_eq!((object, claimed, needs), (oid(), lower, R24)),
            other => panic!("{other:?}"),
        }
        assert_eq!(channel.protocol_revision(), R24);
    }
    write(&mut channel, PropertyValue::Null).unwrap();
    channel.tell_claim(R22, &ClaimToken::new()).unwrap();
    write(&mut channel, colour()).unwrap_err();
}
