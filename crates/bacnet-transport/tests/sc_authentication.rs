//! The BACnet/SC authentication policy over real mutual TLS on loopback
//! (#2872): ML-DSA sites under both policies, node to hub and node to node,
//! with resumption; a mixed site refused in both directions, typed and
//! counted; and peers that try to get a classical or ML-DSA-44 credential
//! past an `ml-dsa-required` end, some of them by signing with a scheme
//! that end never offered.
#![cfg(feature = "sc-tls")]

#[path = "support/sc_kx.rs"]
mod sc_kx;

use std::net::SocketAddr;
use std::sync::Arc;

use bacnet_test_pki::{Ca, Leaf, Spec};
use bacnet_test_support::wait_until;
use bacnet_transport::sc::{
    ScAuthenticationCertificateFault as Fault, ScAuthenticationFailure as Failure,
    ScAuthenticationPolicy as Policy, ScConnectError, ScDisconnectCause, ScKeyExchangePolicy as Kx,
    ScPeerChainLimit, ScTlsAlert, ScTlsFailure, WebSocketPort,
};
use bacnet_transport::sc_hub::{ScHub, ScHubTlsConfig};
use bacnet_transport::sc_tls::{
    DirectAcceptConfig, DirectListener, ScHandshakeKind, ScNodeTlsConfig, TlsWebSocket,
};
use bacnet_types::enums::ErrorCode;
use bacnet_types::error::Error;
use rustls::client::ResolvesClientCert;
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::{CertificateDer, SubjectPublicKeyInfoDer};
use rustls::sign::{CertifiedKey, Signer, SigningKey, SingleCertAndKey};
use rustls::{RootCertStore, SignatureAlgorithm, SignatureScheme};
use sc_kx::{KeyAlg, Seen, bounded, dial, kx, raw_dial, serve_raw, start_hub, upgrade, url};

/// One CA with a key of `keys`, and what it issues.
struct Pki {
    ca: Ca,
    keys: KeyAlg,
}

impl Pki {
    fn new(keys: KeyAlg) -> Self {
        Self {
            ca: Ca::root(Spec::new().key(keys)),
            keys,
        }
    }

    fn der(&self) -> CertificateDer<'static> {
        self.ca.der()
    }

    fn leaf_with(&self, keys: KeyAlg) -> Leaf {
        self.ca
            .leaf(Spec::names(["localhost", "127.0.0.1"]).key(keys))
    }

    fn leaf(&self) -> Leaf {
        self.leaf_with(self.keys)
    }

    fn node(&self) -> ScNodeTlsConfig {
        node(&[self.der()], &self.leaf())
    }

    fn hub(&self) -> ScHubTlsConfig {
        hub(&[self.der()], &self.leaf())
    }
}

fn node(trust: &[CertificateDer<'static>], leaf: &Leaf) -> ScNodeTlsConfig {
    ScNodeTlsConfig::from_der(trust.to_vec(), leaf.chain(), leaf.key().der()).unwrap()
}

fn hub(trust: &[CertificateDer<'static>], leaf: &Leaf) -> ScHubTlsConfig {
    ScHubTlsConfig::from_der(trust.to_vec(), leaf.chain(), leaf.key().der()).unwrap()
}

/// `hybrid-required` and then `ml-dsa-required`: the order the pairing asks.
fn required(node: ScNodeTlsConfig) -> ScNodeTlsConfig {
    node.with_key_exchange_policy(Kx::HybridRequired)
        .unwrap()
        .with_authentication_policy(Policy::MlDsaRequired)
        .unwrap()
}

fn required_hub(hub: ScHubTlsConfig) -> ScHubTlsConfig {
    hub.with_key_exchange_policy(Kx::HybridRequired)
        .unwrap()
        .with_authentication_policy(Policy::MlDsaRequired)
        .unwrap()
}

fn under(node: ScNodeTlsConfig, policy: Policy) -> ScNodeTlsConfig {
    match policy {
        Policy::MlDsaRequired => required(node),
        _ => node,
    }
}

/// The typed authentication failure a refused dial carries.
fn failure(error: &Error) -> Failure {
    match ScConnectError::from_error(error) {
        Some(ScConnectError::WebSocket {
            tls: Some(ScTlsFailure::Authentication(failure)),
            ..
        }) => *failure,
        other => panic!("not an authentication failure: {other:?} ({error})"),
    }
}

async fn refusals(hub: &ScHub) -> u64 {
    hub.status().await.outcomes.authentication_refusals
}

/// The hub has let go of every connection, with `count` refusals counted.
async fn refused(hub: &ScHub, count: u64) {
    wait_until("the hub counts the refusal", || async {
        let status = hub.status().await;
        status.handshake_count == 0 && status.outcomes.authentication_refusals == count
    })
    .await;
    assert_eq!(hub.status().await.client_count, 0);
}

async fn direct_listener(tls: ScNodeTlsConfig) -> DirectListener {
    let config =
        DirectAcceptConfig::new("127.0.0.1:0".parse().unwrap(), [0x21; 6], [0x21; 16], tls);
    bounded(DirectListener::start(config)).await.unwrap().0
}

async fn dial_direct(addr: SocketAddr, tls: ScNodeTlsConfig) -> Result<TlsWebSocket, Error> {
    bounded(TlsWebSocket::connect_direct(&url(addr), tls)).await
}

fn kind(ws: &TlsWebSocket) -> ScHandshakeKind {
    ws.peer_info().handshake_kind()
}

fn policy_of(ws: &TlsWebSocket) -> Policy {
    let link = ws.link_tls().unwrap();
    link.session().unwrap().authentication_policy()
}

/// An ML-DSA site at either level runs under the default policy and under
/// `ml-dsa-required`, node to hub and node to node, and a second dial
/// resumes: the policy does not cost a site its resumption.
#[tokio::test]
async fn an_ml_dsa_site_connects_and_resumes_under_both_policies() {
    for keys in [KeyAlg::MlDsa65, KeyAlg::MlDsa87] {
        let site = Pki::new(keys);
        for policy in [Policy::AnySupported, Policy::MlDsaRequired] {
            let context = format!("{keys:?} under {policy}");
            let hub_tls = match policy {
                Policy::MlDsaRequired => required_hub(site.hub()),
                _ => site.hub(),
            };
            let hub = start_hub(hub_tls).await;
            assert_eq!(hub.status().await.authentication_policy, policy);
            let addr = hub.local_addr().unwrap();
            let member = under(site.node(), policy);
            let first = dial(addr, member.clone()).await.unwrap();
            assert_eq!(kind(&first), ScHandshakeKind::Full, "{context}");
            assert_eq!(policy_of(&first), policy, "{context}");
            let second = dial(addr, member.clone()).await.unwrap();
            assert_eq!(kind(&second), ScHandshakeKind::Resumed, "{context}");
            assert_eq!(policy_of(&second), policy, "{context}");
            assert_eq!(refusals(&hub).await, 0, "{context}");

            // Node to node: the listener follows the node's configuration.
            let mut listener = direct_listener(under(site.node(), policy)).await;
            let first = dial_direct(listener.local_addr(), member.clone())
                .await
                .unwrap();
            assert_eq!(kind(&first), ScHandshakeKind::Full, "{context}");
            let second = dial_direct(listener.local_addr(), member).await.unwrap();
            assert_eq!(kind(&second), ScHandshakeKind::Resumed, "{context}");
            assert_eq!(policy_of(&second), policy, "{context}");
            listener.stop().await;
        }
    }
}

/// A session made under the default policy is not offered once the node is
/// rebuilt under `ml-dsa-required`: the first dial after the switch is a
/// full handshake, and it is verified under the new policy.
#[tokio::test]
async fn no_session_is_resumed_across_a_change_of_policy() {
    let site = Pki::new(KeyAlg::MlDsa65);
    let hub = start_hub(site.hub()).await;
    let addr = hub.local_addr().unwrap();
    let member = site.node();
    assert_eq!(
        kind(&dial(addr, member.clone()).await.unwrap()),
        ScHandshakeKind::Full
    );
    assert_eq!(
        kind(&dial(addr, member.clone()).await.unwrap()),
        ScHandshakeKind::Resumed
    );
    let switched = required(member.clone());
    let after = dial(addr, switched.clone()).await.unwrap();
    assert_eq!(kind(&after), ScHandshakeKind::Full);
    assert_eq!(policy_of(&after), Policy::MlDsaRequired);
    // And back again.
    let back = switched
        .with_authentication_policy(Policy::AnySupported)
        .unwrap();
    assert_eq!(
        kind(&dial(addr, back).await.unwrap()),
        ScHandshakeKind::Full
    );
}

/// A mixed site, first direction: an `ml-dsa-required` node dials a hub
/// with a classical certificate. The hub has no key for either scheme the
/// node offers and ends the handshake before it sends a certificate. The
/// node's verdict names both of its policies, because a hub with no hybrid
/// group sends the same alert; the hub counts a refusal too.
#[tokio::test]
async fn a_required_node_refuses_a_classical_hub_and_names_both_policies() {
    let site = Pki::new(KeyAlg::MlDsa65);
    let classical = Pki::new(KeyAlg::P256);
    // The rollover bundle on the hub: it trusts both issuers.
    let hub = start_hub(hub(&[classical.der(), site.der()], &classical.leaf())).await;
    let addr = hub.local_addr().unwrap();
    let member = required(site.node());
    for attempt in 1..=2 {
        // Twice: a refusal changes nothing about the next dial.
        let error = dial(addr, member.clone()).await.err().expect("refused");
        let failure = failure(&error);
        assert!(
            matches!(
                failure,
                Failure::RefusedOffer {
                    policy: Policy::MlDsaRequired,
                    key_exchange_policy: Kx::HybridRequired,
                    ..
                }
            ),
            "{failure:?}"
        );
        assert_eq!(failure.policy(), Policy::MlDsaRequired);
        let text = error.to_string();
        assert!(
            text.contains("ml-dsa-required") && text.contains("hybrid-required"),
            "{text}"
        );
        assert_eq!(
            ScDisconnectCause::from_error(&error).error_code(),
            Some(ErrorCode::TLS_ERROR)
        );
        refused(&hub, attempt).await;
    }
    // The same hub still serves a default node of either site.
    assert!(dial(addr, site.node()).await.is_err());
    let both = node(&[classical.der(), site.der()], &site.leaf());
    dial(addr, both).await.unwrap();
}

/// A mixed site, the other direction: a classical node dials an
/// `ml-dsa-required` hub. The hub asks for an ML-DSA signature; the node's
/// key makes none, so it presents no certificate and the hub refuses it,
/// counted, before any WebSocket upgrade.
#[tokio::test]
async fn a_required_hub_refuses_a_classical_node_and_counts_it() {
    let site = Pki::new(KeyAlg::MlDsa87);
    let classical = Pki::new(KeyAlg::P256);
    let hub = start_hub(required_hub(site.hub())).await;
    let addr = hub.local_addr().unwrap();
    // The classical node trusts both issuers and offers the hybrid groups.
    let outsider = node(&[classical.der(), site.der()], &classical.leaf());
    for attempt in 1..=2 {
        let error = dial(addr, outsider.clone()).await.err().expect("refused");
        // The node's own handshake was over before the hub judged it; what
        // it is told is the hub's alert for a missing certificate.
        let typed = ScConnectError::from_error(&error).expect("typed");
        assert!(
            matches!(
                typed,
                ScConnectError::WebSocket {
                    tls: Some(ScTlsFailure::AlertReceived(ScTlsAlert::CertificateRequired)),
                    ..
                }
            ),
            "{typed:?}"
        );
        refused(&hub, attempt).await;
    }
    // An ML-DSA-65 node of the same CA is served: the two levels mix.
    let member = required(node(&[site.der()], &site.leaf_with(KeyAlg::MlDsa65)));
    dial(addr, member).await.unwrap();
    assert_eq!(refusals(&hub).await, 2);
}

/// The same two directions node to node, through the direct listener.
#[tokio::test]
async fn direct_connections_refuse_a_classical_peer_in_both_directions() {
    let site = Pki::new(KeyAlg::MlDsa65);
    let classical = Pki::new(KeyAlg::P256);
    let trust = [classical.der(), site.der()];
    let outsider = node(&trust, &classical.leaf());
    let member = required(site.node());

    // A required dialer, a classical listener.
    let mut listener = direct_listener(outsider.clone()).await;
    let error = dial_direct(listener.local_addr(), member.clone())
        .await
        .err()
        .expect("refused");
    assert!(
        matches!(failure(&error), Failure::RefusedOffer { .. }),
        "{error}"
    );
    listener.stop().await;

    // A required listener, and a dialer with a classical leaf that the
    // listener's own ML-DSA CA issued: the CA is trusted, so only the
    // policy stands between this dialer and a connection. The listener
    // asks for an ML-DSA signature, the dialer's key makes none, and what
    // the dialer is told is the alert for a missing certificate.
    let mut listener = direct_listener(member.clone()).await;
    let insider = node(&[site.der()], &site.leaf_with(KeyAlg::P256));
    let error = dial_direct(listener.local_addr(), insider)
        .await
        .err()
        .expect("refused");
    let typed = ScConnectError::from_error(&error).expect("typed");
    assert!(
        matches!(
            typed,
            ScConnectError::WebSocket {
                tls: Some(ScTlsFailure::AlertReceived(ScTlsAlert::CertificateRequired)),
                ..
            }
        ),
        "{typed:?}"
    );
    // A dialer from the classical CA is refused as well.
    dial_direct(listener.local_addr(), outsider)
        .await
        .err()
        .expect("refused");
    let served = dial_direct(listener.local_addr(), member).await.unwrap();
    assert_eq!(policy_of(&served), Policy::MlDsaRequired);
    listener.stop().await;
}

/// A signing key that signs with `scheme` whatever the peer offered: what
/// a peer does that ignores the list an `ml-dsa-required` end sent.
#[derive(Debug)]
struct Forced {
    key: Arc<dyn SigningKey>,
    scheme: SignatureScheme,
}

impl SigningKey for Forced {
    fn choose_scheme(&self, _offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        self.key.choose_scheme(&[self.scheme])
    }

    fn public_key(&self) -> Option<SubjectPublicKeyInfoDer<'_>> {
        self.key.public_key()
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        self.key.algorithm()
    }
}

/// `leaf`'s credential, signing with `forced` if given and by the offered
/// list otherwise.
fn credential(leaf: &Leaf, forced: Option<SignatureScheme>) -> Arc<CertifiedKey> {
    let key = default_provider()
        .key_provider
        .load_private_key(leaf.key().der())
        .unwrap();
    let key: Arc<dyn SigningKey> = match forced {
        Some(scheme) => Arc::new(Forced { key, scheme }),
        None => key,
    };
    Arc::new(CertifiedKey::new(leaf.chain(), key))
}

fn roots(trust: &[CertificateDer<'static>]) -> Arc<RootCertStore> {
    let mut roots = RootCertStore::empty();
    for anchor in trust {
        roots.add(anchor.clone()).unwrap();
    }
    Arc::new(roots)
}

/// A plain rustls server with the library's whole algorithm list.
fn raw_server(
    trust: &[CertificateDer<'static>],
    credential: Arc<CertifiedKey>,
) -> Arc<rustls::ServerConfig> {
    let provider = sc_kx::provider(vec![kx::X25519MLKEM768, kx::X25519]);
    let verifier =
        rustls::server::WebPkiClientVerifier::builder_with_provider(roots(trust), provider.clone())
            .build()
            .unwrap();
    Arc::new(
        rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_client_cert_verifier(verifier)
            .with_cert_resolver(Arc::new(SingleCertAndKey::from(credential))),
    )
}

/// A client credential presented whatever the server asked for.
#[derive(Debug)]
struct Always(Arc<CertifiedKey>);

impl ResolvesClientCert for Always {
    fn resolve(&self, _hints: &[&[u8]], _schemes: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }

    fn has_certs(&self) -> bool {
        true
    }
}

/// A plain rustls client with the library's whole algorithm list.
fn raw_client(
    trust: &[CertificateDer<'static>],
    credential: Arc<CertifiedKey>,
) -> Arc<rustls::ClientConfig> {
    let provider = sc_kx::provider(vec![kx::X25519MLKEM768, kx::X25519]);
    Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots(trust))
            .with_client_cert_resolver(Arc::new(Always(credential))),
    )
}

/// Servers that try to get a credential outside the policy past an
/// `ml-dsa-required` node. Each has a hybrid group, so the key exchange is
/// not what stops it.
#[tokio::test]
async fn a_required_node_refuses_every_server_credential_outside_the_policy() {
    let site = Pki::new(KeyAlg::MlDsa65);
    let trust = [site.der()];
    let member = required(site.node());
    let ec_leaf = site.leaf_with(KeyAlg::P256);
    let small_leaf = site.leaf_with(KeyAlg::MlDsa44);
    // An ML-DSA-65 leaf under an intermediate the site's CA issued with a
    // key outside the policy: the leaf's own key and signature scheme pass,
    // the signature on its certificate does not.
    let under_44 = site
        .ca
        .intermediate(Spec::new().key(KeyAlg::MlDsa44))
        .leaf(Spec::names(["localhost", "127.0.0.1"]).key(KeyAlg::MlDsa65));
    let under_ec = site
        .ca
        .intermediate(Spec::new().key(KeyAlg::P256))
        .leaf(Spec::names(["localhost", "127.0.0.1"]).key(KeyAlg::MlDsa87));
    // A whole other ML-DSA site: its CA is not trusted here.
    let stranger = Pki::new(KeyAlg::MlDsa65).leaf();

    let offer_refused = |failure: Failure| matches!(failure, Failure::RefusedOffer { .. });
    let signature = |failure: Failure| {
        matches!(
            failure,
            Failure::HandshakeSignature {
                policy: Policy::MlDsaRequired,
                ..
            }
        )
    };
    let certificate = |expected: Fault| {
        move |failure: Failure| {
            matches!(
                failure,
                Failure::PeerCertificate {
                    policy: Policy::MlDsaRequired,
                    fault,
                    ..
                } if fault == expected
            )
        }
    };
    type Expect = Box<dyn Fn(Failure) -> bool>;
    let cases: Vec<(&str, Arc<CertifiedKey>, Expect)> = vec![
        // An honest server with a classical leaf of the ML-DSA CA has no
        // scheme in common and says so before its certificate.
        (
            "an EC leaf of the ML-DSA CA",
            credential(&ec_leaf, None),
            Box::new(offer_refused),
        ),
        (
            "an ML-DSA-44 leaf",
            credential(&small_leaf, None),
            Box::new(offer_refused),
        ),
        // The same two, signing anyway with a scheme the node never offered.
        (
            "an ECDSA handshake signature",
            credential(&ec_leaf, Some(SignatureScheme::ECDSA_NISTP256_SHA256)),
            Box::new(signature),
        ),
        (
            "an ML-DSA-44 handshake signature",
            credential(&small_leaf, Some(SignatureScheme::ML_DSA_44)),
            Box::new(signature),
        ),
        (
            "an ML-DSA-44 intermediate",
            credential(&under_44, None),
            Box::new(certificate(Fault::SignatureAlgorithm)),
        ),
        (
            "an EC intermediate",
            credential(&under_ec, None),
            Box::new(certificate(Fault::SignatureAlgorithm)),
        ),
        (
            "another site's ML-DSA CA",
            credential(&stranger, None),
            Box::new(certificate(Fault::UnknownIssuer)),
        ),
    ];
    for (name, credential, expected) in cases {
        let mut server = serve_raw(raw_server(&trust, credential)).await;
        let error = dial(server.addr, member.clone())
            .await
            .err()
            .unwrap_or_else(|| panic!("{name}: connected"));
        let failure = failure(&error);
        assert!(expected(failure), "{name}: {failure:?}");
        assert!(
            error.to_string().contains("ml-dsa-required"),
            "{name}: {error}"
        );
        match server.next().await {
            Seen::TlsFailed(_) => {}
            other => panic!("{name}: the server saw {other:?}"),
        }
        // The same server is reached by direct dial with the same verdict.
        let direct = bounded(TlsWebSocket::connect_direct(
            &url(server.addr),
            member.clone(),
        ))
        .await
        .err()
        .unwrap_or_else(|| panic!("{name}: connected directly"));
        assert!(expected(self::failure(&direct)), "{name}: {direct}");
    }
    // A server inside the policy is reached through the same fixture.
    let mut server = serve_raw(raw_server(&trust, credential(&site.leaf(), None))).await;
    dial(server.addr, member).await.unwrap();
    assert!(matches!(server.next().await, Seen::Tls(..)));
}

/// Clients that try the same against an `ml-dsa-required` hub and direct
/// listener: every one is refused at the TLS handshake, counted by the hub,
/// and none reaches the WebSocket upgrade.
#[tokio::test]
async fn a_required_hub_and_listener_refuse_every_client_credential_outside_the_policy() {
    let site = Pki::new(KeyAlg::MlDsa65);
    let trust = [site.der()];
    let hub = start_hub(required_hub(site.hub())).await;
    let mut listener = direct_listener(required(site.node())).await;
    let ec_leaf = site.leaf_with(KeyAlg::P256);
    let small_leaf = site.leaf_with(KeyAlg::MlDsa44);
    let under_44 = site
        .ca
        .intermediate(Spec::new().key(KeyAlg::MlDsa44))
        .leaf(Spec::names(["localhost"]).key(KeyAlg::MlDsa65));
    let stranger = Pki::new(KeyAlg::MlDsa87).leaf();
    let cases = [
        (
            "an ECDSA handshake signature",
            credential(&ec_leaf, Some(SignatureScheme::ECDSA_NISTP256_SHA256)),
        ),
        (
            "an ML-DSA-44 handshake signature",
            credential(&small_leaf, Some(SignatureScheme::ML_DSA_44)),
        ),
        ("an ML-DSA-44 intermediate", credential(&under_44, None)),
        ("another site's ML-DSA CA", credential(&stranger, None)),
    ];
    let mut counted = 0;
    for (name, credential) in cases {
        for addr in [hub.local_addr().unwrap(), listener.local_addr()] {
            let client = raw_client(&trust, Arc::clone(&credential));
            // A TLS 1.3 client is done before the server has judged its
            // certificate; only the upgrade shows the verdict.
            let outcome = match raw_dial(addr, client).await {
                Ok(tls) => upgrade(tls, addr).await.map(drop).map_err(drop),
                Err(_) => Err(()),
            };
            assert!(outcome.is_err(), "{name}: served by {addr}");
        }
        counted += 1;
        refused(&hub, counted).await;
    }
    // A client inside the policy is served by both.
    for addr in [hub.local_addr().unwrap(), listener.local_addr()] {
        let client = raw_client(&trust, credential(&site.leaf(), None));
        raw_dial(addr, client).await.unwrap();
    }
    listener.stop().await;
}

/// A chain of `links` ML-DSA-87 certificates under `root`: the leaf first,
/// then the intermediates that lead to the root.
fn long_chain(root: &Ca, links: usize) -> Leaf {
    let mut issuer = root.intermediate(Spec::new().key(KeyAlg::MlDsa87));
    for _ in 2..links {
        issuer = issuer.intermediate(Spec::new().key(KeyAlg::MlDsa87));
    }
    issuer.leaf(Spec::names(["localhost", "127.0.0.1"]).key(KeyAlg::MlDsa87))
}

/// ML-DSA certificates are large. Four ML-DSA-87 certificates, the default
/// chain limit, are well inside what the TLS library takes in one
/// Certificate message; nine are past it, and the dial ends with a typed
/// error instead of a connection.
#[tokio::test]
async fn four_ml_dsa_87_certificates_pass_and_nine_meet_the_librarys_size_limit() {
    let site = Pki::new(KeyAlg::MlDsa87);
    let trust = [site.der()];
    let most = ScPeerChainLimit::new(ScPeerChainLimit::MAX).unwrap();

    let four = long_chain(&site.ca, 4);
    assert_eq!(four.chain().len(), 4);
    let sent: usize = four.chain().iter().map(|der| der.len()).sum();
    assert!((28_000..40_000).contains(&sent), "{sent}");
    let hub = start_hub(required_hub(hub(&trust, &four))).await;
    let addr = hub.local_addr().unwrap();
    let member = required(node(&trust, &four));
    dial(addr, member.clone()).await.unwrap();

    let nine = long_chain(&site.ca, 9);
    assert_eq!(nine.chain().len(), 9);
    let sent: usize = nine.chain().iter().map(|der| der.len()).sum();
    assert!(sent > 65_535, "{sent}");
    // The count is allowed, so the bytes are what stops it.
    let big_hub = required_hub(hub_of_limit(&trust, &nine, most));
    let big_hub = start_hub(big_hub).await;
    let error = dial(
        big_hub.local_addr().unwrap(),
        member.with_peer_chain_limit(most).unwrap(),
    )
    .await
    .err()
    .expect("nine ML-DSA-87 certificates do not fit");
    let typed = ScConnectError::from_error(&error).expect("a typed connect error");
    assert!(
        matches!(
            typed,
            ScConnectError::WebSocket {
                tls: Some(ScTlsFailure::HandshakeMessageTooLarge),
                ..
            }
        ),
        "{typed:?}"
    );
    assert_eq!(
        ScDisconnectCause::from_error(&error).error_code(),
        Some(ErrorCode::TLS_ERROR)
    );
}

fn hub_of_limit(
    trust: &[CertificateDer<'static>],
    leaf: &Leaf,
    limit: ScPeerChainLimit,
) -> ScHubTlsConfig {
    hub(trust, leaf).with_peer_chain_limit(limit).unwrap()
}

/// The rollover bundle, pinned as documented: a default node or hub that
/// trusts both issuers serves classical and ML-DSA peers alike, which is
/// what a site runs while it changes over, and it is exactly what the
/// policy then refuses to be configured with.
#[tokio::test]
async fn a_rollover_bundle_accepts_classical_peers_until_the_policy_is_set() {
    let site = Pki::new(KeyAlg::MlDsa65);
    let classical = Pki::new(KeyAlg::P256);
    let both = [classical.der(), site.der()];
    let hub_tls = hub(&both, &site.leaf());
    let hub = start_hub(hub_tls.clone()).await;
    let addr = hub.local_addr().unwrap();
    dial(addr, node(&both, &classical.leaf())).await.unwrap();
    dial(addr, node(&both, &site.leaf())).await.unwrap();
    assert_eq!(refusals(&hub).await, 0);
    // The policy cannot be set over the bundle: the classical CA is named.
    let error = hub_tls
        .with_key_exchange_policy(Kx::HybridRequired)
        .unwrap()
        .with_authentication_policy(Policy::MlDsaRequired)
        .map(drop)
        .unwrap_err();
    let text = error.to_string();
    assert!(
        text.contains("certificate 0 of the CA bundle") && text.contains("ml-dsa-required"),
        "{text}"
    );
}
