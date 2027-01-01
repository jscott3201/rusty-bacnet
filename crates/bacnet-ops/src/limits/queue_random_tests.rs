//! Random units, renewals of subscriptions and other requests at a rate
//! (#3270, #3237, #3241), and a judge that knows the rules and none of the
//! queue: from when each request was asked for, went and ended it counts what
//! is owed, and says who could have gone at each place. The clock is paused,
//! so a seed gives the same each time.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::OnceLock;

use super::hub::{HubAsk, Whom};
use super::path::random_tests::Rng;
use super::renewal_tests::nothing_left;
use super::renewals::Renewal;
use super::tests::at;
use super::unit_tests::{SECOND, ms};
use super::*;
use crate::watch::test_cases::by_case;

mod judge;

use self::judge::{
    judge_between, judge_ends, judge_line, judge_order, judge_places, judge_turnless, judge_turns,
    judge_waits,
};

/// How long the tasks of a seed run.
const RUN: Duration = Duration::from_secs(120);

/// The seeds that each test runs. The first two found the faults that random
/// ones found as the queue was written, which then passed 300. For a search by
/// hand `QUEUE_SEEDS` gives a range in their place, about 0.1 s for a seed:
///
/// ```text
/// QUEUE_SEEDS=0..300 cargo nextest run -p bacnet-ops --lib queue_random
/// ```
const SEEDS: Range<u64> = 0..12;

/// The seeds that `QUEUE_SEEDS` gives, or `few`.
pub(super) fn seeds(few: Range<u64>) -> Range<u64> {
    let Ok(range) = std::env::var("QUEUE_SEEDS") else {
        return few;
    };
    let (from, to) = range.split_once("..").expect("a range, as 0..300");
    let seed = |text: &str| text.parse().expect("a seed");
    seed(from)..seed(to)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A unit's first request, and its later ones.
    First,
    Later,
    Own,
    /// A hub's, to a device that answered.
    Watch,
    /// One to its network and to no device, as a Who-Is: it takes no turn.
    Turnless,
    /// Of a subscription, by when it is urgent and when that ends.
    Renewal(Instant, Instant),
}

impl Kind {
    fn is_renewal(self) -> bool {
        matches!(self, Self::Renewal(..))
    }

    /// The end of its subscription, for a renewal that is urgent at `now`.
    fn urgent(self, now: Instant) -> Option<Instant> {
        match self {
            Self::Renewal(urgent, ends) if urgent <= now => Some(ends),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
struct Asked {
    kind: Kind,
    /// Which task's.
    of: u32,
    network: u16,
    device: u32,
    asked: Instant,
    went: Option<Instant>,
    /// When it was answered or dropped.
    ended: Option<Instant>,
    /// For a unit's: when the unit was over.
    unit: Option<Arc<OnceLock<Instant>>>,
}

impl Asked {
    /// Whether it waited for its turn at `now`, not only from then on.
    fn waits(&self, now: Instant) -> bool {
        let gone = self.went.or(self.ended);
        self.asked < now && gone.is_none_or(|gone| gone > now)
    }

    /// Until when it kept its device to itself: a unit's until that is over.
    fn keeps_until(&self) -> Option<Instant> {
        match &self.unit {
            Some(over) => over.get().copied(),
            None => self.ended,
        }
    }

    /// Whether its device was its own at `now`, or its unit's.
    fn keeps(&self, now: Instant) -> bool {
        let from = self.went.is_some_and(|went| went < now);
        from && self.keeps_until().is_none_or(|until| until > now)
    }
}

type Books = Arc<Mutex<Vec<Asked>>>;

/// One request, written down in `books`.
async fn request(
    limits: &RequestLimits,
    books: &Books,
    asked: Asked,
    answer: Duration,
) -> Result<(), TogetherError> {
    /// Ends the request with this index, also as it is dropped.
    struct Ends<'a>(&'a Books, usize);
    impl Drop for Ends<'_> {
        fn drop(&mut self) {
            self.0.locked()[self.1].ended = Some(Instant::now());
        }
    }
    let device = at(asked.network, asked.device);
    let (kind, network) = (asked.kind, asked.network);
    let index = {
        let mut books = books.locked();
        books.push(asked);
        books.len() - 1
    };
    let ends = Ends(books, index);
    let hub = HubAsk {
        to: Whom::Answering,
        number: None,
    };
    let turn = match kind {
        Kind::Watch => Some(limits.hub_turn(&device, hub).await?),
        Kind::Turnless => {
            limits.without_turn(Some(network)).await?;
            None
        }
        Kind::Renewal(urgent, ends) => {
            let number = limits.number();
            let renewal = Renewal {
                number,
                urgent,
                ends,
            };
            let gate = limits.device_gate(&device);
            // As the client does, which has a timer of its own.
            let wait = tokio::time::timeout_at(ends, limits.renewal(renewal, &gate));
            Some(wait.await.ok().flatten().ok_or(TogetherError::TimeOver)?)
        }
        _ => Some(limits.turn(&device).await?),
    };
    books.locked()[index].went = Some(Instant::now());
    // Without a turn nothing is held until it is answered.
    if turn.is_some() {
        tokio::time::sleep(answer).await;
    }
    drop(ends);
    drop(turn);
    Ok(())
}

/// What the tasks of a seed do.
#[derive(Clone, Copy)]
struct Plan {
    /// Each unit has one request more than a number below this.
    size: u64,
    answers: u64,
    pause: u64,
    devices: u64,
}

/// A task: units, or requests of one kind that are no unit's, until it is
/// stopped. Some are given up while they wait or are out.
async fn task(
    limits: Arc<RequestLimits>,
    books: Books,
    (of, network, kind): (u32, u16, Kind),
    plan: Plan,
    mut rng: Rng,
) {
    let units = kind == Kind::First;
    loop {
        tokio::time::sleep(ms(rng.below(plan.pause))).await;
        let device = rng.below(plan.devices) as u32;
        let over = units.then(|| Arc::new(OnceLock::new()));
        let asked = |kind| Asked {
            kind,
            of,
            network,
            device,
            asked: Instant::now(),
            went: None,
            ended: None,
            unit: over.clone(),
        };
        let gives_up = rng.below(10) == 0;
        let patience = ms(1 + rng.below(3_000));
        let answers: Vec<_> = (0..=rng.below(plan.size))
            .map(|_| ms(1 + rng.below(plan.answers)))
            .collect();
        let all = async {
            if !units {
                return request(&limits, &books, asked(kind), answers[0]).await;
            }
            let there = at(network, device);
            let unit = async {
                for (i, answer) in answers.iter().enumerate() {
                    let kind = if i == 0 { Kind::First } else { Kind::Later };
                    request(&limits, &books, asked(kind), *answer).await?;
                }
                Ok(())
            };
            limits.together(&there, 600 * SECOND, unit).await
        };
        match gives_up {
            true => drop(tokio::time::timeout(patience, all).await),
            false => all.await.unwrap(),
        }
        if let Some(over) = over {
            over.set(Instant::now()).unwrap();
        }
    }
}

/// The subscriptions of a seed: how many on which network, how long each
/// lasts, how long before its end it is renewed, and at how many devices they
/// are, the first ones of the units and the others.
#[derive(Clone, Copy)]
struct Subscriptions {
    on: &'static [(u16, u64)],
    lifetime: Duration,
    margin: Duration,
    devices: u64,
}

/// A task: one subscription, which is renewed until it is stopped. One that
/// ends as its renewal was too late is made anew after a while. Some renewals
/// are given up while they wait or are out.
async fn subscription(
    limits: Arc<RequestLimits>,
    books: Books,
    (of, network): (u32, u16),
    all: Subscriptions,
    (mut rng, answers): (Rng, u64),
) {
    let device = rng.below(all.devices) as u32;
    let early = |rng: &mut Rng| all.lifetime.mul_f64(rng.below(1_000) as f64 / 1_000.0);
    // As if it had been made some time ago.
    let mut ends = Instant::now() + early(&mut rng).max(all.margin);
    loop {
        tokio::time::sleep_until(ends - all.margin).await;
        let now = Instant::now();
        let asked = Asked {
            kind: Kind::Renewal(ends - all.margin / 2, ends),
            of,
            network,
            device,
            asked: now,
            went: None,
            ended: None,
            unit: None,
        };
        let answer = ms(1 + rng.below(answers));
        let renewal = request(&limits, &books, asked, answer);
        let answered = match rng.below(20) {
            0 => tokio::time::timeout(ms(rng.below(5_000)), renewal).await,
            _ => Ok(renewal.await),
        };
        ends = match answered {
            Ok(Ok(())) => Instant::now() - answer + all.lifetime,
            _ => Instant::now() + early(&mut rng) + all.margin,
        };
    }
}

/// All requests of `tasks`, each on a network and of a kind, in so long.
async fn run(
    limits: RequestLimits,
    tasks: &[(u16, Kind)],
    plan: Plan,
    rng: &mut Rng,
    time: Duration,
) -> Vec<Asked> {
    run_with(limits, tasks, None, plan, rng, time).await
}

/// The same beside `subscriptions`.
async fn run_with(
    limits: RequestLimits,
    tasks: &[(u16, Kind)],
    subscriptions: Option<Subscriptions>,
    plan: Plan,
    rng: &mut Rng,
    time: Duration,
) -> Vec<Asked> {
    let limits = Arc::new(limits);
    let books = Books::default();
    let mut running = Vec::new();
    for (of, (network, kind)) in tasks.iter().enumerate() {
        let state = (Arc::clone(&limits), Arc::clone(&books));
        let seed = Rng(rng.below(u64::MAX) | 1);
        let task = task(state.0, state.1, (of as u32, *network, *kind), plan, seed);
        running.push(tokio::spawn(task));
    }
    if let Some(all) = subscriptions {
        let networks = all.on.iter();
        let networks = networks.flat_map(|(network, count)| (0..*count).map(|_| *network));
        for network in networks {
            let of = (running.len() as u32, network);
            let state = (Arc::clone(&limits), Arc::clone(&books));
            let seed = Rng(rng.below(u64::MAX) | 1);
            let one = subscription(state.0, state.1, of, all, (seed, plan.answers));
            running.push(tokio::spawn(one));
        }
    }
    tokio::time::sleep(time).await;
    let asked = books.locked().clone();
    // So that what is dropped now isn't in them.
    let asked = asked.iter().map(|one| Asked {
        unit: one
            .unit
            .as_ref()
            .map(|over| Arc::new(OnceLock::clone(over))),
        ..one.clone()
    });
    let mut asked: Vec<_> = asked.collect();
    for task in running {
        task.abort();
        let _ = task.await;
    }
    nothing_left(&limits);
    asked.sort_by_key(|asked| (asked.went.is_none(), asked.went));
    asked
}

fn plan(rng: &mut Rng) -> Plan {
    let of = |rng: &mut Rng, all: [u64; 3]| all[rng.below(3) as usize];
    Plan {
        size: of(rng, [1, 4, 12]),
        answers: of(rng, [30, 150, 900]),
        pause: of(rng, [40, 400, 4_000]),
        devices: of(rng, [3, 12, 60]),
    }
}

/// On the local network, at the global rate or at the network's own.
#[tokio::test(start_paused = true)]
async fn each_place_goes_to_the_one_the_rules_say() {
    let mut judged = 0;
    for seed in seeds(SEEDS) {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + 1);
        let of_network = rng.below(2) == 0;
        let limits = match of_network {
            false => RequestLimits::new(10),
            true => RequestLimits::new(0).with_network_rates(10, []),
        };
        let tasks = [
            (Kind::First, 1 + rng.below(8)),
            (Kind::Own, 1 + rng.below(20)),
        ];
        let tasks = tasks
            .map(|(kind, count)| vec![(0, kind); count as usize])
            .concat();
        let plan = plan(&mut rng);
        let asked = run(limits, &tasks, plan, &mut rng, RUN).await;
        let what = format!("seed {seed}");
        judge_places(
            &asked,
            ms(if of_network { 0 } else { 100 }),
            |_| ms(100),
            &what,
        );
        judged += judge_order(&asked, &what);
    }
    // The judge had enough to say.
    let seeds = seeds(SEEDS);
    assert!(
        judged > 500 * (seeds.end - seeds.start) as usize,
        "{judged}"
    );
}

/// Subscriptions beside units and own requests on the local network, at the
/// global rate or its own: each place goes to the one that the rules say,
/// none goes too late, and as many are carried as there are places for.
#[tokio::test(start_paused = true)]
async fn renewals_go_as_the_rules_say() {
    let (mut judged, mut renewed, mut lost) = (0, 0, 0);
    let runs = seeds(SEEDS);
    for seed in runs.clone() {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + 1);
        let of_network = rng.below(2) == 0;
        let limits = match of_network {
            false => RequestLimits::new(10),
            true => RequestLimits::new(0).with_network_rates(10, []),
        };
        let tasks = [(Kind::First, rng.below(4)), (Kind::Own, rng.below(20))];
        let tasks = tasks.map(|(kind, count)| vec![(0, kind); count as usize]);
        let plan = plan(&mut rng);
        let subscriptions = subscriptions(&mut rng, plan, &[&[(0, 20)], &[(0, 90)], &[(0, 300)]]);
        let all = (&tasks.concat(), Some(subscriptions));
        let end = Instant::now() + RUN;
        let asked = run_with(limits, all.0, all.1, plan, &mut rng, RUN).await;
        let what = format!("seed {seed}");
        let global = ms(if of_network { 0 } else { 100 });
        judge_places(&asked, global, |_| ms(100), &what);
        judged += judge_order(&asked, &what);
        judge_waits(&asked, end, &what);
        let (went, late) = judge_ends(&asked, &what);
        (renewed, lost) = (renewed + went, lost + late);
    }
    // The judge had enough to say, and saw some too late.
    let runs = (runs.end - runs.start) as usize;
    assert!(judged > 500 * runs, "{judged}");
    assert!(renewed > 200 * runs && lost > 5 * runs, "{renewed} {lost}");
}

/// One of `all`, with the other numbers at random.
fn subscriptions(rng: &mut Rng, plan: Plan, all: &[&'static [(u16, u64)]]) -> Subscriptions {
    let of = |rng: &mut Rng, all: [u64; 2]| all[rng.below(2) as usize];
    Subscriptions {
        on: all[rng.below(all.len() as u64) as usize],
        lifetime: SECOND * of(rng, [30, 60]) as u32,
        margin: SECOND * of(rng, [5, 15]) as u32,
        devices: plan.devices,
    }
}

/// Subscriptions on every network, two of them behind routers, beside units,
/// own requests and a hub's polls: no place stays empty, none goes too late,
/// a network with a path or a rate of its own gives the others every fourth
/// of its turns, and nobody waits for long.
#[tokio::test(start_paused = true)]
async fn renewals_and_others_have_their_turns_on_any_network() {
    for seed in seeds(SEEDS) {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + 2);
        let mut tasks = Vec::new();
        for (network, kind, most) in [
            (0, Kind::First, 3),
            (0, Kind::Own, 6),
            (0, Kind::Watch, 9),
            (5, Kind::First, 3),
            (5, Kind::Own, 3),
            (5, Kind::Watch, 6),
            (6, Kind::Watch, 3),
        ] {
            tasks.extend(vec![(network, kind); rng.below(most) as usize]);
        }
        let plan = plan(&mut rng);
        let loads: [&[_]; 3] = [
            &[(0, 30), (5, 10), (6, 3)],
            &[(0, 10), (5, 60), (6, 10)],
            &[(5, 100)],
        ];
        let subscriptions = subscriptions(&mut rng, plan, &loads);
        let local = [0, 5][rng.below(2) as usize];
        let limits = RequestLimits::new(10).with_network_rates(0, [(0, local), (6, 2)]);
        let end = Instant::now() + RUN;
        let asked = run_with(limits, &tasks, Some(subscriptions), plan, &mut rng, RUN).await;
        let of = |network| match network {
            0 if local > 0 => SECOND / local,
            6 => ms(500),
            _ => Duration::ZERO,
        };
        let what = format!("seed {seed}");
        judge_places(&asked, ms(100), of, &what);
        judge_ends(&asked, &what);
        for network in [0, 5, 6].into_iter().filter(|n| *n != 0 || local > 0) {
            judge_turns(&asked, network, &what);
        }
        judge_waits(&asked, end, &what);
    }
}

/// Requests without a turn beside all others, on networks that units keep free
/// of them: behind routers, and at a rate of the network's own. One that a new
/// unit there went before goes before the next (#3297), and at a place that is
/// owed, where the network has no rate of its own. Nobody else waits for long.
#[tokio::test(start_paused = true)]
async fn one_without_a_turn_waits_for_one_unit_there() {
    let (mut judged, mut in_line) = (0, 0);
    let runs = seeds(SEEDS);
    for seed in runs.clone() {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + 3);
        let mut tasks = Vec::new();
        for (network, kind, most) in [
            (0, Kind::First, 4),
            (0, Kind::Own, 6),
            (0, Kind::Turnless, 3),
            (5, Kind::First, 4),
            (5, Kind::Own, 3),
            (5, Kind::Watch, 6),
            (5, Kind::Turnless, 4),
            (6, Kind::First, 3),
            (6, Kind::Own, 3),
            (6, Kind::Turnless, 3),
        ] {
            tasks.extend(vec![(network, kind); rng.below(most) as usize]);
        }
        let plan = plan(&mut rng);
        let subscriptions = subscriptions(&mut rng, plan, &[&[], &[(0, 10), (5, 10), (6, 3)]]);
        let local = [0, 5][rng.below(2) as usize];
        let limits = RequestLimits::new(10).with_network_rates(0, [(0, local), (6, 2)]);
        let end = Instant::now() + RUN;
        let asked = run_with(limits, &tasks, Some(subscriptions), plan, &mut rng, RUN).await;
        let of = |network| match network {
            0 if local > 0 => SECOND / local,
            6 => ms(500),
            _ => Duration::ZERO,
        };
        let what = format!("seed {seed}");
        judge_places(&asked, ms(100), of, &what);
        judge_ends(&asked, &what);
        for network in [0, 5, 6].into_iter().filter(|n| *n != 0 || local > 0) {
            judge_turns(&asked, network, &what);
            judged += judge_turnless(&asked, network, &what);
        }
        judge_between(&asked, &what);
        if local == 0 {
            in_line += judge_line(&asked, 5, &what);
        }
        judge_waits(&asked, end, &what);
    }
    // The judge had enough to say.
    let runs = (runs.end - runs.start) as usize;
    assert!(judged > 10 * runs, "{judged}");
    assert!(in_line > 10 * runs, "{in_line}");
}

/// One load on the local network, behind a router and behind one to a slow
/// network, and with `more` polls of a hub everywhere, and mostly a rate of
/// the local network's own: no place stays empty, and neither a rate nor a
/// path has more than it can. The longest that anybody waited on each.
async fn on_any_network(seed: u64, more: bool, time: Duration) -> BTreeMap<u16, Duration> {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + 1);
    let mut tasks = Vec::new();
    for network in [0, 5, 6] {
        for kind in [Kind::First, Kind::Own] {
            tasks.extend(vec![(network, kind); rng.below(5) as usize]);
        }
    }
    let plan = plan(&mut rng);
    let mut local = 0;
    if more {
        for (network, most) in [(0, 20), (5, 20), (6, 5)] {
            tasks.extend(vec![(network, Kind::Watch); rng.below(most) as usize]);
        }
        local = [0, 4, 5][rng.below(3) as usize];
    }
    let limits = RequestLimits::new(10).with_network_rates(0, [(0, local), (6, 2)]);
    let end = Instant::now() + time;
    let asked = run(limits, &tasks, plan, &mut rng, time).await;
    let of = |network| match network {
        0 if local > 0 => SECOND / local,
        6 => ms(500),
        _ => Duration::ZERO,
    };
    judge_places(&asked, ms(100), of, &format!("seed {seed}, {more}"));
    let mut longest = BTreeMap::new();
    for one in &asked {
        let waited = one.went.or(one.ended).unwrap_or(end) - one.asked;
        let there = longest.entry(one.network).or_default();
        *there = waited.max(*there);
    }
    longest
}

/// Nobody waited for more than a minute. Behind router 6, at 2 a second for
/// up to 13 tasks, a unit of slow requests can wait for longer until the
/// others there had the path for as long as it did, and not without an end:
/// for 83 s in the longest of 1,000 seeds.
fn is_quick(longest: &BTreeMap<u16, Duration>) -> bool {
    let most = |network| if network == 6 { 90 } else { 60 } * SECOND;
    let mut all = longest.iter();
    all.all(|(network, longest)| *longest <= most(*network))
}

/// No place stays empty on any network, and nobody waits for long.
#[tokio::test(start_paused = true)]
async fn no_place_stays_empty_on_any_network() {
    for seed in seeds(SEEDS) {
        for more in [false, true] {
            let longest = on_any_network(seed, more, RUN).await;
            assert!(is_quick(&longest), "seed {seed}, {more}: {longest:?}");
        }
    }
}

/// Loads that kept a unit behind a router waiting for as long as they ran
/// (#3290): three found first, which wait for long after 120 s already, and
/// two found by others; and three that need 40 minutes to show it.
const STARVED: [(&[u64], Duration); 4] = [
    (&[78, 85, 144, 675, 770], RUN),
    (&[474], Duration::from_secs(2_400)),
    (&[770], Duration::from_secs(2_400)),
    (&[804], Duration::from_secs(2_400)),
];

async fn nobody_waits_without_an_end((seeds, time): (&[u64], Duration)) {
    for seed in seeds {
        let longest = on_any_network(*seed, false, time).await;
        assert!(is_quick(&longest), "seed {seed}: {longest:?}");
    }
}

by_case!(
    nobody_waits_without_an_end in STARVED:
    in_two_minutes,
    seed_474,
    seed_770,
    seed_804,
);
