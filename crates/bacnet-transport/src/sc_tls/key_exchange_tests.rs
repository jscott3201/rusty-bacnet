use super::*;
use crate::log_capture::LogCapture;
use crate::sc::ScAuthenticationPolicy as Authentication;

/// The text of every event at warn or above.
fn warnings(log: &LogCapture) -> Vec<String> {
    log.warnings()
        .into_iter()
        .filter_map(|event| event.fields.get("message").cloned())
        .collect()
}

fn group_names(provider: &CryptoProvider) -> Vec<Group> {
    provider
        .kx_groups
        .iter()
        .map(|group| Group::from_code_point(u16::from(group.name())))
        .collect()
}

#[test]
fn the_table_pairs_each_name_with_the_librarys_own_group_in_offer_order() {
    let table = sc_groups();
    assert_eq!(table.map(|(group, _)| group), *Group::OFFERED);
    for (group, library) in table {
        assert_eq!(u16::from(library.name()), group.code_point(), "{group}");
    }
}

#[test]
fn each_policys_provider_lists_exactly_its_groups_in_order() {
    for policy in Policy::ALL.iter().copied() {
        let provider = provider(policy, Authentication::AnySupported);
        assert_eq!(
            group_names(&provider),
            policy.groups().collect::<Vec<_>>(),
            "{policy}"
        );
    }
    // Spelled out once, so a change to the offer order shows here.
    assert_eq!(
        group_names(&provider(
            Policy::PreferHybrid,
            Authentication::AnySupported
        )),
        [
            Group::X25519Mlkem768,
            Group::Secp256r1Mlkem768,
            Group::X25519,
            Group::Secp256r1,
            Group::Secp384r1
        ]
    );
    assert_eq!(
        group_names(&provider(
            Policy::HybridRequired,
            Authentication::AnySupported
        )),
        [Group::X25519Mlkem768, Group::Secp256r1Mlkem768]
    );
    assert_eq!(
        group_names(&provider(
            Policy::ClassicalOnly,
            Authentication::AnySupported
        )),
        [Group::X25519, Group::Secp256r1, Group::Secp384r1]
    );
}

/// The test build has rustls's `tls12` feature on (this crate's
/// dev-dependencies), so the library's default list holds TLS 1.2 suites;
/// ours never does.
#[test]
fn every_policy_lists_the_three_tls13_suites_and_no_other() {
    use rustls::CipherSuite as S;
    assert!(
        base().cipher_suites.len() > 3,
        "this build should compile TLS 1.2 suites in"
    );
    for policy in Policy::ALL.iter().copied() {
        let suites: Vec<_> = provider(policy, Authentication::AnySupported)
            .cipher_suites
            .iter()
            .map(|suite| suite.suite())
            .collect();
        assert_eq!(
            suites,
            [
                S::TLS13_AES_256_GCM_SHA384,
                S::TLS13_AES_128_GCM_SHA256,
                S::TLS13_CHACHA20_POLY1305_SHA256
            ],
            "{policy}"
        );
    }
}

#[test]
fn no_policy_changes_what_signatures_are_verified_or_how_keys_load() {
    let default = base();
    for policy in Policy::ALL.iter().copied() {
        let provider = provider(policy, Authentication::AnySupported);
        assert_eq!(
            provider
                .signature_verification_algorithms
                .supported_schemes(),
            default
                .signature_verification_algorithms
                .supported_schemes(),
            "{policy}"
        );
        assert_eq!(
            provider.signature_verification_algorithms.all.len(),
            default.signature_verification_algorithms.all.len()
        );
    }
}

/// The FIPS filter keeps only what the library calls approved, in the same
/// order. In this build the module is not in FIPS mode, so the library
/// approves nothing; the lists a FIPS build ends with can't be shown here.
#[test]
fn the_fips_filter_keeps_only_what_the_library_approves() {
    for policy in Policy::ALL.iter().copied() {
        let (groups, suites) = lists(policy, false);
        let (fips_groups, fips_suites) = lists(policy, true);
        assert_eq!(groups.len(), policy.groups().count());
        assert_eq!(suites.len(), 3);
        let approved: Vec<_> = groups
            .iter()
            .filter(|g| g.fips())
            .map(|g| g.name())
            .collect();
        assert_eq!(
            fips_groups.iter().map(|g| g.name()).collect::<Vec<_>>(),
            approved
        );
        assert!(fips_suites.iter().all(|suite| suite.fips()));
    }
}

#[test]
fn the_fips_guard_acts_only_in_fips_mode_on_avx2_without_bmi2() {
    use FipsGuard::{ClassicalFallback, Refused, Unaffected};
    for fips in [false, true] {
        for avx2 in [false, true] {
            for bmi2 in [false, true] {
                let exposed = fips && avx2 && !bmi2;
                for policy in Policy::ALL.iter().copied() {
                    let expected = match (exposed, policy) {
                        (false, _) | (true, Policy::ClassicalOnly) => Unaffected,
                        (true, Policy::PreferHybrid) => ClassicalFallback,
                        (true, Policy::HybridRequired) => Refused,
                    };
                    assert_eq!(
                        fips_guard(policy, fips, avx2, bmi2),
                        expected,
                        "{policy} fips={fips} avx2={avx2} bmi2={bmi2}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_guard_lowers_prefer_hybrid_refuses_hybrid_required_and_says_so() {
    let (log, _guard) = LogCapture::start();
    assert_eq!(
        guard(Policy::PreferHybrid, true, true, false).unwrap(),
        KeyExchange {
            policy: Policy::ClassicalOnly,
            fips_fallback: true
        }
    );
    let warned = warnings(&log);
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains("falls back to classical"), "{warned:?}");

    let error = guard(Policy::HybridRequired, true, true, false).unwrap_err();
    assert!(
        matches!(
            error,
            ScTlsConfigError::KeyExchangeUnavailable {
                policy: Policy::HybridRequired
            }
        ),
        "{error:?}"
    );
    assert!(error.to_string().contains("hybrid-required"));
    assert_eq!(error.input(), None);

    // Unexposed machines, and a policy that never runs ML-KEM, are untouched.
    for (policy, fips, avx2, bmi2) in [
        (Policy::PreferHybrid, true, true, true),
        (Policy::HybridRequired, false, true, false),
        (Policy::ClassicalOnly, true, true, false),
    ] {
        assert_eq!(
            guard(policy, fips, avx2, bmi2).unwrap(),
            KeyExchange {
                policy,
                fips_fallback: false
            }
        );
    }
    assert_eq!(warnings(&log).len(), 1);
}

/// This build is not on the FIPS module, so the guard leaves every policy
/// alone whatever the CPU reports.
#[test]
fn this_build_resolves_every_policy_to_itself() {
    for policy in Policy::ALL.iter().copied() {
        assert_eq!(
            resolve(policy).unwrap(),
            KeyExchange {
                policy,
                fips_fallback: false
            }
        );
    }
}

#[test]
fn the_check_after_the_handshake_passes_only_the_policys_groups() {
    for policy in Policy::ALL.iter().copied() {
        for group in Group::OFFERED
            .iter()
            .copied()
            .chain([Group::from_code_point(513)])
        {
            let verdict = enforce(policy, Some(group));
            if policy.permits(group) {
                assert_eq!(verdict, Ok(()), "{policy} {group}");
            } else {
                assert_eq!(
                    verdict,
                    Err(ScKeyExchangeFailure::OutsidePolicy {
                        policy,
                        negotiated: Some(group)
                    })
                );
            }
        }
        // A handshake that names no group passes under no policy.
        assert_eq!(
            enforce(policy, None),
            Err(ScKeyExchangeFailure::OutsidePolicy {
                policy,
                negotiated: None
            })
        );
    }
}

#[test]
fn only_a_policy_that_is_not_the_default_warns_at_start() {
    let (log, _guard) = LogCapture::start();
    let under = |policy| KeyExchange {
        policy,
        fips_fallback: false,
    };
    warn_at_start("hub", under(Policy::PreferHybrid));
    assert!(warnings(&log).is_empty());
    warn_at_start("hub", under(Policy::ClassicalOnly));
    warn_at_start("node", under(Policy::HybridRequired));
    let warned = warnings(&log);
    assert_eq!(warned.len(), 2, "{warned:?}");
    assert!(warned[0].contains("hub: key exchange is classical only"));
    assert!(warned[0].contains("not protected against later decryption"));
    assert!(warned[1].contains("node: key exchange is hybrid only"));
    assert!(warned[1].contains("outside the required TLS profile"));
    // The guard's fall-back is not worded as the operator's choice.
    warn_at_start(
        "hub",
        KeyExchange {
            policy: Policy::ClassicalOnly,
            fips_fallback: true,
        },
    );
    let fallback = &warnings(&log)[2];
    assert!(fallback.contains("configured prefer-hybrid policy fell back"));
    assert!(!fallback.contains("(classical-only policy)"), "{fallback}");
}

/// A policy whose list is empty in this build (a FIPS module that approves
/// none of its groups) is refused by name before a configuration is built,
/// and never swapped for another policy.
#[test]
fn a_policy_left_with_no_group_is_refused_by_name() {
    for policy in Policy::ALL.iter().copied() {
        let error = resolve_from(policy, false, false, false, |_| Vec::new()).unwrap_err();
        assert!(
            matches!(error, ScTlsConfigError::KeyExchangeUnavailable { policy: named } if named == policy),
            "{error:?}"
        );
        assert!(error.to_string().contains(policy.as_str()), "{error}");
    }
    // The list asked for is the resolved policy's own.
    let asked = std::cell::Cell::new(None);
    let resolved = resolve_from(Policy::HybridRequired, false, false, false, |policy| {
        asked.set(Some(policy));
        lists(policy, false).0
    })
    .unwrap();
    assert_eq!(resolved.policy, Policy::HybridRequired);
    assert_eq!(asked.get(), Some(Policy::HybridRequired));
}
