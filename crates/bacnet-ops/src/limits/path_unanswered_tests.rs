//! The order on the path to a network behind a router after a request that
//! went unanswered (#3188): a unit waits for one of those at the most. The
//! clock is paused, so every instant is exact.

use super::super::tests::at;
use super::super::unit_tests::{Log, SECOND, ask, ms};
use super::super::*;
use super::doubt_tests::LIVE;
use super::tests::{ROUTED, log_of, nothing_left, there};

/// `future`, whose requests to `device` are of a `kind`: a unit's, or others
/// by themselves.
async fn of<F: Future>(
    limits: &RequestLimits,
    (kind, device): (&str, &DeviceAddress),
    future: F,
) -> F::Output {
    match kind {
        "unit" => limits.together(device, 9 * SECOND, future).await,
        _ => future.await,
    }
}

/// The turn for a request of a `kind`: a watch's, or the application's.
async fn turn(limits: &RequestLimits, (kind, device): (&str, &DeviceAddress)) -> Turn {
    let turn = match kind {
        "watch" => limits.hub_turn(device, LIVE).await,
        _ => limits.turn(device).await,
    };
    turn.unwrap()
}

/// One request of a `kind` to `device`, out for `time`, polled by a task
/// until it goes.
async fn one(
    limits: &Arc<RequestLimits>,
    log: &Log,
    (kind, device): (&'static str, u32),
    time: Duration,
) {
    let (limits, log) = (Arc::clone(limits), log.clone());
    tokio::spawn(async move {
        let device = there(device);
        let asked = async {
            let turn = turn(&limits, (kind, &device)).await;
            log.put(kind);
            tokio::time::sleep(time).await;
            drop(turn);
        };
        of(&limits, (kind, &device), asked).await;
    });
    tokio::task::yield_now().await;
}

/// Requests of a `kind` to `device`, each `pause` after the end of the one
/// before, and out for as long as `times` says in turn, in milliseconds. A
/// unit has two more, "later", answered in 20 ms. How long each waited goes
/// to `waits`, and "asks" to the log as a watch's begins to.
fn row(
    limits: &Arc<RequestLimits>,
    log: &Log,
    (kind, device, pause): (&'static str, u32, u64),
    times: &'static [u64],
    waits: &Arc<Mutex<Vec<Duration>>>,
) {
    let (limits, log, waits) = (Arc::clone(limits), log.clone(), Arc::clone(waits));
    tokio::spawn(async move {
        let device = there(device);
        for time in times.iter().cycle() {
            let asked = async {
                if kind == "watch" {
                    log.put("asks");
                }
                let from = Instant::now();
                let turn = turn(&limits, (kind, &device)).await;
                waits.locked().push(from.elapsed());
                log.put(kind);
                tokio::time::sleep(ms(*time)).await;
                drop(turn);
                for _ in 0..if kind == "unit" { 2 } else { 0 } {
                    ask(&limits, &log, &device, "later", ms(20)).await.unwrap();
                }
            };
            of(&limits, (kind, &device), asked).await;
            if pause > 0 {
                tokio::time::sleep(ms(pause)).await;
            }
        }
    });
}

/// Once a request of the application's own or of a watch's was out for a
/// second, a unit goes before the one of the other kind. That one is owed
/// the next gap, also ahead of a new one of the kind that went. After a
/// quicker one, or a unit's, the kinds go in turn as ever.
#[tokio::test(start_paused = true)]
async fn after_an_unanswered_request_a_unit_goes_next() {
    let quick = 20;
    for (first, waiting, expected) in [
        (
            ("unit", quick),
            [
                ("watch", quick),
                ("unit", quick),
                ("own", 999),
                ("own", quick),
            ],
            ["own", "watch", "unit", "own"],
        ),
        (
            ("unit", quick),
            [
                ("watch", quick),
                ("unit", quick),
                ("own", 1_000),
                ("own", quick),
            ],
            ["own", "unit", "watch", "own"],
        ),
        (
            ("own", 1_500),
            [
                ("own", quick),
                ("unit", quick),
                ("watch", quick),
                ("unit", quick),
            ],
            ["unit", "watch", "own", "unit"],
        ),
        (
            ("watch", 999),
            [
                ("own", quick),
                ("watch", 999),
                ("unit", quick),
                ("unit", quick),
            ],
            ["unit", "own", "watch", "unit"],
        ),
        (
            ("unit", 1_500),
            [
                ("unit", quick),
                ("watch", quick),
                ("own", quick),
                ("own", quick),
            ],
            ["own", "watch", "unit", "own"],
        ),
    ] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        one(&limits, &log, (first.0, 1), ms(first.1)).await;
        for (device, (kind, time)) in (2..).zip(waiting) {
            one(&limits, &log, (kind, device), ms(time)).await;
        }
        tokio::time::sleep(9 * SECOND).await;
        assert_eq!(log.names()[1..], expected, "{first:?} {waiting:?}");
        nothing_left(&limits);
    }
}

/// The same after a watch's: the own request that waited goes after one
/// unit, and before the next.
#[tokio::test(start_paused = true)]
async fn after_an_unanswered_one_of_a_watchs_a_unit_goes_next() {
    for (time, expected) in [
        (999, ["watch", "own", "unit", "watch", "own"]),
        (1_000, ["watch", "unit", "own", "watch", "unit"]),
    ] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        // From here on it is a watch's turn, then an own one's.
        for (device, kind) in [(1, "own"), (2, "unit"), (3, "watch")] {
            let time = if kind == "watch" { time } else { 20 };
            one(&limits, &log, (kind, device), ms(time)).await;
        }
        for (device, kind) in [
            (4, "watch"),
            (5, "unit"),
            (6, "own"),
            (7, "own"),
            (8, "unit"),
        ] {
            one(&limits, &log, (kind, device), ms(20)).await;
        }
        tokio::time::sleep(9 * SECOND).await;
        assert_eq!(log.names()[..2], ["own", "unit"]);
        assert_eq!(log.names()[2..7], expected, "{time}");
        nothing_left(&limits);
    }
}

/// It holds too if no unit waits as the unanswered request ends: one that
/// comes a moment later takes the turn from a watch's that hasn't gone.
#[tokio::test(start_paused = true)]
async fn a_unit_that_comes_after_an_unanswered_request_goes_next() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    // A unit went last, so a watch's would be next.
    limits.path(ROUTED).unwrap().unit_went();
    one(&limits, &log, ("own", 1), ms(1_500)).await;
    one(&limits, &log, ("watch", 2), ms(20)).await;
    tokio::time::sleep(SECOND).await;
    limits.without_turn(None).await.unwrap();
    // The watch's has the turn from 1.5 s on, and its place comes at 2 s.
    tokio::time::sleep(ms(600)).await;
    one(&limits, &log, ("unit", 3), ms(20)).await;
    tokio::time::sleep(9 * SECOND).await;
    let expected = [("own", 0), ("unit", 2_000), ("watch", 3_000)];
    assert_eq!(log.all(), log_of(&expected));
    nothing_left(&limits);
}

/// All three kinds without a pause, with every other request of the
/// application's own and of a watch's to a device that is silent: a unit's
/// first request waits for one of those and one short one at the most, and
/// the others have their turns.
#[tokio::test(start_paused = true)]
async fn a_unit_waits_for_one_unanswered_request_at_the_most() {
    for (own, watch) in [
        (&[6_000, 20][..], &[6_000, 20][..]),
        (&[6_000, 20], &[20, 6_000]),
        (&[6_000], &[6_000]),
        (&[24_000, 20], &[20, 20, 6_000]),
    ] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let (units, others) = (Arc::default(), Arc::default());
        row(&limits, &log, ("unit", 1, 0), &[20], &units);
        row(&limits, &log, ("own", 2, 0), own, &others);
        row(&limits, &log, ("watch", 3, 0), watch, &others);
        tokio::time::sleep(3_600 * SECOND).await;
        let case = format!("{own:?} {watch:?}");
        let silent = own.iter().chain(watch).max().unwrap();
        let longest = units.locked().iter().max().copied().unwrap();
        assert!(longest <= ms(silent + 20), "{case}: {longest:?}");
        let count = |name| log.when(name).len();
        let (own, watch, units) = (count("own"), count("watch"), count("unit"));
        assert!(own.abs_diff(watch) <= 1, "{case}: {own} {watch}");
        assert!(own > 100 && units <= 2 * own + 1, "{case}: {units} {own}");
    }
}

/// An application whose own requests take 1.2 s each, units without a pause,
/// and a watch's polls: each poll goes after the second unit at the latest,
/// whenever it comes.
#[tokio::test(start_paused = true)]
async fn slow_own_requests_and_units_dont_keep_a_poll_out() {
    for pause in [0, 700, 1_900, 5_000] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let waits = Arc::default();
        row(&limits, &log, ("unit", 1, 0), &[20], &waits);
        row(&limits, &log, ("own", 2, 0), &[1_200], &waits);
        row(&limits, &log, ("watch", 3, pause), &[20], &waits);
        tokio::time::sleep(600 * SECOND).await;
        let names = log.names();
        let mut polls = 0;
        for (i, _) in names.iter().enumerate().filter(|(_, name)| *name == "asks") {
            let until = names[i..].iter().take_while(|name| *name != "watch");
            let units = until.filter(|name| *name == "unit").count();
            assert!(units <= 2, "{pause}: {units} units before a poll");
            polls += 1;
        }
        assert!(polls > 80, "{pause}: {polls}");
        let own = log.when("own").len();
        assert!(own > 200, "{pause}: {own}");
    }
}

/// How long a request was out counts from when it went: neither its wait for
/// a place, nor for the write of a kept turn the read before it.
#[tokio::test(start_paused = true)]
async fn only_the_time_a_request_was_out_counts() {
    // The read of a pair and its write, or one request, by how long each is
    // out: whether a unit goes next.
    for (read, write, unit_next) in [
        (20, None, false),
        (1_000, None, true),
        (20, Some(20), false),
        (1_500, Some(20), false),
        (20, Some(1_000), true),
    ] {
        let limits = Arc::new(RequestLimits::new(1));
        let log = Log::new();
        one(&limits, &log, ("unit", 1), ms(20)).await;
        // It has the place at 1 s.
        let (others, first) = (Arc::clone(&limits), at(0, 1));
        tokio::spawn(async move { others.turn(&first).await.map(drop) });
        tokio::task::yield_now().await;
        let own = async {
            let turn = limits.turn(&there(2)).await.unwrap();
            log.put("own");
            tokio::time::sleep(ms(read)).await;
            if let Some(write) = write {
                let turn = limits.again_keeping_path(turn).await.unwrap();
                tokio::time::sleep(ms(write)).await;
                drop(turn);
            }
        };
        let others = async {
            tokio::time::sleep(ms(1_900)).await;
            assert_eq!(log.names(), ["unit"], "it has the turn, and no place");
            one(&limits, &log, ("watch", 3), ms(20)).await;
            one(&limits, &log, ("unit", 4), ms(20)).await;
        };
        tokio::join!(own, others);
        assert_eq!(log.when("own"), [2_000]);
        tokio::time::sleep(9 * SECOND).await;
        let next = if unit_next { "unit" } else { "watch" };
        assert_eq!(log.names()[2], next, "{read} {write:?}");
        nothing_left(&limits);
    }
}
