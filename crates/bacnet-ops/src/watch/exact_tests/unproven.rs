//! Answers that prove nothing of the device they come from, and what is told
//! of the network while another one is there.

use super::super::test_lab::ai;
use super::bench::{Site, World, point_of};
use super::subscribed::live;
use super::*;

/// The device answers a cancel, and not the proof: that starts nothing. The
/// point that had no proof at its start waits for one.
#[tokio::test(start_paused = true)]
async fn the_answer_to_a_cancel_proves_nothing() {
    let (bench, mut seen) = live(both(), 2, options()).await;
    bench.world(|world| world.unit(N).unclear = true);
    let late = bench.hub.watch(point_of(Some(N), ai(3))).unwrap();
    seen.after(2).await;
    let why = late.snapshot().why;
    assert_eq!(why, Some(Why::Unconfirmed));
    let from = Instant::now();
    drop((seen.leases.remove(0), seen.samples.remove(0)));
    seen.after(2).await;
    let asked = bench.asked(from);
    assert!(matches!(asked[..], [Asks::Cancel(_)]), "{asked:?}");
    assert_eq!(late.snapshot().why, why);
    bench.world(|world| world.unit(N).unclear = false);
    seen.after(12).await;
    assert!(is_live(&late) && seen.all_live());
    drop((seen, late));
    bench.stop().await;
}

/// A larger request is tried once an hour on a device that left one
/// unanswered. Another device that answers it is found by that, and not by
/// the next poll.
#[tokio::test(start_paused = true)]
async fn the_test_of_a_size_finds_another_device() {
    // One point at a time.
    let few = Unit::new(N).with(|unit| (unit.most, unit.drops) = (15, true));
    let bench = Bench::start(vec![few, Unit::new(OTHER)], Some(N), polls()).await;
    let mut seen = Seen::of(&bench, 3);
    seen.after(300).await;
    assert!(seen.all_live(), "{:?}", seen.told());
    let from = Instant::now();
    let larger = |asks: &Asks| matches!(asks, Asks::Batch(_, objects) if objects.len() > 1);
    bench.meets(move |world: &mut World, asks| {
        if larger(asks) {
            world.put(Some(OTHER));
        }
        true
    });
    while bench.count(from, larger) == 0 {
        assert!(from.elapsed() < Duration::from_secs(3700));
        assert!(seen.all_live(), "{:?}", seen.told());
        seen.after(1).await;
    }
    seen.after(1).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    assert!(seen.is_clean());
    drop(seen);
    bench.stop().await;
}

/// Another device on the network answers again: a silent one is probed for
/// that, and not one in whose place another device answers.
#[tokio::test(start_paused = true)]
async fn a_network_that_is_back_brings_no_proof_forward() {
    let site = Site {
        routed: true,
        ..Site::QUICK
    };
    for replaced in [false, true] {
        let bench = Bench::start_at(site, both(), Some(N), polls()).await;
        let mut seen = Seen::of(&bench, 2);
        seen.after(12).await;
        bench.world(|world| world.put(replaced.then_some(OTHER)));
        seen.after(300).await;
        let from = Instant::now();
        for _ in 0..20 {
            let network = bench.at().network();
            bench.client.limits().answers_again(network);
            seen.after(3).await;
        }
        let probes = bench.count(from, Asks::proves);
        match replaced {
            // One a minute.
            true => assert_eq!(probes, 1),
            false => assert!(probes > 10, "{probes}"),
        }
        drop(seen);
        bench.stop().await;
    }
}
