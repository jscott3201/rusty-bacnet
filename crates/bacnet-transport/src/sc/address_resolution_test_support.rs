//! Real listening capability for ACK and direct-discovery interoperability tests.
use super::*;
use crate::sc_tls::{DirectAcceptConfig, DirectListener, ScNodeTlsConfig};
use bacnet_test_pki::{Ca, Spec};

pub(in crate::sc) async fn register_listener(
    transport: ScTransport<LoopbackWebSocket>,
    vmac: Vmac,
    uuid: [u8; 16],
) -> (ScTransport<LoopbackWebSocket>, DirectListener) {
    let ca = Ca::new();
    let leaf = ca.leaf(Spec::names(["localhost"]));
    let tls = ScNodeTlsConfig::from_der(vec![ca.der()], leaf.chain(), leaf.key().der()).unwrap();
    transport
        .with_direct_listener(DirectAcceptConfig::new(
            "127.0.0.1:0".parse().unwrap(),
            vmac,
            uuid,
            tls,
        ))
        .await
        .unwrap()
}
