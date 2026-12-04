use super::*;
use crate::sc::{
    REQUIRED_CIPHER_SUITE, REQUIRED_KEY_EXCHANGE, REQUIRED_SIGNATURE, REQUIRED_VERSION,
    ScKeyExchangeGroup as Group,
};
use crate::sc_hub::ScHubTlsConfig;
use crate::sc_tls::ScNodeTlsConfig;
use ScKeyExchangePolicy as Policy;
use ScSignatureScheme as Scheme;

/// A site CA with a node and a hub configuration whose keys are `key`.
fn configs(key: &'static rcgen::SignatureAlgorithm) -> (ScNodeTlsConfig, ScHubTlsConfig) {
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca = ca_params.self_signed(&ca_key).unwrap().der().clone();
    let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
    let identity = || {
        let key = rcgen::KeyPair::generate_for(key).unwrap();
        let cert = rcgen::CertificateParams::new(vec!["localhost".into()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap();
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der());
        (cert.der().clone(), key.into())
    };
    let (cert, key) = identity();
    let node = ScNodeTlsConfig::from_der(vec![ca.clone()], vec![cert], key).unwrap();
    let (cert, key) = identity();
    let hub = ScHubTlsConfig::from_der(vec![ca], vec![cert], key).unwrap();
    (node, hub)
}

/// The read-back lists are the provider's own: each configuration reports
/// exactly the groups its policy offers, in order, and the same suites and
/// verification schemes under every policy.
#[test]
fn a_configuration_reports_the_lists_its_handshakes_use() {
    let (node, hub) = configs(&rcgen::PKCS_ECDSA_P256_SHA256);
    for policy in Policy::ALL.iter().copied() {
        let node = node.clone().with_key_exchange_policy(policy).unwrap();
        let hub = hub.clone().with_key_exchange_policy(policy).unwrap();
        let algorithms = node.algorithms();
        // Node and hub build on the same lists. Only the node dials a hub,
        // so only it declares a hub check (#2855).
        assert_eq!(
            algorithms.hub_check(),
            Some(crate::sc::ScHubCheck::default())
        );
        assert_eq!(hub.algorithms().hub_check(), None);
        assert_eq!(
            algorithms.differing_parts(&hub.algorithms()),
            [crate::sc::ScTlsAlgorithmsPart::HubCheck],
            "{policy}"
        );
        assert_eq!(
            algorithms,
            hub.algorithms()
                .with_hub_check(crate::sc::ScHubCheck::default()),
            "{policy}"
        );
        assert_eq!(algorithms.key_exchange_policy(), policy);
        assert_eq!(algorithms.versions(), [REQUIRED_VERSION]);
        assert_eq!(
            algorithms.key_exchanges(),
            policy.groups().collect::<Vec<_>>(),
            "{policy}"
        );
        assert_eq!(
            algorithms
                .cipher_suites()
                .iter()
                .map(|suite| suite.name().unwrap())
                .collect::<Vec<_>>(),
            [
                "TLS_AES_256_GCM_SHA384",
                "TLS_AES_128_GCM_SHA256",
                "TLS_CHACHA20_POLY1305_SHA256"
            ]
        );
        // Every scheme the library verifies has a registry name here.
        assert!(
            algorithms
                .verifies()
                .iter()
                .all(|scheme| scheme.name().is_some()),
            "{:?}",
            algorithms.verifies()
        );
        assert!(algorithms.verifies().contains(&REQUIRED_SIGNATURE));
        assert_eq!(algorithms.signs_with(), Some(Scheme::EcdsaSecp256r1Sha256));

        // The same values as a keyless read of the policy, but for the key.
        let keyless = ScTlsAlgorithms::for_policy(policy);
        assert_eq!(keyless.signs_with(), None);
        assert_eq!(keyless.key_exchanges(), algorithms.key_exchanges());
        assert_eq!(keyless.cipher_suites(), algorithms.cipher_suites());
        assert_eq!(keyless.verifies(), algorithms.verifies());
    }
}

/// The scheme signed with follows the configuration's own key, and is
/// reported apart from what the configuration verifies.
#[test]
fn the_signing_scheme_is_the_keys_own() {
    for (key, scheme) in [
        (&rcgen::PKCS_ECDSA_P384_SHA384, Scheme::EcdsaSecp384r1Sha384),
        (&rcgen::PKCS_ED25519, Scheme::Ed25519),
    ] {
        let (node, hub) = configs(key);
        assert_eq!(node.algorithms().signs_with(), Some(scheme));
        assert_eq!(hub.algorithms().signs_with(), Some(scheme));
        // What it verifies does not follow its key.
        assert_eq!(
            node.algorithms().verifies(),
            ScTlsAlgorithms::for_policy(Policy::PreferHybrid).verifies()
        );
    }
    // An RSA key signs with a PSS scheme, never one kept to certificates.
    let (node, _) = configs(&rcgen::PKCS_RSA_SHA256);
    let scheme = node.algorithms().signs_with().unwrap();
    assert!(
        matches!(
            scheme,
            Scheme::RsaPssRsaeSha256 | Scheme::RsaPssRsaeSha384 | Scheme::RsaPssRsaeSha512
        ),
        "{scheme:?}"
    );
}

/// What lies beyond the required profile, by policy: only the key-exchange
/// list changes, and only `HybridRequired` leaves the profile.
#[test]
fn the_part_beyond_the_required_profile_follows_the_policy() {
    let default = ScTlsAlgorithms::for_policy(Policy::PreferHybrid);
    assert!(default.offers_and_verifies_required_profile());
    let beyond = default.beyond_required_profile();
    assert!(beyond.versions.is_empty());
    assert_eq!(
        beyond.key_exchanges,
        [
            Group::X25519Mlkem768,
            Group::Secp256r1Mlkem768,
            Group::X25519,
            Group::Secp384r1
        ]
    );
    assert!(!beyond.cipher_suites.contains(&REQUIRED_CIPHER_SUITE));
    assert_eq!(beyond.cipher_suites.len(), 2);
    assert!(!beyond.signatures.contains(&REQUIRED_SIGNATURE));
    assert!(beyond.signatures.contains(&Scheme::EcdsaSecp384r1Sha384));
    assert!(beyond.signatures.iter().all(|s| !s.certificates_only()));
    // In the library's order.
    let mut in_certificates = beyond.certificate_signatures.clone();
    in_certificates.sort_by_key(|scheme| scheme.code_point());
    assert_eq!(
        in_certificates,
        [
            Scheme::RsaPkcs1Sha256,
            Scheme::RsaPkcs1Sha384,
            Scheme::RsaPkcs1Sha512
        ]
    );
    // Nothing is dropped and nothing is listed twice.
    assert_eq!(
        beyond.signatures.len() + beyond.certificate_signatures.len() + 1,
        default.verifies().len()
    );

    let classical = ScTlsAlgorithms::for_policy(Policy::ClassicalOnly);
    assert!(classical.offers_and_verifies_required_profile());
    assert_eq!(
        classical.beyond_required_profile().key_exchanges,
        [Group::X25519, Group::Secp384r1]
    );

    let required = ScTlsAlgorithms::for_policy(Policy::HybridRequired);
    assert!(!required.offers_and_verifies_required_profile());
    assert!(!required.key_exchanges().contains(&REQUIRED_KEY_EXCHANGE));
    assert_eq!(
        required.beyond_required_profile().key_exchanges,
        [Group::X25519Mlkem768, Group::Secp256r1Mlkem768]
    );
    for other in [&classical, &required] {
        assert_eq!(other.cipher_suites(), default.cipher_suites());
        assert_eq!(other.verifies(), default.verifies());
    }
}

/// Each part of the value is compared, and named when it alone differs:
/// the list is empty only for equal values.
#[test]
fn differing_parts_names_each_part_that_differs() {
    use crate::sc::ScTlsAlgorithmsPart as Part;
    use crate::sc::{ScCipherSuite, ScTlsVersion};
    let base = ScTlsAlgorithms::for_policy(Policy::PreferHybrid);
    assert_eq!(base.differing_parts(&base.clone()), []);
    type Change = fn(&mut ScTlsAlgorithms);
    let cases: [(Part, Change); 6] = [
        (Part::KeyExchangePolicy, |a| {
            a.policy = Policy::ClassicalOnly
        }),
        (Part::Versions, |a| {
            a.versions.push(ScTlsVersion::from_code_point(0x0303));
        }),
        (Part::CipherSuites, |a| {
            a.cipher_suites
                .retain(|s| *s != ScCipherSuite::Aes256GcmSha384);
        }),
        (Part::KeyExchanges, |a| {
            a.key_exchanges.pop();
        }),
        (Part::Verifies, |a| {
            a.verifies.pop();
        }),
        (Part::SignsWith, |a| a.signs_with = Some(Scheme::Ed25519)),
    ];
    let mut all = base.clone();
    for (part, change) in cases {
        let mut other = base.clone();
        change(&mut other);
        assert_ne!(other, base, "{part:?}");
        assert_eq!(base.differing_parts(&other), [part]);
        assert_eq!(other.differing_parts(&base), [part]);
        change(&mut all);
    }
    assert_eq!(
        base.differing_parts(&all),
        [
            Part::KeyExchangePolicy,
            Part::Versions,
            Part::CipherSuites,
            Part::KeyExchanges,
            Part::Verifies,
            Part::SignsWith,
        ]
    );
}
