//! The peer chain limit over real mutual TLS on loopback (#2891), on each
//! of the four ends: a hub and a direct listener refusing a client's chain,
//! a node refusing the chain of a hub or a direct peer it dials. A chain of
//! the limit connects and one more certificate is refused, typed and named;
//! the hub counts it; and a refused chain leaves no session behind, so the
//! next dial is a full handshake that is refused again, where a chain
//! within the limit resumes.

use std::net::SocketAddr;
use std::time::Duration;

use rcgen::{CertificateParams, Issuer, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use super::{DirectAcceptConfig, DirectListener, ScHandshakeKind, ScNodeTlsConfig, TlsWebSocket};
use crate::log_capture::LogCapture;
use crate::sc::{
    ScCertificateRejection, ScConnectError, ScDisconnectCause, ScPeerChainLimit, ScTlsAlert,
    ScTlsFailure,
};
use crate::sc_hub::{ScHub, ScHubTlsConfig};
use bacnet_types::enums::ErrorCode;
use bacnet_types::error::Error;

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

    /// A leaf for 127.0.0.1 and `extra` certificates after it: the CA
    /// certificates of other sites, which a verifier has no use for, so a
    /// chain within the limit still verifies.
    fn identity(&self, extra: usize) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        let key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec!["127.0.0.1".into()])
            .unwrap()
            .signed_by(&key, &Issuer::from_params(&self.params, &self.key))
            .unwrap();
        let mut chain = vec![leaf.der().clone()];
        chain.extend((0..extra).map(|_| Site::new().ca));
        (chain, PrivatePkcs8KeyDer::from(key.serialize_der()).into())
    }

    fn node(&self, extra: usize) -> ScNodeTlsConfig {
        let (chain, key) = self.identity(extra);
        ScNodeTlsConfig::from_der(vec![self.ca.clone()], chain, key).unwrap()
    }

    fn hub(&self, extra: usize) -> ScHubTlsConfig {
        let (chain, key) = self.identity(extra);
        ScHubTlsConfig::from_der(vec![self.ca.clone()], chain, key).unwrap()
    }
}

fn limit(count: usize) -> ScPeerChainLimit {
    ScPeerChainLimit::new(count).unwrap()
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

async fn start_direct(tls: ScNodeTlsConfig) -> DirectListener {
    let config =
        DirectAcceptConfig::new("127.0.0.1:0".parse().unwrap(), [0x21; 6], [0x21; 16], tls);
    bounded(DirectListener::start(config)).await.unwrap().0
}

fn url(addr: SocketAddr) -> String {
    format!("wss://127.0.0.1:{}", addr.port())
}

async fn dial(addr: SocketAddr, tls: ScNodeTlsConfig) -> Result<TlsWebSocket, Error> {
    bounded(TlsWebSocket::connect(&url(addr), tls)).await
}

async fn dial_direct(addr: SocketAddr, tls: ScNodeTlsConfig) -> Result<TlsWebSocket, Error> {
    bounded(TlsWebSocket::connect_direct(&url(addr), tls)).await
}

async fn until(what: &str, check: impl AsyncFn() -> bool) {
    for _ in 0..1000 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never happened: {what}");
}

async fn chain_refusals(hub: &ScHub) -> u64 {
    hub.status().await.outcomes.peer_chain_refusals
}

/// The dial's typed refusal of the peer's chain: how many it presented, and
/// the limit, which the message names too.
fn refused_chain(error: &Error) -> (usize, ScPeerChainLimit) {
    let failure = ScConnectError::from_error(error).and_then(ScConnectError::tls_failure);
    let Some(ScTlsFailure::PeerCertificate(ScCertificateRejection::TooManyCertificates {
        presented,
        limit,
    })) = failure
    else {
        panic!("not refused for its length: {failure:?} ({error})");
    };
    let text = error.to_string();
    assert!(
        text.contains(&format!(
            "presented {presented} certificates, more than this end's limit of {limit}"
        )),
        "{text}"
    );
    // The peer's certificate, refused by this node as the TLS client.
    assert_eq!(
        ScDisconnectCause::from_error(error).error_code(),
        Some(ErrorCode::TLS_SERVER_CERTIFICATE_ERROR)
    );
    (presented, limit)
}

/// The node's side of a refusal by the accepting end: its handshake was
/// over before the peer judged its chain, so it reads the alert after.
fn refused_by_peer(error: &Error) {
    assert_eq!(
        ScConnectError::from_error(error).and_then(ScConnectError::tls_failure),
        Some(ScTlsFailure::AlertReceived(ScTlsAlert::BadCertificate)),
        "{error}"
    );
}

#[tokio::test]
async fn a_hub_takes_a_client_chain_of_the_limit_and_refuses_one_more_every_time() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new();
    let hub = start_hub(site.hub(0)).await;
    let addr = hub.local_addr().unwrap();
    assert_eq!(site.hub(0).peer_chain_limit(), limit(4));

    // Four certificates: verified, and the session resumes.
    let within = site.node(3);
    dial(addr, within.clone()).await.unwrap();
    let again = dial(addr, within).await.unwrap();
    assert_eq!(again.peer_info().handshake_kind(), ScHandshakeKind::Resumed);

    // Five: refused before verification, counted, and named in the log.
    let over = site.node(4);
    refused_by_peer(&dial(addr, over.clone()).await.err().expect("refused"));
    until("the hub counts it", async || {
        chain_refusals(&hub).await == 1
    })
    .await;
    let logged = log.matching("Hub refused the TLS handshake from");
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(
        logged[0].fields["message"].ends_with(
            "the peer presented 5 certificates, more than this end's limit of 4; \
                        refused on the count, before any was checked"
        ),
        "{logged:?}"
    );

    // Nothing was stored for it: the same node dials again in full, and the
    // hub counts the chain again.
    refused_by_peer(&dial(addr, over).await.err().expect("refused again"));
    until("the hub counts it again", async || {
        chain_refusals(&hub).await == 2
    })
    .await;
    let status = hub.status().await;
    assert_eq!(status.outcomes.key_exchange_refusals, 0);
    assert_eq!(status.outcomes.tls_timeouts, 0);
}

#[tokio::test]
async fn a_node_takes_a_hub_chain_of_the_limit_and_refuses_one_more_every_time() {
    let site = Site::new();
    let node = site.node(0);
    assert_eq!(node.peer_chain_limit(), limit(4));

    let hub = start_hub(site.hub(3)).await;
    dial(hub.local_addr().unwrap(), node.clone()).await.unwrap();

    let hub = start_hub(site.hub(4)).await;
    let addr = hub.local_addr().unwrap();
    let error = dial(addr, node.clone()).await.err().expect("refused");
    assert_eq!(refused_chain(&error), (5, limit(4)));
    // What the hub sent is kept for diagnosis, as for any refused chain:
    // the observation comes before the count.
    let seen = ScConnectError::from_error(&error)
        .and_then(ScConnectError::untrusted_peer_info)
        .expect("the presented chain");
    assert_eq!(seen.certificates().len(), 5);

    // No session was stored: the next dial is refused the same way, which
    // only a full handshake can do.
    let error = dial(addr, node.clone()).await.err().expect("refused again");
    assert_eq!(refused_chain(&error), (5, limit(4)));
    // The hub itself refused nothing.
    assert_eq!(chain_refusals(&hub).await, 0);

    // A longer chain is kept only up to the limit and one more: enough to
    // show the refusal, without copying or parsing the rest of it.
    let hub = start_hub(site.hub(9)).await;
    let error = dial(hub.local_addr().unwrap(), node).await.err();
    let error = error.expect("refused");
    assert_eq!(refused_chain(&error), (10, limit(4)));
    let seen = ScConnectError::from_error(&error)
        .and_then(ScConnectError::untrusted_peer_info)
        .expect("the start of the presented chain");
    assert_eq!(seen.certificates().len(), 5);
    // The debug form counts what was kept; the error names all ten.
    assert!(
        format!("{seen:?}").contains("kept_certificates: 5"),
        "{seen:?}"
    );
}

#[tokio::test]
async fn a_direct_listener_takes_a_chain_of_the_limit_and_refuses_one_more_every_time() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new();
    let mut listener = start_direct(site.node(0)).await;
    let addr = listener.local_addr();

    dial_direct(addr, site.node(3)).await.unwrap();

    let over = site.node(4);
    refused_by_peer(
        &dial_direct(addr, over.clone())
            .await
            .err()
            .expect("refused"),
    );
    refused_by_peer(&dial_direct(addr, over).await.err().expect("refused again"));
    until("the listener logs it", async || {
        !log.matching("direct listener refused the TLS handshake from")
            .is_empty()
    })
    .await;
    let logged = log.matching("direct listener refused the TLS handshake from");
    assert!(
        logged[0].fields["message"].contains("presented 5 certificates")
            && logged[0].fields["message"].contains("limit of 4"),
        "{logged:?}"
    );
    listener.stop().await;
}

#[tokio::test]
async fn a_node_refuses_a_direct_peer_chain_over_the_limit_every_time() {
    let site = Site::new();
    let node = site.node(0);
    let mut within = start_direct(site.node(3)).await;
    dial_direct(within.local_addr(), node.clone())
        .await
        .unwrap();
    within.stop().await;

    let mut over = start_direct(site.node(4)).await;
    for _ in 0..2 {
        let error = dial_direct(over.local_addr(), node.clone())
            .await
            .err()
            .expect("refused");
        assert_eq!(refused_chain(&error), (5, limit(4)));
    }
    over.stop().await;
}

/// The one setting moves both ends' limit, and a change of key-exchange
/// policy afterwards keeps it.
#[tokio::test]
async fn the_setting_moves_the_limit_on_both_ends() {
    let site = Site::new();
    let hub = start_hub(
        site.hub(0)
            .with_peer_chain_limit(limit(6))
            .unwrap()
            .with_key_exchange_policy(crate::sc::ScKeyExchangePolicy::ClassicalOnly)
            .unwrap(),
    )
    .await;
    let addr = hub.local_addr().unwrap();
    dial(addr, site.node(5)).await.unwrap();
    refused_by_peer(&dial(addr, site.node(6)).await.err().expect("seven"));
    until("the hub counts it", async || {
        chain_refusals(&hub).await == 1
    })
    .await;

    // A node that takes the leaf alone.
    let strict = site
        .node(0)
        .with_peer_chain_limit(limit(1))
        .unwrap()
        .with_key_exchange_policy(crate::sc::ScKeyExchangePolicy::ClassicalOnly)
        .unwrap();
    assert_eq!(strict.peer_chain_limit(), limit(1));
    let lone = start_hub(site.hub(0)).await;
    dial(lone.local_addr().unwrap(), strict.clone())
        .await
        .unwrap();
    let pair = start_hub(site.hub(1)).await;
    let error = dial(pair.local_addr().unwrap(), strict)
        .await
        .err()
        .expect("two");
    assert_eq!(refused_chain(&error), (2, limit(1)));
}
