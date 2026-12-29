//! Requests kept together (#3231) whose future is kept but polled no more,
//! as in a `select!` or a stream, or of which one request is dropped: the
//! longest time holds in each state, and nothing stays queued or held.

use std::task::{Context, Waker};

use super::tests::at;
use super::unit_tests::{Log, SECOND, ask, ms, poll, three};
use super::*;

/// `future` polled for `time` from now on, and then no more; it doesn't end
/// before.
async fn polled_for<F: Future + Unpin>(time: Duration, future: &mut F) {
    assert!(tokio::time::timeout(time, future).await.is_err());
}

/// A renewal at the bare gate, and then a poll, both queued at `device`.
async fn others(limits: &Arc<RequestLimits>, log: &Log, device: &DeviceAddress) {
    let gate = limits.gate(device);
    let renewals = log.clone();
    tokio::spawn(async move {
        let permit = gate.acquire_owned().await.unwrap();
        renewals.put("renewal");
        tokio::time::sleep(ms(10)).await;
        drop(permit);
    });
    tokio::task::yield_now().await;
    poll(limits, log, device.clone(), "poll".into()).await;
}

/// Nothing holds `device`, and nothing waits for it or for a place.
fn nothing_left(limits: &RequestLimits, device: &DeviceAddress) {
    let gate = limits.device_gate(device);
    assert!(!gate.claimed());
    assert_eq!(gate.permit().available_permits(), 1);
    assert!(limits.queue.is_idle());
}

/// A unit nobody polls between two of its requests frees its device when
/// its time is over, for a renewal, which waits at the bare gate, and for a
/// poll. Polled on later, its next request fails with nothing sent.
#[tokio::test(start_paused = true)]
async fn an_unpolled_unit_frees_its_device_in_time() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(0, 1);
    let mut unit = Box::pin(limits.together(&device, SECOND, async {
        ask(&limits, &log, &device, "unit", ms(10)).await.unwrap();
        tokio::time::sleep(ms(200)).await;
        ask(&limits, &log, &device, "late", ms(10)).await
    }));
    polled_for(ms(100), &mut unit).await;
    others(&limits, &log, &device).await;
    tokio::time::sleep(2 * SECOND).await;
    let expected = [("unit", 0), ("renewal", 1_000), ("poll", 1_010)];
    assert_eq!(log.all(), expected.map(|(name, at)| (name.to_string(), at)));
    assert_eq!(unit.await, Err(TogetherError::TimeOver));
    assert_eq!(log.all().len(), 3, "nothing more was sent");
    nothing_left(&limits, &device);
}

/// One nobody polls while it waits for the gate gets it in its turn, and
/// its time runs from then: the device is free at the end of it. Neither
/// its first request nor another one of its goes later, and one that waits
/// behind the unpolled one ends with the time.
#[tokio::test(start_paused = true)]
async fn a_unit_unpolled_at_the_gate_frees_it_in_time() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(0, 1);
    poll(&limits, &log, device.clone(), "out".into()).await;
    let mut unit = Box::pin(limits.together(&device, SECOND, async {
        let first = ask(&limits, &log, &device, "first", ms(10)).await;
        (first, ask(&limits, &log, &device, "second", ms(10)).await)
    }));
    polled_for(ms(10), &mut unit).await;
    others(&limits, &log, &device).await;
    tokio::time::sleep(2 * SECOND).await;
    let expected = [("out", 0), ("renewal", 1_020), ("poll", 1_030)];
    assert_eq!(log.all(), expected.map(|(name, at)| (name.to_string(), at)));
    let over = Err(TogetherError::TimeOver);
    assert_eq!(unit.await, (over, over));
    assert_eq!(log.all().len(), 3, "nothing more was sent");
    nothing_left(&limits, &device);

    // The unit is polled, its first request isn't.
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    poll(&limits, &log, device.clone(), "out".into()).await;
    let unit = limits.together(&device, SECOND, async {
        let mut first = Box::pin(ask(&limits, &log, &device, "first", ms(10)));
        polled_for(ms(10), &mut first).await;
        let second = ask(&limits, &log, &device, "second", ms(10)).await;
        log.put("second refused");
        (first.await, second)
    });
    let next = async {
        tokio::time::sleep(ms(5)).await;
        ask(&limits, &log, &device, "poll", ms(10)).await.unwrap();
    };
    let (asked, ()) = tokio::join!(unit, next);
    assert_eq!(asked, (over, over));
    assert_eq!(log.when("second refused"), [1_020]);
    assert_eq!(log.when("poll"), [1_020]);
    assert_eq!(log.all().len(), 3);
    nothing_left(&limits, &device);
}

/// One nobody polls while it waits for its place, under its network's rate
/// or the global one: it has no gate before that comes, at 1 s, keeps it from
/// there on for its longest time, and doesn't go later.
#[tokio::test(start_paused = true)]
async fn a_unit_unpolled_at_its_place_frees_the_gate_in_time() {
    for limits in [
        RequestLimits::new(1),
        RequestLimits::new(0).with_network_rates(1, []),
    ] {
        let limits = Arc::new(limits);
        let log = Log::new();
        let device = at(5, 1);
        ask(&limits, &log, &at(5, 2), "before", ms(0))
            .await
            .unwrap();
        let ask = ask(&limits, &log, &device, "unit", ms(10));
        let mut unit = Box::pin(limits.together(&device, 2 * SECOND, ask));
        polled_for(ms(500), &mut unit).await;
        let gate = limits.device_gate(&device);
        assert!(!gate.claimed() && gate.permit().available_permits() == 1);
        tokio::time::sleep(SECOND).await;
        let renewal = limits.gate(&device).acquire_owned().await.unwrap();
        assert_eq!(log.elapsed(), 3 * SECOND);
        drop(renewal);
        assert_eq!(unit.await, Err(TogetherError::TimeOver));
        assert_eq!(log.names(), ["before"]);
        nothing_left(&limits, &device);
    }
}

/// The exception: a request that is out in a future nobody polls keeps
/// the gate past the longest time, as nobody knows whether its answer has
/// come. It is free as that future is polled on, or dropped.
#[tokio::test(start_paused = true)]
async fn a_request_out_and_unpolled_keeps_the_gate() {
    for dropped in [false, true] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let device = at(0, 1);
        let mut unit = Box::pin(limits.together(&device, SECOND, async {
            ask(&limits, &log, &device, "unit", ms(500)).await.unwrap();
            ask(&limits, &log, &device, "late", ms(10)).await
        }));
        polled_for(ms(100), &mut unit).await;
        poll(&limits, &log, device.clone(), "poll".into()).await;
        tokio::time::sleep(5 * SECOND).await;
        assert_eq!(log.names(), ["unit"]);
        match dropped {
            true => drop(unit),
            false => assert_eq!(unit.await, Err(TogetherError::TimeOver)),
        }
        tokio::time::sleep(SECOND).await;
        assert_eq!(log.when("poll"), [5_100]);
        nothing_left(&limits, &device);
    }
}

/// The same for a request to another device, waiting at that one's gate
/// when nobody polls it any more: handed the gate, it keeps it, as it would
/// outside a unit, while the unit's own device is free in time.
#[tokio::test(start_paused = true)]
async fn a_request_elsewhere_and_unpolled_keeps_only_that_gate() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let (own, other) = (at(0, 1), at(0, 2));
    let out = limits.turn(&other).await.unwrap();
    let mut unit = Box::pin(limits.together(&own, SECOND, async {
        ask(&limits, &log, &own, "own", ms(10)).await.unwrap();
        ask(&limits, &log, &other, "other", ms(10)).await
    }));
    polled_for(ms(100), &mut unit).await;
    drop(out);
    poll(&limits, &log, own.clone(), "own poll".into()).await;
    poll(&limits, &log, other.clone(), "other poll".into()).await;
    tokio::time::sleep(5 * SECOND).await;
    assert_eq!(log.names(), ["own", "own poll"]);
    assert_eq!(log.when("own poll"), [1_000]);
    drop(unit);
    tokio::time::sleep(SECOND).await;
    assert_eq!(log.when("other poll"), [5_100]);
    nothing_left(&limits, &own);
    nothing_left(&limits, &other);
}

/// A unit that has claimed its device's gate, a second after its turn came,
/// and is dropped in the instant it gets that, before or after the task that
/// waits there has seen it, leaves nothing counted, queued or held.
#[tokio::test(start_paused = true)]
async fn a_unit_dropped_as_it_gets_the_gate_leaves_nothing_behind() {
    for seen in [false, true] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let device = at(0, 1);
        let out = limits.turn(&device).await.unwrap();
        let mut unit = Box::pin(limits.together(&device, SECOND, three(&limits, &log, &device)));
        let gate = limits.device_gate(&device);
        polled_for(ms(990), &mut unit).await;
        assert!(!gate.claimed());
        polled_for(ms(20), &mut unit).await;
        assert!(gate.claimed());
        drop(out);
        assert_eq!(gate.permit().available_permits(), 0, "it is the unit's");
        if seen {
            tokio::time::sleep(ms(10)).await;
        }
        drop(unit);
        nothing_left(&limits, &device);
        // As long as its place waited for it.
        tokio::time::sleep(ms(50)).await;
        let tasks = tokio::runtime::Handle::current().metrics();
        assert_eq!(tasks.num_alive_tasks(), 0, "its tasks end with it");
        ask(&limits, &log, &device, "poll", ms(10)).await.unwrap();
        tokio::time::sleep(2 * SECOND).await;
        assert_eq!(log.names(), ["poll"]);
        nothing_left(&limits, &device);
    }
}

/// A unit for another device inside a unit whose time ends: its request,
/// waiting at that device's gate, ends then, and, polled no more, leaves
/// the gate as it gets it.
#[tokio::test(start_paused = true)]
async fn a_unit_inside_another_ends_with_it_at_the_gate() {
    for polled in [true, false] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let (own, other) = (at(0, 1), at(0, 2));
        let out = limits.turn(&other).await.unwrap();
        let mut unit = Box::pin(limits.together(&own, SECOND, async {
            ask(&limits, &log, &own, "own", ms(10)).await.unwrap();
            let ask = ask(&limits, &log, &other, "other", ms(10));
            let refused = limits.together(&other, 60 * SECOND, ask).await;
            log.put("refused");
            refused
        }));
        if polled {
            assert_eq!(unit.await, Err(TogetherError::TimeOver));
            assert_eq!(log.when("refused"), [1_000]);
            drop(out);
        } else {
            polled_for(ms(100), &mut unit).await;
            tokio::time::sleep(2 * SECOND).await;
            drop(out);
            // Its time was over before it got the gate.
            ask(&limits, &log, &other, "poll", ms(10)).await.unwrap();
            assert_eq!(log.when("poll"), [2_100]);
            assert_eq!(unit.await, Err(TogetherError::TimeOver));
        }
        assert!(log.when("other").is_empty());
        nothing_left(&limits, &own);
        nothing_left(&limits, &other);
    }
}

/// One request of a unit dropped, whatever it waits for, leaves the unit as
/// it was: the next one goes, no other request to the device goes between,
/// and one that never got the gate leaves its queue.
#[tokio::test(start_paused = true)]
async fn a_request_dropped_inside_a_unit_leaves_it_working() {
    let device = at(0, 1);
    // For the gate: a request is out until 500, and the unit asks again only
    // after the poll that came later has gone.
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let out = ask(&limits, &log, &device, "out", ms(500));
    let unit = limits.together(&device, 9 * SECOND, async {
        let dropped = ask(&limits, &log, &device, "dropped", ms(10));
        assert!(tokio::time::timeout(ms(100), dropped).await.is_err());
        assert!(!limits.device_gate(&device).claimed());
        tokio::time::sleep(SECOND).await;
        three(&limits, &log, &device).await;
    });
    let next = async {
        tokio::time::sleep(ms(50)).await;
        ask(&limits, &log, &device, "poll", ms(10)).await
    };
    let (out, (), next) = tokio::join!(out, unit, next);
    out.unwrap();
    next.unwrap();
    assert_eq!(log.names(), ["out", "poll", "read", "write", "back"]);
    assert_eq!(log.when("poll"), [500]);

    // For the unit's request before it, for its place, and for its answer.
    for stage in ["turn", "place", "answer"] {
        let limits = Arc::new(RequestLimits::new(2));
        let log = Log::new();
        let unit = limits.together(&device, 9 * SECOND, async {
            ask(&limits, &log, &device, "first", ms(10)).await.unwrap();
            poll(&limits, &log, device.clone(), "poll".into()).await;
            let dropped = ask(&limits, &log, &device, "dropped", SECOND);
            if stage == "turn" {
                let before = ask(&limits, &log, &device, "before", SECOND);
                let dropped = tokio::time::timeout(ms(900), dropped);
                let (before, dropped) = tokio::join!(before, dropped);
                before.unwrap();
                assert!(dropped.is_err());
            } else {
                let time = if stage == "place" { ms(100) } else { ms(800) };
                assert!(tokio::time::timeout(time, dropped).await.is_err());
            }
            three(&limits, &log, &device).await;
        });
        unit.await;
        tokio::time::sleep(SECOND).await;
        let mut names = log.names();
        let sent = match stage {
            "turn" => Some("before"),
            "place" => None,
            _ => Some("dropped"),
        };
        if let Some(sent) = sent {
            assert_eq!(names.remove(1), sent, "{stage}");
        }
        assert_eq!(names, ["first", "read", "write", "back", "poll"], "{stage}");
        nothing_left(&limits, &device);
    }
}

/// A unit inside another whose own time is over: its requests to its own
/// device, to a third and to none fail, those to the outer one's go on, a
/// later one in the same turn too.
#[tokio::test(start_paused = true)]
async fn an_inner_units_end_leaves_the_outer_ones_requests() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let (own, other, third) = (at(5, 1), at(6, 2), at(7, 3));
    let account = Arc::new(Account::new(Some(Arc::new(TokenBucket::new(100, 10)))));
    let inner = async {
        ask(&limits, &log, &other, "other", ms(10)).await.unwrap();
        tokio::time::sleep(SECOND).await;
        for device in [&other, &third] {
            let late = ask(&limits, &log, device, "late", ms(10)).await;
            assert_eq!(late, Err(TogetherError::TimeOver));
        }
        let turn = limits.turn(&own).await.unwrap();
        log.put("page");
        let turn = limits.again(turn).await.unwrap();
        log.put("more");
        drop(turn);
        assert_eq!(
            limits.without_turn(Some(5)).await,
            Err(TogetherError::TimeOver)
        );
    };
    let unit = limits.together(&own, 9 * SECOND, async {
        ask(&limits, &log, &own, "own", ms(10)).await.unwrap();
        limits.together(&other, SECOND, inner).await;
    });
    charged(account, unit).await;
    assert_eq!(log.names(), ["own", "other", "page", "more"]);
    nothing_left(&limits, &own);
    nothing_left(&limits, &other);
}

/// The task that waits for a gate and the longest time belong to the
/// runtime: outside of one the first request says so, by a panic, and
/// leaves nothing behind.
#[test]
fn a_unit_outside_a_runtime_panics() {
    let limits = RequestLimits::new(0);
    let device = at(0, 1);
    let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut unit = Box::pin(limits.together(&device, SECOND, limits.turn(&device)));
        let mut cx = Context::from_waker(Waker::noop());
        let _ = unit.as_mut().poll(&mut cx);
    }));
    assert!(asked.is_err());
    nothing_left(&limits, &device);
}

/// A unit that has claimed its device, which then answers elsewhere: the
/// claim at the old gate ends with the request that made it, and the unit
/// claims the new one and is woken as it gets that.
#[tokio::test(start_paused = true)]
async fn a_unit_whose_device_moved_is_woken_at_its_new_gate() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let (old, new) = (at(0, 1), at(0, 2));
    let place = Arc::new(Mutex::new(old.clone()));
    let follows = Arc::clone(&place);
    let out = [
        limits.turn(&old).await.unwrap(),
        limits.turn(&new).await.unwrap(),
    ];
    let claimed = |device| limits.device_gate(device).claimed();
    let unit = limits.together_at(move || follows.locked().clone(), 9 * SECOND, async {
        let mut first = Box::pin(ask(&limits, &log, &old, "old", ms(10)));
        polled_for(ms(1_100), &mut first).await;
        assert!(claimed(&old));
        drop(first);
        assert!(!claimed(&old));
        *place.locked() = new.clone();
        ask(&limits, &log, &new, "new", ms(10)).await.unwrap();
    });
    // On a task of its own: its end polls nobody.
    let gate = limits.device_gate(&new);
    tokio::spawn(async move {
        tokio::time::sleep(ms(2_500)).await;
        assert!(gate.claimed());
        drop(out);
    });
    unit.await;
    assert_eq!(log.all(), [("new".to_string(), 2_500)]);
    nothing_left(&limits, &old);
    nothing_left(&limits, &new);
}
