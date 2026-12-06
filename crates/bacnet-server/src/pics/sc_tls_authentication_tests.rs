//! The PICS states the authentication policy the configuration runs
//! (#2872): under `ml-dsa-required` the ML-DSA-only mode, under the default
//! that the ML-DSA schemes are verified beside the classical ones.

use bacnet_test_pki::{Ca, KeyAlg, Spec};
use bacnet_transport::sc::{ScAuthenticationPolicy as Authentication, ScKeyExchangePolicy};
use bacnet_transport::sc_tls::ScNodeTlsConfig;

use super::*;

/// A node configuration whose CA, certificate and key are all of `alg`,
/// under the default policies.
fn ml_dsa_node(alg: KeyAlg) -> ScNodeTlsConfig {
    let ca = Ca::root(Spec::new().key(alg));
    let leaf = ca.leaf(Spec::names(["node"]).key(alg));
    ScNodeTlsConfig::from_der(vec![ca.der()], leaf.chain(), leaf.key().der()).unwrap()
}

/// The same configuration under `ml-dsa-required`, as a site sets it.
fn required(alg: KeyAlg) -> ScTlsAlgorithms {
    ml_dsa_node(alg)
        .with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)
        .unwrap()
        .with_authentication_policy(Authentication::MlDsaRequired)
        .unwrap()
        .algorithms()
}

/// Under `ml-dsa-required` the block names the policy, lists the two
/// ML-DSA schemes as all it verifies, says the required profile is not
/// offered, and carries the sentence on the ML-DSA-only mode in place of
/// the default's.
#[test]
fn the_ml_dsa_only_mode_is_stated() {
    for (alg, signs) in [(KeyAlg::MlDsa65, "mldsa65"), (KeyAlg::MlDsa87, "mldsa87")] {
        let tls = required(alg);
        assert_eq!(tls.authentication_policy(), Authentication::MlDsaRequired);
        let pics = pics(tls.clone());
        let (text, markdown) = (pics.generate_text(), pics.generate_markdown());
        let node = block(&text, "node");
        for (item, expected) in [
            ("Authentication policy", "ml-dsa-required"),
            ("Key-exchange policy", "hybrid-required"),
            (
                "Required profile offered and verified",
                "no: not offered in this configuration",
            ),
            ("Additional signature schemes verified", "mldsa65, mldsa87"),
            ("Verified in certificates only", "none"),
            ("Signature scheme signed with", signs),
        ] {
            assert_eq!(declared(node, item), expected, "{alg:?}: {item}");
            assert!(
                markdown.contains(&format!("| {item} | {expected} |\n")),
                "{alg:?}: {item} in\n{markdown}"
            );
        }
        assert_eq!(
            declared(node, "Signs with the required profile's scheme"),
            format!("no (signs with {signs})")
        );
        for rendering in [node, markdown.as_str()] {
            assert!(rendering.contains(ML_DSA_ONLY_NOTE), "{rendering}");
            assert!(!rendering.contains(ML_DSA_NOTE), "{rendering}");
        }
        assert!(notes(&tls).contains(&ML_DSA_ONLY_NOTE));
    }
}

/// The same ML-DSA files under the default policy: the policy is named as
/// the default, the classical schemes are still verified, and the sentence
/// says the list is no statement of post-quantum authentication. The switch
/// is the policy, not the device's key.
#[test]
fn the_default_policy_keeps_the_sentence_that_claims_nothing() {
    let tls = ml_dsa_node(KeyAlg::MlDsa65).algorithms();
    assert_eq!(tls.authentication_policy(), Authentication::AnySupported);
    let pics = pics(tls.clone());
    let (text, markdown) = (pics.generate_text(), pics.generate_markdown());
    let node = block(&text, "node");
    assert_eq!(declared(node, "Authentication policy"), "any-supported");
    assert_eq!(declared(node, "Signature scheme signed with"), "mldsa65");
    assert_eq!(
        declared(node, "Required profile offered and verified"),
        "yes"
    );
    for rendering in [node, markdown.as_str()] {
        assert!(rendering.contains(ML_DSA_NOTE), "{rendering}");
        assert!(!rendering.contains(ML_DSA_ONLY_NOTE), "{rendering}");
    }
}

/// The sentence follows the policy alone under `ml-dsa-required`, whatever
/// the list; neither sentence names an issue or says what is not built.
#[test]
fn each_sentence_says_what_the_configuration_runs() {
    use bacnet_transport::sc::ScSignatureScheme as Scheme;
    for verified in [&[][..], &[Scheme::MlDsa65], &[Scheme::EcdsaSecp256r1Sha256]] {
        assert_eq!(
            ml_dsa_note(Authentication::MlDsaRequired, verified),
            Some(ML_DSA_ONLY_NOTE)
        );
    }
    assert!(ML_DSA_ONLY_NOTE.contains("ml-dsa-required authentication policy"));
    assert!(ML_DSA_ONLY_NOTE.contains("ML-DSA-65 and ML-DSA-87 signatures alone"));
    assert!(ML_DSA_ONLY_NOTE.contains("outside the required profile"));
    for sentence in [ML_DSA_NOTE, ML_DSA_ONLY_NOTE] {
        assert!(!sentence.contains('#'), "{sentence}");
        assert!(!sentence.contains("not supported"), "{sentence}");
        for word in ["conformant", "compliant", "certified"] {
            assert!(!sentence.to_lowercase().contains(word), "{sentence}");
        }
    }
}

/// A declaration under another authentication policy than the running
/// server's is refused, and the message names both.
#[test]
fn a_running_servers_different_authentication_policy_is_named() {
    let running = required(KeyAlg::MlDsa65);
    let given = ml_dsa_node(KeyAlg::MlDsa65)
        .with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)
        .unwrap()
        .algorithms();
    let mut declared = PicsScTls {
        node: Some(given),
        ..PicsScTls::default()
    };
    let refused = declared.declare_running_node(&running).unwrap_err();
    assert_eq!(
        refused.differences(),
        [
            "the authentication policy (declared any-supported, running ml-dsa-required)",
            "the signature schemes verified",
        ]
    );
}
