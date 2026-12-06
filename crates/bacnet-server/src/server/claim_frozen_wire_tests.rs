//! The claimed Protocol_Revision has one owner and is fixed while a server
//! runs (#2846): each way an application might try to move it on a running
//! server is refused, and the Device's Protocol_Revision,
//! Protocol_Object_Types_Supported and Protocol_Services_Supported, read on
//! the wire, stay those of the claim the server started with.

use super::*;
use bacnet_objects::color::ColorObject;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_objects::traits::BACnetObject;
use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};
use std::borrow::Cow;

const R22: ProtocolRevision = ProtocolRevision::R22;
const R24: ProtocolRevision = ProtocolRevision::R24;
/// The instance of the Device `Wire::start` serves, so a Device built here
/// takes its place.
const INSTANCE: u32 = 2669;

fn identity(claimed: ProtocolRevision) -> DeviceIdentity {
    DeviceIdentity::new(INSTANCE, 0)
        .unwrap()
        .with_protocol_revision(claimed)
}

fn device(claimed: ProtocolRevision) -> DeviceObject {
    DeviceObject::new(DeviceConfig {
        identity: identity(claimed),
        ..DeviceConfig::default()
    })
    .unwrap()
}

/// An application's own Device type: the bundled one behind its own type,
/// which the database can't look into.
struct OwnDevice(DeviceObject);

impl BACnetObject for OwnDevice {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.0.object_identifier()
    }
    fn object_name(&self) -> &str {
        self.0.object_name()
    }
    fn read_property(
        &self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        self.0.read_property(property, array_index)
    }
    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: PropertyValue,
        priority: Option<u8>,
    ) -> Result<(), Error> {
        self.0
            .write_property(property, array_index, value, priority)
    }
    fn property_metadata(&self) -> Cow<'_, [bacnet_objects::property_metadata::PropertyMetadata]> {
        self.0.property_metadata()
    }
}

fn revision_error(result: Result<(), Error>) -> RevisionError {
    match result {
        Err(Error::Revision(error)) => error,
        other => panic!("expected a revision refusal, got {other:?}"),
    }
}

/// The three properties a claim decides, as the wire gives them.
async fn claim_on_the_wire(wire: &mut Wire) -> [Vec<PropertyValue>; 3] {
    [
        wire.read(PropertyIdentifier::PROTOCOL_REVISION, None)
            .await
            .unwrap(),
        wire.read(PropertyIdentifier::PROTOCOL_OBJECT_TYPES_SUPPORTED, None)
            .await
            .unwrap(),
        wire.read(PropertyIdentifier::PROTOCOL_SERVICES_SUPPORTED, None)
            .await
            .unwrap(),
    ]
}

/// What a device claiming `claimed` states: the number, and an object-types
/// string of that claim's length with Color in it only from 24.
fn assert_states(read: &[Vec<PropertyValue>; 3], claimed: ProtocolRevision) {
    assert_eq!(
        read[0],
        [PropertyValue::Unsigned(u64::from(claimed.get()))],
        "Protocol_Revision"
    );
    let bits = |values: &[PropertyValue]| match values {
        [PropertyValue::BitString { unused_bits, data }] => {
            (data.len() * 8 - usize::from(*unused_bits), data.clone())
        }
        other => panic!("not a bit string: {other:?}"),
    };
    let (types, data) = bits(&read[1]);
    let color = usize::try_from(ObjectType::COLOR.to_raw()).unwrap();
    assert_eq!(types, if claimed >= R24 { 65 } else { 63 }, "object types");
    let lists_color = data
        .get(color / 8)
        .is_some_and(|octet| octet & (0x80 >> (color % 8)) != 0);
    assert_eq!(lists_color, claimed >= R24, "Color in the object types");
    assert_eq!(bits(&read[2]).0, 49, "services");
}

/// After each refused attempt: nothing of revision 24 comes in, and the
/// wire still states 22 in all three places.
async fn assert_still_22(wire: &mut Wire, before: &[Vec<PropertyValue>; 3]) {
    {
        let mut db = wire.server.database().write().await;
        assert_eq!(db.protocol_revision(), R22);
        assert_eq!(
            revision_error(db.add(Box::new(ColorObject::new(1, "CLR").unwrap()))),
            RevisionError::ObjectType {
                object_type: ObjectType::COLOR,
                claimed: R22,
                needs: Some(R24),
            }
        );
    }
    let after = claim_on_the_wire(wire).await;
    assert_states(&after, R22);
    assert_eq!(&after, before);
}

/// Route one: a Device built for 24 added over the running server's own.
#[tokio::test]
async fn a_device_of_another_claim_added_to_a_running_server_is_refused() {
    let mut wire = Wire::start().await;
    let before = claim_on_the_wire(&mut wire).await;
    assert_states(&before, R22);
    let refused = wire
        .server
        .database()
        .write()
        .await
        .add(Box::new(device(R24)));
    assert_eq!(
        revision_error(refused),
        RevisionError::Mismatch {
            device: 24,
            claimed: R22,
        }
    );
    assert_still_22(&mut wire, &before).await;
    wire.server.stop().await.unwrap();
}

/// Route two: the Device taken out, then the claim set.
#[tokio::test]
async fn the_claim_of_a_running_server_cannot_be_set_with_its_device_removed() {
    let mut wire = Wire::start().await;
    let before = claim_on_the_wire(&mut wire).await;
    let device_oid = wire.device;
    {
        let mut db = wire.server.database().write().await;
        // Whether or not the database lets its Device go, the claim stays.
        let removed = db.remove(&device_oid);
        for revision in [R24, ProtocolRevision::R23, R22] {
            assert_eq!(
                revision_error(db.set_protocol_revision(revision)),
                RevisionError::Serving { claimed: R22 },
                "{revision}"
            );
        }
        if let Ok(Some(removed)) = removed {
            db.add(removed).unwrap();
        }
    }
    assert_still_22(&mut wire, &before).await;
    wire.server.stop().await.unwrap();
}

/// Route three: an application's own Device type, which states nothing the
/// database can compare, and the claim set beside it.
#[tokio::test]
async fn the_claim_of_a_running_server_with_its_own_device_type_cannot_be_set() {
    let mut db = ObjectDatabase::new();
    db.add(Box::new(OwnDevice(device(R22)))).unwrap();
    let mut wire = Wire::start_with(identity(R22), db).await;
    let before = claim_on_the_wire(&mut wire).await;
    assert_states(&before, R22);
    assert_eq!(
        revision_error(
            wire.server
                .database()
                .write()
                .await
                .set_protocol_revision(R24)
        ),
        RevisionError::Serving { claimed: R22 }
    );
    assert_still_22(&mut wire, &before).await;
    wire.server.stop().await.unwrap();
}

/// The three properties have one source, the identity the server started
/// with, and not the Device object in the database. An application's own
/// Device type is opaque to the database, so one that wraps a Device built
/// for 24 can replace the running server's: the object would state 24 and
/// a 65-bit object-types string for itself, and the served Device still
/// states 22 in all three places.
#[tokio::test]
async fn the_three_properties_come_from_the_identity_not_the_device_object() {
    let mut wire = Wire::start().await;
    let before = claim_on_the_wire(&mut wire).await;
    let own = OwnDevice(device(R24));
    assert_eq!(
        own.read_property(PropertyIdentifier::PROTOCOL_REVISION, None)
            .unwrap(),
        PropertyValue::Unsigned(24)
    );
    wire.server
        .database()
        .write()
        .await
        .add(Box::new(own))
        .unwrap();
    assert_still_22(&mut wire, &before).await;
    wire.server.stop().await.unwrap();
}
