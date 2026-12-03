use std::sync::LazyLock;

use proptest::prelude::*;
use rustls::pki_types::CertificateDer;

use super::*;
use crate::sc::ScOid;

/// Certificates under one P-384 CA: P-256, P-384, Ed25519, RSA 2048 and
/// RSA 3072 leaves, then the CA itself.
static FIXTURES: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).unwrap();
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
    let leaf = |key: rcgen::KeyPair| {
        rcgen::CertificateParams::new(vec!["node".into()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap()
            .der()
            .to_vec()
    };
    let rsa = |size| rcgen::KeyPair::generate_rsa_for(&rcgen::PKCS_RSA_SHA256, size).unwrap();
    vec![
        leaf(rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap()),
        leaf(rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).unwrap()),
        leaf(rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap()),
        leaf(rsa(rcgen::RsaKeySize::_2048)),
        leaf(rsa(rcgen::RsaKeySize::_3072)),
        ca.der().to_vec(),
    ]
});

fn chain(entries: &[Vec<u8>]) -> Vec<CertificateDer<'static>> {
    entries
        .iter()
        .map(|der| CertificateDer::from(der.clone()))
        .collect()
}

/// Each fixture decodes to its key, with the curve or the modulus size, and
/// to the algorithm its issuer signed with.
#[test]
fn fixture_certificates_decode_to_their_algorithms() {
    use ScPublicKeyAlgorithm as Key;
    let expected = [
        Key::EcP256,
        Key::EcP384,
        Key::Ed25519,
        Key::Rsa { bits: 2048 },
        Key::Rsa { bits: 3072 },
        Key::EcP384,
    ];
    for (der, key) in FIXTURES.iter().zip(expected) {
        let decoded = algorithms(der);
        assert_eq!(decoded.public_key, key);
        // Every fixture is signed by the P-384 CA.
        assert_eq!(decoded.signature, ScSignatureAlgorithm::EcdsaSha384);
    }
}

/// Anything but exactly one certificate is `Unknown` in both fields.
#[test]
fn an_entry_that_is_not_one_certificate_is_unknown() {
    let der = &FIXTURES[0];
    let mut trailing = der.clone();
    trailing.push(0);
    let mut doubled = der.clone();
    doubled.extend_from_slice(der);
    for bad in [
        &[][..],
        &[0x30][..],
        &der[..der.len() - 1],
        &trailing,
        &doubled,
        b"-----BEGIN CERTIFICATE-----",
    ] {
        assert_eq!(algorithms(bad), ScCertificateAlgorithms::UNKNOWN);
    }
}

/// The leaf is the first entry; at most `MAX_PRESENTED` further entries are
/// decoded, in order, and the rest are counted.
#[test]
fn the_summary_keeps_the_leaf_and_a_capped_rest() {
    assert_eq!(
        summarize(&[]),
        (ScCertificateAlgorithms::UNKNOWN, Vec::new(), 0)
    );

    let (leaf, presented, omitted) = summarize(&chain(&FIXTURES[..1]));
    assert_eq!(leaf.public_key, ScPublicKeyAlgorithm::EcP256);
    assert!(presented.is_empty());
    assert_eq!(omitted, 0);

    // Leaf, then exactly the cap: nothing omitted.
    let (_, presented, omitted) = summarize(&chain(&FIXTURES[..=MAX_PRESENTED]));
    assert_eq!(presented.len(), MAX_PRESENTED);
    assert_eq!(omitted, 0);
    assert_eq!(presented[0].public_key, ScPublicKeyAlgorithm::EcP384);
    assert_eq!(presented[1].public_key, ScPublicKeyAlgorithm::Ed25519);

    // A long list: the entries past the cap are counted and not decoded,
    // so an RSA leaf placed there never shows.
    let mut long = vec![FIXTURES[0].clone(); 1 + MAX_PRESENTED];
    long.extend(std::iter::repeat_n(FIXTURES[3].clone(), 35));
    let (leaf, presented, omitted) = summarize(&chain(&long));
    assert_eq!(leaf.public_key, ScPublicKeyAlgorithm::EcP256);
    assert_eq!(presented.len(), MAX_PRESENTED);
    assert_eq!(omitted, 35);
    assert!(
        presented
            .iter()
            .all(|entry| entry.public_key == ScPublicKeyAlgorithm::EcP256)
    );
}

/// An identifier longer than the cap is cut, and one with an arc beyond 64
/// bits gives no text; neither grows with the input.
#[test]
fn identifier_text_is_bounded_whatever_the_encoding() {
    // 1.2 followed by 200 arcs of 16383 (two bytes each).
    let mut body = vec![0x2a];
    body.extend(std::iter::repeat_n([0xff, 0x7f], 200).flatten());
    let long = Oid::new(body.into());
    let text = oid_text(&long);
    assert!(text.starts_with("1.2.16383."), "{text}");
    assert!(text.len() <= MAX_OID_TEXT + 6, "{}", text.len());
    let kept = ScOid::new(&text);
    assert!(kept.truncated());
    assert_eq!(kept.as_str().len(), MAX_OID_TEXT);

    // One arc of 80 bits.
    let mut body = vec![0x2a];
    body.extend(std::iter::repeat_n(0xff, 11));
    body.push(0x7f);
    assert_eq!(oid_text(&Oid::new(body.into())), "");
}

fn bounded(algorithm: &ScCertificateAlgorithms) -> bool {
    let key = match &algorithm.public_key {
        ScPublicKeyAlgorithm::Other(oid) => oid.as_str().len() <= MAX_OID_TEXT,
        _ => true,
    };
    let signature = match &algorithm.signature {
        ScSignatureAlgorithm::Other(oid) => oid.as_str().len() <= MAX_OID_TEXT,
        _ => true,
    };
    key && signature
}

/// One hostile entry: a fixture cut short, with a byte changed, with its
/// outer length rewritten, or bytes of any content up to the TLS library's
/// 64 KiB certificate message.
fn hostile_entry() -> impl Strategy<Value = Vec<u8>> {
    let fixture = (0..FIXTURES.len()).prop_map(|index| FIXTURES[index].clone());
    prop_oneof![
        fixture.clone(),
        (fixture.clone(), any::<prop::sample::Index>()).prop_map(|(mut der, cut)| {
            der.truncate(cut.index(der.len()));
            der
        }),
        (fixture.clone(), any::<prop::sample::Index>(), any::<u8>()).prop_map(
            |(mut der, at, value)| {
                let at = at.index(der.len());
                der[at] = value;
                der
            }
        ),
        (fixture, any::<[u8; 4]>()).prop_map(|(mut der, length)| {
            // A long-form length the content does not have.
            der.splice(1..4, [0x84, length[0], length[1], length[2], length[3]]);
            der
        }),
        prop::collection::vec(any::<u8>(), 0..2048),
        (any::<u8>(), 60_000usize..=65_535).prop_map(|(byte, len)| vec![byte; len]),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    /// Whatever a peer sends as its certificates, the summary returns:
    /// it keeps at most the leaf and `MAX_PRESENTED` entries, counts the
    /// rest, and bounds every identifier it keeps.
    #[test]
    fn a_hostile_chain_is_summarized_within_bounds(
        entries in prop::collection::vec(hostile_entry(), 0..=40)
    ) {
        let (leaf, presented, omitted) = summarize(&chain(&entries));
        prop_assert!(presented.len() <= MAX_PRESENTED);
        prop_assert_eq!(
            presented.len() + usize::from(omitted),
            entries.len().saturating_sub(1)
        );
        prop_assert!(bounded(&leaf));
        prop_assert!(presented.iter().all(bounded));
        if entries.is_empty() {
            prop_assert_eq!(leaf, ScCertificateAlgorithms::UNKNOWN);
        }
    }

    /// A fixture cut anywhere short of its end, or followed by anything,
    /// is not a certificate.
    #[test]
    fn a_cut_or_extended_certificate_is_unknown(
        index in 0..6usize,
        cut in any::<prop::sample::Index>(),
        extra in prop::collection::vec(any::<u8>(), 1..64),
    ) {
        let der = &FIXTURES[index];
        prop_assert_eq!(
            algorithms(&der[..cut.index(der.len())]),
            ScCertificateAlgorithms::UNKNOWN
        );
        let mut extended = der.clone();
        extended.extend_from_slice(&extra);
        prop_assert_eq!(algorithms(&extended), ScCertificateAlgorithms::UNKNOWN);
    }
}
