//! The PKI's certificates under rustls's own verifiers: each fixture is
//! what its name says, and fails with its own error, before any test
//! elsewhere relies on it.

use std::sync::Arc;
use std::time::Duration;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use rustls::pki_types::{ServerName, UnixTime};
use rustls::server::WebPkiClientVerifier;
use rustls::{CertificateError, Error, OtherError, RootCertStore};

use super::*;

fn provider() -> Arc<CryptoProvider> {
    Arc::new(aws_lc_rs::default_provider())
}

fn roots(ca: &Ca) -> Arc<RootCertStore> {
    let mut roots = RootCertStore::empty();
    roots.add(ca.der()).unwrap();
    Arc::new(roots)
}

/// rustls's verdict on `leaf` as the server `name` at `now`, trusting `ca`.
fn as_server_at(ca: &Ca, leaf: &Leaf, name: &str, now: UnixTime) -> Result<(), Error> {
    let verifier = WebPkiServerVerifier::builder_with_provider(roots(ca), provider())
        .build()
        .unwrap();
    let chain = leaf.chain();
    verifier
        .verify_server_cert(
            &chain[0],
            &chain[1..],
            &ServerName::try_from(name).unwrap(),
            &[],
            now,
        )
        .map(drop)
}

/// rustls's verdict on `leaf` as the server `localhost` now, trusting `ca`.
fn as_server(ca: &Ca, leaf: &Leaf) -> Result<(), Error> {
    as_server_at(ca, leaf, "localhost", UnixTime::now())
}

/// `seconds` after the Unix epoch.
fn at(seconds: u64) -> UnixTime {
    UnixTime::since_unix_epoch(Duration::from_secs(seconds))
}

/// The validity window of `leaf` as rustls reads it, in seconds after the
/// epoch: refused at the epoch and in the year 9999, it names each bound.
fn window(ca: &Ca, leaf: &Leaf) -> (u64, u64) {
    let verdict = |seconds| refusal(as_server_at(ca, leaf, "localhost", at(seconds)));
    let not_before = match verdict(0) {
        CertificateError::NotValidYetContext { not_before, .. } => not_before.as_secs(),
        other => panic!("expected a refusal as not valid yet, got {other:?}"),
    };
    // 9999-12-31T23:59:59Z.
    let not_after = match verdict(253_402_300_799) {
        CertificateError::ExpiredContext { not_after, .. } => not_after.as_secs(),
        other => panic!("expected a refusal as expired, got {other:?}"),
    };
    (not_before, not_after)
}

/// The webpki error a refusal carries when rustls has no variant of its
/// own for it.
fn webpki_error(problem: &CertificateError) -> Option<&webpki::Error> {
    match problem {
        CertificateError::Other(OtherError(other)) => other.downcast_ref::<webpki::Error>(),
        _ => None,
    }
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

/// The first default subject name in `der` ("bacnet-test-pki", the kind
/// and the number), read to the end of the UTF8String that holds it.
fn default_name(der: &[u8]) -> String {
    let prefix = b"bacnet-test-pki ";
    let start = der
        .windows(prefix.len())
        .position(|window| window == prefix)
        .expect("a default subject name");
    // A short UTF8String: its tag, its length in one byte, then the text.
    assert_eq!(der[start - 2], 0x0c, "the name is a UTF8String");
    let length = usize::from(der[start - 1]);
    String::from_utf8(der[start..start + length].to_vec()).unwrap()
}

/// The number that ends a default subject name.
fn number(name: &str) -> u64 {
    let (_, number) = name.rsplit_once(' ').unwrap();
    number.parse().unwrap_or_else(|_| panic!("{name:?}"))
}

// The times the validity tests use, in seconds after the epoch: the start
// of each day, and noon on 16 June 2030, 36 hours after the start of 15 June.
const START_OF_1975: u64 = 157_766_400;
const START_OF_4096: u64 = 67_090_118_400;
const JUNE_15_2030: u64 = 1_907_712_000;
const JULY_1_2031: u64 = 1_940_630_400;
const JUNE_16_2030_NOON: u64 = 1_907_841_600;

#[test]
fn a_leaf_of_the_trusted_ca_passes_for_every_key_algorithm() {
    for alg in [
        KeyAlg::P256,
        KeyAlg::P384,
        KeyAlg::P521,
        KeyAlg::Rsa2048,
        KeyAlg::Rsa3072,
        KeyAlg::Ed25519,
        KeyAlg::MlDsa44,
        KeyAlg::MlDsa65,
        KeyAlg::MlDsa87,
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
fn a_leaf_under_two_intermediates_lists_them_nearest_first() {
    let root = Ca::new();
    let upper = root.intermediate(Spec::new());
    let issuing = upper.intermediate(Spec::new());
    let leaf = issuing.leaf(localhost());
    assert_eq!(leaf.chain(), [leaf.der(), issuing.der(), upper.der()]);
    assert_eq!(
        leaf.chain_pem(),
        format!("{}{}{}", leaf.pem(), issuing.pem(), upper.pem())
    );
    as_server(&root, &leaf).unwrap();
    as_client(&root, &leaf).unwrap();
}

#[test]
fn names_that_parse_as_addresses_are_ip_names() {
    let ca = Ca::new();
    let leaf = ca.leaf(Spec::names(["localhost", "127.0.0.1", "::1"]));
    for name in ["localhost", "127.0.0.1", "::1"] {
        as_server_at(&ca, &leaf, name, UnixTime::now()).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    }
    // An iPAddress name of four bytes, and a dNSName (context tags 7 and 2);
    // the address is not written as text.
    let der = leaf.der();
    assert!(holds(&der, &[0x87, 4, 127, 0, 0, 1]));
    assert!(holds(&der, &[&[0x82, 9][..], b"localhost"].concat()));
    assert!(!holds(&der, b"127.0.0.1"));
    let refused = refusal(as_server_at(&ca, &leaf, "127.0.0.2", UnixTime::now()));
    assert!(
        matches!(
            refused,
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
        ),
        "{refused:?}"
    );
}

#[test]
fn the_default_validity_runs_from_1975_to_4096() {
    let ca = Ca::new();
    assert_eq!(
        window(&ca, &ca.leaf(localhost())),
        (START_OF_1975, START_OF_4096)
    );
}

#[test]
fn valid_and_valid_for_bound_the_window_from_midnight_utc() {
    let ca = Ca::new();
    let between = ca.leaf(localhost().valid((2030, 6, 15), (2031, 7, 1)));
    assert_eq!(window(&ca, &between), (JUNE_15_2030, JULY_1_2031));
    let lasting = ca.leaf(localhost().valid_for((2030, 6, 15), Duration::from_secs(36 * 60 * 60)));
    assert_eq!(window(&ca, &lasting), (JUNE_15_2030, JUNE_16_2030_NOON));
    as_server_at(&ca, &lasting, "localhost", at(JUNE_16_2030_NOON)).unwrap();
}

#[test]
fn a_leaf_marked_ca_fails_as_a_ca_in_an_end_entity() {
    let ca = Ca::new();
    let leaf = ca.leaf(localhost().marked_ca());
    for refused in [
        refusal(as_server(&ca, &leaf)),
        refusal(as_client(&ca, &leaf)),
    ] {
        assert!(
            matches!(
                webpki_error(&refused),
                Some(webpki::Error::CaUsedAsEndEntity)
            ),
            "{refused:?}"
        );
    }
}

#[test]
fn a_ca_excluding_a_dns_subtree_refuses_only_names_inside_it() {
    let ca = Ca::root(Spec::new().excluding_dns("excluded.example"));
    let inside = ca.leaf(Spec::names(["hub.excluded.example"]));
    let refused = refusal(as_server_at(
        &ca,
        &inside,
        "hub.excluded.example",
        UnixTime::now(),
    ));
    assert!(
        matches!(
            webpki_error(&refused),
            Some(webpki::Error::NameConstraintViolation)
        ),
        "{refused:?}"
    );
    let outside = ca.leaf(Spec::names(["hub.example"]));
    as_server_at(&ca, &outside, "hub.example", UnixTime::now()).unwrap();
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
    assert!(names[1].starts_with("bacnet-test-pki CA "), "{names:?}");
    assert!(names[2].starts_with("bacnet-test-pki leaf "), "{names:?}");
    // One counter numbers them all, in the order they were built.
    let [first, second, third] = names.each_ref().map(|name| number(name));
    assert!(first < second && second < third, "{names:?}");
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

/// A certificate another CA issues for a leaf's existing key verifies under
/// that CA, not the first, and rustls ties it to the same key.
#[test]
fn a_certificate_for_an_existing_key_is_that_keys_under_the_new_ca() {
    for alg in [KeyAlg::P256, KeyAlg::MlDsa65] {
        let (old, new) = (Ca::new(), Ca::root(Spec::new().key(alg)));
        let leaf = old.leaf(Spec::names(["node"]).key(alg));
        let reissued = new.certify(leaf.key(), Spec::names(["node"]));
        assert_ne!(reissued.der(), leaf.der());
        assert!(reissued.pem().starts_with("-----BEGIN CERTIFICATE-----"));

        let verdict = |ca: &Ca| {
            WebPkiClientVerifier::builder_with_provider(roots(ca), provider())
                .build()
                .unwrap()
                .verify_client_cert(&reissued.der(), &[], UnixTime::now())
                .map(drop)
        };
        assert_eq!(verdict(&new), Ok(()), "{alg:?}");
        assert_eq!(refusal(verdict(&old)), CertificateError::UnknownIssuer);

        let certified = rustls::sign::CertifiedKey::from_der(
            vec![reissued.der()],
            leaf.key().der(),
            &provider(),
        )
        .unwrap();
        assert_eq!(certified.keys_match(), Ok(()), "{alg:?}");
    }
}
