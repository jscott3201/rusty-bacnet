//! One device on two seats (#2617): a segmented answer no lease holds is
//! the client's to abort, and the node's DeviceCommunicationControl state,
//! which the seated server sets and every seated client follows.
use std::sync::Mutex;

use super::*;
use crate::coordinator::{
    CanonicalPeer, LeaseMetadata, OutboundTransactionCoordinator, TerminalPolicy,
};
use crate::host::InitiationGate;
use crate::seat::SeatRoles;
use bacnet_types::enums::ConfirmedServiceChoice;

/// A segmented Complex-ACK's first segment, a Segment-ACK and an Abort the
/// answering side sent, and an unsegmented Complex-ACK, none of which any
/// lease holds.
const SEGMENTED_ANSWER: &[u8] = &[0x3c, 201, 0x00, 0x04, 0x0c, 0xc4];
const SERVER_SEGMENT_ACK: &[u8] = &[0x41, 202, 0x00, 0x01];
const SERVER_ABORT: &[u8] = &[0x71, 203, 0x00];
const UNSEGMENTED_ANSWER: &[u8] = &[0x30, 204, 0x0c, 0xc4];

async fn started(capacity: usize) -> (EndpointIngress<TestTransport>, IngressReceivers, Link) {
    let (transport, link) = test_transport();
    let mut endpoint = EndpointIngress::new(transport, capacity);
    let ingress = endpoint.start().await.unwrap();
    (endpoint, ingress, link)
}

/// Clause 5.4.4.1: in its idle state the client aborts a segmented answer
/// and a server's Segment-ACK it has no transaction for, so each goes to the
/// client seat whether or not a server is seated. What it would only drop,
/// a server's Abort or an unsegmented answer, stays with the endpoint, which
/// counts it.
#[tokio::test]
async fn a_segmented_answer_no_lease_holds_is_the_clients() {
    for with_server in [false, true] {
        let (endpoint, mut ingress, link) = started(8).await;
        let coordinator = Arc::new(OutboundTransactionCoordinator::new());
        let mut client = endpoint
            .client_seat(Arc::clone(&coordinator), SeatRoles::new(true), 8)
            .unwrap();
        let mut server = with_server.then(|| endpoint.server_seat(coordinator).unwrap());
        for apdu in [SEGMENTED_ANSWER, SERVER_SEGMENT_ACK] {
            inject(&link, apdu).await;
            assert_eq!(receive(&mut client.0.apdus).await.apdu.as_ref(), apdu);
        }
        for apdu in [SERVER_ABORT, UNSEGMENTED_ANSWER] {
            inject(&link, apdu).await;
            assert_eq!(
                receive(&mut ingress.terminal_or_segment)
                    .await
                    .apdu
                    .as_ref(),
                apdu
            );
        }
        assert!(client.0.apdus.try_recv().is_err());
        if let Some(server) = server.as_mut() {
            assert!(server.0.apdus.try_recv().is_err(), "the server takes none");
        }
        assert!(ingress.terminal_or_segment.try_recv().is_err());
    }
}

/// A flood of stray segmented answers takes at most half of the client's
/// seat, so the answer to the client's own request still gets in, and what
/// the flood could not place is counted (#2635).
#[tokio::test]
async fn stray_answers_leave_room_for_the_clients_own() {
    let (endpoint, _ingress, link) = started(8).await;
    let coordinator = Arc::new(OutboundTransactionCoordinator::new());
    let mut client = endpoint
        .client_seat(Arc::clone(&coordinator), SeatRoles::new(true), 8)
        .unwrap();
    let lease = coordinator
        .reserve(LeaseMetadata::requester(
            CanonicalPeer::direct(&[0x11]),
            ConfirmedServiceChoice::READ_PROPERTY,
            TerminalPolicy::EitherAck,
        ))
        .unwrap();
    for invoke_id in 100..108 {
        inject(&link, &[0x3c, invoke_id, 0x00, 0x04, 0x0c, 0xc4]).await;
    }
    let answer = [0x30, lease.invoke_id(), 0x0c, 0xc4];
    inject(&link, &answer).await;

    // Four strays fill the half a copy may take; the other four are
    // dropped, and the client's own answer finds the room they left.
    let mut taken = Vec::new();
    for _ in 0..5 {
        taken.push(receive(&mut client.0.apdus).await.apdu);
    }
    assert!(client.0.apdus.try_recv().is_err());
    assert_eq!(taken[4].as_ref(), answer);
    let counters = endpoint.client_seat_counters();
    assert_eq!((counters.apdus, counters.full_drops), (5, 4));
}

/// `apdu` as router `from` relays it, with SNET `snet` and SADR `sadr`.
fn relayed(from: &[u8], snet: u16, sadr: &[u8], apdu: &[u8]) -> ReceivedNpdu {
    let npdu = Npdu {
        source: Some(NpduAddress {
            network: snet,
            mac_address: MacAddr::from_slice(sadr),
        }),
        payload: Bytes::copy_from_slice(apdu),
        ..Npdu::default()
    };
    let mut buffer = BytesMut::new();
    encode_npdu(&mut buffer, &npdu).unwrap();
    let mut received = received_npdu(apdu);
    received.npdu = buffer.freeze();
    received.source_mac = MacAddr::from_slice(from);
    received
}

/// Eight answers the client would only refuse, then the client's own:
/// four of them fill the half of the seat a copy may take, the other four
/// are dropped and counted, and the client's own answer finds the room
/// they left (#2837), as it does behind stray answers (#2635).
async fn refused_answers_leave_room(
    endpoint: &EndpointIngress<TestTransport>,
    mut client: crate::seat::ClientSeat<TestTransport>,
    link: &Link,
    refused: impl Fn() -> ReceivedNpdu,
    own: ReceivedNpdu,
) {
    for _ in 0..8 {
        link.sender.send(refused()).await.unwrap();
    }
    let answer = own.npdu.clone();
    link.sender.send(own).await.unwrap();
    let mut taken = Vec::new();
    for _ in 0..5 {
        taken.push(receive(&mut client.0.apdus).await);
    }
    assert!(client.0.apdus.try_recv().is_err());
    assert!(answer.ends_with(&taken[4].apdu));
    assert!(
        taken[..4]
            .iter()
            .all(|refused| refused.source_network.is_some())
    );
    let counters = endpoint.client_seat_counters();
    assert_eq!((counters.apdus, counters.full_drops), (5, 4));
}

/// An answer relayed with this network's number for a request the client
/// sent straight to the station, which admission refuses (#2831), takes
/// only the stray share of the client's seat.
#[tokio::test]
async fn relayed_answers_the_client_refuses_leave_room_for_its_own() {
    let (endpoint, ingress, link) = started(8).await;
    ingress
        .link
        .egress
        .local_network_number()
        .publish(bacnet_types::network_number::NetworkNumber::configured(300).unwrap());
    let coordinator = Arc::new(OutboundTransactionCoordinator::new());
    let client = endpoint
        .client_seat(Arc::clone(&coordinator), SeatRoles::new(true), 8)
        .unwrap();
    let lease = coordinator
        .reserve(LeaseMetadata::requester(
            CanonicalPeer::direct(&[0x11]),
            ConfirmedServiceChoice::READ_PROPERTY,
            TerminalPolicy::EitherAck,
        ))
        .unwrap();
    let answer = [0x30, lease.invoke_id(), 0x0c, 0xc4];
    let refused = || relayed(&[0x22], 300, &[0x11], &answer);
    refused_answers_leave_room(&endpoint, client, &link, refused, received_npdu(&answer)).await;
}

/// A routed answer from another station than the router the request went
/// through, which admission refuses (#2831), takes only the stray share of
/// the client's seat.
#[tokio::test]
async fn off_path_routed_answers_leave_room_for_the_clients_own() {
    let (endpoint, _ingress, link) = started(8).await;
    let coordinator = Arc::new(OutboundTransactionCoordinator::new());
    let client = endpoint
        .client_seat(Arc::clone(&coordinator), SeatRoles::new(true), 8)
        .unwrap();
    let lease = coordinator
        .reserve(LeaseMetadata::requester(
            CanonicalPeer::routed(7, &[0x05]),
            ConfirmedServiceChoice::READ_PROPERTY,
            TerminalPolicy::EitherAck,
        ))
        .unwrap();
    coordinator.route_through(lease, Some(&[0x10])).unwrap();
    let answer = [0x30, lease.invoke_id(), 0x0c, 0xc4];
    let forged = || relayed(&[0x66], 7, &[0x05], &answer);
    let own = relayed(&[0x10], 7, &[0x05], &answer);
    refused_answers_leave_room(&endpoint, client, &link, forged, own).await;
}

/// Every state a gate was told, in order.
#[derive(Default)]
struct Told(Mutex<Vec<bool>>);

impl InitiationGate for Told {
    fn restrict(&self, restricted: bool) {
        self.0.lock().unwrap().push(restricted);
    }
}

impl Told {
    fn seen(&self) -> Vec<bool> {
        self.0.lock().unwrap().clone()
    }
}

fn follow(dcc: &crate::host::NodeDcc) -> Arc<Told> {
    let told = Arc::new(Told::default());
    let gate: std::sync::Weak<dyn InitiationGate> = Arc::downgrade(&told) as _;
    dcc.follow(gate);
    told
}

#[tokio::test]
async fn the_seated_server_sets_the_node_state_every_client_follows() {
    let (endpoint, _ingress, _link) = started(8).await;
    let coordinator = Arc::new(OutboundTransactionCoordinator::new());
    let client = endpoint
        .client_seat(Arc::clone(&coordinator), SeatRoles::new(true), 8)
        .unwrap();
    let server = endpoint.server_seat(Arc::clone(&coordinator)).unwrap();
    let early = follow(&client.0.dcc);

    server.0.dcc.set(true);
    assert!(client.0.dcc.is_restricted());
    // One that follows once it is in force starts restricted.
    let late = follow(&client.0.dcc);
    // Only a change is passed on.
    server.0.dcc.set(true);
    server.0.dcc.set(false);
    assert_eq!(early.seen(), [true, false]);
    assert_eq!(late.seen(), [true, false]);

    // A gate that is gone is let go.
    drop(late);
    server.0.dcc.set(true);
    assert_eq!(early.seen(), [true, false, true]);
}

/// The server's stop or drop enables the node again, as a restart would,
/// and a server seated since can't be overruled by one that went before.
#[tokio::test]
async fn the_node_state_ends_with_its_server() {
    let (endpoint, _ingress, _link) = started(8).await;
    let coordinator = Arc::new(OutboundTransactionCoordinator::new());
    let node = endpoint.node_dcc().unwrap();
    let told = follow(&node);

    let first = endpoint.server_seat(Arc::clone(&coordinator)).unwrap();
    first.0.dcc.set(true);
    first.0.dcc.release();
    assert!(!node.is_restricted());
    assert_eq!(told.seen(), [true, false]);

    // A dropped seat frees its place; its hold, kept elsewhere, is stale.
    let crate::host::ServerSeatParts {
        dcc: stale, apdus, ..
    } = first.into_parts();
    drop(apdus);
    let second = endpoint.server_seat(Arc::clone(&coordinator)).unwrap();
    second.0.dcc.set(true);
    stale.set(false);
    drop(stale);
    assert!(node.is_restricted(), "only the newest server sets it");
    drop(second);
    assert!(!node.is_restricted());
    assert_eq!(told.seen(), [true, false, true, false]);
}
