use bacnet_transport::{sc_hub::ScHubTlsConfig, sc_tls::ScNodeTlsConfig};
pub struct TestCa {
    pub hub_tls: ScHubTlsConfig,
    pub node_tls: ScNodeTlsConfig,
}

pub fn test_ca() -> TestCa {
    use bacnet_test_pki::{Ca, Spec};
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let ca = Ca::new();
    let hub = ca.leaf(Spec::names(["localhost", "127.0.0.1"]));
    let hub_tls = ScHubTlsConfig::from_der(vec![ca.der()], hub.chain(), hub.key().der()).unwrap();

    let node = ca.leaf(Spec::names(["node", "localhost", "127.0.0.1"]));
    let node_tls =
        ScNodeTlsConfig::from_der(vec![ca.der()], node.chain(), node.key().der()).unwrap();

    TestCa { hub_tls, node_tls }
}
