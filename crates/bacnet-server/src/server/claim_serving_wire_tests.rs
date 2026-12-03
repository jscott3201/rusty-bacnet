//! A database is frozen at its claim exactly while a server serves it
//! (#2846): not after a start that was refused, and not after the stop or
//! the drop of the server that served it. And what the adapter hook leaves
//! in a slot of a running server never reaches the wire when it is newer
//! than the claim.

use super::*;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::lighting::LightingOutputObject;
use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};
use std::net::Ipv4Addr;

const R22: ProtocolRevision = ProtocolRevision::R22;
const R23: ProtocolRevision = ProtocolRevision::R23;
const R24: ProtocolRevision = ProtocolRevision::R24;

fn identity() -> DeviceIdentity {
    DeviceIdentity::new(2669, 0).unwrap()
}

/// A database for [`identity`] with no Device object of its own: the
/// identity alone states the claim, so nothing held ties the database to 22.
fn database() -> ObjectDatabase {
    let mut db = ObjectDatabase::new();
    db.add(Box::new(
        AnalogInputObject::new(1, "AI-1", EngineeringUnits::NO_UNITS).unwrap(),
    ))
    .unwrap();
    db
}

fn serving(result: Result<(), Error>) -> bool {
    matches!(
        result,
        Err(Error::Revision(RevisionError::Serving { claimed: R22 }))
    )
}

/// A B/IP server started on a UDP port something else holds is refused,
/// and the database it hands back takes a new claim: nothing serves it.
#[tokio::test]
async fn a_start_refused_on_a_busy_port_hands_back_a_database_free_to_change_its_claim() {
    let holder = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = holder.local_addr().unwrap().port();
    let refused = BACnetServer::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(port)
        .device(identity())
        .database(database())
        .build()
        .await;
    let Err(refused) = refused else {
        panic!("a busy port starts no server");
    };
    let (error, db) = refused.into_parts();
    assert!(matches!(error, Error::Transport(_)), "{error}");
    let mut db = db.expect("the refused start hands the database back");
    assert!(!db.is_served());
    for revision in [R23, R24, R22] {
        db.set_protocol_revision(revision).unwrap();
        assert_eq!(db.protocol_revision(), revision);
    }
    drop(holder);
    // The same database then starts a server, which freezes it.
    let mut server = BACnetServer::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .device(identity())
        .database(db)
        .build()
        .await
        .unwrap();
    assert!(server.database().read().await.is_served());
    assert!(serving(
        server.database().write().await.set_protocol_revision(R24)
    ));
    server.stop().await.unwrap();
}

/// A link that fails as it starts, after the server bound the database to
/// its Device, leaves the database free as well.
#[tokio::test]
async fn a_start_refused_by_its_link_leaves_the_database_free_to_change_its_claim() {
    let failing = TestTransport::builder()
        .start_gate(|| async { Err(Error::Transport(std::io::ErrorKind::AddrInUse.into())) })
        .build();
    let config = ServerConfig {
        device: identity(),
        ..Default::default()
    };
    let Err(refused) = BACnetServer::start(config, database(), failing).await else {
        panic!("the link refuses the start");
    };
    let (_, db) = refused.into_parts();
    let mut db = db.unwrap();
    assert!(!db.is_served());
    db.set_protocol_revision(R23).unwrap();
}

/// From the start to the stop the claim is fixed; after the stop the same
/// database, still held by the application, takes a new one.
#[tokio::test]
async fn the_claim_can_change_again_once_the_server_has_stopped() {
    let mut wire = Wire::start_with(identity(), database()).await;
    let db = Arc::clone(wire.server.database());
    assert!(db.read().await.is_served());
    assert!(serving(db.write().await.set_protocol_revision(R24)));
    wire.server.stop().await.unwrap();
    assert!(!db.read().await.is_served());
    db.write().await.set_protocol_revision(R24).unwrap();
    assert_eq!(db.read().await.protocol_revision(), R24);
}

/// A server dropped without a stop lets go as well.
#[tokio::test]
async fn the_claim_can_change_again_once_the_server_is_dropped() {
    let wire = Wire::start_with(identity(), database()).await;
    let db = Arc::clone(wire.server.database());
    assert!(serving(db.write().await.set_protocol_revision(R23)));
    drop(wire);
    assert!(!db.read().await.is_served());
    db.write().await.set_protocol_revision(R23).unwrap();
}

/// On a running server claiming 22, a callback that swaps a trimmed
/// Lighting Output into a slot is refused, and no ReadProperty finds the
/// trim afterwards: the object is out of the device, Object_List included,
/// and back with the caller.
#[tokio::test]
async fn an_adapter_refused_on_a_running_server_serves_nothing_newer_than_the_claim() {
    let output = oid(ObjectType::LIGHTING_OUTPUT, 1);
    let mut db = build_database_with_extra(
        &identity(),
        vec![Box::new(LightingOutputObject::new(1, "LO-1").unwrap())],
    )
    .unwrap();
    assert_eq!(db.protocol_revision(), R22);
    let device = identity().device_oid();
    db.get_mut(&output).unwrap();
    let mut wire = Wire::start_with(identity(), db).await;

    // Before: the plain output is served, without the row.
    wire.device = output;
    wire.read(PropertyIdentifier::OBJECT_NAME, None)
        .await
        .unwrap();
    let unknown_property = Err((ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY));
    assert_eq!(
        wire.read(PropertyIdentifier::HIGH_END_TRIM, None).await,
        unknown_property
    );

    let refused = wire
        .server
        .database()
        .write()
        .await
        .with_object_adapter(&output, |slot| {
            let mut trimmed = LightingOutputObject::new(1, "LO-1").unwrap();
            trimmed.set_high_end_trim(Some(90.0)).unwrap();
            *slot = Box::new(trimmed);
        })
        .unwrap_err();
    assert!(matches!(
        refused.error,
        Error::Revision(RevisionError::Property {
            property: PropertyIdentifier::HIGH_END_TRIM,
            claimed: R22,
            needs: Some(R24),
            ..
        })
    ));
    let held = refused.object.expect("the refused object comes back");
    assert_eq!(held.object_identifier(), output);

    // After: nothing on the wire has the trim, by any route.
    let unknown_object = Err((ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT));
    for property in [
        PropertyIdentifier::HIGH_END_TRIM,
        PropertyIdentifier::OBJECT_NAME,
        PropertyIdentifier::PROPERTY_LIST,
    ] {
        assert_eq!(
            wire.read(property, None).await,
            unknown_object,
            "{property}"
        );
    }
    wire.device = device;
    let listed = wire
        .read(PropertyIdentifier::OBJECT_LIST, None)
        .await
        .unwrap();
    assert!(!listed.contains(&PropertyValue::ObjectIdentifier(output)));
    assert_eq!(
        wire.read(PropertyIdentifier::PROTOCOL_REVISION, None)
            .await
            .unwrap(),
        [PropertyValue::Unsigned(22)]
    );
    wire.server.stop().await.unwrap();
}
