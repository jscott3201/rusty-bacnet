//! A device that misbehaves at random, a phase at a time, and answers for
//! its points again after each: whatever it did, every point is read again
//! soon, and the hub neither asks nor wakes without end. While the device
//! counts as silent no point is live, unless it notified of it since. The
//! seeds are fixed, so a failure repeats.

use std::collections::VecDeque;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::PropertyValue;
use tokio::time::Instant;

use super::super::Via;
use super::super::hub::{Hub, Lease, Phase, Source, WatchOptions};
use super::super::test_lab::{LAB, Place, ai, settle};
use super::{Case, EVERY, LOCAL, REQUESTS, TICK, values};
use crate::device::test_bus::failure::Failure;

mod first;
mod heavy;
mod routed;
mod together;
mod wide;

/// A run's seed and its last phase.
pub(in crate::watch) type Run = (u64, usize);

/// The seeds of the runs besides [`FOUND`]: any few. The three tests share
/// both.
const SEEDS: Range<u64> = 0..4;

/// Those of the first 240 that found a hub at fault as #3188 was written, and
/// the phase each found it in, which is its last here; and a few of
/// devices that abort the question which instance they are ([`ABORTING`],
/// [`FAR`]).
const FOUND: [Run; 16] = [
    // It asked without end, or asked no silent object again, once the device
    // refused a question it had ignored.
    (130, 2),
    (43, 5),
    // It took what the device ignores for its silence, again and again.
    (178, 3),
    (192, 2),
    (196, 5),
    // It gave a slow device's answers no time, or a slow object's.
    (48, 0),
    (112, 2),
    (179, 1),
    // It asked without end what the link refused to send.
    (27, 1),
    (234, 5),
    (161, 1),
    // It is asked alone, after 10 s and then up to an hour, whether it aborts
    // that too, or only the polls that ask.
    (1_012, 0),
    (1_036, 0),
    // It refused the question, and is asked again once the hour is over.
    (1_039, 2),
    // Without ReadPropertyMultiple, and polled each five minutes, it aborts
    // the question, or refuses it ([`FAR`]).
    (2_002, 0),
    (2_024, 0),
];

/// The seeds from here on are of devices that abort the question which
/// instance they are now and then (#2833); those before draw no such
/// device, so their runs stay as they were. `WATCH_SEEDS=1000..1200` makes
/// more of them.
const ABORTING: u64 = 1_000;

/// Those from here on are of devices that abort that question or refuse it,
/// half of them without ReadPropertyMultiple, so that only the question
/// alone asks them, and polled each five minutes. `WATCH_SEEDS=2000..2200`
/// makes more of them.
const FAR: u64 = 2_000;

/// The last phase of a run, each with faults of its own.
const PHASES: usize = 6;

/// What the seed of [`Fault::together`]'s draws differs from the run's by.
const HEAVY: u64 = 0x4EA7_0000_0000;

const MINUTE: Duration = Duration::from_secs(60);

/// How often a run looks at the points while the device misbehaves.
const LOOKS: Duration = Duration::from_millis(1750);

/// A small deterministic generator (SplitMix64), so every failure repeats.
pub(in crate::watch) struct Rng {
    state: u64,
    /// It draws devices that abort the question which instance they are.
    aborts: bool,
    /// Those of the seeds from [`FAR`] on.
    far: bool,
}

impl Rng {
    /// The generator of the run of `seed`, set apart from the seed's other
    /// ones by `stream`.
    pub(in crate::watch) fn new(seed: u64, stream: u64) -> Self {
        Self {
            state: seed ^ stream,
            aborts: seed >= ABORTING,
            far: seed >= FAR,
        }
    }

    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// One of `0..bound`.
    pub(in crate::watch) fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap()
    }

    /// True `percent` times in a hundred.
    pub(in crate::watch) fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    /// Some minutes at most, or, so many `percent` of the time, about an
    /// hour, after which the hub asks again for what it left out.
    fn time(&mut self, percent: usize) -> Duration {
        let seconds = match self.chance(percent) {
            true => 1800 + self.below(2400),
            false => 4 + self.below(300),
        };
        Duration::from_secs(u64::try_from(seconds).unwrap())
    }
}

/// How the device answers all the while, though always for its points.
#[derive(Debug, Clone, Copy)]
struct Manner {
    name: Name,
    /// It answers this late, within the client's budget: every request, or
    /// those with more than `above` octets, or all but the `question`.
    late: Duration,
    above: Option<usize>,
    question: bool,
}

/// What it says when asked which instance it is, by the wildcard instance.
#[derive(Debug, Clone, Copy)]
enum Name {
    Answered,
    /// Refused, alone, and in a poll too if so.
    Refused {
        polls: bool,
    },
    /// Aborted in a poll, for want of resources, and alone too if so
    /// (#2833).
    Aborted {
        alone: bool,
    },
    /// Ignored alone, and refused in a poll.
    RefusedInPolls,
    /// Ignored, with the poll that asks it.
    Ignored,
}

impl Manner {
    /// `may_be_slow` where it answers for all its points at once: one by
    /// one, a poll of a slow one takes minutes.
    fn draw(rng: &mut Rng, one: Duration, may_be_slow: bool) -> Self {
        let name = match rng.below(10) {
            0..=5 if rng.aborts => Name::Aborted {
                alone: rng.chance(50),
            },
            0 | 1 => Name::Answered,
            // The rest of those seeds, whose first are above.
            6.. if rng.far => Name::Refused {
                polls: rng.chance(50),
            },
            2..=4 => Name::Refused {
                polls: rng.chance(50),
            },
            5 | 6 => Name::RefusedInPolls,
            _ => Name::Ignored,
        };
        let slow = may_be_slow && rng.chance(25);
        let late = if slow { one * 3 / 2 } else { Duration::ZERO };
        Self {
            name,
            late,
            above: None,
            question: false,
        }
    }

    /// How long until each of `points` is read again once the device answers
    /// for them, whatever it did before.
    fn back_within(self, points: u32, every: Duration, case: &Case) -> Duration {
        // A silent device is probed after a wait of a minute at most, or an
        // interval, and may ignore what the first probe asks.
        let wait = MINUTE.max(every);
        let ignores = matches!(self.name, Name::RefusedInPolls | Name::Ignored);
        let probed = wait * (1 + u32::from(ignores));
        // Then a point taken for a silent object is asked alone after such
        // a wait, one a poll, as is each thing left out of the polls. Where
        // a slow device's polls leave no room for the attempts it needs,
        // only each fourth ask of a point has them.
        let asks = if every < self.late + case.one { 4 } else { 1 };
        let poll = every + self.late + 2 * case.one;
        let asked = (wait + poll * (points + 2)) * asks;
        // Then it starts, by its first read and a subscription.
        let started = self.late * (4 * points);
        probed + asked + started + 3 * case.budget
    }

    /// The device answers for its points, in its manner.
    fn set(self, case: &Case) {
        let quirks = &case.lab.quirks;
        let (alone, polls, ignored) = match self.name {
            Name::Answered => (false, false, (false, false)),
            Name::Aborted { .. } => (false, false, (false, false)),
            Name::Refused { polls } => (true, polls, (false, false)),
            Name::RefusedInPolls => (false, true, (true, false)),
            Name::Ignored => (false, false, (false, true)),
        };
        for (quirk, on) in [
            (&quirks.muted, false),
            (&quirks.unsent_reads, false),
            (&quirks.unsent_cov, false),
            (&quirks.refuse_wildcard, alone),
            (&quirks.reject_wildcard_rpm, polls),
        ] {
            quirk.store(on, Ordering::Relaxed);
        }
        let aborts = match self.name {
            Name::Aborted { alone } => (alone, true),
            _ => (false, false),
        };
        abort_name(case, aborts);
        let mut silent = quirks.silent.lock().unwrap();
        let lost = std::mem::take(&mut silent.lost);
        *silent = Default::default();
        silent.lost = lost;
        (silent.wildcard_alone, silent.wildcard) = ignored;
        let mut late = quirks.late.lock().unwrap();
        *late = Default::default();
        match self.above {
            Some(above) => late.above = Some((above, self.late)),
            None => late.all = self.late,
        }
        late.question = self.question.then_some(Duration::ZERO);
    }
}

/// The device aborts the question which instance it is: `alone`, and in the
/// `polls`.
fn abort_name(case: &Case, (alone, polls): (bool, bool)) {
    case.lab.unnamed(|unnamed| {
        unnamed.alone = alone.then_some(Failure::BUSY);
        unnamed.polls = polls.then_some(Failure::BUSY);
    });
}

/// What the device, or the client's link to it, does in a phase.
#[derive(Debug, Clone)]
enum Fault {
    /// The next requests are lost: that many.
    Loses(usize),
    /// Every request is.
    Dies,
    /// It answers so many more, and then none.
    DiesAfter(usize),
    /// About one in three of so many requests is lost.
    Flaky(VecDeque<bool>),
    /// It ignores the question which instance it is; in a poll it refuses
    /// it, if so.
    Ignores { refuses_polls: bool },
    /// It aborts that question in a poll and, if so, alone.
    Aborts { alone: bool },
    /// It refuses that question, alone and, if so, in a poll.
    Refuses { polls: bool },
    /// Requests above so many octets are lost.
    Drops(usize),
    /// Every request that names this input is.
    Object(u32),
    /// Every read of this property of it is.
    Property(u32, PropertyIdentifier),
    /// It answers late: so many percent of a request's whole budget.
    Slow(u32),
    /// It answers late for this input alone.
    SlowObject(u32, u32),
    /// The link refuses to send reads, and subscriptions too, if so.
    Unsent { subscriptions: bool },
    /// It restarts: silent for some seconds, and then it says so.
    Restarts(u8),
    /// Requests that name more than so many of these inputs are lost.
    Together(Vec<u32>, usize),
}

impl Fault {
    fn draw(rng: &mut Rng, inputs: u32, tries: usize) -> Self {
        let input = |rng: &mut Rng| 1 + u32::try_from(rng.below(inputs as usize)).unwrap();
        let percent = |rng: &mut Rng| 5 + u32::try_from(rng.below(100)).unwrap();
        match rng.below(15) {
            0 => Self::Loses(match rng.chance(50) {
                true => 1 + rng.below(3),
                false => tries + rng.below(3),
            }),
            1 => Self::Dies,
            2 => Self::DiesAfter(rng.below(12)),
            3 => Self::Flaky((0..rng.below(120)).map(|_| rng.chance(35)).collect()),
            4..=6 if rng.aborts => Self::Aborts {
                alone: rng.chance(50),
            },
            4 | 5 => Self::Ignores {
                refuses_polls: rng.chance(50),
            },
            6 => Self::Refuses {
                polls: rng.chance(50),
            },
            7 => Self::Drops(8 + rng.below(80)),
            8 => Self::Object(input(rng)),
            9 => Self::Property(
                input(rng),
                match rng.below(3) {
                    0 => PropertyIdentifier::PRESENT_VALUE,
                    1 => PropertyIdentifier::STATUS_FLAGS,
                    _ => PropertyIdentifier::UNITS,
                },
            ),
            10 => Self::Slow(percent(rng)),
            11 => match rng.chance(50) {
                true => Self::SlowObject(input(rng), percent(rng)),
                false => Self::Restarts(u8::try_from(rng.below(250)).unwrap()),
            },
            _ => Self::Unsent {
                subscriptions: rng.chance(50),
            },
        }
    }

    /// Perhaps some inputs it never answers together. Drawn beside the rest
    /// of a run, which stays as it was when it found a fault.
    fn together(rng: &mut Rng, inputs: u32) -> Option<Self> {
        rng.chance(40).then(|| {
            let heavy = (1..=inputs).filter(|_| rng.chance(50)).collect();
            Self::Together(heavy, rng.below(4))
        })
    }

    fn start(&self, case: &Case) {
        let quirks = &case.lab.quirks;
        let set = |quirk: &std::sync::atomic::AtomicBool| quirk.store(true, Ordering::Relaxed);
        let mut silent = quirks.silent.lock().unwrap();
        let late = |percent: u32| case.budget * percent / 100;
        match self {
            Self::Loses(next) => silent.next = *next,
            Self::Dies => silent.then = vec![true; 100_000].into(),
            Self::DiesAfter(more) => {
                silent.then = [vec![false; *more], vec![true; 100_000]].concat().into();
            }
            Self::Flaky(lost) => silent.then.clone_from(lost),
            Self::Ignores { refuses_polls } => {
                silent.wildcard_alone = *refuses_polls;
                silent.wildcard = !refuses_polls;
                if *refuses_polls {
                    set(&quirks.reject_wildcard_rpm);
                }
            }
            Self::Aborts { alone } => abort_name(case, (*alone, true)),
            Self::Refuses { polls } => {
                set(&quirks.refuse_wildcard);
                if *polls {
                    set(&quirks.reject_wildcard_rpm);
                }
            }
            Self::Drops(above) => silent.above = Some(*above),
            Self::Object(input) => silent.objects.push(ai(*input)),
            Self::Property(input, property) => silent.property = Some((ai(*input), *property)),
            Self::Slow(percent) => quirks.late.lock().unwrap().all = late(*percent),
            Self::SlowObject(input, percent) => {
                quirks.late.lock().unwrap().object = Some((ai(*input), late(*percent)));
            }
            Self::Unsent { subscriptions } => {
                set(&quirks.unsent_reads);
                if *subscriptions {
                    set(&quirks.unsent_cov);
                }
            }
            Self::Restarts(time) => {
                set(&quirks.muted);
                *quirks.restart_time.lock().unwrap() = Some(*time);
            }
            Self::Together(heavy, most) => {
                let heavy = heavy.iter().map(|input| ai(*input)).collect();
                silent.together.push((heavy, *most));
            }
        }
    }
}

/// None of `leases` is live while its device counts as silent for `hub`, but
/// for a subscribed point it notified of since.
fn none_live_in_silence(hub: &Hub<TestTransport>, leases: &[&Lease], what: &str) {
    let Some(since) = hub.inner.registry.turns.silent_since() else {
        return;
    };
    for lease in leases {
        let snapshot = lease.snapshot();
        let notified = snapshot.source == Some(Source::Cov)
            && snapshot.via == Some(Via::Notification)
            && snapshot.updated >= Some(since);
        assert!(
            snapshot.state != Phase::Live || notified,
            "{what}: live, though the device is silent for {:?}: {snapshot:?}",
            since.elapsed()
        );
    }
}

/// Now and then the device changes a value of its own, and notifies those
/// who subscribed to it, whatever becomes of the requests sent to it.
struct Changes {
    rng: Rng,
    next: Instant,
}

impl Changes {
    /// Drawn beside the rest of the run of `seed`, which stays as it is.
    fn new(seed: u64) -> Self {
        Self {
            rng: Rng::new(seed, 0x5EED_0000_0000),
            next: Instant::now(),
        }
    }

    async fn go(&mut self, case: &Case, inputs: u32) {
        if self.next > Instant::now() {
            return;
        }
        let input = 1 + u32::try_from(self.rng.below(inputs as usize)).unwrap();
        let value = PropertyValue::Real(self.rng.below(10_000) as f32);
        case.lab.quirks.called.notify_one();
        let server = &case.lab.server;
        server
            .set_present_value_local(&ai(input), value)
            .await
            .unwrap();
        self.next += Duration::from_secs(self.rng.below(600) as u64);
    }
}

/// What a run's hub sends and wakes for, counted since the last look.
struct Meter {
    hub: Hub<TestTransport>,
    at: Instant,
    tried: usize,
    turns: usize,
    every: Duration,
    /// The properties of all the points, or 1 if one request reads them.
    reads: usize,
    inputs: usize,
    one: Duration,
}

impl Meter {
    /// The requests tried so far, those the link refused included.
    fn tried(case: &Case) -> usize {
        case.lab.services().len() + case.lab.quirks.unsent.load(Ordering::Relaxed)
    }

    fn turns(&self) -> usize {
        self.hub.inner.registry.turns.so_far()
    }

    /// The most requests a hub sends in `run`. Each left unanswered takes
    /// one APDU timeout, one after another. The others are, in an interval,
    /// a poll, the points asked for one by one after a request of it was
    /// lost, a probe and an ask alone; and, in each five minutes, a start
    /// and a subscription for each point, by each of its properties.
    fn most(&self, run: Duration) -> usize {
        let times = |every: Duration| (run.as_nanos() / every.as_nanos()) as usize + 1;
        let lost = times(self.one);
        let polls = times(self.every) * (self.reads + self.inputs + 2);
        lost + polls + times(5 * MINUTE) * 5 * self.inputs
    }

    /// Nothing went out, and the scheduler didn't wake, more often than the
    /// time since the last look explains. The next stretch lasts `next` at
    /// most: a hub that asks or wakes without end stops there.
    fn look(&mut self, case: &Case, next: Duration, what: &str) {
        let (tried, turns) = (Self::tried(case), self.turns());
        let run = self.at.elapsed();
        let asked = tried - self.tried;
        assert!(
            asked <= self.most(run),
            "{what}: {asked} requests in {run:?}"
        );
        // One turn a tick, one for each instant of a poll, which may have
        // nothing to read, and for each request one as its job goes, one as
        // it ends, and one for the frames or the instants that cued it.
        let ticks = usize::try_from(run.as_millis() / TICK.as_millis()).unwrap() + 1;
        let polls = usize::try_from(run.as_millis() / self.every.as_millis()).unwrap() + 1;
        let woke = turns - self.turns;
        assert!(
            woke <= ticks + polls + 3 * asked + 50,
            "{what}: {woke} turns, {ticks} ticks, {asked} asked"
        );
        (self.at, self.tried, self.turns) = (Instant::now(), tried, turns);
        let most = tried + self.most(next);
        case.lab.quirks.budget.store(most, Ordering::Relaxed);
        let most = turns
            + 100
            + 10 * (ticks + self.most(next))
            + 5 * usize::try_from(next.as_millis() / TICK.as_millis()).unwrap();
        self.hub.inner.registry.turns.stop_after(most);
    }
}

/// Where the device of the run with `seed` is: behind a router in some,
/// unless a fault was `found` with it before those were drawn.
fn place(seed: u64, found: bool) -> Place {
    match !found && Rng::new(seed, 0x0207_7E12).chance(40) {
        true => Place::Routed,
        false => Place::Local,
    }
}

/// One run: a device and a watch drawn from `seed`, and its phases, up to
/// `last`.
async fn run((seed, last): Run) {
    let mut rng = Rng::new(seed, 0);
    let (timeout, retries, _) = REQUESTS[rng.below(LOCAL)];
    let requests = (timeout, retries, place(seed, FOUND.contains(&(seed, last))));
    let inputs = 2 + rng.below(6);
    // All subscribed, all polled, or some of each.
    let subscribed = match rng.below(10) {
        0..=3 => inputs,
        4..=6 => 0,
        _ => 1 + rng.below(inputs - 1),
    };
    let every = EVERY * [1, 1, 3, 6][rng.below(4)];
    let every = if rng.far { EVERY * 30 } else { every };
    let options = WatchOptions {
        subscribe: subscribed > 0,
        max_subscriptions: (subscribed > 0).then_some(subscribed),
        silent_after: 1 + u8::try_from(rng.below(3)).unwrap(),
        poll_every: every,
        check_every: rng.chance(30).then_some(every.max(MINUTE)),
        ..values()
    };
    let rpm = rng.chance(if rng.far { 50 } else { 75 });
    let points = u32::try_from(inputs).unwrap();
    let mut case = Case::start(points, options, requests).await;
    case.lab.rest();
    case.lab.quirks.refuse_rpm.store(!rpm, Ordering::Relaxed);
    if rng.chance(60) {
        // Nothing names the device, so it is asked.
        case.lab.strange().await;
    }
    let tries = usize::from(requests.1) + 1;
    let manner = Manner::draw(&mut rng, case.one, rpm && tries > 1);
    manner.set(&case);
    let mut meter = Meter {
        hub: case.lab.hub.clone(),
        at: Instant::now(),
        tried: 0,
        turns: 0,
        every,
        reads: if rpm { 1 } else { 2 * inputs },
        inputs,
        one: case.one,
    };
    let late = manner.late;
    let within = manner.back_within(points, every, &case);
    let what = format!(
        "seed {seed}: {requests:?}, {subscribed} of {inputs} subscribed, rpm {rpm}, \
         every {every:?}, {manner:?}, silent after {}, checks {:?}",
        case.lab.hub.inner.options.silent_after, case.lab.hub.inner.options.check_every,
    );
    meter.look(&case, within, &what);
    let mut leases: Vec<Lease> = Vec::new();
    let mut changes = Changes::new(seed);
    let mut heavy = Rng::new(seed, HEAVY);
    for phase in 0..=last {
        let mut faults: Vec<Fault> = Vec::new();
        // The first starts the watch, on a device that behaves or not; one
        // that ignores the question at first is asked it again later.
        if phase == 0 && rng.chance(40) {
            faults.push(Fault::Ignores {
                refuses_polls: rng.chance(30),
            });
        } else if phase > 0 || rng.chance(50) {
            for _ in 0..1 + rng.below(2) {
                faults.push(Fault::draw(&mut rng, points, tries));
            }
        }
        if !FOUND.contains(&(seed, last)) {
            faults.extend(Fault::together(&mut heavy, points));
        }
        let lasts = rng.time(40);
        let good = MINUTE / 2 + rng.time(30);
        let what = format!("{what}; phase {phase}: {faults:?} for {lasts:?}, then {good:?}");
        // For a hub that is stopped, as it asks or wakes without end.
        println!("{what}");
        for fault in &faults {
            fault.start(&case);
        }
        if leases.is_empty() {
            leases = case.watch(points);
        }
        meter.look(&case, lasts, &what);
        let until = Instant::now() + lasts;
        while Instant::now() < until {
            changes.go(&case, points).await;
            let next = until.min(Instant::now() + LOOKS);
            tokio::time::sleep_until(next).await;
            let hub = &case.lab.hub;
            none_live_in_silence(hub, &leases.iter().collect::<Vec<_>>(), &what);
        }
        manner.set(&case);
        if faults
            .iter()
            .any(|fault| matches!(fault, Fault::Restarts(_)))
        {
            case.lab.announce(LAB);
        }
        meter.look(&case, within, &what);

        let healed = Instant::now();
        let read = |lease: &Lease| {
            let snapshot = lease.snapshot();
            let polled = snapshot.source == Some(Source::Poll);
            snapshot.state == Phase::Live && (!polled || snapshot.updated >= Some(healed))
        };
        // When each point was last seen subscribed, since.
        let mut subscribed = vec![healed; leases.len()];
        while !leases.iter().all(read) {
            let states = || -> Vec<_> {
                let snapshots = leases.iter().map(Lease::snapshot);
                snapshots
                    .map(|s| (s.state, s.source, s.why, s.note))
                    .collect()
            };
            assert!(
                healed.elapsed() <= within,
                "{what}: not back within {within:?}: {:?}",
                states()
            );
            for (lease, subscribed) in leases.iter().zip(&mut subscribed) {
                if lease.snapshot().source == Some(Source::Cov) {
                    *subscribed = Instant::now();
                }
            }
            tokio::time::sleep(TICK).await;
        }
        meter.look(&case, good, &what);
        // It stays so, each polled point read in each interval, from when it
        // was last subscribed: another may have taken its slot.
        let until = Instant::now() + good;
        while Instant::now() < until {
            for (lease, subscribed) in leases.iter().zip(&mut subscribed) {
                let snapshot = lease.snapshot();
                assert_eq!(snapshot.state, Phase::Live, "{what}: {snapshot:?}");
                if snapshot.source == Some(Source::Cov) {
                    *subscribed = Instant::now();
                } else {
                    let age = snapshot.updated.unwrap().max(*subscribed).elapsed();
                    assert!(
                        age <= every + 2 * TICK + case.one + late * (2 * points),
                        "{what}: {age:?} old: {snapshot:?}"
                    );
                }
            }
            tokio::time::sleep(4 * TICK).await;
        }
        meter.look(&case, MINUTE, &what);
    }
    drop(leases);
    drop(meter);
    // Its cancels are answered in time for the hub's end.
    *case.lab.quirks.late.lock().unwrap() = Default::default();
    settle().await;
    case.lab.stop().await;
}

/// Each phase lets the device, or the link to it, do one or two things at
/// random, for minutes or for about an hour, and then answer for its points
/// again, in its manner. Every point is live again, and read again if it is
/// polled, within what the hub's waits add up to ([`Manner::back_within`]);
/// it stays so; and neither the requests nor the turns of the scheduler are
/// ever more than the time explains. This makes one `third` of the runs.
fn all_come_back(third: usize) {
    passes(runs(&FOUND, SEEDS, PHASES).skip(third).step_by(3), run);
}

/// `found`, and those of `few` more seeds up to phase `last`; or, for a
/// search by hand, those of the range that `WATCH_SEEDS` gives, as `0..200`,
/// in place of both. Each takes about half a second.
pub(in crate::watch) fn runs(
    found: &[Run],
    few: Range<u64>,
    last: usize,
) -> impl Iterator<Item = Run> {
    let wide = std::env::var("WATCH_SEEDS").ok().map(|range| {
        let range = range.split_once("..").expect("a range, as 0..200");
        let seed = |text: &str| text.parse().expect("a seed");
        seed(range.0)..seed(range.1)
    });
    let found = if wide.is_some() { &[] } else { found };
    let seeds = wide.unwrap_or(few).map(move |seed| (seed, last));
    found.iter().copied().chain(seeds)
}

/// `run` passes for each of `runs`, each on a paused clock of its own.
pub(in crate::watch) fn passes<R: Future<Output = ()>>(
    runs: impl Iterator<Item = Run>,
    run: impl Fn(Run) -> R,
) {
    let failed: Vec<Run> = runs
        .filter(|one| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .start_paused(true)
                .build()
                .unwrap();
            catch_unwind(AssertUnwindSafe(|| runtime.block_on(run(*one)))).is_err()
        })
        .collect();
    assert!(failed.is_empty(), "the seeds and last phases {failed:?}");
}

/// So many runs in three tests, which share the time they take.
#[test]
fn whatever_a_device_does_every_point_comes_back() {
    all_come_back(0);
}

#[test]
fn whatever_a_device_does_every_point_comes_back_2() {
    all_come_back(1);
}

#[test]
fn whatever_a_device_does_every_point_comes_back_3() {
    all_come_back(2);
}
