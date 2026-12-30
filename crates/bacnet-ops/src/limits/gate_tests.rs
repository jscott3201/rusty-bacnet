//! A device's gate while units and other requests wait for it and for a
//! place (#3270): what a unit that is dropped leaves behind, that a request
//! which gave way goes in the end, that a renewal does, and that no wait at
//! a gate depends on a unit's. The clock is paused, so every instant is
//! exact.

use tokio::task::JoinSet;

use super::hub::{HubAsk, Whom};
use super::renewal_tests::due_now;
use super::share_tests::row;
use super::tests::at;
use super::unit_tests::{Log, SECOND, ask, ms, poll};
use super::*;

/// Nothing holds a gate or waits for one or for a place.
fn nothing_left(limits: &RequestLimits) {
    assert!(limits.queue.is_idle());
    for gate in limits.gates.locked().values() {
        assert!(!gate.claimed());
        assert_eq!(gate.permit().available_permits(), 1);
    }
}

/// What goes while a unit for a device that is out for 2 s waits behind
/// `before` others, if it is dropped at `dropped`; or without it.
async fn beside_a_dropped_unit(
    limits: RequestLimits,
    network: u16,
    before: u32,
    dropped: Option<u64>,
) -> Vec<(String, u128)> {
    let limits = Arc::new(limits);
    let log = Log::new();
    let busy = at(network, 1);
    let out = {
        let (limits, log, busy) = (Arc::clone(&limits), log.clone(), busy.clone());
        async move { ask(&limits, &log, &busy, "out", 2 * SECOND).await }
    };
    tokio::spawn(out);
    tokio::task::yield_now().await;
    for device in 10..10 + before {
        poll(&limits, &log, at(network, device), format!("poll {device}")).await;
    }
    if let Some(dropped) = dropped {
        let (limits, log, busy) = (Arc::clone(&limits), log.clone(), busy.clone());
        tokio::spawn(async move {
            let unit = row(&limits, &log, &busy, 3, ms(20));
            let unit = limits.together(&busy, 60 * SECOND, unit);
            assert!(tokio::time::timeout(ms(dropped), unit).await.is_err());
        });
        tokio::task::yield_now().await;
    }
    for unit in 0..3 {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        tokio::spawn(async move {
            let device = at(network, 101 + unit);
            let one = ask(&limits, &log, &device, format!("unit {unit}"), ms(20));
            limits.together(&device, SECOND, one).await.unwrap();
        });
        tokio::task::yield_now().await;
    }
    poll(&limits, &log, busy, "poll".into()).await;
    tokio::time::sleep(9 * SECOND).await;
    nothing_left(&limits);
    log.all()
}

/// A unit is dropped while it waits for its turn, once that came and its
/// device is out, and once it has claimed that: nothing is owed for it, no
/// claim is left, and the others go as if it had never been there.
#[tokio::test(start_paused = true)]
async fn a_unit_dropped_at_any_stage_changes_nothing() {
    let rates = || {
        [
            (RequestLimits::new(10), 0),
            (RequestLimits::new(0).with_network_rates(10, []), 0),
            (RequestLimits::new(10), 5),
        ]
    };
    for (i, before) in [(0, 0), (1, 0), (2, 0), (0, 12), (1, 12), (2, 12)] {
        let of = |dropped| {
            let (limits, network) = rates().into_iter().nth(i).unwrap();
            beside_a_dropped_unit(limits, network, before, dropped)
        };
        let without = of(None).await;
        for dropped in [50, 150, 900, 1_150, 1_900] {
            assert_eq!(of(Some(dropped)).await, without, "{i} {before} {dropped}");
        }
    }
}

/// An own request has its device's gate and waits for its place as a unit
/// takes the device over. Then units to that device come one after another,
/// from three callers without a pause: it goes after the first of them, as
/// its number is lower than what comes later, and so does each that waits.
#[tokio::test(start_paused = true)]
async fn a_request_whose_device_was_taken_goes_soon() {
    for network in [0, 5] {
        let limits = Arc::new(RequestLimits::new(10));
        let log = Log::new();
        let device = at(network, 1);
        for other in 10..15 {
            poll(&limits, &log, at(network, other), "before".into()).await;
        }
        poll(&limits, &log, device.clone(), "taken".into()).await;
        let mut units = JoinSet::new();
        for _ in 0..3 {
            let (limits, log, device) = (Arc::clone(&limits), log.clone(), device.clone());
            units.spawn(async move {
                loop {
                    let unit = row(&limits, &log, &device, 3, ms(20));
                    limits.together(&device, 9 * SECOND, unit).await.unwrap();
                }
            });
        }
        tokio::time::sleep(20 * SECOND).await;
        let (names, taken) = (log.names(), log.when("taken"));
        let before = names.iter().take_while(|name| *name != "taken");
        let units = before.filter(|name| *name == "unit").count();
        assert!(units <= 6 && taken[0] <= 1_500, "{network}: {taken:?}");
    }
}

/// Three requests wait at a device as a unit takes that from the first of
/// them, and a fourth comes meanwhile. A second unit takes it again, from
/// the second. All go in the order they came: one that lets another go again
/// before it, or has to go again itself, loses nothing to those behind it.
#[tokio::test(start_paused = true)]
async fn those_at_a_gate_keep_their_order_as_units_take_it() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let device = at(0, 1);
    poll(&limits, &log, at(0, 2), "before".into()).await;
    for name in ["first", "second", "third"] {
        poll(&limits, &log, device.clone(), name.into()).await;
    }
    for (name, pause) in [("fourth", 0), ("fifth", 130)] {
        tokio::time::sleep(ms(pause)).await;
        let unit = async {
            ask(&limits, &log, &device, "unit", ms(300)).await?;
            poll(&limits, &log, device.clone(), name.into()).await;
            ask(&limits, &log, &device, "unit", ms(300)).await
        };
        limits.together(&device, SECOND, unit).await.unwrap();
    }
    tokio::time::sleep(SECOND).await;
    let names = log.names();
    let units = names.iter().filter(|name| *name == "unit").count();
    let others: Vec<_> = names.iter().filter(|name| *name != "unit").collect();
    let expected = ["before", "first", "second", "third", "fourth", "fifth"];
    assert_eq!(others, expected);
    assert_eq!(units, 4);
    nothing_left(&limits);
}

/// A unit takes its device over from a request that could have gone in its
/// place: it owes that one the place, so the next unit waits for it.
#[tokio::test(start_paused = true)]
async fn a_unit_owes_its_place_to_the_one_it_took_the_gate_from() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    poll(&limits, &log, at(0, 9), "before".into()).await;
    poll(&limits, &log, at(0, 1), "poll".into()).await;
    let mut units = JoinSet::new();
    for unit in 1..=2 {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        units.spawn(async move {
            let device = at(0, unit);
            let one = ask(&limits, &log, &device, format!("unit {unit}"), ms(20));
            limits.together(&device, SECOND, one).await.unwrap();
        });
        tokio::task::yield_now().await;
    }
    units.join_all().await;
    assert_eq!(log.names(), ["before", "unit 1", "poll", "unit 2"]);
    nothing_left(&limits);
}

/// A renewal waits while units to its device come one after another from three
/// callers, and take the gate over directly: it goes after what is left of the
/// one that is out, and one more.
#[tokio::test(start_paused = true)]
async fn units_dont_starve_a_renewal_of_their_device() {
    for (network, rate) in [(0, 0), (0, 10), (5, 0), (5, 10)] {
        let limits = Arc::new(RequestLimits::new(rate));
        let log = Log::new();
        let device = at(network, 1);
        for _ in 0..3 {
            let (limits, log, device) = (Arc::clone(&limits), log.clone(), device.clone());
            tokio::spawn(async move {
                loop {
                    let unit = row(&limits, &log, &device, 3, ms(20));
                    limits.together(&device, 9 * SECOND, unit).await.unwrap();
                }
            });
        }
        tokio::time::sleep(ms(30)).await;
        for _ in 0..20 {
            let from = log.when("unit").len();
            let gate = limits.device_gate(&device);
            let renewal = limits.renewal(due_now(&limits, 60 * SECOND), &gate);
            let turn = renewal.await.unwrap();
            let units = log.when("unit").len() - from;
            assert!(units <= 5, "{network} {rate}: {units} requests before it");
            tokio::time::sleep(ms(20)).await;
            drop(turn);
            tokio::time::sleep(ms(70)).await;
        }
    }
}

/// A unit's request to another device waits at that one's gate, as a request
/// of no unit's is out there, when a unit claims it: it is refused at once
/// and doesn't wait for that unit, which may wait for this one's device.
#[tokio::test(start_paused = true)]
async fn a_units_request_elsewhere_never_waits_for_a_unit_that_claims() {
    for (network, rate) in [(0, 0), (0, 10), (5, 0)] {
        let limits = Arc::new(RequestLimits::new(rate));
        let log = Log::new();
        let (ours, other) = (at(network, 1), at(0, 2));
        let out = ask(&limits, &log, &other, "out", 5 * SECOND);
        let first = limits.together(&ours, 60 * SECOND, async {
            ask(&limits, &log, &ours, "first", ms(20)).await.unwrap();
            let elsewhere = ask(&limits, &log, &other, "elsewhere", ms(20)).await;
            log.put("refused");
            assert_eq!(elsewhere, Err(TogetherError::GateHeld));
            // Longer than the other unit is ready to wait.
            tokio::time::sleep(9 * SECOND).await;
        });
        let second = async {
            tokio::time::sleep(ms(500)).await;
            let unit = ask(&limits, &log, &other, "second", ms(20));
            limits.together(&other, SECOND, unit).await.unwrap();
        };
        let (out, (), ()) = tokio::join!(out, first, second);
        out.unwrap();
        // Its turn comes at once, and it claims the device a second later.
        assert_eq!(log.when("refused"), [1_500], "{network} {rate}");
        assert_eq!(log.when("second"), [5_000], "{network} {rate}");
        nothing_left(&limits);
    }
}

/// A request that waits with its device's gate lets one unit for the device go
/// before it as the path is free. The next unit there finds it still waiting,
/// as an older one and a hub's had their turns between, and goes after it.
#[tokio::test(start_paused = true)]
async fn a_request_gives_its_gate_to_one_unit_only() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(5, 1);
    poll(&limits, &log, at(5, 9), "out".into()).await;
    poll(&limits, &log, at(5, 8), "older".into()).await;
    poll(&limits, &log, device.clone(), "alone".into()).await;
    let unit = async |name: &str| {
        let one = ask(&limits, &log, &device, name, ms(20));
        limits.together(&device, SECOND, one).await.unwrap();
    };
    let hub = async {
        let asks = HubAsk {
            to: Whom::Answering,
            number: None,
        };
        let turn = limits.hub_turn(&at(5, 2), asks).await.unwrap();
        log.put("hub");
        tokio::time::sleep(ms(500)).await;
        drop(turn);
    };
    tokio::join!(unit("unit 1"), unit("unit 2"), hub);
    tokio::time::sleep(SECOND).await;
    let expected = ["out", "unit 1", "hub", "older", "alone", "unit 2"];
    assert_eq!(log.names(), expected);
}

/// One of a hub's to a device in doubt.
const DOUBT: HubAsk = HubAsk {
    to: Whom::InDoubt,
    number: None,
};

/// One to a device in doubt was lost after 6 s, so the next has to wait for
/// 18 s unless nobody else uses the path.
async fn after_a_lost_one() -> (Arc<RequestLimits>, Log) {
    let limits = Arc::new(RequestLimits::new(0));
    let turn = limits.hub_turn(&at(5, 60), DOUBT).await.unwrap();
    let lost = std::future::pending::<Result<(), _>>();
    assert!(
        tokio::time::timeout(6 * SECOND, turn.send(lost))
            .await
            .is_err()
    );
    drop(turn);
    (limits, Log::new())
}

/// The path is free and the device in doubt is held by one that is in no line,
/// so nothing of the limits' own says when that ends: the request goes then
/// all the same, and doesn't wait for its turn.
#[tokio::test(start_paused = true)]
async fn one_in_doubt_goes_as_its_device_is_free() {
    let (limits, log) = after_a_lost_one().await;
    let device = at(5, 60);
    let gate = limits.device_gate(&device);
    let out = gate.permit().acquire_owned().await.unwrap();
    // On a task of its own: its end polls nobody.
    tokio::spawn(async move {
        tokio::time::sleep(2 * SECOND).await;
        drop(out);
    });
    let turn = limits.hub_turn(&device, DOUBT).await.unwrap();
    log.put("doubt");
    drop(turn);
    assert_eq!(log.when("doubt"), [2_000]);
    nothing_left(&limits);
}

/// Two readers take turns at one device, so the path is free for a moment
/// after each answer: it is given to the one in doubt then, and the reader
/// that comes in the same instant doesn't take it back.
#[tokio::test(start_paused = true)]
async fn one_in_doubt_keeps_the_place_it_was_given() {
    let (limits, log) = after_a_lost_one().await;
    for _ in 0..2 {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        tokio::spawn(async move {
            loop {
                ask(&limits, &log, &at(5, 50), "read", ms(500))
                    .await
                    .unwrap();
            }
        });
    }
    tokio::time::sleep(ms(700)).await;
    let turn = limits.hub_turn(&at(5, 60), DOUBT).await.unwrap();
    assert_eq!(log.elapsed(), SECOND);
    drop(turn);
}
