//! A port's TLS configuration on the direct path, over real TLS on
//! loopback (#2852, design note §6.5 and §6.18): direct dials and accepts
//! run the stored set from the first connection; a connection made across
//! a swap, or for a role turned off, is closed before any NPDU crosses it;
//! the reconnect retires every connection made before; the accept setting
//! seals and re-opens the listener and the initiate setting stops and
//! restarts discovery; and a link with direct functions bound to the port
//! takes its changes.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bacnet_test_pki::{Ca, Leaf, Spec};
use bacnet_test_support::{bounded, wait_until};
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::sc_port::{ScPortCertificatePems, ScPortChanges, ScPortStatus};
use bytes::BytesMut;
use tokio::net::TcpListener;

use super::{BuiltWith, ScPortTls};
use crate::port::TransportPort;
use crate::sc::direct_membership::{Claim, DirectMembership, DirectRole};
use crate::sc::direct_socket::DirectDialer;
use crate::sc::{ScConnection, ScReconnectConfig, WebSocketPort};
use crate::sc_frame::{ScFunction, decode_sc_message, encode_sc_message};
use crate::sc_hub::{ScHub, ScHubTlsConfig};
use crate::sc_tls::{DirectAcceptConfig, DirectListener, ScNodeTlsConfig, TlsWebSocket};

const LISTENER_VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
const LISTENER_UUID: [u8; 16] = [0x42; 16];
const PEER_VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x02];
const PEER_UUID: [u8; 16] = [0x43; 16];
const NPDU: &[u8] = &[1, 0, 0x30];
/// Both roles, as a link built with a listener and a direct dialer has.
const BOTH: BuiltWith = BuiltWith {
    initiate: true,
    accept: true,
    device_uuid: [0; 16],
};

/// Two CAs, and the node's and a peer's leaves from the first, each named
/// for the loopback address a direct URI dials.
struct Site {
    first: Ca,
    second: Ca,
    node: Leaf,
}

impl Site {
    fn new() -> Self {
        let first = Ca::new();
        let node = first.leaf(Spec::names(["127.0.0.1"]));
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

    /// A peer on a leaf `ca` issued, trusting both CAs.
    fn peer(&self, ca: &Ca) -> ScNodeTlsConfig {
        let leaf = ca.leaf(Spec::names(["127.0.0.1"]));
        let cas = vec![self.first.der(), self.second.der()];
        ScNodeTlsConfig::from_der(cas, vec![leaf.der()], leaf.key().der()).unwrap()
    }

    /// The node's key certified by `ca`, which is the only issuer.
    fn set_of(&self, ca: &Ca) -> ScPortCertificatePems {
        let operational = ca.certify(self.node.key(), Spec::names(["127.0.0.1"]));
        ScPortCertificatePems::new(
            operational.pem().into_bytes(),
            [ca.pem().into_bytes(), Vec::new()],
        )
    }

    /// A hub whose certificate the first CA issued.
    async fn hub(&self) -> ScHub {
        let leaf = self.first.leaf(Spec::names(["127.0.0.1"]));
        let cas = vec![self.first.der(), self.second.der()];
        let tls = ScHubTlsConfig::from_der(cas, leaf.chain(), leaf.key().der()).unwrap();
        bounded(ScHub::start("127.0.0.1:0", tls, [0x10; 6], [0x10; 16]))
            .await
            .unwrap()
    }
}

fn direct_url(addr: SocketAddr) -> String {
    format!("wss://127.0.0.1:{}/.bacnet/sc", addr.port())
}

fn loopback() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

/// `certificates` with both settings off, as storage gives them.
fn stored(certificates: ScPortCertificatePems) -> ScPortChanges {
    let mut changes = ScPortChanges::default();
    changes.direct_initiate = Some(false);
    changes.direct_accept = Some(false);
    changes.certificates = Some(certificates);
    changes
}

fn written(certificates: ScPortCertificatePems) -> ScPortChanges {
    let mut changes = ScPortChanges::default();
    changes.certificates = Some(certificates);
    changes
}

fn accept_set_to(on: bool) -> ScPortChanges {
    let mut changes = ScPortChanges::default();
    changes.direct_accept = Some(on);
    changes
}

/// A listener accepting through `port`.
async fn listener(
    port: &ScPortTls,
) -> (
    DirectListener,
    tokio::sync::mpsc::Receiver<crate::port::ReceivedNpdu>,
) {
    let config = DirectAcceptConfig::for_port(loopback(), LISTENER_VMAC, LISTENER_UUID, port);
    bounded(DirectListener::start(config)).await.unwrap()
}

/// Dial `addr` as `tls`, up to the WebSocket upgrade.
async fn reach(addr: SocketAddr, tls: ScNodeTlsConfig) -> Result<TlsWebSocket, String> {
    match tokio::time::timeout(
        Duration::from_secs(5),
        TlsWebSocket::connect_direct(&direct_url(addr), tls),
    )
    .await
    {
        Ok(Ok(ws)) => Ok(ws),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("timed out".into()),
    }
}

/// Send the Connect-Request and return the listener's answer.
async fn connect(ws: &TlsWebSocket) -> ScFunction {
    let mut conn = ScConnection::new(PEER_VMAC, PEER_UUID);
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &conn.build_connect_request());
    ws.send(buf.freeze()).await.unwrap();
    next_function(ws).await
}

/// The function of the next frame `ws` receives, or `Close` read as a
/// Disconnect-Request when the listener closes without one.
async fn next_function(ws: &TlsWebSocket) -> ScFunction {
    let data = bounded(ws.recv()).await;
    match data {
        Ok(data) => decode_sc_message(&data).unwrap().function,
        Err(_) => ScFunction::DisconnectRequest,
    }
}

/// Send one direct NPDU on `ws`.
async fn send_npdu(ws: &TlsWebSocket) {
    let mut conn = ScConnection::new(PEER_VMAC, PEER_UUID);
    let npdu = conn.build_direct_encapsulated_npdu(NPDU, &[]).unwrap();
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &npdu);
    let _ = ws.send(buf.freeze()).await;
}

/// A TLS server on `ca`'s leaf counting the handshakes that complete.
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

/// The gate on the accept side: a stored set that drops the first CA is
/// in force before the listener's first accept, so a peer the first CA
/// issued never completes a handshake, while one the second issued does.
/// Under the built trust the same first-CA peer is taken. Once an accept
/// has begun, no set can be restored.
#[tokio::test]
async fn a_stored_set_holds_the_listener_from_its_first_accept() {
    let site = Site::new();
    let built = ScPortTls::new(site.node(&[&site.first, &site.second]));
    let (mut control, _rx) = listener(&built).await;
    let ws = reach(control.local_addr(), site.peer(&site.first)).await;
    let ws = ws.expect("the built trust takes the first CA's peer");
    assert_eq!(connect(&ws).await, ScFunction::ConnectAccept);
    control.stop().await;

    let gated = ScPortTls::new(site.node(&[&site.first, &site.second]));
    let mut set = stored(site.set_of(&site.second));
    set.direct_accept = Some(true);
    gated.restore_stored(&set).unwrap();
    let (mut listener, _rx) = listener(&gated).await;
    let refused = reach(listener.local_addr(), site.peer(&site.first)).await;
    assert!(refused.is_err(), "the stored trust drops the first CA");
    let ws = reach(listener.local_addr(), site.peer(&site.second)).await;
    let ws = ws.expect("the stored trust takes the second CA's peer");
    assert_eq!(connect(&ws).await, ScFunction::ConnectAccept);
    assert!(
        gated.restore_stored(&set).is_err(),
        "restored after an accept"
    );
    listener.stop().await;
}

/// The gate on the dial side: a stored set that drops the first CA keeps
/// a direct dial to a peer it issued from completing its handshake; under
/// the built trust the same dial's handshake completes. A setting stored
/// off dials nothing at all.
#[tokio::test]
async fn a_stored_set_holds_the_direct_dial_from_its_first_dial() {
    let site = Site::new();
    let (addr, completed) = counting_server(&site.first).await;
    let url = direct_url(addr);

    let built = ScPortTls::new(site.node(&[&site.first, &site.second]));
    let dialer = DirectDialer::<TlsWebSocket>::Port(built);
    let _ = bounded(dialer.dial(url.clone())).await;
    wait_until("the built trust's handshake", async || {
        completed.load(Ordering::SeqCst) == 1
    })
    .await;

    let gated = ScPortTls::new(site.node(&[&site.first, &site.second]));
    let mut set = stored(site.set_of(&site.second));
    set.direct_initiate = Some(true);
    gated.restore_stored(&set).unwrap();
    let dialer = DirectDialer::<TlsWebSocket>::Port(gated.clone());
    for _ in 0..3 {
        assert!(bounded(dialer.dial(url.clone())).await.is_err());
    }
    let off = ScPortTls::new(site.node(&[&site.first, &site.second]));
    off.restore_stored(&stored(site.set_of(&site.first)))
        .unwrap();
    let dialer = DirectDialer::<TlsWebSocket>::Port(off.clone());
    assert!(bounded(dialer.dial(url)).await.is_err());
    assert!(off.restore_stored(&set).is_ok(), "nothing was dialled");
    assert_eq!(completed.load(Ordering::SeqCst), 1);
}

/// Each direct dial takes the configuration in effect when it begins:
/// a second dial resumes the first's session, one after a swap makes a
/// full handshake under the new configuration. Each socket carries the
/// generation it was made under, which the registry admits only while it
/// is in effect.
#[tokio::test]
async fn a_direct_dial_takes_the_configuration_in_effect() {
    use crate::sc::ScHandshakeKind::{Full, Resumed};
    let site = Site::new();
    let peer = DirectAcceptConfig::new(loopback(), PEER_VMAC, PEER_UUID, site.peer(&site.first));
    let (mut listener, _rx) = bounded(DirectListener::start(peer)).await.unwrap();
    let url = direct_url(listener.local_addr());
    let port = ScPortTls::new(site.node(&[&site.first]));
    let dialer = DirectDialer::<TlsWebSocket>::Port(port.clone());
    let kind = |socket: &crate::sc::direct_socket::DirectSocket<TlsWebSocket>| match socket {
        crate::sc::direct_socket::DirectSocket::Verified(ws) => ws.peer_info().handshake_kind(),
        crate::sc::direct_socket::DirectSocket::Custom(_) => unreachable!(),
    };
    let first = bounded(dialer.dial(url.clone())).await.unwrap();
    assert_eq!(kind(&first), Full);
    let second = bounded(dialer.dial(url.clone())).await.unwrap();
    assert_eq!(kind(&second), Resumed);
    let before = second
        .port_trust()
        .expect("a port dial carries its generation");
    assert!(before.admits(DirectRole::Outbound));

    let swap = port.prepare(&written(site.set_of(&site.first)), BOTH);
    swap.unwrap().swap().unwrap().run();
    assert!(!before.admits(DirectRole::Outbound));
    let after = bounded(dialer.dial(url)).await.unwrap();
    assert_eq!(kind(&after), Full, "a dial resumed across the swap");
    assert!(after.port_trust().unwrap().admits(DirectRole::Outbound));
    listener.stop().await;
}

/// A direct session accepted before a swap carries NPDUs until the
/// activation's reconnect retires it. An accept that began before the
/// swap and sends its Connect-Request after it is closed at admission,
/// and nothing it sends is delivered. One that begins after takes the new
/// configuration, with a full handshake.
#[tokio::test]
async fn a_swap_closes_direct_sessions_at_admission_and_by_the_reconnect() {
    use crate::sc::ScHandshakeKind::{Full, Resumed};
    let site = Site::new();
    let port = ScPortTls::new(site.node(&[&site.first]));
    let (mut listener, mut rx) = listener(&port).await;
    let addr = listener.local_addr();
    // One peer configuration throughout, so each dial offers to resume.
    let peer = site.peer(&site.first);

    let before = reach(addr, peer.clone()).await.unwrap();
    assert_eq!(connect(&before).await, ScFunction::ConnectAccept);
    send_npdu(&before).await;
    assert_eq!(bounded(rx.recv()).await.unwrap().npdu.as_ref(), NPDU);
    let across = reach(addr, peer.clone()).await.unwrap();
    assert_eq!(across.peer_info().handshake_kind(), Resumed);

    let swap = port.prepare(&written(site.set_of(&site.first)), BOTH);
    let reconnect = swap.unwrap().swap().unwrap();
    let answer = connect(&across).await;
    assert_eq!(answer, ScFunction::ConnectAccept);
    assert_eq!(next_function(&across).await, ScFunction::DisconnectRequest);
    send_npdu(&across).await;
    assert_eq!(listener.membership.counts().0, 1, "only the one before");

    reconnect.run();
    assert_eq!(next_function(&before).await, ScFunction::DisconnectRequest);
    wait_until("the retired session's end", async || {
        listener.membership.counts().0 == 0
    })
    .await;
    let after = reach(addr, peer).await.unwrap();
    assert_eq!(
        after.peer_info().handshake_kind(),
        Full,
        "resumed across the swap"
    );
    assert_eq!(connect(&after).await, ScFunction::ConnectAccept);
    send_npdu(&after).await;
    assert_eq!(bounded(rx.recv()).await.unwrap().npdu.as_ref(), NPDU);
    assert!(
        rx.try_recv().is_err(),
        "the session across the swap sent one"
    );
    listener.stop().await;
}

/// The accept setting seals the listener and re-opens it: turned off, the
/// reconnect retires the accepted session and no new peer completes a
/// handshake; turned on, peers are taken again. Turning it on for a link
/// built without a listener is refused.
#[tokio::test]
async fn the_accept_setting_seals_and_reopens_the_listener() {
    let site = Site::new();
    let port = ScPortTls::new(site.node(&[&site.first]));
    let (mut listener, _rx) = listener(&port).await;
    let addr = listener.local_addr();
    let peer = reach(addr, site.peer(&site.first)).await.unwrap();
    assert_eq!(connect(&peer).await, ScFunction::ConnectAccept);

    let off = port.prepare(&accept_set_to(false), BOTH).unwrap();
    off.swap().unwrap().run();
    assert!(!port.accepts());
    assert_eq!(next_function(&peer).await, ScFunction::DisconnectRequest);
    assert!(reach(addr, site.peer(&site.first)).await.is_err());

    let on = port.prepare(&accept_set_to(true), BOTH).unwrap();
    on.swap().unwrap().run();
    let again = reach(addr, site.peer(&site.first)).await.unwrap();
    assert_eq!(connect(&again).await, ScFunction::ConnectAccept);

    let unbuilt = BuiltWith {
        initiate: true,
        ..Default::default()
    };
    let Err(refusal) = port.prepare(&accept_set_to(true), unbuilt) else {
        panic!("no listener was built");
    };
    assert_eq!(
        refusal.property,
        Some(PropertyIdentifier::SC_DIRECT_CONNECT_ACCEPT_ENABLE)
    );
    listener.stop().await;
}

/// The registry's admission of a dialled connection, under its lock: a
/// dial made before a swap, or before its role was turned off, is retired
/// at its commit and replaces nothing; one made under the configuration
/// in effect is admitted, and the next activation's reconnect retires it.
#[test]
fn a_dial_is_admitted_only_under_the_configuration_in_effect() {
    let site = Site::new();
    let port = ScPortTls::new(site.node(&[&site.first]));
    let membership = Arc::new(DirectMembership::default());
    port.bind_direct(&membership);
    let commit = |peer: u8, trust| {
        let claim = Claim::unverified([peer; 16], [0x02, 0, 0, 0, 0, peer]);
        let role = DirectRole::Outbound;
        let reservation = membership.reserve(claim, LISTENER_UUID, LISTENER_VMAC, role, 4);
        reservation.unwrap().under(trust).commit()
    };

    let (_, admitted) = port.for_direct(DirectRole::Outbound).unwrap();
    let (_, overtaken) = port.for_direct(DirectRole::Outbound).unwrap();
    let held = commit(0x43, Some(admitted));
    assert!(held.is_current());
    let swap = port.prepare(&written(site.set_of(&site.first)), BOTH);
    let reconnect = swap.unwrap().swap().unwrap();
    let late = commit(0x43, Some(overtaken));
    assert!(!late.is_current(), "a dial across the swap was admitted");
    assert!(held.is_current(), "a stale commit replaced the member");
    // Admitted under the new configuration before the reconnect runs.
    let (_, fresh) = port.for_direct(DirectRole::Outbound).unwrap();
    let since = commit(0x44, Some(fresh));
    assert!(since.is_current());
    reconnect.run();
    assert!(!held.is_current(), "the reconnect left a member");
    assert!(
        since.is_current(),
        "the reconnect retired one the new trust admits"
    );

    let (_, before_off) = port.for_direct(DirectRole::Outbound).unwrap();
    let mut off = ScPortChanges::default();
    off.direct_initiate = Some(false);
    port.prepare(&off, BOTH).unwrap().swap().unwrap().run();
    assert!(port.for_direct(DirectRole::Outbound).is_none());
    assert!(
        !commit(0x45, Some(before_off)).is_current(),
        "a role turned off"
    );
    assert!(!since.is_current(), "the role turned off kept its member");
}

/// A link whose hub dials, direct dials and listener all go through the
/// port's configuration takes its changes, the settings of the functions
/// it was built with included; the initiate setting stops and restarts
/// discovery. A listener of another configuration unbinds it.
#[tokio::test]
async fn a_link_with_direct_functions_bound_to_the_port_takes_changes() {
    let site = Site::new();
    let hub = site.hub().await;
    let hub_url = format!("wss://127.0.0.1:{}", hub.local_addr().unwrap().port());
    let reconnect = ScReconnectConfig {
        initial_delay_ms: 10,
        max_delay_ms: 50,
        max_retries: Some(50),
    };
    let port = ScPortTls::new(site.node(&[&site.first]));
    let accept = DirectAcceptConfig::for_port(loopback(), LISTENER_VMAC, LISTENER_UUID, &port);
    let transport = bounded(port.connect(&hub_url, LISTENER_VMAC))
        .await
        .unwrap();
    let transport = transport
        .with_device_uuid(LISTENER_UUID)
        .with_reconnect(reconnect.clone())
        .with_direct_port_tls(&port);
    let (mut transport, _listener) = transport.with_direct_listener(accept).await.unwrap();
    let _rx = bounded(transport.start()).await.unwrap();
    let monitor = transport.link_monitor();
    assert!(monitor.can_change());
    let mut both_on = written(site.set_of(&site.first));
    both_on.direct_initiate = Some(true);
    both_on.direct_accept = Some(true);
    assert!(monitor.prepare(&both_on).is_ok());

    assert_eq!(transport.direct_initiates_for_test(), Some(true));
    let mut off = ScPortChanges::default();
    off.direct_initiate = Some(false);
    monitor.prepare(&off).unwrap().swap().unwrap().run();
    let discovery = transport.direct_initiates_for_test();
    assert_eq!(discovery, Some(false), "discovery runs with initiate off");
    let mut on = ScPortChanges::default();
    on.direct_initiate = Some(true);
    monitor.prepare(&on).unwrap().swap().unwrap().run();
    assert_eq!(transport.direct_initiates_for_test(), Some(true));
    transport.stop().await.unwrap();

    let other = ScPortTls::new(site.node(&[&site.first]));
    let foreign = DirectAcceptConfig::for_port(loopback(), LISTENER_VMAC, LISTENER_UUID, &other);
    let transport = bounded(port.connect(&hub_url, LISTENER_VMAC))
        .await
        .unwrap();
    let transport = transport
        .with_device_uuid(LISTENER_UUID)
        .with_reconnect(reconnect);
    let (mut transport, _listener) = transport.with_direct_listener(foreign).await.unwrap();
    let _rx = bounded(transport.start()).await.unwrap();
    assert!(!transport.link_monitor().can_change());
    transport.stop().await.unwrap();
}

/// A preparation is refused once any other swap was made since, a change
/// of a direct-connect setting alone included: a certificate change
/// prepared while accept was off was not checked for serving, so it may
/// not run once accept is on.
#[test]
fn a_swap_of_the_settings_alone_overtakes_an_older_preparation() {
    let site = Site::new();
    let port = ScPortTls::new(site.node(&[&site.first]));
    port.prepare(&accept_set_to(false), BOTH)
        .unwrap()
        .swap()
        .unwrap()
        .run();
    let unchecked = port
        .prepare(&written(site.set_of(&site.first)), BOTH)
        .unwrap();
    port.prepare(&accept_set_to(true), BOTH)
        .unwrap()
        .swap()
        .unwrap()
        .run();
    let Err(refusal) = unchecked.swap() else {
        panic!("a certificate swap prepared before accept was turned on ran");
    };
    let said = format!("{refusal:?}");
    assert!(said.contains("changed since the preparation"), "{said}");
    assert!(port.accepts());
}
