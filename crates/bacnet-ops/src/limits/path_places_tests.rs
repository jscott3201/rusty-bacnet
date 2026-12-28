//! A request that has the turn on the path to a network behind a router and
//! waits for its place at the rates (#3188): one that is polled late keeps
//! both, the second of a kept turn waits for as little as it can, and a unit
//! that waits behind one isn't held up for want of a place. The clock is
//! paused, so every instant is exact.

use super::super::tests::at;
use super::super::unit_tests::{Log, SECOND, ask, ms, poll};
use super::super::*;
use super::GRACE;
use super::doubt_tests::{LIVE, hub_ask};
use super::tests::{ROUTED, log_of, nothing_left, out, polled, there, waits};

/// Units of three requests to `device`, each answered in 20 ms and named
/// `name`, without a pause.
fn units(limits: &Arc<RequestLimits>, log: &Log, device: DeviceAddress, name: &'static str) {
    let (limits, log) = (Arc::clone(limits), log.clone());
    tokio::spawn(async move {
        loop {
            let unit = async {
                for _ in 0..3 {
                    ask(&limits, &log, &device, name, ms(20)).await.unwrap();
                }
            };
            limits.together(&device, 60 * SECOND, unit).await;
        }
    });
}

/// Requests to `device` one after another without a pause, each answered in
/// 20 ms: the application's own, or a watch's if `watch`.
fn reader(limits: &Arc<RequestLimits>, log: &Log, device: DeviceAddress, watch: bool) {
    let (limits, log) = (Arc::clone(limits), log.clone());
    tokio::spawn(async move {
        loop {
            let (name, time) = ("reader", ms(20));
            match watch {
                true => hub_ask(&limits, &log, (&device, LIVE), name, time).await,
                false => ask(&limits, &log, &device, name, time).await.unwrap(),
            }
        }
    });
}

/// On more than one thread a request is polled some time after its place
/// came, as its task waits for a thread. It keeps the turn and that place,
/// however soon the others are polled.
#[tokio::test(start_paused = true)]
async fn a_request_polled_late_keeps_its_turn_and_its_place() {
    for (late, went) in [
        (0, [("late", 1_000), ("other", 2_000)]),
        (3, [("late", 1_003), ("other", 2_000)]),
        (249, [("late", 1_249), ("other", 2_000)]),
        // Nobody polls that one, as far as the others know: it lost both,
        // but goes before one that hasn't gone.
        (251, [("late", 1_251), ("other", 2_251)]),
        (1_010, [("other", 2_000), ("late", 3_000)]),
    ] {
        let limits = Arc::new(RequestLimits::new(1));
        let log = Log::new();
        limits.without_turn(None).await.unwrap();
        let request = polled(waits(&limits, &log, 2, "late"));
        poll(&limits, &log, there(3), "other".into()).await;
        tokio::time::sleep(ms(1_000 + late)).await;
        request.await;
        tokio::time::sleep(9 * SECOND).await;
        assert_eq!(log.all(), log_of(&went), "{late}");
        nothing_left(&limits);
    }
}

/// So does the first of those that wait as the turn comes free: a unit's
/// next request isn't passed over for one that may stay unanswered.
#[tokio::test(start_paused = true)]
async fn the_first_in_order_is_polled_late_and_isnt_passed_over() {
    let grace = u64::try_from(GRACE.as_millis()).unwrap();
    for (late, first, other) in [
        (0, 100, 100),
        (3, 103, 103),
        (grace - 1, 99 + grace, 99 + grace),
        // Nobody polls that one, as far as the other knows.
        (grace + 1, 120 + grace, 100 + grace),
    ] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        out(&limits, &log, ms(100)).await;
        let request = polled(waits(&limits, &log, 2, "first"));
        poll(&limits, &log, there(3), "other".into()).await;
        tokio::time::sleep(ms(100 + late)).await;
        request.await;
        tokio::time::sleep(SECOND).await;
        assert_eq!(log.when("first"), [u128::from(first)], "{late}");
        assert_eq!(log.when("other"), [u128::from(other)], "{late}");
        nothing_left(&limits);
    }
}

/// The second request of a kept turn goes ahead at the rates as a unit's
/// later ones do: local units that fill the rate without a pause don't hold
/// it back, and with it its whole network.
#[tokio::test(start_paused = true)]
async fn a_turn_that_keeps_its_path_doesnt_wait_behind_new_units() {
    for rows in [0, 1, 2] {
        for network in [0, 10] {
            let limits = RequestLimits::new(10).with_network_rates(0, [(ROUTED, network)]);
            let limits = Arc::new(limits);
            let log = Log::new();
            let turn = limits.turn(&there(1)).await.unwrap();
            for row in 0..rows {
                units(&limits, &log, at(0, 9 + row), "local");
            }
            poll(&limits, &log, there(2), "neighbour".into()).await;
            tokio::time::sleep(ms(350)).await;
            drop(limits.again_keeping_path(turn).await.unwrap());
            // At once, or the next place: those that have begun came later.
            let place = if rows == 0 { 350 } else { 400 };
            assert_eq!(log.elapsed(), ms(place), "{rows} {network}");
        }
    }
}

/// Among those that go so it has its place from when the first request of its
/// turn came: before a unit that began since then.
#[tokio::test(start_paused = true)]
async fn a_turn_that_keeps_its_path_goes_before_units_that_came_later() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    let turn = limits.turn(&there(1)).await.unwrap();
    units(&limits, &log, at(0, 9), "local");
    tokio::time::sleep(ms(1_500)).await;
    drop(limits.again_keeping_path(turn).await.unwrap());
    log.put("write");
    tokio::time::sleep(2 * SECOND).await;
    let expected = [("local", 1_000), ("write", 2_000), ("local", 3_000)];
    assert_eq!(log.all()[..3], log_of(&expected));
}

/// Nor does it wait for a token behind the caller's other requests: it owes
/// that, and the caller's next request waits for one more. One that doesn't
/// go, as its wait is dropped or its unit's time ends, owes nothing.
#[tokio::test(start_paused = true)]
async fn a_turn_that_keeps_its_path_waits_for_no_token() {
    for (write, others) in [
        ("goes", [2_000, 3_000, 4_000]),
        ("dropped", [1_000, 2_000, 3_000]),
        ("over", [1_000, 2_000, 3_000]),
    ] {
        // The global rate has no place for the write before 1 s.
        let limits = Arc::new(RequestLimits::new(if write == "goes" { 0 } else { 1 }));
        let log = Log::new();
        let bucket = Some(Arc::new(TokenBucket::new(1, 1)));
        let account = Arc::new(Account::new(bucket));
        let device = there(1);
        let pair = limits.together(&device, ms(500), async {
            let turn = limits.turn(&device).await?;
            let kept = limits.again_keeping_path(turn);
            match write {
                "dropped" => drop(tokio::time::timeout(ms(400), kept).await),
                _ => drop(kept.await?),
            }
            Ok::<_, TogetherError>(())
        });
        let ended = charged(Arc::clone(&account), pair).await;
        assert_eq!(ended.is_err(), write == "over");
        let sent = if write == "goes" { 2 } else { 1 };
        assert_eq!(account.requests(), sent, "{write}");
        // Its place at the global rate went back too.
        for _ in 0..3 {
            let (limits, log) = (Arc::clone(&limits), log.clone());
            tokio::spawn(charged(Arc::clone(&account), async move {
                limits.without_turn(None).await.unwrap();
                log.put("other");
            }));
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(9 * SECOND).await;
        assert_eq!(log.when("other"), others, "{write}");
        nothing_left(&limits);
    }
}

/// 32 calls of the caller's stand in line for its tokens as it reads: the
/// write goes at once, and with it the network is free again.
#[tokio::test(start_paused = true)]
async fn a_callers_other_calls_dont_hold_a_kept_path_up() {
    let limits = Arc::new(RequestLimits::new(20));
    let log = Log::new();
    let account = Arc::new(Account::new(Some(Arc::new(TokenBucket::new(1, 1)))));
    let device = there(1);
    let turn = charged(Arc::clone(&account), limits.turn(&device));
    let turn = turn.await.unwrap();
    for device in 0..32 {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        tokio::spawn(charged(Arc::clone(&account), async move {
            ask(&limits, &log, &at(0, device), "call", ms(20)).await
        }));
        tokio::task::yield_now().await;
    }
    poll(&limits, &log, there(2), "neighbour".into()).await;
    tokio::time::sleep(ms(20)).await;
    drop(
        charged(account, limits.again_keeping_path(turn))
            .await
            .unwrap(),
    );
    assert_eq!(log.elapsed(), ms(50));
    tokio::time::sleep(60 * SECOND).await;
    assert_eq!(log.when("neighbour"), [100]);
    // Each has the token it was promised, which the write didn't take.
    let calls: Vec<u128> = (1..=32).map(|n| n * 1_000).collect();
    assert_eq!(log.when("call"), calls);
}

/// Local units without a pause fill the rate, so an own request has no place
/// before they stop (#3270). It has the turn on the path to its network: a
/// unit there that waits for that would have got a place, so the one before
/// it gets one as a unit's first request. Both go on all the time, and so
/// they do with a watch's poll in place of the own request, and at whichever
/// rate it is. No place is lost, and none used twice.
#[tokio::test(start_paused = true)]
async fn a_unit_isnt_held_up_by_a_request_without_a_place() {
    for watch in [false, true] {
        // Local units fill the global rate, and those of another device
        // there its network's, where that has one.
        for network in [0, 10] {
            let limits = RequestLimits::new(10).with_network_rates(0, [(ROUTED, network)]);
            let limits = Arc::new(limits);
            let log = Log::new();
            units(&limits, &log, at(0, 9), "local");
            tokio::time::sleep(ms(350)).await;
            // The last kind to go, so that the unit doesn't take the turn.
            limits.path(ROUTED).unwrap().unit_went();
            reader(&limits, &log, there(3), watch);
            tokio::time::sleep(5 * SECOND).await;
            let case = format!("{watch} {network}");
            assert_eq!(log.when("reader"), [], "{case}: it has no place");
            // It comes as the reader waits for its place.
            units(&limits, &log, there(4), "unit");
            tokio::time::sleep(600 * SECOND).await;
            let first = [log.when("reader")[0], log.when("unit")[0]];
            assert!(first.iter().all(|at| *at < 6_500), "{case}: {first:?}");
            for name in ["reader", "unit", "local"] {
                let went = log.when(name);
                let went = &went[went.len() / 2..];
                let gap = went.windows(2).map(|w| w[1] - w[0]).max().unwrap();
                assert!(gap <= 1_500, "{case}: {name} waited {gap} ms");
            }
            // One place each, none empty.
            let times = log.all().into_iter().map(|(_, at)| at);
            assert!(
                times.eq((0..).map(|i| i * 100).take(log.all().len())),
                "{case}"
            );
            assert_eq!(log.all().len(), 6_054, "{case}");
        }
    }
}

/// A place that came as a unit began to wait is used, and not given up for
/// an earlier one: at a rate of 3 a second it comes within a millisecond,
/// and the clock's timers a little later.
#[tokio::test(start_paused = true)]
async fn a_place_that_has_come_is_not_booked_again() {
    let limits = Arc::new(RequestLimits::new(3));
    let log = Log::new();
    limits.without_turn(None).await.unwrap();
    // The last kind to go, so that this unit doesn't take the turn.
    limits.path(ROUTED).unwrap().unit_went();
    reader(&limits, &log, there(3), false);
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_micros(333_500)).await;
    let (unit, device) = (Arc::clone(&limits), there(4));
    let unit = tokio::spawn(async move {
        let turn = unit.turn(&device);
        drop(unit.together(&device, SECOND, turn).await.unwrap());
    });
    unit.await.unwrap();
    assert_eq!(log.when("reader"), [334]);
    assert_eq!(log.elapsed().as_millis(), 667);
}

/// A unit that comes brings the request before it an earlier place, ahead of
/// all that are no unit's, and so itself.
#[tokio::test(start_paused = true)]
async fn a_unit_brings_the_place_before_it_forward() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    // Places up to 9 s.
    for device in 0..10 {
        poll(&limits, &log, at(0, device), "local".into()).await;
    }
    limits.path(ROUTED).unwrap().unit_went();
    poll(&limits, &log, there(2), "own".into()).await;
    tokio::time::sleep(ms(500)).await;
    let device = there(3);
    let unit = ask(&limits, &log, &device, "unit", ms(0));
    let unit = limits.together(&device, 9 * SECOND, unit);
    unit.await.unwrap();
    tokio::time::sleep(20 * SECOND).await;
    let expected = [("local", 0), ("own", 1_000), ("unit", 2_000)];
    assert_eq!(log.all()[..3], log_of(&expected));
    let local: Vec<_> = [0].into_iter().chain((3..12).map(|n| n * 1_000)).collect();
    assert_eq!(
        log.when("local"),
        local,
        "each has a place, and none is empty"
    );
    nothing_left(&limits);
}

/// The unit learns that the request before it has an earlier place now: as
/// nobody polls that one any more, the unit has the turn soon after it.
#[tokio::test(start_paused = true)]
async fn a_unit_doesnt_wait_for_a_place_given_up() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    // Places up to 9 s.
    for device in 0..10 {
        poll(&limits, &log, at(0, device), "local".into()).await;
    }
    limits.path(ROUTED).unwrap().unit_went();
    let left = polled(waits(&limits, &log, 2, "left"));
    let device = there(3);
    let unit = ask(&limits, &log, &device, "unit", ms(0));
    let unit = limits.together(&device, 9 * SECOND, unit);
    let left = async {
        tokio::time::sleep(ms(500)).await;
        // It books the place at 1 s, and is left again.
        let left = polled(left);
        tokio::time::sleep(20 * SECOND).await;
        drop(left);
    };
    let (unit, ()) = tokio::join!(unit, left);
    unit.unwrap();
    assert_eq!(log.when("unit"), [2_000]);
    nothing_left(&limits);
}
