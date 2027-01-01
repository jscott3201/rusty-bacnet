//! What the devices at an address hold, beside what the points say: another
//! device may have accepted what the hub takes for the right one's, and the
//! cap on the subscriptions counts for each instance, not for the address.

use super::super::sample::Via;
use super::super::test_lab::ai;
use super::bench::{World, point_of};
use super::subscribed::{is_subscribe, live_together, subscribed};
use super::*;

/// The inputs the unit of that index holds a subscription of now, in order.
pub(super) fn held(bench: &Bench, unit: usize) -> Vec<u32> {
    let now = Instant::now();
    let held: BTreeSet<u32> = bench.world(|world| {
        let held = world.held.iter();
        let held = held.filter(|((of, _), (_, until))| *of == unit && *until > now);
        held.map(|(_, (object, _))| object.instance_number())
            .collect()
    });
    held.into_iter().collect()
}

/// Another device accepts the renewals and is gone before the proof that goes
/// for them, which the right one gives: that holds nothing until the next
/// renewal, though its points are subscribed. A value that changes in that
/// time comes with the next check read. The second one finds that nothing
/// tells of changes: the points are polled then, and subscribed again.
#[tokio::test(start_paused = true)]
async fn a_change_the_device_tells_nobody_of_comes_with_the_next_check() {
    const CHECK: u64 = 10;
    for later in [2, 30, 100] {
        let units = both().into_iter();
        let units = units.map(|unit| unit.with(|unit| unit.steady = true));
        let checked = WatchOptions {
            check_every: Some(Duration::from_secs(CHECK)),
            ..options()
        };
        let (bench, mut seen) = live_together(units.collect(), 3, checked).await;
        bench.world(|world| world.unit(OTHER).notifies = false);
        let mut renewals = 0;
        bench.meets(move |world: &mut World, asks| {
            renewals += u32::from(is_subscribe(asks));
            let away = is_subscribe(asks) && renewals <= 3;
            world.put(Some(if away { OTHER } else { N }));
            true
        });
        // Until what the right one held is over.
        seen.after(300).await;
        assert_eq!((held(&bench, 0), held(&bench, 1)), (vec![], vec![1, 2, 3]));
        seen.after(later).await;
        assert!(subscribed(&seen), "{:?}", seen.told());
        let before = seen.snapshots();
        bench.world(|world| world.count += 1);
        seen.after(CHECK + 1).await;
        for (before, now) in before.iter().zip(seen.snapshots()) {
            assert_ne!(before.rows, now.rows, "{later}: {now:?}");
            assert_eq!(now.via, Some(Via::Check));
        }
        seen.after(CHECK).await;
        let told = seen.told();
        assert!(told.iter().all(|(_, why)| *why == Some(Why::Silent)));
        assert_eq!(held(&bench, 0), [] as [u32; 0]);
        seen.after(320).await;
        assert!(subscribed(&seen), "{:?}", seen.told());
        assert_eq!(held(&bench, 0), [1, 2, 3]);
        assert!(seen.is_clean());
        drop(seen);
        bench.stop().await;
    }
}

/// The subscriptions a hub lets each instance have here.
const CAP: usize = 2;

/// Watch four points by each of `instances`, or by none, while the devices of
/// `there` are there in turn, each for so many seconds, and the hub polls
/// every so many seconds. How many subscriptions
/// one device held at the most, how many the last holds, and for how many
/// seconds one held more than [`CAP`]. No instance has more than that anywhere.
async fn holds(
    units: Vec<Unit>,
    instances: &[Option<u32>],
    (there, poll_every): (&[(u32, u64)], u64),
) -> (usize, usize, u64) {
    let capped = WatchOptions {
        max_subscriptions: Some(CAP),
        poll_every: Duration::from_secs(poll_every),
        ..options()
    };
    let bench = Bench::start(units, None, capped).await;
    bench.renews_together();
    // Ten numbers for each, so an input says by which it is watched.
    let points = (0..).zip(instances).flat_map(|(tens, instance)| {
        (1..=4).map(move |input| point_of(*instance, ai(10 * tens + input)))
    });
    let points = points.map(|point| bench.hub.watch(point).unwrap());
    let mut seen = Seen::new(points.collect());
    let (mut most, mut last, mut over) = (0, 0, 0);
    for (who, seconds) in there {
        bench.world(|world| world.put(Some(*who)));
        for _ in 0..*seconds {
            seen.after(1).await;
            let held = [0, 1].map(|unit| held(&bench, unit));
            for inputs in &held {
                for of in inputs.chunk_by(|one, next| one / 10 == next / 10) {
                    assert!(of.len() <= CAP, "{inputs:?}");
                }
            }
            most = held.iter().map(Vec::len).fold(most, usize::max);
            over += u64::from(held.iter().any(|inputs| inputs.len() > CAP));
            last = held[usize::from(*who == OTHER)].len();
        }
    }
    drop(seen);
    bench.stop().await;
    (most, last, over)
}

/// The cap counts for each instance, and apart for the points that name none,
/// so one device may hold more than that in three ways: it is watched both
/// ways, it answers for several instances, or it took another's renewals over
/// just before it was found. Those are over with their lifetime.
///
/// Of each scheduler's renewals that are due as the devices are exchanged one
/// goes to the other device if a poll is due too: that has its turn after one
/// renewal (#3241), and finds it. Else both go.
#[tokio::test(start_paused = true)]
async fn a_device_may_hold_more_than_the_cap_in_three_ways() {
    const POLLS: u64 = 10;
    let long = (&[(N, 600)][..], POLLS);
    // Its notifications would name one of them alone.
    let gateway = Unit::new(N).with(|unit| {
        unit.also = BTreeSet::from([OTHER, 801]);
        unit.notifies = false;
    });
    let (most, last, _) = holds(both(), &[Some(N), None], long).await;
    assert_eq!((most, last), (2 * CAP, 2 * CAP));
    let several = [Some(N), Some(OTHER), Some(801)];
    let (most, last, _) = holds(vec![gateway], &several, long).await;
    assert_eq!((most, last), (3 * CAP, 3 * CAP));
    // Exchanged just before the renewals.
    let exchanged = [(N, 235), (OTHER, 600)];
    let two = [Some(N), Some(OTHER)];
    for (every, renewed) in [(POLLS, 1), (50, 2)] {
        let (most, last, over) = holds(both(), &two, (&exchanged, every)).await;
        assert_eq!((most, last), (CAP + renewed, CAP), "{every}");
        assert!((200..=300).contains(&over), "{over}");
    }
    // With points of no instance as well: those are the first device's, and
    // are given up for the other.
    // The question which device is there has its turn after one renewal of
    // theirs too, whether a poll is due or not.
    let all = [Some(N), Some(OTHER), None];
    for (every, renewed) in [(POLLS, 1 + 1), (50, 2 + 1)] {
        let (most, last, over) = holds(both(), &all, (&exchanged, every)).await;
        assert_eq!((most, last), (CAP + renewed, CAP), "{every}");
        // Both devices had more than the cap, up to a lifetime after the
        // renewals at 240 s.
        assert!((500..=540).contains(&over), "{over}");
    }
    // One instance alone is held to it whatever happens.
    let there = [(N, 235), (OTHER, 300), (N, 300), (OTHER, 20), (N, 300)];
    let one = holds(both(), &[Some(N)], (&there, POLLS)).await;
    assert_eq!(one, (CAP, CAP, 0));
}
