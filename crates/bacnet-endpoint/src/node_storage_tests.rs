//! The Device a session builds keeps what peers write to it in the file
//! `device_storage_path` names (#2730): a session started again on the
//! path serves a written Description to a peer on the in-memory link. The
//! node's build refuses the path beside a database of the node's, on a
//! silent client, and on its server's builder, which takes none of its
//! own.
use crate::node::server_seat::tests::wire::Wire;
use crate::{Node, NodeBuilder, read_only_server};
use bacnet_client::client::BACnetClient;
use bacnet_objects::object_profile::{FileTagsPersistence, TagsPersistence};
use bacnet_server::server::{BACnetServer, ServerBuilder};
use bacnet_transport::link::{BipLink, Prebuilt};
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const NODE: u8 = 1;
const PEER: u8 = 2;
const NODE_DEVICE: u32 = 2730;

fn identity() -> crate::DeviceIdentity {
    crate::DeviceIdentity::new(NODE_DEVICE, 42).unwrap()
}

/// A directory of the test's own, not made until a save makes it, and
/// removed at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(std::env::temp_dir().join(format!(
            "rusty-node-storage-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )))
    }

    fn file(&self) -> PathBuf {
        self.0.join("node").join("device.tags")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A session on node [`NODE`] of `wire`, with Device [`NODE_DEVICE`] and
/// no database, a server that lets peers write, and its Device kept at
/// `path`.
fn storing_node(wire: &Wire, path: &Path) -> NodeBuilder<Prebuilt<TestTransport>> {
    Node::builder(Prebuilt::new(wire.port(NODE).build()))
        .device(identity())
        .device_storage_path(path)
        .server(BACnetServer::generic_builder())
}

/// The node's Description as a standalone client on node [`PEER`] reads
/// it, after writing `write` there first if given.
async fn description(wire: &Wire, write: Option<&str>) -> String {
    let peer = BACnetClient::generic_builder()
        .transport(wire.port(PEER).build())
        .apdu_timeout_ms(1_000)
        .apdu_retries(0)
        .build()
        .await
        .unwrap();
    let node = Wire::mac(NODE);
    let device = ObjectIdentifier::new(ObjectType::DEVICE, NODE_DEVICE).unwrap();
    let property = PropertyIdentifier::DESCRIPTION;
    if let Some(text) = write {
        // An application-tagged character string, UTF-8.
        let mut value = vec![0x75, text.len() as u8 + 1, 0x00];
        value.extend_from_slice(text.as_bytes());
        peer.write_property(&node, device, property, None, value, None)
            .await
            .unwrap();
    }
    let ack = peer
        .read_property(&node, device, property, None)
        .await
        .unwrap();
    String::from_utf8(ack.property_value[3..].to_vec()).unwrap()
}

/// A peer's written Description is saved before it is answered, and a
/// session started again on the path serves it.
#[tokio::test(start_paused = true)]
async fn a_node_started_again_on_the_path_serves_the_written_description() {
    let scratch = Scratch::new();
    let path = scratch.file();
    let wire = Wire::new();
    let mut node = storing_node(&wire, &path).start().await.unwrap();
    assert_eq!(description(&wire, Some("Lobby")).await, "Lobby");
    let device = ObjectIdentifier::new(ObjectType::DEVICE, NODE_DEVICE).unwrap();
    let saved = FileTagsPersistence::new(&path)
        .unwrap()
        .load(device)
        .unwrap();
    assert_eq!(saved.unwrap().description.as_deref(), Some("Lobby"));
    node.stop().await.unwrap();
    drop(node);

    let wire = Wire::new();
    let mut node = storing_node(&wire, &path).start().await.unwrap();
    assert_eq!(description(&wire, None).await, "Lobby");
    node.stop().await.unwrap();
}

/// The error the build of `node` fails with.
async fn refused(node: NodeBuilder<Prebuilt<TestTransport>>) -> String {
    node.build().await.map(drop).unwrap_err().to_string()
}

/// The node's build refuses the path, before the link is opened, where the
/// node builds no Device for a server: beside its own database, on a
/// silent client, and named on the server's builder rather than the node.
/// (Before #2617 PR 5b the session's start refused these; a client-only
/// session and a serving one with no identity are both a silent client
/// now.)
#[tokio::test(start_paused = true)]
async fn a_path_the_node_cannot_use_is_refused_at_build() {
    let scratch = Scratch::new();
    let path = scratch.file();
    let wire = Wire::new();

    let given = storing_node(&wire, &path).database(identity().build_database().unwrap());
    let error = refused(given).await;
    assert!(error.contains("given a database"), "{error}");

    // A silent client runs no server, so nothing could write the Device it
    // would build.
    let silent = Node::builder(Prebuilt::new(wire.port(NODE).build()))
        .silent_client()
        .device_storage_path(&path);
    let error = refused(silent).await;
    assert!(error.contains("a silent client has no Device"), "{error}");
    assert!(!scratch.0.exists());

    let builder: ServerBuilder<TestTransport> =
        BACnetServer::generic_builder().device_storage_path(&path);
    let on_builder = Node::builder(Prebuilt::new(wire.port(NODE).build()))
        .device(identity())
        .server(builder);
    let error = refused(on_builder).await;
    assert!(error.contains("device_storage_path()"), "{error}");
    assert!(!scratch.0.exists());
}

/// The B/IP link's node takes the path, resolved against the current
/// directory when it is given.
#[tokio::test]
async fn a_bip_node_takes_the_path() {
    let node = Node::builder(BipLink::new(
        std::net::Ipv4Addr::LOCALHOST,
        0,
        std::net::Ipv4Addr::BROADCAST,
    ))
    .device(identity())
    .device_storage_path("device.tags")
    .server(read_only_server())
    .build()
    .await
    .unwrap();
    assert_eq!(
        node.device_storage_path,
        Some(std::env::current_dir().unwrap().join("device.tags"))
    );
}
