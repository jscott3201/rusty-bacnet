//! The FIPS guard's fall-back over real mutual TLS on loopback (#2889, for
//! the guard of #2871). A node and a hub whose `PreferHybrid` the guard
//! lowered build classical-only configurations, settle on a classical group
//! with a peer that offers the hybrids first, and say so in every report of
//! the session: the node's dialled session and its link status, the hub's
//! status and its list of registered sessions. The peer that did not fall
//! back reports no fall-back for the same handshake.
//!
//! No machine this suite runs on is exposed to the guard, so each test
//! marks its thread exposed while it builds the configuration that falls
//! back (`key_exchange::exposure`).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use rcgen::{CertificateParams, Issuer, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use super::key_exchange::exposure::exposed;
use super::{ScNodeTlsConfig, TlsWebSocket};
use crate::port::TransportPort;
use crate::sc::{
    ScKeyExchangeGroup as Group, ScKeyExchangeKind, ScKeyExchangePolicy as Policy, ScTlsSession,
    ScTlsSide, ScTransport,
};
use crate::sc_hub::{ScHub, ScHubTlsConfig};

struct Site {
    params: CertificateParams,
    key: KeyPair,
    ca: CertificateDer<'static>,
}

impl Site {
    fn new() -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let key = KeyPair::generate().unwrap();
        let ca = params.self_signed(&key).unwrap().der().clone();
        Self { params, key, ca }
    }

    fn identity(&self) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec!["127.0.0.1".into()])
            .unwrap()
            .signed_by(&key, &Issuer::from_params(&self.params, &self.key))
            .unwrap();
        (
            cert.der().clone(),
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
    }

    /// A node under the default policy, `PreferHybrid`.
    fn node(&self) -> ScNodeTlsConfig {
        let (cert, key) = self.identity();
        ScNodeTlsConfig::from_der(vec![self.ca.clone()], vec![cert], key).unwrap()
    }

    /// A hub under the default policy, `PreferHybrid`.
    fn hub(&self) -> ScHubTlsConfig {
        let (cert, key) = self.identity();
        ScHubTlsConfig::from_der(vec![self.ca.clone()], vec![cert], key).unwrap()
    }
}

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

/// Dial the hub and register with it as `vmac`: the dialled session, and
/// the started transport, whose link status reads the same connection.
async fn join(
    addr: SocketAddr,
    tls: ScNodeTlsConfig,
    vmac: [u8; 6],
) -> (Arc<ScTlsSession>, ScTransport<TlsWebSocket>) {
    let url = format!("wss://127.0.0.1:{}", addr.port());
    let ws = bounded(TlsWebSocket::connect(&url, tls)).await.unwrap();
    let session = Arc::clone(ws.peer_info().session());
    let mut transport = ScTransport::new(ws, vmac).with_device_uuid([vmac[5]; 16]);
    bounded(transport.start()).await.unwrap();
    (session, transport)
}

/// The hub's report of the one registered client's session.
async fn registered(hub: &ScHub) -> Arc<ScTlsSession> {
    let sessions = hub.sessions().await;
    assert_eq!(sessions.len(), 1, "one client registered");
    Arc::clone(&sessions[0].tls)
}

/// A classical session under `ClassicalOnly`, and whether it says the FIPS
/// guard made it so.
fn assert_classical(session: &ScTlsSession, side: ScTlsSide, fell_back: bool) {
    assert_eq!(session.side(), side);
    assert_eq!(session.key_exchange_policy(), Policy::ClassicalOnly);
    assert_eq!(session.key_exchange_fips_fallback(), fell_back);
    assert_eq!(session.key_exchange(), Some(Group::X25519));
    assert_eq!(session.key_exchange_kind(), ScKeyExchangeKind::Classical);
}

/// A node whose prefer-hybrid fell back offers only the classical groups,
/// so a hub that prefers the hybrids still settles on x25519; the node's
/// session and link status report the fall-back, and the hub's report of
/// the same handshake does not, since the hub did not fall back.
#[tokio::test]
async fn a_node_that_fell_back_dials_classical_and_says_so() {
    let site = Site::new();
    let hub = start_hub(site.hub()).await;
    let node = {
        let _exposed = exposed();
        site.node()
    };
    assert!(node.key_exchange_fips_fallback());
    assert_eq!(node.key_exchange_policy(), Policy::ClassicalOnly);

    let (dialled, transport) = join(hub.local_addr().unwrap(), node, [0x02, 0, 0, 0, 0, 1]).await;
    assert_classical(&dialled, ScTlsSide::Dialled, true);
    let status = transport.connection_status();
    assert_eq!(status.key_exchange_policy, Some(Policy::ClassicalOnly));
    assert_eq!(status.key_exchange, Some(Group::X25519));
    let link = transport.tls_session().expect("the link's session");
    assert!(link.key_exchange_fips_fallback());

    let accepted = registered(&hub).await;
    assert_eq!(accepted.side(), ScTlsSide::Accepted);
    assert_eq!(accepted.key_exchange_policy(), Policy::PreferHybrid);
    assert!(!accepted.key_exchange_fips_fallback());
    assert_eq!(accepted.key_exchange(), Some(Group::X25519));
    bounded(transport.stop()).await.unwrap();
}

/// A hub whose prefer-hybrid fell back lists only the classical groups, so
/// a node that offers the hybrids first settles on x25519; the hub's status
/// and its session of that node report the fall-back, the session counts
/// as classical, and the node's own report of the handshake does not.
#[tokio::test]
async fn a_hub_that_fell_back_accepts_classical_and_says_so() {
    let site = Site::new();
    let config = {
        let _exposed = exposed();
        site.hub()
    };
    assert!(config.key_exchange_fips_fallback());
    let hub = start_hub(config).await;
    let status = hub.status().await;
    assert_eq!(status.key_exchange_policy, Policy::ClassicalOnly);
    assert!(status.key_exchange_fips_fallback);

    let (dialled, transport) = join(
        hub.local_addr().unwrap(),
        site.node(),
        [0x02, 0, 0, 0, 0, 2],
    )
    .await;
    assert_eq!(dialled.key_exchange_policy(), Policy::PreferHybrid);
    assert!(!dialled.key_exchange_fips_fallback());
    assert_eq!(dialled.key_exchange_kind(), ScKeyExchangeKind::Classical);

    let accepted = registered(&hub).await;
    assert_classical(&accepted, ScTlsSide::Accepted, true);
    let status = hub.status().await;
    assert_eq!((status.hybrid_sessions, status.classical_sessions), (0, 1));
    bounded(transport.stop()).await.unwrap();
}

/// The mark is the thread's, and only while held: a configuration built
/// after it drops, or on another thread, meets the guard as this machine
/// is, which is not exposed.
#[test]
fn the_exposure_is_scoped_to_its_thread() {
    let site = Arc::new(Site::new());
    let _exposed = exposed();
    let elsewhere = Arc::clone(&site);
    let other = std::thread::spawn(move || elsewhere.node().key_exchange_fips_fallback());
    assert!(!other.join().unwrap());
    assert!(site.node().key_exchange_fips_fallback());
    drop(_exposed);
    assert!(!site.node().key_exchange_fips_fallback());
}
