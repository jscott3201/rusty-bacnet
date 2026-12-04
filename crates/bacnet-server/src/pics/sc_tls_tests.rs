//! The guard on the PICS's BACnet/SC TLS section (#2871): what it prints is
//! what a TLS configuration of that policy can negotiate, and nothing else.

use bacnet_objects::database::ObjectDatabase;
use bacnet_transport::sc::{ScHubCheck, ScKeyExchangePolicy as Policy, ScTlsAlgorithms};

use super::*;
use crate::pics::{PicsConfig, generate_pics};
use crate::server::ServerConfig;

fn pics_of(sc_tls: PicsScTls) -> crate::pics::Pics {
    let config = PicsConfig {
        sc_tls,
        ..PicsConfig::default()
    };
    generate_pics(&ObjectDatabase::new(), &ServerConfig::default(), &config)
}

/// A PICS that declares `tls` as the node role alone.
fn pics(tls: ScTlsAlgorithms) -> crate::pics::Pics {
    pics_of(PicsScTls {
        node: Some(tls),
        ..PicsScTls::default()
    })
}

/// The text block of `role`: from its heading to the blank line after it.
fn block<'a>(text: &'a str, role: &str) -> &'a str {
    let heading = format!("--- {HEADING}, {role} ---\n");
    let start = text
        .find(&heading)
        .unwrap_or_else(|| panic!("no block for {role} in\n{text}"));
    let block = &text[start..];
    &block[..block.find("\n\n").unwrap()]
}

/// The declared value of `item` in a text block.
fn declared(text: &str, item: &str) -> String {
    let label = format!("  {item}:");
    let line = text
        .lines()
        .find(|line| line.starts_with(&label))
        .unwrap_or_else(|| panic!("no line for {item:?} in\n{text}"));
    line[label.len()..].trim().to_string()
}

fn names<T: ToString>(items: &[T]) -> String {
    if items.is_empty() {
        return "none".into();
    }
    items
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// A configuration of the default policy whose own key is of `key`: the
/// lists of the provider, and the scheme a certified key of that algorithm
/// signs with, read by the transport as it reads a running configuration.
fn with_key(key: &'static rcgen::SignatureAlgorithm) -> ScTlsAlgorithms {
    use bacnet_transport::sc_tls::ScNodeTlsConfig;
    let ca_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
    let leaf_key = rcgen::KeyPair::generate_for(key).unwrap();
    let leaf = rcgen::CertificateParams::new(vec!["node".into()])
        .unwrap()
        .signed_by(&leaf_key, &issuer)
        .unwrap();
    ScNodeTlsConfig::from_der(
        vec![ca.der().clone()],
        vec![leaf.der().clone()],
        tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
    )
    .unwrap()
    .algorithms()
}

#[path = "sc_tls_hub_check_tests.rs"]
mod hub_check;

/// PICS and configuration cannot drift: for every policy, each printed list
/// is the list read back from the provider a configuration of that policy
/// is built with, in both renderings.
#[test]
fn the_section_prints_what_the_configuration_negotiates() {
    for policy in Policy::ALL.iter().copied() {
        let tls = ScTlsAlgorithms::for_policy(policy);
        let beyond = tls.beyond_required_profile();
        let pics = pics(tls.clone());
        let text = pics.generate_text();
        let markdown = pics.generate_markdown();
        let node = block(&text, "node");
        for (item, expected) in [
            ("Additional cipher suites", names(&beyond.cipher_suites)),
            (
                "Additional signature schemes verified",
                names(&beyond.signatures),
            ),
            (
                "Verified in certificates only",
                names(&beyond.certificate_signatures),
            ),
            ("Additional key exchanges", names(&beyond.key_exchanges)),
            ("Additional TLS versions", names(&beyond.versions)),
            ("Key-exchange policy", policy.to_string()),
        ] {
            assert_eq!(declared(node, item), expected, "{policy}: {item}");
            assert!(
                markdown.contains(&format!("| {item} | {expected} |\n")),
                "{policy}: {item} in\n{markdown}"
            );
        }
        // Every printed name is a registry name: nothing the stack offers
        // falls back to a bare code point.
        assert!(!node.contains("0x"), "{node}");
        // Every policy but the default says what it changes.
        assert_eq!(note(&tls).is_some(), policy != Policy::PreferHybrid);
        // Read without a key: the signing line says so, once, and the line
        // that would name the scheme is left out of both renderings.
        assert_eq!(
            declared(node, "Signs with the required profile's scheme"),
            SIGNS_WITH_UNKNOWN
        );
        assert_eq!(text.matches(SIGNS_WITH_UNKNOWN).count(), 1);
        assert_eq!(markdown.matches(SIGNS_WITH_UNKNOWN).count(), 1);
        assert!(!text.contains("Signature scheme signed with"));
        assert!(!markdown.contains("Signature scheme signed with"));
        // The note on ML-DSA is printed exactly when the block lists one.
        let lists_ml_dsa = declared(node, "Additional signature schemes verified")
            .split(", ")
            .any(|name| name.starts_with("mldsa"));
        assert_eq!(
            lists_ml_dsa,
            tls.verifies().iter().any(|s| s.post_quantum())
        );
        assert_eq!(node.contains(ML_DSA_NOTE), lists_ml_dsa);
        assert_eq!(markdown.contains(ML_DSA_NOTE), lists_ml_dsa);
        assert_eq!(
            declared(node, "Required profile offered and verified"),
            if tls.offers_and_verifies_required_profile() {
                "yes"
            } else {
                "no: not offered in this configuration"
            }
        );
        // Only the declared role is printed.
        assert!(!text.contains(&format!("{HEADING}, hub")));
        assert!(!markdown.contains(&format!("{HEADING}, hub")));
    }
}

/// The declaration under each policy in a build without the FIPS module,
/// spelled out: a change to what the stack offers has to change this test.
#[test]
fn the_declared_lists_by_policy() {
    let text = |policy| pics(ScTlsAlgorithms::for_policy(policy)).generate_text();

    let default = text(Policy::PreferHybrid);
    assert!(default.contains(&format!("--- {HEADING}, node ---\n")));
    assert_eq!(
        declared(&default, "Required profile offered and verified"),
        "yes"
    );
    assert_eq!(
        declared(&default, "Additional cipher suites"),
        "TLS_AES_256_GCM_SHA384, TLS_CHACHA20_POLY1305_SHA256"
    );
    assert_eq!(
        declared(&default, "Additional key exchanges"),
        "X25519MLKEM768, SecP256r1MLKEM768, x25519, secp384r1"
    );
    assert_eq!(declared(&default, "Additional TLS versions"), "none");
    assert_eq!(
        declared(&default, "Generates its own keys and signing requests"),
        "no"
    );
    let verified = declared(&default, "Additional signature schemes verified");
    for scheme in [
        "ecdsa_secp384r1_sha384",
        "ed25519",
        "rsa_pss_rsae_sha256",
        "rsa_pss_rsae_sha384",
        "rsa_pss_rsae_sha512",
    ] {
        assert!(
            verified.split(", ").any(|name| name == scheme),
            "{scheme}: {verified}"
        );
    }
    // The profile's own scheme is not "additional", and the schemes TLS 1.3
    // keeps to certificates are on their own line.
    assert!(!verified.contains("ecdsa_secp256r1_sha256"), "{verified}");
    assert!(!verified.contains("pkcs1"), "{verified}");
    let mut in_certificates: Vec<String> = declared(&default, "Verified in certificates only")
        .split(", ")
        .map(str::to_string)
        .collect();
    in_certificates.sort();
    assert_eq!(
        in_certificates,
        ["rsa_pkcs1_sha256", "rsa_pkcs1_sha384", "rsa_pkcs1_sha512"]
    );
    assert!(!default.contains("turned off") && !default.contains("outside the"));

    let classical = text(Policy::ClassicalOnly);
    assert_eq!(
        declared(&classical, "Additional key exchanges"),
        "x25519, secp384r1"
    );
    assert_eq!(
        declared(&classical, "Key-exchange policy"),
        "classical-only"
    );
    assert_eq!(
        declared(&classical, "Required profile offered and verified"),
        "yes"
    );
    assert!(
        classical
            .contains("  Hybrid post-quantum key exchange is turned off in this configuration.\n")
    );

    let required = text(Policy::HybridRequired);
    assert_eq!(
        declared(&required, "Additional key exchanges"),
        "X25519MLKEM768, SecP256r1MLKEM768"
    );
    assert_eq!(
        declared(&required, "Key-exchange policy"),
        "hybrid-required"
    );
    assert_eq!(
        declared(&required, "Required profile offered and verified"),
        "no: not offered in this configuration"
    );
    assert!(required.contains("does not offer secp256r1 on its own"));
    // Suites and signatures do not follow the policy.
    for item in [
        "Additional cipher suites",
        "Additional signature schemes verified",
        "Verified in certificates only",
    ] {
        assert_eq!(declared(&classical, item), declared(&default, item));
        assert_eq!(declared(&required, item), declared(&default, item));
    }
}

/// The note on ML-DSA follows the list of schemes verified: any ML-DSA
/// scheme in it prints the note, and a list without one prints none. It
/// says what the library can do and what the stack does not support, and
/// names no issue.
#[test]
fn the_ml_dsa_note_is_printed_exactly_when_a_scheme_is_listed() {
    use bacnet_transport::sc::ScSignatureScheme as Scheme;
    let classical = [
        Scheme::EcdsaSecp256r1Sha256,
        Scheme::EcdsaSecp384r1Sha384,
        Scheme::Ed25519,
        Scheme::RsaPssRsaeSha256,
        Scheme::RsaPkcs1Sha256,
        Scheme::from_code_point(0x0201),
    ];
    assert_eq!(ml_dsa_note(&classical), None);
    assert_eq!(ml_dsa_note(&[]), None);
    for scheme in [Scheme::MlDsa44, Scheme::MlDsa65, Scheme::MlDsa87] {
        let mut listed = classical.to_vec();
        listed.push(scheme);
        assert_eq!(ml_dsa_note(&listed), Some(ML_DSA_NOTE));
        assert_eq!(ml_dsa_note(&[scheme]), Some(ML_DSA_NOTE));
    }
    assert!(ML_DSA_NOTE.contains("can verify"));
    assert!(ML_DSA_NOTE.contains("not supported yet"));
    assert!(ML_DSA_NOTE.contains("not a statement of post-quantum authentication"));
    assert!(!ML_DSA_NOTE.contains('#'));

    // A policy's own sentence comes first, and both are printed.
    let tls = ScTlsAlgorithms::for_policy(Policy::ClassicalOnly);
    let expected: Vec<&str> = note(&tls)
        .into_iter()
        .chain(ml_dsa_note(tls.verifies()))
        .collect();
    assert_eq!(notes(&tls), expected);
    assert_eq!(
        notes(&tls).len(),
        1 + usize::from(ml_dsa_note(tls.verifies()).is_some())
    );
}

/// A declared BACnet/SC TLS role is a BACnet/SC link for the claim check,
/// whether or not the list of data links names one: a claim the link does
/// not allow is refused, and without a role the claim passes.
#[test]
fn a_declared_role_counts_as_a_secure_connect_link_for_the_claim() {
    use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};
    let tls = ScTlsAlgorithms::for_policy(Policy::PreferHybrid);
    for sc_tls in [
        PicsScTls {
            node: Some(tls.clone()),
            ..PicsScTls::default()
        },
        PicsScTls {
            hub: Some(tls.clone()),
            ..PicsScTls::default()
        },
    ] {
        assert!(sc_tls.declares_a_role());
        // The default lists BACnet/IP alone.
        let config = PicsConfig {
            sc_tls,
            ..PicsConfig::default()
        };
        config
            .check_claim(ProtocolRevision::HIGHEST_WITH_SECURE_CONNECT)
            .unwrap();
        assert_eq!(
            config.check_claim(ProtocolRevision::R24),
            Err(RevisionError::SecureConnectPort {
                claimed: ProtocolRevision::R24,
                highest: ProtocolRevision::HIGHEST_WITH_SECURE_CONNECT,
            })
        );
    }
    let no_role = PicsConfig {
        sc_tls: PicsScTls {
            generates_own_keys: true,
            ..PicsScTls::default()
        },
        ..PicsConfig::default()
    };
    assert!(!no_role.sc_tls.declares_a_role());
    no_role.check_claim(ProtocolRevision::R24).unwrap();
}

/// Offering and verifying the required profile is declared apart from
/// signing with its scheme. A device whose own key is not a P-256 key
/// verifies the profile but cannot sign with its scheme, and the PICS says
/// so and names the scheme it does sign with.
#[test]
fn signing_with_the_required_scheme_follows_the_devices_own_key() {
    for (key, signs, scheme) in [
        (
            &rcgen::PKCS_ECDSA_P256_SHA256,
            "yes",
            "ecdsa_secp256r1_sha256",
        ),
        (
            &rcgen::PKCS_ECDSA_P384_SHA384,
            "no (signs with ecdsa_secp384r1_sha384)",
            "ecdsa_secp384r1_sha384",
        ),
        (&rcgen::PKCS_ED25519, "no (signs with ed25519)", "ed25519"),
    ] {
        let tls = with_key(key);
        assert_eq!(
            tls.signs_with_required_scheme(),
            Some(signs == "yes"),
            "{scheme}"
        );
        assert!(tls.offers_and_verifies_required_profile());
        let pics = pics(tls);
        let text = pics.generate_text();
        assert_eq!(
            declared(&text, "Required profile offered and verified"),
            "yes"
        );
        assert_eq!(
            declared(&text, "Signs with the required profile's scheme"),
            signs
        );
        assert_eq!(declared(&text, "Signature scheme signed with"), scheme);
        assert!(pics.generate_markdown().contains(&format!(
            "| Signs with the required profile's scheme | {signs} |\n"
        )));
    }
}

/// A device that is a node and a hub declares each role in its own block,
/// labelled, and the two may differ; the line about generating keys follows
/// what the product says of itself.
#[test]
fn each_role_is_declared_in_its_own_labelled_block() {
    let both = PicsScTls {
        node: Some(ScTlsAlgorithms::for_policy(Policy::ClassicalOnly)),
        hub: Some(ScTlsAlgorithms::for_policy(Policy::HybridRequired)),
        generates_own_keys: false,
    };
    let pics = pics_of(both.clone());
    let text = pics.generate_text();
    let (node, hub) = (block(&text, "node"), block(&text, "hub"));
    assert!(text.find(node).unwrap() < text.find(hub).unwrap());
    assert_eq!(declared(node, "Key-exchange policy"), "classical-only");
    assert_eq!(declared(hub, "Key-exchange policy"), "hybrid-required");
    assert_eq!(
        declared(node, "Additional key exchanges"),
        "x25519, secp384r1"
    );
    assert_eq!(
        declared(hub, "Additional key exchanges"),
        "X25519MLKEM768, SecP256r1MLKEM768"
    );
    assert!(node.contains("turned off") && !node.contains("outside the"));
    assert!(hub.contains("outside the") && !hub.contains("turned off"));
    for role in [node, hub] {
        assert_eq!(
            declared(role, "Generates its own keys and signing requests"),
            "no"
        );
    }
    let markdown = pics.generate_markdown();
    let node_at = markdown.find(&format!("## {HEADING}, node\n")).unwrap();
    let hub_at = markdown.find(&format!("## {HEADING}, hub\n")).unwrap();
    assert!(node_at < hub_at);
    assert!(markdown[node_at..hub_at].contains("| Key-exchange policy | classical-only |\n"));
    assert!(markdown[hub_at..].contains("| Key-exchange policy | hybrid-required |\n"));

    // A hub alone prints the hub block alone.
    let hub_only = pics_of(PicsScTls {
        node: None,
        ..both.clone()
    })
    .generate_text();
    assert!(hub_only.contains(&format!("--- {HEADING}, hub ---\n")));
    assert!(!hub_only.contains(&format!("{HEADING}, node")));

    let generating = pics_of(PicsScTls {
        generates_own_keys: true,
        ..both
    })
    .generate_text();
    for role in ["node", "hub"] {
        assert_eq!(
            declared(
                block(&generating, role),
                "Generates its own keys and signing requests"
            ),
            "yes"
        );
    }
}

/// A running server's node declaration is its own. Left out it is filled
/// in, the same value stands, and a different one is refused with both
/// values in the error; the hub role and the keys line are the caller's.
#[test]
fn a_running_servers_node_declaration_is_its_own() {
    let running = ScTlsAlgorithms::for_policy(Policy::PreferHybrid);
    let hub = ScTlsAlgorithms::for_policy(Policy::ClassicalOnly);

    let mut declared = PicsScTls {
        hub: Some(hub.clone()),
        generates_own_keys: true,
        ..PicsScTls::default()
    };
    declared.declare_running_node(&running).unwrap();
    assert_eq!(declared.node.as_ref(), Some(&running));
    assert_eq!(
        (declared.hub.as_ref(), declared.generates_own_keys),
        (Some(&hub), true)
    );

    // The same declaration again changes nothing.
    let before = declared.clone();
    declared.declare_running_node(&running).unwrap();
    assert_eq!(declared, before);

    for other in [Policy::ClassicalOnly, Policy::HybridRequired] {
        let given = ScTlsAlgorithms::for_policy(other);
        let mut declared = PicsScTls {
            node: Some(given.clone()),
            ..PicsScTls::default()
        };
        let refused = declared.declare_running_node(&running).unwrap_err();
        assert_eq!((refused.given(), refused.running()), (&given, &running));
        // Refused, not overwritten in passing.
        assert_eq!(declared.node.as_ref(), Some(&given));
        // The message names what differs: the policy and, with it, the
        // groups; nothing that is the same.
        assert_eq!(
            refused.differences(),
            [
                format!("the key-exchange policy (declared {other}, running prefer-hybrid)"),
                "the key-exchange groups".to_string(),
            ]
        );
        let message = refused.to_string();
        assert!(
            message.contains(&format!(
                "for the node role differs from the configuration this server runs; they \
                 differ in: the key-exchange policy (declared {other}, running \
                 prefer-hybrid), the key-exchange groups;"
            )),
            "{message}"
        );
        assert!(!message.contains("cipher suites") && !message.contains("signing scheme"));
    }

    // Under one policy the signing scheme can be all that differs: a
    // declaration read without a key beside a server that has one. The
    // message says so and does not say the policy differs.
    let keyed = with_key(&rcgen::PKCS_ECDSA_P256_SHA256);
    let mut declared = PicsScTls {
        node: Some(running.clone().with_hub_check(ScHubCheck::default())),
        ..PicsScTls::default()
    };
    let refused = declared.declare_running_node(&keyed).unwrap_err();
    assert_eq!(
        refused.differences(),
        ["the signing scheme (declared none: read without a key, running ecdsa_secp256r1_sha256)"]
    );
    assert!(!refused.to_string().contains("policy"), "{refused}");
}

/// A mismatch in a part this wording has no words for still names
/// something: the list is never empty, so the message never ends on its
/// colon.
#[test]
fn a_mismatch_with_no_named_part_says_other_settings() {
    let running = ScTlsAlgorithms::for_policy(Policy::PreferHybrid);
    assert_eq!(worded(&[], &running, &running), ["other settings"]);
    assert_eq!(
        worded(&[ScTlsAlgorithmsPart::Versions], &running, &running),
        ["the TLS versions"]
    );
}

/// Without a declaration there is no section, and the section never uses a
/// word that would read as a test result.
#[test]
fn no_declaration_prints_no_section_and_the_wording_claims_nothing() {
    for empty in [
        PicsScTls::default(),
        // The keys line alone declares no role, so prints nothing.
        PicsScTls {
            generates_own_keys: true,
            ..PicsScTls::default()
        },
    ] {
        let plain = pics_of(empty);
        assert!(!plain.generate_text().contains(HEADING));
        assert!(!plain.generate_markdown().contains(HEADING));
    }

    for policy in Policy::ALL.iter().copied() {
        let pics = pics(ScTlsAlgorithms::for_policy(policy));
        let markdown = pics.generate_markdown();
        assert!(markdown.contains(&format!("## {HEADING}, node\n\n| Item | Declared |\n")));
        let printed = format!("{}{markdown}", pics.generate_text()).to_lowercase();
        for word in ["conformant", "compliant", "certified"] {
            assert!(!printed.contains(word), "{policy}: {word}");
        }
    }
}
