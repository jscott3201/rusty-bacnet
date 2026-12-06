use super::*;

use ScAuthenticationCertificateFault as Fault;
use ScAuthenticationFailure as Failure;
use ScAuthenticationPolicy as P;

#[test]
fn the_default_is_any_supported_and_the_names_read_back() {
    assert_eq!(P::default(), P::AnySupported);
    assert_eq!(P::ALL, [P::AnySupported, P::MlDsaRequired]);
    assert_eq!(P::AnySupported.to_string(), "any-supported");
    assert_eq!(P::MlDsaRequired.to_string(), "ml-dsa-required");
    for policy in P::ALL.iter().copied() {
        assert_eq!(policy.as_str().parse::<P>(), Ok(policy));
    }
}

/// Only the two names are read: no other spelling selects the opt-in mode,
/// and none falls back to the default.
#[test]
fn every_other_name_is_refused() {
    for name in [
        "",
        "ml-dsa",
        "mldsa-required",
        "ML-DSA-REQUIRED",
        "ml-dsa-required ",
        "any",
        "AnySupported",
        "ml_dsa_required",
    ] {
        let error = name.parse::<P>().unwrap_err();
        assert_eq!(error, ScAuthenticationPolicyParseError, "{name:?}");
        let text = error.to_string();
        assert!(text.contains("any-supported") && text.contains("ml-dsa-required"));
    }
}

fn every_failure(policy: P) -> [Failure; 8] {
    [
        Failure::refused_offer(
            policy,
            ScKeyExchangePolicy::HybridRequired,
            ScTlsAlert::Other(40),
        ),
        Failure::peer_certificate(policy, Fault::SignatureAlgorithm),
        Failure::peer_certificate(policy, Fault::IssuerKeyAlgorithm),
        Failure::peer_certificate(policy, Fault::UnknownIssuer),
        Failure::handshake_signature(policy),
        Failure::no_client_certificate(policy),
        Failure::no_common_scheme(policy),
        Failure::outside_policy(policy),
    ]
}

#[test]
fn every_failure_names_its_policy() {
    for policy in P::ALL.iter().copied() {
        for failure in every_failure(policy) {
            assert_eq!(failure.policy(), policy);
            let text = failure.to_string();
            assert!(text.contains(policy.as_str()), "{failure:?}: {text}");
        }
    }
}

/// A refused offer is ambiguous: the alert a peer sends for want of an
/// ML-DSA key is the one it sends for want of a hybrid group. The verdict
/// carries both policies and its text names both.
#[test]
fn a_refused_offer_names_both_policies_and_the_alert() {
    let failure = Failure::refused_offer(
        P::MlDsaRequired,
        ScKeyExchangePolicy::HybridRequired,
        ScTlsAlert::Other(40),
    );
    assert_eq!(
        failure.key_exchange_policy(),
        Some(ScKeyExchangePolicy::HybridRequired)
    );
    let text = failure.to_string();
    for part in [
        "ml-dsa-required",
        "hybrid-required",
        "handshake_failure (40)",
        "any station on the network path",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    // Every other verdict is this policy's alone.
    for other in &every_failure(P::MlDsaRequired)[1..] {
        assert_eq!(other.key_exchange_policy(), None, "{other:?}");
    }
}

/// No refusal's text tells an operator to issue a classical certificate.
#[test]
fn no_failure_suggests_a_classical_certificate() {
    for failure in every_failure(P::MlDsaRequired) {
        let text = failure.to_string().to_lowercase();
        for word in ["ecdsa", "rsa", "ed25519", "p-256", "lower the policy"] {
            assert!(!text.contains(word), "{failure:?}: {text}");
        }
    }
}
