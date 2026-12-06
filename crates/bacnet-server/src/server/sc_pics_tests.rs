//! A server over BACnet/SC declares its own TLS configuration in its PICS
//! (#2871): read back from the configuration it dials with, key included,
//! and never replaced by a declaration the caller hands in.

use bacnet_transport::sc::{ScKeyExchangePolicy as Policy, ScSignatureScheme, ScTlsAlgorithms};

use super::support::{Certificates, run};
use crate::pics::{PicsConfig, PicsScTls};
use crate::server::BACnetServer;

#[tokio::test]
async fn a_server_over_sc_declares_the_configuration_it_runs() {
    for policy in [Policy::PreferHybrid, Policy::ClassicalOnly] {
        run(async |f| {
            let mut certs = Certificates::new();
            let node = certs.clients[0]
                .clone()
                .with_key_exchange_policy(policy)
                .unwrap();
            let expected = node.algorithms();
            certs.clients[0] = node;
            f.hub(&certs).await;
            f.start(&certs, BACnetServer::sc_builder()).await;

            // The caller left it out: the server's own configuration.
            let pics = f
                .server()
                .generate_pics(&PicsConfig::default())
                .await
                .unwrap();
            assert_eq!(pics.sc_tls.node.as_ref(), Some(&expected));
            assert_eq!(pics.sc_tls.hub, None);
            assert_eq!(expected.key_exchange_policy(), policy);
            // The key is the server's own, so the signing lines are exact.
            assert_eq!(
                expected.signs_with(),
                Some(ScSignatureScheme::EcdsaSecp256r1Sha256)
            );
            let text = pics.generate_text();
            for (item, value) in [
                ("Signature scheme signed with", "ecdsa_secp256r1_sha256"),
                ("Signs with the required profile's scheme", "yes"),
                ("Key-exchange policy", policy.as_str()),
            ] {
                assert!(
                    text.lines().any(|line| {
                        line.starts_with(&format!("  {item}:"))
                            && line.ends_with(&format!(" {value}"))
                    }),
                    "{item}: {text}"
                );
            }

            // The server's own declaration handed back is the same PICS.
            let same = PicsConfig {
                sc_tls: PicsScTls {
                    node: Some(expected.clone()),
                    ..PicsScTls::default()
                },
                ..PicsConfig::default()
            };
            let again = f.server().generate_pics(&same).await.unwrap();
            assert_eq!(again.sc_tls, pics.sc_tls);

            // A different node declaration is refused: a running server's
            // PICS never prints a policy the server does not run. The same
            // policy read without the server's key differs too.
            for other in [Policy::HybridRequired, policy] {
                let given = ScTlsAlgorithms::for_policy(other);
                let config = PicsConfig {
                    sc_tls: PicsScTls {
                        node: Some(given.clone()),
                        ..PicsScTls::default()
                    },
                    ..PicsConfig::default()
                };
                let refused = f.server().generate_pics(&config).await.unwrap_err();
                assert_eq!(refused.given(), &given);
                assert_eq!(refused.running(), &expected);
                // The message names what differs and nothing else: under
                // the server's own policy that is the signing scheme and
                // the hub check, both read only from a node configuration,
                // never "the same policy differs from itself".
                let signing = "the signing scheme (declared none: read without a key, running \
                               ecdsa_secp256r1_sha256), the hub check (declared none, running \
                               name check required, no key pins)";
                let differs = if other == policy {
                    signing.to_string()
                } else {
                    format!(
                        "the key-exchange policy (declared {other}, running {policy}), the \
                         key-exchange groups, {signing}"
                    )
                };
                assert_eq!(
                    refused.to_string(),
                    format!(
                        "the PICS configuration's BACnet/SC TLS declaration for the node role \
                         differs from the configuration this server runs; they differ in: \
                         {differs}; leave the node declaration out and the server declares \
                         its own"
                    )
                );
            }

            // The hub role is the caller's to declare: it is printed beside
            // the server's own node role and does not touch it.
            let hub = ScTlsAlgorithms::for_policy(Policy::HybridRequired);
            let config = PicsConfig {
                sc_tls: PicsScTls {
                    hub: Some(hub.clone()),
                    ..PicsScTls::default()
                },
                ..PicsConfig::default()
            };
            let both = f.server().generate_pics(&config).await.unwrap();
            assert_eq!(both.sc_tls.node.as_ref(), Some(&expected));
            assert_eq!(both.sc_tls.hub, Some(hub));
        })
        .await;
    }
}
