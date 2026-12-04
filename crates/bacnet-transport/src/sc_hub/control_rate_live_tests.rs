//! The relay's per-certificate network-layer message limit (#2034), over
//! public startup and TLS loopback with frozen Tokio time and wire barriers.
//! Each test site has one CA and gives every client a certificate of its
//! own, so a test chooses which connections share a budget.
use super::*;
use crate::sc::ScControlRateLimit;
use crate::sc_frame::{BACNET_SC_HUB_SUBPROTOCOL, BROADCAST_VMAC};
use crate::sc_hub::ScHubHandshakeTimeouts;
use crate::sc_hub::deadline_test_support::{ClientWs, TestTls, poll_io, request};
use crate::sc_tls::boxed;
use bacnet_types::error::Error;
use futures_util::{SinkExt, StreamExt};
use rcgen::{CertificateParams, Issuer, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::ClientRequestBuilder;

/// One CA, the hub's certificate for localhost, and a fresh client
/// certificate for each [`Site::client`].
struct Site {
    params: CertificateParams,
    key: KeyPair,
    ca: CertificateDer<'static>,
}

impl Site {
    fn new() -> Self {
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

    fn hub(&self) -> ScHubTlsConfig {
        let (leaf, key) = self.leaf("localhost");
        ScHubTlsConfig::from_der(vec![self.ca.clone()], vec![leaf], key).unwrap()
    }

    /// A client presenting a certificate no other client has.
    fn client(&self) -> Arc<rustls::ClientConfig> {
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

/// Network-layer message type 0x00, the router query: the message bit is set.
const CONTROL: &[u8] = &[1, 0x80, 0x00];
/// An NPDU carrying an APDU (message bit clear).
const APDU: &[u8] = &[1, 0x00, 0x10, 0x08];

async fn send(peer: &mut ClientWs, wire: Vec<u8>) {
    poll_io(peer.send(Message::Binary(wire.into())))
        .await
        .unwrap();
}

async fn recv(peer: &mut ClientWs) -> Vec<u8> {
    match poll_io(peer.next()).await.unwrap().unwrap() {
        Message::Binary(data) => data.to_vec(),
        other => panic!("expected binary frame, got {other:?}"),
    }
}

/// TLS with `client`'s certificate, the hub upgrade, and Connect as VMAC
/// and UUID `id`.
async fn connect(client: &Arc<rustls::ClientConfig>, hub: &ScHub, id: u8) -> ClientWs {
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
    assert_eq!(recv(&mut peer).await[0], 7);
    peer
}

/// An Encapsulated-NPDU frame, built independently of the product encoder.
/// The hub's unicast relay carries the origin and drops the destination.
fn npdu(id: u16, origin: Option<Vmac>, dest: Option<Vmac>, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![
        1,
        u8::from(origin.is_some()) * 8 + u8::from(dest.is_some()) * 4,
    ];
    bytes.extend_from_slice(&id.to_be_bytes());
    for vmac in [origin, dest].into_iter().flatten() {
        bytes.extend_from_slice(&vmac);
    }
    bytes.extend_from_slice(payload);
    bytes
}

/// Send `count` frames of `payload` from `peer` to `dest`, ids from `first`.
async fn burst(peer: &mut ClientWs, first: u16, count: u16, dest: Vmac, payload: &[u8]) {
    for id in first..first + count {
        send(peer, npdu(id, None, Some(dest), payload)).await;
    }
}

/// Heartbeat round trip: everything `peer` sent before it has been handled,
/// and nothing else was queued for `peer` ahead of the answer.
async fn barrier(peer: &mut ClientWs) {
    send(peer, vec![10, 0, 0xCA, 0xFE]).await;
    assert_eq!(recv(peer).await, [11, 0, 0xCA, 0xFE]);
}

/// The ids of the Encapsulated-NPDU frames `peer` receives up to a barrier.
async fn relayed_ids(peer: &mut ClientWs) -> Vec<u16> {
    send(peer, vec![10, 0, 0xCA, 0xFE]).await;
    let mut ids = Vec::new();
    loop {
        let received = recv(peer).await;
        if received == [11, 0, 0xCA, 0xFE] {
            return ids;
        }
        assert_eq!(received[0], 1, "only relayed NPDUs before the barrier");
        ids.push(u16::from_be_bytes([received[2], received[3]]));
    }
}

async fn start(config: ScHubTlsConfig) -> ScHub {
    ScHub::start("127.0.0.1:0", config, [16; 6], [16; 16])
        .await
        .unwrap()
}

async fn drops(hub: &ScHub) -> u64 {
    hub.status().await.outcomes.control_rate_drops
}

async fn until_clients(hub: &ScHub, count: usize) {
    poll_io(async {
        while hub.status().await.client_count != count {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_over_limit_certificate_is_dropped_and_counted_while_others_relay() {
    let site = Site::new();
    let limit = ScControlRateLimit::new(4, 2);
    let mut hub = start(site.hub().with_control_rate_limit(limit)).await;
    let mut a = connect(&site.client(), &hub, 42).await;
    let mut b = connect(&site.client(), &hub, 43).await;
    let mut c = connect(&site.client(), &hub, 44).await;

    // Unicast: the first four of a's ten pass, byte for byte.
    burst(&mut a, 0, 10, [43; 6], CONTROL).await;
    barrier(&mut a).await;
    for id in 0..4 {
        assert_eq!(recv(&mut b).await, npdu(id, Some([42; 6]), None, CONTROL));
    }
    barrier(&mut b).await;
    assert_eq!(drops(&hub).await, 6);

    // APDUs are never charged, from the exhausted source or anyone.
    burst(&mut a, 100, 8, [43; 6], APDU).await;
    barrier(&mut a).await;
    assert_eq!(relayed_ids(&mut b).await, (100..108).collect::<Vec<_>>());
    // Another certificate has its own budget.
    burst(&mut c, 200, 4, [43; 6], CONTROL).await;
    barrier(&mut c).await;
    assert_eq!(relayed_ids(&mut b).await, (200..204).collect::<Vec<_>>());
    // Broadcast spends the same budget, and an over-limit message to a
    // missing target is a control-rate drop, not a missing target.
    burst(&mut a, 300, 1, BROADCAST_VMAC, CONTROL).await;
    burst(&mut a, 301, 1, [99; 6], CONTROL).await;
    barrier(&mut a).await;
    assert!(relayed_ids(&mut b).await.is_empty());
    assert!(relayed_ids(&mut c).await.is_empty());
    let outcomes = hub.status().await.outcomes;
    assert_eq!(outcomes.control_rate_drops, 8);
    assert_eq!(outcomes.unicast_no_target, 0);

    // 2 a second: half a token at 250 ms is not enough, a whole one at
    // 500 ms is (quarter seconds keep the bucket's arithmetic exact).
    tokio::time::advance(Duration::from_millis(250)).await;
    burst(&mut a, 400, 1, [43; 6], CONTROL).await;
    barrier(&mut a).await;
    tokio::time::advance(Duration::from_millis(250)).await;
    burst(&mut a, 401, 2, [43; 6], CONTROL).await;
    barrier(&mut a).await;
    assert_eq!(relayed_ids(&mut b).await, [401]);
    assert_eq!(drops(&hub).await, 10);

    // A whole idle window refills to the burst, never past it.
    tokio::time::advance(Duration::from_secs(10)).await;
    burst(&mut a, 500, 6, BROADCAST_VMAC, CONTROL).await;
    barrier(&mut a).await;
    assert_eq!(relayed_ids(&mut b).await, (500..504).collect::<Vec<_>>());
    assert_eq!(relayed_ids(&mut c).await, (500..504).collect::<Vec<_>>());
    assert_eq!(drops(&hub).await, 12);
    poll_io(hub.stop()).await;
}

#[tokio::test(start_paused = true)]
async fn a_message_the_limit_drops_spends_no_broadcast_budget() {
    let site = Site::new();
    let config = site
        .hub()
        .with_control_rate_limit(ScControlRateLimit::new(2, 1))
        .with_broadcast_rate_policy(ScHubBroadcastRatePolicy {
            sender_burst: 4,
            sender_per_second: 1,
            global_burst: 64,
            global_per_second: 16,
        });
    let mut hub = start(config).await;
    let mut a = connect(&site.client(), &hub, 42).await;
    let mut b = connect(&site.client(), &hub, 43).await;

    burst(&mut a, 0, 4, BROADCAST_VMAC, CONTROL).await;
    barrier(&mut a).await;
    assert_eq!(relayed_ids(&mut b).await, [0, 1]);
    assert_eq!(drops(&hub).await, 2);
    // Two broadcast tokens left of four: both APDUs pass, a third does not.
    burst(&mut a, 10, 3, BROADCAST_VMAC, APDU).await;
    barrier(&mut a).await;
    assert_eq!(relayed_ids(&mut b).await, [10, 11]);
    assert_eq!(
        hub.broadcast_drop_counts(),
        ScHubBroadcastDropCounts {
            sender_exhausted: 1,
            global_exhausted: 0,
        }
    );
    assert_eq!(drops(&hub).await, 2);
    poll_io(hub.stop()).await;
}

#[tokio::test(start_paused = true)]
async fn parallel_connections_with_one_certificate_share_its_budget() {
    let site = Site::new();
    let (alice, other, observer) = (site.client(), site.client(), site.client());
    let limit = ScControlRateLimit::new(3, 1);
    let mut hub = start(site.hub().with_control_rate_limit(limit)).await;
    let mut b = connect(&observer, &hub, 43).await;
    let mut a = connect(&alice, &hub, 42).await;
    burst(&mut a, 0, 2, [43; 6], CONTROL).await;
    barrier(&mut a).await;
    assert_eq!(relayed_ids(&mut b).await, [0, 1]);

    // A second connection with the same certificate, at another VMAC and
    // UUID, spends what is left of the same budget.
    let mut parallel = connect(&alice, &hub, 44).await;
    burst(&mut parallel, 10, 3, [43; 6], CONTROL).await;
    barrier(&mut parallel).await;
    assert_eq!(relayed_ids(&mut b).await, [10]);
    assert_eq!(drops(&hub).await, 2);
    // So does the first, and another certificate has a budget of its own.
    let mut d = connect(&other, &hub, 46).await;
    burst(&mut a, 20, 1, [43; 6], CONTROL).await;
    burst(&mut d, 30, 3, [43; 6], CONTROL).await;
    barrier(&mut a).await;
    barrier(&mut d).await;
    assert_eq!(relayed_ids(&mut b).await, [30, 31, 32]);
    assert_eq!(drops(&hub).await, 3);
    poll_io(hub.stop()).await;
}

#[tokio::test(start_paused = true)]
async fn a_reconnect_spends_the_same_certificates_budget() {
    let site = Site::new();
    let (alice, observer) = (site.client(), site.client());
    let limit = ScControlRateLimit::new(3, 1);
    let mut hub = start(site.hub().with_control_rate_limit(limit)).await;
    let mut b = connect(&observer, &hub, 43).await;
    let mut a = connect(&alice, &hub, 42).await;
    burst(&mut a, 0, 5, [43; 6], CONTROL).await;
    barrier(&mut a).await;
    assert_eq!(relayed_ids(&mut b).await, [0, 1, 2]);
    assert_eq!(drops(&hub).await, 2);

    // The hub keeps the budget past the connection: reconnecting, at
    // another VMAC and UUID, refills nothing.
    drop(a);
    until_clients(&hub, 1).await;
    let mut again = connect(&alice, &hub, 45).await;
    burst(&mut again, 10, 2, [43; 6], CONTROL).await;
    barrier(&mut again).await;
    assert!(relayed_ids(&mut b).await.is_empty());
    assert_eq!(drops(&hub).await, 4);

    // It refills at its rate, whichever connection then spends it.
    tokio::time::advance(Duration::from_secs(1)).await;
    burst(&mut again, 20, 2, [43; 6], CONTROL).await;
    barrier(&mut again).await;
    assert_eq!(relayed_ids(&mut b).await, [20]);
    assert_eq!(drops(&hub).await, 5);
    poll_io(hub.stop()).await;
}

#[tokio::test(start_paused = true)]
async fn the_default_limit_is_the_transports_and_passes_a_burst_of_256() {
    let site = Site::new();
    let config = site.hub();
    assert_eq!(config.control_rate_limit(), ScControlRateLimit::default());
    let mut hub = start(config).await;
    let mut a = connect(&site.client(), &hub, 42).await;
    let mut b = connect(&site.client(), &hub, 43).await;
    burst(&mut a, 0, 257, [43; 6], CONTROL).await;
    barrier(&mut a).await;
    assert_eq!(relayed_ids(&mut b).await.len(), 256);
    assert_eq!(drops(&hub).await, 1);
    poll_io(hub.stop()).await;
}

#[tokio::test]
async fn every_startup_rejects_an_invalid_control_rate_limit_before_bind() {
    let tls = TestTls::new();
    for (burst, per_second) in [(0, 1), (1, 0), (4097, 1)] {
        for api in 0..4 {
            let config = tls
                .hub_config
                .clone()
                .with_control_rate_limit(ScControlRateLimit::new(burst, per_second));
            let result = match api {
                0 => ScHub::start("invalid bind address", config, [16; 6], [16; 16]).await,
                1 => {
                    ScHub::start_with_uuid("invalid bind address", config, [16; 6], [16; 16]).await
                }
                2 => {
                    ScHub::start_with_uuid_and_timeouts(
                        "invalid bind address",
                        config,
                        [16; 6],
                        [16; 16],
                        ScHubHandshakeTimeouts::default(),
                    )
                    .await
                }
                _ => {
                    ScHub::start_with_tls_config(
                        "invalid bind address",
                        config,
                        [16; 6],
                        [16; 16],
                        ScHubHandshakeTimeouts::default(),
                    )
                    .await
                }
            };
            assert!(
                matches!(&result, Err(Error::InvalidConfig(message))
                    if message.to_string().starts_with("BACnet/SC control-message rate")),
                "burst {burst} at {per_second}/s"
            );
        }
    }
}
