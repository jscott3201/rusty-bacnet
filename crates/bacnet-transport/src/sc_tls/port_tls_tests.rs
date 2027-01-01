//! A port's TLS configuration over real TLS on loopback (#2852, design
//! note §6.5 and §6.6): the stored set in force before the first dial and
//! never after, the hub-chain check through the new configuration's own
//! hub verifier, the swap's fresh session state and generation, the sweep
//! that makes the hub connection again, and when a link takes changes.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bacnet_test_pki::{Ca, Leaf, Spec};
use bacnet_test_support::{bounded, wait_until};
use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier};
use bacnet_types::sc_port::{ScPortCertificatePems, ScPortChanges, ScPortStatus, is_one_pem_block};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use tokio::net::TcpListener;

use super::super::{ScHandshakeKind, ScNodeTlsConfig, is_port_certificate};
use super::{ScPortTls, pem};
use crate::port::TransportPort;
use crate::sc::{ScDisconnectCause, ScEvent, ScReconnectConfig};
use crate::sc_hub::{ScHub, ScHubTlsConfig};

const VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];

/// Two CAs, the node's leaf from the first, and a hub.
struct Site {
    first: Ca,
    second: Ca,
    node: Leaf,
}

impl Site {
    fn new() -> Self {
        let first = Ca::new();
        let node = first.leaf(Spec::names(["node"]));
        Self {
            first,
            second: Ca::new(),
            node,
        }
    }

    /// The node trusting `cas`, on its leaf from the first CA.
    fn node(&self, cas: &[&Ca]) -> ScNodeTlsConfig {
        let cas = cas.iter().map(|ca| ca.der()).collect();
        ScNodeTlsConfig::from_der(cas, vec![self.node.der()], self.node.key().der()).unwrap()
    }

    /// A set the port could store: the node's key certified by `ca`, which
    /// is the only issuer.
    fn set_of(&self, ca: &Ca) -> ScPortCertificatePems {
        let operational = ca.certify(self.node.key(), Spec::names(["node"]));
        ScPortCertificatePems::new(
            operational.pem().into_bytes(),
            [ca.pem().into_bytes(), Vec::new()],
        )
    }

    /// A hub whose certificate `ca` issued, taking clients of either CA.
    async fn hub(&self, ca: &Ca) -> ScHub {
        let leaf = ca.leaf(Spec::names(["127.0.0.1"]));
        let cas = vec![self.first.der(), self.second.der()];
        let tls = ScHubTlsConfig::from_der(cas, leaf.chain(), leaf.key().der()).unwrap();
        bounded(ScHub::start("127.0.0.1:0", tls, [0x10; 6], [0x10; 16]))
            .await
            .unwrap()
    }
}

fn url(addr: SocketAddr) -> String {
    format!("wss://127.0.0.1:{}", addr.port())
}

/// `certificates` with both direct-connect settings off, as a start or a
/// stored set gives them.
fn stored(certificates: ScPortCertificatePems) -> ScPortChanges {
    let mut changes = ScPortChanges::default();
    changes.direct_initiate = Some(false);
    changes.direct_accept = Some(false);
    changes.certificates = Some(certificates);
    changes
}

/// Only new certificates, as an activation gives them.
fn written(certificates: ScPortCertificatePems) -> ScPortChanges {
    let mut changes = ScPortChanges::default();
    changes.certificates = Some(certificates);
    changes
}

fn reconnects() -> ScReconnectConfig {
    ScReconnectConfig {
        initial_delay_ms: 10,
        max_delay_ms: 50,
        max_retries: Some(50),
    }
}

/// A TLS server on `ca`'s leaf that counts the handshakes that complete,
/// then drops each connection.
async fn counting_server(ca: &Ca) -> (SocketAddr, Arc<AtomicUsize>) {
    let leaf = ca.leaf(Spec::names(["127.0.0.1"]));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(leaf.chain(), leaf.key().der())
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let completed = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&completed);
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            if acceptor.accept(tcp).await.is_ok() {
                count.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    (addr, completed)
}

/// The certificates a configuration runs on read back as a port's Files
/// hold them, each one PEM block the TLS library's reader decodes to the
/// same DER; a chain, or more than two CAs, doesn't fit there.
#[test]
fn the_certificates_in_effect_read_back_as_the_files_hold_them() {
    let site = Site::new();
    let pems = ScPortTls::new(site.node(&[&site.first]))
        .certificates()
        .unwrap();
    assert!(is_port_certificate(&pems.operational));
    let leaf = CertificateDer::from_pem_slice(&pems.operational).unwrap();
    assert_eq!(leaf, site.node.der());
    let issuer = CertificateDer::from_pem_slice(&pems.issuers[0]).unwrap();
    assert_eq!(issuer, site.first.der());
    assert!(pems.issuers[1].is_empty());

    let refused = |config| ScPortTls::new(config).certificates().unwrap_err();
    let three = refused(site.node(&[&site.first, &site.second, &Ca::new()]));
    assert_eq!(
        three.property,
        Some(PropertyIdentifier::ISSUER_CERTIFICATE_FILES)
    );
    assert!(three.details.contains("trusts 3 CA"), "{}", three.details);
    let middle = site.first.intermediate(Spec::names(["middle"]));
    let leaf = middle.leaf(Spec::names(["node"]));
    let chained =
        ScNodeTlsConfig::from_der(vec![site.first.der()], leaf.chain(), leaf.key().der()).unwrap();
    let chained = refused(chained);
    assert_eq!(
        chained.property,
        Some(PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE)
    );
    assert!(
        chained.details.contains("with 1 intermediate"),
        "{}",
        chained.details
    );
}

/// Every length mod 3, and lines past 64 characters, round-trip through
/// the library's reader and the one-block rule.
#[test]
fn the_pem_encoder_round_trips_every_length() {
    for len in 1..200usize {
        let der: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
        let text = pem(&der);
        assert!(is_one_pem_block(&text, "CERTIFICATE"), "{len}");
        let back = CertificateDer::from_pem_slice(&text).unwrap();
        assert_eq!(back.as_ref(), der.as_slice(), "{len}");
        let body = String::from_utf8(text).unwrap();
        assert!(body.lines().all(|line| line.len() <= 64), "{len}");
    }
}

/// A hub dialer's clone has its own port configuration, made from what the
/// dialer was built with: a set restored on one, or a dial begun through
/// it, leaves the other as built and free to restore.
#[tokio::test]
async fn a_hub_dialer_s_clones_change_apart() {
    let site = Site::new();
    let first = crate::sc::ScHubDialer::new(
        "wss://hub.example/",
        site.node(&[&site.first, &site.second]),
    );
    let as_built = first.port_tls().certificates();
    let second = first.clone();
    let set = stored(site.set_of(&site.second));
    assert_eq!(first.port_tls().restore_stored(&set), Ok(None));
    assert_eq!(first.port_tls().certificates().ok(), set.certificates);
    assert_eq!(second.port_tls().certificates(), as_built);
    assert_eq!(first.clone().port_tls().certificates(), as_built);

    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = closed.local_addr().unwrap();
    drop(closed);
    assert!(
        bounded(first.port_tls().dial_hub(&url(addr)))
            .await
            .is_err()
    );
    assert_eq!(second.port_tls().restore_stored(&set), Ok(None));
    assert_eq!(second.port_tls().certificates().ok(), set.certificates);
}

/// The stored set goes in force before the first dial, with the start's
/// verdict and its direct-connect settings, and never once a dial has
/// begun; the start then finds it running and changes nothing, and
/// refuses any other set.
#[tokio::test]
async fn a_stored_set_runs_before_the_first_dial_and_never_after() {
    let site = Site::new();
    let port = ScPortTls::new(site.node(&[&site.first, &site.second]));
    assert!(port.initiates() && port.accepts(), "on until stored off");
    let mut on = stored(site.set_of(&site.second));
    on.direct_accept = Some(true);
    assert_eq!(port.restore_stored(&on), Ok(None));
    assert!(port.accepts() && !port.initiates());
    let set = stored(site.set_of(&site.second));
    assert_eq!(port.restore_stored(&set), Ok(None));
    assert_eq!(port.certificates().ok(), set.certificates);
    assert!(!port.initiates() && !port.accepts());

    let restore = port.restore_at_start(&set).unwrap();
    assert_eq!(restore.outside_validity, None);
    restore.swap.swap().unwrap().run();
    let other = stored(site.set_of(&site.first));
    let refused = port.restore_at_start(&other).unwrap_err();
    assert_eq!(
        refused.error,
        (ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED)
    );

    // A dial to nothing still began: the set can no longer change.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = closed.local_addr().unwrap();
    drop(closed);
    assert!(bounded(port.dial_hub(&url(addr))).await.is_err());
    assert_eq!(port.restore_stored(&other), Err(super::connected_first()));
    assert_eq!(port.certificates().ok(), set.certificates);
}

/// The gate on the hub path: a stored set that drops the issuer of a hub
/// the built trust takes is in force before the first dial, so no
/// handshake with that hub completes, on the first dial or a redial. With
/// nothing stored, the same hub's handshake completes.
#[tokio::test]
async fn a_stored_set_that_drops_the_hub_s_issuer_keeps_every_handshake_from_completing() {
    let site = Site::new();
    let (addr, completed) = counting_server(&site.first).await;

    let built = ScPortTls::new(site.node(&[&site.first, &site.second]));
    let _ = bounded(built.dial_hub(&url(addr))).await;
    wait_until("the built trust's handshake", async || {
        completed.load(Ordering::SeqCst) == 1
    })
    .await;

    let gated = ScPortTls::new(site.node(&[&site.first, &site.second]));
    gated
        .restore_stored(&stored(site.set_of(&site.second)))
        .unwrap();
    for _ in 0..3 {
        assert!(bounded(gated.connect(&url(addr), VMAC)).await.is_err());
    }
    assert_eq!(completed.load(Ordering::SeqCst), 1);
}

/// The hub-chain check (§6.5): the new configuration's own hub verifier,
/// on the chain the hub last presented, refuses issuers that would cut off
/// a hub the running trust took, as CERTIFICATE_INVALID on the issuer
/// Files; with the hub's issuer kept, the same operational certificate
/// passes. A hub reissued under issuers not yet trusted is refused under
/// the running trust, so its chain refuses nothing: the operator's new
/// issuer verifies it, and a set that doesn't goes ahead too. With no
/// chain held the check can't run and the activation goes ahead.
#[tokio::test]
async fn the_new_issuers_must_verify_the_hub_s_chain() {
    let site = Site::new();
    let hub = site.hub(&site.first).await;
    let hub_url = url(hub.local_addr().unwrap());
    let port = ScPortTls::new(site.node(&[&site.first]));

    let unchecked = port.prepare(&written(site.set_of(&site.second)), Default::default());
    assert!(unchecked.is_ok(), "no chain held: {:?}", unchecked.err());

    let _ws = bounded(port.dial_hub(&hub_url)).await.unwrap();
    let Err(refusal) = port.prepare(&written(site.set_of(&site.second)), Default::default()) else {
        panic!("the hub's chain does not verify under the second CA");
    };
    assert_eq!(
        refusal.error,
        (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_INVALID)
    );
    assert_eq!(
        refusal.property,
        Some(PropertyIdentifier::ISSUER_CERTIFICATE_FILES)
    );
    let mut both = site.set_of(&site.second);
    both.issuers[1] = site.first.pem().into_bytes();
    assert!(port.prepare(&written(both), Default::default()).is_ok());

    // A hub reissued under the second CA is refused under the first: the
    // operator's new issuer goes ahead, and so does a set that would refuse
    // the reissued hub too, since the running trust refuses it already.
    let reissued = site.hub(&site.second).await;
    let reissued_url = url(reissued.local_addr().unwrap());
    let refused = ScPortTls::new(site.node(&[&site.first]));
    assert!(bounded(refused.dial_hub(&reissued_url)).await.is_err());
    let mut with_second = site.set_of(&site.first);
    with_second.issuers[1] = site.second.pem().into_bytes();
    assert!(
        refused
            .prepare(&written(with_second), Default::default())
            .is_ok()
    );
    let first_only = site.set_of(&site.first);
    assert!(
        refused
            .prepare(&written(first_only), Default::default())
            .is_ok()
    );
}

/// Only a chain a dial under the running configuration took can refuse a
/// change. A stranger who answers once at the hub's address leaves a chain
/// that refuses nothing, so it can't block an activation; a resumed dial
/// of the real hub gives back the chain of the session it resumes; a chain
/// taken before the latest swap refuses nothing until a dial under the new
/// configuration takes it again.
#[tokio::test]
async fn only_a_hub_the_running_trust_took_can_refuse_a_change() {
    let site = Site::new();
    let hub = site.hub(&site.first).await;
    let hub_url = url(hub.local_addr().unwrap());
    let stranger = site.hub(&Ca::new()).await;
    let stranger_url = url(stranger.local_addr().unwrap());
    let port = ScPortTls::new(site.node(&[&site.first]));
    let mut keeps = site.set_of(&site.second);
    keeps.issuers[1] = site.first.pem().into_bytes();
    let drops = site.set_of(&site.second);
    let refuses = |set: &ScPortCertificatePems| {
        port.prepare(&written(set.clone()), Default::default())
            .is_err()
    };

    bounded(port.dial_hub(&hub_url)).await.unwrap();
    assert!(refuses(&drops), "the hub the running trust took is cut off");
    assert!(bounded(port.dial_hub(&stranger_url)).await.is_err());
    assert!(!refuses(&keeps), "a stranger's chain blocks an activation");
    // The real hub's chain is kept beside the stranger's: a stranger who
    // answers after it does not turn the check into a log line.
    assert!(refuses(&drops), "a stranger's chain hid the hub's");

    let resumed = bounded(port.dial_hub(&hub_url)).await.unwrap();
    assert_eq!(
        resumed.peer_info().handshake_kind(),
        ScHandshakeKind::Resumed
    );
    assert!(refuses(&drops), "a resumed dial gives the hub's chain");

    port.prepare(&written(keeps), Default::default())
        .unwrap()
        .swap()
        .unwrap()
        .run();
    assert!(!refuses(&drops), "taken before the swap");
    bounded(port.dial_hub(&hub_url)).await.unwrap();
    assert!(refuses(&drops), "taken again under the new configuration");
}

/// A hub the running trust took, then reissued under an issuer it does
/// not trust: the operator's set that drops the old issuer for the new
/// one takes the later chain, so it goes ahead even though it refuses
/// the chain taken before; a set that takes neither is refused.
#[tokio::test]
async fn a_reissued_hub_s_later_chain_lets_its_new_issuer_in() {
    let site = Site::new();
    let hub = site.hub(&site.first).await;
    let port = ScPortTls::new(site.node(&[&site.first]));
    bounded(port.dial_hub(&url(hub.local_addr().unwrap())))
        .await
        .unwrap();
    let reissued = site.hub(&site.second).await;
    let reissued_url = url(reissued.local_addr().unwrap());
    assert!(bounded(port.dial_hub(&reissued_url)).await.is_err());

    let takes_new = port.prepare(&written(site.set_of(&site.second)), Default::default());
    assert!(takes_new.is_ok(), "{:?}", takes_new.err());
    let third = Ca::new();
    let takes_neither = port.prepare(&written(site.set_of(&third)), Default::default());
    assert!(takes_neither.is_err(), "a set that takes neither chain");
}

/// The swap installs new TLS configurations: a session from before it is
/// not resumed. A dial that finishes after a swap is closed at admission,
/// and a swap prepared against an older generation is refused.
#[tokio::test]
async fn a_swap_resumes_nothing_and_closes_a_dial_it_overtook() {
    let site = Site::new();
    let hub = site.hub(&site.first).await;
    let hub_url = url(hub.local_addr().unwrap());
    let port = ScPortTls::new(site.node(&[&site.first]));
    bounded(port.dial_hub(&hub_url)).await.unwrap();
    let again = bounded(port.dial_hub(&hub_url)).await.unwrap();
    assert_eq!(again.peer_info().handshake_kind(), ScHandshakeKind::Resumed);

    let first = port
        .prepare(&written(site.set_of(&site.first)), Default::default())
        .unwrap();
    let overtaken = port
        .prepare(&written(site.set_of(&site.first)), Default::default())
        .unwrap();
    first.swap().unwrap().run();
    assert!(overtaken.swap().is_err());
    let fresh = bounded(port.dial_hub(&hub_url)).await.unwrap();
    assert_eq!(fresh.peer_info().handshake_kind(), ScHandshakeKind::Full);

    // Hold a dial at its TCP accept, swap, then let it reach the hub.
    let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_addr = relay.local_addr().unwrap();
    let dialling = port.clone();
    let dial = tokio::spawn(async move { dialling.dial_hub(&url(relay_addr)).await });
    let (mut held, _) = bounded(relay.accept()).await.unwrap();
    let swap = port
        .prepare(&written(site.set_of(&site.first)), Default::default())
        .unwrap();
    swap.swap().unwrap().run();
    let hub_addr = hub.local_addr().unwrap();
    tokio::spawn(async move {
        let mut upstream = tokio::net::TcpStream::connect(hub_addr).await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut held, &mut upstream).await;
    });
    let Err(error) = bounded(dial).await.unwrap() else {
        panic!("a dial a swap overtook is closed");
    };
    assert!(
        error.to_string().contains("an activation replaced"),
        "{error}"
    );
}

/// An activation's reconnect gives up the hub connection made under the
/// old configuration, as a local close, and recovery makes it again under
/// the new one, with a full handshake.
#[tokio::test]
async fn the_sweep_makes_the_hub_connection_again() {
    let site = Site::new();
    let hub = site.hub(&site.first).await;
    let port = ScPortTls::new(site.node(&[&site.first]));
    let mut transport = bounded(port.connect(&url(hub.local_addr().unwrap()), VMAC))
        .await
        .unwrap()
        .with_device_uuid([0x42; 16])
        .with_reconnect(reconnects());
    let mut events = transport.connection_events();
    let _rx = bounded(transport.start()).await.unwrap();
    let monitor = transport.link_monitor();
    assert!(monitor.can_change());
    assert!(matches!(
        bounded(events.recv()).await,
        Ok(ScEvent::Connected { .. })
    ));

    let set = site.set_of(&site.first);
    let swap = monitor.prepare(&written(set.clone())).unwrap();
    let reconnect = swap.swap().unwrap();
    assert_eq!(monitor.certificates(), Ok(set));
    reconnect.run();
    let ended = bounded(events.recv()).await.unwrap();
    assert!(
        matches!(
            &ended,
            ScEvent::Disconnected {
                cause: ScDisconnectCause::LocalClose,
                ..
            }
        ),
        "{ended:?}"
    );
    loop {
        if let ScEvent::Connected { .. } = bounded(events.recv()).await.unwrap() {
            break;
        }
    }
    let session = monitor.tls_session().unwrap();
    assert_eq!(session.handshake(), ScHandshakeKind::Full);
    transport.stop().await.unwrap();
}

/// A link takes changes only once started, bound to the port's
/// configuration, with reconnects on (a retry limit of none is off) and
/// no direct function, and refuses a direct-connect setting turned on;
/// without reconnects it still runs a stored set, and a connector, a
/// failover socket or a failover dial of the application's own unbinds
/// it.
#[tokio::test]
async fn a_link_takes_changes_only_with_every_piece_in_place() {
    let site = Site::new();
    let hub = site.hub(&site.first).await;
    let hub_url = &url(hub.local_addr().unwrap());
    let site = &site;
    let built = |reconnect: bool| async move {
        let port = ScPortTls::new(site.node(&[&site.first]));
        let transport = bounded(port.connect(hub_url, VMAC)).await.unwrap();
        let transport = transport.with_device_uuid([0x42; 16]);
        match reconnect {
            true => transport.with_reconnect(reconnects()),
            false => transport,
        }
    };

    let mut ready = built(true).await;
    let monitor = ready.link_monitor();
    assert!(!monitor.can_change(), "not yet started");
    let _rx = bounded(ready.start()).await.unwrap();
    assert!(monitor.can_change());
    ready.stop().await.unwrap();

    let mut ready = built(true).await;
    let _rx = bounded(ready.start()).await.unwrap();
    let monitor = ready.link_monitor();
    for (on, property) in [
        (true, PropertyIdentifier::SC_DIRECT_CONNECT_INITIATE_ENABLE),
        (false, PropertyIdentifier::SC_DIRECT_CONNECT_ACCEPT_ENABLE),
    ] {
        let mut changes = written(site.set_of(&site.first));
        changes.direct_initiate = Some(on);
        changes.direct_accept = Some(!on);
        let Err(refusal) = monitor.prepare(&changes) else {
            panic!("a setting turned on is refused: the link holds no direct connection");
        };
        assert_eq!(refusal.property, Some(property));
    }
    ready.stop().await.unwrap();

    let mut once = built(false).await;
    let _rx = bounded(once.start()).await.unwrap();
    let monitor = once.link_monitor();
    assert!(!monitor.can_change());
    assert!(monitor.certificates().is_ok());
    let refusal = monitor.prepare(&written(site.set_of(&site.first)));
    assert!(refusal.is_err());
    once.stop().await.unwrap();

    // No retries at all: the link never reconnects, so takes no changes.
    let mut none = built(false).await.with_reconnect(ScReconnectConfig {
        max_retries: Some(0),
        ..reconnects()
    });
    let _rx = bounded(none.start()).await.unwrap();
    let monitor = none.link_monitor();
    assert!(!monitor.settings().unwrap().reconnects);
    assert!(!monitor.can_change());
    none.stop().await.unwrap();

    let mut foreign = built(true).await.with_connector(|| async {
        Err::<super::super::TlsWebSocket, _>(bacnet_types::error::Error::invalid_config(
            "a dial of its own",
        ))
    });
    let _rx = bounded(foreign.start()).await.unwrap();
    let monitor = foreign.link_monitor();
    assert!(!monitor.can_change());
    assert!(monitor.certificates().is_err());
    foreign.stop().await.unwrap();

    // A failover hub, given as a socket or a dial, unbinds it too.
    let other = ScPortTls::new(site.node(&[&site.first]));
    let socket = bounded(other.dial_hub(hub_url)).await.unwrap();
    let by_socket = built(true).await.with_failover(socket);
    let by_dial = built(true).await.with_failover_connector(|| async {
        Err::<super::super::TlsWebSocket, _>(bacnet_types::error::Error::invalid_config(
            "a failover dial of its own",
        ))
    });
    for mut failover in [by_socket, by_dial] {
        let _rx = bounded(failover.start()).await.unwrap();
        let monitor = failover.link_monitor();
        assert!(!monitor.can_change());
        assert!(monitor.certificates().is_err());
        failover.stop().await.unwrap();
    }

    let mut direct = built(true).await.with_direct_tls(site.node(&[&site.first]));
    let _rx = bounded(direct.start()).await.unwrap();
    let monitor = direct.link_monitor();
    assert!(!monitor.can_change());
    let set = stored(site.set_of(&site.first));
    assert!(monitor.restore(&set).is_err());
    direct.stop().await.unwrap();
}
