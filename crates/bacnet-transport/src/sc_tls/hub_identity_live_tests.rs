//! The hub name check and key pins over real mutual TLS on loopback
//! (#2855): every combination of the check (on, off), the pins (none, a
//! match, a miss) and the hub's certificate (naming the dialled address or
//! not), with the typed refusals, the warning and the session's outcomes;
//! direct dials untouched by either setting; no resumption in a relaxed
//! hub configuration and none across a setting change; and a hub that
//! signs the handshake with a key other than its certificate's, refused
//! with the check off and the certificate's key pinned.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use rcgen::{CertificateParams, Issuer, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use super::super::{
    DirectAcceptConfig, DirectListener, ScHandshakeKind, ScNodeTlsConfig, TlsWebSocket,
};
use super::spki_pin;
use crate::log_capture::LogCapture;
use crate::sc::{
    ScCertificateRejection, ScConnectError, ScDisconnectCause, ScHubKeyPins, ScHubNameCheck,
    ScKeyPin, ScKeyPinOutcome, ScPeerNameOutcome, ScSignatureScheme, ScTlsFailure,
};
use crate::sc_hub::{ScHub, ScHubTlsConfig};
use bacnet_types::enums::ErrorCode;
use bacnet_types::error::Error;

struct Site {
    params: CertificateParams,
    key: KeyPair,
    ca: CertificateDer<'static>,
}

impl Site {
    fn new() -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let key = KeyPair::generate().unwrap();
        let ca = params.self_signed(&key).unwrap().der().clone();
        Self { params, key, ca }
    }

    /// A leaf for `names`, its key, and the pin of that key.
    fn identity(
        &self,
        names: &[&str],
    ) -> (CertificateDer<'static>, PrivateKeyDer<'static>, ScKeyPin) {
        let key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
            .unwrap()
            .signed_by(&key, &Issuer::from_params(&self.params, &self.key))
            .unwrap()
            .der()
            .clone();
        let pin = spki_pin(&leaf).unwrap();
        (
            leaf,
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            pin,
        )
    }

    fn node(&self) -> ScNodeTlsConfig {
        let (leaf, key, _) = self.identity(&["node"]);
        ScNodeTlsConfig::from_der(vec![self.ca.clone()], vec![leaf], key).unwrap()
    }

    /// A hub whose certificate names `names`, and the pin of its key.
    async fn hub(&self, names: &[&str]) -> (ScHub, ScKeyPin) {
        let (leaf, key, pin) = self.identity(names);
        let tls = ScHubTlsConfig::from_der(vec![self.ca.clone()], vec![leaf], key).unwrap();
        let hub = bounded(ScHub::start("127.0.0.1:0", tls, [0x10; 6], [0x10; 16]))
            .await
            .unwrap();
        (hub, pin)
    }

    /// A direct listener whose certificate names `names`.
    async fn direct(&self, names: &[&str]) -> DirectListener {
        let (leaf, key, _) = self.identity(names);
        let tls = ScNodeTlsConfig::from_der(vec![self.ca.clone()], vec![leaf], key).unwrap();
        let config =
            DirectAcceptConfig::new("127.0.0.1:0".parse().unwrap(), [0x21; 6], [0x21; 16], tls);
        bounded(DirectListener::start(config)).await.unwrap().0
    }
}

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("a loopback step took more than 10 seconds")
}

fn url(addr: SocketAddr) -> String {
    format!("wss://127.0.0.1:{}", addr.port())
}

async fn dial(hub: &ScHub, tls: ScNodeTlsConfig) -> Result<TlsWebSocket, Error> {
    bounded(TlsWebSocket::connect(&url(hub.local_addr().unwrap()), tls)).await
}

fn configured(node: &ScNodeTlsConfig, check: ScHubNameCheck, pins: &[ScKeyPin]) -> ScNodeTlsConfig {
    node.clone()
        .with_hub_name_check(check)
        .unwrap()
        .with_hub_key_pins(ScHubKeyPins::new(pins.iter().copied()).unwrap())
        .unwrap()
}

fn rejection(error: &Error) -> ScCertificateRejection {
    match ScConnectError::from_error(error).and_then(ScConnectError::tls_failure) {
        Some(ScTlsFailure::PeerCertificate(rejection)) => rejection,
        other => panic!("not a certificate refusal: {other:?} ({error})"),
    }
}

const WARNING: &str = "BACnet/SC hub 127.0.0.1:";

/// All twelve: check (on, off) x pins (none, match, miss) x the hub's
/// certificate (naming 127.0.0.1, or only another name).
#[tokio::test]
async fn every_combination_of_check_pin_and_name() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new();
    let node = site.node();
    let (named, named_pin) = site.hub(&["127.0.0.1"]).await;
    let (unnamed, unnamed_pin) = site.hub(&["hub.example"]).await;
    let (_, _, stranger_pin) = site.identity(&["127.0.0.1"]);
    let mut warnings = 0;
    for check in [ScHubNameCheck::Required, ScHubNameCheck::Off] {
        for (hub, own, names) in [(&named, named_pin, true), (&unnamed, unnamed_pin, false)] {
            for pins in [vec![], vec![stranger_pin, own], vec![stranger_pin]] {
                let case = format!("{check}, {} pins, names it: {names}", pins.len());
                let result = dial(hub, configured(&node, check, &pins)).await;
                let pinned = pins.contains(&own);
                if check == ScHubNameCheck::Required && !names {
                    // The name verdict, and the pins were never read.
                    let error = result.err().expect(&case);
                    assert_eq!(
                        rejection(&error),
                        ScCertificateRejection::NameMismatch,
                        "{case}"
                    );
                    assert!(
                        error
                            .to_string()
                            .contains("(this node's hub name check is required)"),
                        "{case}: {error}"
                    );
                } else if !pins.is_empty() && !pinned {
                    let error = result.err().expect(&case);
                    assert_eq!(
                        rejection(&error),
                        ScCertificateRejection::KeyNotPinned { presented: own },
                        "{case}"
                    );
                    assert_eq!(
                        ScDisconnectCause::from_error(&error).error_code(),
                        Some(ErrorCode::TLS_SERVER_AUTHENTICATION_FAILED)
                    );
                    // What the hub sent is kept for diagnosis.
                    let seen = ScConnectError::from_error(&error)
                        .and_then(ScConnectError::untrusted_peer_info)
                        .expect("the presented chain");
                    assert_eq!(seen.certificates().len(), 1);
                    assert!(error.to_string().contains(&own.to_string()), "{error}");
                } else {
                    let socket = result.unwrap_or_else(|error| panic!("{case}: {error}"));
                    let session = socket.peer_info().session();
                    let name = if names {
                        ScPeerNameOutcome::Matched
                    } else {
                        ScPeerNameOutcome::NotMatched
                    };
                    let pin = if pinned {
                        ScKeyPinOutcome::Matched
                    } else {
                        ScKeyPinOutcome::NoneSet
                    };
                    assert_eq!(
                        (session.peer_name(), session.key_pin()),
                        (name, pin),
                        "{case}"
                    );
                    if check == ScHubNameCheck::Off {
                        warnings += 1;
                    }
                }
                // One warning per connection made with the check off, and
                // none for a refusal or with the check on.
                assert_eq!(log.matching(WARNING).len(), warnings, "{case}");
            }
        }
    }
    assert_eq!(warnings, 4);
    let logged = log.matching(WARNING);
    assert!(
        logged
            .iter()
            .all(|event| event.level == tracing::Level::WARN)
    );
    assert!(
        logged[0].fields["message"].ends_with(
            "hub name check off; the certificate names 127.0.0.1; with no key pin set, any \
             holder of a certificate from a trusted CA who can take the hub's address could \
             pose as the hub"
        ),
        "{logged:?}"
    );
    assert!(
        logged[3].fields["message"]
            .ends_with("the certificate does not name 127.0.0.1; the hub's key matched a pin"),
        "{logged:?}"
    );
}

/// A relaxed hub configuration resumes nothing, so each connection runs
/// every check and warns; the defaults install no wrapper and resume.
#[tokio::test]
async fn a_relaxed_hub_configuration_resumes_nothing_and_the_defaults_resume() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new();
    let (hub, pin) = site.hub(&["127.0.0.1"]).await;
    let defaults = site.node();
    assert!(Arc::ptr_eq(
        &defaults.clients().hub,
        &defaults.clients().direct
    ));
    dial(&hub, defaults.clone()).await.unwrap();
    let again = dial(&hub, defaults.clone()).await.unwrap();
    assert_eq!(again.peer_info().handshake_kind(), ScHandshakeKind::Resumed);
    // Resumed: the name was checked, and the hub signed, when the session
    // began (#2904).
    assert_eq!(
        again.peer_info().session().peer_name(),
        ScPeerNameOutcome::NotObserved
    );
    assert_eq!(again.peer_info().session().peer_signature_scheme(), None);

    for (check, pins) in [
        (ScHubNameCheck::Off, vec![]),
        (ScHubNameCheck::Required, vec![pin]),
    ] {
        let relaxed = configured(&defaults, check, &pins);
        assert!(!Arc::ptr_eq(
            &relaxed.clients().hub,
            &relaxed.clients().direct
        ));
        for _ in 0..2 {
            let socket = dial(&hub, relaxed.clone()).await.unwrap();
            assert_eq!(socket.peer_info().handshake_kind(), ScHandshakeKind::Full);
            // Through the identity wrapper too, the hub's signature is seen.
            assert_eq!(
                socket.peer_info().session().peer_signature_scheme(),
                Some(ScSignatureScheme::EcdsaSecp256r1Sha256)
            );
        }
    }
    // Two connections with the check off, two warnings; none pinned only.
    assert_eq!(log.matching(WARNING).len(), 2);
}

/// A session made under one setting is never resumed under another: each
/// change is a new configuration with a new session cache.
#[tokio::test]
async fn resumption_never_crosses_a_setting_change() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new();
    let (hub, _) = site.hub(&["127.0.0.1"]).await;
    let on = site.node();
    dial(&hub, on.clone()).await.unwrap();
    let off = on.clone().with_hub_name_check(ScHubNameCheck::Off).unwrap();
    let first = dial(&hub, off.clone()).await.unwrap();
    assert_eq!(first.peer_info().handshake_kind(), ScHandshakeKind::Full);
    assert_eq!(log.matching(WARNING).len(), 1);
    let back = off.with_hub_name_check(ScHubNameCheck::Required).unwrap();
    let socket = dial(&hub, back.clone()).await.unwrap();
    assert_eq!(socket.peer_info().handshake_kind(), ScHandshakeKind::Full);
    assert_eq!(
        socket.peer_info().session().peer_name(),
        ScPeerNameOutcome::Matched
    );
    // Asking for the setting already set rebuilds nothing.
    let same = back
        .clone()
        .with_hub_name_check(ScHubNameCheck::Required)
        .unwrap();
    assert!(Arc::ptr_eq(&same.clients().hub, &back.clients().hub));
    assert_eq!(log.matching(WARNING).len(), 1);
}

/// A direct dial keeps the name check and ignores the pins, whatever the
/// hub settings, and never warns.
#[tokio::test]
async fn direct_dials_check_the_name_and_ignore_pins() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new();
    let (_, _, stranger) = site.identity(&["127.0.0.1"]);
    let relaxed = configured(&site.node(), ScHubNameCheck::Off, &[stranger]);
    let mut named = site.direct(&["127.0.0.1"]).await;
    let socket = bounded(TlsWebSocket::connect_direct(
        &url(named.local_addr()),
        relaxed.clone(),
    ))
    .await
    .unwrap();
    let session = socket.peer_info().session();
    assert_eq!(
        (session.peer_name(), session.key_pin()),
        (ScPeerNameOutcome::Matched, ScKeyPinOutcome::NoneSet)
    );
    named.stop().await;

    let mut unnamed = site.direct(&["peer.example"]).await;
    let error = bounded(TlsWebSocket::connect_direct(
        &url(unnamed.local_addr()),
        relaxed,
    ))
    .await
    .err()
    .expect("refused");
    assert_eq!(rejection(&error), ScCertificateRejection::NameMismatch);
    // No hub setting is named on a direct dial: it has none.
    assert!(!error.to_string().contains("hub name check"), "{error}");
    unnamed.stop().await;
    assert!(log.matching(WARNING).is_empty());
}

/// A server whose certificate is sound and pinned but that signs the
/// handshake with another key: the handshake signature check passes
/// through the wrapper, so the dial is refused with the check off.
#[tokio::test]
async fn a_hub_signing_with_another_key_is_refused_with_the_check_off() {
    let site = Site::new();
    let (leaf, _, pin) = site.identity(&["hub.example"]);
    let other = KeyPair::generate().unwrap();
    let other: PrivateKeyDer<'static> = PrivatePkcs8KeyDer::from(other.serialize_der()).into();
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let signer = provider.key_provider.load_private_key(other).unwrap();
    let mismatched = Arc::new(rustls::sign::CertifiedKey::new(vec![leaf], signer));
    let server = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(Mismatched(mismatched)));
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepting = tokio::spawn(async move {
        for _ in 0..2 {
            let (socket, _) = listener.accept().await.unwrap();
            let _ = acceptor.accept(socket).await;
        }
    });
    for pins in [vec![], vec![pin]] {
        let node = configured(&site.node(), ScHubNameCheck::Off, &pins);
        let error = bounded(TlsWebSocket::connect(&url(addr), node))
            .await
            .err()
            .expect("the handshake signature is refused");
        assert_eq!(
            rejection(&error),
            ScCertificateRejection::BadSignature,
            "{error}"
        );
    }
    accepting.await.unwrap();
}

#[derive(Debug)]
struct Mismatched(Arc<rustls::sign::CertifiedKey>);

impl rustls::server::ResolvesServerCert for Mismatched {
    fn resolve(
        &self,
        _: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }
}
