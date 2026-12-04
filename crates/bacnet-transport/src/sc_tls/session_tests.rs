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

/// The summary of `chain` as a handshake's capture makes it, and how many
/// entries the certificate parser was given.
fn summarized(chain: &[CertificateDer<'_>]) -> (Summary, usize) {
    let mut parsed = 0;
    let summary = summarize(chain, |der| {
        parsed += 1;
        algorithms(der.as_ref())
    });
    (summary, parsed)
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
        summarized(&[]),
        ((ScCertificateAlgorithms::UNKNOWN, Vec::new(), 0), 0)
    );

    let ((leaf, presented, omitted), parsed) = summarized(&chain(&FIXTURES[..1]));
    assert_eq!(leaf.public_key, ScPublicKeyAlgorithm::EcP256);
    assert!(presented.is_empty());
    assert_eq!((omitted, parsed), (0, 1));

    // Leaf, then exactly the cap: nothing omitted.
    let ((_, presented, omitted), parsed) = summarized(&chain(&FIXTURES[..=MAX_PRESENTED]));
    assert_eq!(presented.len(), MAX_PRESENTED);
    assert_eq!((omitted, parsed), (0, 1 + MAX_PRESENTED));
    assert_eq!(presented[0].public_key, ScPublicKeyAlgorithm::EcP384);
    assert_eq!(presented[1].public_key, ScPublicKeyAlgorithm::Ed25519);

    // A long list: the entries past the cap are counted and never handed
    // to the parser, so the parser ran once for the leaf and once for each
    // entry kept, however many entries follow.
    let mut long = vec![FIXTURES[0].clone(); 1 + MAX_PRESENTED];
    long.extend(std::iter::repeat_n(FIXTURES[3].clone(), 35));
    let ((leaf, presented, omitted), parsed) = summarized(&chain(&long));
    assert_eq!(leaf.public_key, ScPublicKeyAlgorithm::EcP256);
    assert_eq!(presented.len(), MAX_PRESENTED);
    assert_eq!(omitted, 35);
    assert_eq!(parsed, 1 + MAX_PRESENTED);
    assert!(
        presented
            .iter()
            .all(|entry| entry.public_key == ScPublicKeyAlgorithm::EcP256)
    );
}

/// An identifier under the joint ISO/ITU-T arc (first arc 2), where the
/// ML-DSA identifiers are, reads as its dotted text and so by its name:
/// the first byte carries the first two arcs, 2 and 16.
#[test]
fn an_identifier_under_arc_two_reads_as_its_name() {
    // 2.16.840.1.101.3.4.3.{17,18,19}, in the DER content encoding.
    for (last, text, key, signature) in [
        (
            0x11,
            "2.16.840.1.101.3.4.3.17",
            ScPublicKeyAlgorithm::MlDsa44,
            ScSignatureAlgorithm::MlDsa44,
        ),
        (
            0x12,
            "2.16.840.1.101.3.4.3.18",
            ScPublicKeyAlgorithm::MlDsa65,
            ScSignatureAlgorithm::MlDsa65,
        ),
        (
            0x13,
            "2.16.840.1.101.3.4.3.19",
            ScPublicKeyAlgorithm::MlDsa87,
            ScSignatureAlgorithm::MlDsa87,
        ),
    ] {
        let body = vec![0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, last];
        let decoded = oid_text(&Oid::new(body.into()));
        assert_eq!(decoded, text);
        assert_eq!(ScPublicKeyAlgorithm::from_oid(&decoded, None, 0), key);
        assert_eq!(ScSignatureAlgorithm::from_oid(&decoded), signature);
    }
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
    assert!(text.len() > MAX_OID_TEXT, "{}", text.len());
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

/// The longest text [`oid_text`] can return: it stops once it is past
/// [`MAX_OID_TEXT`], and the arc that took it there is a dot and at most
/// the 20 digits of a 64-bit number.
const MAX_RAW_OID_TEXT: usize = MAX_OID_TEXT + 21;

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

    /// Whatever a peer sends as its certificates, the summary returns, and
    /// its work and its result follow from the input alone: the parser is
    /// given the leaf and the first `MAX_PRESENTED` entries after it and no
    /// other, the rest are counted, and each entry kept is what that entry
    /// decodes to on its own.
    #[test]
    fn a_hostile_chain_is_summarized_within_bounds(
        entries in prop::collection::vec(hostile_entry(), 0..=40)
    ) {
        let ((leaf, presented, omitted), parsed) = summarized(&chain(&entries));
        let rest = entries.len().saturating_sub(1);
        prop_assert_eq!(parsed, entries.len().min(1 + MAX_PRESENTED));
        prop_assert_eq!(presented.len(), rest.min(MAX_PRESENTED));
        prop_assert_eq!(usize::from(omitted), rest - rest.min(MAX_PRESENTED));
        match entries.first() {
            Some(first) => prop_assert_eq!(leaf, algorithms(first)),
            None => prop_assert_eq!(leaf, ScCertificateAlgorithms::UNKNOWN),
        }
        for (kept, entry) in presented.iter().zip(entries.iter().skip(1)) {
            prop_assert_eq!(kept, &algorithms(entry));
        }
    }

    /// The text read from an identifier is bounded by the reader itself,
    /// before any type caps it: any content bytes, of any length, give at
    /// most `MAX_RAW_OID_TEXT` characters.
    #[test]
    fn identifier_text_from_any_bytes_is_bounded(
        body in prop_oneof![
            prop::collection::vec(any::<u8>(), 0..64),
            prop::collection::vec(0u8..0x80, 64..4096),
            prop::collection::vec(any::<u8>(), 64..4096),
        ]
    ) {
        let text = oid_text(&Oid::new(body.into()));
        prop_assert!(text.len() <= MAX_RAW_OID_TEXT, "{}", text.len());
        prop_assert!(text.chars().all(|c| c.is_ascii_digit() || c == '.'));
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
