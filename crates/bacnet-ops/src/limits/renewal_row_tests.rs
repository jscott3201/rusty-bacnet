//! The renewals' row at the global rate, where the network whose renewal has
//! the turn gives that to another request (#3321): requests elsewhere have
//! their fourth place all the same. The clock is paused, so every instant is
//! exact.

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

/// So many tasks that renew and so many that ask for no device, all behind
/// router 6, and the rate of that network.
const LOADS: [(u32, u32, u32); 3] = [(1, 1, 0), (2, 2, 0), (1, 1, 10)];

/// Renewals have three of four places. Those that take no turn and a reader of
/// a local device share the fourth in the order they asked: the reader waits
/// for one of each before it, and for its own. Before #3321 it had no place.
async fn a_reader_elsewhere_has_its_turn((renew, none, rate): (u32, u32, u32)) {
    let mut lab = lab(&[(6, rate)]);
    let renewals = lab.add(renew, Asks::Renewals, (6, 1..10), 10);
    let turnless = lab.add(none, OFTEN, (6, 1..10), 0);
    let reader = lab.add(1, Asks::Own, (0, 1..2), 50);
    tokio::time::sleep(RUN).await;
    let share = PLACES / 4 / (none as usize + 1);
    let places = [&renewals, &turnless, &reader].map(|tasks| went(tasks));
    assert!(about(places[0], PLACES * 3 / 4), "{places:?}");
    assert!(about(places[1], share * none as usize), "{places:?}");
    assert!(about(places[2], share), "{places:?}");
    for tasks in [&turnless, &reader] {
        let (longest, _) = of(tasks);
        assert!(longest <= (none + 1) * ms(400), "{longest:?}");
    }
}

by_case!(
    a_reader_elsewhere_has_its_turn in LOADS:
    beside_one_of_each,
    beside_two_of_each,
    at_a_rate_that_is_no_lower,
);

/// The rate of the local network, where the renewals are now, and its places
/// in a run.
const LOCAL: [(u32, usize); 2] = [(5, PLACES / 2), (10, PLACES * 4 / 5)];

/// The same with no router: the network's own rate has turns of these. It
/// gives renewals three of four of its places, and the reader behind a router
/// waits no longer than one here for one of each before it. At a rate that is
/// no lower than the shared one the network gives a renewal's turn to another
/// after three there, so the reader's place comes beside that one's.
async fn a_reader_elsewhere_has_its_turn_beside_a_local_network((rate, places): (u32, usize)) {
    let mut lab = lab(&[(0, rate)]);
    let renewals = lab.add(1, Asks::Renewals, (0, 1..2), 10);
    let turnless = lab.add(1, OFTEN, (0, 1..2), 0);
    let reader = lab.add(1, Asks::Own, (6, 1..2), 50);
    tokio::time::sleep(RUN).await;
    let all = [&renewals, &turnless, &reader].map(|tasks| went(tasks));
    assert!(about(all[0], places * 3 / 4), "{all:?}");
    assert!(about(all[1], places / 4), "{all:?}");
    assert!(about(all[2], PLACES - places), "{all:?}");
    let (longest, _) = of(&reader);
    assert!(longest <= ms(800), "{longest:?}");
}

by_case!(
    a_reader_elsewhere_has_its_turn_beside_a_local_network in LOCAL:
    at_half_the_rate,
    at_the_same_rate,
);

/// With no rate of the network's own, and with one that is as high as the
/// shared one.
const RATES: [u32; 2] = [0, 10];

/// A reader on the renewals' path has the path's turn after three of them,
/// which may be a renewal's turn at the global rate. That costs none of the
/// others theirs: the local reader waits for one of each before it.
async fn a_reader_elsewhere_has_its_turn_beside_one_on_the_path(rate: u32) {
    let mut lab = lab(&[(6, rate)]);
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

by_case!(
    a_reader_elsewhere_has_its_turn_beside_one_on_the_path in RATES:
    at_the_global_rate,
    at_the_same_rate_there,
);

/// Behind a router to a network at 2 a second a request without a turn goes
/// after three renewals there, whatever local requests do between: these end
/// the row at the global rate before it comes to the others' turn (#3321).
#[tokio::test(start_paused = true)]
async fn one_without_a_turn_goes_at_a_lower_rate_of_its_network() {
    // All the time, and every five seconds: how many go.
    for (asks, least, most) in [(Asks::ToNone(Duration::ZERO), 149, 151), (SELDOM, 53, 60)] {
        let mut lab = lab(&[(5, 2)]);
        let renewals = lab.add(1, Asks::Renewals, (5, 1..2), 10);
        let turnless = lab.add(1, asks, (5, 1..2), 0);
        let local = lab.add(1, Asks::Own, (0, 1..2), 50);
        tokio::time::sleep(RUN).await;
        let places = [&renewals, &turnless, &local].map(|tasks| went(tasks));
        assert!((least..=most).contains(&places[1]), "{places:?}");
        assert!(about(places[0], 600 - places[1]), "{places:?}");
        assert!(about(places[2], PLACES - 600), "{places:?}");
        let (longest, _) = of(&turnless);
        assert!(longest <= 2 * SECOND, "{longest:?}");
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

/// A renewal's turn that the path gives to another neither ends the renewals'
/// row nor counts in it: with one gone before, two more go after it, and then
/// the local poll.
#[tokio::test(start_paused = true)]
async fn a_renewals_turn_that_another_has_leaves_their_row() {
    let limits = Arc::new(RequestLimits::new(1));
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
    assert_eq!(names, "there renewal renewal local renewal renewal");
    nothing_left(&limits);
}

/// What a reader elsewhere had without this it has still: every fourth place
/// beside renewals alone, and one place later at the most where a request
/// without a turn comes every five seconds.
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
    }
}

/// How long a unit elsewhere is, in requests, and so in seconds what it owes
/// there.
const UNITS: [u64; 2] = [100, 400];

/// What a unit on network 6 owes at the rate there is paid to a reader there,
/// in the place of the next unit. That is no turn of the others', so these
/// have theirs after three renewals, and one without a turn behind router 5
/// waits for the reader's before its own. It waited for as long as the unit
/// took.
async fn one_without_a_turn_does_not_wait_for_a_unit_elsewhere(size: u64) {
    let mut lab = lab(&[(6, 5)]);
    lab.add(1, Asks::Units(size), (6, 1..2), 20);
    lab.add(1, Asks::Own, (6, 2..3), 20);
    lab.add(2, Asks::Renewals, (5, 1..3), 10);
    let turnless = lab.add(1, OFTEN, (5, 1..2), 0);
    // Every second place is network 6's, so a turn comes after 200 ms.
    let bound = 2 * 4 * ms(200);
    for _ in 0..2 {
        tokio::time::sleep(SECOND * size as u32).await;
        let (longest, went) = of(&turnless);
        assert!(longest <= bound, "{longest:?}, {went}");
    }
}

by_case!(
    one_without_a_turn_does_not_wait_for_a_unit_elsewhere in UNITS:
    of_a_hundred,
    of_four_hundred,
);

/// So many tasks whose renewals go unanswered, and the rate of their network.
const UNANSWERED: [(u32, u32); 3] = [(1, 2), (3, 2), (10, 2)];

/// Where each renewal goes unanswered the path gives every second turn to a
/// reader there, so there are never three renewals in a row at the network's
/// own rate. One without a turn has the place of the reader that came later:
/// it waits for one before it and for its own, each after one renewal. It had
/// no place at all. Of three places one is a renewal's, so each task's waits
/// for one of all tasks.
async fn one_without_a_turn_goes_beside_unanswered_renewals((tasks, rate): (u32, u32)) {
    let mut lab = lab(&[(5, rate)]);
    let renewals = lab.add(tasks, Asks::Unanswered, (5, 100..110), 400);
    let there = lab.add(1, Asks::Own, (5, 2..3), 50);
    let turnless = lab.add(1, OFTEN, (5, 1..2), 0);
    let local = lab.add(1, Asks::Own, (0, 1..2), 50);
    // A renewal keeps the path until its time is up.
    let bound = 2 * (SECOND / rate + ms(500));
    for _ in 0..2 {
        tokio::time::sleep(RUN).await;
        let waits = [&turnless, &there, &local].map(|tasks| of(tasks));
        assert!(
            waits.iter().all(|(longest, _)| *longest <= bound),
            "{waits:?}"
        );
        let (longest, went) = of(&renewals);
        assert!(longest <= 3 * tasks * SECOND / rate, "{longest:?}, {went}");
    }
}

by_case!(
    one_without_a_turn_goes_beside_unanswered_renewals in UNANSWERED:
    of_one_task,
    of_three_tasks,
    of_ten_tasks,
);

/// So many that ask for no device, all the time, beside so many renewals
/// elsewhere, on a network at so many places a second. With those the others'
/// turn at the global rate comes to the oldest every fourth place, just as a
/// network at three a second has its next.
const MANY: [(u32, u32, u32); 4] = [(1, 0, 2), (5, 0, 2), (20, 0, 2), (20, 3, 3)];

/// Behind a router to such a network, beside a reader there, renewals have
/// three of five places however many others take no turn: one of these goes
/// only after a renewal. The reader has one, and of those without a turn each
/// waits for five places for each that asked before it and for itself, but for
/// the reader that was there first. At three a second some places come late.
async fn renewals_keep_their_share_at_a_lower_rate((none, elsewhere, rate): (u32, u32, u32)) {
    let mut lab = lab(&[(5, rate)]);
    let renewals = lab.add(3, Asks::Renewals, (5, 100..103), 20);
    let there = lab.add(1, Asks::Own, (5, 1..2), 50);
    let turnless = lab.add(none, OFTEN, (5, 1..30), 0);
    lab.add(1, Asks::Own, (0, 1..2), 50);
    lab.add(elsewhere, Asks::Renewals, (0, 100..103), 20);
    tokio::time::sleep(RUN).await;
    let places = [&renewals, &there, &turnless].map(|tasks| went(tasks));
    let all: usize = places.iter().sum();
    assert!(all >= RUN.as_secs() as usize * 2, "{places:?}");
    for (went, fifths) in places.into_iter().zip([3, 1, 1]) {
        assert!(about(went, all * fifths / 5), "{places:?}");
    }
    let place = SECOND * 6 / (5 * rate);
    let (longest, _) = of(&renewals);
    assert!(longest <= 5 * place, "{longest:?}");
    let (longest, _) = of(&turnless);
    assert!(longest <= (5 * none + 4) * place, "{longest:?}");
}

by_case!(
    renewals_keep_their_share_at_a_lower_rate in MANY:
    beside_one_without_a_turn,
    beside_five_without_a_turn,
    beside_twenty_without_a_turn,
    beside_twenty_and_renewals_elsewhere,
);

/// The same at a rate that is no lower than the shared one: there the others'
/// turn comes to it, so it goes at no turn that the path gives to its reader.
/// Of 14 places six are renewals', six that reader's, and one each its own and
/// the local reader's.
#[tokio::test(start_paused = true)]
async fn one_without_a_turn_takes_none_of_the_paths_turns_at_the_global_rate() {
    for rate in [0, 10] {
        let mut lab = lab(&[(6, rate)]);
        let renewals = lab.add(3, Asks::Unanswered, (6, 100..103), 20);
        let there = lab.add(1, Asks::Own, (6, 2..3), 20);
        let turnless = lab.add(1, OFTEN, (6, 1..2), 0);
        let local = lab.add(1, Asks::Own, (0, 1..2), 50);
        tokio::time::sleep(RUN).await;
        let places = [&renewals, &there, &turnless, &local].map(|tasks| went(tasks));
        for (went, of_14) in places.into_iter().zip([6, 6, 1, 1]) {
            assert!(about(went, PLACES * of_14 / 14), "{places:?}");
        }
    }
}

/// Nor does the row change where such a turn comes between two requests of a
/// unit that has begun, and all others are on a network that is kept for the
/// next unit: with one gone before, two more go before the local poll.
#[tokio::test(start_paused = true)]
async fn one_between_units_leaves_the_renewals_row() {
    let limits = Arc::new(RequestLimits::new(10).with_network_rates(0, [(6, 10)]));
    let log = Log::new();
    let gate = limits.device_gate(&tests::at(6, 1));
    let first = limits.renewal(due_now(&limits, 600 * SECOND), &gate).await;
    let first = first.unwrap();
    for (network, requests) in [(0, 9), (6, 1)] {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        tokio::spawn(async move {
            let device = tests::at(network, 50);
            let unit = async {
                for _ in 0..requests {
                    ask(&limits, &log, &device, format!("unit{network}"), ms(20)).await?;
                }
                Ok::<_, TogetherError>(())
            };
            limits.together(&device, 600 * SECOND, unit).await.unwrap();
        });
        tokio::task::yield_now().await;
    }
    for device in 10..14 {
        renewal(&limits, &log, tests::at(6, device), "renewal", 600 * SECOND).await;
    }
    poll(&limits, &log, tests::at(6, 2), "there".into()).await;
    tokio::time::sleep(ms(50)).await;
    let path = first.path.as_deref().unwrap();
    path.note(Note::Unanswered(Instant::now()));
    drop(first);
    tokio::time::sleep(ms(1_100)).await;
    poll(&limits, &log, tests::at(0, 1), "local".into()).await;
    tokio::time::sleep(10 * SECOND).await;
    let names = log.names();
    assert_eq!(names[..8], ["unit0"; 8]);
    assert_eq!(
        names[8..].join(" "),
        "there unit0 unit6 renewal renewal local renewal renewal"
    );
    nothing_left(&limits);
}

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

/// On a network with a rate of its own renewals and one without a turn wait
/// for what a unit there owes elsewhere, for longer the longer that is: a
/// known limit. It is for the next unit there, which waits a quarter of a
/// second at the most for each request of the last one, little more than the
/// 200 ms that each took. What lets the others go sooner must not cost it more.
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

/// Nor may it cost that unit its turn where units elsewhere follow each other
/// too. When one without a turn had the place after three renewals there while
/// places were owed at both rates, the renewals held the unit back again, and
/// the one elsewhere began each time: this one waited three times as long.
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

/// A renewal in a unit's place doesn't count in the row at the global rate.
/// Network 6 has every second place there, and what a unit owes there is paid
/// to its renewals and its reader in the next unit's place. If those renewals
/// counted, the others' turn came every fourth place, each time as network 6
/// had just had one: one without a turn there waited until all was paid.
async fn a_renewal_in_a_units_place_is_none_of_the_row(size: u64) {
    let mut lab = lab(&[(6, 5)]);
    lab.add(1, Asks::Units(size), (6, 1..2), 20);
    lab.add(2, Asks::Unanswered, (6, 100..102), 300);
    lab.add(1, Asks::Own, (6, 2..3), 20);
    let turnless = lab.add(1, OFTEN, (6, 1..2), 0);
    lab.add(2, Asks::Renewals, (5, 1..3), 10);
    lab.add(1, Asks::Own, (0, 1..2), 50);
    tokio::time::sleep(3 * SECOND * size as u32).await;
    let (longest, went) = of(&turnless);
    assert!(longest <= 5 * SECOND, "{longest:?}, {went}");
}

by_case!(
    a_renewal_in_a_units_place_is_none_of_the_row in UNITS:
    after_a_hundred,
    after_four_hundred,
);
