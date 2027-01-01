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
        authentication: crate::sc::ScAuthenticationPolicy::AnySupported,
        fips_fallback: false,
        handshake: ScHandshakeKind::Full,
        hello_retry: Some(false),
        version: Some(ScTlsVersion::Tls13),
        cipher_suite: Some(ScCipherSuite::Aes256GcmSha384),
        key_exchange,
        leaf,
        presented,
        presented_omitted: 0,
        peer_name: ScPeerNameOutcome::NotChecked,
        key_pin: ScKeyPinOutcome::NoneSet,
        peer_chain_limit: crate::sc::ScPeerChainLimit::DEFAULT,
        peer_signature_scheme: Some(ScSignatureScheme::EcdsaSecp256r1Sha256),
    }
}

const CLASSICAL_LEAF: ScCertificateAlgorithms = ScCertificateAlgorithms::new(
    ScPublicKeyAlgorithm::EcP256,
    ScSignatureAlgorithm::EcdsaSha256,
);
const ML_DSA: ScCertificateAlgorithms =
    ScCertificateAlgorithms::new(ScPublicKeyAlgorithm::MlDsa65, ScSignatureAlgorithm::MlDsa65);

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
    assert!(matches!(other, ScCipherSuite::Other(code) if code.code_point() == 0xc02f));
    assert_eq!(other.code_point(), 0xc02f);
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

/// `Other` is never a second spelling of a named value: over every code
/// point, a value is `Other` exactly when it has no name, the code point
/// comes back, and the value made from it again is equal.
#[test]
fn other_never_holds_a_named_code_point() {
    for code in 0..=u16::MAX {
        let version = ScTlsVersion::from_code_point(code);
        assert_eq!(
            matches!(version, ScTlsVersion::Other(_)),
            version.name().is_none()
        );
        assert_eq!(version.code_point(), code);
        assert_eq!(version, ScTlsVersion::from_code_point(version.code_point()));

        let suite = ScCipherSuite::from_code_point(code);
        assert_eq!(
            matches!(suite, ScCipherSuite::Other(_)),
            suite.name().is_none()
        );
        assert_eq!(suite.code_point(), code);
        assert_eq!(suite, ScCipherSuite::from_code_point(suite.code_point()));

        let scheme = ScSignatureScheme::from_code_point(code);
        assert_eq!(
            matches!(scheme, ScSignatureScheme::Other(_)),
            scheme.name().is_none()
        );
        assert_eq!(scheme.code_point(), code);
        assert_eq!(
            scheme,
            ScSignatureScheme::from_code_point(scheme.code_point())
        );
    }
    assert_eq!(
        names::CIPHER_SUITES.len() + names::SIGNATURE_SCHEMES.len(),
        (0..=u16::MAX)
            .filter(|code| ScCipherSuite::from_code_point(*code).name().is_some())
            .count()
            + (0..=u16::MAX)
                .filter(|code| ScSignatureScheme::from_code_point(*code).name().is_some())
                .count()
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

/// The leaf summary reads the leaf alone. A post-quantum certificate that
/// was merely presented cannot make it read post-quantum, and the
/// key-exchange summary reads the group alone.
#[test]
fn the_summaries_read_the_leaf_and_the_group_only() {
    let hybrid = Some(ScKeyExchangeGroup::X25519Mlkem768);
    let classical = session(hybrid, CLASSICAL_LEAF, vec![ML_DSA; MAX_PRESENTED]);
    assert_eq!(
        classical.leaf_authentication_kind(),
        ScLeafAuthenticationKind::LeafClassical
    );
    assert_eq!(classical.key_exchange_kind(), ScKeyExchangeKind::Hybrid);
    assert_eq!(classical.presented().len(), MAX_PRESENTED);

    let post_quantum = session(
        Some(ScKeyExchangeGroup::Secp256r1),
        ML_DSA,
        vec![CLASSICAL_LEAF],
    );
    assert_eq!(
        post_quantum.leaf_authentication_kind(),
        ScLeafAuthenticationKind::LeafPostQuantum
    );
    assert_eq!(
        post_quantum.key_exchange_kind(),
        ScKeyExchangeKind::Classical
    );

    // A post-quantum key under a classical issuer signature is classical.
    let mixed = ScCertificateAlgorithms::new(
        ScPublicKeyAlgorithm::MlDsa65,
        ScSignatureAlgorithm::EcdsaSha384,
    );
    assert_eq!(
        session(hybrid, mixed, vec![]).leaf_authentication_kind(),
        ScLeafAuthenticationKind::LeafClassical
    );
    let undecoded = session(None, ScCertificateAlgorithms::UNKNOWN, vec![ML_DSA]);
    assert_eq!(
        undecoded.leaf_authentication_kind(),
        ScLeafAuthenticationKind::Unknown
    );
    assert_eq!(undecoded.key_exchange_kind(), ScKeyExchangeKind::Unknown);
    assert_eq!(
        session(
            Some(ScKeyExchangeGroup::from_code_point(0x6399)),
            CLASSICAL_LEAF,
            vec![]
        )
        .key_exchange_kind(),
        ScKeyExchangeKind::Unknown
    );
}

/// An algorithm this stack has no name for, as the leaf's key or as the
/// signature on the leaf, is unknown: it is never counted as classical, and
/// a post-quantum algorithm beside it does not make the leaf post-quantum.
#[test]
fn an_unlisted_algorithm_in_either_place_is_unknown_not_classical() {
    use ScLeafAuthenticationKind as Kind;
    let unlisted_key = ScPublicKeyAlgorithm::from_oid("1.3.9999.1", None, 0);
    let unlisted_signature = ScSignatureAlgorithm::from_oid("1.3.9999.2");
    assert!(matches!(unlisted_key, ScPublicKeyAlgorithm::Other(_)));
    assert!(matches!(unlisted_signature, ScSignatureAlgorithm::Other(_)));
    // A curve without a name is an unlisted key too.
    let unlisted_curve =
        ScPublicKeyAlgorithm::from_oid("1.2.840.10045.2.1", Some("1.3.132.0.10"), 0);
    assert!(matches!(unlisted_curve, ScPublicKeyAlgorithm::Other(_)));

    let kind = |key: &ScPublicKeyAlgorithm, signature: &ScSignatureAlgorithm| {
        let leaf = ScCertificateAlgorithms::new(key.clone(), signature.clone());
        session(None, leaf, vec![CLASSICAL_LEAF, ML_DSA]).leaf_authentication_kind()
    };
    for key in [&unlisted_key, &unlisted_curve] {
        for signature in [
            ScSignatureAlgorithm::EcdsaSha256,
            ScSignatureAlgorithm::RsaPss,
            ScSignatureAlgorithm::MlDsa65,
            unlisted_signature.clone(),
            ScSignatureAlgorithm::Unknown,
        ] {
            assert_eq!(kind(key, &signature), Kind::Unknown, "{key} / {signature}");
        }
    }
    for key in [
        ScPublicKeyAlgorithm::EcP256,
        ScPublicKeyAlgorithm::Rsa { bits: 2048 },
        ScPublicKeyAlgorithm::MlDsa65,
        ScPublicKeyAlgorithm::Unknown,
    ] {
        assert_eq!(
            kind(&key, &unlisted_signature),
            Kind::Unknown,
            "{key} / unlisted"
        );
    }
    // The same keys under a named classical signature are not unknown.
    assert_eq!(
        kind(
            &ScPublicKeyAlgorithm::EcP256,
            &ScSignatureAlgorithm::EcdsaSha256
        ),
        Kind::LeafClassical
    );
}

/// The report's size has a fixed ceiling whatever the peer sent: the leaf
/// and `MAX_PRESENTED` further entries, each with two identifiers of at
/// most `MAX_OID_TEXT` characters. The guides quote this ceiling.
#[test]
fn the_report_is_at_most_a_fixed_size() {
    let longest = "9".repeat(4 * MAX_OID_TEXT);
    let worst = ScCertificateAlgorithms::new(
        ScPublicKeyAlgorithm::from_oid(&longest, None, 0),
        ScSignatureAlgorithm::from_oid(&longest),
    );
    let report = session(None, worst.clone(), vec![worst; MAX_PRESENTED]);
    let text = |entry: &ScCertificateAlgorithms| match (&entry.public_key, &entry.signature) {
        (ScPublicKeyAlgorithm::Other(key), ScSignatureAlgorithm::Other(signature)) => {
            key.as_str().len() + signature.as_str().len()
        }
        _ => unreachable!("built from unlisted identifiers"),
    };
    let kept = std::mem::size_of::<ScTlsSession>()
        + std::mem::size_of_val(report.presented())
        + text(report.leaf())
        + report.presented().iter().map(text).sum::<usize>();
    assert_eq!(
        text(report.leaf()) * (1 + MAX_PRESENTED),
        2 * MAX_OID_TEXT * (1 + MAX_PRESENTED)
    );
    assert!(kept <= 1536, "{kept}");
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
    // One source: the link's policy and group are the report's.
    assert_eq!(link.key_exchange_policy(), report.key_exchange_policy());
    assert_eq!(link.key_exchange(), report.key_exchange());
    assert!(std::sync::Arc::ptr_eq(link.session().unwrap(), &report));
    observer.connected(ScActiveHub::Primary, Some([1; 6]), [2; 6], Some(link));
    assert!(std::sync::Arc::ptr_eq(
        &observer.tls_session().unwrap(),
        &report
    ));

    // A port that reports the two values alone has no session to show.
    let bare = crate::sc::ScLinkTls::new(ScKeyExchangePolicy::ClassicalOnly, None);
    assert_eq!(
        bare.key_exchange_policy(),
        ScKeyExchangePolicy::ClassicalOnly
    );
    assert_eq!((bare.key_exchange(), bare.session()), (None, None));
    observer.connected(ScActiveHub::Primary, Some([1; 6]), [2; 6], Some(bare));
    assert_eq!(observer.tls_session(), None);

    observer.connected(
        ScActiveHub::Primary,
        Some([1; 6]),
        [2; 6],
        Some(crate::sc::ScLinkTls::of_session(report)),
    );
    observer.disconnected(ScDisconnectCause::LocalClose);
    assert_eq!(observer.tls_session(), None);
}
