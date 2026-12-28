//! More of what a device, its host and a second hub do at random: it answers
//! the question which instance it is faster than its points, or large
//! requests later than small ones; an object stays silent once the device is
//! back; points come and go; and two hubs of one client watch it. While one
//! silent object is all that is wrong, the other points are live but for
//! what finding it takes, and a size its silence taught is gone hours after
//! it takes that size again.

use std::ops::Range;

use super::super::super::test_lab::{RPM, object_at};
use super::super::super::{PointOptions, Why};
use super::*;
use crate::DeviceAddress;

/// The seeds of these runs, beside those that found a fault.
const SEEDS: Range<u64> = 0..4;

/// Those of the first 960 that found the hub at fault once #3188's first
/// faults were fixed, and the phase each found it in, which is its last here;
/// and a few of devices that abort the question which instance they are
/// ([`ABORTING`]).
const FOUND: [Run; 14] = [
    // A quick answer had healthy points taken for silent objects.
    (83, 4),
    (230, 1),
    (344, 1),
    (386, 2),
    (390, 4),
    (418, 1),
    // A limit stayed, as the end of the run showed.
    (463, PHASES),
    // A silent device was probed first for the very object that had just left
    // a request unanswered.
    (405, 4),
    // Or for the one that had just left a probe unanswered too.
    (617, 3),
    // Two hubs ask it alone, after 10 s and then up to an hour.
    (1_027, 0),
    // It names itself alone, and aborts each poll that asks.
    (1_026, 1),
    // It refused the question, and is asked again once the hour is over.
    (1_036, 1),
    // Without ReadPropertyMultiple, and polled each five minutes, it aborts
    // the question, or refuses it to two hubs ([`FAR`]).
    (2_015, 0),
    (2_027, 0),
];

/// The last phase of a run.
const PHASES: usize = 5;

/// A point a hub of the run watches.
struct Held {
    hub: usize,
    input: u32,
    lease: Lease,
    /// Not read yet since it came, or since its object answers again as it
    /// did.
    fresh: bool,
    /// Since when it isn't live.
    out: Option<Instant>,
    /// Since when it is polled.
    polled: Option<Instant>,
}

impl Held {
    /// Live, and read since `from` if it is polled.
    fn read(&self, from: Instant) -> bool {
        let snapshot = self.lease.snapshot();
        let polled = snapshot.source == Some(Source::Poll);
        snapshot.state == Phase::Live && (!polled || snapshot.updated >= Some(from))
    }

    /// For how long it hasn't been live.
    fn away(&mut self) -> Duration {
        match self.lease.snapshot().state {
            Phase::Live => self.out = None,
            _ => _ = self.out.get_or_insert_with(Instant::now),
        }
        self.out.map_or(Duration::ZERO, |out| out.elapsed())
    }

    /// How old its value is while it is polled, or for how long it has been.
    fn age(&mut self) -> Duration {
        let snapshot = self.lease.snapshot();
        if snapshot.source != Some(Source::Poll) {
            self.polled = None;
            return Duration::ZERO;
        }
        let polled = *self.polled.get_or_insert_with(Instant::now);
        let read = snapshot.updated.map_or(polled, |read| read.max(polled));
        read.elapsed()
    }
}

/// What the hubs of a run watch: at most `inputs` points each.
struct Watched {
    /// The device.
    at: DeviceAddress,
    hubs: Vec<Hub<TestTransport>>,
    inputs: u32,
    held: Vec<Held>,
}

impl Watched {
    fn add(&mut self, hub: usize, inputs: impl IntoIterator<Item = u32>) {
        for input in inputs {
            let point = vec![(object_at(&self.at, ai(input)), PointOptions::default())];
            let lease = self.hubs[hub].watch_all(point).unwrap().remove(0);
            self.held.push(Held {
                hub,
                input,
                lease,
                fresh: true,
                out: None,
                polled: None,
            });
        }
    }

    /// Perhaps one point goes, not that of `dead`, or comes.
    fn change(&mut self, rng: &mut Rng, dead: Option<u32>) {
        if rng.chance(50) {
            return;
        }
        let hub = rng.below(self.hubs.len());
        let input = 1 + rng.below(self.inputs as usize) as u32;
        let at = |held: &Held| (held.hub, held.input) == (hub, input);
        let of_hub = self.held.iter().filter(|held| held.hub == hub).count();
        match self.held.iter().position(at) {
            Some(_) if of_hub <= 3 || dead == Some(input) => {}
            Some(place) => {
                println!("AI {input} goes from hub {hub}");
                self.held.remove(place);
            }
            None => {
                println!("AI {input} comes to hub {hub}");
                self.add(hub, [input]);
            }
        }
    }

    /// Those of objects that answer.
    fn others(&mut self, dead: Option<u32>) -> impl Iterator<Item = &mut Held> {
        let answers = move |held: &&mut Held| Some(held.input) != dead;
        self.held.iter_mut().filter(answers)
    }

    /// For `run`, each of those is live but for `away` at a time, and while
    /// it is polled its value is no older than `longest` and that. One not
    /// read yet since it came, or its object answers again, may take
    /// longer.
    async fn stay(
        &mut self,
        run: Duration,
        dead: Option<u32>,
        (away, longest): (Duration, Duration),
        what: &str,
    ) {
        let from = Instant::now();
        while from.elapsed() < run {
            let mut wrong = String::new();
            for held in self.others(dead) {
                held.fresh &= !held.read(from);
                let (out, age) = (held.away(), held.age());
                if !held.fresh && (out > away || age > longest + away) {
                    let (hub, input) = (held.hub, held.input);
                    wrong = format!("{hub}/{input} away for {out:?}, {age:?} old");
                }
            }
            assert!(wrong.is_empty(), "{what}: {wrong}: {:?}", self.states());
            tokio::time::sleep(4 * TICK).await;
        }
    }

    fn none_live_in_silence(&self, what: &str) {
        for (at, hub) in self.hubs.iter().enumerate() {
            let of_hub = self.held.iter().filter(|held| held.hub == at);
            let leases: Vec<&Lease> = of_hub.map(|held| &held.lease).collect();
            none_live_in_silence(hub, &leases, what);
        }
    }

    fn states(&self) -> Vec<String> {
        let state = |held: &Held| {
            let s = held.lease.snapshot();
            let age = s.updated.map(|read| read.elapsed());
            let (hub, input) = (held.hub, held.input);
            let at = (s.state, s.source, s.why);
            format!("{hub}/{input} {at:?} {age:?} {:?}", s.note)
        };
        self.held.iter().map(state).collect()
    }
}

/// How the device answers all the while: more often slow than in the other
/// runs, and in more ways.
fn manner(rng: &mut Rng, one: Duration, may_be_slow: bool, octets: usize) -> Manner {
    let slow = may_be_slow && rng.chance(65);
    let mut manner = Manner::draw(rng, one, false);
    if slow {
        manner.late = one * 3 / 2;
        match rng.below(5) {
            0 => {}
            1 | 2 => (manner.question, manner.name) = (true, Name::Answered),
            _ => manner.above = Some(octets / 2 + rng.below(octets / 2)),
        }
    }
    manner
}

async fn run((seed, last): Run) {
    // Not the runs the same seeds make elsewhere.
    let mut rng = Rng::new(seed, u64::MAX);
    let (timeout, retries) = [(6, 3), (6, 3), (1, 3), (3, 0)][rng.below(4)];
    let requests = (timeout, retries, place(seed, FOUND.contains(&(seed, last))));
    let inputs = 4 + rng.below(5);
    let subscribed = match rng.below(10) {
        0 | 1 => inputs,
        2..=6 => 0,
        _ => 1 + rng.below(inputs - 1),
    };
    let every = EVERY * [1, 1, 1, 3][rng.below(4)];
    let every = if rng.far { EVERY * 30 } else { every };
    let options = WatchOptions {
        subscribe: subscribed > 0,
        max_subscriptions: (subscribed > 0).then_some(subscribed),
        silent_after: 1 + u8::try_from(rng.below(2)).unwrap(),
        poll_every: every,
        check_every: rng.chance(30).then_some(every.max(MINUTE)),
        ..values()
    };
    let rpm = rng.chance(if rng.far { 50 } else { 85 });
    let points = u32::try_from(inputs).unwrap();
    let mut case = Case::start(points, options.clone(), requests).await;
    case.lab.rest();
    case.lab.quirks.refuse_rpm.store(!rpm, Ordering::Relaxed);
    if rng.chance(60) {
        case.lab.strange().await;
    }
    let mut hubs = vec![case.lab.hub.clone()];
    if rng.chance(30) {
        hubs.push(Hub::new(case.lab.client.clone(), options).unwrap());
    }
    let tries = usize::from(requests.1) + 1;
    // Eleven octets a point in a poll.
    let manner = manner(&mut rng, case.one, rpm && tries > 1, 11 * inputs);
    manner.set(&case);
    let all = points * hubs.len() as u32;
    let mut meters: Vec<Meter> = hubs
        .iter()
        .map(|hub| Meter {
            hub: hub.clone(),
            at: Instant::now(),
            tried: 0,
            turns: 0,
            every,
            reads: if rpm { hubs.len() } else { 2 * all as usize },
            inputs: all as usize,
            one: case.one,
        })
        .collect();
    let mut look = |next: Duration, what: &str| {
        for meter in &mut meters {
            meter.look(&case, next, what);
        }
    };
    // The longest a request that is answered takes, and one that isn't, sent
    // as often as the device needs.
    let step = manner.late.max(case.one);
    let step = if step > case.one { 2 * case.one } else { step };
    // One silent object, found by a poll it loses: the probes, one of which
    // may be for the object itself, so that the device seems silent for a
    // first wait, for a second if it ignores the question asked alone, or for
    // two more if it always does, and the next poll is lost too; then each
    // point asked alone, the silent one in both ways, and the probes that
    // prove it.
    let waits = match manner.name {
        Name::Ignored => 1 + 2 + 4,
        Name::RefusedInPolls => 1 + 2,
        _ => 1,
    };
    let silent_after = u32::from(case.lab.hub.inner.options.silent_after);
    let finding = 2 * TICK
        + EVERY * waits
        + (2 * case.budget + step * (3 * silent_after + 3) + manner.late * points)
            * hubs.len() as u32;
    // Everything back, whatever was: the silent object is one more thing to
    // wait for.
    let within = manner.back_within(all + 2, every, &case) + 3 * MINUTE + 2 * finding;
    let what = format!(
        "wide seed {seed}: {requests:?}, {subscribed} of {inputs} subscribed, {} hubs, rpm {rpm}, \
         every {every:?}, {manner:?}, silent after {silent_after}, checks {:?}",
        hubs.len(),
        case.lab.hub.inner.options.check_every,
    );
    look(within, &what);
    let mut watched = Watched {
        at: case.lab.at.clone(),
        hubs,
        inputs: points,
        held: Vec::new(),
    };
    // One start may go unanswered between two polls.
    let longest = every + 2 * TICK + case.budget + 2 * step + manner.late * (2 * all);
    let mut dead: Option<u32> = None;
    let mut changes = Changes::new(!seed);
    let mut heavy = Rng::new(seed, !HEAVY);
    for phase in 0..=last {
        let mut faults: Vec<Fault> = Vec::new();
        if phase > 0 {
            if rng.chance(35) {
                faults.push(Fault::Dies);
            }
            for _ in 0..rng.below(3) {
                faults.push(Fault::draw(&mut rng, points, tries));
            }
            if !FOUND.contains(&(seed, last)) {
                faults.extend(Fault::together(&mut heavy, points));
            }
        }
        let was = dead;
        match dead {
            None if phase > 0 && rng.chance(45) => {
                dead = Some(1 + rng.below(inputs) as u32);
                // Most often in the same outage as the device.
                match rng.below(10) {
                    0..=5 => faults = vec![Fault::Dies],
                    6..=8 => faults.clear(),
                    _ => {}
                }
            }
            Some(_) if rng.chance(50) => dead = None,
            _ => {}
        }
        let lasts = rng.time(30);
        let good = 3 * every + MINUTE / 2 + rng.time(20);
        let what = format!(
            "{what}; phase {phase}: {faults:?}, dead {dead:?} for {lasts:?}, then {good:?}"
        );
        println!("{what}");
        let kill = |dead: Option<u32>| {
            let dead = dead.map(ai).into_iter();
            case.lab.silent(|silent| silent.objects.extend(dead));
        };
        for fault in &faults {
            fault.start(&case);
        }
        kill(dead);
        if watched.held.is_empty() {
            for hub in 0..watched.hubs.len() {
                watched.add(hub, 1..=points);
            }
        }
        look(lasts, &what);
        for held in &mut watched.held {
            let revived = was != dead && was == Some(held.input);
            (held.fresh, held.out, held.polled) = (held.fresh || revived, None, None);
        }
        for _ in 0..2 {
            watched.change(&mut rng, dead);
            match phase > 0 && faults.is_empty() {
                true => {
                    let most = (finding, longest);
                    watched.stay(lasts / 2, dead, most, &what).await;
                }
                false => {
                    let until = Instant::now() + lasts / 2;
                    while Instant::now() < until {
                        changes.go(&case, points).await;
                        let next = until.min(Instant::now() + LOOKS);
                        tokio::time::sleep_until(next).await;
                        watched.none_live_in_silence(&what);
                    }
                }
            }
        }
        manner.set(&case);
        kill(dead);
        let restarts = |fault: &Fault| matches!(fault, Fault::Restarts(_));
        if faults.iter().any(restarts) {
            case.lab.announce(LAB);
        }
        look(within, &what);
        // Of an object that was silent meanwhile, or slow, more must be found.
        let touched = |input: u32| {
            faults.iter().any(|fault| match fault {
                Fault::Object(at) | Fault::Property(at, _) | Fault::SlowObject(at, _) => {
                    *at == input
                }
                _ => false,
            })
        };
        for held in &mut watched.held {
            held.fresh |= was == Some(held.input) || touched(held.input);
        }

        // How often to ask is known from the time before, unless the device
        // was quicker meanwhile; and only the silent object is in doubt,
        // unless a few of the requests were lost. That bound counts on polls
        // no further apart than a silent device's waits.
        let obscures = |fault: &Fault| {
            matches!(
                fault,
                Fault::Slow(_)
                    | Fault::Loses(_)
                    | Fault::Flaky(_)
                    | Fault::Drops(_)
                    | Fault::Together(..)
                    | Fault::Unsent { .. }
            )
        };
        let one_hub = watched.hubs.len() == 1;
        let near = every <= MINUTE;
        let known = phase > 0 && rpm && one_hub && near && !faults.iter().any(obscures);
        let healed = Instant::now();
        // By then the last request that went before has timed out, and the
        // probe after it is answered, at once by some slow devices; a
        // renewal may have gone between them.
        let quick = manner.question || manner.above.is_some();
        let probe = if quick {
            Duration::ZERO
        } else {
            step + manner.late
        };
        let given_up = case.one + manner.late + probe;
        let mut found = None;
        // The requests that went before have ended by then too.
        while healed.elapsed() <= case.budget || !watched.others(dead).all(|held| held.read(healed))
        {
            assert!(
                healed.elapsed() <= within,
                "{what}: not back within {within:?}: {:?}",
                watched.states()
            );
            // A silent device gets no poll before it is known to be back.
            if found.is_none() && case.lab.sent(RPM, healed) > 0 {
                found = Some(Instant::now());
            }
            // One whose ask alone went before this, and was lost, is taken
            // for silent as the probe after that is answered; it may not be
            // read before its fourth ask. And one whose slot another takes
            // meanwhile is read by the next poll.
            let mut capped = Vec::new();
            for held in &mut watched.held {
                let why = held.lease.snapshot().why;
                let silent = matches!(why, Some(Why::Unanswered));
                held.fresh |= silent && healed.elapsed() <= given_up;
                if held.age() <= longest && held.polled > Some(healed) {
                    capped.push((held.hub, held.input));
                }
            }
            let late = known && found.is_some_and(|found| found.elapsed() > finding);
            let read = |held: &mut Held| {
                let capped = capped.contains(&(held.hub, held.input));
                held.fresh || capped || held.read(healed)
            };
            assert!(
                !late || watched.others(dead).all(read),
                "{what}: found, but not read within {finding:?}: {:?}",
                watched.states()
            );
            tokio::time::sleep(TICK).await;
        }
        for held in &mut watched.held {
            (held.fresh, held.out, held.polled) = (false, None, None);
        }
        look(good, &what);
        // They stay so, each polled point read in each interval; or, with an
        // object silent, are away for no longer than finding it takes.
        let finds = dead.map_or(Duration::ZERO, |_| finding);
        watched.stay(good, dead, (finds, longest), &what).await;
        look(MINUTE, &what);
    }
    // The device takes every size again, so within the hour the test of a
    // limit its silence taught is answered, if the points still fill it.
    if case.lab.client.rpm_limit(&case.lab.at).is_some() {
        let hour = 60 * MINUTE + 2 * finding;
        look(hour, &what);
        tokio::time::sleep(hour).await;
        let limit = case.lab.client.rpm_limit(&case.lab.at);
        assert_eq!(limit, None, "{what}: a limit stays");
    }
    let Watched { hubs, held, .. } = watched;
    drop((held, meters));
    *case.lab.quirks.late.lock().unwrap() = Default::default();
    case.lab.silent(|silent| silent.objects.clear());
    settle().await;
    for hub in hubs.into_iter().skip(1) {
        assert!(hub.shutdown(MINUTE).await);
    }
    case.lab.stop().await;
}

#[test]
fn whatever_else_happens_only_a_silent_object_is_away() {
    passes(runs(&FOUND, SEEDS, PHASES).step_by(2), run);
}

#[test]
fn whatever_else_happens_only_a_silent_object_is_away_2() {
    passes(runs(&FOUND, SEEDS, PHASES).skip(1).step_by(2), run);
}
