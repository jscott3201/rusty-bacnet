use super::*;
use crate::sc_hub::{
    ScHubAdmissionDecision, ScHubAdmissionLimits, ScHubBroadcastRatePolicy,
    ScHubCertificateBinding, ScHubCertificateBindings, ScHubGracefulTimeouts, ScHubProbePolicy,
};
use crate::sc_tls::server_accept::hybrid_only_config;
use rcgen::{CertificateParams, Issuer, KeyPair};
use rustls::pki_types::PrivatePkcs8KeyDer;
use std::time::Duration;

fn hub_config() -> ScHubTlsConfig {
    let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate().unwrap();
    let ca_cert = ca.self_signed(&ca_key).unwrap();
    let key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec!["localhost".into()])
        .unwrap()
        .signed_by(&key, &Issuer::from_params(&ca, &ca_key))
        .unwrap();
    ScHubTlsConfig::from_der(
        vec![ca_cert.der().clone()],
        vec![leaf.der().clone()],
        PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
    )
    .unwrap()
}

fn groups(config: &rustls::ServerConfig) -> Vec<u16> {
    config
        .crypto_provider()
        .kx_groups
        .iter()
        .map(|group| u16::from(group.name()))
        .collect()
}

/// Every hub setting that is not TLS, each at a value that is not its
/// default, so a setter that rebuilt the configuration would show.
struct Settings {
    limits: ScHubAdmissionLimits,
    broadcast: ScHubBroadcastRatePolicy,
    graceful: ScHubGracefulTimeouts,
    probe: ScHubProbePolicy,
    relay: Duration,
}

impl Settings {
    fn new() -> Self {
        let secs = Duration::from_secs;
        Self {
            limits: ScHubAdmissionLimits {
                max_clients: 7,
                max_handshakes: 3,
                max_handshakes_per_source: 2,
            },
            broadcast: ScHubBroadcastRatePolicy::new(3, 4, 30, 40).unwrap(),
            graceful: ScHubGracefulTimeouts::new(secs(2), secs(3), secs(9)).unwrap(),
            probe: ScHubProbePolicy::new(secs(2), secs(10), secs(3), secs(1)).unwrap(),
            relay: Duration::from_millis(750),
        }
    }

    fn apply(&self, tls: ScHubTlsConfig) -> ScHubTlsConfig {
        let bindings = ScHubCertificateBindings::new(vec![
            ScHubCertificateBinding::new([1; 16], vec![[1; 6]], vec![[9; 32]]).unwrap(),
        ])
        .unwrap();
        tls.with_certificate_bindings(bindings)
            .with_admission_policy(|_| ScHubAdmissionDecision::Deny)
            .with_admission_limits(self.limits)
            .with_broadcast_rate_policy(self.broadcast)
            .with_graceful_timeouts(self.graceful)
            .with_probe_policy(self.probe)
            .with_relay_send_budget(self.relay)
            .unwrap()
    }

    fn assert_kept(&self, tls: &ScHubTlsConfig, policy: ScKeyExchangePolicy) {
        assert_eq!(tls.key_exchange_policy(), policy);
        assert!(
            tls.certificate_bindings().is_some(),
            "{policy}: certificate bindings were dropped: admission is CA-valid again"
        );
        assert!(
            tls.admission_policy().is_some(),
            "{policy}: the admission policy was dropped"
        );
        assert_eq!(tls.admission_limits(), self.limits, "{policy}");
        assert_eq!(tls.broadcast_rate_policy(), self.broadcast, "{policy}");
        assert_eq!(tls.graceful_timeouts(), self.graceful, "{policy}");
        assert_eq!(tls.probe_policy(), self.probe, "{policy}");
        assert_eq!(tls.relay_send_budget(), self.relay, "{policy}");
    }
}

/// Security review, change 1: setting the key-exchange policy must not turn
/// mapped-only admission back into CA-valid admission, or drop any other
/// setting, whichever is set first.
#[test]
fn the_policy_setter_keeps_every_other_hub_setting_in_either_order() {
    let settings = Settings::new();
    let base = hub_config();
    for policy in ScKeyExchangePolicy::ALL.iter().copied() {
        let settings_first = settings
            .apply(base.clone())
            .with_key_exchange_policy(policy)
            .unwrap();
        settings.assert_kept(&settings_first, policy);
        let policy_first = settings.apply(base.clone().with_key_exchange_policy(policy).unwrap());
        settings.assert_kept(&policy_first, policy);
        // The same admission callback, not a copy or a default.
        let before = settings.apply(base.clone());
        let callback = before.admission_policy().unwrap();
        let after = before.with_key_exchange_policy(policy).unwrap();
        assert!(Arc::ptr_eq(&callback, &after.admission_policy().unwrap()));
        // Setting it twice ends on the last one, still with everything.
        let twice = settings_first
            .with_key_exchange_policy(ScKeyExchangePolicy::PreferHybrid)
            .unwrap();
        settings.assert_kept(&twice, ScKeyExchangePolicy::PreferHybrid);
    }
}

/// The peer chain limit's setter, like the policy's, rebuilds TLS and
/// nothing else (#2891): every hub setting, the policy and its second
/// configuration stay, and the policy's setter keeps the limit.
#[test]
fn the_peer_chain_limit_setter_keeps_every_other_hub_setting_and_the_policy() {
    let settings = Settings::new();
    let five = crate::sc::ScPeerChainLimit::new(5).unwrap();
    assert_eq!(
        hub_config().peer_chain_limit(),
        crate::sc::ScPeerChainLimit::DEFAULT
    );
    for policy in ScKeyExchangePolicy::ALL.iter().copied() {
        let base = hub_config().with_key_exchange_policy(policy).unwrap();
        let limited = settings
            .apply(base.clone())
            .with_peer_chain_limit(five)
            .unwrap();
        settings.assert_kept(&limited, policy);
        assert_eq!(limited.peer_chain_limit(), five);
        assert_eq!(
            limited.hybrid_only.is_some(),
            policy == ScKeyExchangePolicy::PreferHybrid
        );
        assert!(!Arc::ptr_eq(
            &limited.inner.session_storage,
            &base.inner.session_storage
        ));
        let repolicied = limited
            .with_key_exchange_policy(ScKeyExchangePolicy::ClassicalOnly)
            .unwrap();
        assert_eq!(repolicied.peer_chain_limit(), five);
    }
}

/// As on a node: a setter asked for what is already set rebuilds nothing,
/// and the chain limit's setter does not run the FIPS guard again (#2891).
#[test]
fn hub_setters_rebuild_only_on_a_change_and_never_resolve_the_policy_again() {
    let base = hub_config();
    let same = base
        .clone()
        .with_key_exchange_policy(ScKeyExchangePolicy::PreferHybrid)
        .unwrap()
        .with_peer_chain_limit(crate::sc::ScPeerChainLimit::DEFAULT)
        .unwrap();
    assert!(Arc::ptr_eq(&same.inner, &base.inner));
    let fallen = crate::sc_tls::key_exchange::KeyExchange {
        policy: ScKeyExchangePolicy::ClassicalOnly,
        fips_fallback: true,
    };
    let mut fell_back = base;
    fell_back.key_exchange = fallen;
    let three = crate::sc::ScPeerChainLimit::new(3).unwrap();
    let limited = fell_back.with_peer_chain_limit(three).unwrap();
    assert_eq!(limited.key_exchange, fallen);
    assert_eq!(groups(&limited.inner), [29, 23, 24]);
    assert!(limited.hybrid_only.is_none());
    let again = limited
        .clone()
        .with_key_exchange_policy(ScKeyExchangePolicy::PreferHybrid)
        .unwrap();
    assert!(Arc::ptr_eq(&again.inner, &limited.inner));
}

#[test]
fn each_policy_builds_its_configurations_and_only_prefer_hybrid_has_two() {
    let base = hub_config();
    assert_eq!(
        base.key_exchange_policy(),
        ScKeyExchangePolicy::PreferHybrid
    );
    assert!(!base.key_exchange_fips_fallback());
    assert_eq!(groups(&base.inner), [4588, 4587, 29, 23, 24]);
    let hybrid_only = base.hybrid_only.as_ref().expect("prefer-hybrid selects");
    assert_eq!(groups(hybrid_only), [4588, 4587]);
    // One session store, so a node resumes through either configuration.
    assert!(Arc::ptr_eq(
        &base.inner.session_storage,
        &hybrid_only.session_storage
    ));
    // Both from the one parsed key; TLS 1.3 suites only.
    for config in [&base.inner, hybrid_only] {
        assert_eq!(config.crypto_provider().cipher_suites.len(), 3);
    }

    let classical = base
        .clone()
        .with_key_exchange_policy(ScKeyExchangePolicy::ClassicalOnly)
        .unwrap();
    assert_eq!(groups(&classical.inner), [29, 23, 24]);
    assert!(classical.hybrid_only.is_none());

    let required = base
        .clone()
        .with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)
        .unwrap();
    assert_eq!(groups(&required.inner), [4588, 4587]);
    assert!(required.hybrid_only.is_none());

    // Back to the default: two configurations again, with a new store.
    let again = required
        .with_key_exchange_policy(ScKeyExchangePolicy::PreferHybrid)
        .unwrap();
    assert!(again.hybrid_only.is_some());
    assert!(!Arc::ptr_eq(
        &again.inner.session_storage,
        &base.inner.session_storage
    ));
    assert!(Arc::ptr_eq(
        &again.material.certified,
        &base.material.certified
    ));
}

/// A build whose TLS library approves no hybrid group has nothing to select:
/// the hub then serves every client from its one configuration instead of
/// building a second one with an empty list, which the library refuses.
#[test]
fn without_a_hybrid_group_to_list_the_hub_does_not_select() {
    let base = hub_config();
    let only = |policy, hybrids| {
        let limit = crate::sc::ScPeerChainLimit::default();
        hybrid_only_config(&base.material, policy, limit, &base.inner, hybrids).unwrap()
    };
    assert!(only(ScKeyExchangePolicy::PreferHybrid, false).is_none());
    let selected = only(ScKeyExchangePolicy::PreferHybrid, true).expect("selects");
    assert_eq!(groups(&selected), [4588, 4587]);
    for policy in [
        ScKeyExchangePolicy::ClassicalOnly,
        ScKeyExchangePolicy::HybridRequired,
    ] {
        assert!(only(policy, true).is_none(), "{policy}");
    }
    // This build has both hybrids, and every policy has a group.
    for policy in ScKeyExchangePolicy::ALL.iter().copied() {
        assert!(crate::sc_tls::key_exchange::has_groups(policy), "{policy}");
    }
}
