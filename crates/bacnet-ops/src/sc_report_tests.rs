use super::*;
use bacnet_transport::sc::{
    ScKeyExchangeGroup, ScKeyPinOutcome, ScPeerChainLimit, ScPeerNameOutcome, ScPublicKeyAlgorithm,
    ScSignatureAlgorithm, ScSignatureScheme, ScTlsAlert,
};
use serde_json::json;

fn p256() -> ScCertificateAlgorithms {
    ScCertificateAlgorithms::new(
        ScPublicKeyAlgorithm::EcP256,
        ScSignatureAlgorithm::EcdsaSha256,
    )
}

fn hybrid() -> ScTlsSession {
    ScTlsSession::for_tests(
        ScKeyExchangePolicy::PreferHybrid,
        Some(ScKeyExchangeGroup::X25519Mlkem768),
        p256(),
    )
}

/// The field names and the decoded values every surface serializes.
#[test]
fn a_report_serializes_decoded_names_under_stable_field_names() {
    let report = ScTlsReport::of(&hybrid());
    assert_eq!(
        serde_json::to_value(&report).unwrap(),
        json!({
            "side": "dialled",
            "key_exchange_policy": "prefer-hybrid",
            "key_exchange_policy_note": null,
            "key_exchange_fips_fallback": false,
            "authentication_policy": "any-supported",
            "authentication_policy_note": null,
            "key_exchange_group": "X25519MLKEM768",
            "key_exchange_kind": "hybrid",
            "tls_version": "TLS 1.3",
            "cipher_suite": "TLS_AES_256_GCM_SHA384",
            "handshake": "full",
            "hello_retry": false,
            "leaf": { "public_key": "ECDSA P-256", "signature": "ecdsa-with-SHA256" },
            "leaf_authentication": "leaf-classical",
            "presented": [],
            "presented_omitted": 0,
            "peer_name": "matched",
            "key_pin": "none-set",
            "peer_chain_limit": 4,
            "peer_signature_scheme": "ecdsa_secp256r1_sha256",
        })
    );
    assert_eq!(
        report.summary(),
        "TLS 1.3 · TLS_AES_256_GCM_SHA384 · X25519MLKEM768 (hybrid)"
    );
    assert_eq!(
        report.handshake_text(),
        "full handshake, no HelloRetryRequest"
    );
    assert_eq!(report.policy_text(), "prefer-hybrid");
}

/// A resumed handshake has no retry to report, the presented certificates
/// are labelled as such, and a group without a name falls back to its code
/// point and is never called classical.
#[test]
fn resumed_presented_and_unnamed_values_read_as_what_they_are() {
    let session = ScTlsSession::for_tests(
        ScKeyExchangePolicy::ClassicalOnly,
        Some(ScKeyExchangeGroup::from_code_point(0x6399)),
        p256(),
    )
    .resumed_with_presented(
        vec![ScCertificateAlgorithms::new(
            ScPublicKeyAlgorithm::MlDsa65,
            ScSignatureAlgorithm::MlDsa65,
        )],
        3,
    );
    let report = ScTlsReport::of(&session);
    assert_eq!(report.side, "accepted");
    assert_eq!(report.handshake_text(), "resumed handshake");
    assert_eq!(report.hello_retry, None);
    assert_eq!(report.key_exchange_group.as_deref(), Some("group 0x6399"));
    assert_eq!(report.key_exchange_kind, "unknown");
    // A presented ML-DSA certificate never changes what the leaf says.
    assert_eq!(report.leaf_authentication, "leaf-classical");
    let lines = report.lines();
    let text = |label: &str| -> Vec<&str> {
        lines
            .iter()
            .filter(|(l, _)| *l == label)
            .map(|(_, text)| text.as_str())
            .collect()
    };
    assert_eq!(
        text("Leaf"),
        ["ECDSA P-256, signed with ecdsa-with-SHA256 (leaf only; the path above it is not judged)"]
    );
    assert_eq!(
        text("Presented"),
        [
            "1 ML-DSA-65, signed with ML-DSA-65 (as presented, not verified)",
            "3 more, not decoded"
        ]
    );
    let policy = text("Policy")[0];
    assert!(
        policy.starts_with("classical-only [!] not the default"),
        "{policy}"
    );
}

/// A configured prefer-hybrid that the FIPS guard lowered is shown as
/// that: the policy in force, marked, with the configured policy and the
/// fall-back named, and not as a chosen classical-only.
#[test]
fn a_fips_fall_back_names_the_configured_policy() {
    let chosen = ScTlsSession::for_tests(
        ScKeyExchangePolicy::ClassicalOnly,
        Some(ScKeyExchangeGroup::X25519),
        p256(),
    );
    let fell_back = ScTlsSession::for_tests(
        ScKeyExchangePolicy::PreferHybrid,
        Some(ScKeyExchangeGroup::X25519),
        p256(),
    )
    .after_fips_fallback();
    assert!(!chosen.key_exchange_fips_fallback() && fell_back.key_exchange_fips_fallback());

    let report = ScTlsReport::of(&fell_back);
    assert_eq!(report.key_exchange_policy, "classical-only");
    assert!(report.key_exchange_fips_fallback);
    assert_eq!(report.key_exchange_policy_note, Some(FIPS_FALLBACK_NOTE));
    let text = report.policy_text();
    assert!(
        text.starts_with("classical-only [!] configured prefer-hybrid, fell back: "),
        "{text}"
    );
    assert!(text.contains("FIPS module cannot run ML-KEM"), "{text}");
    assert!(!text.contains("not the default"), "{text}");
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["key_exchange_fips_fallback"], json!(true));

    let report = ScTlsReport::of(&chosen);
    assert!(!report.key_exchange_fips_fallback);
    assert!(
        report
            .policy_text()
            .starts_with("classical-only [!] not the default")
    );
    assert_eq!(
        policy_note_after(ScKeyExchangePolicy::ClassicalOnly, true),
        Some(FIPS_FALLBACK_NOTE)
    );
}

/// Both policies outside the default carry a marker; the default has none.
#[test]
fn only_the_default_policy_has_no_note() {
    assert_eq!(policy_note(ScKeyExchangePolicy::PreferHybrid), None);
    let classical = policy_note(ScKeyExchangePolicy::ClassicalOnly).unwrap();
    assert!(classical.contains("not the default") && classical.contains("classical"));
    let required = policy_note(ScKeyExchangePolicy::HybridRequired).unwrap();
    assert!(
        required.contains("outside the standard's required profile"),
        "{required}"
    );
    let report = ScTlsReport::of(&ScTlsSession::for_tests(
        ScKeyExchangePolicy::HybridRequired,
        Some(ScKeyExchangeGroup::X25519Mlkem768),
        p256(),
    ));
    assert_eq!(report.key_exchange_policy_note, Some(required));
}

/// The hint names the policy, says the cause can be forged, says what to
/// check, and never offers a lower policy.
#[test]
fn a_refusal_hint_says_the_cause_can_be_forged_and_never_lowers_the_policy() {
    let policy = ScKeyExchangePolicy::HybridRequired;
    let failures = [
        ScKeyExchangeFailure::no_common_group(policy),
        ScKeyExchangeFailure::refused_offer(policy, ScTlsAlert::Other(40)),
        ScKeyExchangeFailure::outside_policy(policy, Some(ScKeyExchangeGroup::X25519)),
    ];
    for failure in failures {
        let hint = key_exchange_hint(failure);
        assert!(
            hint.starts_with("Key-exchange policy hybrid-required:"),
            "{hint}"
        );
        assert!(hint.contains("A station on the network path can cause the same failure"));
        assert!(hint.contains("its documentation or its PICS"), "{hint}");
        assert!(hint.ends_with(NEVER_LOWER), "{hint}");
        // No remedy names a weaker setting.
        for lower in ["classical-only", "prefer-hybrid", "--sc-key-exchange"] {
            assert!(!hint.contains(lower), "{hint}");
        }
    }
}

/// The session list is ordered by VMAC.
#[test]
fn peer_sessions_are_ordered() {
    let session = hybrid();
    let address: std::net::SocketAddr = "192.0.2.7:50000".parse().unwrap();
    let uuid = [0x11; 16];
    let vmacs: Vec<[u8; 6]> = (0..5u8).rev().map(|n| [2, 0, 0, 0, 0, n]).collect();
    let listed = peer_sessions(vmacs.iter().map(|vmac| (vmac, &uuid, address, &session)));
    assert_eq!(listed.len(), 5);
    assert_eq!(listed[0].vmac, "02:00:00:00:00:00");
    assert_eq!(listed[1].vmac, "02:00:00:00:00:01");
    assert_eq!(listed[0].device_uuid, "11".repeat(16));
    assert_eq!(listed[0].peer_address, "192.0.2.7:50000");
    assert_eq!(listed[0].tls.key_exchange_kind, "hybrid");
}

/// A refusal as data: the kind by name, the policy, the group for a
/// handshake that ended outside the policy, and the hint.
#[test]
fn a_refusal_report_names_the_kind_and_carries_the_hint() {
    use bacnet_transport::sc::{ScKeyExchangeGroup, ScTlsAlert};
    let policy = ScKeyExchangePolicy::HybridRequired;
    for (failure, kind, negotiated) in [
        (
            ScKeyExchangeFailure::no_common_group(policy),
            "no-common-group",
            None,
        ),
        (
            ScKeyExchangeFailure::refused_offer(policy, ScTlsAlert::Other(40)),
            "refused-offer",
            None,
        ),
        (
            ScKeyExchangeFailure::outside_policy(policy, Some(ScKeyExchangeGroup::X25519)),
            "outside-policy",
            Some(ScKeyExchangeGroup::X25519.to_string()),
        ),
    ] {
        let report = ScKeyExchangeFailureReport::of(failure);
        assert_eq!(report.kind, kind);
        assert_eq!(report.policy, "hybrid-required");
        assert_eq!(report.negotiated, negotiated);
        assert_eq!(report.detail, failure.to_string());
        assert_eq!(report.hint, key_exchange_hint(failure));
        let json = serde_json::to_value(&report).unwrap();
        let mut names: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
        names.sort();
        assert_eq!(names, ["detail", "hint", "kind", "negotiated", "policy"]);
    }
}

/// The hub identity outcomes (#2855): each read on its own line, a name
/// accepted without a match marked, and nothing on the accepting side.
#[test]
fn the_identity_line_says_what_the_dial_learned() {
    let identity = |name, pin| {
        let report = ScTlsReport::of(&hybrid().with_identity(name, pin));
        let line = report
            .lines()
            .into_iter()
            .find(|(label, _)| *label == "Identity")
            .map(|(_, text)| text);
        assert_eq!(line, report.identity_text());
        (report.peer_name, report.key_pin, line)
    };
    use ScKeyPinOutcome as Pin;
    use ScPeerNameOutcome as Name;
    assert_eq!(
        identity(Name::Matched, Pin::NoneSet),
        (
            "matched",
            "none-set",
            Some("the certificate names the dialled host".into())
        )
    );
    assert_eq!(
        identity(Name::NotMatched, Pin::NoneSet),
        (
            "not-matched",
            "none-set",
            Some(
                "[!] the certificate does not name the dialled host: accepted with the hub \
                 name check off; no key pin set"
                    .into()
            )
        )
    );
    assert_eq!(
        identity(Name::NotMatched, Pin::Matched).2.as_deref(),
        Some(
            "[!] the certificate does not name the dialled host: accepted with the hub name \
             check off; the key matched a hub key pin"
        )
    );
    assert_eq!(
        identity(Name::Matched, Pin::Matched).2.as_deref(),
        Some("the certificate names the dialled host; the key matched a hub key pin")
    );
    assert_eq!(
        identity(Name::NotObserved, Pin::NoneSet).2.as_deref(),
        Some("resumed session, checked when it began")
    );
    assert_eq!(
        identity(Name::NotChecked, Pin::NoneSet),
        ("not-checked", "none-set", None)
    );
    // A resumed accepted session has no identity line.
    let accepted = hybrid().resumed_with_presented(Vec::new(), 0);
    assert_eq!(ScTlsReport::of(&accepted).identity_text(), None);
}

/// The label's text among the `(label, text)` lines of `report`.
fn line(report: &ScTlsReport, label: &str) -> Option<String> {
    report
        .lines()
        .into_iter()
        .find(|(l, _)| *l == label)
        .map(|(_, text)| text)
}

/// The peer chain limit (#2902) and the peer's handshake signature (#2904)
/// as the session recorded them: the limit as a count, the scheme by its
/// name, its code point when it has none, and `not-observed` on a resumed
/// session; each on a line of its own.
#[test]
fn the_chain_limit_and_signature_read_as_the_session_recorded_them() {
    let limit = |count| ScPeerChainLimit::new(count).unwrap();
    let report = ScTlsReport::of(
        &hybrid()
            .with_peer_chain_limit(limit(1))
            .with_peer_signature_scheme(Some(ScSignatureScheme::MlDsa65)),
    );
    assert_eq!(report.peer_chain_limit, 1);
    assert_eq!(report.peer_signature_scheme, "mldsa65");
    assert_eq!(
        line(&report, "Chain").as_deref(),
        Some("1 certificate at most from the peer, the limit at connection time")
    );
    assert_eq!(
        line(&report, "Signature").as_deref(),
        Some("mldsa65, the peer's handshake signature")
    );
    let labels: Vec<_> = report.lines().into_iter().map(|(label, _)| label).collect();
    assert_eq!(
        labels,
        [
            "TLS",
            "Handshake",
            "Policy",
            "Chain",
            "Identity",
            "Signature",
            "Leaf"
        ]
    );

    let unnamed = ScSignatureScheme::from_code_point(0x0bad);
    let report = ScTlsReport::of(
        &hybrid()
            .with_peer_chain_limit(limit(ScPeerChainLimit::MAX))
            .with_peer_signature_scheme(Some(unnamed)),
    );
    assert_eq!(report.peer_chain_limit, 16);
    assert_eq!(report.peer_signature_scheme, unnamed.to_string());
    assert!(report.peer_signature_scheme.contains("0x"), "{report:?}");
    let chain = line(&report, "Chain").unwrap();
    assert!(chain.starts_with("16 certificates at most"), "{chain}");
    // The longest Chain text, and a Signature text with the longest scheme
    // name, fit an 80-column terminal beside a 10-column label and borders.
    assert!(chain.chars().count() <= 68, "{chain}");
    let longest = ScTlsReport::of(
        &hybrid().with_peer_signature_scheme(Some(ScSignatureScheme::EcdsaSecp521r1Sha512)),
    );
    let signature = line(&longest, "Signature").unwrap();
    assert!(signature.chars().count() <= 68, "{signature}");

    let resumed = ScTlsReport::of(&hybrid().resumed_with_presented(Vec::new(), 0));
    assert_eq!(resumed.peer_signature_scheme, NOT_OBSERVED);
    assert_eq!(resumed.peer_chain_limit, 4);
    assert_eq!(
        line(&resumed, "Signature").as_deref(),
        Some("not observed: resumed session, signed when it began")
    );
    let json = serde_json::to_value(&resumed).unwrap();
    assert_eq!(json["peer_signature_scheme"], json!("not-observed"));
    assert_eq!(json["peer_chain_limit"], json!(4));
}
