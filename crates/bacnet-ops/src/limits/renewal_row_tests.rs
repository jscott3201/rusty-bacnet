//! The renewals' row at the global rate, where the network whose renewal has
//! the turn has others that wait too (#3321): requests elsewhere have their
//! fourth place all the same. Only where that network has no rate of its own.
//! The clock is paused, so every instant is exact.

use super::overtaken_tests::{Asks, Lab, Task, of};
use super::path::Note;
use super::renewal_tests::{due_now, nothing_left, renewal};
use super::unit_tests::{Log, SECOND, ask, ms, poll};
use super::*;
use crate::watch::test_cases::by_case;

/// How long each load runs.
const RUN: Duration = Duration::from_secs(300);

/// The places of a run at 10 a second.
const PLACES: usize = 3_000;

/// As often as a discovery asks.
const OFTEN: Asks = Asks::ToNone(Duration::from_millis(100));

const SELDOM: Asks = Asks::ToNone(Duration::from_secs(5));

/// Limits at 10 requests a second, with these rates of networks' own; 0 for
/// none.
fn lab(rates: &[(u16, u32)]) -> Lab {
    let limits = RequestLimits::new(10).with_network_rates(0, rates.iter().copied());
    Lab::new(limits, false)
}

/// How many requests of `tasks` went.
fn went(tasks: &[Task]) -> usize {
    tasks
        .iter()
        .map(|task| of(std::slice::from_ref(task)).1)
        .sum()
}

/// Whether `count` is `share`, but for what the start and the end of a run
/// make of it.
fn about(count: usize, share: usize) -> bool {
    count.abs_diff(share) <= 3
}

/// Behind so many routers two tasks renew and so many ask for no device, while
/// a unit of so many requests goes on elsewhere; 0 for none.
const LOADS: [(u16, u32, u64); 5] = [(1, 1, 0), (1, 2, 0), (3, 20, 0), (1, 2, 40), (1, 2, 400)];

/// Renewals have three of four places. Those that take no turn and a reader of
/// a local device share the fourth in the order they asked: the reader waits
/// for each of them once, and for its own. Before #3321 it had no place. Beside
/// a unit such a place is one of nine, however long the unit is.
async fn a_reader_elsewhere_has_its_turn((routers, none, unit): (u16, u32, u64)) {
    let mut lab = lab(&[]);
    let (mut renewals, mut turnless) = (Vec::new(), Vec::new());
    for network in 6..6 + routers {
        renewals.extend(lab.add(2, Asks::Renewals, (network, 1..10), 10));
        turnless.extend(lab.add(none, OFTEN, (network, 1..10), 0));
    }
    let reader = lab.add(1, Asks::Own, (0, 1..2), 50);
    lab.add((unit > 0).into(), Asks::Units(unit), (5, 1..2), 50);
    tokio::time::sleep(RUN * if unit > 100 { 8 } else { 1 }).await;
    let others = u32::from(routers) * none + 1;
    let place = if unit > 0 { ms(1_500) } else { ms(400) };
    let (longest, places) = of(&reader);
    assert!(longest <= others * place, "{longest:?}, {places}");
    if unit == 0 {
        assert!(
            places.abs_diff(PLACES / 4 / others as usize) <= 3,
            "{places}"
        );
        assert!(about(went(&renewals), PLACES * 3 / 4));
        assert!(of(&turnless).0 <= others * place);
    }
}

by_case!(
    a_reader_elsewhere_has_its_turn in LOADS:
    beside_one_without_a_turn,
    beside_two,
    beside_twenty_behind_each_of_three_routers,
    beside_a_unit_of_forty,
    beside_a_unit_of_four_hundred,
);

/// So many routers, and after how many ms their renewals go unanswered.
const BESIDE_SHORT_UNITS: [(u16, u64); 2] = [(1, 50), (5, 300)];

/// Behind each router two that take no turn, a reader, and three tasks whose
/// renewals go unanswered, beside units of one request, one after another. One
/// without a turn goes before a new unit there if one went before it already:
/// that is a unit's place, and no turn of the others'. So the local reader has
/// that after three renewals and a unit, and waits for each of the others once.
async fn a_reader_elsewhere_has_its_turn_beside_short_units((routers, answer): (u16, u64)) {
    let mut lab = lab(&[]);
    for network in 6..6 + routers {
        lab.add(1, Asks::Units(1), (network, 1..2), 50);
        lab.add(2, OFTEN, (network, 1..2), 0);
        lab.add(3, Asks::Unanswered, (network, 100..103), answer);
        lab.add(1, Asks::Own, (network, 2..3), 50);
    }
    let reader = lab.add(1, Asks::Own, (0, 1..2), 50);
    for _ in 0..4 {
        tokio::time::sleep(RUN).await;
        let (longest, went) = of(&reader);
        let bound = (3 * u32::from(routers) + 1) * ms(500);
        assert!(longest <= bound, "{longest:?}, {went}");
    }
}

by_case!(
    a_reader_elsewhere_has_its_turn_beside_short_units in BESIDE_SHORT_UNITS:
    behind_one_router,
    behind_five_routers,
);

/// A reader on the renewals' path has the path's turn after three of them,
/// which may be a renewal's turn at the global rate. That costs none of the
/// others theirs: the local reader waits for one of each before it.
#[tokio::test(start_paused = true)]
async fn a_reader_elsewhere_has_its_turn_beside_one_on_the_path() {
    let mut lab = lab(&[]);
    let renewals = lab.add(1, Asks::Renewals, (6, 1..2), 10);
    let turnless = lab.add(1, OFTEN, (6, 1..2), 0);
    let there = lab.add(1, Asks::Own, (6, 2..3), 50);
    let reader = lab.add(1, Asks::Own, (0, 1..2), 50);
    tokio::time::sleep(RUN).await;
    let places = [&renewals, &turnless, &there, &reader].map(|tasks| went(tasks));
    assert!(
        about(places[0], 3 * places[2]),
        "the path's turns: {places:?}"
    );
    assert!(about(places[1], places[3]), "by their age: {places:?}");
    for tasks in [&turnless, &there, &reader] {
        let (longest, _) = of(tasks);
        assert!(longest <= ms(1_200), "{longest:?}, {places:?}");
    }
}

/// A network with a rate of its own gives a renewal's turn to one without a
/// turn that is older. It has few places, and nearly all are a renewal's turn
/// at the global rate: such a request would have none.
#[tokio::test(start_paused = true)]
async fn at_a_rate_of_its_network_one_without_a_turn_goes_by_its_age() {
    for (rate, none, asks, bound) in [(5, 2, OFTEN, ms(800)), (2, 1, SELDOM, ms(1_500))] {
        let mut lab = lab(&[(6, rate)]);
        let renewals = lab.add(2, Asks::Renewals, (6, 1..3), 10);
        let turnless = lab.add(none, asks, (6, 1..2), 0);
        let reader = lab.add(1, Asks::Own, (0, 1..2), 50);
        tokio::time::sleep(RUN).await;
        let there = RUN.as_secs() as usize * rate as usize;
        assert!(about(went(&renewals) + went(&turnless), there));
        assert!(about(went(&reader), PLACES - there));
        let (longest, went) = of(&turnless);
        assert!(longest <= bound, "{longest:?}, {went}");
    }
}

/// So many routers, each with three tasks whose renewals go unanswered.
const ROUTERS: [u16; 2] = [20, 40];

/// After each unanswered renewal a path gives another request the next turn,
/// also where that is a renewal's at the global rate. The local reader has its
/// turn after three renewals all the same, and waits for one reader behind
/// each router at the most. With 40 it had one place, with 20 it had 10.
async fn a_local_reader_has_its_turn_beside_unanswered_renewals(routers: u16) {
    let mut lab = lab(&[]);
    for network in 6..6 + routers {
        lab.add(3, Asks::Unanswered, (network, 100..103), 3_000);
        lab.add(1, Asks::Own, (network, 1..2), 50);
    }
    let reader = lab.add(1, Asks::Own, (0, 1..2), 50);
    let bound = (u32::from(routers) + 1) * ms(400);
    tokio::time::sleep(RUN).await;
    let (longest, went) = of(&reader);
    assert!(longest <= bound, "{longest:?}, {went}");
    assert!(
        went as u128 >= RUN.as_millis() / bound.as_millis(),
        "{went}"
    );
}

by_case!(
    a_local_reader_has_its_turn_beside_unanswered_renewals in ROUTERS:
    behind_twenty_routers,
    behind_forty_routers,
);

/// A rate of the renewals' network, 0 for none, and who goes there.
const ROWS: [(u32, &str); 2] = [
    (0, "there renewal renewal local renewal renewal"),
    (10, "there renewal renewal renewal local renewal"),
];

/// A renewal's turn that the path gives to another neither ends the renewals'
/// row nor counts in it: with one gone before, two more go after it, and then
/// the local poll. At a rate of the network's own it ends the row.
async fn a_renewals_turn_that_another_has_leaves_their_row((rate, order): (u32, &str)) {
    let limits = Arc::new(RequestLimits::new(1).with_network_rates(0, [(5, rate)]));
    let log = Log::new();
    let gate = limits.device_gate(&tests::at(5, 1));
    let first = limits.renewal(due_now(&limits, 60 * SECOND), &gate).await;
    let first = first.unwrap();
    for device in 10..14 {
        renewal(&limits, &log, tests::at(5, device), "renewal", 60 * SECOND).await;
    }
    poll(&limits, &log, tests::at(0, 1), "local".into()).await;
    poll(&limits, &log, tests::at(5, 2), "there".into()).await;
    tokio::time::sleep(ms(500)).await;
    let path = first.path.as_deref().unwrap();
    path.note(Note::Unanswered(Instant::now()));
    drop(first);
    tokio::time::sleep(10 * SECOND).await;
    let names = log.names().join(" ");
    assert_eq!(names, order);
    nothing_left(&limits);
}

by_case!(
    a_renewals_turn_that_another_has_leaves_their_row in ROWS:
    without_a_rate_of_its_network,
    but_at_a_rate_of_its_network,
);

/// A rate of the unit's network, 0 for none, and who goes there and elsewhere.
const PLACES_OF_UNITS: [(u32, &str); 2] = [
    (0, "there unit renewal local renewal renewal"),
    (10, "there unit renewal renewal renewal local"),
];

/// Nor does a unit's place that the path gives to another: with two renewals
/// gone before, one more goes after it, and then the local poll.
async fn a_units_place_that_another_has_leaves_the_row((rate, order): (u32, &str)) {
    let limits = Arc::new(RequestLimits::new(1).with_network_rates(0, [(6, rate)]));
    let log = Log::new();
    let unit = |name: &'static str| {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        tokio::spawn(async move {
            let device = tests::at(6, 1);
            let ask = ask(&limits, &log, &device, name, ms(20));
            limits.together(&device, 60 * SECOND, ask).await.unwrap();
        });
    };
    // The path's next turn is an own request's then.
    unit("before");
    tokio::time::sleep(ms(500)).await;
    for device in 10..12 {
        renewal(&limits, &log, tests::at(5, device), "before", 60 * SECOND).await;
    }
    tokio::time::sleep(2 * SECOND).await;
    unit("unit");
    tokio::task::yield_now().await;
    poll(&limits, &log, tests::at(6, 2), "there".into()).await;
    poll(&limits, &log, tests::at(0, 1), "local".into()).await;
    for device in 12..15 {
        renewal(&limits, &log, tests::at(5, device), "renewal", 60 * SECOND).await;
    }
    tokio::time::sleep(10 * SECOND).await;
    let names = log.names();
    assert_eq!(names[..3], ["before"; 3]);
    assert_eq!(names[3..].join(" "), order);
    nothing_left(&limits);
}

by_case!(
    a_units_place_that_another_has_leaves_the_row in PLACES_OF_UNITS:
    without_a_rate_of_its_network,
    but_at_a_rate_of_its_network,
);

/// A renewal that goes in a unit's place doesn't count in the renewals' row.
/// Behind router 6 are units of one request, one after another, and between
/// two of them several renewals go in units' places. After these and a unit
/// the row starts at none, so it is a renewal's turn, also a local one's. If
/// they counted, the row would be full each time and the local reader would
/// go: the local renewals would have no more places, however long this runs.
#[tokio::test(start_paused = true)]
async fn renewals_in_units_places_take_no_turn_of_those_elsewhere() {
    let mut lab = lab(&[]);
    lab.add(2, Asks::Units(1), (6, 1..3), 50);
    lab.add(9, Asks::Renewals, (6, 10..19), 10);
    let renewals = lab.add(3, Asks::Renewals, (0, 10..13), 50);
    lab.add(1, Asks::Own, (0, 1..2), 50);
    for _ in 0..4 {
        tokio::time::sleep(RUN).await;
        let (longest, went) = of(&renewals);
        assert!(longest <= 3 * SECOND, "{longest:?}, {went}");
    }
}

/// What a reader elsewhere had without this it has still: every fourth place
/// beside renewals alone, and one place later at the most where a request
/// without a turn comes every five seconds. That one waits a second at most.
#[tokio::test(start_paused = true)]
async fn beside_few_others_a_reader_elsewhere_has_every_fourth_place() {
    for (none, bound) in [(0, ms(400)), (1, ms(800))] {
        let mut lab = lab(&[]);
        let renewals = lab.add(2, Asks::Renewals, (6, 1..3), 10);
        let turnless = lab.add(none, SELDOM, (6, 1..2), 0);
        let reader = lab.add(1, Asks::Own, (0, 1..2), 50);
        tokio::time::sleep(RUN).await;
        assert!(about(went(&renewals), PLACES * 3 / 4));
        assert!(about(went(&turnless) + went(&reader), PLACES / 4));
        let (longest, _) = of(&reader);
        assert!(longest <= bound, "{longest:?}");
        for task in turnless {
            let (longest, _) = of(&[task]);
            assert!(longest <= SECOND, "{longest:?}");
        }
    }
}

/// How long a unit elsewhere is, in requests.
const UNITS: [u64; 2] = [100, 400];

/// What a unit on network 6 owes for its time on the path is paid to a reader
/// there, in the place of the next unit. That is no turn of the others', so
/// these have theirs after three renewals, and one without a turn behind
/// router 5 waits no longer beside a long unit than beside a short one.
async fn one_without_a_turn_does_not_wait_for_a_unit_elsewhere(size: u64) {
    let mut lab = lab(&[]);
    lab.add(1, Asks::Units(size), (6, 1..2), 300);
    lab.add(1, Asks::Own, (6, 2..3), 300);
    lab.add(2, Asks::Renewals, (5, 1..3), 10);
    let turnless = lab.add(1, OFTEN, (5, 1..2), 0);
    tokio::time::sleep(6 * SECOND * size as u32).await;
    let (longest, went) = of(&turnless);
    assert!(longest <= SECOND, "{longest:?}, {went}");
}

by_case!(
    one_without_a_turn_does_not_wait_for_a_unit_elsewhere in UNITS:
    of_a_hundred,
    of_four_hundred,
);

/// So many subscriptions behind router 6 are renewed each minute, six a
/// second, each due 20 s before its end.
const SUBSCRIPTIONS: u32 = 360;

/// None of the renewals comes too late at a demand that has three fifths of
/// the places, however many ask for no device: with five such, a local reader
/// and one on the renewals' path.
#[tokio::test(start_paused = true)]
async fn renewals_have_three_fifths_beside_many_without_a_turn() {
    let mut lab = lab(&[]);
    lab.add(5, OFTEN, (6, 1..10), 0);
    lab.add(1, Asks::Own, (0, 1..2), 50);
    lab.add(1, Asks::Own, (6, 1..2), 50);
    let mut tasks = tokio::task::JoinSet::new();
    let minute = 60 * SECOND;
    for device in 0..SUBSCRIPTIONS {
        let limits = Arc::clone(&lab.limits);
        tasks.spawn(async move {
            tokio::time::sleep(minute * device / SUBSCRIPTIONS).await;
            let gate = limits.device_gate(&tests::at(6, 100 + device));
            loop {
                let due = Instant::now();
                let renewal = due_now(&limits, 20 * SECOND);
                let turn = limits.renewal(renewal, &gate).await;
                let turn = turn.expect("it comes before the subscription ends");
                tokio::time::sleep(ms(20)).await;
                drop(turn);
                tokio::time::sleep_until(due + minute).await;
            }
        });
    }
    let late = tokio::time::timeout(2 * RUN, tasks.join_next()).await;
    assert!(late.is_err(), "{late:?}");
}

/// What this changes stops at a network with a rate of its own. There renewals
/// and one without a turn wait for what a unit owes elsewhere, for longer the
/// longer that is (#3297). The next unit waits a quarter of a second at the most
/// for each request of the last one, little more than the 200 ms that each took:
/// what lets the others go sooner (#3318) must not cost it more.
async fn a_unit_waits_no_longer_than_for_what_is_owed(size: u64) {
    let mut lab = lab(&[(5, 5)]);
    let units = lab.add(1, Asks::Units(size), (5, 1..2), 20);
    lab.add(2, Asks::Renewals, (5, 2..4), 130);
    lab.add(1, OFTEN, (5, 1..2), 0);
    lab.add(2, Asks::Renewals, (0, 1..3), 130);
    lab.add(1, Asks::Own, (0, 3..4), 130);
    tokio::time::sleep(6 * SECOND * size as u32).await;
    let (longest, went) = of(&units);
    assert!(longest <= size as u32 * ms(250), "{longest:?}, {went}");
}

by_case!(
    a_unit_waits_no_longer_than_for_what_is_owed in UNITS:
    after_a_hundred,
    after_four_hundred,
);

/// Nor may it cost that unit its turn beside units elsewhere. When one without a
/// turn had the place after three renewals there while places were owed at both
/// rates, the unit waited three times as long.
async fn a_unit_has_its_turn_beside_units_elsewhere(size: u64) {
    let mut lab = lab(&[(7, 4)]);
    lab.add(1, Asks::Units(size), (0, 1..2), 20);
    let units = lab.add(1, Asks::Units(size), (7, 1..2), 20);
    lab.add(2, Asks::Renewals, (7, 2..4), 20);
    lab.add(1, Asks::ToNone(SECOND), (7, 1..2), 0);
    lab.add(1, Asks::Own, (0, 2..3), 50);
    tokio::time::sleep(12 * SECOND * size as u32).await;
    let (longest, went) = of(&units);
    assert!(longest <= size as u32 * ms(600), "{longest:?}, {went}");
}

by_case!(
    a_unit_has_its_turn_beside_units_elsewhere in UNITS:
    of_a_hundred,
    of_four_hundred,
);
