//! Writes to a BACnet/SC port's certificate Files as a peer sees them
//! (#2852, design note §6.5, §6.7, §6.9 to §6.11), through the server's
//! request path: AtomicWriteFile and a write of File_Size are refused
//! until `authorize_sc_port_change` allows that File's kind, a granted
//! write is one whole certificate and waits, a port that lends a hub
//! refuses before the policy is asked, and so do octets the TLS library
//! does not take as a certificate, the audit record carries no octet of
//! the File, and a validation's verdict is the link's.
//!
//! These run with `sc-tls`: the server takes a certificate only when its
//! TLS library parses it. `sc_port_file_unjudged_tests` covers a build
//! without.
use super::*;
use bacnet_objects::database::ScCertificatePems;
use bacnet_objects::network_port::ScCertificateFiles;
use bacnet_services::file::{AtomicWriteFileRequest, FileWriteAccessMethod};

const FILE_DENIED: (ErrorClass, ErrorCode) = (ErrorClass::SERVICES, ErrorCode::FILE_ACCESS_DENIED);
const WRITE_DENIED: (ErrorClass, ErrorCode) =
    (ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED);
const MALFORMED: (ErrorClass, ErrorCode) = (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_MALFORMED);
const SIZE: PropertyIdentifier = PropertyIdentifier::FILE_SIZE;

/// The site's CA.
static CA: std::sync::LazyLock<bacnet_test_pki::Ca> =
    std::sync::LazyLock::new(bacnet_test_pki::Ca::new);

/// A certificate the TLS library parses, for the name `name`: a longer
/// name makes a longer certificate.
fn certificate(name: &str) -> Vec<u8> {
    let leaf = CA.leaf(bacnet_test_pki::Spec::names([name]));
    leaf.pem().into_bytes()
}

/// What the Files hold when published: a certificate and its first issuer.
fn published() -> ScCertificatePems {
    static PUBLISHED: std::sync::LazyLock<[Vec<u8>; 2]> =
        std::sync::LazyLock::new(|| [certificate("operational"), CA.pem().into_bytes()]);
    ScCertificatePems {
        operational: Some(PUBLISHED[0].clone()),
        issuers: [Some(PUBLISHED[1].clone()), None],
        signing_request: None,
    }
}

/// Port 2's Files: the operational certificate's, then the two issuers'.
fn file(index: usize) -> ObjectIdentifier {
    oid(
        ObjectType::FILE,
        ScCertificateFiles::DEFAULT.instances()[index],
    )
}

/// [`site`] with its Files published holding [`published`].
async fn files_site(policy: Option<FnPolicy>) -> Site {
    let built = Built {
        pems: published(),
        ..Built::default()
    };
    site_built(policy, built).await
}

/// A policy that allows every mutation and the SC port changes of `kinds`.
fn allowing(kinds: &'static [Kind]) -> FnPolicy {
    policy(move |context| kinds.contains(&context.kind))
}

fn stream(file: ObjectIdentifier, start: i32, data: &[u8]) -> Bytes {
    let mut wire = BytesMut::new();
    AtomicWriteFileRequest {
        file_identifier: file,
        access: FileWriteAccessMethod::Stream {
            file_start_position: start,
            file_data: data.to_vec(),
        },
    }
    .encode(&mut wire);
    wire.freeze()
}

impl Site {
    /// A peer's AtomicWriteFile: `None` for an ACK.
    async fn write_file(&self, request: Bytes) -> Option<(ErrorClass, ErrorCode)> {
        let service = ConfirmedServiceChoice::ATOMIC_WRITE_FILE;
        match dispatch(&self.f.server, service, request).await {
            Apdu::ComplexAck(_) => None,
            Apdu::Error(error) => Some((error.error_class, error.error_code)),
            other => panic!("an answer, not {other:?}"),
        }
    }

    /// A peer's stream write of `data` at the start of `file`.
    async fn put(&self, file: ObjectIdentifier, data: &[u8]) -> Option<(ErrorClass, ErrorCode)> {
        self.write_file(stream(file, 0, data)).await
    }

    async fn data(&self, file: ObjectIdentifier) -> Vec<u8> {
        let db = self.f.server.db.read().await;
        let storage = db.get(&file).unwrap().file_storage().unwrap();
        storage.read_stream(0, u64::MAX).unwrap().data
    }

    async fn pending(&self) -> bool {
        self.read(PENDING).await == PropertyValue::Boolean(true)
    }

    /// The decisions counted on the two File kinds: operational allowed
    /// and denied, then the issuers'.
    fn file_decisions(&self) -> [u64; 4] {
        let counters = self.f.server.sc_port_decision_counters();
        let (operational, issuer) = (
            counters.operational_certificate,
            counters.issuer_certificate,
        );
        [
            operational.allow_total,
            operational.deny_total,
            issuer.allow_total,
            issuer.deny_total,
        ]
    }
}

/// §6.3: until `authorize_sc_port_change` allows it, every write to a
/// certificate File is refused and counted: with no policy, and under a
/// policy that allows every mutation, or every other kind of SC port
/// change. The Files and what waits are as they were.
#[tokio::test]
async fn certificate_file_writes_are_refused_by_default() {
    const OTHERS: &[Kind] = &[
        Kind::DirectInitiate,
        Kind::DirectAccept,
        Kind::Activate,
        Kind::Command(Command::VALIDATE_CHANGES),
    ];
    for policy in [
        None,
        Some(FnPolicy::new().mutation(|_| true)),
        Some(allowing(OTHERS)),
    ] {
        let site = files_site(policy).await;
        let new = certificate("a-new-operational-certificate-for-the-port");
        for index in 0..3 {
            let held = site.data(file(index)).await;
            assert_eq!(site.put(file(index), &new).await, Some(DENIED));
            let zero = PropertyValue::Unsigned(0);
            assert_eq!(site.write_to(file(index), SIZE, zero).await, Some(DENIED));
            assert_eq!(site.data(file(index)).await, held);
        }
        assert!(!site.pending().await);
        assert_eq!(site.file_decisions(), [0, 2, 0, 4]);
        // §6.10: each refusal is recorded as a failed write of its File.
        let records = site.records().await;
        assert_eq!(records.len(), 6, "{records:?}");
        for record in &records {
            assert_eq!(record.operation, AuditOperation::WRITE);
            assert_eq!(record.result, Some(DENIED));
            let target = record.target_object.unwrap();
            assert_eq!(target.object_type(), ObjectType::FILE);
        }
        site.stop().await;
    }
}

/// §6.3, §6.5, §6.10: a write the policy allows for that File's kind goes
/// in and waits. The policy is asked about the port and the kind, never
/// shown the octets; the File reads them, Changes_Pending reads TRUE and
/// the link is asked nothing. The audit records the write with no octet
/// of the File, before or after.
#[tokio::test]
async fn a_granted_certificate_write_waits_and_is_recorded_without_its_octets() {
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let site = files_site(Some(policy(move |context| {
        seen.lock().unwrap().push(context.clone());
        context.kind == Kind::OperationalCertificate
    })))
    .await;
    let was = site.data(file(0)).await;
    let new = certificate("a-new-operational-certificate-for-the-port");

    assert_eq!(site.put(file(0), &new).await, None);
    assert_eq!(site.data(file(0)).await, new);
    assert!(site.pending().await);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
    assert!(site.link.asked.lock().unwrap().is_none());
    // Each File's kind is decided as itself: the issuers' is not allowed.
    assert_eq!(site.put(file(1), &new).await, Some(DENIED));
    assert_eq!(site.put(file(2), &new).await, Some(DENIED));
    assert_eq!(site.file_decisions(), [1, 0, 0, 2]);
    {
        let asked = asked.lock().unwrap();
        let kinds: Vec<_> = asked.iter().map(|context| context.kind).collect();
        let expected = [
            Kind::OperationalCertificate,
            Kind::IssuerCertificate(1),
            Kind::IssuerCertificate(2),
        ];
        assert_eq!(kinds, expected);
        for context in asked.iter() {
            assert_eq!(context.port, 2);
            assert!(context.pending.is_empty() && context.generation.is_none());
            let shown = format!("{context:?}");
            assert!(!shown.contains("BEGIN"), "{shown}");
        }
    }

    // File_Size goes the same way, as the same kind.
    let zero = PropertyValue::Unsigned(0);
    assert_eq!(site.write_to(file(0), SIZE, zero.clone()).await, None);
    assert!(site.data(file(0)).await.is_empty());
    assert_eq!(site.write_to(file(1), SIZE, zero).await, Some(DENIED));
    assert_eq!(site.file_decisions(), [2, 0, 0, 3]);
    // What was in effect, written back, leaves nothing waiting.
    assert_eq!(site.put(file(0), &was).await, None);
    assert!(!site.pending().await);

    let records = site.records().await;
    assert_eq!(records.len(), 6, "{records:?}");
    let octets = |value: &Option<Vec<u8>>| value.as_ref().map_or(0, Vec::len);
    for record in &records {
        assert_eq!(record.operation, AuditOperation::WRITE);
        let size = record.target_property.as_ref();
        if size.is_some_and(|property| property.property_identifier == SIZE) {
            // A number: the size written, and the size before.
            assert!(octets(&record.target_value) <= 5 && octets(&record.current_value) <= 5);
        } else {
            assert_eq!(record.target_property, None);
            assert_eq!(
                (&record.target_value, &record.current_value),
                (&None, &None)
            );
        }
        let shown = format!("{record:?}");
        assert!(!shown.contains("BEGIN"), "{shown}");
    }
    assert_eq!(records[0].target_object, Some(file(0)));
    assert_eq!(records[0].result, None);
    site.stop().await;
}

/// §6.7: a granted write is still one whole certificate. A start past
/// the File's first octet, at its end, past it or by append, a record
/// write, a part of a certificate, a second block, a key, a certificate
/// shorter than the one held are each refused with their own error and
/// change nothing; File_Size takes 0 alone. (The server's AtomicWriteFile
/// budget, 16 KiB of stream data by default, stops a request before the
/// File's own 64 KiB bound, which the object's tests cover.)
#[tokio::test]
async fn a_granted_write_is_one_whole_certificate() {
    const FILES: &[Kind] = &[Kind::OperationalCertificate, Kind::IssuerCertificate(1)];
    let site = files_site(Some(allowing(FILES))).await;
    let held = site.data(file(0)).await;
    let longer = certificate("a-certificate-with-a-longer-name-than-the-one-held");
    let end = held.len() as i32;
    let bad_start = (ErrorClass::SERVICES, ErrorCode::INVALID_FILE_START_POSITION);
    for start in [1, end - 1, end, end + 1, -1, -2] {
        let refused = site.write_file(stream(file(0), start, &longer)).await;
        assert_eq!(refused, Some(bad_start), "start {start}");
    }
    let mut record = BytesMut::new();
    AtomicWriteFileRequest {
        file_identifier: file(0),
        access: FileWriteAccessMethod::Record {
            file_start_record: 0,
            record_count: 1,
            file_record_data: vec![longer.clone()],
        },
    }
    .encode(&mut record);
    let wrong_method = (ErrorClass::SERVICES, ErrorCode::INVALID_FILE_ACCESS_METHOD);
    assert_eq!(site.write_file(record.freeze()).await, Some(wrong_method));

    let (head, _) = longer.split_at(longer.len() - 4);
    let key = b"-----BEGIN PRIVATE KEY-----\na2V5IG1hdGVyaWFsIHRoYXQgbXVzdCBub3QgbGFuZA==\n-----END PRIVATE KEY-----\n";
    let two = [longer.clone(), longer.clone()].concat();
    let with_key = [longer.as_slice(), key].concat();
    let shorter = certificate("s");
    for data in [head, key, &two, &with_key, &shorter] {
        assert_eq!(site.put(file(0), data).await, Some(MALFORMED));
    }
    let out_of_range = (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE);
    for size in [1, held.len() as u64 - 1, held.len() as u64 + 1] {
        let size = PropertyValue::Unsigned(size);
        assert_eq!(site.write_to(file(0), SIZE, size).await, Some(out_of_range));
    }
    // Every other row of the File stays refused, and so does the
    // signing request's File.
    let archive = PropertyValue::Boolean(true);
    let refused = site.write_to(file(0), PropertyIdentifier::ARCHIVE, archive);
    assert_eq!(refused.await, Some(WRITE_DENIED));
    assert_eq!(site.put(file(3), &longer).await, Some(FILE_DENIED));
    assert_eq!(site.data(file(0)).await, held);
    assert!(!site.pending().await);

    assert_eq!(site.put(file(0), &longer).await, None);
    assert_eq!(site.data(file(0)).await, longer);
    site.stop().await;
}

/// §6.4: each WritePropertyMultiple element that writes a File_Size needs
/// its own decision, as the port's rows do.
#[tokio::test]
async fn each_file_size_element_needs_its_own_decision() {
    const OPERATIONAL: &[Kind] = &[Kind::OperationalCertificate];
    let site = files_site(Some(allowing(OPERATIONAL))).await;
    let zero = || element(SIZE, encoded(&PropertyValue::Unsigned(0)));
    let spec = |index| WriteAccessSpecification {
        object_identifier: file(index),
        list_of_properties: vec![zero()],
    };
    let mut request = BytesMut::new();
    WritePropertyMultipleRequest {
        list_of_write_access_specs: vec![spec(0), spec(1)],
    }
    .encode(&mut request)
    .unwrap();
    let service = ConfirmedServiceChoice::WRITE_PROPERTY_MULTIPLE;
    let reply = dispatch(&site.f.server, service, request.freeze()).await;
    assert_eq!(code(&reply), Some(DENIED));
    assert!(site.data(file(0)).await.is_empty());
    assert!(!site.data(file(1)).await.is_empty());
    assert_eq!(site.file_decisions(), [1, 0, 0, 1]);
    site.stop().await;
}

/// §6.7: a port whose declaration lends a hub refuses every certificate
/// write before the policy is asked, FILE_ACCESS_DENIED to
/// AtomicWriteFile and WRITE_ACCESS_DENIED to a write of File_Size, and
/// says why in its log. The Files read Read_Only TRUE, as every File
/// does that no write can take effect on, and the port's other rows
/// still take their writes.
#[tokio::test]
async fn a_port_that_lends_a_hub_refuses_certificate_writes_unasked() {
    let (spy, _guard) = crate::server::warn_spy::WarnSpy::install();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let policy = policy(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        true
    });
    let built = Built {
        hub: true,
        pems: published(),
        ..Built::default()
    };
    let site = site_built(Some(policy), built).await;
    let new = certificate("a-new-operational-certificate-for-the-port");
    let zero = || PropertyValue::Unsigned(0);
    let refusals = |warning: &&crate::server::warn_spy::Warning| {
        warning.message == "BACnet/SC port change refused"
    };
    // An AtomicWriteFile is answered by the File's Read_Only; the reason
    // is logged ahead of it.
    assert_eq!(site.put(file(0), &new).await, Some(FILE_DENIED));
    let warned = spy.warnings();
    assert_eq!(warned.iter().filter(refusals).count(), 1, "{warned:?}");
    // Should a File of such a port ever read as writable, the write is
    // still refused where it is made, as a lent hub's and not as a
    // write nobody decided on.
    {
        let writes = sc_port_gate::ScPortWrites::new(&site.f.server.sc_ports, Vec::new());
        let mut db = site.f.server.db.write().await;
        let start = bacnet_objects::file::FileWriteStart::At(0);
        let refused = writes.commit_file(&mut db, file(0), start, &new);
        let refused = refused.expect("a certificate File's write").unwrap_err();
        let lent = bacnet_types::error::RemoteError::Error {
            class: FILE_DENIED.0,
            code: FILE_DENIED.1,
        };
        assert_eq!(refused.remote(), Some(lent));
    }
    for index in 0..3 {
        let held = site.data(file(index)).await;
        assert_eq!(site.put(file(index), &new).await, Some(FILE_DENIED));
        let refused = site.write_to(file(index), SIZE, zero()).await;
        assert_eq!(refused, Some(WRITE_DENIED));
        assert_eq!(site.data(file(index)).await, held);
        let db = site.f.server.db.read().await;
        let read_only = (db.get(&file(index)).unwrap())
            .read_property(PropertyIdentifier::READ_ONLY, None)
            .unwrap();
        assert_eq!(read_only, PropertyValue::Boolean(true));
    }
    let mut request = BytesMut::new();
    WritePropertyMultipleRequest {
        list_of_write_access_specs: vec![WriteAccessSpecification {
            object_identifier: file(0),
            list_of_properties: vec![element(SIZE, encoded(&zero()))],
        }],
    }
    .encode(&mut request)
    .unwrap();
    let service = ConfirmedServiceChoice::WRITE_PROPERTY_MULTIPLE;
    let reply = dispatch(&site.f.server, service, request.freeze()).await;
    assert_eq!(code(&reply), Some(WRITE_DENIED));

    assert_eq!(asked.load(Ordering::SeqCst), 0, "the policy is not asked");
    assert_eq!(site.file_decisions(), [0; 4]);
    assert!(!site.pending().await);
    let warned = spy.warnings();
    assert_eq!(warned.iter().filter(refusals).count(), 1, "{warned:?}");

    assert_eq!(site.write(INITIATE, off()).await, None);
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    site.stop().await;
}

/// §6.4: the target is judged again under the guard. A File whose port
/// stops taking changes between the decision and the guard takes no
/// write, though the policy allowed it.
#[tokio::test]
async fn a_file_is_judged_again_under_the_guard() {
    const OPERATIONAL: &[Kind] = &[Kind::OperationalCertificate];
    let site = files_site(Some(allowing(OPERATIONAL))).await;
    let held = site.data(file(0)).await;
    let new = certificate("a-new-operational-certificate-for-the-port");
    let pause = &site.f.server.sc_ports.after_recognition;
    pause.arm();
    let write = site.put(file(0), &new);
    let closes = async {
        pause.reached().await;
        site.link.fixed.store(true, Ordering::SeqCst);
        pause.resume();
    };
    let (refused, ()) = tokio::join!(write, closes);
    assert_eq!(refused, Some(FILE_DENIED));
    assert_eq!(site.file_decisions(), [1, 0, 0, 0], "it was allowed");
    assert_eq!(site.data(file(0)).await, held);
    site.stop().await;
}

/// §6.5: a written certificate goes into effect only through an
/// activation the policy allows, which is asked with the Files that wait.
#[tokio::test]
async fn a_written_certificate_is_activated_only_with_a_decision() {
    let activations = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&activations);
    let allow = Arc::new(AtomicBool::new(false));
    let allowed = Arc::clone(&allow);
    let site = files_site(Some(policy(move |context| {
        if context.kind != Kind::Activate {
            return true;
        }
        seen.lock().unwrap().push(context.pending.clone());
        allowed.load(Ordering::SeqCst)
    })))
    .await;
    let new = certificate("a-new-issuer-certificate-for-the-port");
    assert_eq!(site.put(file(2), &new).await, None);

    assert_eq!(
        site.reinitialize(State::ACTIVATE_CHANGES).await,
        Some(DENIED)
    );
    assert!(site.pending().await);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);

    allow.store(true, Ordering::SeqCst);
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    assert!(!site.pending().await);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    assert_eq!(site.data(file(2)).await, new);
    let waiting = [Kind::IssuerCertificate(2)];
    assert_eq!(*activations.lock().unwrap(), [waiting, waiting]);
    // The link was shown all three, as the Files held them.
    let asked = site.link.asked.lock().unwrap().clone().unwrap();
    let set = asked.certificates.expect("the certificates that waited");
    assert_eq!(Some(set.operational), published().operational);
    assert_eq!(set.issuers, [published().issuers[0].clone().unwrap(), new]);
    site.stop().await;
}

/// §6.9, with a link that checks as the real one will: VALIDATE_CHANGES
/// gives the written certificates to the TLS library, and its verdict is
/// what Command_Validation_Result reads and what an activation follows.
/// A certificate of another CA for the device's own key passes the
/// File's framing, fails the validation and is not activated; the right
/// one passes both.
#[cfg(feature = "sc-tls")]
#[tokio::test]
async fn a_validation_s_verdict_is_the_tls_library_s() {
    use bacnet_encoding::constructed::sc_port::decode_health;
    use bacnet_test_pki::{Ca, Spec};
    use bacnet_transport::sc_tls::ScNodeTlsConfig;

    let (ca, other) = (Ca::new(), Ca::new());
    let leaf = ca.leaf(Spec::names(["node"]));
    let tls = ScNodeTlsConfig::from_der(vec![ca.der()], vec![leaf.der()], leaf.key().der());
    let built = Built {
        pems: ScCertificatePems {
            operational: Some(leaf.pem().into_bytes()),
            issuers: [Some(ca.pem().into_bytes()), None],
            signing_request: None,
        },
        ..Built::default()
    };
    let site = site_built(Some(policy(|_| true)), built).await;
    assert!(site.link.tls.set(tls.unwrap()).is_ok());
    let verdict = || async {
        assert_eq!(site.command(Command::VALIDATE_CHANGES).await, None);
        let read = site.read(PropertyIdentifier::COMMAND_VALIDATION_RESULT);
        let PropertyValue::ApplicationData(octets) = read.await else {
            panic!("a BACnetHealth");
        };
        let (health, _) = decode_health(&octets, 0).unwrap();
        (health.result, health.property)
    };
    let passed = ((ErrorClass::OBJECT, ErrorCode::SUCCESS), None);
    let operational = Some(PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE);
    let invalid = (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_INVALID);
    let refused = (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA);
    let zero = || PropertyValue::Unsigned(0);

    // The device's key, certified by a CA the port does not trust.
    let foreign = other.certify(leaf.key(), Spec::names(["node"]));
    assert_eq!(site.write_to(file(0), SIZE, zero()).await, None);
    assert_eq!(site.put(file(0), foreign.pem().as_bytes()).await, None);
    assert_eq!(verdict().await, (invalid, operational));
    assert_eq!(
        site.reinitialize(State::ACTIVATE_CHANGES).await,
        Some(refused)
    );
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
    assert!(site.pending().await);

    // The same certificate once its CA is an issuer of the port: the
    // takeover §6.11 names, which is why the decision is the policy's.
    assert_eq!(site.put(file(2), other.pem().as_bytes()).await, None);
    assert_eq!(verdict().await, passed);

    // And the site's own reissue, with the stranger gone again.
    let reissued = ca.certify(leaf.key(), Spec::names(["node"]));
    assert_eq!(site.write_to(file(2), SIZE, zero()).await, None);
    assert_eq!(site.write_to(file(0), SIZE, zero()).await, None);
    assert_eq!(site.put(file(0), reissued.pem().as_bytes()).await, None);
    assert_eq!(verdict().await, passed);
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    assert!(!site.pending().await);
    site.stop().await;
}

/// §6.11: what a File holds any peer reads back, so the server has its
/// TLS library parse a write before it is decided. A private key under a
/// certificate label, which the File's framing rule passes, and a
/// well-framed block that is no certificate are refused with SECURITY /
/// CERTIFICATE_MALFORMED before the policy is asked; the File stays
/// empty, nothing waits, the log says why and the record carries no
/// octet.
#[tokio::test]
async fn a_key_under_a_certificate_label_is_refused_before_the_policy_is_asked() {
    let (spy, _guard) = crate::server::warn_spy::WarnSpy::install();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let site = files_site(Some(policy(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        true
    })))
    .await;
    let key = CA.leaf(bacnet_test_pki::Spec::names(["node"])).key().pem();
    let relabelled = key.replace("PRIVATE KEY", "CERTIFICATE").into_bytes();
    assert!(bacnet_types::sc_port::is_one_pem_block(
        &relabelled,
        "CERTIFICATE"
    ));
    let text =
        b"-----BEGIN CERTIFICATE-----\nbm90IGEgY2VydGlmaWNhdGU=\n-----END CERTIFICATE-----\n";
    // Issuer slot 2 is empty: nothing but this rule refuses the write.
    assert!(site.data(file(2)).await.is_empty());
    for data in [relabelled.as_slice(), text.as_slice()] {
        assert_eq!(site.put(file(2), data).await, Some(MALFORMED));
        assert!(site.data(file(2)).await.is_empty());
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0, "the policy is not asked");
    assert_eq!(site.file_decisions(), [0; 4]);
    assert!(!site.pending().await);
    let warned = spy.warnings();
    let refusals = |warning: &&crate::server::warn_spy::Warning| {
        warning.message == "BACnet/SC port change refused"
    };
    assert_eq!(warned.iter().filter(refusals).count(), 1, "{warned:?}");
    assert!(!format!("{warned:?}").contains("BEGIN"), "{warned:?}");
    let records = site.records().await;
    assert_eq!(records.len(), 2, "{records:?}");
    for record in &records {
        assert_eq!(record.result, Some(MALFORMED));
        assert_eq!(record.target_object, Some(file(2)));
        assert!(record.target_value.is_none() && record.current_value.is_none());
    }
    // A certificate goes in.
    let issuer = bacnet_test_pki::Ca::new().pem().into_bytes();
    assert_eq!(site.put(file(2), &issuer).await, None);
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    site.stop().await;
}

/// Every AtomicWriteFile is tested for whether it names a certificate
/// File a write can change, by its leading identifier alone: the three
/// such Files of the port held match; the signing request's File,
/// another File, another object type, another tag and a short request
/// do not, and neither does anything on a server that holds no port.
#[tokio::test]
async fn the_file_test_matches_the_certificate_files_a_write_can_change() {
    let site = files_site(None).await;
    let gate = &site.f.server.sc_ports;
    let request = |object: ObjectIdentifier| stream(object, 0, b"x");
    for index in 0..3 {
        assert!(gate.names_certificate_file(&request(file(index))));
    }
    assert!(!gate.names_certificate_file(&request(file(3))));
    assert!(!gate.names_certificate_file(&request(oid(ObjectType::FILE, 9))));
    let instance = file(0).instance_number();
    let other = oid(ObjectType::NETWORK_PORT, instance);
    assert!(!gate.names_certificate_file(&request(other)));
    let named = request(file(0));
    assert!(!gate.names_certificate_file(&named[..4]));
    let mut context = named.to_vec();
    context[0] = 0x0C;
    assert!(!gate.names_certificate_file(&context));
    assert!(!gate.names_certificate_file(&[]));
    let none = crate::server::sc_port_gate::ScPortGate::default();
    assert!(!none.names_certificate_file(&named));
    site.stop().await;
}

/// What is written is measured before it is parsed: more octets than a
/// File holds are refused for their length, with nothing handed to the
/// parser, a key under a certificate label for what it is, and a
/// certificate is left to the policy. (The default AtomicWriteFile
/// budget aborts a request before the first of these, so it is asked
/// here.)
#[test]
fn a_write_is_measured_before_it_is_parsed() {
    use crate::server::sc_port_files::unfit;
    use crate::server::sc_port_gate::Answer;
    let answer = |data: &[u8]| unfit(data).map(|(answer, _)| answer);
    let bound = bacnet_types::sc_port::MAX_CERTIFICATE_PEM_OCTETS;
    assert_eq!(answer(&vec![b'x'; bound + 1]), Some(Answer::TooLong));
    assert_eq!(answer(&vec![b'x'; bound]), Some(Answer::NotACertificate));
    let key = CA.leaf(bacnet_test_pki::Spec::names(["node"])).key().pem();
    let relabelled = key.replace("PRIVATE KEY", "CERTIFICATE");
    assert_eq!(answer(relabelled.as_bytes()), Some(Answer::NotACertificate));
    assert_eq!(answer(&certificate("node")), None);
}

#[path = "sc_port_activation_tls_tests.rs"]
mod activation;
