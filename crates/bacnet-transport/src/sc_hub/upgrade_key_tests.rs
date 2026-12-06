//! The hub refuses a WebSocket upgrade whose `Sec-WebSocket-Key` is
//! malformed, logs why, and still upgrades a request with a valid key
//! (#2871).

use super::deadline_test_support::TestTls;
use super::*;
use crate::log_capture::LogCapture;
use crate::port_ownership::connect_loopback;
use crate::sc_frame::BACNET_SC_HUB_SUBPROTOCOL;
use crate::sc_tls::upgrade_key_test_support::{
    MALFORMED_KEYS, VALID_KEY, refusal, switched, upgrade_answer,
};

async fn answer(tls: &TestTls, hub: &ScHub, key: &str) -> Vec<u8> {
    let tcp = connect_loopback(hub.local_addr().unwrap()).await;
    let mut stream = tls.connect_tls(tcp).await;
    upgrade_answer(&mut stream, "/", BACNET_SC_HUB_SUBPROTOCOL, key).await
}

#[tokio::test]
async fn hub_refuses_a_malformed_websocket_key_and_upgrades_a_valid_one() {
    let (logs, _guard) = LogCapture::start();
    let tls = TestTls::new();
    let mut hub = ScHub::start("127.0.0.1:0", tls.hub_config.clone(), [0x10; 6], [0x10; 16])
        .await
        .unwrap();
    for key in MALFORMED_KEYS {
        let answer = answer(&tls, &hub, key).await;
        assert!(
            !switched(&answer),
            "key {key:?} upgraded: {}",
            String::from_utf8_lossy(&answer)
        );
    }
    let refusals = logs.matching("Hub WebSocket upgrade failed");
    assert_eq!(refusals.len(), MALFORMED_KEYS.len(), "{refusals:?}");
    for event in &refusals {
        assert!(event.fields["message"].ends_with(&refusal()), "{event:?}");
    }
    // Each is counted as a refused upgrade (#2888).
    let refused = || async { hub.status().await.outcomes.websocket_upgrade_refusals };
    assert_eq!(refused().await, MALFORMED_KEYS.len() as u64);

    let answer = answer(&tls, &hub, VALID_KEY).await;
    assert!(switched(&answer), "{}", String::from_utf8_lossy(&answer));
    assert_eq!(
        logs.matching("Hub WebSocket upgrade failed").len(),
        MALFORMED_KEYS.len()
    );
    assert_eq!(refused().await, MALFORMED_KEYS.len() as u64);
    hub.stop().await;
}
