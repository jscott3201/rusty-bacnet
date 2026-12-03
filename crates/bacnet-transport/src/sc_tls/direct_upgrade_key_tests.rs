//! The direct listener refuses a WebSocket upgrade whose
//! `Sec-WebSocket-Key` is malformed, logs why, and still upgrades a request
//! with a valid key (#2871).
use super::*;
use crate::log_capture::LogCapture;
use crate::port_ownership::connect_loopback;
use crate::sc_frame::BACNET_SC_DIRECT_SUBPROTOCOL;
use crate::sc_tls::upgrade_key_test_support::{
    MALFORMED_KEYS, VALID_KEY, refusal, switched, upgrade_answer,
};
use std::sync::Arc;

fn client(ca: &TestCa) -> tokio_rustls::TlsConnector {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca.ca.clone()).unwrap();
    let (chain, key) = ca.issue(vec!["node".into()]);
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .with_root_certificates(roots)
    .with_client_auth_cert(chain, PrivatePkcs8KeyDer::from(key.serialize_der()).into())
    .unwrap();
    tokio_rustls::TlsConnector::from(Arc::new(config))
}

async fn answer(listener: &DirectListener, ca: &TestCa, key: &str) -> Vec<u8> {
    let tcp = connect_loopback(listener.local_addr()).await;
    let server_name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    let mut tls =
        tokio::time::timeout(Duration::from_secs(3), client(ca).connect(server_name, tcp))
            .await
            .unwrap()
            .unwrap();
    upgrade_answer(&mut tls, "/.bacnet/sc", BACNET_SC_DIRECT_SUBPROTOCOL, key).await
}

#[tokio::test]
async fn direct_listener_refuses_a_malformed_websocket_key_and_upgrades_a_valid_one() {
    let (logs, _guard) = LogCapture::start();
    let ca = TestCa::generate();
    let (mut listener, _rx) = start_listener(&ca, |c| c).await;
    for key in MALFORMED_KEYS {
        let answer = answer(&listener, &ca, key).await;
        assert!(
            !switched(&answer),
            "key {key:?} upgraded: {}",
            String::from_utf8_lossy(&answer)
        );
    }
    let refusals = logs.matching("direct WebSocket upgrade failed");
    assert_eq!(refusals.len(), MALFORMED_KEYS.len(), "{refusals:?}");
    for event in &refusals {
        assert!(event.fields["message"].ends_with(&refusal()), "{event:?}");
    }
    wait_counts(&listener, 0, 0).await;

    let answer = answer(&listener, &ca, VALID_KEY).await;
    assert!(switched(&answer), "{}", String::from_utf8_lossy(&answer));
    assert_eq!(
        logs.matching("direct WebSocket upgrade failed").len(),
        MALFORMED_KEYS.len()
    );
    listener.stop().await;
}
