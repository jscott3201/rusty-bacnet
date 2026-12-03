//! The guard on the PICS's BACnet/SC TLS section (#2871): what it prints is
//! what a TLS configuration of that policy can negotiate, and nothing else.

use bacnet_objects::database::ObjectDatabase;
use bacnet_transport::sc::{ScKeyExchangePolicy as Policy, ScTlsAlgorithms};

use super::*;
use crate::pics::{PicsConfig, generate_pics};
use crate::server::ServerConfig;

fn pics(tls: Option<ScTlsAlgorithms>) -> crate::pics::Pics {
    let config = PicsConfig {
        sc_tls: tls,
        ..PicsConfig::default()
    };
    generate_pics(&ObjectDatabase::new(), &ServerConfig::default(), &config)
}

/// The declared value of `item` in the text rendering.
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

/// PICS and configuration cannot drift: for every policy, each printed list
/// is the list read back from the provider a configuration of that policy
/// is built with, in both renderings.
#[test]
fn the_section_prints_what_the_configuration_negotiates() {
    for policy in Policy::ALL.iter().copied() {
        let tls = ScTlsAlgorithms::for_policy(policy);
        let beyond = tls.beyond_required_profile();
        let pics = pics(Some(tls.clone()));
        let text = pics.generate_text();
        let markdown = pics.generate_markdown();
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
            assert_eq!(declared(&text, item), expected, "{policy}: {item}");
            assert!(
                markdown.contains(&format!("| {item} | {expected} |\n")),
                "{policy}: {item} in\n{markdown}"
            );
        }
        // Every printed name is a registry name: nothing the stack offers
        // falls back to a bare code point.
        let section = &text[text.find(HEADING).unwrap()..];
        let section = &section[..section.find("\n\n").unwrap()];
        assert!(!section.contains("0x"), "{section}");
        // Every policy but the default says what it changes.
        assert_eq!(note(&tls).is_some(), policy != Policy::PreferHybrid);
        // Read without a key, so the signing line says so.
        assert_eq!(
            declared(&text, "Signature scheme signed with"),
            SIGNS_WITH_UNKNOWN
        );
        assert_eq!(
            declared(&text, "Required TLS 1.3 profile"),
            if tls.covers_required_profile() {
                "supported"
            } else {
                "not offered in this configuration"
            }
        );
    }
}

/// The declaration under each policy in a build without the FIPS module,
/// spelled out: a change to what the stack offers has to change this test.
#[test]
fn the_declared_lists_by_policy() {
    let text = |policy| pics(Some(ScTlsAlgorithms::for_policy(policy))).generate_text();

    let default = text(Policy::PreferHybrid);
    assert!(default.contains(&format!("--- {HEADING} ---\n")));
    assert_eq!(declared(&default, "Required TLS 1.3 profile"), "supported");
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
        declared(&classical, "Required TLS 1.3 profile"),
        "supported"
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
        declared(&required, "Required TLS 1.3 profile"),
        "not offered in this configuration"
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

/// Without a declaration there is no section, and the section never uses a
/// word that would read as a test result.
#[test]
fn no_declaration_prints_no_section_and_the_wording_claims_nothing() {
    let plain = pics(None);
    assert!(!plain.generate_text().contains(HEADING));
    assert!(!plain.generate_markdown().contains(HEADING));

    for policy in Policy::ALL.iter().copied() {
        let pics = pics(Some(ScTlsAlgorithms::for_policy(policy)));
        let markdown = pics.generate_markdown();
        assert!(markdown.contains(&format!("## {HEADING}\n\n| Item | Declared |\n")));
        let printed = format!("{}{markdown}", pics.generate_text()).to_lowercase();
        for word in ["conformant", "compliant", "certified"] {
            assert!(!printed.contains(word), "{policy}: {word}");
        }
    }
}
