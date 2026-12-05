//! The authentication policy as every front end shows it (#2872): its
//! note, the pairing rule, the report's fields and line, and the hint.

use super::*;
use bacnet_transport::sc::{
    ScKeyExchangeGroup, ScPublicKeyAlgorithm, ScSignatureAlgorithm, ScTlsAlert,
};
use serde_json::json;

const REQUIRED: ScAuthenticationPolicy = ScAuthenticationPolicy::MlDsaRequired;
const DEFAULT: ScAuthenticationPolicy = ScAuthenticationPolicy::AnySupported;

fn session(policy: ScAuthenticationPolicy) -> ScTlsSession {
    ScTlsSession::for_tests(
        ScKeyExchangePolicy::HybridRequired,
        Some(ScKeyExchangeGroup::X25519Mlkem768),
        ScCertificateAlgorithms::new(ScPublicKeyAlgorithm::MlDsa65, ScSignatureAlgorithm::MlDsa65),
    )
    .with_authentication_policy(policy)
}

/// Only the default has no note, so a policy added later fails here until
/// it says what it changes.
#[test]
fn only_the_default_authentication_policy_has_no_note() {
    for policy in ScAuthenticationPolicy::ALL.iter().copied() {
        assert_eq!(
            authentication_note(policy).is_none(),
            policy == DEFAULT,
            "{policy}"
        );
    }
    let note = authentication_note(REQUIRED).unwrap();
    assert!(note.starts_with("not the default, and outside"), "{note}");
    assert!(note.contains("ML-DSA-65 or ML-DSA-87"), "{note}");
}

/// The pairing is the transport's own rule, for every pair of policies:
/// what is needed is named exactly when the pair is refused.
#[test]
fn the_pairing_is_the_transports_rule() {
    for authentication in ScAuthenticationPolicy::ALL.iter().copied() {
        for key_exchange in ScKeyExchangePolicy::ALL.iter().copied() {
            let needed = authentication
                .required_key_exchange()
                .filter(|needed| *needed != key_exchange);
            assert_eq!(
                authentication_needs(authentication, key_exchange),
                needed,
                "{authentication} with {key_exchange}"
            );
        }
    }
    assert_eq!(
        authentication_needs(REQUIRED, ScKeyExchangePolicy::PreferHybrid),
        Some(ScKeyExchangePolicy::HybridRequired)
    );
    assert_eq!(
        authentication_needs(REQUIRED, ScKeyExchangePolicy::ClassicalOnly),
        Some(ScKeyExchangePolicy::HybridRequired)
    );
    assert_eq!(
        authentication_needs(REQUIRED, ScKeyExchangePolicy::HybridRequired),
        None
    );
}

/// The report carries the session's policy under two stable names, and the
/// line a terminal prints marks a policy other than the default.
#[test]
fn the_report_names_the_policy_the_session_ran_under() {
    let report = ScTlsReport::of(&session(DEFAULT));
    assert_eq!(report.authentication_policy, "any-supported");
    assert_eq!(report.authentication_policy_note, None);
    assert_eq!(report.authentication_text(), "any-supported");
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["authentication_policy"], json!("any-supported"));
    assert_eq!(json["authentication_policy_note"], json!(null));
    // The default has no line of its own.
    assert!(report.lines().iter().all(|(label, _)| *label != "Auth"));

    let report = ScTlsReport::of(&session(REQUIRED));
    assert_eq!(report.authentication_policy, "ml-dsa-required");
    assert_eq!(
        report.authentication_policy_note,
        authentication_note(REQUIRED)
    );
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["authentication_policy"], json!("ml-dsa-required"));
    assert_eq!(
        json["authentication_policy_note"],
        json!(authentication_note(REQUIRED).unwrap())
    );
    let lines = report.lines();
    let (_, text) = lines
        .iter()
        .find(|(label, _)| *label == "Auth")
        .expect("an Auth line");
    assert!(
        text.starts_with("ml-dsa-required [!] not the default"),
        "{text}"
    );
    // The line sits under the key-exchange policy's.
    let labels: Vec<_> = lines.iter().map(|(label, _)| *label).collect();
    let policy = labels.iter().position(|label| *label == "Policy").unwrap();
    assert_eq!(labels[policy + 1], "Auth");
}

/// Every refusal's hint names both policies, gives the one remedy and
/// never offers a lower policy or a classical certificate as the answer.
#[test]
fn a_refusal_hint_names_both_policies_and_the_remedy() {
    use ScAuthenticationCertificateFault as Fault;
    use ScAuthenticationFailure as Failure;
    let alert = ScTlsAlert::Other(40);
    let hybrid = ScKeyExchangePolicy::HybridRequired;
    for (failure, says) in [
        (
            Failure::refused_offer(REQUIRED, hybrid, alert),
            "before the peer sent a certificate",
        ),
        (
            Failure::peer_certificate(REQUIRED, Fault::SignatureAlgorithm),
            "signed with an algorithm this end does not verify",
        ),
        (
            Failure::peer_certificate(REQUIRED, Fault::IssuerKeyAlgorithm),
            "the key it should verify with is of another kind",
        ),
        (
            Failure::peer_certificate(REQUIRED, Fault::UnknownIssuer),
            "No CA this end trusts issued the peer's certificate",
        ),
        (
            Failure::handshake_signature(REQUIRED),
            "a scheme this end did not offer",
        ),
        (
            Failure::no_client_certificate(REQUIRED),
            "The client presented no certificate",
        ),
        (
            Failure::no_common_scheme(REQUIRED),
            "no signature scheme this end's own key signs with",
        ),
        (
            Failure::outside_policy(REQUIRED),
            "whose key is outside the policy",
        ),
    ] {
        let hint = authentication_hint(failure);
        assert!(
            hint.starts_with(
                "Authentication policy ml-dsa-required, with key-exchange policy \
                 hybrid-required: "
            ),
            "{hint}"
        );
        assert!(hint.contains(says), "{hint}");
        assert!(
            hint.contains("an ML-DSA-65 or ML-DSA-87 certificate chain and key for the peer"),
            "{hint}"
        );
        assert!(
            hint.contains("a classical certificate is never the answer"),
            "{hint}"
        );
        assert!(
            hint.contains("bacnet sc-check --sc-authentication ml-dsa-required"),
            "{hint}"
        );
        assert!(hint.ends_with(NEVER_LOWER), "{hint}");
        for lower in ["any-supported", "prefer-hybrid", "classical-only"] {
            assert!(!hint.contains(lower), "{hint}");
        }
    }
    // The one refusal that travels unauthenticated before any certificate
    // says so, as the key-exchange hint does.
    let refused = authentication_hint(Failure::refused_offer(REQUIRED, hybrid, alert));
    assert!(refused.contains(FORGEABLE), "{refused}");
    assert!(
        refused.contains("without a hybrid key-exchange group"),
        "{refused}"
    );
    // It is ambiguous between the two policies, so it gives both remedies,
    // and it alone does.
    let other_remedy = "or a hybrid key-exchange group on the peer";
    assert!(refused.contains(other_remedy), "{refused}");
    assert!(
        refused.contains("this failure does not say which of two it is"),
        "{refused}"
    );
    // A client that offers no ML-DSA scheme needs to verify ML-DSA, not
    // only to hold an ML-DSA certificate.
    let offer = authentication_hint(Failure::no_common_scheme(REQUIRED));
    assert!(
        offer.contains("a peer that verifies ML-DSA signatures"),
        "{offer}"
    );
    let unambiguous = authentication_hint(Failure::no_client_certificate(REQUIRED));
    assert!(
        !unambiguous.contains("verifies ML-DSA signatures"),
        "{unambiguous}"
    );
    assert!(!unambiguous.contains(other_remedy), "{unambiguous}");

    // Under the default policy the one refusal there is, an offer this
    // end's key cannot answer, names that policy alone and no ML-DSA file
    // check.
    let hint = authentication_hint(Failure::no_common_scheme(DEFAULT));
    assert!(
        hint.starts_with("Authentication policy any-supported: "),
        "{hint}"
    );
    // It holds for a P-384 hub and a client with the required profile
    // alone, where neither end has anything to do with ML-DSA.
    for words in [
        "the client does not verify the algorithm of this end's certificate",
        "only the standard's required profile (ECDSA on P-256) does this to a P-384, RSA or \
         ML-DSA certificate",
        "a certificate for this end of an algorithm the client verifies",
    ] {
        assert!(hint.contains(words), "{hint}");
    }
    assert!(!hint.contains("sc-check"), "{hint}");
    assert!(hint.ends_with(NEVER_LOWER), "{hint}");
}
