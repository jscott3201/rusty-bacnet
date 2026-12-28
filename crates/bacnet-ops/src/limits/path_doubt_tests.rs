//! A watch hub's requests on the path behind a router (#3188), by what it
//! knows of the devices: those that may not be answered go behind the
//! others, and take a quarter of the path's time at the most.

use super::super::tests::at;
use super::super::unit_tests::{Log, SECOND, ask, ms, poll};
use super::super::*;
use super::tests::{ROUTED, log_of, nothing_left, there};

/// A hub's request to a device that answered its last one.
pub(super) const LIVE: HubAsk = HubAsk {
    to: Whom::Answering,
    number: None,
};

/// One to a device in doubt.
pub(super) const DOUBT: HubAsk = HubAsk {
    to: Whom::InDoubt,
    ..LIVE
};

/// One to a silent device.
pub(super) const SILENT: HubAsk = HubAsk {
    to: Whom::Silent,
    ..LIVE
};

/// One of a hub's requests to `device`, which `asks` so and is out for
/// `answer`.
pub(super) async fn hub_ask(
    limits: &RequestLimits,
    log: &Log,
    (device, asks): (&DeviceAddress, HubAsk),
    name: impl Into<String>,
    answer: Duration,
) {
    let turn = limits.hub_turn(device, asks).await.unwrap();
    log.put(name);
    tokio::time::sleep(answer).await;
    drop(turn);
}

/// [`hub_ask`] on a task of its own, queued before this returns.
pub(super) async fn hubs(
    limits: &Arc<RequestLimits>,
    log: &Log,
    (device, asks): (u32, HubAsk),
    name: &str,
    answer: Duration,
) {
    let (limits, log, name) = (Arc::clone(limits), log.clone(), name.to_string());
    tokio::spawn(async move {
        hub_ask(&limits, &log, (&there(device), asks), name, answer).await;
    });
    tokio::task::yield_now().await;
}

/// A request to device 1 of the application's own, out for `answer`.
async fn own_out(limits: &Arc<RequestLimits>, log: &Log, answer: Duration) {
    let (limits, log) = (Arc::clone(limits), log.clone());
    tokio::spawn(async move { ask(&limits, &log, &there(1), "out", answer).await });
    tokio::task::yield_now().await;
}

/// Of a hub's requests that wait, those to devices that answer go in the
/// order they came. One to a device in doubt goes before them once the
/// wait after the last such one is over, and behind everything until then.
#[tokio::test(start_paused = true)]
async fn one_in_doubt_goes_first_once_its_wait_is_over() {
    // Whether one in doubt took 100 ms before, so the next waits 300 ms.
    for (lost, expected) in [
        (
            false,
            vec![("out", 0), ("doubt", 500), ("live 1", 600), ("live 2", 700)],
        ),
        (
            true,
            vec![
                ("lost", 0),
                ("out", 100),
                ("live 1", 350),
                ("doubt", 450),
                ("live 2", 550),
            ],
        ),
    ] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        if lost {
            hubs(&limits, &log, (9, DOUBT), "lost", ms(100)).await;
        }
        own_out(&limits, &log, if lost { ms(250) } else { ms(500) }).await;
        hubs(&limits, &log, (2, LIVE), "live 1", ms(100)).await;
        hubs(&limits, &log, (3, LIVE), "live 2", ms(100)).await;
        hubs(&limits, &log, (4, DOUBT), "doubt", ms(100)).await;
        tokio::time::sleep(5 * SECOND).await;
        assert_eq!(log.all(), log_of(&expected), "{lost}");
        nothing_left(&limits);
    }
}

/// With nobody else waiting one in doubt goes at once, however long the last
/// took. One to a silent device waits three times that in any case, though
/// the path is free.
#[tokio::test(start_paused = true)]
async fn one_in_doubt_uses_a_free_path_and_a_silent_one_doesnt() {
    for (asks, second) in [(DOUBT, 1_000), (SILENT, 4_000)] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        hubs(&limits, &log, (1, SILENT), "first", SECOND).await;
        hubs(&limits, &log, (2, asks), "second", SECOND).await;
        tokio::time::sleep(20 * SECOND).await;
        let expected = [("first", 0), ("second", second)];
        assert_eq!(log.all(), log_of(&expected), "{asks:?}");
        nothing_left(&limits);
    }
}

/// The wait counts the time that a request was out: one answered fast holds
/// the next up for as little, and a device that answered until then starts
/// one too by leaving a request unanswered. An own request, or a unit's,
/// starts none, and waits for none.
#[tokio::test(start_paused = true)]
async fn the_wait_is_three_times_as_long_as_the_last_took() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let lost = |asks, answer, unanswered| {
        let limits = Arc::clone(&limits);
        async move {
            let turn = limits.hub_turn(&there(1), asks).await.unwrap();
            tokio::time::sleep(answer).await;
            if unanswered {
                turn.unanswered();
            }
        }
    };
    let next = async || {
        let from = Instant::now();
        hub_ask(&limits, &log, (&there(2), SILENT), "next", ms(0)).await;
        from.elapsed()
    };
    lost(SILENT, ms(200), false).await;
    assert_eq!(next().await, ms(600));
    lost(DOUBT, ms(50), false).await;
    assert_eq!(next().await, ms(150));
    lost(LIVE, SECOND, false).await;
    assert_eq!(next().await, ms(0), "it was answered");
    lost(LIVE, SECOND, true).await;
    assert_eq!(next().await, 3 * SECOND);

    let device = there(1);
    ask(&limits, &log, &device, "own", SECOND).await.unwrap();
    let unit = ask(&limits, &log, &device, "unit", SECOND);
    limits.together(&device, 9 * SECOND, unit).await.unwrap();
    assert_eq!(next().await, ms(0));
    lost(SILENT, SECOND, false).await;
    let from = Instant::now();
    ask(&limits, &log, &device, "own", ms(0)).await.unwrap();
    let unit = ask(&limits, &log, &device, "unit", ms(0));
    limits.together(&device, SECOND, unit).await.unwrap();
    hub_ask(&limits, &log, (&device, LIVE), "live", ms(0)).await;
    assert_eq!(from.elapsed(), ms(0));
    nothing_left(&limits);
}

/// The shorter of two waits doesn't cut the longer one short.
#[tokio::test(start_paused = true)]
async fn a_fast_answer_doesnt_end_a_longer_wait() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    hub_ask(&limits, &log, (&there(1), SILENT), "slow", SECOND).await;
    hub_ask(&limits, &log, (&there(2), DOUBT), "fast", ms(10)).await;
    hub_ask(&limits, &log, (&there(3), SILENT), "next", ms(0)).await;
    assert_eq!(log.when("next"), [4_000]);
}

/// However many silent devices are asked without a pause, they have a
/// quarter of the path's time together, each in its turn, and a scan and a
/// watch's polls the rest.
#[tokio::test(start_paused = true)]
async fn silent_devices_take_a_quarter_of_the_paths_time() {
    for own in [false, true] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        for device in 1..=5 {
            let (limits, log) = (Arc::clone(&limits), log.clone());
            let name = format!("silent {device}");
            tokio::spawn(async move {
                loop {
                    let to = (&there(device), SILENT);
                    hub_ask(&limits, &log, to, name.as_str(), SECOND).await;
                }
            });
        }
        if own {
            let (limits, log) = (Arc::clone(&limits), log.clone());
            tokio::spawn(async move {
                loop {
                    ask(&limits, &log, &there(9), "own", ms(100)).await.unwrap();
                }
            });
        }
        tokio::time::sleep(400 * SECOND).await;
        let counts: Vec<usize> = (1..=5)
            .map(|device| log.when(&format!("silent {device}")).len())
            .collect();
        let sum: usize = counts.iter().sum();
        match own {
            false => assert_eq!(counts, [20; 5]),
            true => assert!((90..=100).contains(&sum), "{counts:?}"),
        }
        assert!(counts.iter().max().unwrap() - counts.iter().min().unwrap() <= 1);
        if own {
            assert!(log.when("own").len() >= 2_900, "{}", log.when("own").len());
        }
    }
}

/// While it waits, one to a silent device holds up no other request to
/// that device: neither an own one, nor a unit, which would wait for the
/// device's gate.
#[tokio::test(start_paused = true)]
async fn one_that_waits_for_the_path_leaves_the_device_alone() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = there(2);
    hub_ask(&limits, &log, (&there(1), SILENT), "lost", 10 * SECOND).await;
    hubs(&limits, &log, (2, SILENT), "probe", SECOND).await;
    tokio::time::sleep(SECOND).await;
    ask(&limits, &log, &device, "own", ms(20)).await.unwrap();
    let unit = ask(&limits, &log, &device, "unit", ms(20));
    limits.together(&device, SECOND, unit).await.unwrap();
    // One that comes as the wait ends goes first, and the probe after it.
    tokio::time::sleep_until(Instant::now() + ms(28_950)).await;
    let last = async {
        ask(&limits, &log, &device, "last", ms(20)).await.unwrap();
        ask(&limits, &log, &device, "last", ms(20)).await.unwrap();
    };
    limits.together(&device, SECOND, last).await;
    tokio::time::sleep(5 * SECOND).await;
    let expected = [
        ("lost", 0),
        ("own", 11_000),
        ("unit", 11_020),
        ("last", 39_990),
        ("last", 40_010),
        ("probe", 40_030),
    ];
    assert_eq!(log.all(), log_of(&expected));
    nothing_left(&limits);
}

/// A request that is dropped as it waits and asked for again later has its
/// old place in line, by the number it was given at first.
#[tokio::test(start_paused = true)]
async fn one_asked_for_again_keeps_its_place() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    hub_ask(&limits, &log, (&there(1), SILENT), "lost", SECOND).await;
    let first = HubAsk {
        number: Some(limits.number()),
        ..SILENT
    };
    {
        let device = there(2);
        let dropped = limits.hub_turn(&device, first);
        assert!(tokio::time::timeout(SECOND, dropped).await.is_err());
    }
    hubs(&limits, &log, (3, SILENT), "second", ms(100)).await;
    hubs(&limits, &log, (2, first), "first", ms(100)).await;
    tokio::time::sleep(9 * SECOND).await;
    let expected = [("lost", 0), ("first", 4_000), ("second", 4_400)];
    assert_eq!(log.all(), log_of(&expected));
    nothing_left(&limits);
}

/// Units without a pause, one after another: a hub's request goes between two
/// of them, and is told that one waits, so it is sent no more often than its
/// device needs. It isn't told so of an own request that waits, or of a unit
/// that comes only once it has gone.
#[tokio::test(start_paused = true)]
async fn a_hubs_request_knows_that_a_unit_waits() {
    for asks in [LIVE, DOUBT, SILENT] {
        for units in [0, 1, 2] {
            let what = format!("{asks:?}, {units} units");
            let limits = Arc::new(RequestLimits::new(0));
            let log = Log::new();
            let tasks: Vec<_> = (0..units)
                .map(|i| {
                    let (limits, log, at) = (Arc::clone(&limits), log.clone(), there(20 + i));
                    tokio::spawn(async move {
                        loop {
                            let one = ask(&limits, &log, &at, "unit", ms(50));
                            limits.together(&at, 9 * SECOND, one).await.unwrap();
                        }
                    })
                })
                .collect();
            tokio::task::yield_now().await;
            let from = Instant::now();
            let device = there(3);
            let mut turn = pin!(limits.hub_turn(&device, asks));
            if units == 0 {
                own_out(&limits, &log, ms(50)).await;
                assert!(futures_util::poll!(turn.as_mut()).is_pending());
                poll(&limits, &log, there(4), "own".into()).await;
            }
            let turn = turn.await.unwrap();
            assert_eq!(from.elapsed(), ms(50), "{what}");
            assert_eq!(turn.unit_waits(), units > 0, "{what}");
            for task in tasks {
                task.abort();
                let _ = task.await;
            }
            assert!(!turn.unit_waits(), "{what}: none is left");
            let late = there(5);
            let one = ask(&limits, &log, &late, "late", ms(0));
            let mut unit = pin!(limits.together(&late, 9 * SECOND, one));
            assert!(futures_util::poll!(unit.as_mut()).is_pending());
            assert!(turn.unit_waits(), "{what}: it came since");
            drop(turn);
            unit.await.unwrap();
        }
    }
}

/// On the local network nothing waits for a silent device, and nobody is
/// told that one answers again.
#[tokio::test(start_paused = true)]
async fn local_devices_have_no_such_wait() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let local = |device| at(0, device);
    hub_ask(&limits, &log, (&local(1), SILENT), "1", SECOND).await;
    hub_ask(&limits, &log, (&local(2), SILENT), "2", SECOND).await;
    hub_ask(&limits, &log, (&local(1), DOUBT), "3", SECOND).await;
    let expected = [("1", 0), ("2", 1_000), ("3", 2_000)];
    assert_eq!(log.all(), log_of(&expected));
    assert!(limits.back(0).is_none());
    limits.answers_again(0);
    nothing_left(&limits);
}

/// All that asked to be told of silent devices on a network that answer
/// again are, and nobody that asked for another network.
#[tokio::test(start_paused = true)]
async fn those_on_the_same_network_are_told_that_one_answers_again() {
    let limits = RequestLimits::new(0);
    let mut told: Vec<_> = [ROUTED, ROUTED, 6].map(|n| limits.back(n).unwrap()).into();
    limits.answers_again(ROUTED);
    let told: Vec<bool> = told.iter_mut().map(|b| b.has_changed().unwrap()).collect();
    assert_eq!(told, [true, true, false]);
}
