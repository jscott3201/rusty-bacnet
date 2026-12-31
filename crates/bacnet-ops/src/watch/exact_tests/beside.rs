//! Silent instances beside one that answers at the same address, as behind a
//! gateway: how long the requests of the one wait for the probes of the
//! others, and that those are found again.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::super::hub::Source;
use super::bench::{Site, World};
use super::*;
use crate::watch::test_cases::by_case;

/// The client's APDU timeout, with three retries.
pub(super) const TIMEOUT: Duration = Duration::from_secs(6);

/// How long two polls are apart, the second of which waited for an ordinary
/// probe of a device that needs one attempt, and for one with all four.
pub(super) const ORDINARY: Duration = Duration::from_secs(10 + 6);
pub(super) const LONGEST: Duration = Duration::from_secs(10 + 24);

pub(super) const HOUR: u64 = 3600;

/// The first of the instances that fall silent, and the last there may be.
pub(super) const SILENT: u32 = 801;
const LAST: u32 = 819;

/// The client's own timers, on the local link or behind a router.
pub(super) fn site(routed: bool) -> Site {
    Site {
        routed,
        timeout: TIMEOUT,
        retries: 3,
    }
}

/// A gateway that answers for [`N`] and nineteen more.
pub(super) async fn gateway(site: Site) -> Bench {
    let gateway = Unit::new(N).with(|unit| unit.also = (SILENT..=LAST).collect());
    Bench::start_at(site, vec![gateway], Some(N), polls()).await
}

/// Whether `asks` is for one of the instances from [`SILENT`] on.
pub(super) fn is_for_another(asks: &Asks) -> bool {
    matches!(
        asks,
        Asks::Proof(SILENT..=LAST) | Asks::Batch(Some(SILENT..=LAST), _)
    )
}

/// When each proof of `instance` that went alone went first, and how often it
/// was sent: the client does it again after each timeout.
pub(super) fn probes(sent: &[Went], instance: u32) -> Vec<(Instant, u32)> {
    let mut probes: Vec<(Instant, u32)> = Vec::new();
    let proofs = sent
        .iter()
        .filter(|went| went.asks == Asks::Proof(instance));
    for went in proofs {
        match probes.last_mut() {
            Some((first, times)) if went.at == *first + TIMEOUT * *times => *times += 1,
            _ => probes.push((went.at, 1)),
        }
    }
    probes
}

/// When those were that had all attempts, in seconds since `from`.
pub(super) fn longest(probes: &[(Instant, u32)], from: Instant) -> Vec<u64> {
    let longest = probes.iter().filter(|(_, times)| *times == 4);
    longest.map(|(at, _)| (*at - from).as_secs()).collect()
}

/// The times between two polls of [`N`], but for those of the usual ten
/// seconds and less.
pub(super) fn gaps(sent: &[Went]) -> Vec<Duration> {
    let polls = sent
        .iter()
        .filter(|went| matches!(&went.asks, Asks::Batch(Some(N), rows) if !rows.is_empty()));
    let polls: Vec<Instant> = polls.map(|went| went.at).collect();
    let gaps = polls.windows(2).map(|two| two[1] - two[0]);
    gaps.filter(|gap| *gap > Duration::from_secs(10)).collect()
}

/// `silent` instances fall silent beside one that answers, at `site`. For
/// three hours from there, each ordinary probe is sent once and holds a poll
/// up for one timeout, and each instance has one with all attempts an hour.
async fn an_hourly_one_is_longer(site: Site, silent: u32) {
    let bench = gateway(site).await;
    let mut seen = Seen::of(&bench, 3);
    let silent = SILENT..SILENT + silent;
    let others = silent.clone().map(|one| bench.watch_of(Some(one), 1));
    let others: Vec<_> = others.collect();
    seen.after(15).await;
    assert!(seen.all_live() && others.iter().flatten().all(is_live));
    bench.meets(|_, asks| !is_for_another(asks));
    let start = Instant::now();
    // Each has a poll left, with all attempts. On the local link those go
    // in one turn.
    seen.after(600).await;
    assert!(!others.iter().flatten().any(is_live));
    let from = Instant::now();
    seen.after(3 * HOUR + 600).await;
    assert!(seen.all_live() && seen.is_clean());
    let sent = bench.sent(from);
    let what = format!("{site:?}, {silent:?}");
    let count = silent.len();
    for one in silent {
        let probes = probes(&sent, one);
        assert!(probes.len() > 100, "{what}: {}", probes.len());
        let long = longest(&probes, start);
        match site.retries {
            0 => assert_eq!(long, [] as [u64; 0], "{what}"),
            _ => {
                assert_eq!(long.len(), 3, "{what}: {long:?}");
                let mut apart = long.windows(2).map(|two| two[1] - two[0]);
                // Its turn comes later, behind a router by some minutes.
                assert!(
                    apart.all(|apart| (HOUR..HOUR + 300).contains(&apart)),
                    "{what}: {long:?}"
                );
            }
        }
        let ordinary = probes.iter().filter(|(_, times)| *times != 1).count();
        assert_eq!(ordinary, long.len(), "{what}: {probes:?}");
    }
    let gaps = gaps(&sent);
    assert!(!gaps.is_empty(), "{what}");
    assert!(gaps.iter().all(|gap| *gap <= LONGEST), "{what}: {gaps:?}");
    let long = gaps.iter().filter(|gap| **gap > ORDINARY).count();
    let most = if site.retries == 0 { 0 } else { 3 * count };
    assert!(long <= most, "{what}: {gaps:?}");
    drop((seen, others));
    bench.stop().await;
}

#[tokio::test(start_paused = true)]
async fn one_probe_an_hour_is_longer_on_the_local_link() {
    for silent in [1, 4] {
        an_hourly_one_is_longer(site(false), silent).await;
    }
}

async fn one_probe_an_hour_is_longer_behind_a_router(silent: u32) {
    an_hourly_one_is_longer(site(true), silent).await;
}

/// How many are silent.
const SOME: [u32; 2] = [1, 4];

by_case!(one_probe_an_hour_is_longer_behind_a_router in SOME: one, four);

/// The same where the one that answers has subscriptions beside points that
/// are polled, and so do `silent` others, with `inputs` points each, that fall
/// silent after `fall` seconds more: nothing but the longer probes holds its
/// polls up for more than a timeout, for `seconds` from an hour after that. By
/// then the renewals of the others are over. Whether the device `notifies`
/// after a subscription, naming its instance, or doesn't, no proof goes alone,
/// as the next poll is never further than one request.
async fn subscriptions_cost_no_more(
    silent: u32,
    inputs: u32,
    notifies: bool,
    fall: u64,
    seconds: u64,
) {
    let gateway = Unit::new(N).with(|unit| {
        unit.also = (SILENT..=LAST).collect();
        (unit.notifies, unit.steady) = (notifies, !notifies);
    });
    let bench = Bench::start_at(
        site(false),
        vec![gateway],
        Some(N),
        WatchOptions {
            max_subscriptions: Some(5),
            ..options()
        },
    )
    .await;
    let mut whose = BTreeMap::new();
    let mut watch = |instance, inputs| {
        let leases = bench.watch_of(Some(instance), inputs);
        whose.extend(leases.iter().map(|lease| (lease.shared.process, instance)));
        leases
    };
    let live = watch(N, 8);
    let others: Vec<_> = (SILENT..SILENT + silent)
        .flat_map(|one| watch(one, inputs))
        .collect();
    let is_gone = Arc::new(AtomicBool::new(false));
    let gone = is_gone.clone();
    bench.meets(move |world, asks| {
        let of = match asks {
            Asks::Subscribe(process) | Asks::Cancel(process) => whose[process],
            asks if is_for_another(asks) => SILENT,
            _ => N,
        };
        world.unit(N).sender = of;
        of == N || !gone.load(Ordering::Relaxed)
    });
    after(fall).await;
    let is_subscribed = |lease: &&Lease| lease.snapshot().source == Some(Source::Cov);
    assert_eq!(live.iter().filter(is_subscribed).count(), 5);
    assert!(others.iter().all(|lease| is_subscribed(&lease)));
    is_gone.store(true, Ordering::Relaxed);
    after(HOUR).await;
    assert!(live.iter().all(is_live) && !others.iter().any(is_live));
    let from = Instant::now();
    after(seconds).await;
    assert!(live.iter().all(is_live));
    let sent = bench.sent(from);
    assert!(!sent.iter().any(|went| went.asks == Asks::Proof(N)));
    let gaps = gaps(&sent);
    assert!(gaps.iter().all(|gap| *gap <= LONGEST), "{gaps:?}");
    let long = gaps.iter().filter(|gap| **gap > ORDINARY).count();
    let hourly = seconds.div_ceil(HOUR) as usize * silent as usize;
    assert!((1..=hourly).contains(&long), "{gaps:?}");
    drop((live, others));
    bench.stop().await;
}

#[tokio::test(start_paused = true)]
async fn subscriptions_cost_the_polls_no_more() {
    subscriptions_cost_no_more(4, 5, true, 80, 2 * HOUR).await;
}

/// A device that sends nothing after a subscription. A proof that went alone
/// ahead of the next poll cost that a second one of the longer probes. Those
/// come in a row an hour after the others fell silent. So it shows within a
/// quarter of an hour from there, but not for each moment of the fall: with
/// this one two polls were 48 s apart, and with the next 54 s.
#[tokio::test(start_paused = true)]
async fn nor_do_they_without_notifications_with_a_fall_at_50() {
    subscriptions_cost_no_more(12, 1, false, 50, HOUR / 4).await;
}

#[tokio::test(start_paused = true)]
async fn nor_do_they_without_notifications_with_a_fall_at_190() {
    subscriptions_cost_no_more(12, 1, false, 190, HOUR / 4).await;
}

async fn without_retries_no_probe_is_longer(routed: bool) {
    let site = Site {
        retries: 0,
        ..site(routed)
    };
    an_hourly_one_is_longer(site, 4).await;
}

const ROUTED: [bool; 2] = [false, true];

by_case!(without_retries_no_probe_is_longer in ROUTED: on_the_local_link, behind_a_router);

/// An instance that never answered has a probe with all attempts at the start,
/// after the first request for its points, and then one an hour.
#[tokio::test(start_paused = true)]
async fn one_that_never_answered_has_a_longer_probe_at_the_start() {
    for routed in [false, true] {
        let bench = gateway(site(routed)).await;
        let mut seen = Seen::of(&bench, 3);
        seen.after(15).await;
        bench.meets(|_, asks| !is_for_another(asks));
        let from = Instant::now();
        let other = bench.watch_of(Some(SILENT), 3);
        seen.after(2 * HOUR).await;
        let sent = bench.sent(from);
        let long = longest(&probes(&sent, SILENT), from);
        let [start, hour] = long[..] else {
            panic!("routed {routed}: {long:?}");
        };
        assert!(start < 60 && hour - start >= HOUR, "{long:?}");
        let gaps = gaps(&sent);
        assert!(gaps.iter().all(|gap| *gap <= LONGEST), "{gaps:?}");
        drop((seen, other));
        bench.stop().await;
    }
}

/// An instance that answers after nine seconds since it was silent is found
/// within an hour, by the longer probe. It needs two attempts from there: so
/// its ordinary probes have two after the next silence, and find it at once.
/// Those of the instances beside it aren't sent more often for that.
#[tokio::test(start_paused = true)]
async fn one_that_got_slow_is_found_within_the_hour() {
    for routed in [false, true] {
        let bench = gateway(site(routed)).await;
        let mut seen = Seen::of(&bench, 3);
        let slow = bench.watch_of(Some(SILENT), 1).remove(0);
        let other = bench.watch_of(Some(SILENT + 1), 1);
        seen.after(15).await;
        assert!(is_live(&slow) && other.iter().all(is_live));
        let start = Instant::now();
        bench.meets(|_, asks| !is_for_another(asks));
        seen.after(300).await;
        assert!(!is_live(&slow));
        let slowly = |world: &mut World, asks: &Asks| {
            world.turn.late = match asks {
                Asks::Proof(SILENT) | Asks::Batch(Some(SILENT), _) => Duration::from_secs(9),
                _ => Duration::ZERO,
            };
            matches!(
                asks,
                Asks::Proof(..=SILENT) | Asks::Batch(Some(..=SILENT), _)
            )
        };
        bench.meets(slowly);
        seen.after(HOUR - 400).await;
        assert!(!is_live(&slow), "routed {routed}");
        seen.after(200).await;
        assert!(is_live(&slow), "routed {routed}: {:?}", slow.snapshot());
        // Silent again.
        seen.after(300).await;
        bench.meets(|_, asks| !is_for_another(asks));
        seen.after(300).await;
        assert!(!is_live(&slow));
        let from = Instant::now();
        seen.after(600).await;
        let sent = bench.sent(from);
        // The first may have been under way.
        let times = |one| {
            let probes = probes(&sent, one).into_iter().skip(1);
            probes.map(|(_, times)| times)
        };
        assert!(times(SILENT).count() > 5 && times(SILENT).all(|times| times == 2));
        assert!(times(SILENT + 1).count() > 5 && times(SILENT + 1).all(|times| times == 1));
        bench.meets(slowly);
        seen.after(90).await;
        assert!(is_live(&slow), "routed {routed}: {:?}", slow.snapshot());
        assert!(seen.all_live() && start.elapsed() < Duration::from_secs(2 * HOUR));
        drop((seen, slow, other));
        bench.stop().await;
    }
}

/// Alone at its address, an instance has every fourth probe with all attempts.
/// While the points of the address alone are there too it is one an hour.
#[tokio::test(start_paused = true)]
async fn alone_at_its_address_every_fourth_probe_is_longer() {
    for routed in [false, true] {
        let bench = gateway(site(routed)).await;
        bench.meets(|_, asks| !is_for_another(asks));
        let one = bench.watch_of(Some(SILENT), 1);
        after(1500).await;
        let every_fourth = |from| {
            let probes = probes(&bench.sent(from), SILENT);
            let times: Vec<u32> = probes.iter().map(|(_, times)| *times).collect();
            let first = times.iter().position(|times| *times == 4);
            let first = first.unwrap_or_else(|| panic!("{times:?}"));
            assert!(times.len() > 8 && first < 4, "{times:?}");
            for (n, times) in times.iter().enumerate() {
                assert_eq!(*times, if n % 4 == first { 4 } else { 1 });
            }
        };
        // After the first of them, which follows its start.
        after(60).await;
        let from = Instant::now();
        after(1500).await;
        every_fourth(from);
        // The client forgot the way there.
        bench.announce(N);
        let bare = bench.watch_of(None, 1);
        after(120).await;
        let from = Instant::now();
        after(2 * HOUR + 600).await;
        assert!(is_live(&bare[0]), "{routed}: {:?}", bare[0].snapshot());
        let long = longest(&probes(&bench.sent(from), SILENT), from);
        assert_eq!(long.len(), 2, "routed {routed}: {long:?}");
        drop(bare);
        after(120).await;
        let from = Instant::now();
        after(1500).await;
        every_fourth(from);
        drop(one);
        bench.stop().await;
    }
}

/// An announcement at the address brings the probes of all silent instances
/// there forward. They go one at a time, and the polls of the one that answers
/// between them, on the local link too.
#[tokio::test(start_paused = true)]
async fn an_announcement_brings_no_row_of_probes() {
    for routed in [false, true] {
        let bench = gateway(site(routed)).await;
        let mut seen = Seen::of(&bench, 3);
        let others = (SILENT..SILENT + 4).map(|one| bench.watch_of(Some(one), 1));
        let others: Vec<_> = others.collect();
        seen.after(15).await;
        bench.meets(|_, asks| !is_for_another(asks));
        seen.after(600).await;
        for _ in 0..5 {
            // Past the pace of what announcements bring.
            seen.after(311).await;
            let from = Instant::now();
            bench.announce(N);
            seen.after(45).await;
            let sent = bench.sent(from);
            let asked = (SILENT..SILENT + 4).map(|one| probes(&sent, one).len());
            let asked: Vec<usize> = asked.collect();
            // One whose probe is out just then has none for it, and behind a
            // router each waits for longer.
            let probed = asked.iter().filter(|probes| **probes > 0).count();
            assert!(probed >= if routed { 1 } else { 3 }, "{routed}: {asked:?}");
            let gaps = gaps(&sent);
            assert!(
                gaps.iter().all(|gap| *gap <= ORDINARY),
                "routed {routed}: {gaps:?}"
            );
        }
        drop((seen, others));
        bench.stop().await;
    }
}
