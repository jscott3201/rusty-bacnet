//! Two devices that take turns at one address at random (#3234), a phase at a
//! time: they come and go between any two requests, announced or not, and
//! refuse the wildcard instance, ReadPropertyMultiple or subscriptions, or
//! accept what another holds; requests are lost, failed or answered late, and
//! so are notifications. The judge knows nothing of the hub: it reads what
//! went on the link, and what the leases say.
//!
//! | It holds each hub to this |
//! |---|
//! | No value, name, unit or text of the wrong device ever appears. |
//! | The last proof that had a clear answer decides, for all points at once: they are given up if another device gave it, and else none is. |
//! | The instance they say is there is the other device's, or none if it doesn't tell. |
//! | No ReadPropertyMultiple goes without the proof in front. |
//! | Given up, nothing goes for a wait of the backoff but one question which device is there, unless one announced itself. |
//! | The device refuses subscriptions only if one was refused and a proof held after that, before any other. |
//! | While nothing is lost: the right device there, each point is live [`BACK`] later at most. Another there, all are given up after one poll, and subscribed ones after a lifetime less the margin. None there, all are unreachable [`GONE`] later. |

use std::collections::BTreeMap;
use std::ops::Range;

use bacnet_types::enums::{AbortReason, ErrorClass, ErrorCode, ObjectType, RejectReason};

use super::super::hub::Reads;
use super::super::silence_tests::random::{Rng, Run, passes, runs};
use super::super::support::CovSupport;
use super::super::test_lab::{ai, oid};
use super::bench::{Cov, Rpm, Went, World, point_of};
use super::*;
use crate::device::test_bus::failure::Failure;

mod many;
mod shared;

/// The seeds of the runs in CI.
const SEEDS: Range<u64> = 0..1_000;

/// The last phase of a run.
const PHASES: usize = 5;

const STREAM: u64 = 0xE4AC_0000_0000;

/// How long the right device may take to be there for all of its points: the
/// longest wait of the backoff, and a poll.
const BACK: u64 = 75;

/// How long a subscribed point may stay live with no device there: until its
/// renewal goes unanswered. That is due a lifetime less the margin after the
/// last, but waits for three quarters of the margin more where the instance is
/// silent already, and a notification made the point live since (#3241). In
/// seconds.
const GONE: usize = 240 + 45 + 5;

/// A look and an answer at the same time go in any order.
const SLACK: Duration = Duration::from_millis(20);

/// The faults of a phase, each so many times in a hundred requests.
#[derive(Debug, Default)]
struct Noise {
    /// The devices are exchanged just before one.
    swap: usize,
    lost: usize,
    late: usize,
    fails: usize,
    /// The notifications that follow it are lost.
    deaf: usize,
    /// Its answer is, after the device did what it asks.
    unheard: usize,
}

impl Noise {
    fn drawn(rng: &mut Rng) -> Self {
        let mut some = |most: [usize; 4]| most[rng.below(4)];
        Self {
            swap: some([0, 0, 5, 30]),
            lost: some([0, 0, 10, 40]),
            late: some([0, 0, 20, 60]),
            fails: some([0, 0, 5, 20]),
            deaf: some([0, 0, 50, 100]),
            unheard: some([0, 0, 10, 30]),
        }
    }

    /// What becomes of the request that is next; whether it arrives.
    fn meets(&self, world: &mut World, rng: &mut Rng) -> bool {
        if rng.chance(self.swap) {
            put(world, rng);
        }
        if rng.chance(self.late) {
            let late = [130, 370, 610, 870, 1_730][rng.below(5)];
            world.turn.late = Duration::from_millis(late);
        }
        if rng.chance(self.fails) {
            world.turn.fails = Some(match rng.below(6) {
                0 => Failure::Abort(AbortReason::BUFFER_OVERFLOW),
                1 => Failure::Reject(RejectReason::UNRECOGNIZED_SERVICE),
                2 | 3 => Failure::BUSY,
                _ => Failure::Error(ErrorClass::DEVICE, ErrorCode::OTHER),
            });
        }
        world.turn.deaf = rng.chance(self.deaf);
        world.turn.unheard = rng.chance(self.unheard);
        if rng.chance(self.lost) {
            // One time in five the client can't even send it.
            world.turn.unsent = rng.chance(20);
            return false;
        }
        true
    }
}

/// Another device is there than was, or the same: none one time in five. What
/// one holds the other does as well, half of the time. One whose points are
/// watched isn't back where the hub can't see that it was away.
fn put(world: &mut World, rng: &mut Rng) {
    if rng.chance(50) {
        let held = world.held.iter().collect::<Vec<_>>().into_iter();
        let both = held.flat_map(|((_, process), held)| [0, 1].map(|n| ((n, *process), *held)));
        world.held = both.collect();
    }
    let who = [Some(N), Some(N), Some(OTHER), Some(OTHER), None][rng.below(5)];
    if who.is_none_or(|who| world.unseen.get(&who) != Some(&true)) {
        world.put(who);
    }
}

/// What a run is about: one in four each of a kind that chance brings too
/// seldom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The other device accepts the renewals, sends no notification for them,
    /// and nothing else asks: only the proof after a renewal, or a silent
    /// point's turn, finds it.
    Accepts,
    /// It has no subscriptions, and is there just as one goes.
    Refuses,
    Any,
}

impl Kind {
    fn drawn(rng: &mut Rng) -> Self {
        [Self::Accepts, Self::Refuses, Self::Any, Self::Any][rng.below(4)]
    }

    /// The right device, and the other.
    fn units(self, rng: &mut Rng) -> Vec<Unit> {
        let mut units = vec![unit(N, rng), unit(OTHER, rng)];
        match self {
            Self::Accepts => {
                for unit in &mut units {
                    (unit.cov, unit.notifies) = (Cov::Takes, false);
                }
            }
            Self::Refuses => (units[0].cov, units[1].cov) = (Cov::Takes, Cov::Refuses),
            Self::Any => {}
        }
        units
    }

    /// What it watches, and how.
    fn options(self, rng: &mut Rng) -> WatchOptions {
        let checks = rng.chance(40) && self != Self::Accepts;
        WatchOptions {
            subscribe: rng.chance(60) || self != Self::Any,
            check_every: checks.then_some(Duration::from_secs(60)),
            reads: match rng.chance(50) {
                true => Reads::value(),
                false => Reads::points(),
            },
            ..options()
        }
    }

    /// The faults of a phase.
    fn noise(self, rng: &mut Rng) -> Noise {
        let mut noise = Noise::drawn(rng);
        match self {
            Self::Accepts if rng.chance(70) => noise = Noise::default(),
            Self::Refuses => noise.swap = noise.swap.max(10),
            _ => {}
        }
        noise
    }
}

/// Begin a phase, a `clean` one with no fault: its faults, and who is there.
fn begin(bench: &Bench, kind: Kind, clean: bool, rng: &mut Rng) -> (Noise, Option<u32>) {
    let noise = match clean {
        true => Noise::default(),
        false => kind.noise(rng),
    };
    let unclear = !clean && rng.chance(20);
    let who = bench.world(|world| {
        world.unit(N).unclear = unclear;
        world.unit(OTHER).unclear = unclear && rng.chance(50);
        for instance in [N, OTHER] {
            // Each of a few objects may not answer this time.
            let silent = !clean && rng.chance(30);
            let silent = (1..=4).filter(|_| silent && rng.chance(40)).collect();
            world.unit(instance).silent = silent;
        }
        put(world, rng);
        world.there.map(|there| world.units[there].instance)
    });
    (noise, who)
}

/// A device of `instance`.
fn unit(instance: u32, rng: &mut Rng) -> Unit {
    Unit::new(instance).with(|unit| {
        unit.unnamed = rng.chance(30);
        unit.rpm = [Rpm::Takes, Rpm::Takes, Rpm::Refuses, Rpm::AllOrNothing][rng.below(4)];
        unit.most = [usize::MAX, usize::MAX, 12, 5][rng.below(4)];
        unit.drops = rng.chance(40);
        unit.cov = [Cov::Takes, Cov::Takes, Cov::Refuses, Cov::Full][rng.below(4)];
        unit.notifies = rng.chance(60);
    })
}

/// What the link says of the hub.
struct Judge {
    what: String,
    /// The last proof with a clear answer: whether it held, and when.
    word: Option<(bool, Instant)>,
    /// The other device refuses to say which it is.
    unnamed: bool,
    /// Another point there names no instance: what goes for it may look like
    /// a proof, so no request is judged.
    bare: bool,
    /// When a device last announced itself.
    announced: Option<Instant>,
    /// The other device was asked which it is since the word.
    asked: bool,
    /// A subscription was refused since the word, by whoever was there.
    refused: bool,
    /// A proof held after one was: the device may be one that refuses them.
    may_refuse: bool,
    /// The answers yet to come.
    coming: Vec<Went>,
}

impl Judge {
    fn look(&mut self, bench: &Bench, seen: &mut Seen) {
        let now = Instant::now();
        let mut went = std::mem::take(&mut self.coming);
        went.extend(bench.world(|world| std::mem::take(&mut world.sent)));
        for went in went {
            // Later than its request waits, it is nobody's.
            let answered = went
                .answered
                .filter(|at| *at - went.at < Duration::from_secs(1));
            match answered {
                Some(at) if at > now => {
                    self.coming.push(went);
                    continue;
                }
                Some(at) => self.next(&went, went.proof.map(|held| (held, at))),
                None => self.next(&went, None),
            }
        }
        assert!(seen.is_clean(), "{}: {:?}", self.what, seen.marks);
        if self.bare || self.word.is_some_and(|(_, at)| at + SLACK > now) {
            return;
        }
        let given_up = matches!(self.word, Some((false, _)));
        for said in seen.snapshots() {
            let found = match said.why {
                Some(Why::Replaced { watched: N, found }) => Some(found),
                _ => None,
            };
            let (what, word) = (&self.what, self.word);
            let refuses = said.cov == CovSupport::Refused;
            assert!(!refuses || self.may_refuse, "{what}: {said:?}");
            assert_eq!(found.is_some(), given_up, "{what}: {word:?}, {said:?}");
            if let Some(found) = found {
                assert_eq!(said.state, Phase::Unreachable, "{what}: {said:?}");
                assert!(marks(&said.rows).is_empty(), "{what}: {said:?}");
                let named = found.is_none_or(|found| found == OTHER && !self.unnamed);
                assert!(named, "{what}: {said:?}");
            }
        }
    }

    /// A request went, and its answer had that `word`.
    fn next(&mut self, went: &Went, word: Option<(bool, Instant)>) {
        let what = &self.what;
        if !self.bare {
            let proven = !matches!(went.asks, Asks::Batch(proof, _) if proof != Some(N));
            assert!(proven, "{what}: {went:?}");
            if let Some((false, since)) = self.word {
                let wait = Duration::from_secs(10);
                let told = self.announced.is_some_and(|at| at >= since);
                let quiet = !told && went.at + SLACK < since + wait && went.at >= since;
                match went.asks {
                    Asks::Wildcard => {
                        assert!(!self.asked, "{what}: asked twice: {went:?}");
                        self.asked = true;
                        if went.to == Some(N) {
                            // It says that it is back.
                            self.announced = went.answered.or(self.announced);
                        }
                    }
                    _ => assert!(!quiet, "{what}: since {since:?}: {went:?}"),
                }
            }
        }
        let subscribes = matches!(went.asks, Asks::Subscribe(_));
        self.refused |= subscribes && !went.lost && !went.accepted;
        if let Some((held, _)) = word {
            self.may_refuse |= std::mem::take(&mut self.refused) && held;
            self.asked &= !held;
            self.word = word;
        }
    }
}

async fn run((seed, last): Run) {
    let mut rng = Rng::new(seed, STREAM);
    let kind = Kind::drawn(&mut rng);
    let units = kind.units(&mut rng);
    let options = kind.options(&mut rng);
    let (subscribes, checked) = (options.subscribe, options.check_every.is_some());
    let said = [Some(N), Some(OTHER), None][rng.below(3)];
    let mut judge = Judge {
        what: format!("seed {seed}, {kind:?}"),
        word: None,
        unnamed: units[1].unnamed,
        bare: rng.chance(25),
        announced: None,
        asked: false,
        refused: false,
        may_refuse: false,
        coming: Vec::new(),
    };
    let bench = Bench::start(units, said, options).await;
    bench.world(|world| put(world, &mut rng));
    let mut seen = Seen::of(&bench, u32::try_from(1 + rng.below(6)).unwrap());
    if rng.chance(50) {
        // One with texts for its states, which have a request of their own.
        let binary = point_of(Some(N), oid(ObjectType::BINARY_VALUE, 1));
        let lease = bench.hub.watch(binary).unwrap();
        seen.samples.push(lease.samples());
        seen.leases.push(lease);
    }
    let bare = judge.bare.then(|| point_of(None, ai(1)));
    let _bare = bare.map(|point| bench.hub.watch(point).unwrap());
    for phase in 0..=last {
        judge.what = format!("seed {seed}, {kind:?}, phase {phase}");
        // The odd ones are clean, and long enough to end somewhere.
        let clean = phase % 2 == 1;
        let (noise, who) = begin(&bench, kind, clean, &mut rng);
        let mut meets = Rng::new(seed, STREAM + 1 + phase as u64);
        bench.meets(move |world, _| noise.meets(world, &mut meets));
        if rng.chance(40) {
            bench.announce([N, OTHER][rng.below(2)]);
            judge.announced = Some(Instant::now());
        }
        if rng.chance(30) {
            // One goes, and another comes.
            let again = seen.leases.remove(0).point();
            seen.samples.remove(0);
            let lease = bench.hub.watch(again).unwrap();
            seen.samples.push(lease.samples());
            seen.leases.push(lease);
        }
        let seconds = match (clean, who) {
            (false, _) => 1 + rng.below(400),
            (true, Some(N)) => usize::try_from(BACK).unwrap(),
            // Until each is to be renewed.
            (true, Some(_)) if subscribes && !checked => 250,
            (true, None) if subscribes => GONE,
            (true, _) => 75,
        };
        for _ in 0..seconds * 4 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if rng.chance(2) && bench.world(|world| world.there_is(|unit| unit.notifies)) {
                bench.notify();
            }
            if !clean && rng.chance(1) {
                bench.announce([N, OTHER][rng.below(2)]);
                judge.announced = Some(Instant::now());
            }
            judge.look(&bench, &mut seen);
        }
        if clean {
            let what = &judge.what;
            let ends = match who {
                // One that had an error in place of a value, once subscribed,
                // has it until its device notifies of another.
                Some(N) if subscribes && !checked => {
                    let mut said = seen.snapshots().into_iter();
                    said.all(|said| said.state == Phase::Live)
                }
                Some(N) => seen.all_live(),
                Some(_) => {
                    let mut said = seen.snapshots().into_iter();
                    said.all(|said| matches!(said.why, Some(Why::Replaced { .. })))
                }
                None => {
                    let mut said = seen.snapshots().into_iter();
                    said.all(|said| said.state == Phase::Unreachable)
                }
            };
            assert!(ends, "{what}: {who:?} is there: {:?}", seen.told());
        }
    }
    drop((seen, _bare));
    bench.world(|world| world.put(None));
    bench.stop().await;
}

/// Each fifteenth run from the one of number `first`, to share the time.
fn two_devices_take_turns(first: usize) {
    passes(runs(&[], SEEDS, PHASES).skip(first).step_by(15), run);
}

#[test]
fn no_device_is_taken_for_another_at_random_1() {
    two_devices_take_turns(0);
}

#[test]
fn no_device_is_taken_for_another_at_random_2() {
    two_devices_take_turns(1);
}

#[test]
fn no_device_is_taken_for_another_at_random_3() {
    two_devices_take_turns(2);
}

#[test]
fn no_device_is_taken_for_another_at_random_4() {
    two_devices_take_turns(3);
}

#[test]
fn no_device_is_taken_for_another_at_random_5() {
    two_devices_take_turns(4);
}

#[test]
fn no_device_is_taken_for_another_at_random_6() {
    two_devices_take_turns(5);
}

#[test]
fn no_device_is_taken_for_another_at_random_7() {
    two_devices_take_turns(6);
}

#[test]
fn no_device_is_taken_for_another_at_random_8() {
    two_devices_take_turns(7);
}

#[test]
fn no_device_is_taken_for_another_at_random_9() {
    two_devices_take_turns(8);
}

#[test]
fn no_device_is_taken_for_another_at_random_10() {
    two_devices_take_turns(9);
}

#[test]
fn no_device_is_taken_for_another_at_random_11() {
    two_devices_take_turns(10);
}

#[test]
fn no_device_is_taken_for_another_at_random_12() {
    two_devices_take_turns(11);
}

#[test]
fn no_device_is_taken_for_another_at_random_13() {
    two_devices_take_turns(12);
}

#[test]
fn no_device_is_taken_for_another_at_random_14() {
    two_devices_take_turns(13);
}

#[test]
fn no_device_is_taken_for_another_at_random_15() {
    two_devices_take_turns(14);
}
