//! A hub's 20 devices that answer and 30 silent ones behind one router
//! (#3270), beside an application that reads a silent one without a pause,
//! units, and a rate that others use up: how old the values of those that
//! answer get, and whether each of them goes on. The clock is paused; where
//! the devices' polls begin is drawn from a seed.

use std::ops::Range;

use bacnet_types::error::Error;

use super::super::queue_random_tests::seeds;
use super::super::share_tests::{Answers, row};
use super::super::tests::at;
use super::super::unit_tests::{Log, SECOND, ms};
use super::super::*;
use super::doubt_tests::{LIVE, SILENT};
use super::random_tests::Rng;
use super::tests::{sends, there};
use crate::watch::test_cases::by_case;

/// How a hub asks.
#[derive(Clone, Copy)]
struct Hub {
    timeout: Duration,
    attempts: u32,
    every: Duration,
}

const DEFAULTS: Hub = Hub {
    timeout: Duration::from_secs(6),
    attempts: 4,
    every: Duration::from_secs(10),
};

const THREE_SECONDS: Hub = Hub {
    timeout: Duration::from_secs(3),
    attempts: 1,
    every: Duration::from_secs(5),
};

/// How long the application's requests to the silent device are out, and
/// whether it drops them then.
#[derive(Clone, Copy)]
enum Reads {
    /// All attempts that the hub has too.
    WholeBudget,
    For(u64),
    GivesUpAfter(u64),
}

/// When each of a kind of requests was asked for and went.
type Waits = Arc<Mutex<Vec<(Instant, Instant)>>>;

/// The longest of `waits` that began in the part of the time between `from`
/// and `until`.
fn longest(waits: &Waits, from: Instant, until: Instant) -> Duration {
    let waits = waits.locked();
    let there = waits
        .iter()
        .filter(|(asked, _)| (from..until).contains(asked));
    there
        .map(|(asked, went)| *went - *asked)
        .max()
        .unwrap_or_default()
}

/// How many of `waits` ended in each whole minute from `from` on, at least.
fn least_a_minute(waits: &Waits, from: Instant) -> usize {
    let waits = waits.locked();
    let minutes = (Instant::now() - from).as_secs() / 60;
    let in_minute = |minute: u64| {
        let begin = from + ms(minute * 60_000);
        let went = waits.iter().map(|(_, went)| *went);
        went.filter(|went| (begin..begin + 60 * SECOND).contains(went))
            .count()
    };
    (0..minutes).map(in_minute).min().unwrap()
}

struct Lab {
    limits: Arc<RequestLimits>,
    hub: Hub,
    rng: Rng,
    /// Of each device that answers, when it did.
    answers: Arc<Mutex<Vec<Vec<Instant>>>>,
}

impl Lab {
    /// Both kinds of devices, polled and asked from now on, and settled in.
    async fn new(hub: Hub, rate: u32, seed: u64) -> Self {
        let mut lab = Self {
            limits: Arc::new(RequestLimits::new(rate)),
            hub,
            rng: Rng(seed + 1),
            answers: Arc::default(),
        };
        for device in 0..20 {
            lab.answers.locked().push(Vec::new());
            lab.polls(device);
        }
        for device in 100..130 {
            lab.asks(device);
        }
        lab
    }

    /// Polls `device`, which answers after 150 ms.
    fn polls(&mut self, device: u32) {
        let begins = ms(self.rng.below(self.hub.every.as_millis() as u64));
        let (limits, answers, every) = (
            Arc::clone(&self.limits),
            Arc::clone(&self.answers),
            self.hub.every,
        );
        tokio::spawn(async move {
            tokio::time::sleep(begins).await;
            loop {
                let next = Instant::now() + every;
                let turn = limits.hub_turn(&there(device), LIVE).await.unwrap();
                sends(&turn, ms(150), true).await;
                drop(turn);
                answers.locked()[device as usize].push(Instant::now());
                tokio::time::sleep_until(next).await;
            }
        });
    }

    /// Asks the silent `device` again and again, after waits of up to a
    /// minute, and each fourth time with all attempts.
    fn asks(&mut self, device: u32) {
        let begins = ms(self.rng.below(60_000));
        let (limits, hub) = (Arc::clone(&self.limits), self.hub);
        tokio::spawn(async move {
            tokio::time::sleep(begins).await;
            let mut wait = 10 * SECOND;
            let mut ask = 0;
            loop {
                ask += 1;
                let turn = limits.hub_turn(&there(device), SILENT).await.unwrap();
                let whole = ask % 4 == 0 && !turn.unit_waits();
                let attempts = if whole { hub.attempts } else { 1 };
                sends(&turn, hub.timeout * attempts, false).await;
                drop(turn);
                tokio::time::sleep(wait).await;
                wait = (2 * wait).min(60 * SECOND);
            }
        });
    }

    /// An application that reads the first silent device without a pause.
    fn reads(&self, reads: Reads) -> Waits {
        let waits = Waits::default();
        let (limits, hub, went) = (Arc::clone(&self.limits), self.hub, Arc::clone(&waits));
        tokio::spawn(async move {
            loop {
                let asked = Instant::now();
                let turn = limits.turn(&there(100)).await.unwrap();
                went.locked().push((asked, Instant::now()));
                match reads {
                    Reads::WholeBudget => sends(&turn, hub.timeout * hub.attempts, false).await,
                    Reads::For(time) => sends(&turn, ms(time), false).await,
                    Reads::GivesUpAfter(time) => {
                        let never = std::future::pending::<Result<(), Error>>();
                        let given_up = tokio::time::timeout(ms(time), turn.send(never)).await;
                        assert!(given_up.is_err());
                    }
                }
            }
        });
        waits
    }

    /// Units of `requests` one after another without a pause, each request
    /// answered after 150 ms, to device `first` on `network` and the six
    /// after it in turn.
    fn units(&self, (network, first): (u16, u32), requests: u32) -> Waits {
        let answers = vec![(ms(150), true); requests as usize];
        units(&self.limits, (network, first), answers)
    }

    /// The longest time from `from` on between two answers of a device, or
    /// since its last one.
    fn oldest(&self, from: Instant) -> Duration {
        let now = Instant::now();
        let all = self.answers.locked();
        let ages = all.iter().flat_map(|times| {
            let before = times.iter().filter(|time| **time < from).max();
            let since: Vec<_> = before
                .into_iter()
                .chain(times.iter().filter(|time| **time >= from))
                .chain([&now])
                .collect();
            let ages: Vec<_> = since.windows(2).map(|two| *two[1] - *two[0]).collect();
            ages
        });
        ages.max().unwrap()
    }
}

/// Units one after another without a pause, to device `first` on `network`
/// and the six after it in turn; each request is out as `requests` say, and
/// answered or not.
fn units(
    limits: &Arc<RequestLimits>,
    (network, first): (u16, u32),
    requests: Vec<(Duration, bool)>,
) -> Waits {
    let waits = Waits::default();
    let (limits, went) = (Arc::clone(limits), Arc::clone(&waits));
    tokio::spawn(async move {
        let mut unit = 0;
        loop {
            let device = at(network, first + unit % 7);
            unit += 1;
            let mut asked = Some(Instant::now());
            let all = async {
                for (time, answered) in &requests {
                    let turn = limits.turn(&device).await?;
                    let first = asked.take().map(|asked| (asked, Instant::now()));
                    went.locked().extend(first);
                    sends(&turn, *time, *answered).await;
                }
                Ok(())
            };
            let ended: Result<(), TogetherError> =
                limits.together(&device, 600 * SECOND, all).await;
            ended.unwrap();
        }
    });
    waits
}

/// An application's own requests to `device` without a pause, each answered
/// after `answer`.
fn own(limits: &Arc<RequestLimits>, device: DeviceAddress, answer: Duration) -> Waits {
    let waits = Waits::default();
    let (limits, went) = (Arc::clone(limits), Arc::clone(&waits));
    tokio::spawn(async move {
        loop {
            let asked = Instant::now();
            let turn = limits.turn(&device).await.unwrap();
            went.locked().push((asked, Instant::now()));
            sends(&turn, answer, true).await;
        }
    });
    waits
}

/// The lab's seeds by default. The bounds hold for three (`QUEUE_SEEDS=0..3`).
const FEW: Range<u64> = 0..1;

/// How long the lab runs before anything is measured.
const SETTLES: Duration = Duration::from_secs(300);

const READERS: [(Hub, Reads, u32); 4] = [
    (DEFAULTS, Reads::WholeBudget, 60),
    (THREE_SECONDS, Reads::WholeBudget, 15),
    (THREE_SECONDS, Reads::For(900), 15),
    (THREE_SECONDS, Reads::GivesUpAfter(900), 15),
];

/// The reader of a silent device leaves the path to the others for as long
/// as its last request had it, however short its timeout is and whether it
/// waits for that or not. So the values stay young for an hour, and it goes
/// on.
async fn a_reader_of_a_silent_device_leaves_values_young((hub, reads, oldest): (Hub, Reads, u32)) {
    for seed in seeds(FEW) {
        let lab = Lab::new(hub, 0, seed).await;
        let own = lab.reads(reads);
        tokio::time::sleep(SETTLES).await;
        let from = Instant::now();
        tokio::time::sleep(3_600 * SECOND).await;
        let (age, own) = (lab.oldest(from), least_a_minute(&own, from));
        assert!(age <= oldest * SECOND, "{seed}: {age:?}");
        assert!(own >= 1, "{seed}: {own} own requests in a minute");
    }
}

by_case!(
    a_reader_of_a_silent_device_leaves_values_young in READERS:
    defaults,
    three_seconds,
    of_900_ms,
    given_up_after_900_ms,
);

const BESIDE_UNITS: [(Hub, u32, u32); 2] = [(DEFAULTS, 56, 37), (THREE_SECONDS, 34, 10)];

/// The same reader for five minutes beside two routines of units without a
/// pause behind the router and 40 local devices polled as often as those
/// there, at ten requests a second: all of them go on. The bounds are
/// the worst of the model of the rules (46 and 29 s, 31 and 7 s) and one
/// interval and timeout more.
async fn a_reader_units_and_a_busy_rate_all_go_on((hub, oldest, unit): (Hub, u32, u32)) {
    for seed in seeds(FEW) {
        let lab = Lab::new(hub, 10, seed).await;
        let local = (1..=40).map(|device| at(0, device));
        let _local = Answers::of(&lab.limits, local, (hub.every, ms(150))).await;
        let own = lab.reads(Reads::WholeBudget);
        tokio::time::sleep(SETTLES).await;
        let from = Instant::now();
        let routines = [900, 910].map(|first| lab.units((5, first), 3));
        tokio::time::sleep(300 * SECOND).await;
        let now = Instant::now();
        let age = lab.oldest(from);
        let waited = routines.each_ref().map(|units| longest(units, from, now));
        let own = least_a_minute(&own, from);
        let went = routines.each_ref().map(|units| least_a_minute(units, from));
        let case =
            format!("{seed}: {age:?}, units waited {waited:?}, {went:?} a minute, {own} own");
        assert!(age <= oldest * SECOND, "{case}");
        assert!(
            waited.iter().all(|waited| *waited <= unit * SECOND),
            "{case}"
        );
        assert!(own >= 1 && went.iter().all(|went| *went >= 1), "{case}");
    }
}

by_case!(a_reader_units_and_a_busy_rate_all_go_on in BESIDE_UNITS: defaults, three_seconds);

const READS: [&[Reads]; 2] = [
    &[Reads::WholeBudget],
    &[Reads::WholeBudget, Reads::For(900)],
];

/// Beside such a reader, and beside two of which one has a timeout of its
/// own of 900 ms, a unit of three every ten seconds doesn't wait longer and
/// longer: after 20 minutes as long as in the first five.
async fn units_dont_pile_up_beside_a_reader_of_a_silent_device(readers: &[Reads]) {
    for seed in seeds(FEW) {
        let lab = Lab::new(DEFAULTS, 0, seed).await;
        let _own: Vec<_> = readers.iter().map(|reads| lab.reads(*reads)).collect();
        tokio::time::sleep(SETTLES).await;
        let from = Instant::now();
        // A unit that is late doesn't put the next one off.
        let units = Waits::default();
        for unit in 0..120 {
            let (limits, units) = (Arc::clone(&lab.limits), Arc::clone(&units));
            tokio::spawn(async move {
                let asked = from + unit * 10 * SECOND;
                tokio::time::sleep_until(asked).await;
                let device = there(900 + unit % 7);
                let all = async {
                    drop(limits.turn(&device).await?);
                    units.locked().push((asked, Instant::now()));
                    row(&limits, &Log::new(), &device, 3, ms(150)).await
                };
                limits.together(&device, 600 * SECOND, all).await.unwrap();
            });
        }
        tokio::time::sleep(1_260 * SECOND).await;
        assert_eq!(units.locked().len(), 120, "{seed}: each went");
        let first = longest(&units, from, from + 300 * SECOND);
        let later = longest(&units, from + 300 * SECOND, from + 1_200 * SECOND);
        assert!(later <= first + SECOND, "{seed}: {first:?}, then {later:?}");
    }
}

by_case!(units_dont_pile_up_beside_a_reader_of_a_silent_device in READS: one_reader, two_readers);

/// Units of nine behind the router and on the local network, both without a
/// pause, and polls in both places at ten requests a second: no unit waits
/// longer than 15 s.
#[tokio::test(start_paused = true)]
async fn units_of_nine_behind_a_router_dont_wait_long() {
    for polled in [0, 40] {
        let limits = Arc::new(RequestLimits::new(10));
        let local = (1..=40).map(|device| at(0, device));
        let routed = (1..=polled).map(there);
        let _answers = Answers::of(&limits, local.chain(routed), (5 * SECOND, ms(50))).await;
        let lab = Lab {
            limits,
            hub: DEFAULTS,
            rng: Rng(1),
            answers: Arc::default(),
        };
        tokio::time::sleep(30 * SECOND).await;
        let from = Instant::now();
        let routines = [0, 5].map(|network| lab.units((network, 900), 9));
        tokio::time::sleep(600 * SECOND).await;
        let waited = routines.map(|units| longest(&units, from, Instant::now()));
        assert!(
            waited.iter().all(|waited| *waited <= 15 * SECOND),
            "{polled}: {waited:?}"
        );
    }
}

/// 15 devices behind the router are polled every five seconds beside units
/// without a pause: of three requests, of nine, and of one that goes
/// unanswered for three seconds. No value is older than ten seconds. With an
/// application's own requests there too all three go on, and the polls have
/// at least a fifth of the path's time.
async fn values_behind_a_router_stay_young_beside_units(
    (count, out, answered): (usize, Duration, bool),
) {
    let requests = vec![(out, answered); count];
    for with_own in [false, true] {
        let limits = Arc::new(RequestLimits::new(0));
        let mut lab = Lab {
            limits,
            hub: THREE_SECONDS,
            rng: Rng(7),
            answers: Arc::default(),
        };
        for device in 0..15 {
            lab.answers.locked().push(Vec::new());
            lab.polls(device);
        }
        tokio::time::sleep(30 * SECOND).await;
        let from = Instant::now();
        let units = units(&lab.limits, (5, 900), requests.clone());
        let own = with_own.then(|| own(&lab.limits, there(500), ms(150)));
        tokio::time::sleep(600 * SECOND).await;
        let polls: usize = lab
            .answers
            .locked()
            .iter()
            .map(|times| times.iter().filter(|time| **time >= from).count())
            .sum();
        let age = lab.oldest(from);
        let case = format!(
            "{} requests, {with_own}: {age:?}, {polls} polls",
            requests.len()
        );
        let least = own.map_or(1, |own| least_a_minute(&own, from));
        assert!(least_a_minute(&units, from) >= 1 && least >= 1, "{case}");
        match with_own {
            false => assert!(age <= 10 * SECOND, "{case}"),
            true => assert!(polls as u32 * ms(150) >= 120 * SECOND, "{case}"),
        }
    }
}

/// How many requests a unit has, how long each is out, and if it is answered.
const BESIDE_VALUES: [(usize, Duration, bool); 3] = [
    (3, Duration::from_millis(150), true),
    (9, Duration::from_millis(150), true),
    (1, Duration::from_secs(3), false),
];

by_case!(
    values_behind_a_router_stay_young_beside_units in BESIDE_VALUES:
    of_three,
    of_nine,
    of_one_unanswered,
);

/// Units on the local network and units behind the router, and an
/// application's own requests there, all without a pause at ten requests a
/// second: each of the three goes on for ten minutes.
#[tokio::test(start_paused = true)]
async fn local_units_dont_stop_those_behind_a_router() {
    let limits = Arc::new(RequestLimits::new(10));
    let from = Instant::now();
    let three = vec![(ms(50), true); 3];
    let routines = [0, 5].map(|network| units(&limits, (network, 900), three.clone()));
    let own = own(&limits, there(500), ms(50));
    tokio::time::sleep(600 * SECOND).await;
    let [local, routed] = routines.map(|units| least_a_minute(&units, from));
    let own = least_a_minute(&own, from);
    let case = format!("{local} local units a minute, {routed} behind the router, {own} own");
    assert!(local >= 30 && routed >= 30 && own >= 60, "{case}");
}
