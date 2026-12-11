//! An endpoint session's BACnet/SC link through hub loss, failover, primary
//! restore, redial and stop, against real in-process hubs, beside a client on
//! the same hubs (#1946). Every test name starts with `sc_`, so
//! `cargo nextest run -p bacnet-endpoint --features sc-tls -E 'test(/sc/)'`
//! runs them; the binary is `sc_link`.
#![cfg(feature = "sc-tls")]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bacnet_client::client::BACnetClient;
use bacnet_endpoint::identity::{DeviceIdentity, NetworkPortEntry};
use bacnet_endpoint::{Node, NodeBuilder, RequestSettings, read_only_server};
use bacnet_test_pki::{Ca, Leaf, Spec};
use bacnet_transport::link::{ScHubLink, ScSocketLink};
use bacnet_transport::sc::{
    ScActiveHub, ScConnectError, ScConnectionState, ScDisconnectCause, ScEvent, ScHubDialer,
    ScLinkMonitor, ScLinkStatus, ScReconnectConfig, ScTransport, ScWebSocketErrorKind,
};
use bacnet_transport::sc_hub::{ScHub, ScHubTlsConfig};
use bacnet_transport::sc_tls::{ScNodeTlsConfig, TlsWebSocket};
use bacnet_types::enums::{
    NetworkType, ObjectType, PropertyIdentifier, Segmentation, ServiceSupported,
};
use bacnet_types::primitives::ObjectIdentifier;
use rustls::pki_types::CertificateDer;
use tokio::sync::broadcast;

const PRIMARY_VMAC: [u8; 6] = [0x10; 6];
const FAILOVER_VMAC: [u8; 6] = [0x20; 6];
/// Real TLS on a shared runner: waits are generous so load cannot fail them.
/// A passing run takes a few seconds.
const WAIT: Duration = Duration::from_secs(30);

/// The connect limit of the tests that watch a dial stall. The same limit
/// covers their real dials of a live hub (TCP, TLS and the WebSocket
/// upgrade), so it leaves room for a loaded CI host: at 300 ms a Windows
/// runner once timed out in the upgrade of the first, real connection.
const CONNECT_LIMIT_MS: u64 = 1_500;

type Session = Node<ScTransport<TlsWebSocket>>;
type Link = (ScConnectionState, Option<ScActiveHub>, Option<[u8; 6]>);

struct Pki {
    ca: CertificateDer<'static>,
    node: ScNodeTlsConfig,
    hubs: Vec<Leaf>,
}

impl Pki {
    fn new() -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let ca = Ca::new();
        let leaf = |name: &str| ca.leaf(Spec::names(["localhost"]).common_name(name));
        let node = leaf("endpoint node");
        let node =
            ScNodeTlsConfig::from_der(vec![ca.der()], node.chain(), node.key().der()).unwrap();
        let hubs = vec![leaf("primary hub"), leaf("failover hub")];
        Self {
            ca: ca.der(),
            node,
            hubs,
        }
    }

    async fn hub(&self, index: usize, addr: &str, vmac: [u8; 6]) -> std::io::Result<ScHub> {
        let hub = &self.hubs[index];
        let config =
            ScHubTlsConfig::from_der(vec![self.ca.clone()], hub.chain(), hub.key().der()).unwrap();
        ScHub::start(addr, config, vmac, [index as u8 + 1; 16])
            .await
            .map_err(|e| std::io::Error::other(e.to_string()))
    }

    /// Start hub `index` on `addr` again, retrying while the port lingers.
    async fn rebind(&self, index: usize, addr: &str, vmac: [u8; 6]) -> ScHub {
        for _ in 0..100 {
            if let Ok(hub) = self.hub(index, addr, vmac).await {
                return hub;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("could not bind hub {index} on {addr}");
    }
}

fn url(hub: &ScHub) -> String {
    format!("wss://localhost:{}", hub.local_addr().unwrap().port())
}

fn identity(vmac: [u8; 6]) -> DeviceIdentity {
    DeviceIdentity::new(instance(vmac), 42)
        .unwrap()
        .with_max_apdu(1476)
        .unwrap()
        .with_segmentation(Segmentation::NO_SEGMENTATION)
        .with_services(&[ServiceSupported::READ_PROPERTY])
        .with_device_uuid(uuid(vmac))
        .with_sc_port(2, 77, vmac)
        .unwrap()
}

fn instance(vmac: [u8; 6]) -> u32 {
    4000 + u32::from(vmac[5])
}

fn uuid(vmac: [u8; 6]) -> [u8; 16] {
    [vmac[5]; 16]
}

fn reconnect(max_retries: u32) -> ScReconnectConfig {
    ScReconnectConfig {
        initial_delay_ms: 200,
        max_delay_ms: 200,
        max_retries: Some(max_retries),
    }
}

/// An unstarted node for `vmac` with the read-only server, through `hubs`.
async fn endpoint(
    hubs: ScHubDialer,
    vmac: [u8; 6],
    reconnect: Option<ScReconnectConfig>,
) -> Session {
    let mut link = ScHubLink::new(hubs, vmac, uuid(vmac));
    if let Some(config) = reconnect {
        link = link.reconnect(config);
    }
    Node::builder(link)
        .device(identity(vmac))
        .server(read_only_server())
        .build()
        .await
        .unwrap()
}

/// The link handles' monitor of `session`'s SC link.
fn monitor(session: &Session) -> ScLinkMonitor {
    session.link().sc.clone().expect("an SC link")
}

async fn recv(events: &mut broadcast::Receiver<ScEvent>) -> ScEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("no event in time")
        .expect("event stream ended or lagged")
}

/// Skip events until `wanted` matches, keeping each in `seen`.
async fn until_event(
    events: &mut broadcast::Receiver<ScEvent>,
    seen: &mut Vec<ScEvent>,
    wanted: impl Fn(&ScEvent) -> bool,
) {
    tokio::time::timeout(WAIT, async {
        loop {
            let event = events.recv().await.expect("event stream ended or lagged");
            seen.push(event.clone());
            if wanted(&event) {
                return;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("event not seen in time; saw {seen:?}"));
}

fn is_connected(event: &ScEvent, hub: ScActiveHub, vmac: [u8; 6]) -> bool {
    matches!(event, ScEvent::Connected { hub: h, hub_vmac, .. } if *h == hub && *hub_vmac == vmac)
}

fn link(status: ScLinkStatus) -> Link {
    (status.state, status.active_hub, status.hub_vmac)
}

/// The client reads the endpoint's Device: the server role answers.
async fn read_device(client: &BACnetClient<ScTransport<TlsWebSocket>>, vmac: [u8; 6]) {
    let device = ObjectIdentifier::new(ObjectType::DEVICE, instance(vmac)).unwrap();
    let ack = tokio::time::timeout(
        WAIT,
        client.read_property(&vmac, device, PropertyIdentifier::OBJECT_NAME, None),
    )
    .await
    .expect("read hung")
    .expect("the endpoint answers");
    assert_eq!(ack.object_identifier, device);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sc_failover_and_primary_restore_read_as_the_clients_do() {
    let pki = Pki::new();
    let mut primary = pki.hub(0, "127.0.0.1:0", PRIMARY_VMAC).await.unwrap();
    let primary_addr = primary.local_addr().unwrap();
    let mut failover = pki.hub(1, "127.0.0.1:0", FAILOVER_VMAC).await.unwrap();
    let hubs = ScHubDialer::new(&url(&primary), pki.node.clone()).failover_url(&url(&failover));

    let endpoint_vmac = [0x02, 0, 0, 0, 0, 0x31];
    let mut session = endpoint(hubs, endpoint_vmac, Some(reconnect(1))).await;
    let monitor = monitor(&session);
    assert_eq!(
        link(monitor.connection_status()),
        (ScConnectionState::Disconnected, None, None)
    );
    // Subscribed before start, so it holds the first connect.
    let mut events = monitor.connection_events();
    session.start().await.unwrap();
    let (client, mut client_events) = BACnetClient::sc_builder()
        .hub_url(&url(&primary))
        .failover_hub_url(&url(&failover))
        .reconnect(reconnect(1))
        .tls_config(pki.node.clone())
        .vmac([0x02, 0, 0, 0, 0, 0x32])
        .device_uuid([0x32; 16])
        .build_with_events()
        .await
        .unwrap();
    let on_primary = (
        ScConnectionState::Connected,
        Some(ScActiveHub::Primary),
        Some(PRIMARY_VMAC),
    );
    let mut seen = vec![recv(&mut events).await];
    assert!(
        is_connected(&seen[0], ScActiveHub::Primary, PRIMARY_VMAC),
        "{seen:?}"
    );
    let first = recv(&mut client_events).await;
    assert!(
        is_connected(&first, ScActiveHub::Primary, PRIMARY_VMAC),
        "{first:?}"
    );
    let mut client_seen = vec![first];
    assert_eq!(link(monitor.connection_status()), on_primary);
    assert_eq!(link(client.transport().connection_status()), on_primary);
    read_device(&client, endpoint_vmac).await;
    // The session published its SC port (#2852): MAC_Address is the VMAC
    // the link connected with, an octet string of six.
    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap();
    let mac = tokio::time::timeout(
        WAIT,
        client.read_property(&endpoint_vmac, port, PropertyIdentifier::MAC_ADDRESS, None),
    )
    .await
    .expect("read hung")
    .expect("the endpoint answers");
    assert_eq!(
        mac.property_value,
        [&[0x65, 6][..], &endpoint_vmac].concat()
    );

    primary.stop().await;
    for (events, seen) in [
        (&mut events, &mut seen),
        (&mut client_events, &mut client_seen),
    ] {
        until_event(events, seen, |e| matches!(e, ScEvent::FailoverEngaged)).await;
        // Nothing comes between failover engaged and connecting to it.
        let next = recv(events).await;
        assert!(
            is_connected(&next, ScActiveHub::Failover, FAILOVER_VMAC),
            "{next:?} after {seen:?}"
        );
        seen.push(next);
    }
    let on_failover = (
        ScConnectionState::Connected,
        Some(ScActiveHub::Failover),
        Some(FAILOVER_VMAC),
    );
    assert_eq!(link(monitor.connection_status()), on_failover);
    assert_eq!(link(client.transport().connection_status()), on_failover);
    // The server role carries on through the failover hub.
    read_device(&client, endpoint_vmac).await;

    let mut primary = pki.rebind(0, &primary_addr.to_string(), PRIMARY_VMAC).await;
    for (events, seen) in [
        (&mut events, &mut seen),
        (&mut client_events, &mut client_seen),
    ] {
        until_event(events, seen, |e| matches!(e, ScEvent::PrimaryRestored)).await;
        let next = recv(events).await;
        assert!(
            is_connected(&next, ScActiveHub::Primary, PRIMARY_VMAC),
            "{next:?} after {seen:?}"
        );
        seen.push(next);
    }
    assert_eq!(link(monitor.connection_status()), on_primary);
    assert_eq!(link(client.transport().connection_status()), on_primary);
    read_device(&client, endpoint_vmac).await;

    // The same milestones, in the same order, for both.
    for seen in [&seen, &client_seen] {
        let position = |wanted: &dyn Fn(&ScEvent) -> bool| {
            seen.iter()
                .position(wanted)
                .unwrap_or_else(|| panic!("missing event in {seen:?}"))
        };
        let lost = position(&|e| {
            matches!(
                e,
                ScEvent::Disconnected {
                    hub: ScActiveHub::Primary,
                    ..
                }
            )
        });
        let engaged = position(&|e| matches!(e, ScEvent::FailoverEngaged));
        let on_failover = position(&|e| is_connected(e, ScActiveHub::Failover, FAILOVER_VMAC));
        let restored = position(&|e| matches!(e, ScEvent::PrimaryRestored));
        assert!(0 < lost && lost < engaged && engaged < on_failover && on_failover < restored);
        assert_eq!(restored + 2, seen.len());
    }

    session.stop().await.unwrap();
    client.stop().await.unwrap();
    primary.stop().await;
    failover.stop().await;
}

/// A primary that accepts TCP and never answers TLS is given up on within the
/// connect timeout, and the session starts on the failover hub.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sc_a_stalled_primary_times_out_and_starts_on_the_failover_hub() {
    let pki = Pki::new();
    let stalled = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stalled_port = stalled.local_addr().unwrap().port();
    let holder = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = stalled.accept().await {
            held.push(socket); // keep it open, say nothing
        }
    });
    let mut failover = pki.hub(1, "127.0.0.1:0", FAILOVER_VMAC).await.unwrap();
    let hubs = ScHubDialer::new(&format!("wss://localhost:{stalled_port}"), pki.node.clone())
        .failover_url(&url(&failover))
        .connect_timeout_ms(CONNECT_LIMIT_MS);
    let started = Instant::now();
    let vmac = [0x02, 0, 0, 0, 0, 0x34];
    let mut session = tokio::time::timeout(WAIT, endpoint(hubs, vmac, Some(reconnect(1))))
        .await
        .expect("a hub link's build must not hang on a stalled primary");
    // Well under the OS connect timeout; the bound is the connect limit plus load.
    assert!(started.elapsed() < Duration::from_secs(20));
    let monitor = monitor(&session);
    let mut events = monitor.connection_events();
    session.start().await.unwrap();
    let first = recv(&mut events).await;
    assert!(
        is_connected(&first, ScActiveHub::Failover, FAILOVER_VMAC),
        "{first:?}"
    );
    assert_eq!(
        link(monitor.connection_status()),
        (
            ScConnectionState::Connected,
            Some(ScActiveHub::Failover),
            Some(FAILOVER_VMAC)
        )
    );
    session.stop().await.unwrap();
    failover.stop().await;
    holder.abort();
}

/// After the hub drops, each redial is bounded by the connect timeout, and
/// the session reconnects once the hub is back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sc_a_dropped_hub_is_redialled_within_the_connect_timeout() {
    let pki = Pki::new();
    let mut hub = pki.hub(0, "127.0.0.1:0", PRIMARY_VMAC).await.unwrap();
    let addr = hub.local_addr().unwrap();
    let hubs = ScHubDialer::new(&url(&hub), pki.node.clone()).connect_timeout_ms(CONNECT_LIMIT_MS);
    let mut session = endpoint(hubs, [0x02, 0, 0, 0, 0, 0x33], Some(reconnect(50))).await;
    let monitor = monitor(&session);
    let mut events = monitor.connection_events();
    session.start().await.unwrap();
    let mut seen = Vec::new();
    until_event(&mut events, &mut seen, |e| {
        is_connected(e, ScActiveHub::Primary, PRIMARY_VMAC)
    })
    .await;

    hub.stop().await;
    // A listener on the hub's address that accepts and never answers: a
    // redial that reaches it stalls in TLS until the connect timeout.
    let mut stall = None;
    for _ in 0..100 {
        if let Ok(listener) = tokio::net::TcpListener::bind(addr).await {
            stall = Some(listener);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let stall = stall.expect("rebind the hub address");
    let holder = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = stall.accept().await {
            held.push(socket);
        }
    });
    let stalled_for = tokio::time::timeout(WAIT, async {
        let mut attempt_at = None;
        loop {
            let event = events.recv().await.expect("event stream ended or lagged");
            seen.push(event.clone());
            match event {
                ScEvent::ReconnectAttempt { .. } => attempt_at = Some(Instant::now()),
                ScEvent::ConnectFailed {
                    cause: ScDisconnectCause::DialTimeout { .. },
                    ..
                } => return attempt_at.expect("an attempt first").elapsed(),
                ScEvent::ReconnectGaveUp { .. } => panic!("gave up: {seen:?}"),
                _ => {}
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no dial timeout in time; saw {seen:?}"));
    // The configured limit, not the 10 s default.
    assert!(
        (Duration::from_millis(CONNECT_LIMIT_MS - 50)..Duration::from_secs(6))
            .contains(&stalled_for),
        "{stalled_for:?}"
    );

    holder.abort();
    let _ = holder.await;
    let mut hub = pki.rebind(0, &addr.to_string(), PRIMARY_VMAC).await;
    until_event(&mut events, &mut seen, |e| {
        is_connected(e, ScActiveHub::Primary, PRIMARY_VMAC)
    })
    .await;
    assert_eq!(
        link(monitor.connection_status()),
        (
            ScConnectionState::Connected,
            Some(ScActiveHub::Primary),
            Some(PRIMARY_VMAC)
        )
    );
    session.stop().await.unwrap();
    hub.stop().await;
}

/// Without reconnect, both the caller-dialled build and the dialer build
/// stay disconnected after the hub drops, as before #1946.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sc_without_reconnect_a_lost_hub_stays_lost() {
    let pki = Pki::new();
    let mut hub = pki.hub(0, "127.0.0.1:0", PRIMARY_VMAC).await.unwrap();
    let dialled_vmac = [0x02, 0, 0, 0, 0, 0x36];
    let ws = TlsWebSocket::connect(&url(&hub), pki.node.clone())
        .await
        .unwrap();
    let dialled = Node::builder(ScSocketLink::new(ws, dialled_vmac, uuid(dialled_vmac)))
        .device(identity(dialled_vmac))
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    let hubs = ScHubDialer::new(&url(&hub), pki.node.clone());
    let connected = endpoint(hubs, [0x02, 0, 0, 0, 0, 0x37], None).await;
    let mut sessions = Vec::new();
    for mut session in [dialled, connected] {
        let monitor = monitor(&session);
        let mut events = monitor.connection_events();
        session.start().await.unwrap();
        let first = recv(&mut events).await;
        assert!(
            is_connected(&first, ScActiveHub::Primary, PRIMARY_VMAC),
            "{first:?}"
        );
        sessions.push((session, monitor, events));
    }

    hub.stop().await;
    for (_, monitor, events) in &mut sessions {
        let lost = recv(events).await;
        assert!(
            matches!(
                lost,
                ScEvent::Disconnected {
                    hub: ScActiveHub::Primary,
                    ..
                }
            ),
            "{lost:?}"
        );
        // No reconnect attempt follows.
        if let Ok(Ok(event)) = tokio::time::timeout(Duration::from_secs(1), events.recv()).await {
            panic!("unexpected {event:?}");
        }
        let status = monitor.connection_status();
        assert_eq!(status.state, ScConnectionState::Disconnected);
        assert_eq!(status.hub_vmac, None);
    }
    for (mut session, _, _) in sessions {
        let _ = session.stop().await;
    }
}

#[tokio::test]
async fn sc_hub_settings_are_checked_before_any_dial() {
    let pki = Pki::new();
    let vmac = [0x02, 0, 0, 0, 0, 0x35];
    // Port 1 refuses: a dial would fail with a different error.
    let hubs = || ScHubDialer::new("wss://localhost:1", pki.node.clone());
    let link = |hubs: ScHubDialer| ScHubLink::new(hubs, vmac, uuid(vmac));
    let refused = async |node: NodeBuilder<ScHubLink>, what: &str| {
        node.build().await.err().unwrap_or_else(|| panic!("{what}"))
    };
    let silent = |link: ScHubLink| Node::builder(link).silent_client();
    let serving = |link: ScHubLink, identity: DeviceIdentity| {
        Node::builder(link)
            .device(identity)
            .server(read_only_server())
    };
    let error = refused(
        silent(link(hubs().failover_url("wss://localhost:2"))),
        "a failover hub needs reconnect",
    )
    .await;
    assert!(error.to_string().contains("requires reconnect"), "{error}");
    let error = refused(
        silent(link(hubs().failover_url("https://localhost:2")).reconnect(reconnect(1))),
        "a non-wss failover URL is refused",
    )
    .await;
    assert!(matches!(
        ScConnectError::from_error(error.error()),
        Some(ScConnectError::WebSocket {
            kind: ScWebSocketErrorKind::UnsupportedScheme,
            ..
        })
    ));
    // Another node's UUID. (A whole other identity is refused too, first
    // for its BACnet/SC port, whose VMAC is another node's: below.)
    let other = identity(vmac).with_device_uuid(uuid([0x02, 0, 0, 0, 0, 0x36]));
    let error = refused(serving(link(hubs()), other), "another UUID is refused").await;
    assert!(
        error.to_string().contains("must equal the link's"),
        "{error}"
    );
    // A port declared VIRTUAL with a VMAC-sized MAC, and a second SC port
    // naming another node beside the link's own (#2852).
    let declared = |port: NetworkPortEntry| identity(vmac).with_network_port(port).unwrap();
    let old = NetworkPortEntry {
        network_type: NetworkType::VIRTUAL.to_raw(),
        sc: None,
        ..NetworkPortEntry::sc(3, 77, vmac)
    };
    let error = refused(
        serving(link(hubs()), declared(old)),
        "a six-octet VIRTUAL port is refused",
    )
    .await;
    assert!(
        error.to_string().contains("Network Port 3 is VIRTUAL"),
        "{error}"
    );
    let error = refused(
        serving(
            link(hubs()),
            declared(NetworkPortEntry::sc(3, 77, [0x09; 6])),
        ),
        "a second SC port with another VMAC is refused",
    )
    .await;
    assert!(
        error
            .to_string()
            .contains("Network Port 3 is a BACnet/SC port whose VMAC is not the link's"),
        "{error}"
    );
    // The node's own settings too, which a build checks before its link
    // opens (#2617 PR 5b; validate_only checked them without a dial).
    let interval =
        RequestSettings::new().with_min_request_interval(Duration::from_millis(3_600_001));
    let node_errors = [
        (silent(link(hubs())).queue_capacity(0), "queue capacity"),
        (
            silent(link(hubs())).requests(interval),
            "minimum request interval",
        ),
    ];
    for (node, wanted) in node_errors {
        let error = refused(node, "a bad node setting is refused").await;
        assert!(error.to_string().contains(wanted), "{error}");
    }
}

/// A dial no hub answers hands back the database the builder was given,
/// as given (#2766), and the same database serves every object from a
/// session the SC builder dials again, to a hub that answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sc_a_dial_that_fails_hands_the_database_back() {
    let pki = Pki::new();
    let vmac = [0x02, 0, 0, 0, 0, 0x37];
    let db = identity(vmac).build_database().unwrap();
    let objects: Vec<_> = db.object_list().collect();
    // Port 1 refuses the connection.
    let refused = Node::builder(ScHubLink::new(
        ScHubDialer::new("wss://localhost:1", pki.node.clone()),
        vmac,
        uuid(vmac),
    ))
    .device(identity(vmac))
    .database(db)
    .server(read_only_server())
    .build()
    .await
    .err()
    .expect("nothing listens on port 1");
    let (error, back) = refused.into_parts();
    let back = back.unwrap_or_else(|| panic!("no database came back with: {error}"));
    assert_eq!(back.object_list().collect::<Vec<_>>(), objects);

    let mut hub = pki.hub(0, "127.0.0.1:0", PRIMARY_VMAC).await.unwrap();
    let mut session = Node::builder(ScHubLink::new(
        ScHubDialer::new(&url(&hub), pki.node.clone()),
        vmac,
        uuid(vmac),
    ))
    .device(identity(vmac))
    .database(back)
    .server(read_only_server())
    .build()
    .await
    .unwrap();
    session.start().await.unwrap();
    let client = BACnetClient::sc_builder()
        .hub_url(&url(&hub))
        .tls_config(pki.node.clone())
        .vmac([0x02, 0, 0, 0, 0, 0x38])
        .device_uuid([0x38; 16])
        .build()
        .await
        .unwrap();
    for oid in objects {
        let read = client.read_property(&vmac, oid, PropertyIdentifier::OBJECT_NAME, None);
        let ack = tokio::time::timeout(WAIT, read)
            .await
            .expect("read hung")
            .unwrap_or_else(|error| panic!("{oid}: {error}"));
        assert_eq!(ack.object_identifier, oid);
    }
    client.stop().await.unwrap();
    session.stop().await.unwrap();
    hub.stop().await;
}

/// A listener that accepts TCP and never answers, so a hub dial to it stalls
/// in TLS until its connect timeout. It counts the dials it takes.
struct Stall {
    port: u16,
    dials: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Stall {
    /// Bind `addr`, retrying while a stopped hub's port lingers.
    async fn bind(addr: &str) -> Self {
        let mut bound = None;
        for _ in 0..100 {
            if let Ok(listener) = tokio::net::TcpListener::bind(addr).await {
                bound = Some(listener);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let listener = bound.unwrap_or_else(|| panic!("could not bind {addr}"));
        let port = listener.local_addr().unwrap().port();
        let dials = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&dials);
        let task = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                held.push(socket);
            }
        });
        Self { port, dials, task }
    }

    fn dials(&self) -> usize {
        self.dials.load(Ordering::SeqCst)
    }
}

impl Drop for Stall {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Stop `session`, then check that it dials no hub after `stop()` returns
/// and that its event stream ends once the session and `monitor` are gone.
async fn stop_and_check_quiet(
    mut session: Session,
    monitor: ScLinkMonitor,
    mut events: broadcast::Receiver<ScEvent>,
    listeners: &[&Stall],
) {
    session.stop().await.unwrap();
    // A dial begun before stop() may still be in the accept queue.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let dials = || listeners.iter().map(|l| l.dials()).collect::<Vec<_>>();
    let stopped = dials();
    // Several redial periods: a running connector would dial again.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(dials(), stopped, "a hub was dialled after stop()");
    drop(session);
    drop(monitor);
    tokio::time::timeout(WAIT, async {
        loop {
            if let Err(broadcast::error::RecvError::Closed) = events.recv().await {
                return;
            }
        }
    })
    .await
    .expect("the event stream ends with the session");
}

/// Stopped while on the failover hub, probing a stalled primary: the probes
/// end with the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sc_stop_on_the_failover_hub_ends_the_primary_probes() {
    let pki = Pki::new();
    let primary = Stall::bind("127.0.0.1:0").await;
    let mut failover = pki.hub(1, "127.0.0.1:0", FAILOVER_VMAC).await.unwrap();
    let hubs = ScHubDialer::new(
        &format!("wss://localhost:{}", primary.port),
        pki.node.clone(),
    )
    .failover_url(&url(&failover))
    .connect_timeout_ms(CONNECT_LIMIT_MS);
    let mut session = endpoint(hubs, [0x02, 0, 0, 0, 0, 0x38], Some(reconnect(1))).await;
    let monitor = monitor(&session);
    let mut events = monitor.connection_events();
    session.start().await.unwrap();
    let mut seen = Vec::new();
    until_event(&mut events, &mut seen, |e| {
        is_connected(e, ScActiveHub::Failover, FAILOVER_VMAC)
    })
    .await;
    // Restore probes of the primary are under way, each stalling there.
    until_event(&mut events, &mut seen, |e| {
        matches!(e, ScEvent::PrimaryRestoreFailed { .. })
    })
    .await;
    assert!(primary.dials() >= 2, "the first dial and a probe");
    stop_and_check_quiet(session, monitor, events, &[&primary]).await;
    failover.stop().await;
}

/// Stopped while reconnecting after both hubs are lost: the redials end with
/// the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sc_stop_while_both_hubs_are_lost_ends_the_redials() {
    let pki = Pki::new();
    let mut primary = pki.hub(0, "127.0.0.1:0", PRIMARY_VMAC).await.unwrap();
    let primary_addr = primary.local_addr().unwrap().to_string();
    let mut failover = pki.hub(1, "127.0.0.1:0", FAILOVER_VMAC).await.unwrap();
    let failover_addr = failover.local_addr().unwrap().to_string();
    let hubs = ScHubDialer::new(&url(&primary), pki.node.clone())
        .failover_url(&url(&failover))
        .connect_timeout_ms(CONNECT_LIMIT_MS);
    let retries = ScReconnectConfig {
        initial_delay_ms: 50,
        max_delay_ms: 50,
        max_retries: Some(1_000),
    };
    let mut session = endpoint(hubs, [0x02, 0, 0, 0, 0, 0x39], Some(retries)).await;
    let monitor = monitor(&session);
    let mut events = monitor.connection_events();
    session.start().await.unwrap();
    let first = recv(&mut events).await;
    assert!(
        is_connected(&first, ScActiveHub::Primary, PRIMARY_VMAC),
        "{first:?}"
    );

    primary.stop().await;
    failover.stop().await;
    let primary = Stall::bind(&primary_addr).await;
    let failover = Stall::bind(&failover_addr).await;
    tokio::time::timeout(WAIT, async {
        while primary.dials() < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the session redials the lost primary");
    stop_and_check_quiet(session, monitor, events, &[&primary, &failover]).await;
}
