//! BACnet/SC sites whose keys are not on P-256 (#2873). A site on P-384, a
//! site on RSA-3072 and sites on ML-DSA-65 and ML-DSA-87 (#2872) connect
//! node to hub with the default configuration, and each end's session
//! report names the other's leaf key and the signature its CA made on it.
//! P-256 stays the default of the test fixtures: it is the one signature of the required profile (Annex AB.7.4
//! as addendum cd changes it), so a peer that implements that profile and
//! nothing more can verify it, and only it.
#![cfg(feature = "sc-tls")]

#[path = "support/sc_kx.rs"]
mod sc_kx;

use std::sync::Arc;

use bacnet_transport::port::TransportPort;
use bacnet_transport::sc::{REQUIRED_SIGNATURE, ScTlsAlgorithms, ScTransport};
use bacnet_transport::sc_tls::{
    ScCertificateAlgorithms, ScKeyExchangePolicy, ScPublicKeyAlgorithm as Key,
    ScSignatureAlgorithm as Signed, ScSignatureScheme as Scheme,
};
use rustls::SignatureScheme;
use rustls::crypto::aws_lc_rs::{cipher_suite, default_provider};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{SignatureVerificationAlgorithm, alg_id};
use sc_kx::*;

const NODE_VMAC: [u8; 6] = [0x22; 6];
const NODE_UUID: [u8; 16] = [0x22; 16];

/// What every certificate of a site of `keys` reads as in a session report:
/// its own key, and the signature the site CA made on it with a key of the
/// same type.
fn certificates(keys: KeyAlg) -> ScCertificateAlgorithms {
    match keys {
        KeyAlg::P256 => ScCertificateAlgorithms::new(Key::EcP256, Signed::EcdsaSha256),
        KeyAlg::P384 => ScCertificateAlgorithms::new(Key::EcP384, Signed::EcdsaSha384),
        KeyAlg::Rsa3072 => {
            ScCertificateAlgorithms::new(Key::Rsa { bits: 3072 }, Signed::RsaPkcs1Sha256)
        }
        KeyAlg::MlDsa65 => ScCertificateAlgorithms::new(Key::MlDsa65, Signed::MlDsa65),
        KeyAlg::MlDsa87 => ScCertificateAlgorithms::new(Key::MlDsa87, Signed::MlDsa87),
        KeyAlg::P521 | KeyAlg::Rsa2048 | KeyAlg::Ed25519 | KeyAlg::MlDsa44 => not_a_site(keys),
    }
}

/// The tests here run P-256, P-384, RSA-3072, ML-DSA-65 and ML-DSA-87
/// sites. Each match names the test PKI's other algorithms, so one added there stops this file compiling
/// until the tests say what a site of it reads as.
fn not_a_site(keys: KeyAlg) -> ! {
    panic!("no site test runs {keys:?}")
}

/// Whether an identity of a site of `keys` may sign its TLS 1.3 handshakes
/// with `scheme`. An RSA key signs with RSA-PSS in TLS 1.3; which hash is the
/// provider's preference, so any of the three is the key's.
fn signs_for(keys: KeyAlg, scheme: Scheme) -> bool {
    match keys {
        KeyAlg::P256 => scheme == Scheme::EcdsaSecp256r1Sha256,
        KeyAlg::P384 => scheme == Scheme::EcdsaSecp384r1Sha384,
        KeyAlg::Rsa3072 => matches!(
            scheme,
            Scheme::RsaPssRsaeSha256 | Scheme::RsaPssRsaeSha384 | Scheme::RsaPssRsaeSha512
        ),
        KeyAlg::MlDsa65 => scheme == Scheme::MlDsa65,
        KeyAlg::MlDsa87 => scheme == Scheme::MlDsa87,
        KeyAlg::P521 | KeyAlg::Rsa2048 | KeyAlg::Ed25519 | KeyAlg::MlDsa44 => not_a_site(keys),
    }
}

/// The scheme of the signature a site CA of `keys` puts on a certificate.
fn ca_signs_with(keys: KeyAlg) -> Scheme {
    match keys {
        KeyAlg::P256 => Scheme::EcdsaSecp256r1Sha256,
        KeyAlg::P384 => Scheme::EcdsaSecp384r1Sha384,
        KeyAlg::Rsa3072 => Scheme::RsaPkcs1Sha256,
        KeyAlg::MlDsa65 => Scheme::MlDsa65,
        KeyAlg::MlDsa87 => Scheme::MlDsa87,
        KeyAlg::P521 | KeyAlg::Rsa2048 | KeyAlg::Ed25519 | KeyAlg::MlDsa44 => not_a_site(keys),
    }
}

/// The `ScTlsAlgorithms` values a PICS of a device of the site is built
/// from: the configuration still offers and verifies the required profile
/// whatever its own key; it verifies the scheme its key signs with and the
/// one its CA signs certificates with, so a peer of the same site and of
/// this stack accepts both; and it signs with the profile's scheme only on a
/// P-256 key.
fn assert_profile(tls: &ScTlsAlgorithms, keys: KeyAlg) {
    assert!(tls.offers_and_verifies_required_profile(), "{keys:?}");
    let scheme = tls.signs_with().expect("read with its key");
    assert!(signs_for(keys, scheme), "{keys:?}: {scheme:?}");
    assert!(tls.verifies().contains(&scheme), "{keys:?}: {scheme:?}");
    assert!(
        tls.verifies().contains(&ca_signs_with(keys)),
        "{keys:?}: {:?}",
        tls.verifies()
    );
    assert_eq!(
        tls.signs_with_required_scheme(),
        Some(keys == KeyAlg::P256),
        "{keys:?}"
    );
}

/// The scheme each end's session reports for the other's CertificateVerify
/// (#2904): the one an identity of a site of `keys` signs its handshake
/// with. An RSA key's hash is the provider's choice, so any of the three is
/// the key's.
fn assert_signed(scheme: Option<Scheme>, keys: KeyAlg, whose: &str) {
    let scheme = scheme.unwrap_or_else(|| panic!("{keys:?}: {whose}: no scheme observed"));
    assert!(signs_for(keys, scheme), "{keys:?}: {whose}: {scheme:?}");
    match keys {
        KeyAlg::P256 => assert_eq!(scheme.to_string(), "ecdsa_secp256r1_sha256"),
        KeyAlg::P384 => assert_eq!(scheme.to_string(), "ecdsa_secp384r1_sha384"),
        KeyAlg::Rsa3072 => assert!(scheme.to_string().starts_with("rsa_pss_rsae_")),
        KeyAlg::MlDsa65 => assert_eq!(scheme.to_string(), "mldsa65"),
        KeyAlg::MlDsa87 => assert_eq!(scheme.to_string(), "mldsa87"),
        KeyAlg::P521 | KeyAlg::Rsa2048 | KeyAlg::Ed25519 | KeyAlg::MlDsa44 => not_a_site(keys),
    }
}

/// This stack's node dials this stack's hub, both of `site`, which has keys
/// of `keys`, and both in the configuration their constructor gives, and
/// registers. The node reads the hub's leaf and handshake signature from its
/// session report, and the hub the node's from its session list.
async fn node_to_hub(site: Site, keys: KeyAlg) {
    let (node, hub) = (site.node(), site.hub());
    assert_profile(&node.algorithms(), keys);
    assert_profile(&hub.algorithms(), keys);
    let mut hub = start_hub(hub).await;
    let ws = dial(hub.local_addr().unwrap(), node).await.unwrap();
    let mut transport = ScTransport::new(ws, NODE_VMAC).with_device_uuid(NODE_UUID);
    let _rx = bounded(transport.start()).await.unwrap();

    let info = transport
        .hub_peer_info()
        .await
        .expect("connected to the hub");
    let session = info.tls().session();
    assert_eq!(
        session.key_exchange_policy(),
        ScKeyExchangePolicy::PreferHybrid
    );
    assert_eq!(session.leaf(), &certificates(keys), "the hub's leaf");
    assert_signed(session.peer_signature_scheme(), keys, "the hub's signature");

    let sessions = hub.sessions().await;
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        (sessions[0].vmac, sessions[0].device_uuid),
        (NODE_VMAC, NODE_UUID)
    );
    assert_eq!(
        sessions[0].tls.leaf(),
        &certificates(keys),
        "the node's leaf"
    );
    assert_signed(
        sessions[0].tls.peer_signature_scheme(),
        keys,
        "the node's signature",
    );

    bounded(transport.stop()).await.unwrap();
    bounded(hub.stop()).await;
}

#[tokio::test]
async fn a_p384_site_connects_node_to_hub() {
    node_to_hub(Site::with_keys(KeyAlg::P384), KeyAlg::P384).await;
}

#[tokio::test]
async fn an_rsa_3072_site_connects_node_to_hub() {
    node_to_hub(Site::with_keys(KeyAlg::Rsa3072), KeyAlg::Rsa3072).await;
}

/// An ML-DSA site needs no setting: the default configuration verifies and
/// signs ML-DSA (#2872), which is what a site's change-over relies on.
#[tokio::test]
async fn an_ml_dsa_65_site_connects_node_to_hub() {
    node_to_hub(Site::with_keys(KeyAlg::MlDsa65), KeyAlg::MlDsa65).await;
}

#[tokio::test]
async fn an_ml_dsa_87_site_connects_node_to_hub() {
    node_to_hub(Site::with_keys(KeyAlg::MlDsa87), KeyAlg::MlDsa87).await;
}

/// The default stays P-256: the test PKI's, which every fixture of the
/// workspace generates its keys with unless it asks for another, read back
/// through a connection.
#[tokio::test]
async fn the_default_site_is_p256() {
    assert_eq!(KeyAlg::default(), KeyAlg::P256);
    assert!(signs_for(KeyAlg::P256, REQUIRED_SIGNATURE));
    node_to_hub(Site::new(), KeyAlg::P256).await;
}

/// A peer that implements the required profile and nothing more: TLS 1.3
/// with TLS_AES_128_GCM_SHA256 and secp256r1, verifying and offering ECDSA
/// on P-256 with SHA-256 alone. It is the TLS library's own provider with
/// each list cut down to those entries.
fn profile_only() -> Arc<CryptoProvider> {
    let default = default_provider();
    let p256: Vec<&'static dyn SignatureVerificationAlgorithm> = default
        .signature_verification_algorithms
        .all
        .iter()
        .copied()
        .filter(|alg| {
            alg.public_key_alg_id() == alg_id::ECDSA_P256
                && alg.signature_alg_id() == alg_id::ECDSA_SHA256
        })
        .collect();
    assert_eq!(p256.len(), 1);
    // The provider takes static lists; a test leaks these two.
    let all: &'static [&'static dyn SignatureVerificationAlgorithm] =
        Box::leak(p256.into_boxed_slice());
    let mapping = Box::leak(Box::new([(SignatureScheme::ECDSA_NISTP256_SHA256, all)]));
    Arc::new(CryptoProvider {
        cipher_suites: vec![cipher_suite::TLS13_AES_128_GCM_SHA256],
        kx_groups: vec![kx::SECP256R1],
        signature_verification_algorithms: WebPkiSupportedAlgorithms { all, mapping },
        ..default
    })
}

/// The cost of leaving P-256: a peer with the required profile alone
/// connects to a P-256 hub and to neither a P-384 nor an RSA-3072 one, whose
/// keys cannot sign with the one scheme it offers.
#[tokio::test]
async fn a_required_profile_peer_reaches_a_p256_hub_alone() {
    for keys in [KeyAlg::P256, KeyAlg::P384, KeyAlg::Rsa3072] {
        let site = Site::with_keys(keys);
        let mut hub = start_hub(site.hub()).await;
        let addr = hub.local_addr().unwrap();
        let (cert, key) = site.identity();
        let provider = profile_only();
        let identity = Arc::new(rustls::sign::SingleCertAndKey::from(
            rustls::sign::CertifiedKey::from_der(vec![cert], key, &provider).unwrap(),
        ));
        let client = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(site.roots())
            .with_client_cert_resolver(identity);
        let tls = raw_dial(addr, Arc::new(client)).await;
        if keys == KeyAlg::P256 {
            let tls = tls.expect("the required profile reaches a P-256 hub");
            assert_eq!(raw_outcome(&tls).0, rustls::NamedGroup::secp256r1);
            upgrade(tls, addr).await.expect("and the hub goes on");
        } else {
            let error = tls.expect_err("a hub off P-256 is out of the profile's reach");
            assert!(
                error.to_string().contains("HandshakeFailure"),
                "{keys:?}: {error}"
            );
        }
        bounded(hub.stop()).await;
    }
}
