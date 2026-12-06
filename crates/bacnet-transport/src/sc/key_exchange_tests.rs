use super::*;

use ScKeyExchangeGroup as G;
use ScKeyExchangePolicy as P;

#[test]
fn each_policy_lists_its_groups_in_offer_order() {
    assert_eq!(
        P::PreferHybrid.groups().collect::<Vec<_>>(),
        [
            G::X25519Mlkem768,
            G::Secp256r1Mlkem768,
            G::X25519,
            G::Secp256r1,
            G::Secp384r1
        ]
    );
    assert_eq!(
        P::ClassicalOnly.groups().collect::<Vec<_>>(),
        [G::X25519, G::Secp256r1, G::Secp384r1]
    );
    assert_eq!(
        P::HybridRequired.groups().collect::<Vec<_>>(),
        [G::X25519Mlkem768, G::Secp256r1Mlkem768]
    );
}

/// `Other` is never a second spelling of a named group: over every code
/// point a group is `Other` exactly when it has no name, and the group made
/// from its code point again is equal to it.
#[test]
fn other_never_holds_a_named_groups_code_point() {
    let mut named = 0;
    for code_point in 0..=u16::MAX {
        let group = G::from_code_point(code_point);
        assert_eq!(matches!(group, G::Other(_)), group.name().is_none());
        assert_eq!(group.code_point(), code_point);
        assert_eq!(group, G::from_code_point(group.code_point()));
        named += usize::from(group.name().is_some());
    }
    assert_eq!(named, G::OFFERED.len());
}

#[test]
fn a_group_this_stack_does_not_offer_is_outside_every_policy() {
    // Pure ML-KEM-768 (513) and a made-up code point.
    for code_point in [513, 0xfeed] {
        let group = G::from_code_point(code_point);
        assert!(matches!(group, G::Other(other) if other.code_point() == code_point));
        assert_eq!(group.code_point(), code_point);
        assert_eq!(group.kind(), ScKeyExchangeKind::Unknown);
        assert!(!group.post_quantum());
        for policy in P::ALL.iter().copied() {
            assert!(!policy.permits(group), "{policy} permits {group}");
        }
    }
}

#[test]
fn hybrid_required_permits_no_classical_group_and_classical_only_no_hybrid() {
    for group in G::OFFERED.iter().copied() {
        assert!(P::PreferHybrid.permits(group));
        assert_eq!(P::HybridRequired.permits(group), group.post_quantum());
        assert_eq!(P::ClassicalOnly.permits(group), !group.post_quantum());
    }
}

#[test]
fn groups_carry_the_registry_names_and_code_points() {
    let expected = [
        (G::X25519Mlkem768, "X25519MLKEM768", 4588),
        (G::Secp256r1Mlkem768, "SecP256r1MLKEM768", 4587),
        (G::X25519, "x25519", 29),
        (G::Secp256r1, "secp256r1", 23),
        (G::Secp384r1, "secp384r1", 24),
    ];
    assert_eq!(expected.map(|(group, ..)| group), *G::OFFERED);
    for (group, name, code_point) in expected {
        assert_eq!(group.name(), Some(name));
        assert_eq!(group.to_string(), name);
        assert_eq!(group.code_point(), code_point);
        assert_eq!(G::from_code_point(code_point), group);
    }
    assert_eq!(G::from_code_point(0x0201).name(), None);
    assert_eq!(G::from_code_point(0x0201).to_string(), "group 0x0201");
}

#[test]
fn policy_names_round_trip_and_an_unknown_name_lists_the_three() {
    assert_eq!(P::default(), P::PreferHybrid);
    for policy in P::ALL.iter().copied() {
        assert_eq!(policy.to_string().parse::<P>(), Ok(policy));
    }
    for name in ["", "hybrid", "Prefer-Hybrid", "prefer-hybrid "] {
        let error = name.parse::<P>().unwrap_err();
        let text = error.to_string();
        for policy in P::ALL.iter().copied() {
            assert!(text.contains(policy.as_str()), "{text}");
        }
    }
}

#[test]
fn a_failure_names_its_policy_and_never_suggests_another() {
    let failures = [
        ScKeyExchangeFailure::NoCommonGroup {
            policy: P::HybridRequired,
        },
        ScKeyExchangeFailure::RefusedOffer {
            policy: P::HybridRequired,
            alert: ScTlsAlert::Other(40),
        },
        ScKeyExchangeFailure::OutsidePolicy {
            policy: P::HybridRequired,
            negotiated: Some(G::X25519),
        },
        ScKeyExchangeFailure::OutsidePolicy {
            policy: P::HybridRequired,
            negotiated: None,
        },
    ];
    for failure in failures {
        assert_eq!(failure.policy(), P::HybridRequired);
        let text = failure.to_string();
        assert!(text.contains("hybrid-required"), "{text}");
        assert!(!text.contains("classical-only"), "{text}");
        assert!(!text.contains("prefer-hybrid"), "{text}");
    }
    // The inferred refusal says who else can cause it.
    assert!(
        failures[1]
            .to_string()
            .contains("station on the network path")
    );
}

#[test]
fn a_refused_offer_names_its_alert_and_number() {
    use crate::sc::ScTlsAlert;
    let text = |alert| {
        ScKeyExchangeFailure::RefusedOffer {
            policy: ScKeyExchangePolicy::HybridRequired,
            alert,
        }
        .to_string()
    };
    assert!(text(ScTlsAlert::Other(40)).contains("alert handshake_failure (40) before"));
    assert!(text(ScTlsAlert::Other(47)).contains("alert illegal_parameter (47) before"));
    assert!(text(ScTlsAlert::Other(71)).contains("alert insufficient_security (71) before"));
    assert!(text(ScTlsAlert::Other(99)).contains("alert 99 before"));
    assert!(!text(ScTlsAlert::Other(40)).contains("Other("));
}
