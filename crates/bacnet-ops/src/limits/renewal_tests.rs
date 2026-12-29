//! Renewals of subscriptions among the others that wait (#3241): whose turn
//! it is, how they come to their devices, and what one that is dropped, left
//! unpolled or too late leaves behind. The clock is paused, so every instant
//! is exact.

use super::hub::{HubAsk, Whom};
use super::path::{Note, UNANSWERED};
use super::renewals::Renewal;
use super::share_tests::row;
use super::tests::at;
use super::unit_tests::{Log, SECOND, ask, ms, poll};
use super::*;

/// Nothing holds a gate or waits for one or for a place.
pub(super) fn nothing_left(limits: &RequestLimits) {
    assert!(limits.queue.is_idle());
    for gate in limits.gates.locked().values() {
        assert!(!gate.claimed() && !gate.owes());
        assert_eq!(gate.permit().available_permits(), 1);
    }
}

/// One that was due long ago and is urgent, `left` before its subscription
/// ends.
fn urgent_now(limits: &RequestLimits, left: Duration) -> Renewal {
    let now = Instant::now();
    Renewal {
        number: limits.number(),
        urgent: now,
        ends: now + left,
    }
}

/// One that is due now, `margin` before its subscription ends.
pub(super) fn due_now(limits: &RequestLimits, margin: Duration) -> Renewal {
    let now = Instant::now();
    Renewal {
        number: limits.number(),
        urgent: now + margin / 2,
        ends: now + margin,
    }
}

/// `renewal` at `device`, answered after 20 ms, on a task of its own, and
/// queued before this returns. The task says whether it went.
async fn waits(
    limits: &Arc<RequestLimits>,
    log: &Log,
    device: DeviceAddress,
    name: impl Into<String>,
    renewal: Renewal,
) -> tokio::task::JoinHandle<bool> {
    let (limits, log, name) = (Arc::clone(limits), log.clone(), name.into());
    let task = tokio::spawn(async move {
        let gate = limits.device_gate(&device);
        let turn = limits.renewal(renewal, &gate).await;
        let Some(turn) = turn else { return false };
        log.put(&name);
        tokio::time::sleep(ms(20)).await;
        drop(turn);
        true
    });
    tokio::task::yield_now().await;
    task
}

/// The same for one that is due now, `margin` before its subscription ends.
pub(super) async fn renewal(
    limits: &Arc<RequestLimits>,
    log: &Log,
    device: DeviceAddress,
    name: impl Into<String>,
    margin: Duration,
) -> tokio::task::JoinHandle<bool> {
    waits(limits, log, device, name, due_now(limits, margin)).await
}

/// Limits at which 10 requests a second go to `network`, behind a router if
/// that isn't 0: by the global rate, or by the network's own.
fn tens(network: u16) -> [Arc<RequestLimits>; 2] {
    let own = RequestLimits::new(0).with_network_rates(0, [(network, 10)]);
    [RequestLimits::new(10), own].map(Arc::new)
}

/// While others wait too, renewals have three of four places, whichever rate
/// or path gives those, from the moment they are due.
#[tokio::test(start_paused = true)]
async fn renewals_have_three_of_four_places() {
    for network in [0, 5] {
        for limits in tens(network) {
            let log = Log::new();
            for device in 0..6 {
                poll(&limits, &log, at(network, device), "poll".into()).await;
            }
            for device in 10..19 {
                renewal(&limits, &log, at(network, device), "renewal", 60 * SECOND).await;
            }
            tokio::time::sleep(2 * SECOND).await;
            let names = log.names().join(" ");
            let turn = "renewal renewal renewal poll";
            // The first went as nobody else was there.
            assert_eq!(names, format!("poll {turn} {turn} {turn} poll poll"));
            nothing_left(&limits);
        }
    }
}

/// With nobody else there each goes at the next place, and with no rate at
/// once.
#[tokio::test(start_paused = true)]
async fn renewals_go_at_once_if_nobody_else_waits() {
    for (rate, spacing) in [(0, 0), (10, 100)] {
        let limits = Arc::new(RequestLimits::new(rate));
        let log = Log::new();
        for device in 0..5 {
            renewal(&limits, &log, at(0, device), "renewal", 60 * SECOND).await;
        }
        tokio::time::sleep(SECOND).await;
        let all: Vec<_> = (0..5).map(|i| i * spacing).collect();
        assert_eq!(log.when("renewal"), all);
        nothing_left(&limits);
    }
}

/// The one that was due first goes first, but one that is urgent before
/// all that aren't: here a later one with a shorter margin.
#[tokio::test(start_paused = true)]
async fn an_urgent_one_goes_first_and_then_the_one_due_first() {
    let limits = Arc::new(RequestLimits::new(2));
    let log = Log::new();
    poll(&limits, &log, at(0, 1), "before".into()).await;
    for (device, name, margin) in [(10, "first", 60), (11, "second", 60), (12, "short", 2)] {
        renewal(&limits, &log, at(0, device), name, margin * SECOND).await;
    }
    tokio::time::sleep(3 * SECOND).await;
    // Half of 2 s after it was due the short one is urgent.
    assert_eq!(log.names(), ["before", "first", "short", "second"]);
    assert_eq!(log.when("short"), [1_000]);
}

/// Of urgent ones the one whose subscription ends first goes first, whenever
/// it was due: with margins of their own, short ones would be too late behind
/// long ones that were due before.
#[tokio::test(start_paused = true)]
async fn of_urgent_ones_the_one_that_ends_first_goes_first() {
    for network in [0, 5] {
        for limits in tens(network) {
            let log = Log::new();
            poll(&limits, &log, at(network, 1), "before".into()).await;
            for (device, left) in [(10, 30), (11, 20), (12, 40), (13, 10)] {
                let renewal = urgent_now(&limits, left * SECOND);
                waits(
                    &limits,
                    &log,
                    at(network, device),
                    left.to_string(),
                    renewal,
                )
                .await;
            }
            tokio::time::sleep(SECOND).await;
            assert_eq!(log.names(), ["before", "10", "20", "30", "40"]);
            nothing_left(&limits);
        }
    }
}

/// One that waits holds no gate: another request to its device goes in its
/// own turn, and is out as the next place comes. The renewal is passed over
/// then, and goes as soon as the device has answered and a place is there.
#[tokio::test(start_paused = true)]
async fn other_requests_to_its_device_go_while_one_waits() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let device = at(0, 1);
    let out = {
        let (limits, log, device) = (Arc::clone(&limits), log.clone(), device.clone());
        async move { ask(&limits, &log, &device, "out", ms(250)).await }
    };
    tokio::spawn(out);
    tokio::task::yield_now().await;
    renewal(&limits, &log, device.clone(), "renewal", 60 * SECOND).await;
    for other in 2..6 {
        poll(&limits, &log, at(0, other), format!("poll {other}")).await;
    }
    tokio::time::sleep(SECOND).await;
    let went = [
        ("out", 0),
        ("poll 2", 100),
        ("poll 3", 200),
        ("renewal", 300),
    ];
    assert_eq!(&log.all()[..4], went.map(|(name, at)| (name.into(), at)));
    nothing_left(&limits);
}

/// As its place comes a renewal takes its device's gate from a request that
/// waits for a place with that. The request goes back to the gate and keeps
/// its number: it goes at the others' next place, before one that came later.
/// And a unit's place takes the device from it as if it had never given way.
#[tokio::test(start_paused = true)]
async fn one_takes_its_gate_from_a_request_that_waits() {
    for unit in [false, true] {
        let limits = Arc::new(RequestLimits::new(10));
        let log = Log::new();
        let device = at(0, 1);
        poll(&limits, &log, at(0, 9), "before".into()).await;
        poll(&limits, &log, device.clone(), "same".into()).await;
        poll(&limits, &log, at(0, 2), "later".into()).await;
        for other in [1, 10, 11, 12] {
            renewal(&limits, &log, at(0, other), "renewal", 60 * SECOND).await;
        }
        let mut names = ["before", "renewal", "renewal", "renewal", "same"];
        if unit {
            tokio::time::sleep(ms(150)).await;
            let requests = row(&limits, &log, &device, 2, ms(20));
            let unit = limits.together(&device, 9 * SECOND, requests);
            unit.await.unwrap();
            names = ["before", "renewal", "unit", "unit", "renewal"];
        }
        tokio::time::sleep(SECOND).await;
        assert_eq!(log.names()[..5], names, "{unit}");
        nothing_left(&limits);
    }
}

/// `count` renewals of `device`, urgent ones or not, each answered after
/// `answer`, and queued before this returns.
async fn renewals_of(
    (limits, log): (&Arc<RequestLimits>, &Log),
    device: &DeviceAddress,
    count: usize,
    is_urgent: bool,
    answer: Duration,
) {
    for _ in 0..count {
        let renewal = match is_urgent {
            false => due_now(limits, 60 * SECOND),
            true => urgent_now(limits, 30 * SECOND),
        };
        let (limits, log, gate) = (Arc::clone(limits), log.clone(), limits.device_gate(device));
        tokio::spawn(async move {
            let turn = limits.renewal(renewal, &gate).await;
            log.put("renewal");
            tokio::time::sleep(answer).await;
            drop(turn);
        });
        tokio::task::yield_now().await;
    }
}

/// While a device answers sooner than the next place comes, its renewals cost
/// its other requests nothing: they go before one that waits for its own
/// place with the gate, however many there are.
#[tokio::test(start_paused = true)]
async fn renewals_that_cost_a_request_nothing_go_before_it() {
    for is_urgent in [false, true] {
        let limits = Arc::new(RequestLimits::new(10));
        let log = Log::new();
        let device = at(0, 1);
        poll(&limits, &log, at(0, 9), "before".into()).await;
        for other in 2..5 {
            poll(&limits, &log, at(0, other), "other".into()).await;
        }
        poll(&limits, &log, device.clone(), "same".into()).await;
        renewals_of((&limits, &log), &device, 12, is_urgent, ms(20)).await;
        tokio::time::sleep(2 * SECOND).await;
        let turn = "renewal renewal renewal other";
        let expected = format!("{turn} {turn} {turn} renewal renewal renewal same");
        assert_eq!(log.names()[1..].join(" "), expected);
        assert_eq!(log.all().pop().unwrap().1, 1_600, "none stayed empty");
        nothing_left(&limits);
    }
}

/// At a device that answers later than the next place comes, each renewal
/// costs the request that is next there a place. It waits for one at the most
/// while none is urgent, and for three if they are: also as it came while one
/// was out. The place it loses may be another's, or nobody's.
#[tokio::test(start_paused = true)]
async fn a_request_waits_for_one_renewal_of_its_device_or_three_urgent_ones() {
    let answer = ms(250);
    for (rate, others) in [(10, 30), (10, 0), (0, 0)] {
        for (is_urgent, renewals) in [(false, 1), (true, 3)] {
            for comes in [0, 10, 240] {
                let limits = Arc::new(RequestLimits::new(rate));
                let log = Log::new();
                let device = at(0, 1);
                renewals_of((&limits, &log), &device, 12, is_urgent, answer).await;
                tokio::time::sleep(ms(comes)).await;
                poll(&limits, &log, device.clone(), "same".into()).await;
                for other in 0..others {
                    poll(&limits, &log, at(0, 10 + other), "other".into()).await;
                }
                tokio::time::sleep(5 * SECOND).await;
                let names = log.names();
                let names = names.iter().filter(|name| *name != "other");
                let went = names.take_while(|name| *name != "same").count();
                let case = format!("{rate} {others} {is_urgent} {comes}");
                assert_eq!(went, renewals, "{case}: {:?}", log.all());
                nothing_left(&limits);
            }
        }
    }
}

/// While an urgent renewal could go, one of the others goes after each place
/// of a unit, by the global rate or the network's own; three of four of these
/// are renewals. With none that is urgent units have eight in a row before
/// another request, and a renewal in its place doesn't count for it: only one
/// goes between two of a unit, so after the unit's next one it is that
/// request's turn as before. Behind a router nothing goes between the
/// requests of a unit there.
#[tokio::test(start_paused = true)]
async fn beside_an_urgent_one_units_have_every_second_place() {
    for (network, limits) in [0, 5].into_iter().flat_map(|n| tens(n).map(|all| (n, all))) {
        for is_urgent in [false, true] {
            let log = Log::new();
            let device = at(network, 1);
            let requests = row(&limits, &log, &device, 20, ms(20));
            let unit = limits.together(&device, 9 * SECOND, requests);
            let others = async {
                tokio::time::sleep(ms(50)).await;
                for device in 10..14 {
                    poll(&limits, &log, at(network, device), "poll".into()).await;
                }
                for device in 20..29 {
                    let renewal = match is_urgent {
                        false => due_now(&limits, 60 * SECOND),
                        true => urgent_now(&limits, 30 * SECOND),
                    };
                    waits(&limits, &log, at(network, device), "renewal", renewal).await;
                }
            };
            let (unit, ()) = tokio::join!(unit, others);
            unit.unwrap();
            let names = log.names();
            let went: String = names.iter().map(|name| &name[..1]).collect();
            // The first went as nobody else was there.
            let expected = match (network, is_urgent) {
                (0, false) => ["u", "uuuuuuuur", "ururup", "uuuuuuuu"].concat(),
                (0, true) => ["u", "urururup", "urururup", "urururuuuuup", "uuu"].concat(),
                _ => "u".repeat(20),
            };
            assert_eq!(went, expected, "{network} {is_urgent}");
            let places = log.elapsed().as_millis() as usize / 100;
            assert_eq!(places, expected.len() - 1, "none stayed empty");
            tokio::time::sleep(3 * SECOND).await;
            nothing_left(&limits);
        }
    }
}

/// The place of a renewal counts for nobody. Units that follow each other and
/// polls have what renewals leave, half each, by the global rate or by the
/// network's own: as a renewal paid for the polls these had a third of what
/// units did. Where no poll waits, the place after three renewals is a
/// unit's, or it would wait for each that is due.
#[tokio::test(start_paused = true)]
async fn units_and_polls_have_half_each_of_what_renewals_leave() {
    for (polls, expected) in [(60, "rrrpu"), (0, "rrru")] {
        for limits in tens(0) {
            let log = Log::new();
            poll(&limits, &log, at(0, 1), "before".into()).await;
            for device in 0..60 {
                if device < polls {
                    poll(&limits, &log, at(0, 100 + device), "poll".into()).await;
                }
                let margin = 600 * SECOND;
                renewal(&limits, &log, at(0, 200 + device), "renewal", margin).await;
            }
            for device in 300..310 {
                let (limits, log) = (Arc::clone(&limits), log.clone());
                tokio::spawn(async move {
                    let device = at(0, device);
                    let requests = row(&limits, &log, &device, 1, ms(20));
                    limits.together(&device, 9 * SECOND, requests).await
                });
                tokio::task::yield_now().await;
            }
            tokio::time::sleep(ms(4_050)).await;
            let went: String = log.names().iter().map(|name| &name[..1]).collect();
            // A unit that owes nothing goes first.
            let expected = format!("bu{}", expected.repeat(10));
            assert_eq!(went, expected[..went.len()], "{polls}");
            assert_eq!(went.len(), 41, "none stayed empty");
        }
    }
}

/// Behind a router renewals have three of four turns of all that is no
/// unit's, and take none from a watch's requests for an application's own:
/// these two go in turn between them, as they do without renewals. A renewal
/// was a watch's turn at first, and a hub's polls there had none beside a
/// reader without a pause.
#[tokio::test(start_paused = true)]
async fn reads_and_polls_go_in_turn_between_renewals_on_a_path() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let hub = HubAsk {
        to: Whom::Answering,
        number: None,
    };
    for name in ["read", "poll"] {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        tokio::spawn(async move {
            let device = at(5, if name == "read" { 1 } else { 2 });
            loop {
                let turn = match name {
                    "read" => limits.turn(&device).await,
                    _ => limits.hub_turn(&device, hub).await,
                };
                log.put(name);
                tokio::time::sleep(ms(50)).await;
                drop(turn);
            }
        });
        tokio::task::yield_now().await;
    }
    for device in 10..19 {
        renewal(&limits, &log, at(5, device), "renewal", 60 * SECOND).await;
    }
    tokio::time::sleep(ms(480)).await;
    let three = "renewal renewal renewal";
    let expected = format!("read {three} poll {three} read {three} poll read poll");
    assert_eq!(log.names().join(" "), expected);
}

/// A network behind a router is kept free for the unit that waits there, but
/// for one renewal for each unit, where no other network has a renewal: units
/// that follow each other there kept it out as long as others elsewhere had
/// each place that wasn't a unit's.
#[tokio::test(start_paused = true)]
async fn one_renewal_goes_where_a_network_is_kept_for_a_unit() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    // It owes the others five places as it ends.
    let device = at(0, 1);
    let long = row(&limits, &log, &device, 6, ms(20));
    let long = limits.together(&device, 9 * SECOND, long);
    let there = async {
        tokio::time::sleep(ms(50)).await;
        for device in 10..40 {
            poll(&limits, &log, at(0, device), "poll".into()).await;
        }
        for device in 1..3 {
            let (limits, log) = (Arc::clone(&limits), log.clone());
            tokio::spawn(async move {
                let device = at(5, device);
                let requests = row(&limits, &log, &device, 1, ms(20));
                limits.together(&device, 9 * SECOND, requests).await
            });
            tokio::task::yield_now().await;
        }
        for device in 20..26 {
            renewal(&limits, &log, at(5, device), "renewal", 60 * SECOND).await;
        }
    };
    let (long, ()) = tokio::join!(long, there);
    long.unwrap();
    tokio::time::sleep(5 * SECOND).await;
    // The renewals pay nothing of that. After the first unit one goes in the
    // others' turn on the path, and one more as it is kept for the next.
    let first = "renewal poll poll poll poll poll unit";
    let expected = format!("{first} renewal renewal poll unit renewal renewal renewal");
    assert_eq!(log.names()[6..20].join(" "), expected);
    nothing_left(&limits);
}

/// A unit goes before a renewal of its device that waits, also as that is
/// urgent: the unit waits for the one request that is out, and nothing comes
/// between its own.
#[tokio::test(start_paused = true)]
async fn a_unit_goes_before_a_renewal_of_its_device() {
    for network in [0, 5] {
        for margin in [2, 60] {
            let limits = Arc::new(RequestLimits::new(10));
            let log = Log::new();
            let device = at(network, 1);
            let out = ask(&limits, &log, &device, "out", ms(1_550));
            let others = async {
                tokio::time::sleep(ms(50)).await;
                for _ in 0..2 {
                    renewal(&limits, &log, device.clone(), "renewal", margin * SECOND).await;
                }
                tokio::time::sleep(ms(1_150)).await;
                let requests = row(&limits, &log, &device, 3, ms(20));
                limits.together(&device, 9 * SECOND, requests).await
            };
            let (out, unit) = tokio::join!(out, others);
            out.and(unit).unwrap();
            tokio::time::sleep(SECOND).await;
            let expected = "out unit unit unit renewal renewal";
            assert_eq!(log.names().join(" "), expected, "{network} {margin}");
            assert_eq!(log.when("unit"), [1_550, 1_650, 1_750]);
            nothing_left(&limits);
        }
    }
}

/// A request that waits for a gate is dropped just as it was handed that: a
/// renewal that waits for the device goes at once, as nobody has it.
#[tokio::test(start_paused = true)]
async fn one_goes_as_a_request_at_its_gate_is_dropped() {
    for only_looks in [false, true] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let device = at(0, 1);
        let out = limits.turn(&device).await.unwrap();
        let mut waits: Pin<Box<dyn Future<Output = ()>>> = match only_looks {
            false => Box::pin(async { drop(limits.turn(&device).await) }),
            true => Box::pin(limits.wait_device_free(&device)),
        };
        assert!(futures_poll_once(waits.as_mut()).await.is_none());
        renewal(&limits, &log, device.clone(), "renewal", 60 * SECOND).await;
        tokio::time::sleep(ms(500)).await;
        // Nobody polls that one, so it has the gate and doesn't know.
        drop(out);
        tokio::time::sleep(ms(500)).await;
        assert_eq!(log.names().len(), 0);
        drop(waits);
        tokio::time::sleep(ms(20)).await;
        assert_eq!(log.when("renewal"), [1_000]);
        tokio::time::sleep(ms(20)).await;
        nothing_left(&limits);
    }
}

/// One that is dropped gives back what it has, whenever that is: as it
/// waits, and in the instant its place comes. The next one goes at that
/// place.
#[tokio::test(start_paused = true)]
async fn one_that_is_dropped_leaves_nothing() {
    for network in [0, 5] {
        for dropped in [50, 99, 100, 101] {
            let limits = Arc::new(RequestLimits::new(10));
            let log = Log::new();
            let device = at(network, 1);
            poll(&limits, &log, at(network, 2), "before".into()).await;
            let task = renewal(&limits, &log, device.clone(), "dropped", 60 * SECOND).await;
            poll(&limits, &log, device.clone(), "next".into()).await;
            tokio::time::sleep(ms(dropped) - log.elapsed()).await;
            task.abort();
            let _ = task.await;
            tokio::time::sleep(SECOND).await;
            let went = log.when("dropped").len();
            assert!(went == usize::from(dropped > 100) || dropped == 100);
            let next = 100 * (1 + went as u128);
            assert_eq!(log.when("next"), [next], "{network} {dropped}");
            nothing_left(&limits);
        }
    }
}

/// One whose future nobody polls has no place and no gate for longer than a
/// place waits for it: 50 ms at first, as any other.
#[tokio::test(start_paused = true)]
async fn one_that_nobody_polls_holds_up_nobody_for_long() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let device = at(0, 1);
    poll(&limits, &log, at(0, 2), "before".into()).await;
    let gate = limits.device_gate(&device);
    let unpolled = limits.renewal(due_now(&limits, 60 * SECOND), &gate);
    let mut unpolled = Box::pin(unpolled);
    assert!(futures_poll_once(unpolled.as_mut()).await.is_none());
    for name in ["same", "other"] {
        let device = if name == "same" { 1 } else { 3 };
        poll(&limits, &log, at(0, device), name.into()).await;
    }
    tokio::time::sleep(SECOND).await;
    assert_eq!(log.when("same"), [150]);
    assert_eq!(log.when("other"), [250]);
    // Polled again it goes at once.
    let turn = futures_poll_once(unpolled.as_mut()).await;
    assert!(turn.flatten().is_some());
    drop(unpolled);
    nothing_left(&limits);
}

/// One poll of `future`.
pub(super) async fn futures_poll_once<F: Future + ?Sized>(
    mut future: Pin<&mut F>,
) -> Option<F::Output> {
    std::future::poll_fn(|cx| {
        let polled = future.as_mut().poll(cx);
        std::task::Poll::Ready(match polled {
            std::task::Poll::Ready(output) => Some(output),
            std::task::Poll::Pending => None,
        })
    })
    .await
}

/// One that can't go before its subscription ends doesn't go, and one whose
/// place comes in that very instant neither.
#[tokio::test(start_paused = true)]
async fn one_that_would_be_too_late_doesnt_go() {
    for (margin, went) in [(1_000, false), (1_001, true)] {
        let limits = Arc::new(RequestLimits::new(1));
        let log = Log::new();
        poll(&limits, &log, at(0, 2), "before".into()).await;
        let task = renewal(&limits, &log, at(0, 1), "renewal", ms(margin)).await;
        assert_eq!(task.await.unwrap(), went, "{margin}");
        assert_eq!(log.when("renewal"), vec![1_000; usize::from(went)]);
        tokio::time::sleep(ms(30)).await;
        nothing_left(&limits);
    }
}

/// Behind a router one that goes unanswered ends the renewals' row: another
/// request goes next, if one waits, and then they have their three turns.
#[tokio::test(start_paused = true)]
async fn an_unanswered_one_ends_their_row_on_a_path() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(5, 1);
    let gate = limits.device_gate(&device);
    let renewing = limits.renewal(due_now(&limits, 60 * SECOND), &gate);
    let turn = renewing.await.expect("it goes at once");
    for other in 2..4 {
        poll(&limits, &log, at(5, other), "poll".into()).await;
    }
    for other in 10..14 {
        renewal(&limits, &log, at(5, other), "renewal", 60 * SECOND).await;
    }
    tokio::time::sleep(UNANSWERED).await;
    let path = turn.path.as_deref().unwrap();
    path.note(Note::Unanswered(Instant::now()));
    drop(turn);
    tokio::time::sleep(SECOND).await;
    let expected = "poll renewal renewal renewal poll renewal";
    assert_eq!(log.names().join(" "), expected);
    nothing_left(&limits);
}

/// The global rate gives a place to a network, and one behind a router then
/// says itself who goes there. So of its places three of four are renewals',
/// also of those that it has as another's turn has come at the global rate.
#[tokio::test(start_paused = true)]
async fn a_path_has_turns_of_its_own_beside_many_local_requests() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    for i in 0..5 {
        poll(&limits, &log, at(5, i), "there".into()).await;
    }
    for i in 0..20 {
        poll(&limits, &log, at(0, i), "local".into()).await;
    }
    for i in 20..32 {
        renewal(&limits, &log, at(5, i), "renewal", 60 * SECOND).await;
    }
    tokio::time::sleep(5 * SECOND).await;
    let names = log.names();
    let there = names.iter().filter(|name| *name != "local");
    let there: Vec<_> = there.map(String::as_str).collect();
    let turn = "renewal renewal renewal there";
    let expected = format!("there {turn} {turn} {turn} {turn}");
    assert_eq!(there.join(" "), expected, "{names:?}");
    nothing_left(&limits);
}
