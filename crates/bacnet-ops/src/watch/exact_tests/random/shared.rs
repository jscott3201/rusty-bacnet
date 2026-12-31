//! Points of both instances, and at times one of none, at the address of the
//! two devices that take turns (#3234): each instance has its own scheduler
//! there, and the cap counts for each. The devices also come and go between
//! two requests, with a notification or none.
//!
//! | It holds each hub to this |
//! |---|
//! | No value of the other device ever appears. |
//! | A point told of a foreign sender is polled. |
//! | While nothing is lost: the points of the device there are live, and the other's are unreachable. |
//! | A long while after the last fault, as many points of the device there are subscribed as the cap allows, by the snapshot and by what the device holds, if it takes subscriptions, and none else. The others are polled for what is so: the cap, or its refusal. None is for a foreign sender. |

use super::super::super::hub::Source;
use super::super::holds::held;
use super::*;

/// The seeds of the runs in CI.
const SEEDS: Range<u64> = 0..300;

const STREAM: u64 = 0x5EED_0000_0000;

/// How long a clean phase is: until each subscribed point is to be renewed,
/// where the other device may be found. In seconds. It is [`GONE`] with none
/// there.
const CLEAN: usize = 260;

/// How long all may take to settle beyond the wait of a point polled for a
/// foreign sender, which is no longer than the run was until then: such a wait
/// may only have begun, and then the lifetime of a subscription that counts
/// for the cap is over, and the longest wait of the backoff. In seconds.
const SETTLED: usize = 300 + 300 + 100;

/// No room for a subscription for now.
const FULL: Failure = Failure::Error(
    ErrorClass::RESOURCES,
    ErrorCode::NO_SPACE_TO_ADD_LIST_ELEMENT,
);

/// The points of one of the devices.
struct Group {
    instance: u32,
    /// Its device among the units, and one less than the mark of its values.
    unit: usize,
    seen: Seen,
    /// The other device can't say which it is.
    unnamed: bool,
}

impl Group {
    /// Look at each point, as often as it says anything.
    fn look(&mut self, what: &str) {
        self.seen.look();
        let own = u32::try_from(self.unit + 1).unwrap();
        let marks = &self.seen.marks;
        assert!(marks.iter().all(|mark| *mark == own), "{what}: {marks:?}");
        for said in self.seen.snapshots() {
            let foreign = matches!(said.why, Some(Why::ForeignSender { .. }));
            let polled = said.source != Some(Source::Cov);
            assert!(!foreign || polled, "{what}: {said:?}");
        }
    }

    /// Whether its points are live, if its device is the one `there`, and else
    /// unreachable: for that one, if one is.
    fn stands(&self, there: Option<u32>, what: &str) {
        for said in self.seen.snapshots() {
            let (state, why) = (said.state, &said.why);
            if there == Some(self.instance) {
                assert_eq!(state, Phase::Live, "{what}: {why:?}");
                continue;
            }
            assert_eq!(state, Phase::Unreachable, "{what}: {why:?}");
            let named = |found: u32| there == Some(found) && !self.unnamed;
            let replaced = match why {
                // It was asked once which it is, and that may have been lost.
                Some(Why::Replaced { watched, found }) => {
                    *watched == self.instance && found.is_none_or(named)
                }
                _ => false,
            };
            assert!(replaced || there.is_none(), "{what}: {why:?}");
        }
    }

    /// Whether the points of the device there are subscribed as it and the
    /// `cap` allow.
    fn settled(&self, bench: &Bench, (subscribes, cap): (bool, usize), what: &str) {
        let (cov, elsewhere) = bench.world(|world| {
            let mut sent = world.sent.iter();
            let refused = |went: &Went| {
                let other = went.to.is_some_and(|to| to != self.instance);
                let is_new = matches!(went.asks, Asks::Subscribe(_));
                other && is_new && !went.lost && !went.accepted
            };
            (world.units[self.unit].cov, sent.any(refused))
        });
        let snapshots = self.seen.snapshots();
        let told: Vec<_> = snapshots
            .iter()
            .map(|said| (said.source, said.why.clone()))
            .collect();
        let mut subscribed = Vec::new();
        for (lease, (source, why)) in self.seen.leases.iter().zip(&told) {
            let is_so = match (source, why) {
                (Some(Source::Cov), None) => {
                    subscribed.push(lease.point().object.instance_number());
                    true
                }
                (Some(Source::Poll), Some(why)) => match why {
                    Why::PollOnly => !subscribes,
                    Why::Capped => cov != Cov::Refuses && cap < told.len(),
                    // The other one refused it, and this one gave the proof
                    // that went for that.
                    Why::Refused(_) => cov == Cov::Refuses || elsewhere,
                    Why::Full(_) | Why::Lapsed(_) => cov == Cov::Full,
                    _ => false,
                },
                _ => false,
            };
            assert!(is_so, "{what}: {cov:?}: {told:?}");
        }
        let mut whys = told.iter();
        let refused = whys.any(|(_, why)| matches!(why, Some(Why::Refused(_))));
        let most = match subscribes && cov == Cov::Takes && !refused {
            true => cap.min(told.len()),
            false => 0,
        };
        assert_eq!(subscribed.len(), most, "{what}: {told:?}");
        let mut holds = held(bench, self.unit);
        holds.retain(|input| tens(*input) == tens(self.input(1)));
        assert_eq!(holds, subscribed, "{what}: what the device holds: {told:?}");
    }

    /// The input that is its point of that number.
    fn input(&self, number: u32) -> u32 {
        10 * u32::try_from(self.unit).unwrap() + number
    }
}

fn tens(input: u32) -> u32 {
    input / 10
}

async fn run((seed, last): Run) {
    let mut rng = Rng::new(seed, STREAM);
    let kind = Kind::drawn(&mut rng);
    let mut units = kind.units(&mut rng);
    // One is there for a moment, and tells of a subscription both hold.
    let visits = rng.chance(50);
    if visits {
        for unit in &mut units {
            (unit.cov, unit.notifies) = (Cov::Takes, true);
        }
    }
    let unnamed = [units[1].unnamed, units[0].unnamed];
    let max_subscriptions = [None, None, Some(1), Some(2)][rng.below(4)];
    let options = WatchOptions {
        max_subscriptions,
        ..kind.options(&mut rng)
    };
    for unit in &mut units {
        // A check read finds no change that nothing told of.
        unit.steady = options.check_every.is_some();
    }
    let allowed = (options.subscribe, max_subscriptions.unwrap_or(usize::MAX));
    let said = [Some(N), Some(OTHER), None][rng.below(3)];
    let bench = Bench::start(units, said, options).await;
    bench.world(|world| world.unseen.insert(OTHER, false));
    let mut groups = [(N, 0), (OTHER, 1)].map(|(instance, unit)| {
        let mut group = Group {
            instance,
            unit,
            seen: Seen::new(Vec::new()),
            unnamed: unnamed[unit],
        };
        let points = (1..=3).map(|number| point_of(Some(instance), ai(group.input(number))));
        let leases = points.map(|point| bench.hub.watch(point).unwrap());
        group.seen = Seen::new(leases.collect());
        group
    });
    let bare = rng.chance(30).then(|| point_of(None, ai(21)));
    let _bare = bare.map(|point| bench.hub.watch(point).unwrap());
    let start = Instant::now();
    for phase in 0..=last {
        let what = format!("seed {seed}, {kind:?}, phase {phase}");
        let clean = phase % 2 == 1;
        let (noise, who) = begin(&bench, kind, clean, &mut rng);
        let what = format!("{what}, {who:?} is there");
        let mut meets = Rng::new(seed, STREAM + 1 + phase as u64);
        bench.meets(move |world, asks| {
            let goes = noise.meets(world, &mut meets);
            if matches!(asks, Asks::Subscribe(_)) && world.turn.fails.is_some() {
                // A point that is refused for another reason isn't subscribed
                // again.
                world.turn.fails = Some(FULL);
            }
            goes
        });
        if rng.chance(40) {
            bench.announce([N, OTHER][rng.below(2)]);
        }
        let settles = clean && phase == last;
        // As long as it all took until now, and what comes on top.
        let elapsed = usize::try_from(start.elapsed().as_secs()).unwrap();
        let (looks, every) = match (clean, settles) {
            (false, _) => (4 * (1 + rng.below(300)), 250),
            (true, false) if who.is_none() => (4 * GONE, 250),
            (true, false) => (4 * CLEAN, 250),
            (true, true) => ((elapsed + SETTLED) / 2, 2_000),
        };
        for look in 0..looks {
            tokio::time::sleep(Duration::from_millis(every)).await;
            if !clean && visits && rng.chance(1) {
                let there = bench.world(|world| {
                    let there = world.there;
                    put(world, &mut rng);
                    there
                });
                bench.notify();
                if rng.chance(70) {
                    bench.world(|world| world.there = there);
                }
            }
            if rng.chance(2) && bench.world(|world| world.there_is(|unit| unit.notifies)) {
                bench.notify();
            }
            for group in groups.iter_mut().filter(|_| look % 4 == 0) {
                group.look(&what);
            }
        }
        for group in groups.iter().filter(|_| clean) {
            group.stands(who, &what);
            if settles && who == Some(group.instance) {
                group.settled(&bench, allowed, &what);
            }
        }
    }
    drop((groups, _bare));
    bench.world(|world| world.put(None));
    bench.stop().await;
}

/// Each twentieth run from the one of number `first`, to share the time: on a
/// slow Windows runner of CI a fourth of them took over the two minutes that a
/// test has there.
fn both_are_watched(first: usize) {
    passes(runs(&[], SEEDS, PHASES).skip(first).step_by(20), run);
}

#[test]
fn both_instances_are_watched_at_random_1() {
    both_are_watched(0);
}

#[test]
fn both_instances_are_watched_at_random_2() {
    both_are_watched(1);
}

#[test]
fn both_instances_are_watched_at_random_3() {
    both_are_watched(2);
}

#[test]
fn both_instances_are_watched_at_random_4() {
    both_are_watched(3);
}

#[test]
fn both_instances_are_watched_at_random_5() {
    both_are_watched(4);
}

#[test]
fn both_instances_are_watched_at_random_6() {
    both_are_watched(5);
}

#[test]
fn both_instances_are_watched_at_random_7() {
    both_are_watched(6);
}

#[test]
fn both_instances_are_watched_at_random_8() {
    both_are_watched(7);
}

#[test]
fn both_instances_are_watched_at_random_9() {
    both_are_watched(8);
}

#[test]
fn both_instances_are_watched_at_random_10() {
    both_are_watched(9);
}

#[test]
fn both_instances_are_watched_at_random_11() {
    both_are_watched(10);
}

#[test]
fn both_instances_are_watched_at_random_12() {
    both_are_watched(11);
}

#[test]
fn both_instances_are_watched_at_random_13() {
    both_are_watched(12);
}

#[test]
fn both_instances_are_watched_at_random_14() {
    both_are_watched(13);
}

#[test]
fn both_instances_are_watched_at_random_15() {
    both_are_watched(14);
}

#[test]
fn both_instances_are_watched_at_random_16() {
    both_are_watched(15);
}

#[test]
fn both_instances_are_watched_at_random_17() {
    both_are_watched(16);
}

#[test]
fn both_instances_are_watched_at_random_18() {
    both_are_watched(17);
}

#[test]
fn both_instances_are_watched_at_random_19() {
    both_are_watched(18);
}

#[test]
fn both_instances_are_watched_at_random_20() {
    both_are_watched(19);
}
