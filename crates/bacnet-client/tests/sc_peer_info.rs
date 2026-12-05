//! Configured concrete and erased clients expose the same owned observation.
#![cfg(feature = "sc-tls")]

use bacnet_client::client::BACnetClient;
use bacnet_test_pki::{Ca, Spec};
use bacnet_transport::any::AnyTransport;
use bacnet_transport::sc::{ScConnectError, ScWebSocketErrorKind};
use bacnet_transport::sc_hub::{ScHub, ScHubTlsConfig};
use bacnet_transport::sc_tls::ScNodeTlsConfig;

#[path = "support/sc_peer_certificates.rs"]
mod certificate_example;

#[tokio::test]
async fn configured_concrete_and_erased_clients_observe_their_accepted_hub() {
    let ca = Ca::new();
    let leaf = |name: &str| ca.leaf(Spec::names(["localhost"]).common_name(name));
    let (hub, node) = (leaf("client fixture hub"), leaf("client fixture node"));
    let hub_der = hub.der();
    let tls = ScNodeTlsConfig::from_der(vec![ca.der()], node.chain(), node.key().der()).unwrap();
    let config = ScHubTlsConfig::from_der(vec![ca.der()], hub.chain(), hub.key().der()).unwrap();
    let mut hub = ScHub::start("127.0.0.1:0", config, [0x10; 6], [0x10; 16])
        .await
        .unwrap();
    let url = format!("wss://localhost:{}", hub.local_addr().unwrap().port());
    // This leaf has only DNS:localhost. Both real builder paths must return
    // the rejected attempt's evidence before publishing any client.
    let wrong_name = url.replace("localhost", "127.0.0.1");
    let concrete_error = BACnetClient::sc_builder()
        .hub_url(&wrong_name)
        .tls_config(tls.clone())
        .vmac([0x22; 6])
        .device_uuid([0x22; 16])
        .build()
        .await
        .err()
        .expect("wrong name must be rejected");
    let erased_error = BACnetClient::sc_builder()
        .hub_url(&wrong_name)
        .tls_config(tls.clone())
        .vmac([0x33; 6])
        .device_uuid([0x33; 16])
        .build_any()
        .await
        .err()
        .expect("wrong name must be rejected");
    for error in [&concrete_error, &erased_error] {
        let sc = ScConnectError::from_error(error).unwrap();
        assert!(matches!(
            sc,
            ScConnectError::WebSocket {
                kind: ScWebSocketErrorKind::TlsHandshake,
                ..
            }
        ));
        assert!(error.to_string().contains("not valid for name"));
        let untrusted = sc.untrusted_peer_info().unwrap();
        assert_eq!(untrusted.certificates()[0].der(), hub_der.as_ref());
        assert_eq!(untrusted.server_name(), "127.0.0.1");
        assert_eq!(
            certificate_example::show_rejected(error).unwrap(),
            *untrusted
        );
    }
    let mut concrete = BACnetClient::sc_builder()
        .hub_url(&url)
        .tls_config(tls.clone())
        .vmac([0x22; 6])
        .device_uuid([0x22; 16])
        .build()
        .await
        .unwrap();
    let mut erased = BACnetClient::sc_builder()
        .hub_url(&url)
        .tls_config(tls)
        .vmac([0x33; 6])
        .device_uuid([0x33; 16])
        .build_any()
        .await
        .unwrap();
    let concrete_peer = concrete.transport().hub_peer_info().await.unwrap();
    assert_eq!(
        certificate_example::show_accepted(&concrete)
            .await
            .unwrap()
            .tls()
            .certificates(),
        concrete_peer.tls().certificates()
    );
    let AnyTransport::Sc(sc) = erased.transport() else {
        panic!("expected SC");
    };
    let erased_peer = sc.hub_peer_info().await.unwrap();
    assert_eq!(
        concrete_peer.tls().certificates(),
        erased_peer.tls().certificates()
    );
    assert_eq!(
        concrete_peer.tls().leaf_sha256(),
        erased_peer.tls().leaf_sha256()
    );
    assert_eq!(
        concrete_peer.tls().peer_address(),
        hub.local_addr().unwrap()
    );
    assert_eq!(
        concrete_peer.tls().certificates()[0].der(),
        hub_der.as_ref()
    );
    assert_ne!(
        concrete_peer.tls().connection_id(),
        erased_peer.tls().connection_id()
    );
    concrete.stop().await.unwrap();
    erased.stop().await.unwrap();
    assert!(concrete.transport().hub_peer_info().await.is_none());
    assert!(
        certificate_example::show_accepted(&concrete)
            .await
            .is_none()
    );
    drop(concrete);
    drop(erased);
    assert_eq!(
        concrete_peer.tls().certificates()[0]
            .metadata()
            .unwrap()
            .subject(),
        "CN=client fixture hub"
    );
    hub.stop().await;
}
