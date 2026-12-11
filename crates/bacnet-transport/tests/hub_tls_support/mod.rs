use std::time::Duration;
use std::{net::SocketAddr, sync::Arc};

use bacnet_test_pki::{Ca, Spec};
use bacnet_transport::sc_hub::ScHub;
use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

/// How long a step may take in these tests: their bound before the shared
/// helpers (#2917), and under the hub's default 10 s handshake budgets, so a
/// budget can't end a step that waits for a refusal or a close in its place.
/// `sc_hub_tls`'s deadline checks also tell its short budgets from those
/// defaults by it.
const UNDER_THE_HUB_BUDGETS: Duration = Duration::from_secs(3);

/// [`bacnet_test_support::bounded_for`] at [`UNDER_THE_HUB_BUDGETS`].
#[track_caller]
pub fn bounded<F: IntoFuture>(future: F) -> impl Future<Output = F::Output> {
    bacnet_test_support::bounded_for(UNDER_THE_HUB_BUDGETS, future)
}

pub type Peer = WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>;
pub const HUB_VMAC: [u8; 6] = [0x10; 6];
pub const HUB_UUID: [u8; 16] = [0x10; 16];

pub struct Identity {
    pub cert: CertificateDer<'static>,
    pub key: PrivateKeyDer<'static>,
}

pub struct Fixture {
    pub ca: CertificateDer<'static>,
    pub server: Identity,
    pub good: Identity,
    // Shared by several test binaries; only sc_hub_tls reads these.
    #[allow(dead_code)]
    pub wrong: Identity,
    #[allow(dead_code)]
    pub expired: Identity,
    #[allow(dead_code)]
    pub future: Identity,
    /// Signed by a CA with the site CA's subject and another key.
    #[allow(dead_code)]
    pub namesake: Identity,
}

impl Fixture {
    pub fn new() -> Self {
        let site = Ca::new();
        let foreign = Ca::new();
        let leaf = |ca: &Ca, spec: Spec| {
            let leaf = ca.leaf(spec);
            Identity {
                cert: leaf.der(),
                key: leaf.key().der(),
            }
        };
        let localhost = || Spec::names(["localhost"]);
        Self {
            ca: site.der(),
            server: leaf(&site, localhost()),
            good: leaf(&site, localhost()),
            wrong: leaf(&foreign, localhost()),
            expired: leaf(&site, localhost().expired()),
            future: leaf(&site, localhost().not_yet_valid()),
            namesake: leaf(&site.impostor(), localhost()),
        }
    }

    pub fn client(
        &self,
        identity: Option<&Identity>,
        version: &'static rustls::SupportedProtocolVersion,
    ) -> Arc<rustls::ClientConfig> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.ca.clone()).unwrap();
        let builder = rustls::ClientConfig::builder_with_protocol_versions(&[version])
            .with_root_certificates(roots);
        Arc::new(match identity {
            Some(id) => builder
                .with_client_auth_cert(vec![id.cert.clone()], id.key.clone_key())
                .unwrap(),
            None => builder.with_no_client_auth(),
        })
    }
}

pub async fn websocket(address: SocketAddr, config: Arc<rustls::ClientConfig>) -> Peer {
    let tcp = bounded(TcpStream::connect(address)).await.unwrap();
    // Like production SC sockets (#900): no Nagle delay between messages.
    tcp.set_nodelay(true).unwrap();
    let tls = bounded(
        TlsConnector::from(config).connect(ServerName::try_from("localhost").unwrap(), tcp),
    )
    .await
    .unwrap();
    let request = tokio_tungstenite::tungstenite::client::ClientRequestBuilder::new(
        format!("wss://localhost:{}", address.port())
            .parse()
            .unwrap(),
    )
    .with_sub_protocol("hub.bsc.bacnet.org");
    bounded(tokio_tungstenite::client_async(request, tls))
        .await
        .unwrap()
        .0
}

pub async fn connect(peer: &mut Peer, id: u8, uuid: [u8; 16]) {
    connect_with_hub_identity(peer, id, HUB_VMAC, uuid).await;
}

pub async fn connect_with_hub_identity(peer: &mut Peer, id: u8, vmac: [u8; 6], uuid: [u8; 16]) {
    // Independent AB.2.10/11 wire vector: fixed 26-byte Connect payload.
    let mut request = vec![6, 0, 0x22, id];
    request.extend_from_slice(&[id; 6]);
    request.extend_from_slice(&[id; 16]);
    request.extend_from_slice(&[0x05, 0xc4, 0x05, 0xc4]);
    bounded(peer.send(Message::Binary(request.into())))
        .await
        .unwrap();
    let Message::Binary(accepted) = bounded(peer.next()).await.unwrap().unwrap() else {
        panic!("expected SC Connect-Accept");
    };
    assert_eq!(&accepted[..4], &[7, 0, 0x22, id]);
    assert_eq!(&accepted[4..10], &vmac);
    assert_eq!(&accepted[10..26], &uuid);
    assert_eq!(accepted.len(), 30);
}

pub async fn relay(sender: &mut Peer, recipient: &mut Peer, id: u8) {
    // Unicast NPDU: the hub replaces destination VMAC with originating VMAC.
    let mut sent = vec![1, 4, 0x33, id];
    sent.extend_from_slice(&[2; 6]);
    sent.extend_from_slice(&[1, 0, 0x10, 8]);
    bounded(sender.send(Message::Binary(sent.into())))
        .await
        .unwrap();
    let received = bounded(recipient.next()).await.unwrap().unwrap();
    let mut expected = vec![1, 8, 0x33, id];
    expected.extend_from_slice(&[1; 6]);
    expected.extend_from_slice(&[1, 0, 0x10, 8]);
    assert_eq!(received, Message::Binary(expected.into()));
}

// The body is caught by each caller so explicit stop/join also runs on assertion
// failure; Drop is only the last-resort fallback for a broken cleanup itself.
pub async fn finish(mut hub: ScHub, outcome: std::thread::Result<()>) {
    // stop() joins the accept task that owns the listener. Rebinding the
    // freed port here to show it could lose it to another process (#1419),
    // and these tests check the hub's connections, not its port.
    bounded(hub.stop()).await;
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}
