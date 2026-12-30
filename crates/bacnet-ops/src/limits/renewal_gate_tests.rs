//! Renewals and the gates of their devices (#3241): one takes its gate as its
//! place comes and holds none before, a unit goes before the renewals that
//! wait there, and one of those before the next unit. The clock is paused, so
//! every instant is exact.

use super::renewal_tests::{due_now, futures_poll_once, nothing_left, renewal};
use super::share_tests::row;
use super::tests::at;
use super::unit_tests::{Log, SECOND, ask, ms, poll};
use super::*;

/// `callers` whose units of three requests, each answered after `answer`,
/// come for `device` without a pause until `time` is over.
fn callers(
    limits: &Arc<RequestLimits>,
    log: &Log,
    device: &DeviceAddress,
    callers: usize,
    (answer, time): (Duration, Duration),
) {
    for _ in 0..callers {
        let (limits, log, device) = (Arc::clone(limits), log.clone(), device.clone());
        tokio::spawn(async move {
            while log.elapsed() < time {
                let unit = row(&limits, &log, &device, 3, answer);
                limits.together(&device, 60 * SECOND, unit).await.unwrap();
            }
        });
    }
}

/// Units that begin at once, and ones that wait for their device for longer
/// than the second after which they claim it: in both cases one renewal goes
/// between two units, none between the requests of one, and all three have
/// gone after the third unit.
#[tokio::test(start_paused = true)]
async fn one_renewal_goes_between_two_units_of_its_device() {
    for (network, rate) in [(0, 0), (0, 10), (5, 0), (5, 10)] {
        for answer in [ms(20), ms(900)] {
            let limits = Arc::new(RequestLimits::new(rate));
            let log = Log::new();
            let device = at(network, 1);
            callers(&limits, &log, &device, 3, (answer, 20 * answer));
            tokio::time::sleep(ms(5)).await;
            for _ in 0..3 {
                renewal(&limits, &log, device.clone(), "renewal", 60 * SECOND).await;
            }
            tokio::time::sleep(60 * SECOND).await;
            let names = log.names().join(" ");
            let units = names
                .split("renewal")
                .map(|part| part.matches("unit").count());
            let units: Vec<_> = units.collect();
            let what = format!("{network} {rate} {answer:?}: {names}");
            assert_eq!(units.len(), 4, "{what}");
            // The one that is out as they come, and at most one that waits.
            assert!([3, 6].contains(&units[0]), "{what}");
            assert_eq!(units[1..3], [3, 3], "{what}");
            nothing_left(&limits);
        }
    }
}

/// A unit whose device is a renewal's next waits for that for a second at
/// most: here places come once a second, and other renewals were due before.
#[tokio::test(start_paused = true)]
async fn a_unit_waits_a_second_for_a_renewal_that_has_no_place() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    let device = at(0, 1);
    let unit = async |name: &str| {
        let one = ask(&limits, &log, &device, name, ms(20));
        limits.together(&device, 60 * SECOND, one).await.unwrap();
    };
    poll(&limits, &log, at(0, 9), "before".into()).await;
    for other in 10..20 {
        renewal(&limits, &log, at(0, other), "other", 60 * SECOND).await;
    }
    renewal(&limits, &log, device.clone(), "renewal", 60 * SECOND).await;
    unit("one").await;
    unit("two").await;
    tokio::time::sleep(20 * SECOND).await;
    let names = log.names();
    let at = |name: &str| names.iter().position(|there| there == name).unwrap();
    assert!(at("two") < at("renewal"), "{names:?}");
    // After three renewals in a row a place is a unit's, and the second is
    // over at the next one.
    assert_eq!(at("two") - at("one"), 5, "{names:?}");
    nothing_left(&limits);
}

/// The same while the place is another renewal's that nobody polls: the device
/// is free then, and the queue waits 50 ms and no longer.
#[tokio::test(start_paused = true)]
async fn a_renewals_free_device_is_waited_for_by_no_one() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let (device, other) = (at(0, 1), at(0, 2));
    let out = ask(&limits, &log, &other, "out", ms(10));
    let gate = limits.device_gate(&other);
    let mut unpolled = Box::pin(limits.renewal(due_now(&limits, 60 * SECOND), &gate));
    let first = async {
        ask(&limits, &log, &device, "poll", ms(5)).await.unwrap();
    };
    let rest = async {
        let nobody = tokio::time::timeout(ms(1), &mut unpolled).await;
        assert!(nobody.is_err(), "its device is busy");
        renewal(&limits, &log, device.clone(), "renewal", 60 * SECOND).await;
        callers(&limits, &log, &device, 2, (ms(5), ms(20)));
    };
    let (out, (), ()) = tokio::join!(out, first, rest);
    out.unwrap();
    tokio::time::sleep(SECOND).await;
    let names = log.names().join(" ");
    let expected = "out poll unit unit unit renewal unit unit unit";
    assert!(names.starts_with(expected), "{names}");
    // The unit's last request went at 15 ms, and the place is the other's.
    assert_eq!(log.when("renewal"), [65]);
    drop(unpolled);
    nothing_left(&limits);
}

/// Without a renewal that waits a unit follows another at once, also after
/// one that was next has left.
#[tokio::test(start_paused = true)]
async fn a_renewal_that_left_holds_no_unit_back() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(0, 1);
    callers(&limits, &log, &device, 2, (ms(20), ms(200)));
    tokio::time::sleep(ms(5)).await;
    let gate = limits.device_gate(&device);
    let renewal = limits.renewal(due_now(&limits, 60 * SECOND), &gate);
    // The first unit is out, and then the second.
    let left = tokio::time::timeout(ms(100), renewal).await;
    assert!(left.is_err(), "it would go after 120 ms");
    tokio::time::sleep(SECOND).await;
    let units = log.when("unit");
    let at_once: Vec<_> = (0..units.len()).map(|i| i as u128 * 20).collect();
    assert_eq!(units, at_once);
    nothing_left(&limits);
}

/// One that took its device's gate as its place came, and isn't the next any
/// more as one that was due before it can go, lets that go again. The request
/// that had it before waits with it, and not for that renewal.
#[tokio::test(start_paused = true)]
async fn one_that_isnt_next_any_more_has_no_gate() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    poll(&limits, &log, at(0, 9), "before".into()).await;
    let (first, second) = (at(0, 1), at(0, 2));
    // Its device is busy for a moment longer than until the place comes.
    let out = limits.device_gate(&first).permit().acquire_owned().await;
    renewal(&limits, &log, first, "first", 60 * SECOND).await;
    poll(&limits, &log, second.clone(), "poll".into()).await;
    let gate = limits.device_gate(&second);
    let mut unpolled = Box::pin(limits.renewal(due_now(&limits, 60 * SECOND), &gate));
    assert!(futures_poll_once(unpolled.as_mut()).await.is_none());
    tokio::time::sleep_until(Instant::now() + ms(110) - log.elapsed()).await;
    assert!(
        gate.first_in_line().is_some(),
        "the place waits for the second"
    );
    drop(out);
    limits.queue.look();
    tokio::time::sleep(ms(1)).await;
    assert_eq!(log.names(), ["before", "first"]);
    assert!(
        gate.first_in_line().is_none(),
        "the poll has its device again"
    );
    drop(unpolled);
    tokio::time::sleep(SECOND).await;
    nothing_left(&limits);
}

/// A request lets one unit go before it, and no other. It is not asked to do
/// so again as a renewal takes the gate from it in between.
#[tokio::test(start_paused = true)]
async fn a_request_that_gave_way_to_a_unit_does_so_once() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let device = at(0, 1);
    let unit = async |name: &str| {
        let one = ask(&limits, &log, &device, name, ms(20));
        limits.together(&device, 60 * SECOND, one).await.unwrap();
    };
    poll(&limits, &log, at(0, 9), "before".into()).await;
    poll(&limits, &log, at(0, 2), "other".into()).await;
    poll(&limits, &log, device.clone(), "poll".into()).await;
    let later = async {
        tokio::time::sleep(ms(250)).await;
        renewal(&limits, &log, device.clone(), "renewal", 60 * SECOND).await;
        unit("two").await;
    };
    tokio::join!(unit("one"), later);
    let expected = "before one other renewal poll two";
    assert_eq!(log.names().join(" "), expected);
    nothing_left(&limits);
}

/// Behind a router one goes at a place that another request of its device has
/// there: it takes that one's gate, and the place is still theirs and no
/// unit's.
#[tokio::test(start_paused = true)]
async fn one_goes_in_the_place_of_the_request_whose_gate_it_takes() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let there = at(5, 1);
    let unit = async |device, name: &str| {
        let device = at(0, device);
        let one = ask(&limits, &log, &device, name, ms(20));
        limits.together(&device, 60 * SECOND, one).await.unwrap();
    };
    let others = async {
        for device in 11..14 {
            renewal(&limits, &log, at(0, device), "local", 60 * SECOND).await;
        }
        poll(&limits, &log, there.clone(), "poll".into()).await;
        renewal(&limits, &log, there.clone(), "renewal", 60 * SECOND).await;
        tokio::time::sleep(SECOND).await;
    };
    poll(&limits, &log, at(0, 9), "before".into()).await;
    tokio::join!(unit(1, "one"), others, unit(2, "two"));
    // The first unit owes a place. Three renewals pay nothing of that, and
    // the fourth place is the poll's network's, where the renewal is next.
    let expected = "before one local local local renewal poll two";
    assert_eq!(log.names().join(" "), expected);
    nothing_left(&limits);
}
