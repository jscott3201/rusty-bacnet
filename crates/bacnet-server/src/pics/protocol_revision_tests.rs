//! The PICS takes Protocol_Version and Protocol_Revision from the Device it
//! describes, so the two can't disagree (#2125), and the revision is the
//! one claim the identity, the database and the Device share (#2846).

use std::borrow::Cow;

use bacnet_objects::DeviceIdentity;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_objects::traits::BACnetObject;
use bacnet_types::PROTOCOL_VERSION;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};

use super::{PicsConfig, PicsGenerator, generate_pics};
use crate::server::test_transport::TestTransport;
use crate::server::{BACnetServer, ServerConfig};

const INSTANCE: u32 = 2125;
/// The claim a device makes unless told otherwise.
const PROTOCOL_REVISION: u16 = ProtocolRevision::DEFAULT.get();

fn identity() -> DeviceIdentity {
    DeviceIdentity::new(INSTANCE, 0).expect("valid Device identity")
}

fn device() -> DeviceObject {
    DeviceObject::new(DeviceConfig {
        identity: identity(),
        ..DeviceConfig::default()
    })
    .unwrap()
}

/// A library user's Device that reports its own protocol version and
/// revision and otherwise behaves as the bundled one.
struct RevisedDevice {
    inner: DeviceObject,
    version: u64,
    revision: u64,
}

impl RevisedDevice {
    /// The bundled Device at `instance`, reporting `version` and `revision`.
    fn boxed(instance: u32, version: u64, revision: u64) -> Box<Self> {
        let identity = DeviceIdentity::new(instance, 0).expect("valid Device identity");
        let inner = DeviceObject::new(DeviceConfig {
            identity: identity.with_name(format!("Device {instance}")),
            ..DeviceConfig::default()
        })
        .unwrap();
        Box::new(Self {
            inner,
            version,
            revision,
        })
    }
}

impl BACnetObject for RevisedDevice {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.inner.object_identifier()
    }
    fn object_name(&self) -> &str {
        self.inner.object_name()
    }
    fn read_property(
        &self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        match property {
            PropertyIdentifier::PROTOCOL_VERSION => {
                return Ok(PropertyValue::Unsigned(self.version));
            }
            PropertyIdentifier::PROTOCOL_REVISION => {
                return Ok(PropertyValue::Unsigned(self.revision));
            }
            _ => {}
        }
        self.inner.read_property(property, array_index)
    }
    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: PropertyValue,
        priority: Option<u8>,
    ) -> Result<(), Error> {
        self.inner
            .write_property(property, array_index, value, priority)
    }
    fn property_metadata(&self) -> Cow<'_, [bacnet_objects::property_metadata::PropertyMetadata]> {
        self.inner.property_metadata()
    }
}

fn database(device: Box<dyn BACnetObject>) -> ObjectDatabase {
    let mut db = ObjectDatabase::new();
    db.add(device).unwrap();
    db
}

fn unsigned(device: &dyn BACnetObject, property: PropertyIdentifier) -> u16 {
    match device.read_property(property, None).unwrap() {
        PropertyValue::Unsigned(raw) => u16::try_from(raw).unwrap(),
        other => panic!("{property} is {other:?}"),
    }
}

/// The bundled Device and the PICS both report the stack's constants.
#[test]
fn the_device_and_the_pics_share_the_protocol_constants() {
    let device = device();
    assert_eq!(
        unsigned(&device, PropertyIdentifier::PROTOCOL_VERSION),
        PROTOCOL_VERSION
    );
    assert_eq!(
        unsigned(&device, PropertyIdentifier::PROTOCOL_REVISION),
        PROTOCOL_REVISION
    );
    let pics = generate_pics(
        &database(Box::new(device)),
        &ServerConfig::default(),
        &PicsConfig::default(),
    );
    assert_eq!(pics.vendor_info.protocol_version, PROTOCOL_VERSION);
    assert_eq!(pics.vendor_info.protocol_revision, PROTOCOL_REVISION);
    // The text and Markdown print the Device's values.
    let row = format!("| Protocol Revision | {PROTOCOL_REVISION} |");
    assert!(pics.generate_markdown().contains(&row));
}

/// A Device type of the application's own that reports another version and
/// revision is what the standalone PICS states: the database takes no claim
/// from it (#2846), and only a server's start holds it to the identity's.
#[test]
fn the_standalone_pics_follows_the_device() {
    let db = database(RevisedDevice::boxed(INSTANCE, 2, 30));
    assert_eq!(db.protocol_revision(), ProtocolRevision::R22);
    let pics = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default());
    assert_eq!(pics.vendor_info.protocol_version, 2);
    assert_eq!(pics.vendor_info.protocol_revision, 30);
    assert!(
        pics.generate_markdown()
            .contains("| Protocol Revision | 30 |")
    );
}

/// With two Devices, the server's PICS follows the one at its identity, as
/// wildcard reads and announcements do, even when another has a lower
/// instance; the standalone PICS follows the lowest. Without the identity
/// Device the server's PICS falls back to the lowest too.
#[test]
fn the_server_pics_follows_the_identity_device() {
    let mut db = database(RevisedDevice::boxed(INSTANCE, 1, 22));
    db.add(RevisedDevice::boxed(100, 2, 22)).unwrap();
    let config = ServerConfig {
        device: identity(),
        ..ServerConfig::default()
    };
    let pics_config = PicsConfig::default();
    let version = |pics: super::Pics| pics.vendor_info.protocol_version;
    let server = PicsGenerator::new(&db, &config, &pics_config)
        .for_server(crate::device_view::DeviceExecution::FullServer { time_sync: true });
    assert_eq!(version(server.generate()), 1);
    assert_eq!(version(generate_pics(&db, &config, &pics_config)), 2);
    let elsewhere = ServerConfig {
        device: DeviceIdentity::new(7, 0).unwrap(),
        ..ServerConfig::default()
    };
    let server = PicsGenerator::new(&db, &elsewhere, &pics_config)
        .for_server(crate::device_view::DeviceExecution::FullServer { time_sync: true });
    assert_eq!(version(server.generate()), 2);
}

/// Without a Device, the version constant and the database's claim stand
/// in; so does the constant for a version no `u16` holds.
#[test]
fn the_constant_and_the_claim_stand_in_without_a_usable_device_value() {
    for &claimed in ProtocolRevision::LADDER {
        let empty = generate_pics(
            &ObjectDatabase::with_protocol_revision(claimed),
            &ServerConfig::default(),
            &PicsConfig::default(),
        );
        assert_eq!(empty.vendor_info.protocol_version, PROTOCOL_VERSION);
        assert_eq!(empty.vendor_info.protocol_revision, claimed.get());
    }
    let db = database(RevisedDevice::boxed(INSTANCE, u64::from(u16::MAX) + 1, 22));
    let wide = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default());
    assert_eq!(wide.vendor_info.protocol_version, PROTOCOL_VERSION);
}

/// At each step of the ladder the identity's one setting is what the
/// Device object, the served Device and the server's PICS all state
/// (#2846), and the object types the PICS lists follow it.
#[tokio::test]
async fn the_server_pics_and_the_served_device_state_the_identitys_claim() {
    for &claimed in ProtocolRevision::LADDER {
        let identity = identity().with_protocol_revision(claimed);
        let server = BACnetServer::generic_builder()
            .device(identity.clone())
            .transport(TestTransport::new())
            .build()
            .await
            .unwrap();
        let oid = identity.device_oid();
        let served = server
            .read_local(&oid, PropertyIdentifier::PROTOCOL_REVISION, None)
            .await
            .unwrap();
        assert_eq!(served, PropertyValue::Unsigned(u64::from(claimed.get())));
        // Both bit strings are served at the claimed revision's length.
        for (property, bits) in [
            (
                PropertyIdentifier::PROTOCOL_SERVICES_SUPPORTED,
                claimed.services_supported_bits(),
            ),
            (
                PropertyIdentifier::PROTOCOL_OBJECT_TYPES_SUPPORTED,
                claimed.object_types_supported_bits(),
            ),
        ] {
            let PropertyValue::BitString { unused_bits, data } =
                server.read_local(&oid, property, None).await.unwrap()
            else {
                panic!("{property} is not a bit string");
            };
            assert_eq!(
                data.len() * 8 - usize::from(unused_bits),
                bits,
                "{property}"
            );
        }
        let stored = server.database().read().await;
        assert_eq!(stored.protocol_revision(), claimed);
        assert_eq!(
            unsigned(
                stored.get(&oid).unwrap(),
                PropertyIdentifier::PROTOCOL_REVISION
            ),
            claimed.get()
        );
        drop(stored);
        // A Color object gets in at 24 only, and the PICS lists what got in.
        let color = bacnet_objects::color::ColorObject::new(1, "CLR-1").unwrap();
        let added = server.database().write().await.add(Box::new(color));
        assert_eq!(added.is_ok(), claimed >= ProtocolRevision::R24, "{claimed}");
        let pics = server.generate_pics(&PicsConfig::default()).await.unwrap();
        assert_eq!(pics.vendor_info.protocol_revision, claimed.get());
        let lists_color = pics
            .supported_object_types
            .iter()
            .any(|row| row.object_type == bacnet_types::enums::ObjectType::COLOR);
        assert_eq!(lists_color, claimed >= ProtocolRevision::R24, "{claimed}");
    }
}

/// A PICS configuration that declares BACnet/SC is refused beside a claim
/// of 24, with the refusal a start on that link gives; other links take
/// any claim (#2852).
#[test]
fn a_pics_configuration_is_checked_against_the_claim() {
    use crate::pics::DataLinkSupport;
    let secure = PicsConfig {
        data_link_layers: vec![DataLinkSupport::BipV4, DataLinkSupport::BacnetSc],
        ..PicsConfig::default()
    };
    secure.check_claim(ProtocolRevision::R22).unwrap();
    secure.check_claim(ProtocolRevision::R23).unwrap();
    assert_eq!(
        secure.check_claim(ProtocolRevision::R24),
        Err(RevisionError::SecureConnectPort {
            claimed: ProtocolRevision::R24,
            highest: ProtocolRevision::HIGHEST_WITH_SECURE_CONNECT,
        })
    );
    PicsConfig::default()
        .check_claim(ProtocolRevision::HIGHEST)
        .unwrap();
}

/// A database or a Device of another claim than the identity's refuses the
/// start, naming both revisions (#2846).
#[tokio::test]
async fn a_start_refuses_a_database_or_device_of_another_claim() {
    let start = |identity: DeviceIdentity, db: ObjectDatabase| async move {
        BACnetServer::generic_builder()
            .device(identity)
            .transport(TestTransport::new())
            .database(db)
            .build()
            .await
            .map(|_| ())
            .map_err(Error::from)
    };
    let r24 = ProtocolRevision::R24;
    // The database claims 22, as its Device does, and the identity 24.
    let refused = start(
        identity().with_protocol_revision(r24),
        database(Box::new(device())),
    )
    .await;
    assert!(
        matches!(
            refused,
            Err(Error::Revision(RevisionError::Database { database, claimed }))
                if database == ProtocolRevision::R22 && claimed == r24
        ),
        "{refused:?}"
    );
    // An application's own Device stating another revision than the
    // identity's, in a database of the identity's claim.
    for stated in [14, 23, 30] {
        let refused = start(
            identity(),
            database(RevisedDevice::boxed(INSTANCE, 1, stated)),
        )
        .await;
        assert!(
            matches!(
                refused,
                Err(Error::Revision(RevisionError::Mismatch { device, claimed }))
                    if device == stated && claimed == ProtocolRevision::R22
            ),
            "{stated}: {refused:?}"
        );
    }
    // Both claim 24, and the database holds no Device to disagree.
    start(
        identity().with_protocol_revision(r24),
        ObjectDatabase::with_protocol_revision(r24),
    )
    .await
    .unwrap();
}

/// A device on a BACnet/SC link can't claim revision 24 yet (#2852): the
/// start refuses it, naming the highest claim such a device can make, and
/// hands the database back. Any other link takes every step.
#[tokio::test]
async fn a_start_refuses_a_claim_of_24_on_a_secure_connect_link() {
    use bacnet_types::data_link::DataLink;
    for link in [DataLink::Sc, DataLink::Bip, DataLink::Mstp] {
        for &claimed in ProtocolRevision::LADDER {
            let started = BACnetServer::generic_builder()
                .device(identity().with_protocol_revision(claimed))
                .transport(TestTransport::builder().data_link(link).build())
                .database(ObjectDatabase::with_protocol_revision(claimed))
                .build()
                .await;
            if link == DataLink::Sc && claimed > ProtocolRevision::R23 {
                let (error, db) = started.err().expect("refused").into_parts();
                assert!(
                    matches!(
                        error,
                        Error::Revision(RevisionError::SecureConnectPort { claimed: c, highest })
                            if c == claimed && highest == ProtocolRevision::R23
                    ),
                    "{error:?}"
                );
                assert!(db.is_some(), "the database comes back");
            } else {
                assert!(started.is_ok(), "{link} at {claimed}");
            }
        }
    }
}

/// The server's PICS states what its served Device reports, including a
/// version the library user's Device chose.
#[tokio::test]
async fn the_server_pics_matches_the_served_device() {
    for (version, revision) in [(1, u64::from(PROTOCOL_REVISION)), (2, 22)] {
        let server = BACnetServer::generic_builder()
            .device(identity())
            .transport(TestTransport::new())
            .database(database(RevisedDevice::boxed(INSTANCE, version, revision)))
            .build()
            .await
            .unwrap();
        let oid = identity().device_oid();
        let mut served = [0u16; 2];
        let properties = [
            PropertyIdentifier::PROTOCOL_VERSION,
            PropertyIdentifier::PROTOCOL_REVISION,
        ];
        for (value, property) in served.iter_mut().zip(properties) {
            let PropertyValue::Unsigned(raw) =
                server.read_local(&oid, property, None).await.unwrap()
            else {
                panic!("{property} is not unsigned");
            };
            *value = u16::try_from(raw).unwrap();
        }
        let pics = server.generate_pics(&PicsConfig::default()).await.unwrap();
        assert_eq!(
            served,
            [version, revision].map(|v| u16::try_from(v).unwrap())
        );
        assert_eq!(
            [
                pics.vendor_info.protocol_version,
                pics.vendor_info.protocol_revision
            ],
            served,
            "revision {revision}"
        );
    }
}
