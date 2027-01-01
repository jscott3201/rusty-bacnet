//! The application port's feed: what the stack has no room for stays in the
//! router's queue, a stopped port lets go of that queue, and the port
//! follows the router's limits (#2070). Which role of a node takes an APDU
//! is tested in `bacnet-endpoint-core` (#3191).

use bacnet_npdu::NpduLimits;
use bacnet_transport::port::TransportPort;
use bacnet_types::error::{Error, Lifecycle};
use tokio::time::{Duration, advance, timeout};

use super::super::RouterOptions;
use super::super::priority_harness::*;
use super::QUEUE;
use crate::layer::{AdmissionReceiver, NetworkLayer, ReceivedApdu};

/// With a stack that takes nothing, the feed stops taking from the
/// router's queue, which keeps its accounting and fills. Once the stack
/// takes them, every APDU comes up, in order.
#[tokio::test(start_paused = true)]
async fn with_no_room_the_routers_queue_holds() {
    let options = RouterOptions::new().track_admission();
    let (mut router, apdus, peers): (_, AdmissionReceiver<ReceivedApdu>, _) =
        start_any(2, options).await;
    let counters = apdus.counters();
    let mut port = router.application_port(apdus);
    let mut stack = port.start().await.unwrap();
    let sent = QUEUE as u8 + 3;
    for invoke_id in 0..sent {
        receive(&peers[0], vec![1, 0, 0x20, invoke_id, 0x0F], 0).await;
    }
    advance(Duration::from_secs(1)).await;
    // The port holds QUEUE; the rest wait in the router's queue, counted.
    tokio::task::yield_now().await;
    assert_eq!(counters.snapshot().current_depth, 3);
    for invoke_id in 0..sent {
        let up = timeout(Duration::from_secs(1), stack.recv()).await;
        let up = up.expect("an NPDU").expect("open");
        assert_eq!(&up.npdu[6..], [0x20, invoke_id, 0x0F]);
    }
    assert_eq!(counters.snapshot().current_depth, 0);
    router.stop().await.unwrap();
}

/// A stopped port keeps nothing of the router's: its queue ends, the
/// router's receiver goes, so a later APDU is dropped as closed instead of
/// waiting for a stack that is gone, and it doesn't start again. The router
/// runs on. The same for a port stopped before it started.
#[tokio::test]
async fn a_stopped_port_lets_the_routers_queue_go() {
    for started in [true, false] {
        let options = RouterOptions::new().track_admission();
        let (mut router, apdus, peers): (_, AdmissionReceiver<ReceivedApdu>, _) =
            start_any(2, options).await;
        let counters = apdus.counters();
        let mut port = router.application_port(apdus);
        if started {
            let mut stack = port.start().await.unwrap();
            port.stop().await.unwrap();
            let ended = timeout(Duration::from_secs(5), stack.recv()).await;
            assert!(ended.expect("the port's queue ends").is_none());
        } else {
            port.stop().await.unwrap();
        }
        assert!(matches!(
            port.start().await,
            Err(Error::State(Lifecycle::Closed, _))
        ));
        receive(&peers[0], vec![1, 0, 0x10, 0x08], 0).await;
        let dropped = async {
            while counters.snapshot().closed_drops == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        timeout(Duration::from_secs(5), dropped)
            .await
            .expect("dropped as closed");
        assert_eq!(counters.snapshot().current_depth, 0);
        router.stop().await.unwrap();
    }
}

/// A stack on the port gets, with each APDU, the network of the router port
/// it came in on (#3379), beside its source: the sender's own network, which
/// can lie behind another router.
#[tokio::test(start_paused = true)]
async fn each_apdu_comes_up_with_the_network_it_came_in_on() {
    let (mut router, apdus, peers): (_, AdmissionReceiver<ReceivedApdu>, _) =
        start_any(2, RouterOptions::new().track_admission()).await;
    let port = router.application_port(apdus);
    let networks = port.attached_networks().to_vec();
    let mut layer = NetworkLayer::new(port);
    let mut stack = layer.start().await.unwrap();
    // A Who-Is, and one of station 0x33 on network 5, which a router relayed.
    let local = vec![1, 0, 0x10, 0x08];
    let relayed = vec![1, 0x08, 0, 5, 1, 0x33, 0x10, 0x08];
    for (peer, network) in peers.iter().zip(&networks) {
        for (npdu, source) in [(&local, *network), (&relayed, 5)] {
            receive(peer, npdu.clone(), 0).await;
            let up = timeout(Duration::from_secs(1), stack.recv()).await;
            let up = up.expect("an APDU").expect("open");
            assert_eq!(up.ingress_network, Some(*network));
            assert_eq!(up.source_network.unwrap().network, source);
            assert_eq!(up.provenance.ingress_network(), Some(*network));
        }
    }
    layer.stop().await.unwrap();
    router.stop().await.unwrap();
}

/// A tracked layer on the port gives each station a quota of its own: one
/// MAC on two networks is two stations. The seventeenth APDU from one is
/// dropped, and the other still gets its sixteen in.
#[tokio::test(start_paused = true)]
async fn one_mac_on_two_networks_has_a_quota_on_each() {
    const QUOTA: u8 = 16;
    let (mut router, apdus, peers) = start(2).await;
    let port = router.application_port(apdus);
    let networks = port.attached_networks().to_vec();
    let mut layer = NetworkLayer::new(port);
    let mut stack = layer.start_with_admission().await.unwrap();
    let counters = stack.counters();
    for (peer, drops) in peers.iter().zip([1, 2]) {
        for invoke_id in 0..=QUOTA {
            receive(peer, vec![1, 0, 0x20, invoke_id, 0x0F], 0).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(counters.snapshot().fairness_drops, drops);
    }
    for network in networks {
        for invoke_id in 0..QUOTA {
            let up = stack.try_recv().unwrap();
            assert_eq!(up.ingress_network, Some(network));
            assert_eq!(up.source_mac[..], [7]);
            assert_eq!(up.apdu[1], invoke_id);
        }
    }
    assert!(stack.try_recv().is_err());
    layer.stop().await.unwrap();
    router.stop().await.unwrap();
}

/// The port follows the router ports' limits, capped when it is given a
/// cap, and publishes each change once started; its receive capacity stays
/// as it was made.
#[tokio::test]
async fn the_port_follows_the_routers_limits() {
    let standard = NpduLimits::both(1497);
    let small = NpduLimits::both(501);
    for (cap, whole, capacity) in [
        (None, standard, 1476),
        (Some(1000), NpduLimits::both(1000), 979),
    ] {
        let (mut router, apdus, _peers) = start(2).await;
        let mut port = router.application_port(apdus);
        if let Some(cap) = cap {
            port = port.with_max_npdu(NpduLimits::both(cap));
        }
        let mut changes = port.max_npdu_changes().unwrap();
        let _stack = port.start().await.unwrap();
        assert_eq!(port.max_npdu(), whole);

        // Port 1 falls to 501, then recovers: the cap holds.
        for (limits, reported) in [(small, small), (standard, whole)] {
            router
                .shared
                .set_port_limits(bacnet_router_core::PortId(1), limits);
            assert_eq!(port.max_npdu(), reported);
            assert_eq!(port.local_receive_apdu_capacity(), capacity);
            timeout(Duration::from_secs(1), changes.changed())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(*changes.borrow_and_update(), reported);
        }
        router
            .shared
            .set_port_limits(bacnet_router_core::PortId(1), small);
        assert_eq!(port.egress_apdu_limit(), 480);
        router.stop().await.unwrap();
    }
}
