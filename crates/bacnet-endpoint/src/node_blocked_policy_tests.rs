//! A node's server asks its mutation policy off the request's task, on
//! Tokio's blocking pool (#2050, by way of #2032): a policy that blocks
//! holds up only the write it decides. Another peer's read is answered
//! meanwhile, and the node's stop() ends while the policy is still
//! blocked; the write it held is never made or answered.
//!
//! The blocked call keeps a paused clock still, so these tests wait with
//! [`spin_until`] and [`poll_io`], bounded on the wall clock.
use super::tests::wire::Wire;
use crate::Node;
use bacnet_client::client::BACnetClient;
use bacnet_server::FnPolicy;
use bacnet_server::server::BACnetServer;
use bacnet_test_support::{bounded, poll_io, spin_until};
use bacnet_transport::link::Prebuilt;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{AbortReason, ObjectType, PropertyIdentifier};
use bacnet_types::error::RemoteError;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::sync::MutexExt;
use std::sync::Mutex;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

const NODE: u8 = 1;
const WRITER: u8 = 2;
const READER: u8 = 3;
const NODE_DEVICE: u32 = 2050;
/// How long the blocked policy waits for the test before it answers by
/// itself, so that a regression fails the test instead of hanging it.
const HOLD_LIMIT: Duration = Duration::from_secs(30);

fn device() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::DEVICE, NODE_DEVICE).unwrap()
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

/// A policy that allows every mutation, once the test lets it: each call
/// reports on the first receiver, then waits for a message on the second
/// sender, as a Python callable waiting on another thread would.
fn blocking_policy() -> (FnPolicy, std_mpsc::Receiver<()>, std_mpsc::Sender<()>) {
    let (entered_tx, entered) = std_mpsc::channel();
    let (release, release_rx) = std_mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    let policy = FnPolicy::new().mutation(move |_| {
        let _ = entered_tx.send(());
        let _ = release_rx.locked().recv_timeout(HOLD_LIMIT);
        true
    });
    (policy, entered, release)
}

#[tokio::test(start_paused = true)]
async fn a_blocked_mutation_policy_stalls_neither_another_peer_nor_stop() {
    let wire = Wire::new();
    let (policy, entered, release) = blocking_policy();
    let mut node = Node::builder(Prebuilt::new(wire.port(NODE).build()))
        .device(crate::DeviceIdentity::new(NODE_DEVICE, 42).unwrap())
        .server(BACnetServer::generic_builder().policy(policy))
        .start()
        .await
        .unwrap();
    let reader = client(&wire, READER).await;
    let writer = client(&wire, WRITER).await;
    let writing = tokio::spawn(async move {
        // A character string, "Lobby", its length in the octet after the
        // tag.
        let value = vec![0x75, 6, 0x00, b'L', b'o', b'b', b'b', b'y'];
        let description = PropertyIdentifier::DESCRIPTION;
        writer
            .write_property(&Wire::mac(NODE), device(), description, None, value, None)
            .await
    });
    spin_until("the policy to be asked", async || {
        entered.try_recv().is_ok()
    })
    .await;

    let name = PropertyIdentifier::OBJECT_NAME;
    let read = poll_io(reader.read_property(&Wire::mac(NODE), device(), name, None)).await;
    assert_eq!(read.unwrap().object_identifier, device());
    assert!(!writing.is_finished(), "the write waits for its policy");
    poll_io(node.stop()).await.unwrap();

    // The policy answers only now; the stopped node made no write and
    // sent no answer.
    release.send(()).unwrap();
    let error = bounded(writing).await.unwrap().unwrap_err();
    // The requester's own timeout: nothing answered.
    let timed_out = RemoteError::Abort {
        reason: AbortReason::TSM_TIMEOUT,
    };
    assert_eq!(error.remote(), Some(timed_out), "{error}");
    let Ok(database) = node.into_database().await else {
        panic!("the stopped node hands back its database");
    };
    let served = database
        .get(&device())
        .unwrap()
        .read_property(PropertyIdentifier::DESCRIPTION, None)
        .unwrap();
    assert_ne!(served, PropertyValue::CharacterString("Lobby".into()));
}
