//! The hub identity wrapper on its own (#2855), around a scripted inner
//! verifier: which verdicts it turns into an acceptance (the two name
//! variants, with the check off, and nothing else), that it reads pins only
//! after an acceptance, and that every other call passes through. With the
//! TLS library's own verifier: `hub_identity_order_tests`. Over real TLS:
//! `hub_identity_live_tests`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::internal::msgs::codec::{Codec, Reader};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertRevocationListError, CertificateError, DigitallySignedStruct, DistinguishedName, Error,
    ExtendedKeyPurpose, OtherError, SignatureScheme,
};

use super::*;
use crate::sc::{ScHandshakeKind, ScHubKeyPins, ScHubNameCheck};

/// An inner verifier that gives the verdict it is told, counts the calls
/// that reach it, and answers every other method oddly, so a pass-through
/// shows.
#[derive(Debug)]
struct Scripted {
    verdict: Mutex<Result<(), Error>>,
    calls: AtomicUsize,
}

impl Scripted {
    fn new(verdict: Result<(), Error>) -> Arc<Self> {
        Arc::new(Self {
            verdict: Mutex::new(verdict),
            calls: AtomicUsize::new(0),
        })
    }
}

const SCHEMES: [SignatureScheme; 1] = [SignatureScheme::ED448];

fn hints() -> &'static [DistinguishedName] {
    static HINTS: std::sync::LazyLock<Vec<DistinguishedName>> =
        std::sync::LazyLock::new(|| vec![DistinguishedName::from(vec![0x30, 0x00])]);
    &HINTS
}

impl ServerCertVerifier for Scripted {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let verdict = self.verdict.lock().unwrap().clone();
        verdict.map(|()| ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("tls12 reached the stub".into()))
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("tls13 refused by the stub".into()))
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        SCHEMES.to_vec()
    }
    fn requires_raw_public_keys(&self) -> bool {
        true
    }
    fn root_hint_subjects(&self) -> Option<&[DistinguishedName]> {
        Some(hints())
    }
}

fn wrap(
    inner: &Arc<Scripted>,
    name_check: ScHubNameCheck,
    pins: ScHubKeyPins,
) -> HubIdentity<dyn ServerCertVerifier> {
    let inner: Arc<dyn ServerCertVerifier> = inner.clone();
    HubIdentity::new(HubSettings { name_check, pins }, inner)
}

/// A real certificate, so a pin check can parse its key, and its pin.
fn leaf() -> (CertificateDer<'static>, ScKeyPin) {
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["hub.example".into()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let der = cert.der().clone();
    let pin = spki_pin(&der).unwrap();
    (der, pin)
}

fn verify(
    verifier: &HubIdentity<dyn ServerCertVerifier>,
    leaf: &CertificateDer<'_>,
) -> Result<ServerCertVerified, Error> {
    verifier.verify_server_cert(
        leaf,
        &[],
        &ServerName::try_from("hub.example").unwrap(),
        &[],
        UnixTime::now(),
    )
}

/// Every certificate error the TLS library has, and other kinds of error,
/// each with whether it is one of the two name-mismatch verdicts.
#[allow(deprecated)]
fn verdicts() -> Vec<(Error, bool)> {
    let at = UnixTime::since_unix_epoch(Duration::from_secs(1_000));
    let other = || OtherError(Arc::new(std::io::Error::other("another wrapper's")));
    let certificate = [
        (CertificateError::BadEncoding, false),
        (CertificateError::Expired, false),
        (
            CertificateError::ExpiredContext {
                time: at,
                not_after: at,
            },
            false,
        ),
        (CertificateError::NotValidYet, false),
        (
            CertificateError::NotValidYetContext {
                time: at,
                not_before: at,
            },
            false,
        ),
        (CertificateError::Revoked, false),
        (CertificateError::UnhandledCriticalExtension, false),
        (CertificateError::UnknownIssuer, false),
        (CertificateError::UnknownRevocationStatus, false),
        (CertificateError::ExpiredRevocationList, false),
        (
            CertificateError::ExpiredRevocationListContext {
                time: at,
                next_update: at,
            },
            false,
        ),
        (CertificateError::BadSignature, false),
        (CertificateError::UnsupportedSignatureAlgorithm, false),
        (
            CertificateError::UnsupportedSignatureAlgorithmContext {
                signature_algorithm_id: vec![1],
                supported_algorithms: Vec::new(),
            },
            false,
        ),
        (
            CertificateError::UnsupportedSignatureAlgorithmForPublicKeyContext {
                signature_algorithm_id: vec![1],
                public_key_algorithm_id: vec![2],
            },
            false,
        ),
        (CertificateError::NotValidForName, true),
        (
            CertificateError::NotValidForNameContext {
                expected: ServerName::try_from("hub.example").unwrap(),
                presented: vec!["other.example".into()],
            },
            true,
        ),
        (CertificateError::InvalidPurpose, false),
        (
            CertificateError::InvalidPurposeContext {
                required: ExtendedKeyPurpose::ServerAuth,
                presented: vec![ExtendedKeyPurpose::ClientAuth],
            },
            false,
        ),
        (CertificateError::InvalidOcspResponse, false),
        (CertificateError::ApplicationVerificationFailure, false),
        (CertificateError::Other(other()), false),
    ];
    let mut all: Vec<(Error, bool)> = certificate
        .into_iter()
        .map(|(problem, name)| (Error::InvalidCertificate(problem), name))
        .collect();
    all.extend([
        (Error::General("general".into()), false),
        (Error::NoCertificatesPresented, false),
        (Error::UnsupportedNameType, false),
        (Error::DecryptError, false),
        (Error::FailedToGetCurrentTime, false),
        (
            Error::InvalidCertRevocationList(CertRevocationListError::BadSignature),
            false,
        ),
        (Error::Other(other()), false),
    ]);
    all
}

/// Required: every verdict passes through unchanged. Off: the two name
/// variants become an acceptance without a match, and every other verdict
/// passes through unchanged.
#[test]
fn only_the_two_name_verdicts_are_accepted_and_only_with_the_check_off() {
    let (der, _) = leaf();
    let mut accepted = 0;
    for (verdict, is_name) in verdicts() {
        for check in [ScHubNameCheck::Required, ScHubNameCheck::Off] {
            let inner = Scripted::new(Err(verdict.clone()));
            let result = verify(&wrap(&inner, check, ScHubKeyPins::default()), &der);
            assert_eq!(inner.calls.load(Ordering::Relaxed), 1);
            if is_name && check == ScHubNameCheck::Off {
                assert!(result.is_ok(), "{verdict:?} was refused with the check off");
                accepted += 1;
            } else {
                // `Other` never compares equal, so the debug forms are.
                let refused = result.expect_err("an acceptance");
                assert_eq!(format!("{refused:?}"), format!("{verdict:?}"));
            }
        }
    }
    assert_eq!(accepted, 2);
    // The library's acceptance is the name's match, under either setting.
    for check in [ScHubNameCheck::Required, ScHubNameCheck::Off] {
        let inner = Scripted::new(Ok(()));
        assert!(verify(&wrap(&inner, check, ScHubKeyPins::default()), &der).is_ok());
    }
}

fn not_pinned(result: Result<ServerCertVerified, Error>) -> NotPinned {
    let Err(Error::InvalidCertificate(problem)) = &result else {
        panic!("not a certificate refusal: {result:?}");
    };
    of_certificate_error(problem).expect("the pin refusal")
}

/// Pins are read on every acceptance, with or without a match, and only
/// then: a refusal of the name with the check on gives the name verdict
/// even for a leaf the pin check could not parse.
#[test]
fn pins_follow_every_acceptance_and_nothing_else() {
    let (der, ours) = leaf();
    let (_, theirs) = leaf();
    let miss = || ScHubKeyPins::new([theirs]).unwrap();
    let hit = || ScHubKeyPins::new([theirs, ours]).unwrap();
    let name_miss = || Err(Error::InvalidCertificate(CertificateError::NotValidForName));
    for (verdict, check) in [
        (Ok(()), ScHubNameCheck::Required),
        (Ok(()), ScHubNameCheck::Off),
        (name_miss(), ScHubNameCheck::Off),
    ] {
        let refused = not_pinned(verify(
            &wrap(&Scripted::new(verdict.clone()), check, miss()),
            &der,
        ));
        assert_eq!(
            refused,
            NotPinned {
                presented: ours,
                pins: 1
            }
        );
        assert!(verify(&wrap(&Scripted::new(verdict), check, hit()), &der).is_ok());
    }
    // The name refused with the check on: the pins are never read, so a
    // leaf they could not parse still gets the name verdict.
    let garbage = CertificateDer::from(vec![0x30, 0x00]);
    let inner = Scripted::new(name_miss());
    let refused = verify(&wrap(&inner, ScHubNameCheck::Required, miss()), &garbage);
    assert_eq!(refused.unwrap_err(), name_miss().unwrap_err());
    // A chain fault with the check off is the fault, pinned or not.
    let inner = Scripted::new(Err(Error::InvalidCertificate(
        CertificateError::UnknownIssuer,
    )));
    let refused = verify(&wrap(&inner, ScHubNameCheck::Off, hit()), &der);
    assert_eq!(
        refused.unwrap_err(),
        Error::InvalidCertificate(CertificateError::UnknownIssuer)
    );
}

/// The refusal reads back typed, with the sentence, and is answered with
/// certificate_unknown like the chain count's.
#[test]
fn the_pin_refusal_reads_back_typed() {
    let (der, ours) = leaf();
    let (_, theirs) = leaf();
    let pins = ScHubKeyPins::new([theirs]).unwrap();
    let error = verify(
        &wrap(&Scripted::new(Ok(())), ScHubNameCheck::Required, pins),
        &der,
    )
    .unwrap_err();
    let Error::InvalidCertificate(problem) = &error else {
        unreachable!()
    };
    assert_eq!(
        rustls::AlertDescription::from(problem.clone()),
        rustls::AlertDescription::CertificateUnknown
    );
    let io = std::io::Error::new(std::io::ErrorKind::InvalidData, error);
    let tls = super::super::tls_failure::classify(&io);
    assert_eq!(
        tls,
        Some(crate::sc::ScTlsFailure::PeerCertificate(
            crate::sc::ScCertificateRejection::KeyNotPinned { presented: ours }
        ))
    );
    assert_eq!(refusal(&io).map(|refused| refused.presented), Some(ours));
    assert_eq!(super::super::chain_limit::refusal(&io), None);
    let detail = super::super::tls_failure::dial_detail(tls, &io, Some(ScHubNameCheck::Off));
    assert_eq!(
        detail,
        format!(
            "the hub's certificate passed every other check, but its key ({ours}) matches none \
             of this node's 1 hub key pins"
        )
    );
    // The name verdict on a hub dial names the setting; on a direct dial,
    // which has none, it is the library's text.
    let name = std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        Error::InvalidCertificate(CertificateError::NotValidForName),
    );
    let tls = super::super::tls_failure::classify(&name);
    let hub = super::super::tls_failure::dial_detail(tls, &name, Some(ScHubNameCheck::Required));
    assert!(
        hub.ends_with("(this node's hub name check is required)"),
        "{hub}"
    );
    assert_eq!(
        super::super::tls_failure::dial_detail(tls, &name, None),
        name.to_string()
    );
}

/// The handshake signature check and every other method pass straight
/// through, whatever the settings: an inner verifier that refuses the
/// signature still refuses it with the check off and pins set.
#[test]
fn every_other_call_passes_through() {
    let (der, ours) = leaf();
    for (check, pins) in [
        (ScHubNameCheck::Off, ScHubKeyPins::default()),
        (ScHubNameCheck::Off, ScHubKeyPins::new([ours]).unwrap()),
        (ScHubNameCheck::Required, ScHubKeyPins::new([ours]).unwrap()),
    ] {
        let verifier = wrap(&Scripted::new(Ok(())), check, pins);
        // The library builds this only from the wire: an Ed25519 scheme and
        // a 64-byte signature, read as a peer's message would be.
        let mut wire = vec![0x08, 0x07, 0x00, 0x40];
        wire.extend([0; 64]);
        let dss = <DigitallySignedStruct as Codec>::read(&mut Reader::init(&wire)).unwrap();
        assert_eq!(
            verifier
                .verify_tls13_signature(b"message", &der, &dss)
                .unwrap_err(),
            Error::General("tls13 refused by the stub".into())
        );
        assert_eq!(
            verifier
                .verify_tls12_signature(b"message", &der, &dss)
                .unwrap_err(),
            Error::General("tls12 reached the stub".into())
        );
        assert_eq!(verifier.supported_verify_schemes(), SCHEMES);
        assert!(verifier.requires_raw_public_keys());
        // The same slice, not a copy: the wrapper answers with the inner's.
        assert_eq!(
            verifier.root_hint_subjects().map(<[_]>::as_ptr),
            Some(hints().as_ptr())
        );
    }
}

/// What the wrapper accepted is left in the attempt's capture, and only
/// there; a refusal leaves nothing.
#[tokio::test]
async fn the_acceptance_is_left_in_the_attempt() {
    let (der, ours) = leaf();
    let name_miss = || Err(Error::InvalidCertificate(CertificateError::NotValidForName));
    let pins = || ScHubKeyPins::new([ours]).unwrap();
    let cases = [
        (
            Ok(()),
            ScHubKeyPins::default(),
            ScPeerNameOutcome::Matched,
            ScKeyPinOutcome::NoneSet,
        ),
        (
            Ok(()),
            pins(),
            ScPeerNameOutcome::Matched,
            ScKeyPinOutcome::Matched,
        ),
        (
            name_miss(),
            ScHubKeyPins::default(),
            ScPeerNameOutcome::NotMatched,
            ScKeyPinOutcome::NoneSet,
        ),
        (
            name_miss(),
            pins(),
            ScPeerNameOutcome::NotMatched,
            ScKeyPinOutcome::Matched,
        ),
    ];
    for (verdict, pins, name, pin) in cases {
        let verifier = wrap(&Scripted::new(verdict), ScHubNameCheck::Off, pins);
        let (result, attempt) =
            super::super::attempt_capture::capture(async { verify(&verifier, &der) }).await;
        assert!(result.is_ok());
        assert_eq!(attempt.identity, Some(Accepted { name, pin }));
    }
    let inner = Scripted::new(Err(Error::InvalidCertificate(
        CertificateError::UnknownIssuer,
    )));
    let verifier = wrap(&inner, ScHubNameCheck::Off, ScHubKeyPins::default());
    let (result, attempt) =
        super::super::attempt_capture::capture(async { verify(&verifier, &der) }).await;
    assert!(result.is_err());
    assert_eq!(attempt.identity, None);
}

#[test]
fn a_dialled_session_reports_what_its_verifier_showed() {
    use ScHandshakeKind::{Full, Resumed, Unknown};
    let off = Accepted {
        name: ScPeerNameOutcome::NotMatched,
        pin: ScKeyPinOutcome::Matched,
    };
    let (matched, none) = (ScPeerNameOutcome::Matched, ScKeyPinOutcome::NoneSet);
    let unobserved = ScPeerNameOutcome::NotObserved;
    let pins = ScHubKeyPins::new([ScKeyPin::from_sha256([7; 32])]).unwrap();
    let relaxed = HubSettings {
        name_check: ScHubNameCheck::Off,
        pins: ScHubKeyPins::default(),
    };
    let pinned = HubSettings {
        name_check: ScHubNameCheck::Required,
        pins,
    };
    let defaults = HubSettings::default();
    // The wrapper's record, whenever there is one.
    assert_eq!(
        dialled(Some(&relaxed), Some(off), Full),
        (off.name, off.pin)
    );
    // The library's verifier alone, on a direct dial or a hub dial with the
    // default settings: a full handshake matched the name.
    for hub in [None, Some(&defaults)] {
        assert_eq!(dialled(hub, None, Full), (matched, none));
        for handshake in [Resumed, Unknown] {
            assert_eq!(dialled(hub, None, handshake), (unobserved, none));
        }
    }
    // A wrapped dial without a record is never read as a match, and its pin
    // outcome follows the settings: never "none set" while pins are set.
    assert_eq!(dialled(Some(&relaxed), None, Full), (unobserved, none));
    for name_check in [ScHubNameCheck::Required, ScHubNameCheck::Off] {
        let hub = HubSettings {
            name_check,
            ..pinned.clone()
        };
        assert_eq!(
            dialled(Some(&hub), None, Full),
            (unobserved, ScKeyPinOutcome::Matched)
        );
    }
}

#[test]
fn the_warning_says_what_the_connection_showed_and_what_no_pin_allows() {
    let warn = |name, pin| unchecked_warning("hub.example:443", "hub.example", name, pin);
    let prefix = "BACnet/SC hub hub.example:443: hub name check off; ";
    let unpinned = "with no key pin set, any holder of a certificate from a trusted CA who can \
                    take the hub's address could pose as the hub";
    assert_eq!(
        warn(ScPeerNameOutcome::NotMatched, ScKeyPinOutcome::NoneSet),
        format!("{prefix}the certificate does not name hub.example; {unpinned}")
    );
    assert_eq!(
        warn(ScPeerNameOutcome::Matched, ScKeyPinOutcome::NoneSet),
        format!("{prefix}the certificate names hub.example; {unpinned}")
    );
    assert_eq!(
        warn(ScPeerNameOutcome::NotMatched, ScKeyPinOutcome::Matched),
        format!("{prefix}the certificate does not name hub.example; the hub's key matched a pin")
    );
    assert_eq!(
        warn(ScPeerNameOutcome::NotObserved, ScKeyPinOutcome::NoneSet),
        format!("{prefix}resumed session, checked when it began; {unpinned}")
    );
}
