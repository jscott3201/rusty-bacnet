//! What a start under the authentication policy logs (#2872), over real
//! mutual TLS on loopback: a hub, a direct listener and a hub dialer each
//! warn once under `ml-dsa-required`, and none does under the default.

use std::time::Duration;

use bacnet_test_pki::KeyAlg;

use super::super::authentication_test_support::Site;
use super::super::{DirectAcceptConfig, DirectListener, ScNodeTlsConfig};
use crate::log_capture::LogCapture;
use crate::sc::ScAuthenticationPolicy as P;
use crate::sc_hub::{ScHub, ScHubTlsConfig};

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("a loopback step took more than 10 seconds")
}

async fn start_hub(config: ScHubTlsConfig) -> ScHub {
    bounded(ScHub::start("127.0.0.1:0", config, [0x10; 6], [0x10; 16]))
        .await
        .unwrap()
}

async fn start_direct(tls: ScNodeTlsConfig) -> DirectListener {
    let config =
        DirectAcceptConfig::new("127.0.0.1:0".parse().unwrap(), [0x21; 6], [0x21; 16], tls);
    bounded(DirectListener::start(config)).await.unwrap().0
}

#[tokio::test]
async fn each_start_under_ml_dsa_required_warns_once_and_the_default_is_quiet() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new(KeyAlg::MlDsa65);
    // Only the policy's own lines: a link dropped below may warn too.
    let said_at_start = || -> Vec<String> {
        log.warnings()
            .into_iter()
            .filter_map(|event| event.fields.get("message").cloned())
            .filter(|line| line.contains(": authentication is "))
            .collect()
    };
    for (policy, expected) in [(P::AnySupported, 0), (P::MlDsaRequired, 3)] {
        let (hub_tls, node_tls) = match policy {
            P::MlDsaRequired => (site.hub_required(), site.node_required()),
            _ => (site.hub(), site.node()),
        };
        let before = said_at_start().len();
        let hub = start_hub(hub_tls).await;
        assert_eq!(hub.status().await.authentication_policy, policy);
        let mut listener = start_direct(node_tls.clone()).await;
        let url = format!("wss://127.0.0.1:{}", hub.local_addr().unwrap().port());
        let dialer = crate::sc::ScHubDialer::new(&url, node_tls);
        let _transport = bounded(dialer.connect([0x31; 6], None)).await.unwrap();
        let new = said_at_start().split_off(before);
        assert_eq!(new.len(), expected, "{policy}: {new:?}");
        for (line, role) in new.iter().zip(["hub", "direct listener", "node"]) {
            assert!(
                line.starts_with(&format!(
                    "BACnet/SC {role}: authentication is ML-DSA only (ml-dsa-required policy)"
                )),
                "{line}"
            );
        }
        listener.stop().await;
    }
}
