//! The turn on the path to a network behind a router (#3188): who goes when,
//! what a wait dropped or no longer polled leaves behind, and that no place
//! at a rate is taken for a request that can't leave. The clock is paused,
//! so every instant is exact.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::task::{Context, Poll, Waker};

use super::super::tests::at;
use super::super::unit_tests::{Log, SECOND, ask, ms, poll};
use super::super::*;
use super::{Ask, Rank};

/// The network behind a router that the devices are on.
pub(super) const ROUTED: u16 = 5;

/// Device `device` behind the router.
pub(super) fn there(device: u32) -> DeviceAddress {
    at(ROUTED, device)
}

/// A wait polled when the test says so.
pub(super) type Wait<'a, T = ()> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// `wait` polled once, which doesn't end it.
pub(super) fn polled<T>(mut wait: Wait<'_, T>) -> Wait<'_, T> {
    let once = wait.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    assert!(once.is_pending(), "it waits");
    wait
}

/// [`ask`] of `device`, answered at once, as a wait.
pub(super) fn waits<'a>(
    limits: &'a RequestLimits,
    log: &'a Log,
    device: u32,
    name: &'a str,
) -> Wait<'a> {
    let wait = async move {
        ask(limits, log, &there(device), name, ms(0)).await.unwrap();
    };
    Box::pin(wait)
}

/// A request to device 1 that is out for `time` from now.
pub(super) async fn out(limits: &Arc<RequestLimits>, log: &Log, time: Duration) {
    let (limits, log) = (Arc::clone(limits), log.clone());
    tokio::spawn(async move { ask(&limits, &log, &there(1), "out", time).await });
    tokio::task::yield_now().await;
}

/// Nobody has the turn on the path or waits for it, no gate is held, and no
/// place is booked.
pub(super) fn nothing_left(limits: &RequestLimits) {
    for path in limits.paths.locked().values() {
        assert!(path.is_idle());
    }
    for gate in limits.gates.locked().values() {
        assert!(!gate.claimed());
        assert_eq!(gate.permit().available_permits(), 1);
    }
    let later = Instant::now() + 60 * SECOND;
    assert_eq!(limits.state.locked().schedule.begun(later).count(), 0);
}

pub(super) fn log_of(expected: &[(&str, u128)]) -> Vec<(String, u128)> {
    let expected = expected.iter();
    expected.map(|(n, at)| ((*n).to_string(), *at)).collect()
}

/// 20 requests to other devices behind an unanswered one leave by the rate
/// once the path is free, each after the answer to the one before, and in
/// the order they came: whichever rate it is.
#[tokio::test(start_paused = true)]
async fn requests_behind_an_unanswered_one_leave_by_the_rate() {
    for limits in [
        RequestLimits::new(10),
        RequestLimits::new(0).with_network_rates(0, [(ROUTED, 10)]),
        RequestLimits::new(10).with_network_rates(10, []),
    ] {
        let limits = Arc::new(limits);
        let log = Log::new();
        out(&limits, &log, 24 * SECOND).await;
        for device in 2..22 {
            poll(&limits, &log, there(device), format!("{device}")).await;
            tokio::time::sleep(ms(5)).await;
        }
        tokio::time::sleep(60 * SECOND).await;
        let went = log.all();
        let expected = (0..20u128).map(|i| (format!("{}", i + 2), 24_000 + 100 * i));
        assert_eq!(went[1..], expected.collect::<Vec<_>>());
        nothing_left(&limits);
    }
}

/// While a request waits for the path no place is taken for it, so one to a
/// local device, or to another network, goes as if it weren't there.
#[tokio::test(start_paused = true)]
async fn a_request_that_waits_for_the_path_takes_no_place() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    out(&limits, &log, 24 * SECOND).await;
    for device in 2..12 {
        poll(&limits, &log, there(device), "behind".into()).await;
    }
    for (device, name) in [
        (at(0, 1), "local"),
        (at(0, 2), "another"),
        (at(6, 1), "beyond"),
    ] {
        ask(&limits, &log, &device, name, ms(0)).await.unwrap();
    }
    let expected = log_of(&[
        ("out", 0),
        ("local", 1_000),
        ("another", 2_000),
        ("beyond", 3_000),
    ]);
    assert_eq!(log.all(), expected);
}

/// Requests to different devices on this network, and to different networks,
/// are out at the same time.
#[tokio::test(start_paused = true)]
async fn only_a_networks_own_requests_wait_for_each_other() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let asks = [at(0, 1), at(0, 2), at(5, 1), at(6, 1), at(6, 2)].map(|device| {
        let (limits, log) = (&limits, &log);
        async move {
            let name = format!("{}:{}", device.network(), device.mac()[5]);
            ask(limits, log, &device, name, SECOND).await.unwrap();
        }
    });
    let [a, b, c, d, e] = asks;
    tokio::join!(a, b, c, d, e);
    let expected = log_of(&[
        ("0:1", 0),
        ("0:2", 0),
        ("5:1", 0),
        ("6:1", 0),
        ("6:2", 1_000),
    ]);
    assert_eq!(log.all(), expected);
    nothing_left(&limits);
}

/// A Who-Is, a Who-Has or a BBMD's table is no request on a path: its slot
/// is there at once, on the network where a device doesn't answer and
/// others wait for it.
#[tokio::test(start_paused = true)]
async fn a_broadcast_doesnt_wait_behind_a_silent_device() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    out(&limits, &log, 24 * SECOND).await;
    for device in 2..5 {
        poll(&limits, &log, there(device), "behind".into()).await;
    }
    for network in [Some(ROUTED), None, Some(0)] {
        limits.without_turn(network).await.unwrap();
    }
    assert_eq!(log.elapsed(), ms(300));
}

/// A wait dropped while it waits for the turn, while it has it and waits for
/// its place, and as its request is out: the next one goes at once each
/// time, in the place given back, or by the rate behind one that went.
#[tokio::test(start_paused = true)]
async fn a_request_dropped_at_any_step_leaves_nothing_behind() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    ask(&limits, &log, &there(1), "first", ms(0)).await.unwrap();
    // It has the turn, and a place in a second.
    let placed = polled(waits(&limits, &log, 2, "placed"));
    let behind = polled(waits(&limits, &log, 3, "behind"));
    let next = polled(waits(&limits, &log, 4, "next"));
    drop(behind);
    tokio::time::sleep(ms(500)).await;
    drop(placed);
    next.await;
    assert_eq!(log.all(), log_of(&[("first", 0), ("next", 1_000)]));
    let turn = limits.turn(&there(2)).await.unwrap();
    let next = polled(waits(&limits, &log, 3, "after"));
    tokio::time::sleep(5 * SECOND).await;
    drop(turn);
    next.await;
    assert_eq!(log.when("after"), [7_000]);
    nothing_left(&limits);
}

/// One that nobody polls while it waits holds up nobody, wherever it stands
/// among those that wait and however often the turn comes free. Polled
/// again, it goes in its turn.
#[tokio::test(start_paused = true)]
async fn a_request_nobody_polls_holds_up_no_other() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    out(&limits, &log, SECOND).await;
    let left = polled(waits(&limits, &log, 2, "left"));
    poll(&limits, &log, there(3), "3".into()).await;
    let also_left = polled(waits(&limits, &log, 4, "also left"));
    poll(&limits, &log, there(5), "5".into()).await;
    poll(&limits, &log, there(7), "7".into()).await;
    tokio::time::sleep(10 * SECOND).await;
    poll(&limits, &log, there(6), "6".into()).await;
    tokio::time::sleep(SECOND).await;
    // The first that comes waits a moment for each of the two, once.
    let went = [("out", 0), ("3", 1_001), ("5", 1_022), ("7", 1_042)];
    let went = [&went[..], &[("6", 10_000)]].concat();
    assert_eq!(log.all(), log_of(&went));
    drop(also_left);
    left.await;
    assert_eq!(log.when("left"), [11_000]);
    nothing_left(&limits);
}

/// A caller whose stream of requests waits, unpolled, while it sends one
/// itself to the same network and awaits that: it goes. In the client's own
/// wait that was #2759.
#[tokio::test(start_paused = true)]
async fn a_caller_doesnt_wait_for_the_requests_it_left() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    out(&limits, &log, SECOND).await;
    let mut stream = [2, 3, 4].map(|device| waits(&limits, &log, device, "stream"));
    let first = std::future::poll_fn(|cx| {
        let any = stream.iter_mut().any(|w| w.as_mut().poll(cx).is_ready());
        if any { Poll::Ready(()) } else { Poll::Pending }
    });
    let body = async {
        tokio::time::sleep(ms(100)).await;
        "body"
    };
    let name = tokio::select! {
        () = first => "stream",
        name = body => name,
    };
    let device = there(5);
    let own = ask(&limits, &log, &device, name, ms(0));
    tokio::time::timeout(2 * SECOND, own)
        .await
        .expect("nothing it left holds it up")
        .unwrap();
    // A moment after the path is free, as those it left were first.
    assert_eq!(log.when("body"), [1_001]);
    for wait in stream {
        wait.await;
    }
    nothing_left(&limits);
}

/// The requests of a unit go before the others that wait for the path, each
/// of them, and those keep their order. The unit has its device for itself
/// and not the network: a request to another device goes while the unit has
/// nothing to send.
#[tokio::test(start_paused = true)]
async fn a_unit_goes_first_on_the_path_and_doesnt_keep_it() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    out(&limits, &log, SECOND).await;
    for device in 2..5 {
        poll(&limits, &log, there(device), format!("{device}")).await;
    }
    let device = there(9);
    let unit = async {
        ask(&limits, &log, &device, "read", ms(30)).await?;
        ask(&limits, &log, &device, "write", ms(30)).await?;
        // The others' time.
        tokio::time::sleep(ms(30)).await;
        ask(&limits, &log, &device, "back", ms(30)).await
    };
    let unit = limits.together(&device, 9 * SECOND, unit);
    let own = async {
        tokio::time::sleep(ms(1_010)).await;
        poll(&limits, &log, device.clone(), "own device".into()).await;
    };
    let (asked, ()) = tokio::join!(unit, own);
    asked.unwrap();
    tokio::time::sleep(SECOND).await;
    let expected = [
        ("out", 0),
        ("read", 1_000),
        ("write", 1_030),
        ("2", 1_060),
        ("3", 1_080),
        // Ready at 1,090.
        ("back", 1_100),
        ("4", 1_130),
        ("own device", 1_150),
    ];
    assert_eq!(log.all(), log_of(&expected));
    nothing_left(&limits);
}

/// A watch's request to `device`, polled by a task until it goes: it is out
/// for 20 ms.
pub(super) async fn watched(limits: &Arc<RequestLimits>, log: &Log, device: u32, name: &str) {
    let (limits, log, name) = (Arc::clone(limits), log.clone(), name.to_string());
    let asked = async move { ask(&limits, &log, &there(device), &name, ms(20)).await };
    tokio::spawn(for_a_watch(asked));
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

/// A scan, whose next request comes as the last is answered, has the path to
/// itself while no watch wants it. One of a watch's waits for one of the
/// scan's at most, wherever that is: out, or waiting for its place.
#[tokio::test(start_paused = true)]
async fn a_watchs_request_waits_for_one_of_a_scan() {
    // When the watch's comes, and when it goes.
    for (comes, goes) in [
        (50, 200),
        (510, 600),
        (519, 600),
        (521, 700),
        (590, 700),
        (1_000, 1_100),
    ] {
        let limits = Arc::new(RequestLimits::new(10));
        let log = Log::new();
        let scan = async {
            for device in 10..30 {
                let device = there(device);
                ask(&limits, &log, &device, "scan", ms(20)).await.unwrap();
            }
        };
        let watch = async {
            tokio::time::sleep(ms(comes)).await;
            watched(&limits, &log, 1, "watch").await;
        };
        tokio::join!(scan, watch);
        assert_eq!(log.when("watch"), [goes], "{comes}");
        // The scan loses that one place.
        assert_eq!(log.when("scan").last(), Some(&2_000), "{comes}");
        nothing_left(&limits);
    }
}

/// An own request takes the turn from a watch's that waits for its place, and
/// that place too, and the watch's goes right after it.
#[tokio::test(start_paused = true)]
async fn an_own_request_takes_the_turn_from_a_watchs_that_hasnt_gone() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    watched(&limits, &log, 1, "out").await;
    tokio::time::sleep(ms(500)).await;
    watched(&limits, &log, 2, "watch").await;
    watched(&limits, &log, 3, "behind").await;
    poll(&limits, &log, there(4), "own".into()).await;
    poll(&limits, &log, there(5), "own 2".into()).await;
    tokio::time::sleep(10 * SECOND).await;
    let expected = [
        ("out", 0),
        ("own", 1_000),
        ("watch", 2_000),
        ("own 2", 3_000),
        ("behind", 4_000),
    ];
    assert_eq!(log.all(), log_of(&expected));
    nothing_left(&limits);
}

/// On the local network, and at the rates, a watch's requests and the
/// application's go in the order they come.
#[tokio::test(start_paused = true)]
async fn only_the_path_puts_own_requests_first() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    for (device, watch) in [(1, false), (2, true), (3, false), (4, true)] {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        let name = format!("{device}");
        let asked = async move { ask(&limits, &log, &at(0, device), &name, ms(0)).await };
        tokio::spawn(async move {
            match watch {
                true => for_a_watch(asked).await.0,
                false => asked.await,
            }
        });
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(5 * SECOND).await;
    assert_eq!(log.names(), ["1", "2", "3", "4"]);
}

/// A request that has the turn and only waits for its place loses both to a
/// unit's, to another device or to its own: the unit goes in the first place
/// there is, and the request in the next one, ahead of those that came after
/// it. So it does each time.
#[tokio::test(start_paused = true)]
async fn a_unit_takes_the_turn_from_a_request_that_hasnt_gone() {
    for (own, limits) in [
        (false, RequestLimits::new(1)),
        (true, RequestLimits::new(1)),
        (
            false,
            RequestLimits::new(0).with_network_rates(0, [(ROUTED, 1)]),
        ),
    ] {
        let limits = Arc::new(limits);
        let log = Log::new();
        out(&limits, &log, ms(10)).await;
        for device in [2, 3] {
            poll(&limits, &log, there(device), format!("{device}")).await;
        }
        tokio::time::sleep(ms(500)).await;
        let device = there(if own { 2 } else { 9 });
        let unit = async {
            ask(&limits, &log, &device, "read", ms(30)).await?;
            ask(&limits, &log, &device, "write", ms(30)).await
        };
        let unit = limits.together(&device, 9 * SECOND, unit);
        unit.await.unwrap();
        tokio::time::sleep(5 * SECOND).await;
        let expected = [
            ("out", 0),
            ("read", 1_000),
            ("write", 2_000),
            ("2", 3_000),
            ("3", 4_000),
        ];
        assert_eq!(log.all(), log_of(&expected), "{own}");
        nothing_left(&limits);
    }
}

/// No request has the turn while it waits for its device's gate: one that a
/// unit sends back to the gate's queue gives it up, and others on the path
/// go meanwhile, though the unit keeps the gate for long.
#[tokio::test(start_paused = true)]
async fn a_request_sent_back_to_the_gate_gives_the_turn_up() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let device = there(2);
    out(&limits, &log, ms(10)).await;
    poll(&limits, &log, device.clone(), "sent back".into()).await;
    tokio::time::sleep(ms(20)).await;
    let unit = limits.together(&device, 60 * SECOND, async {
        ask(&limits, &log, &device, "unit", ms(0)).await?;
        tokio::time::sleep(5 * SECOND).await;
        ask(&limits, &log, &device, "unit", ms(0)).await
    });
    let other = async {
        tokio::time::sleep(SECOND).await;
        ask(&limits, &log, &there(3), "other", ms(0)).await
    };
    let (unit, other) = tokio::join!(unit, other);
    unit.and(other).unwrap();
    tokio::time::sleep(SECOND).await;
    let expected = [
        ("out", 0),
        ("unit", 100),
        ("other", 1_020),
        ("unit", 5_100),
        ("sent back", 5_200),
    ];
    assert_eq!(log.all(), log_of(&expected));
    nothing_left(&limits);
}

/// The longest time of a unit begins once its first request could have the
/// path, so a request to another device that is out for longer than that
/// time doesn't end it before it began. From there on it counts the waits
/// for the path too.
#[tokio::test(start_paused = true)]
async fn the_longest_time_begins_with_the_first_turn_on_the_path() {
    for later in [SECOND, ms(100)] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        out(&limits, &log, 24 * SECOND).await;
        let device = there(9);
        let unit = limits.together(&device, SECOND, async {
            ask(&limits, &log, &device, "first", ms(10)).await?;
            tokio::time::sleep(ms(100)).await;
            ask(&limits, &log, &device, "second", ms(10)).await
        });
        let other = async {
            tokio::time::sleep(24 * SECOND + ms(50)).await;
            ask(&limits, &log, &there(2), "other", later).await
        };
        let (unit, other) = tokio::join!(unit, other);
        other.unwrap();
        assert_eq!(log.when("first"), [24_000]);
        if later == SECOND {
            assert_eq!(unit, Err(TogetherError::TimeOver));
            assert_eq!(log.names(), ["out", "first", "other"]);
        } else {
            unit.unwrap();
            assert_eq!(log.when("second"), [24_150]);
        }
        nothing_left(&limits);
    }
}

/// A unit that nobody polls, at each step of its requests: as it waits for
/// its first turn, as it has the turn and waits for its place, between two
/// requests and as it waits for a later turn. Its device is free when its
/// longest time is over, and the path was all along, or is then. Polled on,
/// it says that the time is over, and nothing of it goes.
#[tokio::test(start_paused = true)]
async fn an_unpolled_unit_frees_its_device_and_the_path_in_time() {
    // Until when it is polled, the rate, whether a request is out as it
    // begins, and when its time begins and what it sent.
    for (until, rate, busy, begins, sent) in [
        // The path is free at 1 s.
        (500, 0, true, 1_000, 0),
        // It has the turn at once, and a place at 10 s.
        (500, 1, false, 0, 0),
        (150, 0, false, 0, 1),
        // The request to another device goes at 250 ms and takes 1 s.
        (400, 0, false, 0, 1),
    ] {
        let limits = Arc::new(RequestLimits::new(rate));
        let log = Log::new();
        let device = there(9);
        if rate > 0 {
            for _ in 0..10 {
                limits.without_turn(None).await.unwrap();
            }
        }
        let log = if rate > 0 { Log::new() } else { log };
        if busy {
            out(&limits, &log, SECOND).await;
        }
        let mut unit = Box::pin(limits.together(&device, 2 * SECOND, async {
            ask(&limits, &log, &device, "unit", ms(100)).await?;
            tokio::time::sleep(ms(200)).await;
            ask(&limits, &log, &device, "unit", ms(100)).await
        }));
        let other = async {
            tokio::time::sleep(ms(250)).await;
            if until == 400 {
                out(&limits, &log, SECOND).await;
            }
            std::future::pending::<()>().await;
        };
        let polls = async { tokio::join!(&mut unit, other) };
        assert!(tokio::time::timeout(ms(until), polls).await.is_err());
        let own = poll(&limits, &log, device.clone(), "own device".into());
        own.await;
        poll(&limits, &log, there(2), "another".into()).await;
        tokio::time::sleep(20 * SECOND).await;
        let case = format!("{until} {rate} {busy}: {:?}", log.all());
        assert_eq!(log.when("unit").len(), sent, "{case}");
        let free = begins + 2_000;
        if rate == 0 {
            assert_eq!(log.when("own device"), [free], "{case}");
            assert!(log.when("another")[0] < free, "{case}");
        } else {
            assert!(log.when("another")[0] >= free, "{case}");
            assert_eq!(log.names().len(), 2, "{case}");
        }
        assert_eq!(unit.await, Err(TogetherError::TimeOver), "{case}");
        assert_eq!(log.when("unit").len(), sent, "{case}");
        nothing_left(&limits);
    }
}

/// A unit inside another whose time is over while the inner one waits for
/// its first turn, polled or not: the inner one's device is free then.
#[tokio::test(start_paused = true)]
async fn a_unit_inside_another_ends_with_it_at_the_path() {
    for polled in [true, false] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let (own, inner) = (at(0, 1), there(9));
        let mut unit = Box::pin(limits.together(&own, 2 * SECOND, async {
            ask(&limits, &log, &own, "own", ms(10)).await?;
            out(&limits, &log, 24 * SECOND).await;
            let ask = ask(&limits, &log, &inner, "inner", ms(10));
            limits.together(&inner, 9 * SECOND, ask).await
        }));
        let time = if polled { 3 * SECOND } else { SECOND };
        let asked = tokio::time::timeout(time, &mut unit).await;
        assert_eq!(asked.is_ok(), polled);
        if let Ok(asked) = asked {
            assert_eq!(asked, Err(TogetherError::TimeOver));
        }
        tokio::time::sleep_until(Instant::now() + (2 * SECOND - log.elapsed().min(2 * SECOND)))
            .await;
        tokio::task::yield_now().await;
        let gate = limits.device_gate(&inner);
        assert!(!gate.claimed(), "{polled}");
        assert_eq!(gate.permit().available_permits(), 1);
        assert_eq!(log.names(), ["own", "out"]);
    }
}

/// Several requests in one turn give the path back between them, and keep
/// the device: another device's request goes in between, one to the same
/// device after them all. Each takes a place of its own.
#[tokio::test(start_paused = true)]
async fn a_turn_taken_again_lets_other_devices_go_between() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let account = Arc::new(Account::new(None));
    let page = charged(Arc::clone(&account), async {
        let mut turn = limits.turn(&there(1)).await.unwrap();
        for i in 0..4 {
            log.put("page");
            tokio::time::sleep(ms(20)).await;
            if i == 0 {
                poll(&limits, &log, there(1), "own device".into()).await;
                poll(&limits, &log, there(2), "2".into()).await;
                poll(&limits, &log, there(3), "3".into()).await;
            }
            if i < 3 {
                turn = limits.again(turn).await.unwrap();
            }
        }
        drop(turn);
    });
    page.await;
    tokio::time::sleep(SECOND).await;
    let expected = [
        ("page", 0),
        ("2", 100),
        ("3", 200),
        ("page", 300),
        ("page", 400),
        ("page", 500),
        ("own device", 600),
    ];
    assert_eq!(log.all(), log_of(&expected));
    assert_eq!(account.requests(), 4);
    nothing_left(&limits);
}

/// In a unit too: the device stays the unit's, each request goes ahead of
/// the others that wait, and one whose caller drops it as it waits again
/// gives the path and its place back once, and leaves the unit its device.
#[tokio::test(start_paused = true)]
async fn a_turn_taken_again_in_a_unit_keeps_its_device() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    let device = there(9);
    let account = Arc::new(Account::new(None));
    let unit = limits.together(&device, 60 * SECOND, async {
        let turn = limits.turn(&device).await?;
        log.put("page");
        poll(&limits, &log, device.clone(), "own device".into()).await;
        poll(&limits, &log, there(2), "2".into()).await;
        let turn = limits.again(turn).await?;
        log.put("page");
        let again = tokio::time::timeout(ms(500), limits.again(turn)).await;
        assert!(again.is_err(), "it waits for its place");
        assert!(limits.device_gate(&device).claimed());
        let turn = limits.turn(&device).await?;
        log.put("after");
        drop(turn);
        // The others' time.
        tokio::time::sleep(1_500 * ms(1)).await;
        ask(&limits, &log, &device, "last", ms(0)).await
    });
    let unit = charged(Arc::clone(&account), unit);
    unit.await.unwrap();
    tokio::time::sleep(5 * SECOND).await;
    let expected = [
        ("page", 0),
        ("page", 1_000),
        ("after", 2_000),
        ("2", 3_000),
        ("last", 4_000),
        ("own device", 5_000),
    ];
    assert_eq!(log.all(), log_of(&expected));
    assert_eq!(account.requests(), 4);
    nothing_left(&limits);
}

/// A turn taken again is dropped with its wait, and in a unit it ends with
/// the unit's time, polled or not: the device is free then.
#[tokio::test(start_paused = true)]
async fn a_turn_taken_again_and_dropped_or_over_time_frees_the_device() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = there(9);
    let turn = limits.turn(&device).await.unwrap();
    out(&limits, &log, ms(0)).await;
    let page = async {
        let turn = limits.again(turn).await.unwrap();
        out(&limits, &log, 24 * SECOND).await;
        limits.again(turn).await.map(drop)
    };
    let dropped = tokio::time::timeout(SECOND, page).await;
    assert!(dropped.is_err());
    assert_eq!(limits.gate(&device).available_permits(), 1);
    for polled in [true, false] {
        let limits = Arc::new(RequestLimits::new(0));
        // One that ranks before the later requests of any other unit.
        let ahead = Ask {
            rank: Rank::Later,
            number: 0,
        };
        let path = limits.path(ROUTED).unwrap();
        let mut unit = Box::pin(limits.together(&device, 2 * SECOND, async {
            let turn = limits.turn(&device).await.unwrap();
            tokio::spawn(async move {
                let ahead = path.turn(ahead).await;
                assert!(ahead.goes());
                tokio::time::sleep(24 * SECOND).await;
            });
            tokio::task::yield_now().await;
            limits.again(turn).await.map(drop)
        }));
        let time = if polled { 3 * SECOND } else { SECOND };
        let start = Instant::now();
        let asked = tokio::time::timeout(time, &mut unit).await;
        assert_eq!(asked.is_ok(), polled);
        tokio::time::sleep_until(start + 2 * SECOND + ms(1)).await;
        assert_eq!(limits.gate(&device).available_permits(), 1, "{polled}");
        let asked = match asked {
            Ok(asked) => asked,
            Err(_) => unit.await,
        };
        assert_eq!(asked, Err(TogetherError::TimeOver));
    }
}

/// Requests of units, of tasks that drop their waits or leave them for a
/// while, and in turns taken again, to devices of two networks behind
/// routers, on real threads: neither a device nor a network ever has two
/// requests out, and nothing is held or waited for at the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn on_real_threads_a_network_has_one_request_out_at_a_time() {
    let limits = Arc::new(RequestLimits::new(20_000).with_network_rates(0, [(1, 15_000)]));
    let outs: Arc<[AtomicBool; 2]> = Arc::default();
    let went = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&went);
    let request = move |network: usize| {
        let (out, went) = (Arc::clone(&outs), Arc::clone(&count));
        async move {
            assert!(!out[network].swap(true, Ordering::SeqCst), "two at once");
            tokio::task::yield_now().await;
            assert!(out[network].swap(false, Ordering::SeqCst));
            went.fetch_add(1, Ordering::SeqCst);
        }
    };
    let mut tasks = Vec::new();
    for task in 0..24u32 {
        let (limits, request) = (Arc::clone(&limits), request.clone());
        tasks.push(tokio::spawn(async move {
            for round in 0..12u32 {
                let network = usize::from((task + round) % 3 == 0);
                let device = at(u16::try_from(network + 1).unwrap(), (task + round) % 5);
                let asks = async {
                    let mut turn = limits.turn(&device).await?;
                    for _ in 0..3 {
                        request(network).await;
                        turn = limits.again(turn).await?;
                    }
                    request(network).await;
                    drop(turn);
                    Ok::<_, TogetherError>(())
                };
                match task % 4 {
                    0 => {
                        let longest = match round % 2 {
                            0 => Duration::from_micros(u64::from(round) * 200),
                            _ => 60 * SECOND,
                        };
                        let mut unit = Box::pin(limits.together(&device, longest, asks));
                        let time = Duration::from_micros(u64::from(round) * 40);
                        if tokio::time::timeout(time, &mut unit).await.is_err() {
                            tokio::time::sleep(ms(1)).await;
                            let _ = unit.await;
                        }
                    }
                    1 => asks.await.unwrap(),
                    2 => {
                        // Never in the middle of a request.
                        let wait = async { limits.turn(&device).await.map(drop) };
                        let _ = tokio::time::timeout(Duration::from_micros(200), wait).await;
                    }
                    _ => {
                        let mut wait = Box::pin(limits.turn(&device));
                        let time = Duration::from_micros(50);
                        let turn = match tokio::time::timeout(time, &mut wait).await {
                            Ok(turn) => turn,
                            Err(_) => {
                                tokio::time::sleep(ms(1)).await;
                                wait.await
                            }
                        };
                        request(network).await;
                        drop(turn.unwrap());
                    }
                }
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    assert!(went.load(Ordering::SeqCst) > 300);
    tokio::time::sleep(ms(5)).await;
    nothing_left(&limits);
}
