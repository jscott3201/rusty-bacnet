//! The first minutes of a watch at random: some objects never answer,
//! wherever their points stand, and a few requests are lost besides, at any
//! poll interval. The device answers which instance it is, so the points
//! behind the silent ones have their first values within a time that is no
//! matter of the interval, and one taken for silent by mistake is asked
//! again soon.
//!
//! Each point starts by itself here, as it reads state texts. Those that
//! share a request are in [`together`](super::together).

use std::collections::BTreeSet;
use std::ops::Range;

use super::super::super::test_lab::bv;
use super::super::texts;
use super::*;

const SEEDS: Range<u64> = 0..60;

/// Those of the first 600 that found a poll between two lost starts to make
/// the second as long as the first.
const FOUND: [Run; 3] = [(124, 0), (130, 0), (453, 0)];

/// How long until the points that answer have their first values.
fn within(
    case: &Case,
    dead: &BTreeSet<u32>,
    every: Duration,
    lost: usize,
    subscribes: bool,
) -> Duration {
    // A silent object's start is asked in full, and then alone; behind
    // another's, once each, until one is answered.
    let full = case.budget + case.one;
    let takes = |input: &u32| match dead.contains(&(input - 1)) {
        true => 2 * case.one,
        false => full,
    };
    let mut within = dead.iter().map(takes).sum::<Duration>() + 2 * TICK;
    if dead.contains(&1) {
        // Nothing of the device's was heard before it.
        within += case.first() - case.budget;
    }
    // The next waits for a poll if one as long would not be over by then:
    // for less than that, and than what is left of the interval.
    let wait = |takes: Duration| takes.min(every.saturating_sub(takes));
    let mut waits: Vec<Duration> = dead.iter().map(|input| wait(takes(input))).collect();
    waits.sort_unstable();
    for (poll, wait) in (1..).zip(waits.into_iter().rev()) {
        if within + full < every * poll {
            break;
        }
        within += wait;
    }
    if lost > 0 {
        // The device may count as silent, each question to it be lost, and
        // each probe between go to a silent object: a wait of 10, 20, 40 or
        // 60 seconds for each. A point taken for silent is asked again after
        // 10.
        let probe = |n: u32| {
            let wait = MINUTE.min(EVERY * (1 << n.min(3)));
            wait + if n % 4 == 3 { case.budget } else { case.one }
        };
        within += (0..2 * lost as u32).map(probe).sum::<Duration>();
        within += 2 * EVERY + case.one * 8;
        if subscribes {
            // A subscription that is lost leaves its point to the next poll,
            // or to the next attempt to subscribe.
            within += every.min(5 * MINUTE);
        }
    }
    within
}

async fn run((seed, _): Run) {
    // Not the runs the same seeds make elsewhere.
    let mut rng = Rng::new(seed, 0xF125_7000_0000);
    let (timeout, retries, _) = REQUESTS[rng.below(LOCAL)];
    let requests = (timeout, retries, place(seed, FOUND.contains(&(seed, 0))));
    let inputs = 3 + rng.below(14);
    let every = EVERY * [1, 6, 30, 90][rng.below(4)];
    let mut dead: BTreeSet<u32> = BTreeSet::new();
    let front = rng.chance(60);
    for n in 0..rng.below(inputs.min(9)) {
        let any = rng.below(inputs);
        dead.insert(1 + u32::try_from(if front { n } else { any }).unwrap());
    }
    let subscribed = [0, 0, inputs, 1 + rng.below(inputs)][rng.below(4)];
    let options = WatchOptions {
        subscribe: subscribed > 0,
        max_subscriptions: (subscribed > 0).then_some(subscribed),
        poll_every: every,
        ..texts()
    };
    let points = u32::try_from(inputs).unwrap();
    let mut case = Case::start(points, options, requests).await;
    case.lab.rest();
    let manner = Manner {
        name: match rng.chance(75) {
            true => Name::Answered,
            false => Name::Refused {
                polls: rng.chance(50),
            },
        },
        late: Duration::ZERO,
        above: None,
        question: false,
    };
    manner.set(&case);
    let tries = usize::from(requests.1) + 1;
    let answered = rng.below(3 * inputs);
    let lost = [0, 1, 1 + rng.below(tries + 2)][rng.below(3)];
    case.lab.silent(|silent| {
        silent.objects = dead.iter().map(|input| bv(*input)).collect();
        silent.then = [vec![false; answered], vec![true; lost]].concat().into();
    });
    let what = format!(
        "first seed {seed}: {requests:?}, {subscribed} of {inputs} subscribed, every {every:?}, \
         {manner:?}, dead {dead:?}, {lost} lost after {answered}"
    );
    println!("{what}");
    let leases = case.watch_texts(1..=points);
    let healthy: Vec<&Lease> = leases
        .iter()
        .zip(1..)
        .filter(|(_, input)| !dead.contains(input))
        .map(|(lease, _)| lease)
        .collect();
    let from = Instant::now();
    let states = || -> Vec<_> {
        let snapshots = leases.iter().map(Lease::snapshot);
        snapshots.map(|s| (s.state, s.source, s.why)).collect()
    };
    let within = within(&case, &dead, every, lost, subscribed > 0);
    let mut waiting = healthy.clone();
    while !waiting.is_empty() {
        waiting.retain(|lease| !super::super::is_live(lease));
        assert!(
            from.elapsed() <= within,
            "{what}: {within:?}: {:?}",
            states()
        );
        if lost == 0 {
            let silent = case.lab.hub.inner.registry.turns.silent_since();
            assert_eq!(silent, None, "{what}: it answers all the while");
        }
        none_live_in_silence(&case.lab.hub, &leases.iter().collect::<Vec<_>>(), &what);
        tokio::time::sleep(TICK).await;
    }
    case.lab.silent(|silent| {
        silent.objects.clear();
        silent.then.clear();
    });
    drop((healthy, waiting));
    drop(leases);
    settle().await;
    case.lab.stop().await;
}

#[test]
fn points_behind_silent_ones_have_their_first_values_soon() {
    passes(runs(&FOUND, SEEDS, 0), run);
}
