//! The BACnet/SC ports a database holds (#2852): every claim taken with
//! one held, the certificate Files a publication adds at claim 24 only,
//! their refusals, and the start check of a supplied database.
use super::*;
use crate::DeviceIdentity;
use crate::file::FileObject;
use crate::host::HostedDatabase;
use crate::network_port::{NetworkPortObject, ScCertificateFiles, ScPortProfile};
use bacnet_types::MacAddr;
use bacnet_types::enums::{NetworkType, PropertyIdentifier as P, ScHubConnectorState};
use bacnet_types::primitives::PropertyValue;
use bacnet_types::sc_port::{ScPortSettings, ScPortStatus};
use core::net::Ipv4Addr;

const VMAC: [u8; 6] = [2; 6];
const UUID: [u8; 16] = [7; 16];
const DEFAULT_FILES: [u32; 4] = [4_194_299, 4_194_300, 4_194_301, 4_194_302];

const PEM: &[u8] = b"-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUSu8f\nVGhpcyBpcyBub3QgYSBjZXJ0\n-----END CERTIFICATE-----\n";

struct View([u8; 16]);
impl ScPortStatus for View {
    fn hub_connector_state(&self) -> ScHubConnectorState {
        ScHubConnectorState::CONNECTED_TO_PRIMARY
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        Some(VMAC)
    }
    fn settings(&self) -> Option<ScPortSettings> {
        let mut settings = ScPortSettings::default();
        settings.device_uuid = self.0;
        Some(settings)
    }
}

/// A link that drew another VMAC after a hub refused its own as taken.
struct Redrawn;
const REDRAWN: [u8; 6] = [0x0d; 6];
impl ScPortStatus for Redrawn {
    fn hub_connector_state(&self) -> ScHubConnectorState {
        ScHubConnectorState::CONNECTED_TO_PRIMARY
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        Some(REDRAWN)
    }
    fn settings(&self) -> Option<ScPortSettings> {
        let mut settings = ScPortSettings::default();
        settings.device_uuid = UUID;
        Some(settings)
    }
}

fn file_oid(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::FILE, instance).unwrap()
}

fn sc_port(instance: u32) -> Box<NetworkPortObject> {
    let name = format!("port-{instance}");
    Box::new(NetworkPortObject::new_sc(instance, name, 7, VMAC, 1476).unwrap())
}

/// A database claiming 23 with the SC port 2, then claiming 24.
fn at_24() -> ObjectDatabase {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    db.set_protocol_revision(ProtocolRevision::R24).unwrap();
    db
}

fn pems() -> ScCertificatePems {
    ScCertificatePems {
        operational: Some(PEM.to_vec()),
        ..ScCertificatePems::default()
    }
}

/// A database holding an SC port takes every claim, however the port
/// comes: raising the claim, adding the port at 24, or building a B/IP
/// device's database that declares one. Whether a device may start with it
/// is its server's start to say.
#[test]
fn a_database_holding_an_sc_port_takes_claim_24() {
    let secure_connect = PropertyValue::Enumerated(NetworkType::SECURE_CONNECT.to_raw());
    let network_type = |db: &ObjectDatabase| {
        let port = db.get(&ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap());
        port.unwrap().read_property(P::NETWORK_TYPE, None).unwrap()
    };
    assert_eq!(network_type(&at_24()), secure_connect);

    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R24);
    db.add(sc_port(2)).unwrap();
    assert_eq!(network_type(&db), secure_connect);

    let identity = DeviceIdentity::new(2852, 42)
        .unwrap()
        .with_protocol_revision(ProtocolRevision::R24)
        .with_device_uuid(UUID)
        .with_bip_port(1, 10, Ipv4Addr::LOCALHOST, 47808)
        .unwrap()
        .with_sc_port(2, 20, VMAC)
        .unwrap();
    assert_eq!(
        network_type(&identity.build_database().unwrap()),
        secure_connect
    );
}

/// Below 24 a publication adds no File, so one the application keeps at a
/// default instance stays as it is; it lends the view all the same.
#[test]
fn no_files_below_24_and_a_file_at_a_default_instance_stays() {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    db.add(Box::new(
        FileObject::new(DEFAULT_FILES[0], "mine", "text/plain").unwrap(),
    ))
    .unwrap();
    db.publish_sc_ports_internal(Some(std::sync::Arc::new(View(UUID))), &pems(), UUID)
        .unwrap();
    assert_eq!(
        db.find_by_type(ObjectType::FILE),
        [file_oid(DEFAULT_FILES[0])]
    );
    assert_eq!(
        db.get(&file_oid(DEFAULT_FILES[0])).unwrap().object_name(),
        "mine"
    );
}

/// At 24 a publication adds the four Files, holding the link's public PEM
/// and refusing every change; a second publication replaces them.
#[test]
fn at_24_the_files_hold_the_pem_and_refuse_writes() {
    let mut db = at_24();
    db.publish_sc_ports_internal(None, &pems(), [0; 16])
        .unwrap();
    db.publish_sc_ports_internal(None, &pems(), [0; 16])
        .unwrap();
    let files = db.find_by_type(ObjectType::FILE);
    assert_eq!(files, DEFAULT_FILES.map(file_oid));
    let names: Vec<_> = files
        .iter()
        .map(|oid| db.get(oid).unwrap().object_name().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "port-2-operational-certificate",
            "port-2-issuer-certificate-1",
            "port-2-issuer-certificate-2",
            "port-2-certificate-signing-request"
        ]
    );
    let operational = file_oid(DEFAULT_FILES[0]);
    let object = db.get(&operational).unwrap();
    let stored = object.file_storage().unwrap().read_stream(0, 4096).unwrap();
    assert_eq!(stored.data, PEM);
    assert_eq!(
        object.read_property(P::READ_ONLY, None).unwrap(),
        PropertyValue::Boolean(true)
    );
    let object = db.get_mut(&operational).unwrap();
    for (property, value) in [
        (P::FILE_SIZE, PropertyValue::Unsigned(0)),
        (P::ARCHIVE, PropertyValue::Boolean(true)),
        (P::DESCRIPTION, PropertyValue::CharacterString("x".into())),
    ] {
        let error = object
            .write_property(property, None, value, None)
            .unwrap_err();
        assert!(error.to_string().contains("write-access-denied"), "{error}");
    }
    assert!(object.file_storage_mut().is_none());
    assert!(object.file_configuration_mut().is_none());
    // The issuers and the request are empty here.
    let issuer = db.get(&file_oid(DEFAULT_FILES[1])).unwrap();
    assert_eq!(
        issuer.read_property(P::FILE_SIZE, None).unwrap(),
        PropertyValue::Unsigned(0)
    );
}

/// A File holds one public PEM block of its kind, no more than 64 KiB:
/// a key, a second block, the wrong label or stray text is refused.
#[test]
fn a_file_holds_one_public_pem_block() {
    let key =
        b"-----BEGIN PRIVATE KEY-----\nMIIBszCCAVmgAwIBAgIU\n-----END PRIVATE KEY-----\n".to_vec();
    let two = [PEM, PEM].concat();
    let text = [b"note\n".as_slice(), PEM].concat();
    let huge = [
        b"-----BEGIN CERTIFICATE-----\n".as_slice(),
        &b"QUFB\n".repeat(14_000),
        b"-----END CERTIFICATE-----\n",
    ]
    .concat();
    for bad in [key, two, text, huge] {
        let mut db = at_24();
        let pems = ScCertificatePems {
            operational: Some(bad),
            ..ScCertificatePems::default()
        };
        assert!(db.publish_sc_ports_internal(None, &pems, [0; 16]).is_err());
        assert!(db.find_by_type(ObjectType::FILE).is_empty());
    }
    // The request's label is its own.
    let mut db = at_24();
    let pems = ScCertificatePems {
        signing_request: Some(PEM.to_vec()),
        ..ScCertificatePems::default()
    };
    assert!(db.publish_sc_ports_internal(None, &pems, [0; 16]).is_err());
}

/// An instance another object holds, or one two ports name, is refused,
/// and the refusal changes nothing.
#[test]
fn a_taken_instance_is_refused() {
    let mut db = at_24();
    db.add(Box::new(
        FileObject::new(DEFAULT_FILES[2], "mine", "text/plain").unwrap(),
    ))
    .unwrap();
    let error = db
        .publish_sc_ports_internal(None, &pems(), [0; 16])
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Network Port 2 names File 4194301 for a certificate"),
        "{error}"
    );
    assert_eq!(
        db.find_by_type(ObjectType::FILE),
        [file_oid(DEFAULT_FILES[2])]
    );

    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    db.add(sc_port(3)).unwrap();
    db.set_protocol_revision(ProtocolRevision::R24).unwrap();
    let error = db
        .publish_sc_ports_internal(None, &pems(), [0; 16])
        .unwrap_err();
    assert!(error.to_string().contains("names too"), "{error}");
    // Distinct instances are taken.
    let profile = ScPortProfile::default().with_certificate_files(ScCertificateFiles {
        operational: 10,
        issuers: [11, 12],
        signing_request: 13,
    });
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    db.add(Box::new(
        NetworkPortObject::new_sc_with_profile(3, "port-3", 7, VMAC, 1476, profile).unwrap(),
    ))
    .unwrap();
    db.set_protocol_revision(ProtocolRevision::R24).unwrap();
    db.publish_sc_ports_internal(None, &pems(), [0; 16])
        .unwrap();
    assert_eq!(db.find_by_type(ObjectType::FILE).len(), 8);
}

/// While served, a certificate File can't be removed or replaced; a
/// publication still replaces its own.
#[test]
fn a_served_database_keeps_its_certificate_files() {
    let mut db = at_24();
    db.publish_sc_ports_internal(None, &pems(), [0; 16])
        .unwrap();
    let serving = db.serve();
    let oid = file_oid(DEFAULT_FILES[0]);
    let Err(error) = db.remove(&oid) else {
        panic!("a served certificate File was removed");
    };
    assert!(
        error.to_string().contains("object-deletion-not-permitted"),
        "{error}"
    );
    let other = FileObject::new(DEFAULT_FILES[0], "other", "text/plain").unwrap();
    assert!(db.add(Box::new(other)).is_err());
    db.publish_sc_ports_internal(None, &pems(), [0; 16])
        .unwrap();
    drop(serving);
    assert!(db.remove(&oid).unwrap().is_some());
}

/// A link that connects with another device UUID than the identity's is
/// refused; an unset one on either side is not compared.
/// A port added to a served database would be no start's: at 24 it is
/// refused, replacing one included, and the database is unchanged. Below
/// 24, where a port has no Files and takes no change, and for a port of
/// another kind, nothing is refused; nor is it once the server stops.
#[test]
fn at_24_a_served_database_takes_no_new_sc_port() {
    let mut db = at_24();
    db.add(sc_port(3)).unwrap();
    let serving = db.serve();
    let before = db.len();
    for instance in [4, 3] {
        let port = sc_port(instance);
        assert!(matches!(
            db.check_addable(port.as_ref()),
            Err(Error::State(Lifecycle::AlreadyStarted, _))
        ));
        let refused = db.add(port).unwrap_err().to_string();
        assert!(
            refused.contains("before the server that serves it starts"),
            "{refused}"
        );
    }
    assert_eq!(db.len(), before);
    let bip = NetworkPortObject::new_bip(5, "BIP", Default::default()).unwrap();
    db.add(Box::new(bip)).unwrap();
    drop(serving);
    db.add(sc_port(4)).unwrap();

    let mut below = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    let _serving = below.serve();
    below.add(sc_port(3)).unwrap();
}

#[test]
fn the_link_s_device_uuid_is_the_identity_s() {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    let view = |uuid| Some(std::sync::Arc::new(View(uuid)) as std::sync::Arc<dyn ScPortStatus>);
    let error = db
        .publish_sc_ports_internal(view([9; 16]), &pems(), UUID)
        .unwrap_err();
    assert!(error.to_string().contains("Device_UUID"), "{error}");
    db.publish_sc_ports_internal(view(UUID), &pems(), UUID)
        .unwrap();
    db.publish_sc_ports_internal(view([9; 16]), &pems(), [0; 16])
        .unwrap();
}

/// The start check of a supplied database: a VIRTUAL port with a
/// six-octet MAC refused by name beside an SC link, an SC port with
/// another VMAC refused once the link's is known, and a Device_UUID needed
/// on any link once the database holds an SC port.
#[test]
fn a_supplied_database_is_checked_as_the_identity_is() {
    let virtual_port = || {
        Box::new(
            NetworkPortObject::new_non_bip(
                9,
                "old",
                NetworkType::VIRTUAL,
                7,
                MacAddr::from_slice(&VMAC),
                1476,
            )
            .unwrap(),
        )
    };
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(virtual_port()).unwrap();
    for vmac in [Some(&VMAC[..]), None] {
        let error = db.check_sc_ports_internal(true, vmac, UUID).unwrap_err();
        let text = error.to_string();
        assert!(
            text.contains("Network Port 9 is VIRTUAL with a 6-octet MAC"),
            "{error}"
        );
        // Only `std` builds the text that names the database.
        #[cfg(feature = "std")]
        assert!(text.starts_with("the database's "), "{error}");
    }
    // Off an SC link, a VIRTUAL port is a virtual network's.
    db.check_sc_ports_internal(false, None, [0; 16]).unwrap();

    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    db.check_sc_ports_internal(true, Some(&VMAC), UUID).unwrap();
    db.check_sc_ports_internal(true, None, UUID).unwrap();
    let error = db
        .check_sc_ports_internal(true, Some(&[9; 6]), UUID)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Network Port 2 is a BACnet/SC port whose VMAC is not the link's"),
        "{error}"
    );
    for beside in [true, false] {
        let error = db
            .check_sc_ports_internal(beside, Some(&VMAC), [0; 16])
            .unwrap_err();
        assert!(error.to_string().contains("needs a Device_UUID"), "{error}");
    }
    // The configured VMAC is compared, not the one the link reports now: a
    // port lent a link that drew another VMAC still passes the next start's
    // check against the configured one, and reads the drawn one.
    db.publish_sc_ports_internal(Some(std::sync::Arc::new(Redrawn)), &pems(), UUID)
        .unwrap();
    db.check_sc_ports_internal(true, Some(&VMAC), UUID).unwrap();
    let port = db.get(&ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap());
    assert_eq!(
        port.unwrap().read_property(P::MAC_ADDRESS, None).unwrap(),
        PropertyValue::OctetString(REDRAWN.to_vec())
    );
    assert!(db.holds_sc_port());
    let empty = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    assert!(!empty.holds_sc_port());
    empty
        .check_sc_ports_internal(true, Some(&VMAC), [0; 16])
        .unwrap();
}

/// A second publication refused at its third File, whose instance or name
/// another object now holds, changes no File: File 1 keeps its PEM (#2852).
#[test]
fn a_third_file_s_taken_instance_or_name_refuses_before_any_change() {
    const RENEWED: &[u8] =
        b"-----BEGIN CERTIFICATE-----\nTm90IHRoZSBzYW1lIGJsb2Nr\n-----END CERTIFICATE-----\n";
    let renewed = ScCertificatePems {
        operational: Some(RENEWED.to_vec()),
        ..ScCertificatePems::default()
    };
    let third = file_oid(DEFAULT_FILES[2]);
    for by_name in [false, true] {
        let mut db = at_24();
        db.publish_sc_ports_internal(None, &pems(), [0; 16])
            .unwrap();
        // The third certificate File gives way to an application's own.
        assert!(db.remove(&third).unwrap().is_some());
        let mine = if by_name {
            FileObject::new(10, "port-2-issuer-certificate-2", "text/plain").unwrap()
        } else {
            FileObject::new(DEFAULT_FILES[2], "mine", "text/plain").unwrap()
        };
        db.add(Box::new(mine)).unwrap();
        let before = db.find_by_type(ObjectType::FILE);
        assert!(
            db.publish_sc_ports_internal(None, &renewed, [0; 16])
                .is_err(),
            "by name: {by_name}"
        );
        assert_eq!(db.find_by_type(ObjectType::FILE), before);
        let first = db.get(&file_oid(DEFAULT_FILES[0])).unwrap();
        let stored = first.file_storage().unwrap().read_stream(0, 4096).unwrap();
        assert_eq!(stored.data, PEM, "by name: {by_name}");
    }
}

/// At claim 24 the start check wants the bundled port: an application's own
/// type that reads as a BACnet/SC port is refused by name on any link, and
/// so is a database with no such port beside a BACnet/SC link. At 23
/// neither is (#2852).
#[test]
fn at_24_only_a_bundled_port_passes_the_start_check() {
    for (claimed, refused) in [
        (ProtocolRevision::R23, false),
        (ProtocolRevision::R24, true),
    ] {
        let check = |db: &ObjectDatabase, beside, words: &str| {
            let checked = db.check_sc_ports_internal(beside, None, UUID);
            assert_eq!(checked.is_err(), refused, "{claimed}: {checked:?}");
            if let Err(error) = checked {
                assert!(error.to_string().contains(words), "{error}");
            }
        };
        let mut db = ObjectDatabase::with_protocol_revision(claimed);
        check(&db, true, "needs the link's Network Port object");
        db.check_sc_ports_internal(false, None, UUID).unwrap();
        db.add(Box::new(OwnPort)).unwrap();
        for beside in [true, false] {
            check(&db, beside, "Network Port 3 reads as a BACnet/SC port");
        }
        let mut db = ObjectDatabase::with_protocol_revision(claimed);
        db.add(sc_port(2)).unwrap();
        db.check_sc_ports_internal(true, Some(&VMAC), UUID).unwrap();
    }
}

/// A bundled port in a wrapper that keeps what it wraps to itself is the
/// application's own type to the start: the server could not change it
/// (#2852).
#[test]
fn at_24_a_wrapped_port_the_server_cannot_reach_is_refused() {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R24);
    db.add(deaf_sc_port(2)).unwrap();
    assert!(db.sc_ports_at_start_internal().is_empty());
    let error = db.check_sc_ports_internal(false, None, UUID).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Network Port 2 reads as a BACnet/SC port"),
        "{error}"
    );
}

/// A Device beside an SC port the database holds, though its identity
/// declares none, has Device_UUID required (Table 12-13, footnote 21): the
/// port added after the Device or before it, and not once it is removed.
#[test]
fn a_held_sc_port_makes_the_device_uuid_required() {
    let identity = DeviceIdentity::new(2852, 42)
        .unwrap()
        .with_protocol_revision(ProtocolRevision::R23)
        .with_device_uuid(UUID)
        .with_bip_port(1, 10, Ipv4Addr::LOCALHOST, 47808)
        .unwrap();
    let device = identity.device_oid();
    let uuid_required = |db: &ObjectDatabase| {
        db.get(&device)
            .unwrap()
            .property_metadata()
            .iter()
            .find(|row| row.property_identifier == P::DEVICE_UUID)
            .is_some_and(|row| row.is_required())
    };
    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap();
    let mut db = identity.build_database().unwrap();
    assert!(!uuid_required(&db));
    db.add(sc_port(2)).unwrap();
    assert!(uuid_required(&db));
    db.remove(&port).unwrap();
    assert!(!uuid_required(&db));

    // The Device comes in after the port.
    let taken = db.remove(&device).unwrap().unwrap();
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    db.add(taken).unwrap();
    assert!(uuid_required(&db));
}

/// A Device's Device_UUID requirement, read through its metadata.
fn uuid_required(db: &ObjectDatabase, device: &ObjectIdentifier) -> bool {
    db.get(device)
        .unwrap()
        .property_metadata()
        .iter()
        .find(|row| row.property_identifier == P::DEVICE_UUID)
        .is_some_and(|row| row.is_required())
}

/// A B/IP device's identity at 23, with its port 1, and its database.
fn bip_device() -> (ObjectDatabase, ObjectIdentifier) {
    let identity = DeviceIdentity::new(2852, 42)
        .unwrap()
        .with_protocol_revision(ProtocolRevision::R23)
        .with_device_uuid(UUID)
        .with_bip_port(1, 10, Ipv4Addr::LOCALHOST, 47808)
        .unwrap();
    (identity.build_database().unwrap(), identity.device_oid())
}

/// The SC port `instance` in a wrapper that passes no claim on.
fn deaf_sc_port(instance: u32) -> Box<dyn BACnetObject> {
    let mut port: Box<dyn BACnetObject> = sc_port(instance);
    crate::database::test_wrapper::Plain::deaf(&mut port);
    port
}

/// The Device hears of an SC port an adaptation leaves in a slot, and of
/// one a refused adaptation takes out quietly (#2852).
#[test]
fn an_adaptation_tells_the_device_of_an_sc_port() {
    use crate::database::test_wrapper::{NewerRow, Plain};
    let (mut db, device) = bip_device();
    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 1).unwrap();
    assert!(!uuid_required(&db, &device));
    db.with_object_adapter(&port, |slot| {
        let mut sc: Box<dyn BACnetObject> = sc_port(1);
        Plain::wrap(&mut sc);
        *slot = sc;
    })
    .unwrap();
    assert!(uuid_required(&db, &device), "an accepted adaptation");
    // A row newer than 23 is refused, and the port is taken out.
    let refused = db.with_object_adapter(&port, NewerRow::wrap).unwrap_err();
    let (_, taken) = db.retire_refused(refused);
    assert!(taken.is_some());
    assert!(!uuid_required(&db, &device), "a refused adaptation");
}

/// A Device in a wrapper that passes its authority on is told as a bare
/// one is (#2852).
#[test]
fn a_wrapped_device_is_told_of_an_sc_port() {
    use crate::database::test_wrapper::Plain;
    let (mut db, device) = bip_device();
    db.with_object_adapter(&device, Plain::wrap).unwrap();
    db.add(sc_port(2)).unwrap();
    assert!(uuid_required(&db, &device));
    db.remove(&ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap())
        .unwrap();
    assert!(!uuid_required(&db, &device));
}

/// A Network Port of an application's own type that reads as a BACnet/SC
/// port.
struct OwnPort;

impl BACnetObject for OwnPort {
    fn object_identifier(&self) -> ObjectIdentifier {
        ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap()
    }

    fn object_name(&self) -> &str {
        "port-3"
    }

    fn read_property(&self, property: P, _: Option<u32>) -> Result<PropertyValue, Error> {
        match property {
            P::NETWORK_TYPE => Ok(PropertyValue::Enumerated(
                crate::network_port::SC_PROPRIETARY_NETWORK_TYPE.to_raw(),
            )),
            P::MAC_ADDRESS => Ok(PropertyValue::OctetString(VMAC.to_vec())),
            _ => Err(crate::common::unknown_property_error()),
        }
    }

    fn write_property(
        &mut self,
        _: P,
        _: Option<u32>,
        _: PropertyValue,
        _: Option<u8>,
    ) -> Result<(), Error> {
        Err(Error::protocol(
            bacnet_types::enums::ErrorClass::PROPERTY,
            bacnet_types::enums::ErrorCode::WRITE_ACCESS_DENIED,
        ))
    }

    fn property_metadata(
        &self,
    ) -> alloc::borrow::Cow<'_, [crate::property_metadata::PropertyMetadata]> {
        crate::test_rows::read_only(&[])
    }
}

#[path = "sc_port_clock_tests.rs"]
mod clock;
