use super::*;
use crate::sc::algorithm_names as names;

fn session(
    key_exchange: Option<ScKeyExchangeGroup>,
    leaf: ScCertificateAlgorithms,
    presented: Vec<ScCertificateAlgorithms>,
) -> ScTlsSession {
    ScTlsSession {
        side: ScTlsSide::Accepted,
        policy: ScKeyExchangePolicy::PreferHybrid,
        handshake: ScHandshakeKind::Full,
        hello_retry: Some(false),
        version: Some(ScTlsVersion::Tls13),
        cipher_suite: Some(ScCipherSuite::Aes256GcmSha384),
        key_exchange,
        leaf,
        presented,
        presented_omitted: 0,
    }
}

const CLASSICAL_LEAF: ScCertificateAlgorithms = ScCertificateAlgorithms {
    public_key: ScPublicKeyAlgorithm::EcP256,
    signature: ScSignatureAlgorithm::EcdsaSha256,
};
const ML_DSA: ScCertificateAlgorithms = ScCertificateAlgorithms {
    public_key: ScPublicKeyAlgorithm::MlDsa65,
    signature: ScSignatureAlgorithm::MlDsa65,
};

/// Every table entry maps both ways, and names are the registries' own.
#[test]
fn suites_and_schemes_round_trip_through_the_one_table() {
    for (suite, code, name) in names::CIPHER_SUITES {
        assert_eq!(ScCipherSuite::from_code_point(*code), *suite);
        assert_eq!(suite.code_point(), *code);
        assert_eq!(suite.name(), Some(*name));
        assert_eq!(suite.to_string(), *name);
    }
    for (scheme, code, name) in names::SIGNATURE_SCHEMES {
        assert_eq!(ScSignatureScheme::from_code_point(*code), *scheme);
        assert_eq!(scheme.code_point(), *code);
        assert_eq!(scheme.name(), Some(*name));
    }
    assert_eq!(
        ScCipherSuite::Aes128GcmSha256.name(),
        Some("TLS_AES_128_GCM_SHA256")
    );
    assert_eq!(
        ScSignatureScheme::from_code_point(0x0403).name(),
        Some("ecdsa_secp256r1_sha256")
    );
    assert_eq!(ScSignatureScheme::MlDsa65.name(), Some("mldsa65"));
    assert!(ScSignatureScheme::MlDsa65.post_quantum());
    assert!(!ScSignatureScheme::Ed25519.post_quantum());
    assert!(ScSignatureScheme::RsaPkcs1Sha256.certificates_only());
    assert!(!ScSignatureScheme::RsaPssRsaeSha256.certificates_only());

    // A value outside the table keeps its code point and claims no name.
    let other = ScCipherSuite::from_code_point(0xc02f);
    assert_eq!(other, ScCipherSuite::Other(0xc02f));
    assert_eq!(other.name(), None);
    assert_eq!(other.to_string(), "cipher suite 0xc02f");
    assert_eq!(
        ScSignatureScheme::from_code_point(0x0201).to_string(),
        "signature scheme 0x0201"
    );
    assert_eq!(ScTlsVersion::from_code_point(0x0304), ScTlsVersion::Tls13);
    assert_eq!(ScTlsVersion::Tls13.to_string(), "TLS 1.3");
    assert_eq!(
        ScTlsVersion::from_code_point(0x0303).to_string(),
        "TLS version 0x0303"
    );
}

#[test]
fn certificate_algorithms_decode_by_object_identifier() {
    use ScPublicKeyAlgorithm as Key;
    let ec = "1.2.840.10045.2.1";
    for (oid, curve, bits, expected, text) in [
        (
            ec,
            Some("1.2.840.10045.3.1.7"),
            0,
            Key::EcP256,
            "ECDSA P-256",
        ),
        (ec, Some("1.3.132.0.34"), 0, Key::EcP384, "ECDSA P-384"),
        (ec, Some("1.3.132.0.35"), 0, Key::EcP521, "ECDSA P-521"),
        (
            "1.2.840.113549.1.1.1",
            None,
            3072,
            Key::Rsa { bits: 3072 },
            "RSA 3072",
        ),
        (
            "1.2.840.113549.1.1.10",
            None,
            2048,
            Key::RsaPss { bits: 2048 },
            "RSASSA-PSS 2048",
        ),
        ("1.2.840.113549.1.1.1", None, 0, Key::Rsa { bits: 0 }, "RSA"),
        ("1.3.101.112", None, 0, Key::Ed25519, "Ed25519"),
        ("1.3.101.113", None, 0, Key::Ed448, "Ed448"),
        (
            "2.16.840.1.101.3.4.3.17",
            None,
            0,
            Key::MlDsa44,
            "ML-DSA-44",
        ),
        (
            "2.16.840.1.101.3.4.3.18",
            None,
            0,
            Key::MlDsa65,
            "ML-DSA-65",
        ),
        (
            "2.16.840.1.101.3.4.3.19",
            None,
            0,
            Key::MlDsa87,
            "ML-DSA-87",
        ),
    ] {
        let key = Key::from_oid(oid, curve, bits);
        assert_eq!(key, expected);
        assert_eq!(key.to_string(), text);
    }
    // A curve or an algorithm without a name is reported by its identifier.
    assert_eq!(
        Key::from_oid(ec, Some("1.3.132.0.10"), 0).to_string(),
        "OID 1.3.132.0.10"
    );
    assert_eq!(Key::from_oid("1.2.3", None, 0).to_string(), "OID 1.2.3");
    assert!(Key::MlDsa44.post_quantum() && !Key::EcP384.post_quantum());

    for (signed, oid, name) in names::CERTIFICATE_SIGNATURES {
        assert_eq!(ScSignatureAlgorithm::from_oid(oid), *signed);
        assert_eq!(signed.to_string(), *name);
    }
    assert_eq!(
        ScSignatureAlgorithm::from_oid("1.2.840.10045.4.3.2").to_string(),
        "ecdsa-with-SHA256"
    );
    assert_eq!(ScSignatureAlgorithm::from_oid("9.9").to_string(), "OID 9.9");
    assert_eq!(ScSignatureAlgorithm::Unknown.to_string(), "unknown");
    assert_eq!(ScPublicKeyAlgorithm::Unknown.to_string(), "unknown");
}

/// The text kept from a peer's identifier is capped and is digits and dots.
#[test]
fn an_object_identifier_is_capped_and_cleaned() {
    let long = "1.2".repeat(100);
    let oid = ScOid::new(&long);
    assert_eq!(oid.as_str().len(), MAX_OID_TEXT);
    assert!(oid.truncated());
    assert!(oid.to_string().ends_with("..."));

    let exact = "1".repeat(MAX_OID_TEXT);
    let oid = ScOid::new(&exact);
    assert_eq!(oid.as_str(), exact);
    assert!(!oid.truncated());

    let dirty = ScOid::new("1.2\u{202e}\n\x1b[31m.3 rel");
    assert_eq!(dirty.as_str(), "1.231.3");
    assert_eq!(ScOid::new("").to_string(), "OID (unreadable)");
}

/// The authentication summary reads the leaf alone. A post-quantum
/// certificate that was merely presented cannot make it read post-quantum,
/// and the key-exchange summary reads the group alone.
#[test]
fn the_summaries_read_the_leaf_and_the_group_only() {
    let hybrid = Some(ScKeyExchangeGroup::X25519Mlkem768);
    let classical = session(hybrid, CLASSICAL_LEAF, vec![ML_DSA; MAX_PRESENTED]);
    assert_eq!(
        classical.authentication_kind(),
        ScAuthenticationKind::Classical
    );
    assert_eq!(classical.key_exchange_kind(), ScKeyExchangeKind::Hybrid);
    assert_eq!(classical.presented().len(), MAX_PRESENTED);

    let post_quantum = session(
        Some(ScKeyExchangeGroup::Secp256r1),
        ML_DSA,
        vec![CLASSICAL_LEAF],
    );
    assert_eq!(
        post_quantum.authentication_kind(),
        ScAuthenticationKind::PostQuantum
    );
    assert_eq!(
        post_quantum.key_exchange_kind(),
        ScKeyExchangeKind::Classical
    );

    // A post-quantum key under a classical issuer signature is classical.
    let mixed = ScCertificateAlgorithms {
        public_key: ScPublicKeyAlgorithm::MlDsa65,
        signature: ScSignatureAlgorithm::EcdsaSha384,
    };
    assert_eq!(
        session(hybrid, mixed, vec![]).authentication_kind(),
        ScAuthenticationKind::Classical
    );
    let undecoded = session(None, ScCertificateAlgorithms::UNKNOWN, vec![ML_DSA]);
    assert_eq!(
        undecoded.authentication_kind(),
        ScAuthenticationKind::Unknown
    );
    assert_eq!(undecoded.key_exchange_kind(), ScKeyExchangeKind::Unknown);
    assert_eq!(
        session(
            Some(ScKeyExchangeGroup::Other(0x6399)),
            CLASSICAL_LEAF,
            vec![]
        )
        .key_exchange_kind(),
        ScKeyExchangeKind::Unknown
    );
}

/// The link reports the session its port captured while it is connected,
/// and nothing once the connection is gone.
#[test]
fn the_link_reports_its_ports_session_while_connected() {
    use crate::sc::observability::{ScActiveHub, ScDisconnectCause, ScObserver};
    let observer = ScObserver::new();
    assert_eq!(observer.tls_session(), None);

    let report = std::sync::Arc::new(session(
        Some(ScKeyExchangeGroup::X25519Mlkem768),
        CLASSICAL_LEAF,
        vec![],
    ));
    let link = crate::sc::ScLinkTls::of_session(std::sync::Arc::clone(&report));
    assert_eq!(link.key_exchange_policy, ScKeyExchangePolicy::PreferHybrid);
    assert_eq!(link.key_exchange, Some(ScKeyExchangeGroup::X25519Mlkem768));
    observer.connected(ScActiveHub::Primary, Some([1; 6]), Some(link));
    assert!(std::sync::Arc::ptr_eq(
        &observer.tls_session().unwrap(),
        &report
    ));

    // A port that reports the two values alone has no session to show.
    let bare = crate::sc::ScLinkTls::new(ScKeyExchangePolicy::ClassicalOnly, None);
    observer.connected(ScActiveHub::Primary, Some([1; 6]), Some(bare));
    assert_eq!(observer.tls_session(), None);

    observer.connected(
        ScActiveHub::Primary,
        Some([1; 6]),
        Some(crate::sc::ScLinkTls::of_session(report)),
    );
    observer.disconnected(ScDisconnectCause::LocalClose);
    assert_eq!(observer.tls_session(), None);
}
