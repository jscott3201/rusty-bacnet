//! A server over BACnet/SC declares its own TLS configuration in its PICS
//! (#2871): read back from the configuration it dials with, key included.

use bacnet_transport::sc::{ScKeyExchangePolicy as Policy, ScSignatureScheme};

use super::support::{Certificates, run};
use crate::pics::PicsConfig;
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
            let pics = f.server().generate_pics(&PicsConfig::default()).await;
            assert_eq!(pics.sc_tls.as_ref(), Some(&expected));
            assert_eq!(expected.key_exchange_policy(), policy);
            // The key is the server's own, so the signing line is exact.
            assert_eq!(
                expected.signs_with(),
                Some(ScSignatureScheme::EcdsaSecp256r1Sha256)
            );
            let text = pics.generate_text();
            assert!(
                text.lines().any(|line| {
                    line.starts_with("  Signature scheme signed with:")
                        && line.ends_with(" ecdsa_secp256r1_sha256")
                }),
                "{text}"
            );
            assert!(
                text.lines().any(|line| {
                    line.starts_with("  Key-exchange policy:")
                        && line.ends_with(&format!(" {policy}"))
                }),
                "{text}"
            );

            // What the caller gives is printed as given.
            let given = bacnet_transport::sc::ScTlsAlgorithms::for_policy(Policy::HybridRequired);
            let config = PicsConfig {
                sc_tls: Some(given.clone()),
                ..PicsConfig::default()
            };
            assert_eq!(f.server().generate_pics(&config).await.sc_tls, Some(given));
        })
        .await;
    }
}
