//! Random units and other requests at a rate (#3270, #3237), and a judge
//! that knows the rules and none of the queue: from when each request was
//! asked for, went and ended it counts what is owed, and says who could have
//! gone at each place. The clock is paused, so a seed gives the same each
//! time.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::OnceLock;

use super::hub::{HubAsk, Whom};
use super::path::random_tests::Rng;
use super::tests::at;
use super::unit_tests::{SECOND, ms};
use super::*;
use crate::watch::test_cases::by_case;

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

/// Units have so many places in a row at the most while others could go.
const ROW: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A unit's first request, and its later ones.
    First,
    Later,
    Own,
    /// A hub's, to a device that answered.
    Watch,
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
    let kind = asked.kind;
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
        Kind::Watch => limits.hub_turn(&device, hub).await?,
        _ => limits.turn(&device).await?,
    };
    books.locked()[index].went = Some(Instant::now());
    tokio::time::sleep(answer).await;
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

/// All requests of `tasks`, each on a network and of a kind, in so long.
async fn run(
    limits: RequestLimits,
    tasks: &[(u16, Kind)],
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
    assert!(limits.queue.is_idle());
    asked.sort_by_key(|asked| (asked.went.is_none(), asked.went));
    asked
}

/// Each went as soon as it could have: a place after the one before, at both
/// rates, with its device and, behind a router, the path free. And no two
/// had the same device or path at once.
fn judge_places(asked: &[Asked], global: Duration, of: impl Fn(u16) -> Duration, what: &str) {
    let mut last: Option<&Asked> = None;
    let mut on_network: BTreeMap<u16, &Asked> = BTreeMap::new();
    let mut at_device: BTreeMap<(u16, u32), &Asked> = BTreeMap::new();
    for one in asked.iter().filter(|one| one.went.is_some()) {
        let now = one.went.unwrap();
        // One that isn't over yet, at the end of the run, had no successor.
        let over = |until: Option<Instant>| until.unwrap_or(now + SECOND);
        let place = last.map(|last| last.went.unwrap() + global);
        let there = on_network.get(&one.network);
        let its_place = there.map(|there| there.went.unwrap() + of(one.network));
        let path = there
            .filter(|_| one.network != 0)
            .map(|there| over(there.ended));
        let device = at_device.get(&(one.network, one.device));
        let device = device.map(
            |before| match one.kind == Kind::Later && before.of == one.of {
                true => over(before.ended),
                false => over(before.keeps_until()),
            },
        );
        let could = [place, its_place, path, device].into_iter().flatten();
        let could = could.fold(one.asked, Instant::max);
        assert_eq!(now, could, "{what}: {one:?} after {last:?}");
        last = Some(one);
        on_network.insert(one.network, one);
        at_device.insert((one.network, one.device), one);
    }
}

/// A count that may be uncertain, as two things came in the same instant.
#[derive(Debug, Clone, Copy, Default)]
struct Count {
    least: u32,
    most: u32,
}

/// On the local network, at one rate: each place went to the one that the
/// rules say. What waited since the same instant only may have come before
/// the choice or after it, so nothing is said of that.
fn judge_order(asked: &[Asked], what: &str) -> usize {
    let (mut owed, mut row) = (Count::default(), Count::default());
    // What is owed of the places since the last unit began.
    let mut since = Count::default();
    let mut judged = 0;
    // When anything came or ended.
    let instants = asked
        .iter()
        .flat_map(|one| [Some(one.asked), one.ended, one.keeps_until()]);
    let instants: HashSet<Instant> = instants.flatten().collect();
    let ended = asked
        .iter()
        .filter_map(|one| Some((one.device, one.ended?)));
    let ended: HashSet<(u32, Instant)> = ended.collect();
    // Of each task what it asked, one after the other; of each device who
    // had it last.
    let mut tasks: BTreeMap<u32, VecDeque<&Asked>> = BTreeMap::new();
    for one in asked {
        tasks.entry(one.of).or_default().push_back(one);
    }
    for all in tasks.values_mut() {
        all.make_contiguous().sort_by_key(|one| one.asked);
    }
    let mut at_device: BTreeMap<u32, &Asked> = BTreeMap::new();
    let mut last = None;
    for one in asked {
        let Some(now) = one.went else { break };
        for all in tasks.values_mut() {
            let gone = |one: &&Asked| one.went.or(one.ended).is_some_and(|gone| gone <= now);
            while all.front().is_some_and(gone) {
                all.pop_front();
            }
        }
        let tie = instants.contains(&now);
        let free = |other: &Asked| {
            let there = at_device.get(&other.device);
            there.is_none_or(|there| !there.keeps(now))
        };
        let waiting = || {
            let first = tasks.values().filter_map(|all| all.front().copied());
            first.filter(|other| other.waits(now))
        };
        // Of a device only the first that came waits for a place, and none
        // while a unit might have claimed it.
        let unit_at =
            |device| waiting().any(|other| other.kind == Kind::First && other.device == device);
        let others = || waiting().filter(|other| other.kind == Kind::Own && free(other));
        // One at the device of the unit that goes may have been in the queue
        // until that took it over, or not.
        let took = |other: &&Asked| one.kind == Kind::First && other.device == one.device;
        // The next one at a device is in the queue a moment after the one
        // before it was given up, maybe as the place had gone.
        let in_line = |device| !unit_at(device) && !ended.contains(&(device, now));
        let surely = || others().filter(|other| in_line(other.device) && !took(other));
        // If nobody was in the queue as the place came, nothing is owed since
        // the next one did, maybe in this instant.
        let idle = last.is_some_and(|last| now > last + ms(100));
        let before = |other: &Asked| {
            let there = at_device
                .get(&other.device)
                .map(|there| there.keeps_until());
            other.asked < now && there.is_none_or(|until| until.is_some_and(|until| until < now))
        };
        let own = Some(one).filter(|one| one.kind == Kind::Own);
        if idle || tie && !surely().chain(own).any(before) {
            (owed.least, since.least, row.least) = (0, 0, 0);
        }
        let what = || format!("{what}: {one:?}, owed {owed:?}, in a row {row:?}");
        let later = waiting().any(|other| other.kind == Kind::Later);
        // A unit takes a device over from one that waits there, but not twice
        // from the same one: nothing is said of a unit at such a device.
        let own_at = |device| {
            let mut there = waiting().chain([one]);
            there.any(|other| other.kind == Kind::Own && other.device == device)
        };
        let firsts = || waiting().filter(|other| other.kind == Kind::First && free(other));
        let firsts = || firsts().filter(|other| !own_at(other.device));
        if !tie {
            judged += 1;
            match one.kind {
                Kind::Later => {
                    assert!(
                        row.least < ROW || surely().all(|other| other.of == one.of),
                        "{}: too many in a row",
                        what()
                    );
                }
                Kind::First => {
                    assert!(!later, "{}: a later one waits", what());
                    let other = surely().next();
                    assert!(
                        owed.least == 0 || other.is_none(),
                        "{}: {other:?} is owed it",
                        what()
                    );
                    let older = firsts().find(|other| other.asked < one.asked);
                    assert!(older.is_none(), "{}: {older:?} came before", what());
                }
                Kind::Own | Kind::Watch => {
                    assert!(!later || row.most >= ROW, "{}: a later one waits", what());
                    let unit = firsts().next();
                    assert!(
                        unit.is_none() || owed.most > 0 || later,
                        "{}: {unit:?} waits",
                        what()
                    );
                    let older = surely().find(|other| other.asked < one.asked);
                    assert!(older.is_none(), "{}: {older:?} came before", what());
                }
            }
        }
        // What this place adds.
        let could_most = u32::from(tie || others().any(|other| other.of != one.of));
        let could_least = u32::from(!tie && surely().any(|other| other.of != one.of));
        if one.kind == Kind::Own {
            for count in [&mut owed, &mut since] {
                count.least = count.least.saturating_sub(1);
                count.most = count.most.saturating_sub(1);
            }
            row = Count::default();
        } else {
            // With no other in the queue nothing is owed any more. One that
            // waits for a device that is out, or that a unit may have
            // claimed, isn't there.
            let none_waits = !waiting().any(|other| other.kind == Kind::Own);
            if one.kind == Kind::First {
                since = Count::default();
            }
            for count in [&mut since, &mut row] {
                count.least += could_least;
                count.most += could_most;
            }
            // The larger one is owed, not both.
            owed.least = owed.least.max(since.least);
            owed.most = owed.most.max(since.most);
            for count in [&mut owed, &mut since, &mut row] {
                if surely().next().is_none() {
                    count.least = 0;
                }
                if none_waits && !tie {
                    count.most = 0;
                }
            }
        }
        last = Some(now);
        at_device.insert(one.device, one);
    }
    judged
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
