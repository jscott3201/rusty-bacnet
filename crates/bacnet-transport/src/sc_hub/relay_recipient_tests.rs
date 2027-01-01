//! Who a relayed message reaches (#2919): a unicast goes to the one client
//! its destination names, found by lookup, and a broadcast to every client
//! but its sender. The barriers show that no other client got anything.
use super::deadline_capacity_tests::CountedHub;
use super::deadline_test_support::*;
use super::shutdown_blocked_tests::ControlledPeer;
use super::unknown_transit_tests::{barrier, raw, recv, send, stopped};
use super::*;
use crate::sc_frame::BROADCAST_VMAC;

/// The BVLC functions the hub relays by destination: an Encapsulated-NPDU
/// through the dispatch loop, and a Proprietary-Message through the opaque
/// relay.
const RELAYED: [u8; 2] = [0x01, 0x0C];

async fn site(tls: &TestTls) -> (CountedHub, [ControlledPeer; 4]) {
    let hub = CountedHub::start(tls, ScHubHandshakeTimeouts::default()).await;
    let mut peers = Vec::new();
    for id in 0x42..=0x45 {
        let mut peer = ControlledPeer::open(tls, &hub).await;
        peer.connect(id).await;
        peers.push(peer);
    }
    let Ok(peers) = peers.try_into() else {
        unreachable!("four peers were opened")
    };
    (hub, peers)
}

/// A relayed body: an NPDU with no routing, or a vendor identifier and one
/// proprietary function octet.
fn body(function: u8) -> &'static [u8] {
    if function == 0x01 {
        &[1, 0, 0x10, 0x08]
    } else {
        &[0x03, 0xE7, 0x01]
    }
}

#[tokio::test]
async fn unicast_reaches_only_the_client_its_destination_names() {
    for function in RELAYED {
        let tls = TestTls::new();
        let (mut hub, [mut source, mut first, mut target, mut last]) = site(&tls).await;
        send(
            &mut source,
            raw(function, 7, None, Some([0x44; 6]), 0, body(function)),
        )
        .await;
        assert_eq!(
            recv(&mut target).await,
            raw(function, 7, Some([0x42; 6]), None, 0, body(function)),
            "function {function:#04x}"
        );
        // Nothing went to the clients on either side of the target in the
        // registry, or back to the source.
        for peer in [&mut source, &mut first, &mut last, &mut target] {
            barrier(peer).await;
        }
        assert_eq!(
            hub.hub.status().await.outcomes,
            ScHubOutcomeCounts::default()
        );

        // A destination no client holds reaches nobody and is counted.
        send(
            &mut source,
            raw(function, 8, None, Some([0x77; 6]), 0, body(function)),
        )
        .await;
        for peer in [&mut source, &mut first, &mut target, &mut last] {
            barrier(peer).await;
        }
        assert_eq!(
            hub.hub.status().await.outcomes,
            ScHubOutcomeCounts {
                unicast_no_target: 1,
                ..ScHubOutcomeCounts::default()
            },
            "function {function:#04x}"
        );
        stopped(&mut hub).await;
    }
}

#[tokio::test]
async fn broadcast_reaches_every_client_but_its_sender() {
    for function in RELAYED {
        let tls = TestTls::new();
        let (mut hub, [mut source, mut first, mut second, mut third]) = site(&tls).await;
        send(
            &mut source,
            raw(function, 9, None, Some(BROADCAST_VMAC), 0, body(function)),
        )
        .await;
        let expected = raw(
            function,
            9,
            Some([0x42; 6]),
            Some(BROADCAST_VMAC),
            0,
            body(function),
        );
        for peer in [&mut first, &mut second, &mut third] {
            assert_eq!(recv(peer).await, expected, "function {function:#04x}");
        }
        // Once each, and nothing back to the sender.
        for peer in [&mut source, &mut first, &mut second, &mut third] {
            barrier(peer).await;
        }
        assert_eq!(
            hub.hub.status().await.outcomes,
            ScHubOutcomeCounts::default()
        );
        stopped(&mut hub).await;
    }
}

/// An NPDU addressed to its own sender comes back to it; the hub has never
/// refused that for an Encapsulated-NPDU, as it does for the opaque families.
#[tokio::test]
async fn an_npdu_to_its_own_sender_comes_back_and_a_proprietary_message_does_not() {
    let tls = TestTls::new();
    let (mut hub, [mut source, mut first, mut second, mut third]) = site(&tls).await;
    send(&mut source, raw(0x01, 3, None, Some([0x42; 6]), 0, body(1))).await;
    assert_eq!(
        recv(&mut source).await,
        raw(0x01, 3, Some([0x42; 6]), None, 0, body(1))
    );
    send(
        &mut source,
        raw(0x0C, 4, None, Some([0x42; 6]), 0, body(0x0C)),
    )
    .await;
    for peer in [&mut source, &mut first, &mut second, &mut third] {
        barrier(peer).await;
    }
    assert_eq!(
        hub.hub.status().await.outcomes,
        ScHubOutcomeCounts::default()
    );
    stopped(&mut hub).await;
}
