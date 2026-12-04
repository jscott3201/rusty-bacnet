//! A test site whose CA gives every client a certificate of its own, so a
//! test chooses which hub connections share a certificate's budgets: the
//! control-message limit (#2034) and the broadcast sender budget (#2900).
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use rcgen::{CertificateParams, Issuer, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::ClientRequestBuilder;

use super::deadline_test_support::{ClientWs, poll_io, request};
use super::{ScHub, ScHubTlsConfig};
use crate::sc_frame::BACNET_SC_HUB_SUBPROTOCOL;
use crate::sc_tls::boxed;

/// One CA, the hub's certificate for localhost, and a fresh client
/// certificate for each [`Site::client`].
pub(super) struct Site {
    params: CertificateParams,
    key: KeyPair,
    ca: CertificateDer<'static>,
}

impl Site {
    pub(super) fn new() -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let key = KeyPair::generate().unwrap();
        let ca = params.self_signed(&key).unwrap().der().clone();
        Self { params, key, ca }
    }

    fn leaf(&self, name: &str) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec![name.into()])
            .unwrap()
            .signed_by(&key, &Issuer::from_params(&self.params, &self.key))
            .unwrap();
        let key = PrivatePkcs8KeyDer::from(key.serialize_der()).into();
        (leaf.der().clone(), key)
    }

    pub(super) fn hub(&self) -> ScHubTlsConfig {
        let (leaf, key) = self.leaf("localhost");
        ScHubTlsConfig::from_der(vec![self.ca.clone()], vec![leaf], key).unwrap()
    }

    /// A client presenting a certificate no other client has.
    pub(super) fn client(&self) -> Arc<rustls::ClientConfig> {
        let (leaf, key) = self.leaf("bacnet-client");
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.ca.clone()).unwrap();
        let config = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_client_auth_cert(vec![leaf], key)
            .unwrap();
        Arc::new(config)
    }
}

/// TLS with `client`'s certificate, the hub upgrade, and Connect as VMAC
/// and UUID `id`.
pub(super) async fn connect(client: &Arc<rustls::ClientConfig>, hub: &ScHub, id: u8) -> ClientWs {
    let address = hub.local_addr().unwrap();
    let mut peer = poll_io(boxed(|| async {
        let tcp = crate::port_ownership::connect_loopback(address).await;
        tcp.set_nodelay(true).unwrap();
        let tls = tokio_rustls::TlsConnector::from(client.clone())
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap();
        let request = ClientRequestBuilder::new(
            format!("wss://localhost:{}", address.port())
                .parse()
                .unwrap(),
        )
        .with_sub_protocol(BACNET_SC_HUB_SUBPROTOCOL);
        tokio_tungstenite::client_async(request, tls)
            .await
            .unwrap()
            .0
    }))
    .await;
    poll_io(peer.send(request([id; 6], [id; 16])))
        .await
        .unwrap();
    match poll_io(peer.next()).await.unwrap().unwrap() {
        Message::Binary(accept) => assert_eq!(accept[0], 7, "Connect-Accept"),
        other => panic!("expected binary frame, got {other:?}"),
    }
    peer
}

/// Wait until `hub` has `count` registered clients.
pub(super) async fn until_clients(hub: &ScHub, count: usize) {
    poll_io(async {
        while hub.status().await.client_count != count {
            tokio::task::yield_now().await;
        }
    })
    .await;
}
