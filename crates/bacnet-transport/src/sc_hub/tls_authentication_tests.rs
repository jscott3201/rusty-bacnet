//! The authentication policy on a hub's configuration (#2872): one settings
//! value builds its server configurations, so after every order of setter
//! calls that ends under `ml-dsa-required` the hub asks for and verifies
//! ML-DSA-65 and ML-DSA-87 alone, with every other hub setting kept.

use std::sync::Arc;
use std::time::Duration;

use bacnet_test_pki::KeyAlg;

use super::*;
use crate::sc::{ScAuthenticationPolicy as P, ScKeyExchangePolicy as Kx, ScPeerChainLimit};
use crate::sc_hub::ScHubAdmissionLimits;
use crate::sc_tls::ScAuthenticationUnavailable as Unavailable;
use crate::sc_tls::authentication_test_support::{
    ML_DSA_ONLY, Site, handshake, requested_by_server, verified,
};

fn assert_ml_dsa_only(hub: &ScHubTlsConfig, site: &Site, context: &str) {
    assert_eq!(hub.authentication_policy(), P::MlDsaRequired, "{context}");
    assert_eq!(hub.key_exchange_policy(), Kx::HybridRequired, "{context}");
    assert_eq!(
        verified(hub.inner.crypto_provider()),
        (ML_DSA_ONLY.to_vec(), 2),
        "{context}"
    );
    assert_eq!(
        requested_by_server(&hub.inner, &[site.ca.der()]),
        ML_DSA_ONLY,
        "{context}"
    );
    // One server configuration under `hybrid-required`: none to miss.
    assert!(hub.hybrid_only.is_none(), "{context}");
    assert_eq!(hub.algorithms().verifies().len(), 2, "{context}");
    // What the accept path reads is the same settings value.
    let acceptor = hub.clone().into_acceptor();
    assert_eq!(acceptor.local().authentication, P::MlDsaRequired);
    assert!(Arc::ptr_eq(acceptor.main(), &hub.inner), "{context}");
    assert!(acceptor.hybrid_only().is_none(), "{context}");
}

/// The setters, by number: 0 key exchange, 1 authentication, 2 chain limit,
/// 3 admission limits (not TLS), 4 relay budget (not TLS).
fn orders() -> Vec<[usize; 5]> {
    let mut all = Vec::new();
    for a in 0..5 {
        for b in 0..5 {
            for c in 0..5 {
                for d in 0..5 {
                    for e in 0..5 {
                        let order = [a, b, c, d, e];
                        if (0..5).all(|setter| order.contains(&setter)) {
                            all.push(order);
                        }
                    }
                }
            }
        }
    }
    all
}

#[test]
fn every_order_of_hub_setters_asks_for_ml_dsa_only_or_is_refused() {
    let site = Site::new(KeyAlg::MlDsa87);
    let base = site.hub();
    let three = ScPeerChainLimit::new(3).unwrap();
    let limits = ScHubAdmissionLimits {
        max_clients: 7,
        max_handshakes: 3,
        max_handshakes_per_source: 2,
    };
    let relay = Duration::from_millis(750);
    let set = |hub: ScHubTlsConfig, setter: usize| match setter {
        0 => hub.with_key_exchange_policy(Kx::HybridRequired),
        1 => hub.with_authentication_policy(P::MlDsaRequired),
        2 => hub.with_peer_chain_limit(three),
        3 => Ok(hub.with_admission_limits(limits)),
        _ => Ok(hub.with_relay_send_budget(relay).unwrap()),
    };
    let orders = orders();
    assert_eq!(orders.len(), 120);
    let (mut built, mut refused) = (0, 0);
    for order in orders {
        let context = format!("{order:?}");
        let key_exchange_first = order.iter().position(|s| *s == 0).unwrap()
            < order.iter().position(|s| *s == 1).unwrap();
        let result = order
            .iter()
            .try_fold(base.clone(), |hub, setter| set(hub, *setter));
        if !key_exchange_first {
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
                "{context}: {error:?}"
            );
            refused += 1;
            continue;
        }
        let hub = result.unwrap_or_else(|error| panic!("{context}: {error}"));
        assert_ml_dsa_only(&hub, &site, &context);
        assert_eq!(hub.peer_chain_limit(), three, "{context}");
        assert_eq!(hub.admission_limits(), limits, "{context}");
        assert_eq!(hub.relay_send_budget(), relay, "{context}");
        // A later rebuild carries the policy, with a new session store.
        let rebuilt = hub
            .clone()
            .with_peer_chain_limit(ScPeerChainLimit::DEFAULT)
            .unwrap();
        assert!(!Arc::ptr_eq(
            &rebuilt.inner.session_storage,
            &hub.inner.session_storage
        ));
        assert_ml_dsa_only(&rebuilt, &site, &context);
        built += 1;
    }
    assert_eq!((built, refused), (60, 60));
}

/// The pairing is checked on every rebuild: the key exchange cannot leave
/// `hybrid-required` under the policy, a refusal returns no configuration,
/// and the default policy brings the library's whole list back with a new
/// session store.
#[test]
fn a_hub_cannot_leave_hybrid_required_under_the_policy() {
    let site = Site::new(KeyAlg::MlDsa65);
    let required = site.hub_required();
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
    let back = required
        .clone()
        .with_authentication_policy(P::AnySupported)
        .unwrap();
    assert_eq!(back.authentication_policy(), P::AnySupported);
    assert!(back.algorithms().verifies().len() > 2);
    assert!(!Arc::ptr_eq(
        &back.inner.session_storage,
        &required.inner.session_storage
    ));
    // `prefer-hybrid` is open again, and its second configuration returns.
    let prefer = back.with_key_exchange_policy(Kx::PreferHybrid).unwrap();
    assert!(prefer.hybrid_only.is_some());
}

/// A classical site's hub cannot take the policy: its CA is named.
#[test]
fn a_classical_hub_is_refused_the_policy_by_its_ca() {
    let site = Site::new(KeyAlg::P256);
    let error = site
        .hub()
        .with_key_exchange_policy(Kx::HybridRequired)
        .unwrap()
        .with_authentication_policy(P::MlDsaRequired)
        .map(drop)
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScTlsConfigError::AuthenticationPolicy {
                policy: P::MlDsaRequired,
                input: crate::sc_tls::ScTlsInput::CaBundle,
                index: 0,
                ..
            }
        ),
        "{error:?}"
    );
}

/// In memory, hub against node: an ML-DSA node is served and resumes; a
/// classical node that trusts the hub's CA is not, because it has no key
/// for either scheme the hub asks for and so presents no certificate.
#[test]
fn a_required_hub_serves_an_ml_dsa_node_and_refuses_a_classical_one() {
    let site = Site::new(KeyAlg::MlDsa65);
    let hub = site.hub_required();
    let member = site.node_required();
    let first = handshake(&member.clients().hub, &hub.inner);
    assert!(first.connected(), "{:?} {:?}", first.client, first.server);
    let second = handshake(&member.clients().hub, &hub.inner);
    assert!(second.connected());
    assert_eq!(
        second.connections.1.handshake_kind(),
        Some(rustls::HandshakeKind::Resumed)
    );
    let classical = Site::new(KeyAlg::P256);
    let outsider = crate::sc_tls::authentication_test_support::node(
        &[site.ca.der(), classical.ca.der()],
        &classical.leaf(),
    );
    let ended = handshake(&outsider.clients().hub, &hub.inner);
    assert!(!ended.connected());
    assert!(
        matches!(ended.server, Some(rustls::Error::NoCertificatesPresented)),
        "{:?}",
        ended.server
    );
}
