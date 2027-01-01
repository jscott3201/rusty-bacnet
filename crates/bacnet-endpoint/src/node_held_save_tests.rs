//! A written Description's save holds up only the write that made it
//! (#2405), now that a node with a Device runs the full server (#2617):
//! while storage holds the save open, the node answers another peer's read
//! and delivers its own client's answer, and the write is answered once
//! the save lands. A save that fails refuses the write with DEVICE /
//! OPERATIONAL_PROBLEM, and a stop during the save refuses the write and
//! puts storage back.
//!
//! The request waits for its save on Tokio's blocking pool, which keeps a
//! paused clock still while the save is held, so these tests wait with
//! [`spin_until`] and [`poll_io`], bounded on the wall clock.
use super::tests::wire::Wire;
use crate::{Node, read_only_server};
use bacnet_client::client::BACnetClient;
use bacnet_objects::object_profile::{TagsPersistence, TagsSnapshot};
use bacnet_server::server::BACnetServer;
use bacnet_test_support::{bounded, poll_io, spin_until};
use bacnet_transport::link::Prebuilt;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{AbortReason, ErrorClass, ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::error::{Error, PersistenceError, PersistenceErrorKind, RemoteError};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::sync::MutexExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

const NODE: u8 = 1;
const WRITER: u8 = 2;
const READER: u8 = 3;
const OTHER: u8 = 4;
const NODE_DEVICE: u32 = 2405;
const OTHER_DEVICE: u32 = 2406;
/// What storage holds before the test writes: a Description written
/// earlier, which the node's Device serves from the start.
const BEFORE: &str = "Before";
/// How long a held save waits for the test before it goes on by itself,
/// so that a regression fails the test instead of hanging it.
const HOLD_LIMIT: Duration = Duration::from_secs(30);

fn device(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::DEVICE, instance).unwrap()
}

/// Tags storage for the node's Device, holding [`BEFORE`], whose saves the
/// test can hold open or fail.
struct HeldStore {
    saved: Mutex<Option<TagsSnapshot>>,
    hold: Mutex<Option<(std_mpsc::Sender<()>, std_mpsc::Receiver<()>)>>,
    fail: AtomicBool,
}

impl HeldStore {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            saved: Mutex::new(Some(TagsSnapshot {
                description: Some(BEFORE.into()),
                ..TagsSnapshot::default()
            })),
            hold: Mutex::new(None),
            fail: AtomicBool::new(false),
        })
    }

    /// Hold every later save open: each reports on the returned receiver,
    /// then waits until the returned sender is dropped.
    fn hold(&self) -> (std_mpsc::Receiver<()>, std_mpsc::Sender<()>) {
        let (started, started_rx) = std_mpsc::channel();
        let (go, go_rx) = std_mpsc::channel();
        *self.hold.locked() = Some((started, go_rx));
        (started_rx, go)
    }

    /// The Description storage holds.
    fn description(&self) -> Option<String> {
        self.saved
            .locked()
            .as_ref()
            .and_then(|saved| saved.description.clone())
    }
}

impl TagsPersistence for HeldStore {
    fn load(&self, _: ObjectIdentifier) -> Result<Option<TagsSnapshot>, Error> {
        Ok(self.saved.locked().clone())
    }

    fn save(&self, _: ObjectIdentifier, snapshot: &TagsSnapshot) -> Result<(), Error> {
        if let Some((started, go)) = &*self.hold.locked() {
            let _ = started.send(());
            let _ = go.recv_timeout(HOLD_LIMIT);
        }
        if self.fail.load(Ordering::SeqCst) {
            return Err(Error::from(PersistenceError::new(
                PersistenceErrorKind::BackendFailed,
                "storage unavailable",
            )));
        }
        *self.saved.locked() = Some(snapshot.clone());
        Ok(())
    }
}

/// A started node at [`NODE`] of `wire` whose Device keeps its Description
/// in `store`, with a server that lets peers write.
async fn node(wire: &Wire, store: &Arc<HeldStore>) -> Node<TestTransport> {
    let identity = crate::DeviceIdentity::new(NODE_DEVICE, 42).unwrap();
    let database = bacnet_objects::device_identity::build_database_with_tags_persistence(
        &identity,
        Arc::clone(store) as Arc<dyn TagsPersistence>,
        Vec::new(),
    )
    .unwrap();
    Node::builder(Prebuilt::new(wire.port(NODE).build()))
        .device(identity)
        .database(database)
        .server(BACnetServer::generic_builder())
        .start()
        .await
        .unwrap()
}

/// A standalone client at node `n` of `wire`.
async fn client(wire: &Wire, n: u8) -> BACnetClient<TestTransport> {
    BACnetClient::generic_builder()
        .transport(wire.port(n).build())
        .apdu_timeout_ms(1_000)
        .apdu_retries(0)
        .build()
        .await
        .unwrap()
}

/// `peer` writes `text`, at least four octets long, to the node's
/// Description.
async fn write(peer: &BACnetClient<TestTransport>, text: &str) -> Result<(), Error> {
    // An application-tagged character string, UTF-8, with its length in
    // the octet after the tag.
    let mut value = vec![0x75, text.len() as u8 + 1, 0x00];
    value.extend_from_slice(text.as_bytes());
    let description = PropertyIdentifier::DESCRIPTION;
    peer.write_property(
        &Wire::mac(NODE),
        device(NODE_DEVICE),
        description,
        None,
        value,
        None,
    )
    .await
}

/// The node's Description as `peer` reads it: at least four octets long.
async fn description(peer: &BACnetClient<TestTransport>) -> String {
    let description = PropertyIdentifier::DESCRIPTION;
    let ack = peer
        .read_property(&Wire::mac(NODE), device(NODE_DEVICE), description, None)
        .await
        .unwrap();
    String::from_utf8(ack.property_value[3..].to_vec()).unwrap()
}

/// Wait until a save has reported on `started`.
async fn saving(started: &std_mpsc::Receiver<()>) {
    spin_until("the write's save to start", async || {
        started.try_recv().is_ok()
    })
    .await;
}

/// The write the node at [`WRITER`] makes, of `text`, in a task.
async fn writing(wire: &Wire, text: &'static str) -> tokio::task::JoinHandle<Result<(), Error>> {
    let writer = client(wire, WRITER).await;
    tokio::spawn(async move { write(&writer, text).await })
}

/// While storage holds the save open, another peer's read is answered
/// with the Description served before the write, and the node's own
/// client hears the answer to its request. The write is answered once the
/// save lands, and a peer then reads what it wrote.
#[tokio::test(start_paused = true)]
async fn a_held_save_holds_up_only_the_write_that_made_it() {
    let wire = Wire::new();
    let store = HeldStore::new();
    let mut node = node(&wire, &store).await;
    let mut other = Node::builder(Prebuilt::new(wire.port(OTHER).build()))
        .device(crate::DeviceIdentity::new(OTHER_DEVICE, 42).unwrap())
        .server(read_only_server())
        .start()
        .await
        .unwrap();
    let reader = client(&wire, READER).await;
    let own = node.client().unwrap();
    assert_eq!(description(&reader).await, BEFORE);

    let (started, go) = store.hold();
    let writing = writing(&wire, "Lobby").await;
    saving(&started).await;
    assert_eq!(poll_io(description(&reader)).await, BEFORE);
    let name = PropertyIdentifier::OBJECT_NAME;
    let other_device = device(OTHER_DEVICE);
    let heard = poll_io(own.read_property(&Wire::mac(OTHER), other_device, name, None)).await;
    assert_eq!(heard.unwrap().object_identifier, other_device);
    assert!(!writing.is_finished(), "the write waits for its save");

    drop(go);
    poll_io(writing).await.unwrap().unwrap();
    assert_eq!(store.description().as_deref(), Some("Lobby"));
    assert_eq!(description(&reader).await, "Lobby");
    drop(own);
    bounded(node.stop()).await.unwrap();
    bounded(other.stop()).await.unwrap();
}

/// A save that fails refuses the write with DEVICE / OPERATIONAL_PROBLEM,
/// and the Device goes on serving what it served.
#[tokio::test(start_paused = true)]
async fn a_failed_save_refuses_the_write() {
    let wire = Wire::new();
    let store = HeldStore::new();
    let mut node = node(&wire, &store).await;
    store.fail.store(true, Ordering::SeqCst);
    let error = writing(&wire, "Lobby").await.await.unwrap().unwrap_err();
    assert_eq!(
        error.remote(),
        Some(RemoteError::Error {
            class: ErrorClass::DEVICE,
            code: ErrorCode::OPERATIONAL_PROBLEM,
        })
    );
    assert_eq!(description(&client(&wire, READER).await).await, BEFORE);
    assert_eq!(store.description().as_deref(), Some(BEFORE));
    bounded(node.stop()).await.unwrap();
}

/// A stop while storage holds the save open aborts the write's request,
/// which never makes the write or answers it, and the stop waits for the
/// save it cannot cut short. Once that lands, the stop returns, and storage
/// holds what the Device serves again.
#[tokio::test(start_paused = true)]
async fn a_stop_during_the_save_refuses_the_write_and_puts_storage_back() {
    let wire = Wire::new();
    let store = HeldStore::new();
    let mut node = node(&wire, &store).await;
    let (started, go) = store.hold();
    let writing = writing(&wire, "Lobby").await;
    saving(&started).await;

    {
        let stop = node.stop();
        tokio::pin!(stop);
        // The stop's first turns abort the request and reach the wait for
        // the save; the runtime runs between them, so the aborted request
        // has ended by the last.
        for _ in 0..100 {
            let polled = std::future::poll_fn(|cx| Poll::Ready(stop.as_mut().poll(cx))).await;
            assert!(polled.is_pending(), "the stop waits for the held save");
            tokio::task::yield_now().await;
        }
        drop(go);
        poll_io(stop).await.unwrap();
    }

    // No answer: the request ended before it could make the write.
    let error = bounded(writing).await.unwrap().unwrap_err();
    // The requester's own timeout: nothing answered.
    let timed_out = RemoteError::Abort {
        reason: AbortReason::TSM_TIMEOUT,
    };
    assert_eq!(error.remote(), Some(timed_out), "{error}");
    assert_eq!(store.description().as_deref(), Some(BEFORE));
    let Ok(database) = node.into_database().await else {
        panic!("the stopped node hands back its database");
    };
    let served = database
        .get(&device(NODE_DEVICE))
        .unwrap()
        .read_property(PropertyIdentifier::DESCRIPTION, None)
        .unwrap();
    assert_eq!(served, PropertyValue::CharacterString(BEFORE.into()));
}
