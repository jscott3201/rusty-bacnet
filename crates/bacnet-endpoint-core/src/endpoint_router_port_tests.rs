//! The two seats on a router's application port (#3191). The port hands up
//! everything the router delivers through one short queue, which both roles
//! depend on: a server that stops reading must not keep an answer from the
//! client, and each role leases its invoke IDs from the one pool, so no
//! answer is ambiguous between them.
use super::*;
use crate::coordinator::{
    CanonicalPeer, LeaseMetadata, OutboundTransactionCoordinator, TerminalPolicy,
};
use crate::seat::SeatRoles;
use bacnet_network::router::{BACnetRouter, RouterOptions, RouterPort};
use bacnet_types::enums::ConfirmedServiceChoice;

/// The station on network 1 that asks and answers.
const PEER: [u8; 1] = [0x11];
/// More rounds than the port, the seats and the router's own queue hold
/// between them, at four frames a round.
const ROUNDS: usize = 100;

const WHO_IS: &[u8] = &[0x10, 0x08];
const READ_PROPERTY: &[u8] = &[0x00, 0x05, 0x21, 0x0c];
const EVENT_NOTIFICATION: &[u8] = &[0x00, 0x05, 0x23, 0x02];

/// The server never reads. What was the server's is dropped and counted,
/// and the port's queue moves on to the client's answer each time.
#[tokio::test]
async fn a_server_that_stops_reading_keeps_no_answer_from_the_client() {
    let (near, mut link) = test_transport();
    let (far, mut far_link) = test_transport();
    let ports = vec![RouterPort::new(near, 1), RouterPort::new(far, 2)];
    let started = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    let (mut router, port, _) = started.into_application_port();
    let mut endpoint = EndpointIngress::new(port, 4);
    let _ingress = endpoint.start().await.unwrap();
    let coordinator = Arc::new(OutboundTransactionCoordinator::new());
    let mut client = endpoint
        .client_seat(Arc::clone(&coordinator), SeatRoles::new(true), 8)
        .unwrap();
    // Held, and never read.
    let _server = endpoint.server_seat(Arc::clone(&coordinator)).unwrap();

    // Every answer on the port names its station by network, so the lease
    // does too.
    let peer = CanonicalPeer::routed(1, &PEER);
    let asked = coordinator
        .reserve(LeaseMetadata::requester(
            peer.clone(),
            ConfirmedServiceChoice::READ_PROPERTY,
            TerminalPolicy::EitherAck,
        ))
        .unwrap();
    let notified = coordinator
        .reserve(LeaseMetadata::notification(
            peer,
            ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION,
        ))
        .unwrap();
    assert_ne!(asked.invoke_id(), notified.invoke_id());

    let answer = [0x20, asked.invoke_id(), 0x0c];
    for round in 0..ROUNDS {
        for apdu in [WHO_IS, READ_PROPERTY, EVENT_NOTIFICATION, &answer] {
            inject(&link, apdu).await;
        }
        // The client gets its copies and its answer, the server's full seat
        // or not.
        for expected in [WHO_IS, EVENT_NOTIFICATION, &answer] {
            let heard = receive(&mut client.0.apdus).await;
            assert_eq!(heard.apdu.as_ref(), expected, "round {round}");
        }
    }
    let (heard, served) = (
        endpoint.client_seat_counters(),
        endpoint.server_seat_counters(),
    );
    assert_eq!((heard.apdus, heard.full_drops), (3 * ROUNDS as u64, 0));
    // The server's seat took what it had room for; the rest was dropped and
    // counted, never handed to the client in its place.
    assert_eq!(served.apdus + served.full_drops, 3 * ROUNDS as u64);
    assert!(served.apdus <= 4, "{served:?}");
    // Nor does the port or the router answer for it: nothing was sent on
    // either network.
    for link in [&mut link, &mut far_link] {
        assert!(link.sent.try_recv().is_err());
    }

    endpoint.stop().await.unwrap();
    router.stop().await.unwrap();
}
