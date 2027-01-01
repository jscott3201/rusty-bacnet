//! The turn on the path (#3188) between the kinds of requests: rows of
//! units, a scan and a watch's polls share it. And a turn that its request
//! doesn't use, or keeps for one more.

use super::super::tests::at;
use super::super::unit_tests::{Log, SECOND, ask, ms, poll};
use super::super::*;
use super::doubt_tests::{LIVE, hub_ask};
use super::tests::{ROUTED, log_of, nothing_left, out, polled, there, waits, watched};

/// A unit of one request to `device`, polled by a task until it goes: it is
/// out for 20 ms.
async fn unit(limits: &Arc<RequestLimits>, log: &Log, device: u32, name: &str) {
    let (limits, log, name) = (Arc::clone(limits), log.clone(), name.to_string());
    tokio::spawn(async move {
        let device = there(device);
        let asked = ask(&limits, &log, &device, name, ms(20));
        limits.together(&device, 60 * SECOND, asked).await.unwrap();
    });
    tokio::task::yield_now().await;
}

/// The application's own requests go ahead of a watch's that wait for the
/// path, though those came first, but no two of them in a row: else a scan
/// would stop the watch. What was out before counts, and a unit's doesn't.
#[tokio::test(start_paused = true)]
async fn own_requests_go_ahead_of_a_watchs_but_not_twice_in_a_row() {
    for (own_out, expected) in [
        (true, ["unit", "w1", "own 1", "w2", "own 2", "w3", "own 3"]),
        (false, ["unit", "own 1", "w1", "own 2", "w2", "own 3", "w3"]),
    ] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        match own_out {
            true => out(&limits, &log, ms(100)).await,
            false => watched(&limits, &log, 1, "out").await,
        }
        for device in [2, 3, 4] {
            watched(&limits, &log, device, &format!("w{}", device - 1)).await;
        }
        for device in [5, 6, 7] {
            poll(&limits, &log, there(device), format!("own {}", device - 4)).await;
        }
        let device = there(9);
        let unit = ask(&limits, &log, &device, "unit", ms(20));
        limits.together(&device, SECOND, unit).await.unwrap();
        tokio::time::sleep(SECOND).await;
        assert_eq!(log.names()[1..], expected, "{own_out}");
        nothing_left(&limits);
    }
}

/// Units, own requests and a watch's that all wait go in turn, whatever
/// went last and in whatever order they came: so each waits for the one that
/// is out, and then for one of each other kind at the most before it and
/// before each of its own kind that came first.
#[tokio::test(start_paused = true)]
async fn units_own_requests_and_a_watchs_go_in_turn() {
    // The kind that is out, and then each round.
    for (first, round) in [
        ("unit", ["own", "watch", "unit"]),
        // The watch's is owed the turn, which a unit in between doesn't
        // take from it.
        ("own", ["unit", "watch", "own"]),
        ("watch", ["unit", "own", "watch"]),
    ] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        for (i, kind) in [first, "watch", "own", "unit"].into_iter().enumerate() {
            // One is out, and three of each kind wait.
            for n in 0..if i == 0 { 1 } else { 3 } {
                let device = 10 * u32::try_from(i).unwrap() + n;
                match kind {
                    "unit" => unit(&limits, &log, device, kind).await,
                    "own" => poll(&limits, &log, there(device), kind.into()).await,
                    _ => watched(&limits, &log, device, kind).await,
                }
            }
        }
        tokio::time::sleep(SECOND).await;
        let rounds = [round, round, round].concat();
        assert_eq!(log.names()[1..], rounds, "after the {first}");
        nothing_left(&limits);
    }
}

/// The watch's is owed the turn only if it waited as an own request went
/// before it: one that came later waits for the next own one all the same.
#[tokio::test(start_paused = true)]
async fn a_watchs_that_didnt_wait_is_owed_nothing() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    ask(&limits, &log, &there(1), "own", ms(20)).await.unwrap();
    unit(&limits, &log, 2, "unit").await;
    watched(&limits, &log, 3, "watch").await;
    poll(&limits, &log, there(4), "own".into()).await;
    tokio::time::sleep(SECOND).await;
    assert_eq!(log.names(), ["own", "unit", "own", "watch"]);
}

/// What a unit still sends once it has begun is of the units' turn as well:
/// an own request that comes meanwhile goes before the next unit, though one
/// went since that unit began.
#[tokio::test(start_paused = true)]
async fn a_units_later_requests_are_its_kinds_turn() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = there(1);
    let begun = limits.together(&device, 9 * SECOND, async {
        ask(&limits, &log, &device, "begun", ms(20)).await.unwrap();
        ask(&limits, &log, &there(2), "own", ms(20)).await.unwrap();
        ask(&limits, &log, &device, "begun", ms(20)).await.unwrap();
    });
    let others = async {
        tokio::time::sleep(ms(50)).await;
        unit(&limits, &log, 3, "unit").await;
        poll(&limits, &log, there(4), "own".into()).await;
    };
    tokio::join!(begun, others);
    tokio::time::sleep(SECOND).await;
    let expected = ["begun", "own", "begun", "own", "unit"];
    assert_eq!(log.names(), expected);
    nothing_left(&limits);
}

/// A request dropped as it waits for its place had no turn: the next of its
/// kind goes where it would have.
#[tokio::test(start_paused = true)]
async fn a_request_that_didnt_go_had_no_turn() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    ask(&limits, &log, &at(0, 1), "first", ms(0)).await.unwrap();
    let dropped = polled(waits(&limits, &log, 2, "dropped"));
    watched(&limits, &log, 3, "watch").await;
    poll(&limits, &log, there(4), "own".into()).await;
    drop(dropped);
    tokio::time::sleep(9 * SECOND).await;
    let expected = [("first", 0), ("own", 1_000), ("watch", 2_000)];
    assert_eq!(log.all(), log_of(&expected));
    nothing_left(&limits);
}

/// A routine whose next unit begins as the last one ends, three requests of
/// 50 ms each to `device`, `pause` apart.
fn routine(limits: &Arc<RequestLimits>, log: &Log, device: u32, pause: Duration) {
    let (limits, log) = (Arc::clone(limits), log.clone());
    tokio::spawn(async move {
        let device = there(device);
        loop {
            let unit = async {
                for name in ["unit", "later", "later"] {
                    ask(&limits, &log, &device, name, ms(50)).await.unwrap();
                    if !pause.is_zero() {
                        tokio::time::sleep(pause).await;
                    }
                }
            };
            limits.together(&device, 9 * SECOND, unit).await;
        }
    });
}

/// Routines whose units follow each other without a pause, and overlap, hold
/// up neither an own request nor a watch's for longer than the unit that has
/// begun lasts: no other begins before the two have gone.
#[tokio::test(start_paused = true)]
async fn rows_of_units_let_the_others_go_between() {
    for routines in [1, 2, 3] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        for device in 0..routines {
            routine(&limits, &log, 10 + device, ms(0));
        }
        tokio::time::sleep(ms(210)).await;
        // The second unit has begun at 150 ms, and lasts until 300 ms.
        watched(&limits, &log, 1, "watch").await;
        poll(&limits, &log, there(2), "own".into()).await;
        tokio::time::sleep(SECOND).await;
        assert_eq!(log.when("own"), [300], "{routines}");
        assert_eq!(log.when("watch"), [320], "{routines}");
        assert_eq!(log.when("unit")[..3], [0, 150, 340], "{routines}");
    }
}

/// Units, a scan and a watch's polls, each without a pause: each kind has
/// its turns, however many routines there are, and whether or not their units
/// leave gaps in which another begins. The time that units have the path is
/// owed to the other two: they have as much of it together, and each of them
/// as much as the other.
#[tokio::test(start_paused = true)]
async fn all_three_kinds_without_a_pause_have_their_turns() {
    for (routines, pause) in [(1, 0), (2, 0), (3, 0), (1, 10), (3, 10)] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        for device in 0..routines {
            routine(&limits, &log, 10 + device, ms(pause));
        }
        for name in ["own", "watch"] {
            let (limits, log) = (Arc::clone(&limits), log.clone());
            tokio::spawn(async move {
                let device = there(if name == "own" { 1 } else { 2 });
                loop {
                    match name {
                        "own" => ask(&limits, &log, &device, name, ms(50)).await.unwrap(),
                        _ => hub_ask(&limits, &log, (&device, LIVE), name, ms(50)).await,
                    }
                }
            });
        }
        tokio::time::sleep(60 * SECOND).await;
        let case = format!("{routines} routines, {pause} ms");
        let count = |name| log.when(name).len();
        let (units, own, watch) = (count("unit"), count("own"), count("watch"));
        assert!(own.abs_diff(watch) <= 1, "{case}: {own} {watch}");
        // A unit has three requests, and each request takes 50 ms.
        let (by_units, by_others) = (3 * 50 * units, 50 * (own + watch));
        if pause == 0 {
            assert_eq!((units, own, watch), (200, 300, 300), "{case}");
            assert_eq!((by_units, by_others), (30_000, 30_000), "{case}");
        }
        // In a unit's pauses the others go too, never the other way round.
        assert!(units > 100, "{case}: {units}");
        assert!(by_units <= by_others, "{case}: {by_units} {by_others}");
        for name in ["own", "watch"] {
            let gaps: Vec<_> = log.when(name).windows(2).map(|w| w[1] - w[0]).collect();
            // At most what the units that have begun still send, a new one
            // and one of the other kind lie between two.
            let most = if pause == 0 { 250 } else { 600 };
            assert!(gaps.iter().all(|gap| *gap <= most), "{case}: {gaps:?}");
        }
    }
}

/// A request that is next and that nobody polls any more is passed over a
/// moment after its place has come: also where a unit went before it. The
/// others go on with that place, and it has another once it is polled again.
#[tokio::test(start_paused = true)]
async fn a_turn_nobody_polls_is_lost_as_its_place_comes() {
    for (moved, again) in [(false, false), (false, true), (true, false), (true, true)] {
        let limits = Arc::new(RequestLimits::new(1));
        let log = Log::new();
        ask(&limits, &log, &at(0, 1), "first", ms(0)).await.unwrap();
        let left = polled(waits(&limits, &log, 2, "left"));
        if moved {
            let device = at(0, 9);
            let (limits, log) = (Arc::clone(&limits), log.clone());
            tokio::spawn(async move {
                let asked = ask(&limits, &log, &device, "unit", ms(0));
                limits.together(&device, 9 * SECOND, asked).await.unwrap();
            });
            tokio::task::yield_now().await;
        }
        // By the order, and not as they came.
        watched(&limits, &log, 3, "watch").await;
        poll(&limits, &log, there(4), "own".into()).await;
        tokio::time::sleep(5_500 * ms(1)).await;
        let went: &[_] = match moved {
            false => &[("first", 0), ("own", 1_050), ("watch", 2_050)],
            true => &[
                ("first", 0),
                ("unit", 1_000),
                ("own", 2_050),
                ("watch", 3_050),
            ],
        };
        assert_eq!(log.all(), log_of(went), "{moved}");
        match again {
            true => {
                left.await;
                assert_eq!(log.when("left"), [5_500], "{moved}");
            }
            false => drop(left),
        }
        nothing_left(&limits);
        limits.without_turn(None).await.unwrap();
        // By the rate behind what went last, and at once where it didn't go.
        let next = if again { 6_500 } else { 5_500 };
        assert_eq!(log.elapsed(), ms(next), "{moved} {again}");
    }
}

/// A request has its place in line from when it first waited for the path at
/// its network's rate too, where others wait that need no turn, as a search
/// does: it goes ahead of those that came after it.
#[tokio::test(start_paused = true)]
async fn a_request_keeps_its_place_in_line_at_its_networks_rate() {
    for global in [0, 1] {
        let limits = RequestLimits::new(global).with_network_rates(0, [(ROUTED, 1)]);
        let limits = Arc::new(limits);
        let log = Log::new();
        out(&limits, &log, ms(500)).await;
        poll(&limits, &log, there(2), "own".into()).await;
        for _ in 0..3 {
            let (limits, log) = (Arc::clone(&limits), log.clone());
            tokio::spawn(async move {
                limits.without_turn(Some(ROUTED)).await.unwrap();
                log.put("search");
            });
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(9 * SECOND).await;
        assert_eq!(log.names(), ["out", "own", "search", "search", "search"]);
        assert_eq!(log.when("own"), [1_000], "{global}");
        nothing_left(&limits);
    }
}

/// With a rate for the network and a global one a request that is polled
/// loses its turn at neither. After three places, half a second apart, the
/// first has the next global one at 2 s. The network has one a second, so
/// the others go at 3 and 4 s (#3237), though the global rate has a place at
/// 2.5 s.
#[tokio::test(start_paused = true)]
async fn a_request_that_is_polled_keeps_the_turn_through_both_rates() {
    let limits = RequestLimits::new(2).with_network_rates(0, [(ROUTED, 1)]);
    let limits = Arc::new(limits);
    let log = Log::new();
    out(&limits, &log, ms(0)).await;
    for n in 0..3 {
        limits.without_turn(None).await.unwrap();
        assert_eq!(log.elapsed(), ms(500 * (n + 1)));
    }
    for device in [2, 3, 4] {
        poll(&limits, &log, there(device), format!("{device}")).await;
    }
    tokio::time::sleep(5 * SECOND).await;
    let expected = [("out", 0), ("2", 2_000), ("3", 3_000), ("4", 4_000)];
    assert_eq!(log.all(), log_of(&expected));
    nothing_left(&limits);
}

/// A unit may ask another device on its network between requests to its own:
/// its turn on the path has ended with its request, so it doesn't wait for
/// itself.
#[tokio::test(start_paused = true)]
async fn a_unit_asks_another_device_on_its_network() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = there(9);
    let unit = limits.together(&device, 9 * SECOND, async {
        ask(&limits, &log, &device, "own", ms(30)).await?;
        ask(&limits, &log, &there(2), "another", ms(30)).await?;
        ask(&limits, &log, &device, "own", ms(30)).await
    });
    unit.await.unwrap();
    let expected = [("own", 0), ("another", 30), ("own", 60)];
    assert_eq!(log.all(), log_of(&expected));
    nothing_left(&limits);
}

/// A turn kept with its path for one more request, as a write after the read
/// that allows it: nothing goes to that network between the two, a unit's
/// neither, and the second waits for no token of the caller's. At the global
/// rate the second goes ahead of what waits there, and the path is free
/// after it. A request to the same device waits for its gate meanwhile, and
/// keeps its place in line for that.
#[tokio::test(start_paused = true)]
async fn a_turn_that_keeps_its_path_lets_nobody_between() {
    // The caller's own rate, where it has one: two tokens a second apart.
    for bucket in [None, Some(Arc::new(TokenBucket::new(1, 1)))] {
        let limits = Arc::new(RequestLimits::new(10));
        let log = Log::new();
        let account = Arc::new(Account::new(bucket));
        let pair = charged(Arc::clone(&account), async {
            let turn = limits.turn(&there(1)).await.unwrap();
            log.put("read");
            poll(&limits, &log, there(1), "own device".into()).await;
            poll(&limits, &log, there(2), "own".into()).await;
            watched(&limits, &log, 3, "watch").await;
            unit(&limits, &log, 4, "unit").await;
            for i in 0..20 {
                poll(&limits, &log, at(0, i), "local".into()).await;
            }
            tokio::time::sleep(ms(30)).await;
            let turn = limits.again_keeping_path(turn).await.unwrap();
            log.put("write");
            drop(turn);
        });
        pair.await;
        assert_eq!(log.when("write"), [100]);
        tokio::time::sleep(4 * SECOND).await;
        let names = log.names().into_iter();
        let there: Vec<_> = names.filter(|name| name != "local").collect();
        let expected = ["read", "write", "unit", "watch", "own device", "own"];
        assert_eq!(there, expected);
        assert_eq!(account.requests(), 2);
        assert_eq!(limits.recent(), 26);
        nothing_left(&limits);
    }
}

/// In a unit a turn that keeps its path ends with the unit's time, the wait
/// for its place too, and its device and the path are free then.
#[tokio::test(start_paused = true)]
async fn a_turn_that_keeps_its_path_ends_with_its_unit() {
    for rate in [0, 1] {
        let limits = Arc::new(RequestLimits::new(rate));
        let log = Log::new();
        let device = there(9);
        let pair = limits.together(&device, ms(1_500), async {
            let mut turn = limits.turn(&device).await?;
            for _ in 0..2 {
                log.put("unit");
                poll(&limits, &log, there(2), "other".into()).await;
                turn = limits.again_keeping_path(turn).await?;
            }
            drop(turn);
            Ok::<_, TogetherError>(())
        });
        let ended = pair.await;
        assert_eq!(ended.is_err(), rate == 1, "a place at 2 s is too late");
        tokio::time::sleep(5 * SECOND).await;
        let names = log.names();
        assert_eq!(names, ["unit", "unit", "other", "other"], "{rate}");
        nothing_left(&limits);
    }
}
