//! Answers that prove nothing of the device they come from, and what is told
//! of the network while another one is there.

use super::super::PointOptions;
use super::super::hub::Source;
use super::super::test_lab::ai;
use super::bench::{Site, World, point, point_of};
use super::subscribed::{is_subscribe, live};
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

/// A point whose subscription had no answer is polled, and unconfirmed while
/// the device doesn't say which it is. It has its reason again with the next
/// proof, but not if it was given another meanwhile: here another point has
/// the only subscription.
#[tokio::test(start_paused = true)]
async fn a_reason_given_since_stands_after_the_proof() {
    let capped = WatchOptions {
        max_subscriptions: Some(1),
        ..options()
    };
    let quiet = Unit::new(N).with(|unit| unit.notifies = false);
    let bench = Bench::start(vec![quiet], Some(N), capped).await;
    bench.meets(|world: &mut World, asks| {
        world.turn.unheard = is_subscribe(asks);
        true
    });
    let mut seen = Seen::of(&bench, 1);
    seen.after(15).await;
    let why = |seen: &Seen| seen.leases[0].snapshot().why;
    let is_unanswered = |seen: &Seen| matches!(why(seen), Some(Why::NoAnswer(_)));
    assert!(seen.all_live() && is_unanswered(&seen), "{:?}", seen.told());
    let unclear = |unclear| bench.world(|world| world.unit(N).unclear = unclear);
    unclear(true);
    seen.after(12).await;
    assert_eq!(why(&seen), Some(Why::Unconfirmed));
    unclear(false);
    seen.after(12).await;
    assert!(seen.all_live() && is_unanswered(&seen), "{:?}", seen.told());
    unclear(true);
    seen.after(12).await;
    assert_eq!(why(&seen), Some(Why::Unconfirmed));
    bench.meets(|_, _| true);
    let first = PointOptions::default().with_priority(1);
    let first = bench.hub.watch_all(vec![(point(2), first)]).unwrap();
    seen.after(1).await;
    unclear(false);
    seen.after(30).await;
    assert_eq!(first[0].snapshot().source, Some(Source::Cov));
    assert!(seen.all_live());
    assert_eq!(why(&seen), Some(Why::Capped));
    drop((seen, first));
    bench.stop().await;
}

/// An unconfirmed point whose next poll fails for another cause has the reason
/// it had before, beside that failure: the device proved to be the point's and
/// left the point out of its answer, or the client couldn't send the poll.
///
/// One whose start had no proof had none. It is unconfirmed for as long as the
/// client can't send, and starts again with the proof.
#[tokio::test(start_paused = true)]
async fn a_poll_that_fails_leaves_no_point_unconfirmed() {
    let unsent = |world: &mut World, _: &Asks| {
        world.turn.unsent = true;
        false
    };
    for omitted in [true, false] {
        let bench = Bench::start(vec![Unit::new(N)], Some(N), polls()).await;
        let mut seen = Seen::of(&bench, 2);
        seen.after(12).await;
        let unclear = |unclear| bench.world(|world| world.unit(N).unclear = unclear);
        for _ in 0..2 {
            assert!(seen.all_live(), "{:?}", seen.told());
            unclear(true);
            seen.after(12).await;
            let unconfirmed = (Phase::Unreachable, Some(Why::Unconfirmed));
            assert_eq!(seen.told(), [unconfirmed.clone(), unconfirmed]);
            unclear(false);
            if omitted {
                bench.world(|world| world.unit(N).omitted = [1, 2].into());
            } else {
                bench.meets(unsent);
            }
            seen.after(12).await;
            let failed = (Phase::Failed, Some(Why::PollOnly));
            assert_eq!(seen.told(), [failed.clone(), failed], "{omitted}");
            bench.world(|world| world.unit(N).omitted.clear());
            bench.meets(|_, _| true);
            seen.after(12).await;
            let live = (Phase::Live, Some(Why::PollOnly));
            assert_eq!(seen.told(), [live.clone(), live], "{omitted}");
        }
        drop(seen);
        bench.stop().await;
    }
    for omitted in [true, false] {
        let unit = Unit::new(N).with(|unit| (unit.unclear, unit.omitted) = (true, [1].into()));
        let bench = Bench::start(vec![unit], Some(N), options()).await;
        let mut seen = Seen::of(&bench, 1);
        seen.after(12).await;
        assert_eq!(
            seen.told(),
            [(Phase::Unreachable, Some(Why::Unconfirmed))],
            "{omitted}"
        );
        if !omitted {
            bench.world(|world| world.unit(N).omitted.clear());
            bench.meets(unsent);
            seen.after(12).await;
            for _ in 0..600 {
                assert_eq!(seen.told(), [(Phase::Failed, Some(Why::Unconfirmed))]);
                seen.after(1).await;
            }
            bench.meets(|_, _| true);
        }
        bench.world(|world| world.unit(N).unclear = false);
        seen.after(12).await;
        assert_eq!(seen.told(), [(Phase::Live, None)], "{omitted}");
        assert_eq!(seen.snapshots()[0].source, Some(Source::Cov));
        drop(seen);
        bench.stop().await;
    }
}
