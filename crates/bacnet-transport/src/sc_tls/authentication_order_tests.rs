//! One settings value reaches every TLS configuration a node builds
//! (#2872): after every order of setter calls that ends under
//! `ml-dsa-required`, the hub dial's configuration, the direct dial's and
//! the direct listener's each offer or ask for ML-DSA-65 and ML-DSA-87
//! alone, read from the provider they hold and from what they put on the
//! wire. The configuration a `prefer-hybrid` server hands a client that
//! names a hybrid shares the main one's session store; it is built here
//! from the same settings value and shown to follow the policy too.

use std::sync::Arc;

use bacnet_test_pki::KeyAlg;
use rustls::SignatureScheme;

use super::super::authentication_test_support::{
    ML_DSA_ONLY, Site, handshake, offered_by_client, requested_by_server, verified,
};
use super::super::key_exchange::KeyExchange;
use super::super::server_accept::{hybrid_only_config, resolved_server_configs};
use super::super::session::Local;
use super::super::{ScNodeTlsConfig, ScTlsConfigError};
use crate::sc::{
    ScAuthenticationPolicy as P, ScHubKeyPins, ScHubNameCheck, ScKeyExchangePolicy as Kx,
    ScPeerChainLimit,
};
use crate::sc_tls::ScAuthenticationUnavailable as Unavailable;
use crate::sc_tls::hub_identity::spki_pin;

/// The setters, by number: 0 key exchange, 1 authentication, 2 chain limit,
/// 3 hub name check, 4 hub key pins.
const SETTERS: usize = 5;

fn orders() -> Vec<Vec<usize>> {
    fn extend(prefix: &mut Vec<usize>, all: &mut Vec<Vec<usize>>) {
        if prefix.len() == SETTERS {
            all.push(prefix.clone());
            return;
        }
        for next in 0..SETTERS {
            if !prefix.contains(&next) {
                prefix.push(next);
                extend(prefix, all);
                prefix.pop();
            }
        }
    }
    let mut all = Vec::new();
    extend(&mut Vec::new(), &mut all);
    all
}

/// The policy-bearing lists of every configuration `node` holds.
fn assert_ml_dsa_everywhere(node: &ScNodeTlsConfig, site: &Site, context: &str) {
    let trust = [site.ca.der()];
    let clients = node.clients();
    for (name, client) in [("hub dial", &clients.hub), ("direct dial", &clients.direct)] {
        assert_eq!(
            verified(client.crypto_provider()),
            (ML_DSA_ONLY.to_vec(), 2),
            "{context}: {name}"
        );
        assert_eq!(offered_by_client(client), ML_DSA_ONLY, "{context}: {name}");
    }
    let main = node.server().main();
    assert_eq!(
        verified(main.crypto_provider()),
        (ML_DSA_ONLY.to_vec(), 2),
        "{context}: listener"
    );
    assert_eq!(
        requested_by_server(main, &trust),
        ML_DSA_ONLY,
        "{context}: listener"
    );
    // `ml-dsa-required` runs with `hybrid-required`, which has one server
    // configuration: there is no second one to miss the policy.
    assert!(node.server().hybrid_only().is_none(), "{context}");
    assert_eq!(node.algorithms().verifies().len(), 2, "{context}");
    assert_eq!(node.local().authentication, P::MlDsaRequired, "{context}");
}

#[test]
fn every_order_of_setters_builds_ml_dsa_only_configurations_or_is_refused() {
    let site = Site::new(KeyAlg::MlDsa65);
    let base = site.node();
    let pin = spki_pin(&site.leaf().der()).unwrap();
    let pins = ScHubKeyPins::new([pin]).unwrap();
    let three = ScPeerChainLimit::new(3).unwrap();
    let set = |config: ScNodeTlsConfig, setter: usize| match setter {
        0 => config.with_key_exchange_policy(Kx::HybridRequired),
        1 => config.with_authentication_policy(P::MlDsaRequired),
        2 => config.with_peer_chain_limit(three),
        3 => config.with_hub_name_check(ScHubNameCheck::Off),
        _ => config.with_hub_key_pins(pins.clone()),
    };
    let orders = orders();
    assert_eq!(orders.len(), 120);
    let (mut built, mut refused) = (0, 0);
    for order in orders {
        let key_exchange_first = order.iter().position(|s| *s == 0).unwrap()
            < order.iter().position(|s| *s == 1).unwrap();
        let result = order
            .iter()
            .try_fold(base.clone(), |config, setter| set(config, *setter));
        if !key_exchange_first {
            // Policy then key exchange: the pairing is refused where it is
            // asked for, and no configuration comes back.
            let error = result.map(drop).unwrap_err();
            assert!(
                matches!(
                    error,
                    ScTlsConfigError::AuthenticationUnavailable {
                        policy: P::MlDsaRequired,
                        reason: Unavailable::KeyExchange {
                            policy: Kx::PreferHybrid
                        },
                    }
                ),
                "{order:?}: {error:?}"
            );
            refused += 1;
            continue;
        }
        let config = result.unwrap_or_else(|error| panic!("{order:?}: {error}"));
        let context = format!("{order:?}");
        assert_ml_dsa_everywhere(&config, &site, &context);
        let settings = config.settings();
        assert_eq!(settings.key_exchange.policy, Kx::HybridRequired);
        assert_eq!(settings.peer_chain_limit, three);
        assert_eq!(settings.hub.name_check, ScHubNameCheck::Off);
        assert_eq!(settings.hub.pins, pins);
        // Repeated: every setter again, in the same order, changes nothing
        // and rebuilds nothing.
        let hub_client = Arc::clone(&config.clients().hub);
        let again = order
            .iter()
            .try_fold(config, |config, setter| set(config, *setter))
            .unwrap();
        assert!(Arc::ptr_eq(&again.clients().hub, &hub_client), "{context}");
        // Another setter after the policy rebuilds, and carries it.
        let rebuilt = again
            .with_peer_chain_limit(ScPeerChainLimit::DEFAULT)
            .unwrap()
            .with_hub_name_check(ScHubNameCheck::Required)
            .unwrap()
            .with_hub_key_pins(ScHubKeyPins::default())
            .unwrap();
        assert!(!Arc::ptr_eq(&rebuilt.clients().hub, &hub_client));
        assert_ml_dsa_everywhere(&rebuilt, &site, &context);
        built += 1;
    }
    assert_eq!((built, refused), (60, 60));
}

/// Under the policy the key exchange cannot be changed away from
/// `hybrid-required`: the pairing is checked on every rebuild. Setting the
/// policy back first is the one way out, and it restores the default lists.
#[test]
fn the_key_exchange_cannot_leave_hybrid_required_under_the_policy() {
    let site = Site::new(KeyAlg::MlDsa87);
    let required = site.node_required();
    for kx in [Kx::PreferHybrid, Kx::ClassicalOnly] {
        let error = required
            .clone()
            .with_key_exchange_policy(kx)
            .map(drop)
            .unwrap_err();
        assert!(
            matches!(
                error,
                ScTlsConfigError::AuthenticationUnavailable {
                    reason: Unavailable::KeyExchange { policy },
                    ..
                } if policy == kx
            ),
            "{kx}: {error:?}"
        );
    }
    // The one it already has is no change.
    let same = required
        .clone()
        .with_key_exchange_policy(Kx::HybridRequired)
        .unwrap();
    assert!(Arc::ptr_eq(&same.clients().hub, &required.clients().hub));
    let back = required
        .clone()
        .with_authentication_policy(P::AnySupported)
        .unwrap();
    assert_eq!(back.authentication_policy(), P::AnySupported);
    let default = super::super::key_exchange::base();
    for client in [&back.clients().hub, &back.clients().direct] {
        assert_eq!(verified(client.crypto_provider()), verified(&default));
        assert!(offered_by_client(client).contains(&SignatureScheme::ECDSA_NISTP256_SHA256));
    }
    assert_eq!(
        verified(back.server().main().crypto_provider()),
        verified(&default)
    );
    back.with_key_exchange_policy(Kx::PreferHybrid).unwrap();
}

/// A rebuild starts new session stores, on both roles, in both directions
/// of the switch: nothing made under one policy is resumed under the other.
#[test]
fn a_change_of_policy_starts_new_session_stores() {
    let site = Site::new(KeyAlg::MlDsa65);
    let hybrid = site
        .node()
        .with_key_exchange_policy(Kx::HybridRequired)
        .unwrap();
    let required = hybrid
        .clone()
        .with_authentication_policy(P::MlDsaRequired)
        .unwrap();
    let back = required
        .clone()
        .with_authentication_policy(P::AnySupported)
        .unwrap();
    for (a, b) in [(&hybrid, &required), (&required, &back), (&hybrid, &back)] {
        assert!(!Arc::ptr_eq(&a.clients().hub, &b.clients().hub));
        assert!(!Arc::ptr_eq(
            &a.server().main().session_storage,
            &b.server().main().session_storage
        ));
    }
    // A session a client made with the default configuration is not
    // offered by the rebuilt one: its first handshake is a full one.
    let server = site.node();
    let first = handshake(&hybrid.clients().direct, server.server().main());
    assert!(first.connected());
    let resumed = handshake(&hybrid.clients().direct, server.server().main());
    assert_eq!(
        resumed.connections.0.handshake_kind(),
        Some(rustls::HandshakeKind::Resumed)
    );
    let after = handshake(&required.clients().direct, server.server().main());
    assert!(after.connected());
    assert_ne!(
        after.connections.0.handshake_kind(),
        Some(rustls::HandshakeKind::Resumed)
    );
}

/// The configuration a `prefer-hybrid` server hands a client that names a
/// hybrid takes every such client and shares the main configuration's
/// session store. The public setters never pair it with `ml-dsa-required`
/// (the policy needs `hybrid-required`, which has one configuration), so it
/// is built here from the settings value directly: it asks for ML-DSA-65
/// and ML-DSA-87 alone and refuses a classical client, as the main one
/// does. A build that dropped the policy on the way to it would accept that
/// client, and every other one that names a hybrid.
#[test]
fn the_hybrid_only_server_configuration_follows_the_policy() {
    let site = Site::new(KeyAlg::MlDsa65);
    let node = site.node();
    let material = node.material();
    let local = Local {
        key_exchange: KeyExchange {
            policy: Kx::PreferHybrid,
            fips_fallback: false,
        },
        authentication: P::MlDsaRequired,
        peer_chain_limit: ScPeerChainLimit::DEFAULT,
    };
    let (main, hybrid_only) = resolved_server_configs(material, local).unwrap();
    let hybrid_only = hybrid_only.expect("prefer-hybrid has a second configuration");
    assert!(Arc::ptr_eq(
        &main.session_storage,
        &hybrid_only.session_storage
    ));
    let trust = [site.ca.der()];
    for (name, config) in [("main", &main), ("hybrid-only", &hybrid_only)] {
        assert_eq!(
            verified(config.crypto_provider()),
            (ML_DSA_ONLY.to_vec(), 2),
            "{name}"
        );
        assert_eq!(requested_by_server(config, &trust), ML_DSA_ONLY, "{name}");
    }
    // Built alone, as a rebuild path would: the same.
    let alone = hybrid_only_config(material, local, &main, true)
        .unwrap()
        .unwrap();
    assert_eq!(requested_by_server(&alone, &trust), ML_DSA_ONLY);

    // A classical client that names a hybrid and trusts both issuers, with
    // a certificate of a CA the server does not trust and of one it does.
    let classical = Site::new(KeyAlg::P256);
    let both = [site.ca.der(), classical.ca.der()];
    let outsider = super::super::authentication_test_support::node(&both, &classical.leaf());
    let ended = handshake(&outsider.clients().direct, &hybrid_only);
    assert!(!ended.connected());
    assert!(
        matches!(ended.server, Some(rustls::Error::NoCertificatesPresented)),
        "{:?}",
        ended.server
    );
    // An ML-DSA client is served through it, and resumes through the main
    // configuration: one store, one policy.
    let member = site.node();
    let ended = handshake(&member.clients().direct, &hybrid_only);
    assert!(ended.connected(), "{:?} {:?}", ended.client, ended.server);
    let resumed = handshake(&member.clients().direct, &main);
    assert!(resumed.connected());
    assert_eq!(
        resumed.connections.1.handshake_kind(),
        Some(rustls::HandshakeKind::Resumed)
    );
}
