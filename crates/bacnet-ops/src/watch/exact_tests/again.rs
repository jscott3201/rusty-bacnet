//! Points that name their device's instance read again on request (#3232):
//! the read has the proof as any poll has, and a silent instance its turn.

use super::bench::Site;
use super::beside::{SILENT, gateway, probes, site};
use super::in_turn::answer;
use super::left::is_poll;
use super::subscribed::{RENEWS, go_live, is_subscribe, live, live_together, subscribed};
use super::*;
use crate::watch::Watch;
use crate::watch::hub::Backoff;
use crate::watch::test_cases::by_case;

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
/// each point has its value. From another device none has, and all are given up.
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

/// How often each point's state changed.
fn seqs(seen: &Seen) -> Vec<u64> {
    let snapshots = seen.snapshots().into_iter();
    snapshots.map(|said| said.seq).collect()
}

/// Polls, and proofs while another device answers after 10 s, 20 s, 40 s and
/// so on up to an hour.
fn patient() -> WatchOptions {
    WatchOptions {
        poll_backoff: Backoff {
            first: Duration::from_secs(10),
            longest: Duration::from_secs(3600),
        },
        ..options()
    }
}

/// Three points given up for another device at their address, `after` that
/// many seconds, with a watch to call for them.
async fn given_up(after: u64) -> (Bench, Seen, Watch) {
    let (bench, mut seen) = live(vec![quiet(), Unit::new(OTHER)], 3, patient()).await;
    let watch = called(&bench, &seen.leases);
    bench.world(|world| world.put(Some(OTHER)));
    watch.control().read_again().unwrap();
    seen.after(after).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    (bench, seen, watch)
}

/// When a request went at or after `from`, each for the proof.
fn proofs(bench: &Bench, from: Instant) -> Vec<Duration> {
    let sent = bench.sent(from).into_iter();
    let proofs = sent.map(|went| {
        assert_eq!(went.asks, Asks::Proof(N));
        went.at - from
    });
    proofs.collect()
}

/// The right device is back and the next proof far away: ten calls are one
/// proof, and that starts the points again, each with its value.
#[tokio::test(start_paused = true)]
async fn a_call_finds_the_instance_that_is_back() {
    let (bench, mut seen, watch) = given_up(1500).await;
    let from = Instant::now();
    seen.after(300).await;
    assert!(proofs(&bench, from).is_empty(), "none was near");
    bench.world(|world| world.put(Some(N)));
    let from = Instant::now();
    for _ in 0..10 {
        assert_eq!(watch.control().read_again(), Ok(3));
    }
    seen.after(5).await;
    assert_eq!(bench.asked(from)[0], Asks::Proof(N));
    assert_eq!(bench.count(from, |asks| *asks == Asks::Proof(N)), 1);
    assert!(subscribed(&seen) && seen.is_clean(), "{:?}", seen.told());
    drop((watch, seen));
    bench.stop().await;
}

/// It isn't back, and a call comes `every` so many seconds for an hour. Each
/// brings one proof, none within ten seconds of the last; no point has an
/// update; and the hub's own proofs go when they go without the calls.
async fn proofs_go_on(every: u64) {
    let mut own = Vec::new();
    for calls in [false, true] {
        let (bench, mut seen, watch) = given_up(5).await;
        let (from, before) = (Instant::now(), seqs(&seen));
        for _ in 0..3600 / every {
            if calls {
                watch.control().read_again().unwrap();
            }
            seen.after(every).await;
        }
        assert_eq!(seqs(&seen), before);
        let went = proofs(&bench, from);
        if !calls {
            assert!((6..=9).contains(&went.len()), "{went:?}");
            own = went;
        } else {
            let missing = own.iter().filter(|at| !went.contains(at));
            assert_eq!(missing.count(), 0, "{own:?} in {went:?}");
            let called: Vec<_> = went.iter().filter(|at| !own.contains(at)).collect();
            let wanted = 3600 / every.max(10);
            let count = u64::try_from(called.len()).unwrap();
            // One that goes just then serves the calls before it.
            assert!((wanted - 9..=wanted).contains(&count), "{called:?}");
            for two in called.windows(2) {
                assert!(*two[1] - *two[0] >= Duration::from_secs(10), "{called:?}");
            }
        }
        drop((watch, seen));
        bench.stop().await;
    }
}

/// How many seconds apart the calls come.
const EVERY: [u64; 3] = [3, 10, 60];

by_case!(proofs_go_on in EVERY: every_3_s, every_10_s, every_minute);

/// An I-Am brings the proof forward too, and the next wait starts with that,
/// though calls come before and after: only a proof for a call alone leaves
/// the wait.
#[tokio::test(start_paused = true)]
async fn after_an_announcement_the_next_wait_starts() {
    let mut next = Vec::new();
    for calls in [false, true] {
        let (bench, mut seen, watch) = given_up(100).await;
        let from = Instant::now();
        let turn = bench.client.limits().turn(&bench.at()).await.unwrap();
        bench.announce(N);
        seen.after(1).await;
        if calls {
            watch.control().read_again().unwrap();
        }
        drop(turn);
        seen.after(1).await;
        assert_eq!(proofs(&bench, from).len(), 1, "one for both");
        if calls {
            watch.control().read_again().unwrap();
        }
        let from = Instant::now();
        seen.after(400).await;
        let went = proofs(&bench, from);
        assert_eq!(went.len(), 1 + usize::from(calls), "{went:?}");
        next.push(*went.last().unwrap());
        drop((watch, seen));
        bench.stop().await;
    }
    assert_eq!(next[0], next[1]);
}

/// An announcement while the proof for a call waits to go has its own after
/// that, as it would have had without the call.
#[tokio::test(start_paused = true)]
async fn an_announcement_beside_a_call_keeps_its_proof() {
    for announced in [false, true] {
        let (bench, mut seen, watch) = given_up(100).await;
        let from = Instant::now();
        let turn = bench.client.limits().turn(&bench.at()).await.unwrap();
        watch.control().read_again().unwrap();
        seen.after(1).await;
        if announced {
            bench.announce(N);
        }
        seen.after(1).await;
        assert!(proofs(&bench, from).is_empty());
        drop(turn);
        seen.after(2).await;
        let went = proofs(&bench, from);
        assert_eq!(went.len(), 1 + usize::from(announced), "{went:?}");
        drop((watch, seen));
        bench.stop().await;
    }
}

/// Nor does a proof for a call take that of an announcement that waits, as
/// the last one was a moment ago.
#[tokio::test(start_paused = true)]
async fn an_announcement_put_off_goes_on_beside_a_call() {
    let mut next = Vec::new();
    for calls in [false, true] {
        let (bench, mut seen, watch) = given_up(100).await;
        for _ in 0..2 {
            bench.announce(N);
            seen.after(2).await;
        }
        let from = Instant::now();
        if calls {
            watch.control().read_again().unwrap();
        }
        seen.after(90).await;
        let went = proofs(&bench, from);
        assert_eq!(went.len(), 1 + usize::from(calls), "{went:?}");
        next.push(*went.last().unwrap());
        drop((watch, seen));
        bench.stop().await;
    }
    assert_eq!(next[0], next[1]);
}

/// The same with the proof already due and the call there as another job ends:
/// the poll is what is to go next, and takes the proof along.
#[tokio::test(start_paused = true)]
async fn a_proof_and_a_call_that_wait_for_a_job_are_one_request() {
    let (bench, mut seen) = live_together(vec![quiet()], 3, options()).await;
    let from = Instant::now();
    while bench.count(from, is_subscribe) == 0 {
        seen.after(1).await;
        assert!(from.elapsed().as_secs() < RENEWS, "no renewal");
    }
    let renewed = bench.sent(from)[0].at;
    bench.meets(|_, _| true);
    // The cancel of a point that goes has to wait for the device.
    let turn = bench.client.limits().turn(&bench.at()).await.unwrap();
    drop(seen.leases.pop());
    tokio::time::sleep_until(renewed + Duration::from_millis(1300)).await;
    let watch = called(&bench, &seen.leases);
    watch.control().read_again().unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(turn);
    tokio::time::sleep(Duration::from_secs(20)).await;
    let mut sent = bench.sent(renewed);
    sent.retain(|went| !is_subscribe(&went.asks) && !matches!(went.asks, Asks::Cancel(_)));
    assert!(sent.len() == 1 && is_poll(&&sent[0]), "{sent:?}");
    drop((watch, seen));
    bench.stop().await;
}

/// The ten seconds are the instance's, whether it is silent or another device
/// answers in its place: a probe for a call that finds the other is the last
/// for ten seconds too.
#[tokio::test(start_paused = true)]
async fn one_limit_holds_as_a_silent_instance_is_replaced() {
    let units = vec![quiet(), Unit::new(OTHER)];
    let (bench, mut seen) = live(units, 2, patient()).await;
    let watch = called(&bench, &seen.leases);
    bench.world(|world| world.put(None));
    watch.control().read_again().unwrap();
    // The hub's own next probe is more than a minute away.
    seen.after(200).await;
    assert!(!seen.all_replaced(None));
    bench.world(|world| world.put(Some(OTHER)));
    let from = Instant::now();
    for _ in 0..25 {
        watch.control().read_again().unwrap();
        seen.after(1).await;
    }
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    let mut sent = bench.sent(from);
    sent.retain(|went| went.asks == Asks::Proof(N));
    let went: Vec<u64> = sent.iter().map(|went| (went.at - from).as_secs()).collect();
    assert_eq!(went, [0, 10, 20]);
    drop((watch, seen));
    bench.stop().await;
}

/// Whether another device answers for the instance.
const REPLACED: [bool; 2] = [false, true];

/// Two points are dropped while their instance is silent, and calls for the
/// third come each second. Their cancels go to the silent instance in their
/// turns, whatever probe for a call is out then. None goes to another device
/// that is there from then on, for these or for a point dropped later.
async fn cancels_go_beside_calls_unless_replaced(replaced: bool) {
    let units = vec![quiet(), Unit::new(OTHER)];
    // The client's defaults, with which a probe for a call is nearly always out.
    let site = Site {
        timeout: Duration::from_secs(6),
        retries: 3,
        ..Site::QUICK
    };
    let bench = Bench::start_at(site, units, Some(N), options()).await;
    let (bench, mut seen) = go_live(bench, 4).await;
    let watch = called(&bench, &seen.leases[..1]);
    bench.world(|world| world.put(None));
    watch.control().read_again().unwrap();
    seen.after(100).await;
    let from = Instant::now();
    seen.leases.truncate(2);
    seen.samples.truncate(2);
    if replaced {
        bench.world(|world| world.put(Some(OTHER)));
    }
    for second in 0..600 {
        if replaced && second == 60 {
            assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
            seen.leases.truncate(1);
            seen.samples.truncate(1);
        }
        watch.control().read_again().unwrap();
        seen.after(1).await;
    }
    // Each goes four times: by the subscription.
    let sent = bench.asked(from).into_iter();
    let cancels = sent.filter_map(|asks| match asks {
        Asks::Cancel(process) => Some(process),
        _ => None,
    });
    let cancelled = cancels.collect::<BTreeSet<_>>().len();
    assert_eq!(cancelled, if replaced { 0 } else { 2 });
    drop((watch, seen));
    bench.stop().await;
}

by_case!(cancels_go_beside_calls_unless_replaced in REPLACED: silent, another_there);
