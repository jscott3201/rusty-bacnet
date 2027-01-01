//! The invoke-ID pool a node's roles share (#2617), counted through the
//! node's coordinator: a silent client's client may take all 256 IDs and
//! use each again once released, and beside a server the client keeps its
//! reserve however hard the server's notifications press. (Before #2617
//! PR 5b these ran in `tests/node_leases.rs`; the node no longer lends
//! its coordinator out of the crate.)
use crate::{Node, read_only_server};
use bacnet_endpoint_core::coordinator::{
    CanonicalPeer, LeaseMetadata, REQUESTER_RESERVE, TerminalPolicy,
};
use bacnet_server::host::NodeServer as _;
use bacnet_transport::link::{LinkSpec, Prebuilt};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_types::enums::{ConfirmedServiceChoice, ObjectType, PropertyIdentifier};
use std::time::Duration;

use bacnet_test_support::wait_until_for;

const WAIT: Duration = Duration::from_secs(2);

/// The queue and request settings these tests' nodes run with.
fn tuned<L: LinkSpec>(builder: crate::NodeBuilder<L>) -> crate::NodeBuilder<L> {
    builder.queue_capacity(4).requests(
        bacnet_types::request_settings::RequestSettings::new()
            .with_apdu_timeout(Duration::from_millis(200))
            .with_apdu_retries(0),
    )
}

fn object_id(instance: u32) -> bacnet_types::primitives::ObjectIdentifier {
    bacnet_types::primitives::ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).unwrap()
}

#[tokio::test(start_paused = true)]
async fn lease_exhaustion_release_reuse() {
    let (transport, _peer) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut node = tuned(Node::builder(Prebuilt::new(transport)))
        .silent_client()
        .build()
        .await
        .unwrap();
    node.start().await.unwrap();
    let coordinator = node.coordinator();

    // Exhaust the device-wide pool of 256 invoke IDs.
    let mut tokens = Vec::new();
    for _ in 0..256 {
        let token = coordinator
            .reserve(LeaseMetadata::requester(
                CanonicalPeer::direct(&[0x02]),
                ConfirmedServiceChoice::READ_PROPERTY,
                TerminalPolicy::ComplexAck,
            ))
            .expect("reserve must succeed below 256");
        tokens.push(token);
    }
    assert!(
        coordinator
            .reserve(LeaseMetadata::requester(
                CanonicalPeer::direct(&[0x02]),
                ConfirmedServiceChoice::READ_PROPERTY,
                TerminalPolicy::ComplexAck,
            ))
            .is_err()
    );
    assert_eq!(coordinator.active_count().unwrap(), 256);

    // Release one lease → reuse succeeds with the same numeric ID eventually.
    let released = tokens.pop().unwrap();
    let invoke_id = released.invoke_id();
    coordinator.release(released).unwrap();
    assert_eq!(coordinator.active_count().unwrap(), 255);
    let reused = coordinator
        .reserve(LeaseMetadata::requester(
            CanonicalPeer::direct(&[0x02]),
            ConfirmedServiceChoice::READ_PROPERTY,
            TerminalPolicy::ComplexAck,
        ))
        .expect("reuse after release must succeed");
    assert_eq!(reused.invoke_id(), invoke_id);
    tokens.push(reused);

    // Release everything; the pool is fully reusable.
    for token in tokens {
        coordinator.release(token).unwrap();
    }
    assert_eq!(coordinator.active_count().unwrap(), 0);
    coordinator
        .reserve(LeaseMetadata::requester(
            CanonicalPeer::direct(&[0x02]),
            ConfirmedServiceChoice::READ_PROPERTY,
            TerminalPolicy::ComplexAck,
        ))
        .expect("pool must be reusable after full release");

    node.stop().await.unwrap();
}

/// What the node's client leases for a read of the peer.
fn client_read() -> LeaseMetadata {
    LeaseMetadata::requester(
        CanonicalPeer::direct(&[0x02]),
        ConfirmedServiceChoice::READ_PROPERTY,
        TerminalPolicy::ComplexAck,
    )
}

/// On a node with both roles, a server flooding its confirmed
/// notifications takes at most the pool less the client's reserve: the
/// client's own request still leases an ID and goes out. Past its reserve,
/// the server's share full, a request fails at once (#2617).
#[tokio::test(start_paused = true)]
async fn a_server_flood_leaves_the_client_its_reserve() {
    let (transport, _peer) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut node = tuned(Node::builder(Prebuilt::new(transport)))
        .device(crate::DeviceIdentity::new(902, 42).unwrap())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    node.start().await.unwrap();
    let coordinator = node.coordinator();
    let pool = std::sync::Arc::clone(node.server().unwrap().notification_pool());
    let flood: Vec<_> = std::iter::from_fn(|| {
        pool.reserve(
            CanonicalPeer::direct(&[0x02]),
            ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION,
        )
        .ok()
    })
    .collect();
    assert_eq!(flood.len(), 256 - REQUESTER_RESERVE, "the server's ceiling");

    let client = std::sync::Arc::new(node.client().unwrap());
    let read = {
        let client = std::sync::Arc::clone(&client);
        tokio::spawn(async move {
            client
                .read_property(
                    &[0x02],
                    object_id(5),
                    PropertyIdentifier::PRESENT_VALUE,
                    None,
                )
                .await
        })
    };
    wait_until_for(WAIT, "the client's request leased an ID", async || {
        coordinator.active_count().unwrap() == flood.len() + 1
    })
    .await;
    let rest: Vec<_> = std::iter::from_fn(|| coordinator.reserve(client_read()).ok()).collect();
    assert_eq!(rest.len(), REQUESTER_RESERVE - 1, "the rest of its reserve");
    let refused = client
        .read_property(
            &[0x02],
            object_id(5),
            PropertyIdentifier::PRESENT_VALUE,
            None,
        )
        .await
        .expect_err("no ID the client may take");
    assert!(refused.to_string().contains("exhausted"), "{refused}");
    // Unanswered, the first read times out and gives its ID back.
    assert!(read.await.unwrap().is_err());
    for token in rest {
        coordinator.release(token).unwrap();
    }
    drop(flood);
    drop(client);
    node.stop().await.unwrap();
}
