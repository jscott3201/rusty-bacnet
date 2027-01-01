//! A unit behind a router, beside local units that follow one another and
//! others there that want its path (#3290): it goes on, and so do they. The
//! clock is paused; where answers are random a case gives the same each time.

use std::ops::Range;

use tokio::task::JoinSet;

use super::hub::{HubAsk, Whom};
use super::path::Note;
use super::path::random_tests::Rng;
use super::queue_random_tests::seeds;
use super::renewal_tests::due_now;
use super::tests::at;
use super::unit_tests::{SECOND, ms};
use super::*;
use crate::watch::test_cases::by_case;

/// What a task asks for again and again, from when.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Asks {
    /// Units of so many requests.
    Units(u64),
    Own,
    /// A hub's, every so often.
    Polls(Duration),
    /// One to no device in particular, as a Who-Is to a network is, so long
    /// after the last one went.
    ToNone(Duration),
    /// Renewals of subscriptions, none of them urgent.
    Renewals,
    /// The same, none of which is answered for as long as an answer takes.
    Unanswered,
}

/// How long the requests of a task waited: units for their first one. For
/// polls the time from one to the next.
#[derive(Default)]
pub(super) struct Waits {
    went: Vec<Duration>,
    /// What waits still, or the last poll.
    since: Option<Instant>,
}

impl Waits {
    fn goes(&mut self) {
        if let Some(since) = self.since.take() {
            self.went.push(since.elapsed());
        }
    }
}

pub(super) type Task = Arc<Mutex<Waits>>;

/// Of `tasks` the longest wait, also of what waits still, and the fewest
/// that went of one.
pub(super) fn of(tasks: &[Task]) -> (Duration, usize) {
    let all = tasks.iter().map(|task| {
        let waits = task.locked();
        let still = waits.since.map(|since| since.elapsed());
        let longest = waits.went.iter().copied().chain(still).max();
        (longest.unwrap_or_default(), waits.went.len())
    });
    all.reduce(|a, b| (a.0.max(b.0), a.1.min(b.1))).unwrap()
}

/// Tasks beside each other at one set of limits, until this is dropped.
pub(super) struct Lab {
    pub(super) limits: Arc<RequestLimits>,
    tasks: JoinSet<()>,
    /// Whether sizes, answers and pauses are random, up to what is given.
    random: bool,
}

impl Lab {
    pub(super) fn new(limits: RequestLimits, random: bool) -> Self {
        let limits = Arc::new(limits);
        Self {
            limits,
            tasks: JoinSet::new(),
            random,
        }
    }

    /// So many local units of `requests` each that come now, to a device
    /// each, until the last one is over.
    pub(super) async fn all_at_once(&self, units: u32, requests: u64, answer: u64) {
        let mut all = JoinSet::new();
        for device in 1..=units {
            let limits = Arc::clone(&self.limits);
            all.spawn(async move {
                let device = at(0, device);
                let unit = async {
                    for _ in 0..requests {
                        let _turn = limits.turn(&device).await?;
                        tokio::time::sleep(ms(answer)).await;
                    }
                    Ok::<_, TogetherError>(())
                };
                limits.together(&device, 3_600 * SECOND, unit).await
            });
        }
        while let Some(unit) = all.join_next().await {
            unit.unwrap().unwrap();
        }
    }

    /// `count` more tasks, which ask `devices` of `network`, answered after
    /// `answer` milliseconds each.
    pub(super) fn add(
        &mut self,
        count: u32,
        asks: Asks,
        (network, devices): (u16, Range<u32>),
        answer: u64,
    ) -> Vec<Task> {
        let tasks = (0..count).map(|i| {
            // Each its own ones, or any of these at random.
            let devices = match self.random && !matches!(asks, Asks::Polls(_)) {
                true => devices.clone(),
                false => devices.start + i..devices.start + i + 1,
            };
            let number = self.tasks.len() as u64 + 1;
            let rng = Rng(number.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let task = Task::default();
            let limits = Arc::clone(&self.limits);
            let all = (asks, (network, devices), answer, self.random);
            self.tasks
                .spawn(goes_on(limits, Arc::clone(&task), all, rng));
            task
        });
        tasks.collect()
    }
}

async fn goes_on(
    limits: Arc<RequestLimits>,
    task: Task,
    (asks, (network, devices), answer, random): (Asks, (u16, Range<u32>), u64, bool),
    mut rng: Rng,
) {
    if let Asks::Polls(every) = asks {
        tokio::time::sleep(ms(rng.below(every.as_millis() as u64))).await;
        task.locked().since = Some(Instant::now());
    }
    loop {
        if random && !matches!(asks, Asks::Polls(_)) {
            tokio::time::sleep(ms(rng.below(40))).await;
        }
        let device = devices.start + rng.below((devices.end - devices.start).into()) as u32;
        let device = at(network, device);
        let mut up_to = |most: u64| if random { 1 + rng.below(most) } else { most };
        let asked = Instant::now();
        match asks {
            Asks::Units(size) => {
                task.locked().since = Some(asked);
                let answers: Vec<_> = (0..up_to(size)).map(|_| ms(up_to(answer))).collect();
                let unit = async {
                    for answer in answers {
                        let turn = limits.turn(&device).await?;
                        task.locked().goes();
                        tokio::time::sleep(answer).await;
                        drop(turn);
                    }
                    Ok::<_, TogetherError>(())
                };
                limits
                    .together(&device, 3_600 * SECOND, unit)
                    .await
                    .unwrap();
            }
            Asks::Own => {
                task.locked().since = Some(asked);
                let turn = limits.turn(&device).await.unwrap();
                task.locked().goes();
                tokio::time::sleep(ms(up_to(answer))).await;
                drop(turn);
            }
            Asks::ToNone(pause) => {
                task.locked().since = Some(asked);
                limits.without_turn(Some(network)).await.unwrap();
                task.locked().goes();
                tokio::time::sleep(pause).await;
            }
            Asks::Renewals | Asks::Unanswered => {
                task.locked().since = Some(asked);
                let gate = limits.device_gate(&device);
                let turn = limits.renewal(due_now(&limits, 3_600 * SECOND), &gate);
                let turn = turn.await.unwrap();
                task.locked().goes();
                tokio::time::sleep(ms(up_to(answer))).await;
                if let (Asks::Unanswered, Some(path)) = (asks, turn.path.as_deref()) {
                    path.note(Note::Unanswered(Instant::now()));
                }
                drop(turn);
            }
            Asks::Polls(every) => {
                let hub = HubAsk {
                    to: Whom::Answering,
                    number: None,
                };
                let turn = limits.hub_turn(&device, hub).await.unwrap();
                task.locked().goes();
                task.locked().since = Some(Instant::now());
                tokio::time::sleep(ms(answer)).await;
                drop(turn);
                tokio::time::sleep_until(asked + every).await;
            }
        }
    }
}

const EVERY: Duration = Duration::from_secs(5);

/// One routine of local units of nine, and one of three requests behind
/// router 5, where the others are: so many own readers or polls, answered
/// after so many milliseconds. Then the most that the unit there waits, and
/// that an own reader does or a poll takes to the next.
///
/// Before #3270 the unit waited 1.1 s, and now 2 s: the local unit's other
/// eight requests go first, and then what is owed, by turns with the unit.
const SIMPLE: [(Asks, u32, u64, u64, u64); 5] = [
    (Asks::Own, 2, 250, 2_050, 2_200),
    (Asks::Own, 4, 120, 2_050, 4_500),
    // They need 4.5 s of the path's 5 and more than half of the places. Less
    // than an interval older than the 30 s without the unit's turns.
    (Asks::Polls(EVERY), 30, 150, 2_050, 35_000),
    (Asks::Own, 4, 50, 2_150, 1_450),
    (Asks::ToNone(Duration::ZERO), 2, 0, 2_150, 1_450),
];

/// The least load that kept a unit waiting without an end.
async fn a_unit_goes_on_beside_one_local_routine(
    (asks, count, answer, unit, other): (Asks, u32, u64, u64, u64),
) {
    // Also where its device is one of those that the others read.
    for device in [900, 1] {
        let mut lab = Lab::new(RequestLimits::new(10), false);
        let local = lab.add(1, Asks::Units(9), (0, 900..901), 50);
        let ours = lab.add(1, Asks::Units(3), (5, device..device + 1), 50);
        let others = lab.add(count, asks, (5, 1..count + 1), answer);
        tokio::time::sleep(300 * SECOND).await;
        let (longest, times) = of(&ours);
        let case = format!("device {device}: {longest:?}, {times} times");
        // At a device that another reads it waits for one request more.
        let more = if device == 1 { SECOND } else { Duration::ZERO };
        assert!(longest <= ms(unit) + more, "{case}");
        assert!(times >= 60, "{case}");
        let (oldest, times) = of(&others);
        assert!(oldest <= ms(other), "{case}: others {oldest:?}, {times}");
        assert!(times >= 300 * 1_000 / 35_000, "{case}: others {times}");
        let (of_local, _) = of(&local);
        assert!(of_local <= 2 * SECOND, "{case}: local {of_local:?}");
        tokio::time::sleep(300 * SECOND).await;
        assert_eq!(of(&ours).0, longest, "{case}: no longer than before");
    }
}

by_case!(
    a_unit_goes_on_beside_one_local_routine in SIMPLE:
    two_readers,
    four_readers,
    thirty_polls,
    four_quick_readers,
    two_that_ask_no_device,
);

/// A load of #3290: so many routines of local units, own readers behind
/// router 5 beside one routine of units there, and routines of units and own
/// readers behind router 6, at 2 a second. Each unit has up to so many
/// requests, answered after up to so many milliseconds.
type Load = (u32, u32, (u32, u32), (u64, u64));

/// All loads of the issue's table.
fn table() -> Vec<Load> {
    let mut rows = Vec::new();
    for size in [(9, 900), (12, 150), (3, 150)] {
        for six in [(1, 4), (0, 1), (0, 4)] {
            for own in [4, 1] {
                rows.extend([4, 1, 2].map(|local| (local, own, six, size)));
            }
        }
    }
    rows
}

/// Every unit there begins, whatever is behind the other router, and nobody
/// waits longer as it goes on. The unit behind router 5 waited 598 s of 600
/// in the first row, and without an end in others. `QUEUE_SEEDS=0..54` runs
/// all rows.
#[tokio::test(start_paused = true)]
async fn units_go_on_beside_each_load_of_the_table() {
    let rows = (0..).zip(table());
    let rows = rows.filter(|(row, _)| seeds(0..3).contains(row));
    for (row, (local, own, (units, readers), (size, answer))) in rows {
        let mut lab = Lab::new(RequestLimits::new(10).with_network_rates(0, [(6, 2)]), true);
        let all = 0..12;
        let tasks = [
            lab.add(local, Asks::Units(size), (0, all.clone()), answer),
            lab.add(1, Asks::Units(size), (5, all.clone()), answer),
            lab.add(own, Asks::Own, (5, all.clone()), answer),
            lab.add(units, Asks::Units(size), (6, all.clone()), answer),
            lab.add(readers, Asks::Own, (6, all.clone()), answer),
        ];
        let mut before = [None; 5];
        for _ in 0..2 {
            tokio::time::sleep(600 * SECOND).await;
            let all = tasks.iter().zip(&mut before).enumerate();
            for (i, (tasks, before)) in all.filter(|(_, (all, _))| !all.is_empty()) {
                let (longest, times) = of(tasks);
                let case = format!("row {row}, {i}: {longest:?}, {times} times");
                assert!(longest <= 20 * SECOND, "{case}");
                assert!(times >= 60, "{case}");
                // By chance a little.
                let most = before.replace(longest).unwrap_or(longest) + 3 * SECOND;
                assert!(longest <= most, "{case}, longer than before");
            }
        }
    }
}

/// Four routines of local units of nine beside 30 devices behind router 5
/// that are polled every five seconds, and no own reader.
const POLLED: [u64; 2] = [900, 50];

async fn a_unit_goes_on_beside_a_polled_path(answer: u64) {
    let mut lab = Lab::new(RequestLimits::new(10), true);
    let local = lab.add(4, Asks::Units(9), (0, 0..12), answer);
    let ours = lab.add(1, Asks::Units(9), (5, 0..12), answer);
    let polls = lab.add(30, Asks::Polls(EVERY), (5, 100..130), 150);
    for _ in 0..2 {
        tokio::time::sleep(600 * SECOND).await;
        for tasks in [&local, &ours] {
            let (longest, times) = of(tasks);
            assert!(longest <= 20 * SECOND && times >= 60, "{longest:?} {times}");
        }
        // They were 16.0 and 22.6 s without the unit's turns.
        let (oldest, _) = of(&polls);
        assert!(oldest <= ms(27_600), "{oldest:?}");
    }
}

by_case!(a_unit_goes_on_beside_a_polled_path in POLLED: slow_answers, quick_answers);

/// Whom 200 local units of nine that come at once keep from the path behind
/// router 5: so many, and how often they want it. Before what units owe was
/// limited the unit waited 244 s beside 30 polls, and 409 s beside the
/// others.
const BESIDE_THE_BURST: [(Asks, u32); 3] = [
    (Asks::Polls(EVERY), 30),
    // They want more of the path than there is.
    (Asks::Polls(EVERY), 34),
    (Asks::Own, 2),
];

/// 200 local units of nine that all come at once, beside a unit behind a
/// router whose path others want. Those that came before it go before it, as
/// always, which takes 200 s with some of the others' requests between. Then
/// it goes on after a few more of these: only what the last of the local
/// units took is owed to them. No younger unit went before it, so it had no
/// turn earlier.
async fn a_unit_waits_for_all_that_came_before_it((asks, count): (Asks, u32)) {
    let mut lab = Lab::new(RequestLimits::new(10), false);
    let ours = lab.add(1, Asks::Units(3), (5, 900..901), 50);
    let others = lab.add(count, asks, (5, 100..100 + count), 150);
    tokio::time::sleep(30 * SECOND).await;
    let from = Instant::now();
    lab.all_at_once(200, 9, 50).await;
    let took = from.elapsed();
    assert!(took <= 201 * SECOND, "{took:?}");
    let (_, times) = of(&ours);
    tokio::time::sleep(60 * SECOND).await;
    let (longest, now) = of(&ours);
    assert!(longest <= took + 2 * SECOND, "{longest:?}, all {took:?}");
    assert!(now > times + 10, "it goes on after them");
    let (oldest, _) = of(&others);
    assert!(oldest <= 40 * SECOND, "{oldest:?}");
}

by_case!(
    a_unit_waits_for_all_that_came_before_it in BESIDE_THE_BURST:
    thirty_polls_beside_the_burst,
    more_polls_than_the_path_has_time_for,
    two_readers_beside_the_burst,
);

/// Slow requests of the unit's there, beside quick ones that wait for the
/// same path: it owes the path's time to these, and so waits the longer the
/// slower its own are and the quicker theirs.
#[tokio::test(start_paused = true)]
async fn a_unit_of_slow_requests_waits_until_its_time_is_paid() {
    let mut lab = Lab::new(RequestLimits::new(10), false);
    lab.add(1, Asks::Units(9), (0, 900..901), 50);
    let ours = lab.add(1, Asks::Units(9), (5, 900..901), 900);
    let others = lab.add(2, Asks::Own, (5, 1..3), 150);
    tokio::time::sleep(1_200 * SECOND).await;
    let (longest, times) = of(&ours);
    assert!(longest <= 60 * SECOND, "{longest:?}, {times}");
    let (longest, _) = of(&others);
    assert!(longest <= 12 * SECOND, "{longest:?}");
}

/// The local network at a rate of its own, which the local units don't fill
/// alone: units behind five routers do the rest.
#[tokio::test(start_paused = true)]
async fn a_unit_at_a_networks_rate_goes_on_beside_units_elsewhere() {
    let limits = RequestLimits::new(10).with_network_rates(0, [(0, 4)]);
    let mut lab = Lab::new(limits, false);
    let elsewhere: Vec<_> = (5..10)
        .flat_map(|network| lab.add(1, Asks::Units(30), (network, 900..901), 50))
        .collect();
    let ours = lab.add(1, Asks::Units(3), (0, 900..901), 50);
    let own = lab.add(4, Asks::Own, (0, 1..5), 50);
    tokio::time::sleep(600 * SECOND).await;
    for tasks in [&elsewhere, &ours, &own] {
        let (longest, times) = of(tasks);
        assert!(longest <= 60 * SECOND, "{longest:?}, {times}");
        assert!(times >= 10, "{longest:?}, {times}");
    }
}

/// A unit's device is busy, and its network owes places to others there: it
/// claims the device as its turn comes at that rate and not long before, or
/// nobody would have the device meanwhile.
#[tokio::test(start_paused = true)]
async fn a_unit_claims_its_device_as_its_network_has_a_place() {
    let limits = RequestLimits::new(10).with_network_rates(0, [(0, 1)]);
    let mut lab = Lab::new(limits, false);
    let limits = Arc::clone(&lab.limits);
    lab.add(4, Asks::Own, (5, 1..5), 20);
    lab.add(30, Asks::Own, (0, 10..40), 20);
    let device = at(0, 1);
    let unit = |requests: u32| {
        let (limits, device) = (&limits, &device);
        async move {
            let row = async {
                for _ in 0..requests {
                    drop(limits.turn(device).await?);
                }
                Ok::<_, TogetherError>(Instant::now())
            };
            limits.together(device, 60 * SECOND, row).await.unwrap()
        }
    };
    unit(8).await;
    // One that is in no line here has it, for two seconds.
    let gate = limits.device_gate(&device);
    let out = gate.permit().acquire_owned().await.unwrap();
    tokio::spawn(async move {
        tokio::time::sleep(2 * SECOND).await;
        drop(out);
    });
    let from = Instant::now();
    let mut unit = std::pin::pin!(unit(1));
    let mut claimed = None;
    let went = loop {
        tokio::select! {
            went = &mut unit => break went,
            () = tokio::time::sleep(ms(10)) => {}
        }
        if claimed.is_none() && gate.claimed() {
            claimed = Some(Instant::now());
        }
    };
    assert!(went - from >= 7 * SECOND, "eight places are owed there");
    let held = claimed.map_or(Duration::ZERO, |claimed| went - claimed);
    assert!(held <= SECOND, "it had the device for {held:?} before");
}

/// How long until a unit for `device` claims that, whose gate is held for ten
/// seconds by one that is in no line here.
async fn claims_after(limits: &Arc<RequestLimits>, device: &DeviceAddress) -> Duration {
    let _out = limits.device_gate(device).permit().acquire_owned().await;
    let from = Instant::now();
    let unit = {
        let (limits, device) = (Arc::clone(limits), device.clone());
        tokio::spawn(async move {
            let one = async { limits.turn(&device).await.map(drop) };
            limits.together(&device, SECOND, one).await
        })
    };
    // This polls nothing of the queue's.
    let gate = limits.device_gate(device);
    while !gate.claimed() && from.elapsed() < 10 * SECOND {
        tokio::time::sleep(ms(10)).await;
    }
    assert!(!unit.is_finished(), "its device isn't free");
    from.elapsed()
}

/// Nothing is owed, and the network's next place comes in a second: the unit
/// claims its device a second after that, though nobody else waits.
#[tokio::test(start_paused = true)]
async fn a_unit_claims_its_device_a_second_after_its_networks_place() {
    let limits = RequestLimits::new(10).with_network_rates(0, [(6, 1)]);
    let limits = Arc::new(limits);
    drop(limits.turn(&at(6, 2)).await.unwrap());
    let claims = claims_after(&limits, &at(6, 1)).await;
    assert!((ms(2_000)..=ms(2_010)).contains(&claims), "{claims:?}");
}

/// Eight places are owed, and those who take them are behind the unit's own
/// router: it claims its busy device a second after the last of these, as no
/// younger unit went before it.
#[tokio::test(start_paused = true)]
async fn a_unit_that_nobody_went_before_claims_its_device_in_its_turn() {
    let mut lab = Lab::new(RequestLimits::new(10), false);
    let limits = Arc::clone(&lab.limits);
    lab.add(20, Asks::Own, (5, 10..30), 300);
    let local = at(0, 1);
    let eight = async {
        for _ in 0..8 {
            drop(limits.turn(&local).await?);
        }
        Ok::<_, TogetherError>(())
    };
    limits.together(&local, 60 * SECOND, eight).await.unwrap();
    let claims = claims_after(&limits, &at(5, 1)).await;
    assert!(claims >= 3 * SECOND, "{claims:?}");
}
