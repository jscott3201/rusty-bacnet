//! The key-exchange policy's own check and log lines over real mutual TLS
//! (#2871): the comparison each of the four paths makes after a handshake,
//! and what a refusal and a start under a non-default policy log. The
//! negotiation itself is covered from outside, in `tests/sc_key_exchange.rs`.

use std::net::SocketAddr;
use std::time::Duration;

use rcgen::{CertificateParams, Issuer, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use super::{DirectAcceptConfig, DirectListener, ScNodeTlsConfig, TlsWebSocket};
use crate::log_capture::LogCapture;
use crate::sc::{
    ScConnectError, ScKeyExchangeFailure, ScKeyExchangeGroup as Group,
    ScKeyExchangePolicy as Policy, ScTlsFailure,
};
use crate::sc_hub::{ScHub, ScHubTlsConfig};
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

    fn node(&self, policy: Policy) -> ScNodeTlsConfig {
        let (cert, key) = self.identity();
        ScNodeTlsConfig::from_der(vec![self.ca.clone()], vec![cert], key)
            .unwrap()
            .with_key_exchange_policy(policy)
            .unwrap()
    }

    fn hub(&self, policy: Policy) -> ScHubTlsConfig {
        let (cert, key) = self.identity();
        ScHubTlsConfig::from_der(vec![self.ca.clone()], vec![cert], key)
            .unwrap()
            .with_key_exchange_policy(policy)
            .unwrap()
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

/// The messages logged at warn or above.
fn warnings(log: &LogCapture) -> Vec<String> {
    log.warnings()
        .into_iter()
        .filter_map(|event| event.fields.get("message").cloned())
        .collect()
}

fn outside_policy(error: &Error) -> ScKeyExchangeFailure {
    match ScConnectError::from_error(error) {
        Some(ScConnectError::WebSocket {
            tls: Some(ScTlsFailure::KeyExchange(failure)),
            ..
        }) => *failure,
        other => panic!("not a key-exchange failure: {other:?} ({error})"),
    }
}

/// A configuration whose TLS lists are classical but which records
/// hybrid-required: the library settles on x25519, and only the check after
/// the handshake stands between that and a connection.
const SETTLED: ScKeyExchangeFailure = ScKeyExchangeFailure::OutsidePolicy {
    policy: Policy::HybridRequired,
    negotiated: Some(Group::X25519),
};

#[tokio::test]
async fn a_hub_dial_that_settles_outside_the_policy_is_dropped_before_the_upgrade() {
    let site = Site::new();
    let hub = start_hub(site.hub(Policy::ClassicalOnly)).await;
    let node = site
        .node(Policy::ClassicalOnly)
        .recorded_as(Policy::HybridRequired);
    let error = dial(hub.local_addr().unwrap(), node)
        .await
        .err()
        .expect("refused");
    assert_eq!(outside_policy(&error), SETTLED);
    assert!(error.to_string().contains("settled on x25519"), "{error}");
    // The hub saw TLS finish and then no upgrade request.
    until("the hub lets go", async || {
        hub.status().await.handshake_count == 0
    })
    .await;
    assert_eq!(hub.status().await.client_count, 0);
}

#[tokio::test]
async fn a_direct_dial_that_settles_outside_the_policy_is_dropped_before_the_upgrade() {
    let site = Site::new();
    let mut listener = start_direct(site.node(Policy::ClassicalOnly)).await;
    let node = site
        .node(Policy::ClassicalOnly)
        .recorded_as(Policy::HybridRequired);
    let error = dial_direct(listener.local_addr(), node)
        .await
        .err()
        .expect("refused");
    assert_eq!(outside_policy(&error), SETTLED);
    listener.stop().await;
}

#[tokio::test]
async fn a_hub_accept_that_settles_outside_the_policy_is_closed_counted_and_logged() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new();
    let hub = start_hub(
        site.hub(Policy::ClassicalOnly)
            .recorded_as(Policy::HybridRequired),
    )
    .await;
    // TLS finishes for the node; the hub closes instead of upgrading.
    let error = dial(hub.local_addr().unwrap(), site.node(Policy::ClassicalOnly))
        .await
        .err()
        .expect("closed by the hub");
    assert!(
        !matches!(
            ScConnectError::from_error(&error),
            Some(ScConnectError::WebSocket {
                tls: Some(ScTlsFailure::KeyExchange(_)),
                ..
            })
        ),
        "the node's own policy was met: {error}"
    );
    until("the hub counts it", async || {
        let status = hub.status().await;
        status.outcomes.key_exchange_refusals == 1 && status.handshake_count == 0
    })
    .await;
    assert_eq!(hub.status().await.client_count, 0);
    let closed = log.matching("Hub closed the connection from");
    assert_eq!(closed.len(), 1, "{closed:?}");
    assert_eq!(closed[0].level, tracing::Level::WARN);
    assert!(closed[0].fields["message"].ends_with(&SETTLED.to_string()));
}

#[tokio::test]
async fn a_direct_accept_that_settles_outside_the_policy_is_closed_and_logged() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new();
    let mut listener = start_direct(
        site.node(Policy::ClassicalOnly)
            .recorded_as(Policy::HybridRequired),
    )
    .await;
    let outcome = dial_direct(listener.local_addr(), site.node(Policy::ClassicalOnly)).await;
    assert!(outcome.is_err(), "the listener went on to the upgrade");
    until("the listener logs it", async || {
        !log.matching("direct listener closed the connection from")
            .is_empty()
    })
    .await;
    let closed = log.matching("direct listener closed the connection from");
    assert!(closed[0].fields["message"].ends_with(&SETTLED.to_string()));
    until("the listener lets go", async || {
        listener.active_connections() == 0
    })
    .await;
    listener.stop().await;
}

/// A refusal for want of a common group is logged with the policy's name
/// (the library's text does not carry it); any other TLS failure keeps the
/// library's own detail.
#[tokio::test]
async fn a_refused_offer_is_logged_by_policy_and_other_failures_by_their_detail() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new();
    let hub = start_hub(site.hub(Policy::HybridRequired)).await;
    dial(hub.local_addr().unwrap(), site.node(Policy::ClassicalOnly))
        .await
        .err()
        .expect("no group in common");
    until("the hub counts it", async || {
        hub.status().await.outcomes.key_exchange_refusals == 1
    })
    .await;
    let refused = log.matching("Hub refused the TLS handshake from");
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].level, tracing::Level::WARN);
    let text = &refused[0].fields["message"];
    assert!(text.contains("hybrid-required policy"), "{text}");
    assert!(
        !text.contains("classical") && !text.contains("prefer"),
        "{text}"
    );

    // A node from another site, offering the hybrid: a certificate failure.
    let hub = start_hub(site.hub(Policy::HybridRequired)).await;
    let _ = dial(
        hub.local_addr().unwrap(),
        Site::new().node(Policy::HybridRequired),
    )
    .await;
    until("the hub logs it", async || {
        !log.matching("Hub TLS handshake failed for").is_empty()
    })
    .await;
    assert_eq!(hub.status().await.outcomes.key_exchange_refusals, 0);
    assert_eq!(log.matching("Hub refused the TLS handshake from").len(), 1);

    // The direct listener words its refusal the same way.
    let mut listener = start_direct(site.node(Policy::HybridRequired)).await;
    dial_direct(listener.local_addr(), site.node(Policy::ClassicalOnly))
        .await
        .err()
        .expect("no group in common");
    until("the listener logs it", async || {
        !log.matching("direct listener refused the TLS handshake from")
            .is_empty()
    })
    .await;
    let text = &log.matching("direct listener refused the TLS handshake from")[0].fields["message"];
    assert!(text.contains("hybrid-required policy"), "{text}");
    listener.stop().await;
}

#[tokio::test]
async fn each_start_under_a_policy_that_is_not_the_default_warns_once() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new();

    let hub = start_hub(site.hub(Policy::PreferHybrid)).await;
    let mut listener = start_direct(site.node(Policy::PreferHybrid)).await;
    let dialer =
        |policy| crate::sc::ScHubDialer::new(&url(hub.local_addr().unwrap()), site.node(policy));
    let _transport = bounded(dialer(Policy::PreferHybrid).connect([0x31; 6], None))
        .await
        .unwrap();
    // Only the policy's own lines: a link dropped above may warn too.
    let said_at_start = || -> Vec<String> {
        let mut all = warnings(&log);
        all.retain(|line| line.contains(": key exchange is "));
        all
    };
    assert_eq!(
        said_at_start(),
        Vec::<String>::new(),
        "the default is quiet"
    );
    listener.stop().await;

    for (policy, said) in [
        (Policy::ClassicalOnly, "key exchange is classical only"),
        (Policy::HybridRequired, "key exchange is hybrid only"),
    ] {
        let before = said_at_start().len();
        let _hub = start_hub(site.hub(policy)).await;
        let mut listener = start_direct(site.node(policy)).await;
        let _transport = bounded(dialer(policy).connect([0x32; 6], None))
            .await
            .unwrap();
        let new = said_at_start().split_off(before);
        assert_eq!(new.len(), 3, "{new:?}");
        for (line, role) in new.iter().zip(["hub", "direct listener", "node"]) {
            assert!(
                line.starts_with(&format!("BACnet/SC {role}: {said}")),
                "{line}"
            );
        }
        listener.stop().await;
    }
}

/// Under the default policy a classical connection is the state an owner can
/// act on, so the dial says so at info; a hybrid one is a debug line.
#[tokio::test]
async fn a_classical_connection_under_the_default_policy_is_logged_at_info() {
    let (log, _guard) = LogCapture::start();
    let site = Site::new();
    let hub = start_hub(site.hub(Policy::PreferHybrid)).await;
    dial(hub.local_addr().unwrap(), site.node(Policy::PreferHybrid))
        .await
        .unwrap();
    let hybrid = log.matching("BACnet/SC connection to");
    assert_eq!(hybrid.len(), 1, "{hybrid:?}");
    assert_eq!(hybrid[0].level, tracing::Level::DEBUG);
    assert!(hybrid[0].fields["message"].ends_with("uses key exchange X25519MLKEM768"));

    let hub = start_hub(site.hub(Policy::ClassicalOnly)).await;
    dial(hub.local_addr().unwrap(), site.node(Policy::PreferHybrid))
        .await
        .unwrap();
    let classical = log.matching("BACnet/SC connection to");
    assert_eq!(classical.len(), 2);
    // Info unless another test in this process logged one within the
    // throttle interval; then debug. Never a warning: it is not a fault.
    assert!(classical[1].level >= tracing::Level::INFO);
    assert!(classical[1].fields["message"].contains("x25519"));
}
