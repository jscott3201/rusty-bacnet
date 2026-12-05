//! The PKI's certificates under rustls's own verifiers: each fixture is
//! what its name says, and fails with its own error, before any test
//! elsewhere relies on it.

use std::sync::Arc;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use rustls::pki_types::{ServerName, UnixTime};
use rustls::server::WebPkiClientVerifier;
use rustls::{CertificateError, Error, RootCertStore};

use super::*;

fn provider() -> Arc<CryptoProvider> {
    Arc::new(aws_lc_rs::default_provider())
}

fn roots(ca: &Ca) -> Arc<RootCertStore> {
    let mut roots = RootCertStore::empty();
    roots.add(ca.der()).unwrap();
    Arc::new(roots)
}

/// rustls's verdict on `leaf` as the server `localhost`, trusting `ca`.
fn as_server(ca: &Ca, leaf: &Leaf) -> Result<(), Error> {
    let verifier = WebPkiServerVerifier::builder_with_provider(roots(ca), provider())
        .build()
        .unwrap();
    let chain = leaf.chain();
    verifier
        .verify_server_cert(
            &chain[0],
            &chain[1..],
            &ServerName::try_from("localhost").unwrap(),
            &[],
            UnixTime::now(),
        )
        .map(drop)
}

/// rustls's verdict on `leaf` as a client, trusting `ca`.
fn as_client(ca: &Ca, leaf: &Leaf) -> Result<(), Error> {
    let verifier = WebPkiClientVerifier::builder_with_provider(roots(ca), provider())
        .build()
        .unwrap();
    let chain = leaf.chain();
    verifier
        .verify_client_cert(&chain[0], &chain[1..], UnixTime::now())
        .map(drop)
}

/// The certificate error of a refusal, or a panic.
fn refusal(verdict: Result<(), Error>) -> CertificateError {
    match verdict {
        Err(Error::InvalidCertificate(problem)) => problem,
        other => panic!("expected a refusal of the certificate, got {other:?}"),
    }
}

fn localhost() -> Spec {
    Spec::names(["localhost"])
}

/// Whether `der` holds the bytes `part` anywhere.
fn holds(der: &[u8], part: &[u8]) -> bool {
    der.windows(part.len()).any(|window| window == part)
}

/// The encoded identifier of the extended key usage extension, 2.5.29.37.
const EKU_EXTENSION: &[u8] = &[0x06, 0x03, 0x55, 0x1d, 0x25];
/// The encoded identifiers of TLS server and client authentication,
/// 1.3.6.1.5.5.7.3.1 and 1.3.6.1.5.5.7.3.2.
const SERVER_AUTH: &[u8] = &[0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01];
const CLIENT_AUTH: &[u8] = &[0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x02];

/// The default subject name in `der`: "bacnet-test-pki", the kind and the
/// number.
fn default_name(der: &[u8]) -> String {
    let prefix = b"bacnet-test-pki ";
    let start = der
        .windows(prefix.len())
        .position(|window| window == prefix)
        .expect("a default subject name");
    let name = der[start..]
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b' ' || **byte == b'-')
        .copied()
        .collect();
    String::from_utf8(name).unwrap()
}

#[test]
fn a_leaf_of_the_trusted_ca_passes_for_every_key_algorithm() {
    for alg in [
        KeyAlg::P256,
        KeyAlg::P384,
        KeyAlg::Rsa2048,
        KeyAlg::Rsa3072,
        KeyAlg::Ed25519,
    ] {
        let ca = Ca::root(Spec::new().key(alg));
        let leaf = ca.leaf(localhost().key(alg));
        assert_eq!(leaf.key().alg(), alg);
        as_server(&ca, &leaf).unwrap_or_else(|e| panic!("{alg:?} server: {e:?}"));
        as_client(&ca, &leaf).unwrap_or_else(|e| panic!("{alg:?} client: {e:?}"));
    }
}

#[test]
fn a_leaf_under_an_intermediate_passes_with_its_chain() {
    let root = Ca::new();
    let issuing = root.intermediate(Spec::new());
    let leaf = issuing.leaf(localhost());
    assert_eq!(leaf.chain(), [leaf.der(), issuing.der()]);
    as_server(&root, &leaf).unwrap();
    as_client(&root, &leaf).unwrap();
}

#[test]
fn a_leaf_of_an_impostor_fails_on_its_signature() {
    let ca = Ca::new();
    let impostor = ca.impostor();
    // The impostor has the CA's subject, so the leaf names a trusted issuer.
    assert_eq!(default_name(&impostor.der()), default_name(&ca.der()));
    let leaf = impostor.leaf(localhost());
    let refused = refusal(as_server(&ca, &leaf));
    assert!(
        matches!(refused, CertificateError::BadSignature),
        "{refused:?}"
    );
}

#[test]
fn a_leaf_of_another_ca_fails_on_an_unknown_issuer() {
    let ca = Ca::new();
    let stranger = Ca::new();
    assert_ne!(default_name(&stranger.der()), default_name(&ca.der()));
    for leaf in [stranger.leaf(localhost()), Leaf::self_signed(localhost())] {
        let refused = refusal(as_server(&ca, &leaf));
        assert!(
            matches!(refused, CertificateError::UnknownIssuer),
            "{refused:?}"
        );
    }
}

#[test]
fn an_expired_leaf_fails_as_expired() {
    let ca = Ca::new();
    let refused = refusal(as_server(&ca, &ca.leaf(localhost().expired())));
    assert!(
        matches!(
            refused,
            CertificateError::Expired | CertificateError::ExpiredContext { .. }
        ),
        "{refused:?}"
    );
}

#[test]
fn a_leaf_not_valid_yet_fails_as_not_valid_yet() {
    let ca = Ca::new();
    let refused = refusal(as_server(&ca, &ca.leaf(localhost().not_yet_valid())));
    assert!(
        matches!(
            refused,
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. }
        ),
        "{refused:?}"
    );
}

#[test]
fn a_leaf_for_one_purpose_fails_the_other() {
    let ca = Ca::new();
    let client = ca.leaf(localhost().usage(Usage::ClientAuth));
    let server = ca.leaf(localhost().usage(Usage::ServerAuth));
    as_client(&ca, &client).unwrap();
    as_server(&ca, &server).unwrap();
    for refused in [
        refusal(as_server(&ca, &client)),
        refusal(as_client(&ca, &server)),
    ] {
        assert!(
            matches!(
                refused,
                CertificateError::InvalidPurpose | CertificateError::InvalidPurposeContext { .. }
            ),
            "{refused:?}"
        );
    }
}

#[test]
fn a_leaf_names_the_usages_asked_for_and_no_others() {
    let ca = Ca::new();
    let plain = ca.leaf(localhost()).der();
    assert!(!holds(&plain, EKU_EXTENSION));
    let server = ca.leaf(localhost().usage(Usage::ServerAuth)).der();
    assert!(holds(&server, EKU_EXTENSION));
    assert!(holds(&server, SERVER_AUTH));
    assert!(!holds(&server, CLIENT_AUTH));
    let both = ca
        .leaf(
            localhost()
                .usage(Usage::ServerAuth)
                .usage(Usage::ClientAuth),
        )
        .der();
    assert!(holds(&both, SERVER_AUTH) && holds(&both, CLIENT_AUTH));
}

#[test]
fn default_names_differ_and_a_given_name_replaces_them() {
    // Self-signed, so the first name in each is its own subject.
    let names = [
        Ca::new().der(),
        Ca::new().der(),
        Leaf::self_signed(Spec::new()).der(),
    ]
    .map(|der| default_name(&der));
    assert!(names[0].starts_with("bacnet-test-pki CA "), "{names:?}");
    assert!(names[2].starts_with("bacnet-test-pki leaf "), "{names:?}");
    assert_ne!(names[0], names[1]);
    let named = Ca::root(Spec::new().common_name("site root")).der();
    assert!(holds(&named, b"site root"));
    assert!(!holds(&named, b"bacnet-test-pki"));
}

#[test]
#[should_panic(expected = "Spec::marked_ca is for a leaf")]
fn a_ca_spec_marked_ca_panics() {
    let _ = Ca::root(Spec::new().marked_ca());
}

#[test]
#[should_panic(expected = "Spec::excluding_dns is for a CA")]
fn a_leaf_spec_with_a_name_constraint_panics() {
    let _ = Ca::new().leaf(localhost().excluding_dns("excluded.example"));
}
