//! Writes to a BACnet/SC port's certificate Files (#2852, design note
//! §6.5, §6.7 and §6.11): every generic way in is refused, a write needs
//! the owner's token for exactly that File, it carries one whole
//! certificate, what is written waits beside the copy in effect, and a
//! port that lends a hub refuses it whoever asks.
use super::*;
use crate::file::FileWriteStart as Start;
use crate::network_port::{
    NetworkPortObject, ScCertificateFiles, ScCertificateWrite as Write, ScHubFunction,
    ScPortChange, ScPortChangeKind as Kind, ScPortProfile,
};
use bacnet_types::constructed::BACnetSCHubFunctionConnection;
use bacnet_types::enums::{
    NetworkPortCommand as Command, PropertyIdentifier as P, ScHubConnectorState,
};
use bacnet_types::primitives::PropertyValue;
use bacnet_types::sc_port::{
    MAX_CERTIFICATE_PEM_OCTETS, ScHubFunctionStatus, ScPortChanges, ScPortRefusal, ScPortSettings,
    ScPortStatus,
};
use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// A link that takes changes and keeps what it was asked to check and to
/// put into effect.
#[derive(Default)]
struct Link {
    fixed: bool,
    refuse: AtomicBool,
    checked: Mutex<Vec<ScPortChanges>>,
    activated: Mutex<Vec<ScPortChanges>>,
}

impl ScPortStatus for Link {
    fn hub_connector_state(&self) -> ScHubConnectorState {
        ScHubConnectorState::CONNECTED_TO_PRIMARY
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        None
    }
    fn settings(&self) -> Option<ScPortSettings> {
        let mut settings = ScPortSettings::default();
        settings.direct_initiate = true;
        Some(settings)
    }
    fn can_change(&self) -> bool {
        !self.fixed
    }
    fn check(&self, changes: &ScPortChanges) -> Result<(), ScPortRefusal> {
        self.checked.lock().unwrap().push(changes.clone());
        match self.refuse.load(Ordering::SeqCst) {
            true => Err(ScPortRefusal::not_changeable()),
            false => Ok(()),
        }
    }
    fn activate(&self, changes: &ScPortChanges) -> Result<(), ScPortRefusal> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(ScPortRefusal::not_changeable());
        }
        self.activated.lock().unwrap().push(changes.clone());
        Ok(())
    }
}

struct Hub;

impl ScHubFunctionStatus for Hub {
    fn enabled(&self) -> bool {
        true
    }
    fn connections(&self) -> Vec<BACnetSCHubFunctionConnection> {
        Vec::new()
    }
    fn failed_requests(&self) -> Vec<bacnet_types::constructed::BACnetSCFailedConnectionRequest> {
        Vec::new()
    }
}

/// One PEM block whose body is `body`: the Files look at the framing only.
fn block(label: &str, body: &str) -> Vec<u8> {
    format!("-----BEGIN {label}-----\n{body}\n-----END {label}-----\n").into_bytes()
}

fn certificate(body: &str) -> Vec<u8> {
    block("CERTIFICATE", body)
}

const PORT: u32 = 2;
/// Port 2's Files: the operational certificate, the issuers, the request.
const FILES: [u32; 4] = [2000, 2001, 2002, 2003];

fn port() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, PORT).unwrap()
}

fn file(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::FILE, instance).unwrap()
}

/// What the Files hold when published: a certificate and its first issuer.
fn published() -> ScCertificatePems {
    ScCertificatePems {
        operational: Some(certificate("b3BlcmF0aW9uYWw=")),
        issuers: [Some(certificate("aXNzdWVy")), None],
        signing_request: Some(block("CERTIFICATE REQUEST", "cmVxdWVzdA==")),
    }
}

struct Site {
    db: ObjectDatabase,
    owner: Option<Arc<()>>,
    link: Arc<Link>,
}

/// A database at claim 24 with the SC ports 2 and 3 published over a
/// link, port 2 with a hub lent when `hub`, owned by a server that
/// answers ReinitializeDevice when `activation`.
fn site_with(link: Link, hub: bool, activation: bool) -> Site {
    let link = Arc::new(link);
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    for instance in [PORT, 3] {
        let base = 1000 * instance;
        let files = ScCertificateFiles {
            operational: base,
            issuers: [base + 1, base + 2],
            signing_request: base + 3,
        };
        let mut profile = ScPortProfile::default().with_certificate_files(files);
        if hub && instance == PORT {
            profile = profile.with_hub_function(ScHubFunction::new(Arc::new(Hub)));
        }
        let name = format!("port-{instance}");
        let port = NetworkPortObject::new_sc_with_profile(instance, name, 7, [2; 6], 1476, profile);
        db.add(Box::new(port.unwrap())).unwrap();
    }
    db.claim_past_sc_refusal_for_tests(ProtocolRevision::R24);
    let view: Arc<dyn ScPortStatus> = link.clone();
    db.publish_sc_ports_internal(Some(view), &published(), [0; 16])
        .unwrap();
    let owner = db.own_sc_ports_internal(activation);
    Site { db, owner, link }
}

fn site() -> Site {
    site_with(Link::default(), false, true)
}

fn code<T: core::fmt::Debug>(result: Result<T, Error>) -> (ErrorClass, ErrorCode) {
    match result.expect_err("refused").remote() {
        Some(bacnet_types::error::RemoteError::Error { class, code }) => (class, code),
        other => panic!("expected an Error PDU, got {other:?}"),
    }
}

const FILE_DENIED: (ErrorClass, ErrorCode) = (ErrorClass::SERVICES, ErrorCode::FILE_ACCESS_DENIED);
const WRITE_DENIED: (ErrorClass, ErrorCode) =
    (ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED);
const MALFORMED: (ErrorClass, ErrorCode) = (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_MALFORMED);
const BAD_START: (ErrorClass, ErrorCode) =
    (ErrorClass::SERVICES, ErrorCode::INVALID_FILE_START_POSITION);

impl Site {
    fn owner(&self) -> &Arc<()> {
        self.owner.as_ref().expect("SC ports held")
    }

    /// A stream write at the File's start with the owner's token for
    /// `kind`.
    fn write(&mut self, kind: Kind, instance: u32, data: &[u8]) -> Result<u64, Error> {
        self.write_at(kind, instance, Start::At(0), data)
    }

    fn write_at(
        &mut self,
        kind: Kind,
        instance: u32,
        start: Start,
        data: &[u8],
    ) -> Result<u64, Error> {
        let owner = self.owner.clone().expect("SC ports held");
        let change = ScPortChange::new_internal(&owner, port(), kind);
        let write = Write::Stream { start, data };
        (self.db).apply_sc_certificate_write_internal(change, &file(instance), write)
    }

    /// A write of File_Size, through the entry a WriteProperty takes.
    fn resize(&mut self, kind: Kind, instance: u32, size: u64) -> Result<(), Error> {
        let owner = self.owner.clone().expect("SC ports held");
        let change = ScPortChange::new_internal(&owner, port(), kind);
        let value = PropertyValue::Unsigned(size);
        (self.db).apply_sc_port_change_internal(change, &file(instance), P::FILE_SIZE, &value)
    }

    fn data(&self, instance: u32) -> Vec<u8> {
        let object = self.db.get(&file(instance)).unwrap();
        let storage = object.file_storage().unwrap();
        storage.read_stream(0, u64::MAX).unwrap().data
    }

    fn property(&self, oid: ObjectIdentifier, property: P) -> PropertyValue {
        (self.db.get(&oid).unwrap())
            .read_property(property, None)
            .unwrap()
    }

    fn pending(&self) -> bool {
        self.property(port(), P::CHANGES_PENDING) == PropertyValue::Boolean(true)
    }

    fn generation(&self) -> u64 {
        self.db.sc_port_generation_internal(&port()).unwrap()
    }

    /// What is in effect for the File `instance`, as the port keeps it.
    fn in_effect(&self, instance: u32) -> Vec<u8> {
        let (_, kind) = self
            .db
            .certificate_file(&file(instance))
            .unwrap()
            .named_by();
        let port = self.db.builtin_sc_port(&port()).unwrap();
        port.sc_activated_certificate(kind).unwrap().to_vec()
    }

    /// The Files, what waits and the change generation: all that a
    /// refused write must leave as it was.
    fn state(&self) -> (Vec<Vec<u8>>, bool, u64, Vec<PropertyValue>) {
        let dates = FILES.map(|instance| self.property(file(instance), P::MODIFICATION_DATE));
        (
            FILES.map(|instance| self.data(instance)).to_vec(),
            self.pending(),
            self.generation(),
            dates.to_vec(),
        )
    }

    fn activate(&mut self, generation: u64) -> Result<(), Error> {
        let owner = self.owner.clone().expect("SC ports held");
        let change = ScPortChange::new_internal(&owner, port(), Kind::Activate);
        (self.db).activate_sc_port_changes_internal(change, &port(), generation)
    }
}

/// §6.4, §6.11: nothing that holds the object changes a certificate File.
/// Through `get_mut`, as a handler, an object writing for a peer and the
/// application reach it, every property write is refused and the File
/// lends neither storage to write nor a File configuration.
#[test]
fn every_generic_way_in_to_a_certificate_file_is_refused() {
    let mut site = site();
    let before = site.state();
    for instance in FILES {
        let object = site.db.get_mut(&file(instance)).unwrap();
        assert!(object.file_storage_mut().is_none(), "File {instance}");
        assert!(object.file_configuration_mut().is_none(), "File {instance}");
        assert!(object.file_configuration().is_none(), "File {instance}");
        for (property, value) in [
            (P::FILE_SIZE, PropertyValue::Unsigned(0)),
            (P::ARCHIVE, PropertyValue::Boolean(true)),
            (P::READ_ONLY, PropertyValue::Boolean(false)),
            (P::FILE_TYPE, PropertyValue::CharacterString("x".into())),
            (P::DESCRIPTION, PropertyValue::CharacterString("x".into())),
            (P::OBJECT_NAME, PropertyValue::CharacterString("x".into())),
        ] {
            let refused = object.write_property(property, None, value, None);
            assert_eq!(code(refused), WRITE_DENIED, "File {instance} {property:?}");
        }
        // The File's own storage, as a handler would write it.
        let storage = site.db.get(&file(instance)).unwrap().file_storage();
        assert!(storage.is_some());
    }
    assert_eq!(site.state(), before);
}

/// §6.4: a write needs the token of the server that owns the port, for
/// that port and that File's kind. Any other token is refused as a write
/// nobody allowed, FILE_ACCESS_DENIED for a stream write and
/// WRITE_ACCESS_DENIED for File_Size, and changes nothing.
#[test]
fn a_certificate_write_needs_the_token_for_exactly_its_file() {
    let mut site = site();
    let new = certificate("bmV3IG9wZXJhdGlvbmFs");
    let before = site.state();
    let stranger = Arc::new(());
    let third = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap();
    let owner = site.owner().clone();
    // (lease, port named, kind, File written)
    let wrong = [
        (&stranger, port(), Kind::OperationalCertificate, FILES[0]),
        (&owner, third, Kind::OperationalCertificate, FILES[0]),
        (&owner, port(), Kind::IssuerCertificate(1), FILES[0]),
        (&owner, port(), Kind::IssuerCertificate(2), FILES[1]),
        (&owner, port(), Kind::OperationalCertificate, FILES[1]),
        (&owner, port(), Kind::OperationalCertificate, FILES[2]),
        (&owner, port(), Kind::Activate, FILES[0]),
        (&owner, port(), Kind::DirectInitiate, FILES[0]),
        (
            &owner,
            port(),
            Kind::Command(Command::VALIDATE_CHANGES),
            FILES[0],
        ),
        // Port 3's File with port 2's token, and a File that is none.
        (&owner, port(), Kind::OperationalCertificate, 3000),
        (&owner, port(), Kind::OperationalCertificate, 9),
        // The signing request's File takes no write, whatever the token.
        (&owner, port(), Kind::OperationalCertificate, FILES[3]),
    ];
    for (lease, named, kind, instance) in wrong {
        let token = || ScPortChange::new_internal(lease, named, kind);
        let stream = Write::Stream {
            start: Start::At(0),
            data: &new,
        };
        let refused =
            (site.db).apply_sc_certificate_write_internal(token(), &file(instance), stream);
        assert_eq!(code(refused), FILE_DENIED, "{kind:?} on File {instance}");
        let refused =
            (site.db).apply_sc_certificate_write_internal(token(), &file(instance), Write::Size(0));
        assert_eq!(code(refused), WRITE_DENIED, "{kind:?} on File {instance}");
        let size = PropertyValue::Unsigned(0);
        let refused =
            (site.db).apply_sc_port_change_internal(token(), &file(instance), P::FILE_SIZE, &size);
        assert_eq!(code(refused), WRITE_DENIED, "{kind:?} on File {instance}");
    }
    assert_eq!(site.state(), before);

    // The right token for each File goes in.
    for (kind, instance) in [
        (Kind::OperationalCertificate, FILES[0]),
        (Kind::IssuerCertificate(1), FILES[1]),
        (Kind::IssuerCertificate(2), FILES[2]),
    ] {
        assert_eq!(site.write(kind, instance, &new).unwrap(), 0);
        assert_eq!(site.data(instance), new);
    }
    // A File's token changes no other property of it, nor a port's row.
    let token = ScPortChange::new_internal(&owner, port(), Kind::OperationalCertificate);
    let archive = PropertyValue::Boolean(true);
    let refused =
        (site.db).apply_sc_port_change_internal(token, &file(FILES[0]), P::ARCHIVE, &archive);
    assert_eq!(code(refused), WRITE_DENIED);
    let token = ScPortChange::new_internal(&owner, port(), Kind::OperationalCertificate);
    let text = PropertyValue::CharacterString("0".into());
    let refused =
        (site.db).apply_sc_port_change_internal(token, &file(FILES[0]), P::FILE_SIZE, &text);
    assert_eq!(
        code(refused),
        (ErrorClass::PROPERTY, ErrorCode::INVALID_DATA_TYPE)
    );
}

/// §6.5: what is written is held in the File and waits. The File reads
/// the new octets, Changes_Pending reads TRUE, the copy in effect is as
/// it was and the link is not asked to change; the same octets written
/// back leave nothing waiting.
#[test]
fn a_written_certificate_waits_beside_the_copy_in_effect() {
    let mut site = site();
    let was = published().operational.unwrap();
    let new = certificate("bmV3IG9wZXJhdGlvbmFsIGNlcnRpZmljYXRl");
    assert!(!site.pending());
    let generation = site.generation();

    site.write(Kind::OperationalCertificate, FILES[0], &new)
        .unwrap();
    assert_eq!(site.data(FILES[0]), new);
    let size = PropertyValue::Unsigned(new.len() as u64);
    assert_eq!(site.property(file(FILES[0]), P::FILE_SIZE), size);
    assert!(site.pending());
    assert_eq!(site.in_effect(FILES[0]), was, "not yet in effect");
    assert_eq!(site.generation(), generation + 1);
    assert!(site.link.activated.lock().unwrap().is_empty());
    let waiting = site.db.sc_ports_pending_internal();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].kinds, [Kind::OperationalCertificate]);

    // The other port's Files and Changes_Pending are their own.
    let third = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap();
    let idle = PropertyValue::Boolean(false);
    assert_eq!(site.property(third, P::CHANGES_PENDING), idle);

    // Written back: the File is as in effect again. The write itself
    // still moved the generation on, so an earlier decision is void.
    site.resize(Kind::OperationalCertificate, FILES[0], 0)
        .unwrap();
    assert!(site.pending(), "an empty File differs too");
    site.write(Kind::OperationalCertificate, FILES[0], &was)
        .unwrap();
    assert!(!site.pending());
    assert!(site.db.sc_ports_pending_internal().is_empty());
    assert_eq!(site.generation(), generation + 3);
}

/// §6.7: a File holds one certificate. A write of anything else is
/// refused when it is made, as CERTIFICATE_MALFORMED, and changes
/// nothing: a part of a certificate, two, a key, a signing request, stray
/// text around one, octets that are no text, and no octets.
#[test]
fn a_write_that_is_not_one_certificate_block_is_refused_when_made() {
    let mut site = site();
    site.resize(Kind::OperationalCertificate, FILES[0], 0)
        .unwrap();
    let before = site.state();
    let one = certificate("b25l");
    let two = [one.clone(), certificate("dHdv")].concat();
    let (head, tail) = one.split_at(one.len() / 2);
    let mut high = one.clone();
    high[30] = 0xC3;
    let refused: [&[u8]; 9] = [
        head,
        tail,
        &two,
        &block("PRIVATE KEY", "a2V5"),
        &[one.as_slice(), &block("PRIVATE KEY", "a2V5")].concat(),
        &block("CERTIFICATE REQUEST", "cmVxdWVzdA=="),
        &[b"subject=node\n", one.as_slice()].concat(),
        &high,
        b"",
    ];
    for data in refused {
        let written = site.write(Kind::OperationalCertificate, FILES[0], data);
        assert_eq!(code(written), MALFORMED, "{}", data.len());
    }
    assert_eq!(site.state(), before);
    site.write(Kind::OperationalCertificate, FILES[0], &one)
        .unwrap();
    assert_eq!(site.data(FILES[0]), one);
}

/// §7.4: a File holds at most 64 KiB, judged before the octets are
/// copied: one octet more is FILE_FULL, whatever it holds.
#[test]
fn a_write_past_the_size_bound_is_refused() {
    let mut site = site();
    let frame = certificate("").len();
    // Lines of 64 base64 digits and a newline, filled to the octet.
    let body = |octets: usize| {
        let mut body = String::new();
        while body.len() + 65 <= octets {
            body.push_str(&"A".repeat(64));
            body.push('\n');
        }
        body.push_str(&"A".repeat(octets - body.len()));
        body
    };
    let most = certificate(&body(MAX_CERTIFICATE_PEM_OCTETS - frame));
    assert_eq!(most.len(), MAX_CERTIFICATE_PEM_OCTETS);
    let over = certificate(&body(MAX_CERTIFICATE_PEM_OCTETS - frame + 1));
    let before = site.state();
    let full = (ErrorClass::OBJECT, ErrorCode::FILE_FULL);
    let written = site.write(Kind::OperationalCertificate, FILES[0], &over);
    assert_eq!(code(written), full);
    let junk = vec![0xFF; 4 * MAX_CERTIFICATE_PEM_OCTETS];
    let written = site.write(Kind::OperationalCertificate, FILES[0], &junk);
    assert_eq!(code(written), full);
    assert_eq!(site.state(), before);
    site.write(Kind::OperationalCertificate, FILES[0], &most)
        .unwrap();
    assert_eq!(site.data(FILES[0]).len(), MAX_CERTIFICATE_PEM_OCTETS);
}

/// §6.7: a write carries a whole certificate from the File's first octet.
/// A start anywhere else, at the end or past it included, and an append
/// to a File that holds something are INVALID_FILE_START_POSITION; a
/// certificate shorter than what the File holds would leave the old tail
/// and is CERTIFICATE_MALFORMED until File_Size is written 0.
#[test]
fn a_partial_write_is_refused() {
    let mut site = site();
    let held = site.data(FILES[0]);
    let longer = certificate("bG9uZ2VyIHRoYW4gdGhlIG9uZSBoZWxk");
    let shorter = certificate("c2hvcnQ=");
    assert!(shorter.len() < held.len() && held.len() < longer.len());
    let before = site.state();
    let end = held.len() as u64;
    for start in [
        Start::At(1),
        Start::At(end - 1),
        Start::At(end),
        Start::At(end + 1),
        Start::At(u64::MAX),
        Start::Append,
    ] {
        let written = site.write_at(Kind::OperationalCertificate, FILES[0], start, &longer);
        assert_eq!(code(written), BAD_START, "{start:?}");
    }
    let written = site.write(Kind::OperationalCertificate, FILES[0], &shorter);
    assert_eq!(code(written), MALFORMED);
    assert_eq!(site.state(), before);

    // Over the whole of what is held, and after File_Size 0.
    site.write(Kind::OperationalCertificate, FILES[0], &longer)
        .unwrap();
    assert_eq!(site.data(FILES[0]), longer);
    site.resize(Kind::OperationalCertificate, FILES[0], 0)
        .unwrap();
    assert!(site.data(FILES[0]).is_empty());
    let at = site.write_at(
        Kind::OperationalCertificate,
        FILES[0],
        Start::Append,
        &shorter,
    );
    assert_eq!(at.unwrap(), 0, "an append to an empty File starts it");
    assert_eq!(site.data(FILES[0]), shorter);
}

/// §6.7: File_Size takes 0, which empties the File, and the size it has,
/// which changes nothing and moves nothing on. Any other size would cut
/// a certificate or pad one: VALUE_OUT_OF_RANGE.
#[test]
fn file_size_takes_zero_only() {
    let mut site = site();
    let held = site.data(FILES[1]).len() as u64;
    let before = site.state();
    for size in [1, held - 1, held + 1, u64::MAX] {
        let refused = site.resize(Kind::IssuerCertificate(1), FILES[1], size);
        let out_of_range = (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE);
        assert_eq!(code(refused), out_of_range, "{size}");
    }
    site.resize(Kind::IssuerCertificate(1), FILES[1], held)
        .unwrap();
    assert_eq!(site.state(), before);

    site.resize(Kind::IssuerCertificate(1), FILES[1], 0)
        .unwrap();
    assert!(site.data(FILES[1]).is_empty());
    assert!(site.pending());
    let waiting = site.db.sc_ports_pending_internal();
    assert_eq!(waiting[0].kinds, [Kind::IssuerCertificate(1)]);
    // An empty slot that is empty in effect: nothing to empty, nothing
    // moves.
    let generation = site.generation();
    site.resize(Kind::IssuerCertificate(2), FILES[2], 0)
        .unwrap();
    assert_eq!(site.generation(), generation);
}

/// §6.5, §6.9: a link is asked about the three certificates as one set,
/// as the Files hold them, at a validation and at an activation; the
/// copy in effect takes them only once the link has. A refusal leaves
/// them waiting, and a write after the decision voids it.
#[test]
fn the_link_judges_the_files_as_one_set_and_only_an_activation_puts_them_into_effect() {
    let mut site = site();
    let was = published();
    let new = certificate("bmV3IGlzc3Vlcg==");
    site.write(Kind::IssuerCertificate(2), FILES[2], &new)
        .unwrap();

    // VALIDATE_CHANGES hands the link the set, changing nothing.
    let owner = site.owner().clone();
    let validate = Kind::Command(Command::VALIDATE_CHANGES);
    let token = ScPortChange::new_internal(&owner, port(), validate);
    let value = PropertyValue::Enumerated(Command::VALIDATE_CHANGES.to_raw());
    (site.db)
        .apply_sc_port_change_internal(token, &port(), P::COMMAND, &value)
        .unwrap();
    let set = |link: &Mutex<Vec<ScPortChanges>>| {
        let asked = link.lock().unwrap();
        asked
            .last()
            .expect("the link was asked")
            .certificates
            .clone()
    };
    let expected = bacnet_types::sc_port::ScPortCertificatePems {
        operational: was.operational.clone().unwrap(),
        issuers: [was.issuers[0].clone().unwrap(), new.clone()],
    };
    assert_eq!(set(&site.link.checked), Some(expected.clone()));
    assert!(site.in_effect(FILES[2]).is_empty());

    // The ahead pass's copy carries the same set to the link's check.
    let waiting = site.db.sc_ports_pending_internal();
    assert_eq!(waiting[0].kinds, [Kind::IssuerCertificate(2)]);
    waiting[0].check().unwrap();
    assert_eq!(site.link.checked.lock().unwrap().len(), 2);
    assert_eq!(set(&site.link.checked), Some(expected.clone()));
    let decided = waiting[0].generation;

    // A link that refuses: the Files, the copy in effect and what waits
    // stay.
    site.link.refuse.store(true, Ordering::SeqCst);
    let invalid = (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA);
    assert_eq!(code(site.activate(decided)), invalid);
    assert!(site.in_effect(FILES[2]).is_empty());
    assert!(site.pending());
    assert_eq!(site.data(FILES[2]), new);
    site.link.refuse.store(false, Ordering::SeqCst);

    // A write after the decision: what waits is no longer what was
    // decided on.
    let newer = certificate("bmV3ZXIgaXNzdWVyIHN0aWxs");
    site.write(Kind::IssuerCertificate(2), FILES[2], &newer)
        .unwrap();
    let denied = (ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED);
    assert_eq!(code(site.activate(decided)), denied);
    assert!(site.in_effect(FILES[2]).is_empty());
    assert!(site.link.activated.lock().unwrap().is_empty());

    // Decided for what waits now: the link takes the set, and it is in
    // effect.
    let generation = site.generation();
    site.activate(generation).unwrap();
    let expected = bacnet_types::sc_port::ScPortCertificatePems {
        issuers: [expected.issuers[0].clone(), newer.clone()],
        ..expected
    };
    assert_eq!(set(&site.link.activated), Some(expected));
    assert_eq!(site.in_effect(FILES[2]), newer);
    assert_eq!(site.in_effect(FILES[0]), was.operational.unwrap());
    assert!(!site.pending());
    assert!(site.db.sc_ports_pending_internal().is_empty());

    // With only an enable waiting the link is handed no certificates.
    let token = ScPortChange::new_internal(&owner, port(), Kind::DirectInitiate);
    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    let off = PropertyValue::Boolean(false);
    (site.db)
        .apply_sc_port_change_internal(token, &port(), row, &off)
        .unwrap();
    let generation = site.generation();
    site.activate(generation).unwrap();
    assert_eq!(set(&site.link.activated), None);
}

/// §6.7: a port whose declaration lends a hub refuses every certificate
/// write, the owner's token included, and says so to whoever recognises
/// the write. Its Files still read Read_Only FALSE, and its enable rows
/// still take their writes.
#[test]
fn a_port_that_lends_a_hub_refuses_certificate_writes() {
    let mut site = site_with(Link::default(), true, true);
    let before = site.state();
    let new = certificate("bmV3");
    for (kind, instance) in [
        (Kind::OperationalCertificate, FILES[0]),
        (Kind::IssuerCertificate(1), FILES[1]),
        (Kind::IssuerCertificate(2), FILES[2]),
    ] {
        let target = site.db.sc_certificate_file_internal(&file(instance));
        let target = target.expect("a File of a port that takes changes");
        assert_eq!((target.port, target.kind), (port(), kind));
        assert!(target.hub_lent);
        assert_eq!(code(site.write(kind, instance, &new)), FILE_DENIED);
        assert_eq!(code(site.resize(kind, instance, 0)), WRITE_DENIED);
        let read_only = site.property(file(instance), P::READ_ONLY);
        assert_eq!(read_only, PropertyValue::Boolean(false));
    }
    assert_eq!(site.state(), before);
    // Port 3 lends none.
    let other = site.db.sc_certificate_file_internal(&file(3000)).unwrap();
    assert!(!other.hub_lent);

    let owner = site.owner().clone();
    let token = ScPortChange::new_internal(&owner, port(), Kind::DirectInitiate);
    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    let off = PropertyValue::Boolean(false);
    (site.db)
        .apply_sc_port_change_internal(token, &port(), row, &off)
        .unwrap();
}

/// A File says it takes writes only where a write can take effect: the
/// operational and issuer Files of a port whose owner activates changes
/// and whose link can change. The signing request's File never does.
/// File_Size is then the one writable row, and a File whose port takes
/// no changes is no target at all.
#[test]
fn read_only_follows_whether_the_port_takes_changes() {
    let writable = |site: &Site, instance: u32| {
        let object = site.db.get(&file(instance)).unwrap();
        let rows = object.property_metadata();
        let writable: Vec<_> = (rows.iter())
            .filter(|row| {
                row.write_capability != crate::property_metadata::PropertyWriteCapability::ReadOnly
            })
            .map(|row| row.property_identifier)
            .collect();
        let read_only = site.property(file(instance), P::READ_ONLY);
        (read_only == PropertyValue::Boolean(false), writable)
    };
    let taking = site();
    for instance in &FILES[..3] {
        assert_eq!(writable(&taking, *instance), (true, vec![P::FILE_SIZE]));
        assert!(
            taking
                .db
                .sc_certificate_file_internal(&file(*instance))
                .is_some()
        );
    }
    assert_eq!(writable(&taking, FILES[3]), (false, vec![]));
    assert!(
        taking
            .db
            .sc_certificate_file_internal(&file(FILES[3]))
            .is_none()
    );
    let size = PropertyValue::Unsigned(0);
    let target = |site: &Site, instance, property| {
        (site.db)
            .sc_port_change_kind_internal(&file(instance), property, &size)
            .unwrap()
    };
    assert!(target(&taking, FILES[0], P::FILE_SIZE).is_some());
    assert!(target(&taking, FILES[0], P::ARCHIVE).is_none());
    assert!(target(&taking, FILES[3], P::FILE_SIZE).is_none());
    assert!(target(&taking, 9, P::FILE_SIZE).is_none());

    let fixed = Link {
        fixed: true,
        ..Link::default()
    };
    for mut closed in [
        site_with(fixed, false, true),
        site_with(Link::default(), false, false),
    ] {
        let before = closed.state();
        for instance in FILES {
            assert_eq!(writable(&closed, instance), (false, vec![]));
            assert!(
                closed
                    .db
                    .sc_certificate_file_internal(&file(instance))
                    .is_none()
            );
            assert!(target(&closed, instance, P::FILE_SIZE).is_none());
        }
        let new = certificate("bmV3");
        let written = closed.write(Kind::OperationalCertificate, FILES[0], &new);
        assert_eq!(code(written), FILE_DENIED);
        assert_eq!(closed.state(), before);
    }
}

/// A link that starts again runs on its own certificates: the Files are
/// published anew, what was written and not activated is gone, and
/// nothing waits.
#[test]
fn a_publication_drops_what_was_written() {
    let mut site = site();
    let new = certificate("bmV3");
    site.resize(Kind::OperationalCertificate, FILES[0], 0)
        .unwrap();
    site.write(Kind::OperationalCertificate, FILES[0], &new)
        .unwrap();
    assert!(site.pending());
    let view: Arc<dyn ScPortStatus> = site.link.clone();
    (site.db)
        .publish_sc_ports_internal(Some(view), &published(), [0; 16])
        .unwrap();
    assert!(!site.pending());
    assert_eq!(site.data(FILES[0]), published().operational.unwrap());
    assert_eq!(site.in_effect(FILES[0]), published().operational.unwrap());
    // The Files still say they take writes.
    let read_only = site.property(file(FILES[0]), P::READ_ONLY);
    assert_eq!(read_only, PropertyValue::Boolean(false));
}

/// A write stamps the File's Modification_Date from the database's clock,
/// as any File's write does.
#[test]
fn a_write_dates_the_file() {
    use crate::clock::{ClockFrame, ClockReader};
    use bacnet_types::primitives::{Date, Time};
    struct Wall(ClockFrame);
    impl ClockReader for Wall {
        fn read_clock(&self) -> Option<ClockFrame> {
            Some(self.0)
        }
    }
    let (local_date, local_time) = (
        Date {
            year: 126,
            month: 12,
            day: 12,
            day_of_week: 6,
        },
        Time {
            hour: 10,
            minute: 30,
            second: 0,
            hundredths: 0,
        },
    );
    let mut site = site();
    site.db.set_clock_reader(Some(Arc::new(Wall(ClockFrame {
        local_date,
        local_time,
        utc_offset: 0,
        daylight_savings_status: false,
    }))));
    let new = certificate("bmV3IG9wZXJhdGlvbmFsIGNlcnRpZmljYXRl");
    site.write(Kind::OperationalCertificate, FILES[0], &new)
        .unwrap();
    let written = PropertyValue::List(vec![
        PropertyValue::Date(local_date),
        PropertyValue::Time(local_time),
    ]);
    assert_eq!(site.property(file(FILES[0]), P::MODIFICATION_DATE), written);
}

/// Two refusals that stand behind others. A port gives no target, and
/// takes no token, for a File its rows do not name, even of the right
/// kind; and a File that reads Read_Only TRUE takes no write itself,
/// whoever calls it.
#[test]
fn a_port_and_a_file_each_refuse_on_their_own() {
    use crate::network_port::CertificateKind;
    let site = site();
    let owner = site.owner().clone();
    let held = site.db.builtin_sc_port(&port()).unwrap();
    let kind = CertificateKind::Operational;
    let token = || ScPortChange::new_internal(&owner, port(), Kind::OperationalCertificate);
    assert!(held.sc_certificate_target(&file(FILES[0]), kind).is_some());
    assert!(
        held.sc_certificate_change(token(), &file(FILES[0]), kind)
            .is_some()
    );
    for stranger in [FILES[1], 3000, 9] {
        assert!(held.sc_certificate_target(&file(stranger), kind).is_none());
        assert!(
            held.sc_certificate_change(token(), &file(stranger), kind)
                .is_none()
        );
    }

    let fixed = Link {
        fixed: true,
        ..Link::default()
    };
    let mut site = site_with(fixed, false, true);
    let before = site.state();
    let held = site.db.certificate_file_mut(&file(FILES[0])).unwrap();
    let stream = Write::Stream {
        start: Start::At(0),
        data: &certificate("bmV3"),
    };
    assert_eq!(code(held.write(stream)), FILE_DENIED);
    assert_eq!(code(held.write(Write::Size(0))), WRITE_DENIED);
    assert_eq!(site.state(), before);
}
