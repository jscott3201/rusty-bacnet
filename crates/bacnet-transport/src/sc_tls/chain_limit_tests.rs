//! The peer chain limit's wrapper on its own (#2891): it counts, refuses
//! over the limit without calling the wrapped verifier, and passes every
//! other call through untouched. Over real TLS: `chain_limit_live_tests`.

use std::sync::atomic::{AtomicUsize, Ordering};

use rustls::AlertDescription;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};

use super::*;
use crate::sc::{ScCertificateRejection, ScTlsFailure};

/// A verifier that accepts every chain and counts the calls that reach it;
/// its other answers are odd on purpose, so a pass-through shows.
#[derive(Debug, Default)]
struct Stub {
    calls: AtomicUsize,
}

impl Stub {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }
}

const SCHEMES: [SignatureScheme; 1] = [SignatureScheme::ED448];

/// The stub's root hints, in both roles: neither trait's default.
fn hints() -> &'static [DistinguishedName] {
    static HINTS: std::sync::LazyLock<Vec<DistinguishedName>> =
        std::sync::LazyLock::new(|| vec![DistinguishedName::from(vec![0x30, 0x00])]);
    &HINTS
}

impl ServerCertVerifier for Stub {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(ServerCertVerified::assertion())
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
        Err(Error::General("tls13 reached the stub".into()))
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

/// Each answer differs from the trait's default, and the two client-auth
/// answers from each other, since the default of the second reads the
/// first: a call the wrapper does not pass through shows.
impl ClientCertVerifier for Stub {
    fn offer_client_auth(&self) -> bool {
        false
    }
    fn client_auth_mandatory(&self) -> bool {
        true
    }
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        hints()
    }
    fn verify_client_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(ClientCertVerified::assertion())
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
        Err(Error::General("tls13 reached the stub".into()))
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        SCHEMES.to_vec()
    }
    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

fn limit(count: usize) -> ScPeerChainLimit {
    ScPeerChainLimit::new(count).unwrap()
}

/// A leaf and `extra` certificates after it. Never parsed: the wrapper only
/// counts, and the stub reads nothing.
fn chain(extra: usize) -> (CertificateDer<'static>, Vec<CertificateDer<'static>>) {
    let cert = |n: usize| CertificateDer::from(vec![0x30, 0x01, n as u8]);
    (cert(0), (1..=extra).map(cert).collect())
}

fn refused(result: Result<(), Error>) -> TooManyCertificates {
    match result {
        Err(Error::InvalidCertificate(problem)) => {
            of_certificate_error(&problem).expect("the wrapper's own refusal")
        }
        other => panic!("not refused for its length: {other:?}"),
    }
}

/// Both roles, every limit at its edge: the chain of exactly the limit
/// reaches the wrapped verifier, one more never does. An off-by-one in the
/// count fails one side of each pair.
#[test]
fn a_chain_of_the_limit_is_verified_and_one_more_is_refused_unverified() {
    for count in [1, 2, 4, 15, 16] {
        let stub = Arc::new(Stub::default());
        let server: ChainLimited<dyn ServerCertVerifier> =
            ChainLimited::new(limit(count), stub.clone() as _);
        let client: ChainLimited<dyn ClientCertVerifier> =
            ChainLimited::new(limit(count), stub.clone() as _);
        let name = ServerName::try_from("hub.example").unwrap();
        let now = UnixTime::now();
        let as_client = |(leaf, rest): (CertificateDer<'_>, Vec<CertificateDer<'_>>)| {
            server
                .verify_server_cert(&leaf, &rest, &name, &[], now)
                .map(drop)
        };
        let as_server = |(leaf, rest): (CertificateDer<'_>, Vec<CertificateDer<'_>>)| {
            client.verify_client_cert(&leaf, &rest, now).map(drop)
        };

        as_client(chain(count - 1)).unwrap();
        as_server(chain(count - 1)).unwrap();
        assert_eq!(stub.calls(), 2, "limit {count}: within it, verified");

        for side in [as_client(chain(count)), as_server(chain(count))] {
            let refusal = refused(side);
            assert_eq!(refusal.presented, count + 1);
            assert_eq!(refusal.limit, limit(count));
        }
        assert_eq!(stub.calls(), 2, "limit {count}: over it, never verified");
    }
}

#[test]
fn every_other_call_passes_through_unchanged() {
    let stub = Arc::new(Stub::default());
    let server: ChainLimited<dyn ServerCertVerifier> =
        ChainLimited::new(ScPeerChainLimit::default(), stub.clone() as _);
    let client: ChainLimited<dyn ClientCertVerifier> =
        ChainLimited::new(ScPeerChainLimit::default(), stub as _);
    // Built through the library's (hidden) codec: its constructor is private.
    let dss = <DigitallySignedStruct as rustls::internal::msgs::codec::Codec>::read_bytes(&[
        0x08, 0x08, 0x00, 0x03, 1, 2, 3,
    ])
    .unwrap();
    let cert = CertificateDer::from(vec![0x30]);
    let reached = |result: Result<HandshakeSignatureValid, Error>, what: &str| {
        assert!(
            matches!(result, Err(Error::General(text)) if text == format!("{what} reached the stub")),
            "{what}"
        );
    };
    reached(server.verify_tls12_signature(b"m", &cert, &dss), "tls12");
    reached(server.verify_tls13_signature(b"m", &cert, &dss), "tls13");
    reached(client.verify_tls12_signature(b"m", &cert, &dss), "tls12");
    reached(client.verify_tls13_signature(b"m", &cert, &dss), "tls13");
    assert_eq!(server.supported_verify_schemes(), SCHEMES);
    assert_eq!(client.supported_verify_schemes(), SCHEMES);
    assert!(server.requires_raw_public_keys() && client.requires_raw_public_keys());
    // The stub's own slice, not a copy or a default.
    let server_hints = ServerCertVerifier::root_hint_subjects(&server);
    assert!(server_hints.is_some_and(|hints_seen| std::ptr::eq(hints_seen, hints())));
    let client_hints = ClientCertVerifier::root_hint_subjects(&client);
    assert!(std::ptr::eq(client_hints, hints()));
    // Whether a certificate is asked for, and whether it must come, are
    // the wrapped verifier's answers: the stub's differ from the defaults.
    assert!(!client.offer_client_auth());
    assert!(client.client_auth_mandatory());
}

/// The refusal comes back typed on each side: from the TLS stream's I/O
/// error on the accepting side, and as the dial's certificate rejection.
/// The library answers it with certificate_unknown. Another "other"
/// certificate error stays `Other`.
#[test]
fn the_refusal_is_read_back_typed_and_nothing_else_is_taken_for_it() {
    let refusal = refused(count(limit(4), &chain(5).1));
    assert_eq!(
        refusal.to_string(),
        "the peer presented 6 certificates, more than this end's limit of 4; \
         refused on the count, before any was checked"
    );
    let Err(error) = count(limit(4), &chain(5).1) else {
        unreachable!()
    };
    let Error::InvalidCertificate(problem) = &error else {
        unreachable!()
    };
    assert_eq!(
        AlertDescription::from(problem.clone()),
        AlertDescription::CertificateUnknown
    );
    let io = io::Error::new(io::ErrorKind::InvalidData, error);
    assert_eq!(super::refusal(&io), Some(refusal));
    let tls = super::super::tls_failure::classify(&io);
    assert_eq!(
        tls,
        Some(ScTlsFailure::PeerCertificate(
            ScCertificateRejection::TooManyCertificates {
                presented: 6,
                limit: limit(4),
            }
        ))
    );
    // The dial's message is the sentence, not the library's raw value.
    for hub in [None, Some(crate::sc::ScHubNameCheck::Required)] {
        let detail = super::super::tls_failure::dial_detail(tls, &io, hub, None);
        assert_eq!(detail, refusal.to_string());
    }

    let other = io::Error::new(
        io::ErrorKind::InvalidData,
        Error::InvalidCertificate(CertificateError::Other(OtherError(Arc::new(
            io::Error::other("someone else's"),
        )))),
    );
    assert_eq!(super::refusal(&other), None);
    assert_eq!(
        super::super::tls_failure::classify(&other),
        Some(ScTlsFailure::PeerCertificate(ScCertificateRejection::Other))
    );
    let plain = io::Error::new(io::ErrorKind::InvalidData, Error::DecryptError);
    assert_eq!(super::refusal(&plain), None);
}
