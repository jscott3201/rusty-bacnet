//! The hosted router passes the #1698 hardening options through to its
//! engine: next-hop rejects and duplicate global-broadcast suppression.

use bacnet_npdu::Mac;
use bacnet_router_core::PortId;
use bacnet_router_core::table::Reachability;
use bacnet_test_support::spin_until;

use super::priority_harness::*;
use super::{Duplicates, RouterOptions};

/// A Who-Is to every network.
const GLOBAL_WHO_IS: [u8; 8] = [1, 0x20, 0xFF, 0xFF, 0, 255, 0x10, 0x08];

#[tokio::test]
async fn a_repeated_global_broadcast_is_dropped_when_asked() {
    let options = RouterOptions::new().duplicates(Duplicates::DEFAULT);
    let (mut router, mut apdus, mut peers) = start_with(2, options).await;
    receive(&peers[0], GLOBAL_WHO_IS.to_vec(), 0).await;
    let relayed = sending(&mut peers[1]).await;
    assert_eq!(relayed.to, None);
    relayed.complete.send(Ok(())).unwrap();
    assert_eq!(apdus.recv().await.unwrap().apdu.as_ref(), [0x10, 0x08]);
    receive(&peers[0], GLOBAL_WHO_IS.to_vec(), 0).await;
    spin_until("one duplicate drop counted", async || {
        router.counters().duplicate_drops == 1
    })
    .await;
    assert!(peers[1].sent.try_recv().is_err(), "not relayed again");
    assert!(apdus.try_recv().is_err(), "not delivered again");
    router.stop().await.unwrap();
}

#[tokio::test]
async fn by_default_a_repeat_goes_through() {
    let (mut router, mut apdus, mut peers) = start(2).await;
    for _ in 0..2 {
        receive(&peers[0], GLOBAL_WHO_IS.to_vec(), 0).await;
        sending(&mut peers[1]).await.complete.send(Ok(())).unwrap();
        assert_eq!(apdus.recv().await.unwrap().apdu.as_ref(), [0x10, 0x08]);
    }
    assert_eq!(router.counters().duplicate_drops, 0);
    router.stop().await.unwrap();
}

/// A global Who-Is whose SNET and SADR name the router on port 1 (network
/// 2000, MAC 2), arriving on port 0: its own, come back round a loop
/// (#2021). Dropped with no option set, and counted in the totals.
#[tokio::test]
async fn the_routers_own_global_broadcast_coming_back_is_dropped() {
    let own = vec![1, 0x28, 0xFF, 0xFF, 0, 0x07, 0xD0, 1, 2, 255, 0x10, 0x08];
    let (mut router, mut apdus, mut peers) = start(2).await;
    receive(&peers[0], own.clone(), 0).await;
    receive(&peers[0], own, 0).await;
    spin_until("two own-source drops counted", async || {
        router.counters().own_source_drops == 2
    })
    .await;
    assert!(peers[1].sent.try_recv().is_err(), "not relayed");
    assert!(apdus.try_recv().is_err(), "not delivered");
    router.stop().await.unwrap();
}

/// Network 3000 learned through node 7 on port 1, then a reject naming it
/// from node 7 on port 0: another router than its next.
async fn off_path_reject(options: RouterOptions) -> (Option<Reachability>, u64) {
    let (mut router, _apdus, peers) = start_with(2, options).await;
    let now = router.now();
    assert!(
        router
            .table()
            .add_learned(3000, PortId(1), Mac::from_array([7]), now)
    );
    let reject = vec![1, 0x80, 0x03, 1, 0x0B, 0xB8];
    receive(&peers[0], reject, 0).await;
    spin_until("the reject applied", async || {
        let unreachable = router
            .table()
            .lookup(3000)
            .is_some_and(|route| route.reachability() == Reachability::Unreachable);
        unreachable || router.counters().not_next_hop > 0
    })
    .await;
    let reachability = router
        .table()
        .lookup(3000)
        .map(|route| route.reachability());
    let counted = router.counters().not_next_hop;
    router.stop().await.unwrap();
    (reachability, counted)
}

#[tokio::test]
async fn next_hop_rejects_leave_an_off_path_route_alone_when_asked() {
    assert_eq!(
        off_path_reject(RouterOptions::new().next_hop_rejects()).await,
        (Some(Reachability::Reachable), 1)
    );
    assert_eq!(
        off_path_reject(RouterOptions::new()).await,
        (Some(Reachability::Unreachable), 0)
    );
}

/// An answer from node 7 on port 0 (network 1000) for node 9 on that same
/// network, claiming device 5 on network 2000, which is port 1's: the
/// forged answer of #2837. The router doesn't send it back out of port 0,
/// and counts it in the totals. The same answer claiming network 4000,
/// which the table lacks, is relayed back as before; it goes after the
/// two forged ones through the same port's queue, so once it is out they
/// have been dropped.
#[tokio::test]
async fn an_answer_claiming_a_network_behind_another_port_is_not_relayed_back() {
    let forged = vec![
        1, 0x28, 0x03, 0xE8, 1, 9, 0x07, 0xD0, 1, 5, 255, 0x20, 1, 0x0C,
    ];
    let unknown = vec![
        1, 0x28, 0x03, 0xE8, 1, 9, 0x0F, 0xA0, 1, 5, 255, 0x20, 1, 0x0C,
    ];
    let (mut router, _apdus, mut peers) = start(2).await;
    receive(&peers[0], forged.clone(), 0).await;
    receive(&peers[0], forged, 0).await;
    receive(&peers[0], unknown, 0).await;
    let relayed = sending(&mut peers[0]).await;
    assert_eq!(relayed.to.as_deref(), Some(&[9][..]));
    // No DNET now; SNET 4000 and SADR 5 kept.
    assert_eq!(&relayed.npdu[..7], &[1, 0x08, 0x0F, 0xA0, 1, 5, 0x20]);
    relayed.complete.send(Ok(())).unwrap();
    spin_until("two drops in the totals", async || {
        router.counters().source_behind_other_port_drops == 2
    })
    .await;
    assert!(peers[0].sent.try_recv().is_err(), "nothing else sent back");
    assert!(peers[1].sent.try_recv().is_err(), "nothing sent on");
    router.stop().await.unwrap();
}
