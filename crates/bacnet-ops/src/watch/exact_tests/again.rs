//! Points that name their device's instance read again on request (#3232):
//! the read has the proof as any poll has, and a silent instance its turn.

use super::beside::{SILENT, gateway, probes, site};
use super::in_turn::answer;
use super::left::is_poll;
use super::subscribed::{RENEWS, is_subscribe, live, live_together, subscribed};
use super::*;
use crate::watch::Watch;

/// A device that sends nothing after a subscription, and whose values stay.
fn quiet() -> Unit {
    Unit::new(N).with(|unit| (unit.notifies, unit.steady) = (false, true))
}

/// A second watch of the points of `leases`, to call for them.
fn called(bench: &Bench, leases: &[Lease]) -> Watch {
    let points = leases.iter().map(|lease| lease.point().clone());
    bench.hub.stream(points).unwrap()
}

/// On a hub that only subscribes, the read is one request with the proof, and
/// each point has its value. From another device none has, and all are given up;
/// a call sends nothing for them then.
#[tokio::test(start_paused = true)]
async fn the_read_carries_the_proof() {
    let units = vec![quiet(), Unit::new(OTHER)];
    let (bench, mut seen) = live(units, 3, options()).await;
    let watch = called(&bench, &seen.leases);
    let from = Instant::now();
    assert_eq!(watch.control().read_again(), Ok(3));
    seen.after(3).await;
    let sent = bench.sent(from);
    assert!(sent.len() == 1 && is_poll(&&sent[0]), "{sent:?}");
    assert!(subscribed(&seen));
    let checks = |seen: &Seen| -> Vec<u64> {
        let snapshots = seen.snapshots().into_iter();
        snapshots.map(|said| said.checks).collect()
    };
    assert_eq!(checks(&seen), [1; 3]);
    bench.world(|world| world.put(Some(OTHER)));
    watch.control().read_again().unwrap();
    seen.after(1).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    assert!(seen.is_clean());
    assert_eq!(checks(&seen), [1; 3], "a refuted proof gives no value");
    // Its next proof is seconds away.
    let from = Instant::now();
    watch.control().read_again().unwrap();
    seen.after(2).await;
    assert_eq!(bench.asked(from), []);
    drop((watch, seen));
    bench.stop().await;
}

/// The proof that is owed for renewals goes with the read, and not alone
/// before it: one request for both.
#[tokio::test(start_paused = true)]
async fn an_owed_proof_goes_with_the_read() {
    for calls in [true, false] {
        let (bench, mut seen) = live_together(vec![quiet()], 2, options()).await;
        let watch = called(&bench, &seen.leases);
        let from = Instant::now();
        while bench.count(from, is_subscribe) == 0 {
            seen.after(1).await;
            assert!(from.elapsed().as_secs() < RENEWS, "no renewal");
        }
        // The proof is due a timeout after the renewal, which is a second.
        let renewed = bench.sent(from)[0].at;
        let due = renewed + Duration::from_secs(1);
        bench.meets(|_, _| true);
        if calls {
            tokio::time::sleep_until(due - Duration::from_millis(1)).await;
            let turn = bench.client.limits().turn(&bench.at()).await.unwrap();
            watch.control().read_again().unwrap();
            tokio::time::sleep(Duration::from_secs(1)).await;
            drop(turn);
        }
        seen.after(20).await;
        let mut sent = bench.sent(renewed);
        sent.retain(|went| !is_subscribe(&went.asks));
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(is_poll(&&sent[0]), calls, "{sent:?}");
        assert!(subscribed(&seen));
        drop((watch, seen));
        bench.stop().await;
    }
}

/// A point that alone was silent is asked alone for a call, with no proof. The
/// answer is no value, so the next poll reads the point for that call.
#[tokio::test(start_paused = true)]
async fn an_answer_without_the_proof_is_read_again() {
    let (bench, mut seen) = live(vec![quiet()], 2, options()).await;
    let watch = called(&bench, &seen.leases);
    let checks = |seen: &Seen| seen.leases[1].snapshot().checks;
    bench.world(|world| world.unit(N).silent = [2].into());
    watch.control().read_again().unwrap();
    seen.after(15).await;
    bench.world(|world| world.unit(N).silent.clear());
    assert_eq!(checks(&seen), 0);
    watch.control().read_again().unwrap();
    seen.after(30).await;
    assert_eq!(checks(&seen), 1);
    assert!(subscribed(&seen));
    drop((watch, seen));
    bench.stop().await;
}

/// Five silent instances at an address, and a call for all of them every
/// second: their probes go one at a time, each no sooner than ten seconds
/// after its last. The one that answers is read all the while.
#[tokio::test(start_paused = true)]
async fn a_silent_instance_waits_for_its_turn() {
    const COUNT: u32 = 5;
    let bench = gateway(site(false)).await;
    let mut seen = Seen::of(&bench, 1);
    let others = (SILENT..SILENT + COUNT).map(|one| bench.watch_of(Some(one), 1).remove(0));
    let others: Vec<Lease> = others.collect();
    seen.after(15).await;
    answer(&bench, BTreeSet::new());
    seen.after(1800).await;
    assert!(seen.all_live() && !others.iter().any(is_live));
    let watch = called(&bench, &others);
    let from = Instant::now();
    for _ in 0..300 {
        watch.control().read_again().unwrap();
        seen.after(1).await;
    }
    let sent = bench.sent(from);
    let mut all = Vec::new();
    for one in SILENT..SILENT + COUNT {
        let mut probes: Vec<Instant> = probes(&sent, one).iter().map(|(at, _)| *at).collect();
        // A round of them takes half a minute.
        assert!((8..=11).contains(&probes.len()), "{one}: {}", probes.len());
        for two in probes.windows(2) {
            assert!(two[1] - two[0] >= Duration::from_secs(10), "{one}");
        }
        all.append(&mut probes);
    }
    all.sort();
    for two in all.windows(2) {
        assert!(two[1] - two[0] >= Duration::from_secs(6), "one at a time");
    }
    assert!(seen.all_live());
    drop((watch, seen, others));
    bench.stop().await;
}
