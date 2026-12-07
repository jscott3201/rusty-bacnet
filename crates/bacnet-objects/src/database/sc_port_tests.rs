//! The BACnet/SC ports a database holds (#2852): claim 24 refused for a
//! database holding one, the certificate Files a publication adds at claim
//! 24 only, their refusals, and the start check of a supplied database.
use super::*;
use crate::DeviceIdentity;
use crate::file::FileObject;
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
    let serving = db.serve_internal();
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
    // The configured VMAC is compared, not the one the link reports now.
    db.publish_sc_ports_internal(Some(std::sync::Arc::new(View(UUID))), &pems(), UUID)
        .unwrap();
    assert!(db.holds_sc_port());
    let empty = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    assert!(!empty.holds_sc_port());
    empty
        .check_sc_ports_internal(true, Some(&VMAC), [0; 16])
        .unwrap();
}
