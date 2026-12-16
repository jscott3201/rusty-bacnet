//! The BACnet/SC ports a database holds (#2852): claim 24 refused for a
//! database holding one, the certificate Files a publication adds at claim
//! 24 only, their refusals, and the start check of a supplied database.
use super::*;
use crate::DeviceIdentity;
use crate::file::FileObject;
use crate::host::HostedDatabase;
use crate::network_port::{NetworkPortObject, ScCertificateFiles, ScPortProfile};
use bacnet_types::MacAddr;
use bacnet_types::enums::{NetworkType, PropertyIdentifier as P, ScHubConnectorState};
use bacnet_types::primitives::PropertyValue;
use bacnet_types::protocol_revision::RevisionError;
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

/// A database claiming 23 with the SC port 2, then claiming 24 past the
/// port's refusal.
fn at_24() -> ObjectDatabase {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    db.claim_past_sc_refusal_for_tests(ProtocolRevision::R24);
    db
}

fn pems() -> ScCertificatePems {
    ScCertificatePems {
        operational: Some(PEM.to_vec()),
        ..ScCertificatePems::default()
    }
}

fn is_secure_connect_refusal(error: &Error) -> bool {
    matches!(
        error,
        Error::Revision(RevisionError::SecureConnectPort { .. })
    )
}

/// Claim 24 is refused for a database holding an SC port, however it
/// comes: raising the claim, adding the port at 24, or building a B/IP
/// device's database that declares one. The refusal leaves the claim.
#[test]
fn claim_24_is_refused_for_a_database_holding_an_sc_port() {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    let error = db.set_protocol_revision(ProtocolRevision::R24).unwrap_err();
    assert!(is_secure_connect_refusal(&error), "{error:?}");
    assert_eq!(db.protocol_revision(), ProtocolRevision::R23);
    let port = db.get(&ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap());
    assert_eq!(
        port.unwrap().read_property(P::NETWORK_TYPE, None).unwrap(),
        PropertyValue::Enumerated(64)
    );

    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R24);
    let error = db.add(sc_port(2)).unwrap_err();
    assert!(is_secure_connect_refusal(&error), "{error:?}");

    // A B/IP device that declares an SC port: the link check can't see it.
    for (claimed, refused) in [
        (ProtocolRevision::R23, false),
        (ProtocolRevision::R24, true),
    ] {
        let identity = DeviceIdentity::new(2852, 42)
            .unwrap()
            .with_protocol_revision(claimed)
            .with_device_uuid(UUID)
            .with_bip_port(1, 10, Ipv4Addr::LOCALHOST, 47808)
            .unwrap()
            .with_sc_port(2, 20, VMAC)
            .unwrap();
        match identity.build_database() {
            Ok(_) => assert!(!refused, "{claimed}"),
            Err(error) => assert!(refused && is_secure_connect_refusal(&error), "{error:?}"),
        }
    }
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
    db.claim_past_sc_refusal_for_tests(ProtocolRevision::R24);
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
    db.claim_past_sc_refusal_for_tests(ProtocolRevision::R24);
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

/// The database refuses 24 for an SC port whose own check doesn't, as a
/// wrapper that passes no claim on: when the claim is raised, and when the
/// port comes into a database claiming 24 (#2852).
#[test]
fn the_database_refuses_24_for_a_port_that_does_not_itself() {
    use crate::database::test_wrapper::Plain;
    let deaf = || {
        let mut port: Box<dyn BACnetObject> = sc_port(2);
        Plain::deaf(&mut port);
        port
    };
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(deaf()).unwrap();
    let schedule = add_schedule(&mut db);
    let error = db.set_protocol_revision(ProtocolRevision::R24).unwrap_err();
    assert!(is_secure_connect_refusal(&error), "{error:?}");
    assert_eq!(db.protocol_revision(), ProtocolRevision::R23);
    assert!(
        !lists_a_24_row(&db, &schedule),
        "the Schedule is at 23 again"
    );

    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R24);
    let error = db.add(deaf()).unwrap_err();
    assert!(is_secure_connect_refusal(&error), "{error:?}");
    assert!(db.find_by_type(ObjectType::NETWORK_PORT).is_empty());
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

/// The adapter hook refuses a slot left holding an SC port at 24, even
/// one whose wrapper passes no claim on, and takes it out (#2852).
#[test]
fn the_adapter_hook_refuses_an_sc_port_at_24() {
    use crate::network_port::BipPortConfig;
    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 1).unwrap();
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R24);
    let bip = BipPortConfig {
        ip_address: [127, 0, 0, 1],
        udp_port: 47808,
        ..Default::default()
    };
    db.add(Box::new(
        NetworkPortObject::new_bip(1, "port-1", bip).unwrap(),
    ))
    .unwrap();
    let refused = db
        .with_object_adapter(&port, |slot| *slot = deaf_sc_port(1))
        .unwrap_err();
    assert!(is_secure_connect_refusal(&refused.error), "{refused:?}");
    let (_, taken) = db.retire_refused(refused);
    assert!(taken.is_some());
    assert!(db.get(&port).is_none());
    // The public check a callback runs first says the same.
    let error =
        crate::database::check_claim(ProtocolRevision::R24, deaf_sc_port(1).as_ref()).unwrap_err();
    assert!(is_secure_connect_refusal(&error), "{error:?}");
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

/// A Schedule at the database's claim: it lists
/// Write_Every_Scheduled_Action at 24 only.
fn add_schedule(db: &mut ObjectDatabase) -> ObjectIdentifier {
    let schedule = crate::schedule::ScheduleObject::new(1, "SCH-1", PropertyValue::Null).unwrap();
    let oid = schedule.object_identifier();
    db.add(Box::new(schedule)).unwrap();
    oid
}

/// Whether the Schedule lists the row it has at 24 only.
fn lists_a_24_row(db: &ObjectDatabase, schedule: &ObjectIdentifier) -> bool {
    db.get(schedule)
        .unwrap()
        .property_metadata()
        .iter()
        .any(|row| row.property_identifier == P::WRITE_EVERY_SCHEDULED_ACTION)
}

/// A Network Port of an application's own type whose every read panics.
struct PanickingPort;

impl BACnetObject for PanickingPort {
    fn object_identifier(&self) -> ObjectIdentifier {
        ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap()
    }

    fn object_name(&self) -> &str {
        "port-3"
    }

    fn read_property(&self, _: P, _: Option<u32>) -> Result<PropertyValue, Error> {
        panic!("an application's port panics on a read")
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

/// The ports are judged before any object is told the claim, so a port's
/// read that panics leaves every object at the claim it held (#2852).
#[test]
fn a_port_that_panics_on_a_read_leaves_no_object_told_24() {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(Box::new(PanickingPort)).unwrap();
    let schedule = add_schedule(&mut db);
    let raised = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        db.set_protocol_revision(ProtocolRevision::R24)
    }));
    assert!(raised.is_err(), "the port's read panicked");
    assert_eq!(db.protocol_revision(), ProtocolRevision::R23);
    assert!(!lists_a_24_row(&db, &schedule), "the Schedule was told 24");
}

#[path = "sc_port_clock_tests.rs"]
mod clock;
