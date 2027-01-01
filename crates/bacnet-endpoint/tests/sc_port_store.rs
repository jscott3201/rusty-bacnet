//! An endpoint node's BACnet/SC port store (#2852, design note §6.19):
//! the node reads it from the server builder it is given, and puts the
//! stored set in force on its hub link's port configuration before the
//! link opens, so no connection is made under anything else (Decision
//! (maintainer, 2026-12-14)). Real TLS on loopback; the hubs count the
//! TCP connections they take and the handshakes that complete.
//!
//! Built with the transport's `sc-tls` feature, with or without this
//! crate's (`required-features` in the manifest): the restore must not
//! depend on the endpoint's feature, which another crate's unification
//! can leave off while the hub link exists.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use bacnet_endpoint::identity::DeviceIdentity;
use bacnet_endpoint::{Node, read_only_server};
use bacnet_objects::network_port::{
    ScPortOrigin, ScPortPersistence, ScPortSaveError, ScPortSnapshot,
};
use bacnet_server::server::ServerBuilder;
use bacnet_test_pki::{Ca, Leaf, Spec};
use bacnet_test_support::{bounded, wait_until};
use bacnet_transport::link::ScHubLink;
use bacnet_transport::sc::{ScHubDialer, ScReconnectConfig};
use bacnet_transport::sc_hub::{ScHub, ScHubTlsConfig};
use bacnet_transport::sc_tls::{ScNodeTlsConfig, TlsWebSocket};
use bacnet_types::enums::ObjectType;
use bacnet_types::error::{Error, Refusal};
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::protocol_revision::ProtocolRevision;
use tokio::net::TcpListener;

const VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
const UUID: [u8; 16] = [0x52; 16];

/// Storage in memory, one set per port.
#[derive(Default)]
struct Store(Mutex<HashMap<ObjectIdentifier, ScPortSnapshot>>);

impl ScPortPersistence for Store {
    fn load(&self, port: ObjectIdentifier) -> Result<Option<ScPortSnapshot>, Error> {
        Ok(self.0.lock().unwrap().get(&port).cloned())
    }
    fn save(
        &self,
        port: ObjectIdentifier,
        snapshot: &ScPortSnapshot,
    ) -> Result<(), ScPortSaveError> {
        self.0.lock().unwrap().insert(port, snapshot.clone());
        Ok(())
    }
}

/// Storage that holds nothing and answers every save with this error.
struct Refusing(fn() -> ScPortSaveError);

impl ScPortPersistence for Refusing {
    fn load(&self, _: ObjectIdentifier) -> Result<Option<ScPortSnapshot>, Error> {
        Ok(None)
    }
    fn save(&self, _: ObjectIdentifier, _: &ScPortSnapshot) -> Result<(), ScPortSaveError> {
        Err(self.0())
    }
}

/// Two CAs, and the node's leaf from the first.
struct Site {
    first: Ca,
    second: Ca,
    node: Leaf,
}

impl Site {
    fn new() -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let first = Ca::new();
        let node = first.leaf(Spec::names(["node"]));
        Self {
            first,
            second: Ca::new(),
            node,
        }
    }

    /// What the link is built with: both CAs trusted.
    fn built(&self) -> ScNodeTlsConfig {
        let cas = vec![self.first.der(), self.second.der()];
        ScNodeTlsConfig::from_der(cas, vec![self.node.der()], self.node.key().der()).unwrap()
    }

    /// The node's key certified by the second CA, trusting `issuers`.
    fn stored(&self, issuers: [&Ca; 2]) -> ScPortSnapshot {
        let operational = self.second.certify(self.node.key(), Spec::names(["node"]));
        let [first, second] = issuers.map(|ca| ca.pem().into_bytes());
        ScPortSnapshot::new(
            ScPortOrigin::Changed,
            operational.pem().into_bytes(),
            [first, second],
            ScPortOrigin::Configured,
            false,
            false,
        )
    }

    /// A node at port 2 dialling `hub`, with `server` when given.
    async fn build(
        &self,
        hub: SocketAddr,
        server: Option<ServerBuilder<bacnet_transport::sc::ScTransport<TlsWebSocket>>>,
    ) -> Result<Node<bacnet_transport::sc::ScTransport<TlsWebSocket>>, Error> {
        let hubs = ScHubDialer::new(&url(hub), self.built()).connect_timeout_ms(5_000);
        self.build_on(ScHubLink::new(hubs, VMAC, UUID), server)
            .await
    }

    /// A node at port 2 over `link`, with `server` when given.
    async fn build_on(
        &self,
        link: ScHubLink,
        server: Option<ServerBuilder<bacnet_transport::sc::ScTransport<TlsWebSocket>>>,
    ) -> Result<Node<bacnet_transport::sc::ScTransport<TlsWebSocket>>, Error> {
        let builder = Node::builder(link);
        let builder = match server {
            Some(server) => builder.device(identity()).server(server),
            None => builder.silent_client(),
        };
        bounded(builder.build()).await.map_err(Error::from)
    }
}

fn url(hub: SocketAddr) -> String {
    format!("wss://127.0.0.1:{}", hub.port())
}

fn identity() -> DeviceIdentity {
    DeviceIdentity::new(2852, 42)
        .unwrap()
        .with_device_uuid(UUID)
        .with_sc_port(2, 77, VMAC)
        .unwrap()
}

fn port() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap()
}

fn with_store(
    store: &Arc<Store>,
) -> ServerBuilder<bacnet_transport::sc::ScTransport<TlsWebSocket>> {
    read_only_server().sc_port_persistence(store.clone())
}

/// A TLS server on `ca`'s leaf for 127.0.0.1, counting the TCP connections
/// it takes and the handshakes that complete; each is dropped after.
async fn counting_hub(ca: &Ca) -> (SocketAddr, Arc<[AtomicUsize; 2]>) {
    let leaf = ca.leaf(Spec::names(["127.0.0.1"]));
    let config = rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .with_no_client_auth()
        .with_single_cert(leaf.chain(), leaf.key().der())
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let counts = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let counting = Arc::clone(&counts);
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            counting[0].fetch_add(1, Ordering::SeqCst);
            if acceptor.accept(tcp).await.is_ok() {
                counting[1].fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    (addr, counts)
}

/// The gate on the node's first dial: storage drops the first CA, which
/// issued the hub's certificate and which the link was built with, so no
/// handshake completes. With nothing stored the same node's handshake
/// does (the hub is no BACnet/SC hub, so both builds fail after it).
#[tokio::test]
async fn a_stored_set_is_in_force_before_the_node_s_first_dial() {
    let site = Site::new();
    let (hub, counts) = counting_hub(&site.first).await;

    let empty = Arc::new(Store::default());
    assert!(site.build(hub, Some(with_store(&empty))).await.is_err());
    wait_until("the built trust's handshake", async || {
        counts[1].load(Ordering::SeqCst) == 1
    })
    .await;

    let store = Arc::new(Store::default());
    store
        .save(port(), &site.stored([&site.second, &site.second]))
        .unwrap();
    assert!(site.build(hub, Some(with_store(&store))).await.is_err());
    wait_until("the stored trust's attempt", async || {
        counts[0].load(Ordering::SeqCst) == 2
    })
    .await;
    assert_eq!(
        counts[1].load(Ordering::SeqCst),
        1,
        "a handshake under the built trust"
    );
}

/// A stored set the link refuses (an operational certificate for another
/// key) refuses the node's build, naming the port, before any connection.
/// A node without a server has no Network Port object: it reads no store
/// and dials as before.
#[tokio::test]
async fn a_refused_set_refuses_the_build_before_any_connection() {
    let site = Site::new();
    let (hub, counts) = counting_hub(&site.first).await;
    let stranger = site.second.leaf(Spec::names(["node"]));
    let refused = ScPortSnapshot::new(
        ScPortOrigin::Changed,
        stranger.pem().into_bytes(),
        [site.second.pem().into_bytes(), Vec::new()],
        ScPortOrigin::Configured,
        false,
        false,
    );
    let store = Arc::new(Store::default());
    store.save(port(), &refused).unwrap();
    let Err(error) = site.build(hub, Some(with_store(&store))).await else {
        panic!("a stored set the link refuses refuses the build");
    };
    let text = error.to_string();
    assert!(
        text.contains("BACnet/SC port 2: the stored values were refused"),
        "{text}"
    );
    assert_eq!(
        counts[0].load(Ordering::SeqCst),
        0,
        "a connection before the refusal"
    );

    assert!(
        site.build(hub, None).await.is_err(),
        "the counting hub speaks no BACnet/SC"
    );
    wait_until("the silent client's handshake", async || {
        counts[1].load(Ordering::SeqCst) == 1
    })
    .await;
}

/// A stored set that passes runs from the node's first dial, and the
/// server's start finds it running: the node starts on a real hub whose
/// certificate the first CA issued, the stored set trusting it.
#[tokio::test]
async fn a_stored_set_that_passes_runs_and_the_start_finds_it() {
    let site = Site::new();
    let leaf = site.first.leaf(Spec::names(["127.0.0.1"]));
    let cas = vec![site.first.der(), site.second.der()];
    let tls = ScHubTlsConfig::from_der(cas, leaf.chain(), leaf.key().der()).unwrap();
    let hub = bounded(ScHub::start("127.0.0.1:0", tls, [0x10; 6], [0x10; 16])).await;
    let hub = hub.unwrap();
    let store = Arc::new(Store::default());
    let stored = site.stored([&site.second, &site.first]);
    store.save(port(), &stored).unwrap();
    let addr = hub.local_addr().unwrap();
    let mut node = site.build(addr, Some(with_store(&store))).await.unwrap();
    bounded(node.start()).await.unwrap();
    bounded(node.stop()).await.unwrap();
}

/// The stored set is in force on the failover hub's dial too: with the
/// primary hub unreachable, the node dials the failover hub, whose
/// certificate the first CA issued, under the built trust (a handshake
/// completes) or, storage dropping the first CA, under the stored one
/// (none does).
#[tokio::test]
async fn the_failover_hub_is_dialled_under_the_stored_set_too() {
    let site = Site::new();
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let primary = closed.local_addr().unwrap();
    drop(closed);
    let (failover, counts) = counting_hub(&site.first).await;
    let link = || {
        let hubs = ScHubDialer::new(&url(primary), site.built())
            .failover_url(&url(failover))
            .connect_timeout_ms(5_000);
        ScHubLink::new(hubs, VMAC, UUID).reconnect(ScReconnectConfig::default())
    };

    let empty = Arc::new(Store::default());
    assert!(
        site.build_on(link(), Some(with_store(&empty)))
            .await
            .is_err()
    );
    wait_until("the built trust's handshake", async || {
        counts[1].load(Ordering::SeqCst) == 1
    })
    .await;

    let store = Arc::new(Store::default());
    store
        .save(port(), &site.stored([&site.second, &site.second]))
        .unwrap();
    let taken = counts[0].load(Ordering::SeqCst);
    assert!(
        site.build_on(link(), Some(with_store(&store)))
            .await
            .is_err()
    );
    wait_until("the stored trust's attempt", async || {
        counts[0].load(Ordering::SeqCst) > taken
    })
    .await;
    assert_eq!(
        counts[1].load(Ordering::SeqCst),
        1,
        "a handshake under the stored trust"
    );
}

/// A hub link of `site` that reconnects, as a claim of 24 needs.
fn reconnecting(site: &Site, hub: SocketAddr) -> ScHubLink {
    let hubs = ScHubDialer::new(&url(hub), site.built()).connect_timeout_ms(5_000);
    ScHubLink::new(hubs, VMAC, UUID).reconnect(ScReconnectConfig::default())
}

/// A node claiming revision 24 (#2852): each piece it lacks refuses the
/// build alone before any connection, a node given no server among them
/// (the standalone default has no storage); with every piece there it
/// starts, its port's changes activated. At 23 none is asked for.
#[tokio::test]
async fn a_claim_of_24_is_refused_before_any_connection_for_each_missing_piece() {
    type Server = ServerBuilder<bacnet_transport::sc::ScTransport<TlsWebSocket>>;
    let site = Site::new();
    let (hub, counts) = counting_hub(&site.first).await;
    let claimed = || identity().with_protocol_revision(ProtocolRevision::R24);
    let build = async |identity: DeviceIdentity, link: ScHubLink, server: Option<Server>| {
        let mut builder = Node::builder(link).device(identity);
        if let Some(server) = server {
            builder = builder.server(server);
        }
        bounded(builder.build()).await.map_err(Error::from)
    };
    let store = || Arc::new(Store::default());
    let handles = |server: Server| server.on_reinitialize(|_, _| Ok(()));
    let no_port = DeviceIdentity::new(2852, 42)
        .unwrap()
        .with_device_uuid(UUID)
        .with_protocol_revision(ProtocolRevision::R24);
    let once = || {
        let hubs = ScHubDialer::new(&url(hub), site.built()).connect_timeout_ms(5_000);
        ScHubLink::new(hubs, VMAC, UUID)
    };
    let whole = || Some(handles(with_store(&store())));
    for (why, identity, link, server) in [
        ("has no storage", claimed(), reconnecting(&site, hub), None),
        (
            "has no ReinitializeDevice handler",
            claimed(),
            reconnecting(&site, hub),
            Some(with_store(&store())),
        ),
        ("does not reconnect", claimed(), once(), whole()),
        (
            "needs the link's Network Port object",
            no_port,
            reconnecting(&site, hub),
            whole(),
        ),
    ] {
        let Err(error) = build(identity, link, server).await else {
            panic!("refused: {why}");
        };
        assert!(error.to_string().contains(why), "{error}");
    }
    assert_eq!(
        counts[0].load(Ordering::SeqCst),
        0,
        "no connection was made"
    );

    let leaf = site.first.leaf(Spec::names(["127.0.0.1"]));
    let cas = vec![site.first.der(), site.second.der()];
    let tls = ScHubTlsConfig::from_der(cas, leaf.chain(), leaf.key().der()).unwrap();
    let hub = bounded(ScHub::start("127.0.0.1:0", tls, [0x10; 6], [0x10; 16]))
        .await
        .unwrap();
    let addr = hub.local_addr().unwrap();
    let kept = store();
    let server = Some(handles(with_store(&kept)));
    let mut node = build(claimed(), reconnecting(&site, addr), server)
        .await
        .unwrap();
    bounded(node.start()).await.unwrap();
    assert!(kept.load(port()).unwrap().is_some(), "the start's save");
    bounded(node.stop()).await.unwrap();
}

/// A node whose database claims another revision than its identity is
/// refused before any connection, whichever of the two is at 24, with the
/// database handed back: the ports it would dial for are judged by the
/// database's claim.
#[tokio::test]
async fn a_database_of_another_claim_is_refused_before_any_connection() {
    use bacnet_types::protocol_revision::RevisionError;
    let site = Site::new();
    let (hub, counts) = counting_hub(&site.first).await;
    for (device, holds) in [
        (ProtocolRevision::R24, ProtocolRevision::R23),
        (ProtocolRevision::R23, ProtocolRevision::R24),
    ] {
        let database = identity()
            .with_protocol_revision(holds)
            .build_database()
            .unwrap();
        let server = with_store(&Arc::new(Store::default())).on_reinitialize(|_, _| Ok(()));
        let builder = Node::builder(reconnecting(&site, hub))
            .device(identity().with_protocol_revision(device))
            .database(database)
            .server(server);
        let Err(refused) = bounded(builder.build()).await else {
            panic!("{device:?} over a database at {holds:?}");
        };
        let database = refused.database().expect("handed back");
        assert_eq!(database.protocol_revision(), holds);
        let error = Error::from(refused);
        let Error::Revision(RevisionError::Database { database, claimed }) = error else {
            panic!("{error}");
        };
        assert_eq!((database, claimed), (holds, device));
    }
    assert_eq!(counts[0].load(Ordering::SeqCst), 0);
}

/// Storage that can never make a save durable refuses a node's claim of 24
/// before any connection, naming the port and the reason, with the
/// database handed back. A save that fails for now does not: the node
/// starts. At 23 the node starts on either.
#[tokio::test]
async fn storage_that_can_never_keep_a_change_refuses_the_node_at_24() {
    let site = Site::new();
    let (counted, counts) = counting_hub(&site.first).await;
    let never = || ScPortSaveError::NeverDurable(Refusal::new("the medium is a ROM"));
    let full = || std::io::Error::other("the disk is full").into();
    let builder = |claimed: ProtocolRevision, hub, answer: fn() -> ScPortSaveError| {
        let device = identity().with_protocol_revision(claimed);
        let server = read_only_server()
            .sc_port_persistence(Arc::new(Refusing(answer)))
            .on_reinitialize(|_, _| Ok(()));
        Node::builder(reconnecting(&site, hub))
            .database(device.build_database().unwrap())
            .device(device)
            .server(server)
    };
    let Err(refused) = bounded(builder(ProtocolRevision::R24, counted, never).build()).await else {
        panic!("storage that can never keep a change was taken");
    };
    assert!(refused.database().is_some(), "handed back");
    let said = Error::from(refused).to_string();
    for part in [
        "BACnet/SC port 2 can't claim protocol revision 24",
        "can never make a save durable (the medium is a ROM)",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert_eq!(counts[0].load(Ordering::SeqCst), 0);

    let leaf = site.first.leaf(Spec::names(["127.0.0.1"]));
    let tls = ScHubTlsConfig::from_der(vec![site.first.der()], leaf.chain(), leaf.key().der());
    let hub = ScHub::start("127.0.0.1:0", tls.unwrap(), [0x10; 6], [0x10; 16]);
    let hub = bounded(hub).await.unwrap();
    let at = hub.local_addr().unwrap();
    for (claimed, answer) in [
        (ProtocolRevision::R24, full as fn() -> ScPortSaveError),
        (ProtocolRevision::R23, never),
    ] {
        let mut node = bounded(builder(claimed, at, answer).build()).await.unwrap();
        bounded(node.start()).await.unwrap();
        assert!(!node.server().unwrap().sc_port_activation().activates());
        bounded(node.stop()).await.unwrap();
        wait_until("the node left", async || {
            bounded(hub.sessions()).await.is_empty()
        })
        .await;
    }
}
