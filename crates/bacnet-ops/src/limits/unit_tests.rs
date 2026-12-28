//! Requests kept together (#3231) at the limits alone: who goes when, what
//! a wait dropped leaves behind, and the longest time. The clock is paused,
//! so every instant is exact. `unit_circle_tests` has the rest.

use super::tests::at;
use super::*;

pub(super) const SECOND: Duration = Duration::from_secs(1);

pub(super) fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// The requests that went, each by its name and when, in milliseconds.
#[derive(Clone)]
pub(super) struct Log(Arc<Mutex<Vec<(String, u128)>>>, Instant);

impl Log {
    pub(super) fn new() -> Self {
        Self(Arc::default(), Instant::now())
    }

    /// Since the log began.
    pub(super) fn elapsed(&self) -> Duration {
        Instant::now() - self.1
    }

    pub(super) fn put(&self, name: impl Into<String>) {
        let at = self.elapsed().as_millis();
        self.0.locked().push((name.into(), at));
    }

    pub(super) fn all(&self) -> Vec<(String, u128)> {
        self.0.locked().clone()
    }

    pub(super) fn names(&self) -> Vec<String> {
        self.all().into_iter().map(|(name, _)| name).collect()
    }

    pub(super) fn when(&self, name: &str) -> Vec<u128> {
        let all = self.all().into_iter();
        all.filter(|(n, _)| n == name).map(|(_, at)| at).collect()
    }
}

/// One request to `device`, answered after `answer`.
pub(super) async fn ask(
    limits: &RequestLimits,
    log: &Log,
    device: &DeviceAddress,
    name: impl Into<String>,
    answer: Duration,
) -> Result<(), TogetherError> {
    let turn = limits.turn(device).await?;
    log.put(name);
    tokio::time::sleep(answer).await;
    drop(turn);
    Ok(())
}

/// [`ask`] on a task of its own, queued before this returns.
pub(super) async fn poll(
    limits: &Arc<RequestLimits>,
    log: &Log,
    device: DeviceAddress,
    name: String,
) {
    let (limits, log) = (Arc::clone(limits), log.clone());
    tokio::spawn(async move {
        ask(&limits, &log, &device, name, ms(20)).await.unwrap();
    });
    tokio::task::yield_now().await;
}

/// A read, a write and a read back to `device`, each answered in 30 ms.
pub(super) async fn three(limits: &RequestLimits, log: &Log, device: &DeviceAddress) {
    for name in ["read", "write", "back"] {
        ask(limits, log, device, name, ms(30)).await.unwrap();
    }
}

/// Requests to three devices of `network`, which has a slow rate, and 30 at
/// the global rate alone, all made at once; half a second later a `unit`'s
/// to a fourth device, or none. When the unit's and the three go, in
/// milliseconds. The others keep their order and leave no place empty.
async fn from_a_slow_network(network: u16, unit: bool) -> (Vec<u128>, [u128; 3]) {
    let limits = Arc::new(RequestLimits::new(10).with_network_rates(0, [(network, 1)]));
    let log = Log::new();
    for (device, name) in [(1, "a"), (2, "b"), (3, "c")] {
        poll(&limits, &log, at(network, device), name.into()).await;
    }
    for i in 0..30 {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        tokio::spawn(async move {
            limits.without_turn(None).await.unwrap();
            log.put(format!("other {i}"));
        });
        tokio::task::yield_now().await;
    }
    if unit {
        tokio::time::sleep(ms(500)).await;
        let device = at(network, 4);
        let ask = ask(&limits, &log, &device, "unit", ms(0));
        limits.together(&device, 9 * SECOND, ask).await.unwrap();
    }
    tokio::time::sleep(9 * SECOND).await;
    let names = log.names();
    let others = names.iter().filter(|name| name.starts_with("other"));
    assert!(
        others.eq((0..30)
            .map(|i| format!("other {i}"))
            .collect::<Vec<_>>()
            .iter())
    );
    let times: Vec<_> = log.all().iter().map(|&(_, at)| at).collect();
    let spaced: Vec<_> = (0..times.len() as u128).map(|i| i * 100).collect();
    assert_eq!(times[..31], spaced[..31], "one place each, none empty");
    let three = ["a", "b", "c"].map(|name| log.when(name)[0]);
    (log.when("unit"), three)
}

/// Where nothing is kept together, requests to the local network go in the
/// order they book their place at each rate: one that comes from a slow
/// network's rate goes behind the ones booked at the global rate while it
/// waited there, however long ago it was made. A unit's request goes ahead
/// of them all.
#[tokio::test(start_paused = true)]
async fn without_a_unit_local_requests_go_in_the_order_they_book() {
    // "b" is through its network's rate at 1 s: the global one has places
    // booked up to 3 s.
    let without = from_a_slow_network(0, false).await;
    assert_eq!(without, (vec![], [0, 3_100, 3_200]));
    // The network's next place is at 1 s; the global one there has begun by
    // then, so the unit takes the one after. The others are a place later.
    let with = from_a_slow_network(0, true).await;
    assert_eq!(with, (vec![1_100], [0, 3_200, 3_300]));
}

/// Behind a router they go in the order they came, wherever they wait: one
/// that comes from its network's rate goes ahead of the ones made after it
/// that are booked at the global rate by then. A unit's goes ahead of them.
#[tokio::test(start_paused = true)]
async fn without_a_unit_requests_behind_a_router_go_in_the_order_they_came() {
    // The network has a place each second, and the global one there has
    // begun.
    let without = from_a_slow_network(5, false).await;
    assert_eq!(without, (vec![], [0, 1_100, 2_100]));
    let with = from_a_slow_network(5, true).await;
    assert_eq!(with, (vec![1_100], [0, 2_100, 3_100]));
}

/// 50 devices on `network` have a poll waiting, the unit's own device too;
/// then a unit asks device 7 three times. Each of its requests takes the
/// next place after it is ready, no poll goes ahead of it, and the polls
/// keep their order and their spacing, whatever paces them.
async fn fifty_polls_make_way(limits: RequestLimits, network: u16) {
    let limits = Arc::new(limits);
    let log = Log::new();
    for device in 0..50 {
        poll(&limits, &log, at(network, device), format!("poll {device}")).await;
    }
    tokio::time::sleep(ms(250)).await;
    let device = at(network, 7);
    limits
        .together(&device, 60 * SECOND, three(&limits, &log, &device))
        .await;
    tokio::time::sleep(60 * SECOND).await;
    assert_eq!(log.when("read"), [300]);
    assert_eq!(log.when("write"), [400], "ready at 330");
    assert_eq!(log.when("back"), [500], "ready at 430");
    let all = log.all();
    let polls: Vec<String> = log
        .names()
        .into_iter()
        .filter(|name| name.starts_with("poll"))
        .collect();
    let expected: Vec<String> = (0..50).map(|device| format!("poll {device}")).collect();
    assert_eq!(polls, expected, "in the order they came");
    let times: Vec<u128> = all.iter().map(|&(_, at)| at).collect();
    let spaced: Vec<u128> = (0..53).map(|i| i * 100).collect();
    assert_eq!(times, spaced, "one place each, none empty");
}

#[tokio::test(start_paused = true)]
async fn a_unit_goes_ahead_of_fifty_polls_at_the_global_rate() {
    fifty_polls_make_way(RequestLimits::new(10), 0).await;
}

#[tokio::test(start_paused = true)]
async fn a_unit_goes_ahead_of_fifty_polls_at_its_networks_rate() {
    let limits = RequestLimits::new(0).with_network_rates(0, [(5, 10)]);
    fifty_polls_make_way(limits, 5).await;
}

#[tokio::test(start_paused = true)]
async fn a_unit_goes_ahead_of_fifty_polls_at_both_rates() {
    let limits = RequestLimits::new(10).with_network_rates(10, []);
    fifty_polls_make_way(limits, 5).await;
}

/// Many polls and units at once, some of them dropped as they wait: at no
/// point do two requests go closer than the rate allows, and the meter
/// counts the ones that went.
#[tokio::test(start_paused = true)]
async fn the_rate_is_never_exceeded() {
    let limits = Arc::new(RequestLimits::new(20));
    let log = Log::new();
    let mut tasks = Vec::new();
    for i in 0..120u32 {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(ms(u64::from(i * 37 % 900))).await;
            let device = at(0, i % 9);
            let work = async {
                if i % 4 != 0 {
                    return ask(&limits, &log, &device, "poll", ms(15)).await.unwrap();
                }
                let unit = three(&limits, &log, &device);
                limits.together(&device, 60 * SECOND, unit).await;
            };
            let patience = match i % 5 {
                0 => ms(u64::from(100 + i * 11)),
                _ => 60 * SECOND,
            };
            tokio::time::timeout(patience, work).await.is_ok()
        }));
    }
    tokio::time::sleep(ms(4_980)).await;
    let mut dropped = 0;
    let went = log.all().len();
    assert_eq!(limits.recent(), went, "the meter, over its window so far");
    for task in tasks {
        dropped += usize::from(!task.await.unwrap());
    }
    assert!(dropped > 5, "only {dropped} waits were dropped");
    let all = log.all();
    assert!(all.len() > 120);
    for pair in all.windows(2) {
        assert!(pair[1].1 - pair[0].1 >= 50, "{pair:?}");
    }
}

/// Later requests of two units ready at the same moment go one place apart,
/// ahead of the first request of a third, which goes ahead of the polls.
#[tokio::test(start_paused = true)]
async fn units_ready_at_once_wait_a_place_for_each_other() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    for device in 0..20 {
        poll(&limits, &log, at(0, device), format!("poll {device}")).await;
    }
    let unit = async |number: u32, start, answer| {
        tokio::time::sleep(ms(start)).await;
        let device = at(0, number);
        let asks = async {
            for i in 0..2 {
                let name = format!("{number} {i}");
                ask(&limits, &log, &device, name, ms(answer)).await.unwrap();
            }
        };
        limits.together(&device, 60 * SECOND, asks).await;
    };
    // The first two are both ready again at 250, the third at 240.
    tokio::join!(unit(30, 50, 150), unit(31, 60, 50), unit(32, 240, 10));
    let when = |name| log.when(name)[0];
    assert_eq!((when("30 0"), when("31 0")), (100, 200));
    let mut later = [when("30 1"), when("31 1")];
    later.sort();
    assert_eq!(later, [300, 400]);
    assert_eq!((when("32 0"), when("32 1")), (500, 600));
}

/// A request that waits for its answer holds no place: the others go on
/// at the full rate, and the device's own polls wait for the unit's end.
#[tokio::test(start_paused = true)]
async fn no_place_is_kept_while_an_answer_is_awaited() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let device = at(0, 1);
    let unit = limits.together(&device, 60 * SECOND, async {
        ask(&limits, &log, &device, "slow", ms(1_950))
            .await
            .unwrap();
        ask(&limits, &log, &device, "next", ms(10)).await.unwrap();
    });
    let others = async {
        tokio::time::sleep(ms(10)).await;
        poll(&limits, &log, device.clone(), "own".into()).await;
        for i in 0..30 {
            poll(&limits, &log, at(0, 10 + i), "other".into()).await;
        }
    };
    tokio::join!(unit, others);
    tokio::time::sleep(10 * SECOND).await;
    let others: Vec<u128> = log.when("other");
    assert_eq!(others[..19], (1..20).map(|i| i * 100).collect::<Vec<_>>());
    assert_eq!(log.when("next"), [2_000]);
    assert!(log.when("own")[0] > 2_000);
}

/// A unit's future dropped while it waits for the gate, for its place and
/// for its answer: the device's next poll goes out, in the next place, and
/// nothing stays booked.
#[tokio::test(start_paused = true)]
async fn a_dropped_unit_leaves_nothing_behind() {
    let device = at(5, 1);
    // For the gate: another request is out until 500.
    let limits = Arc::new(RequestLimits::new(10).with_network_rates(10, []));
    let log = Log::new();
    let out = ask(&limits, &log, &device, "out", ms(500));
    let unit = async {
        let unit = limits.together(&device, SECOND, three(&limits, &log, &device));
        assert!(tokio::time::timeout(ms(150), unit).await.is_err());
    };
    let next = async {
        tokio::time::sleep(ms(50)).await;
        ask(&limits, &log, &device, "poll", ms(10)).await
    };
    let (out, (), next) = tokio::join!(out, unit, next);
    out.unwrap();
    next.unwrap();
    assert_eq!(log.names(), ["out", "poll"]);
    assert_eq!(log.when("poll"), [500], "as the gate came free");

    // For its place: the one before it is at 0.
    let limits = Arc::new(RequestLimits::new(10).with_network_rates(10, []));
    let log = Log::new();
    poll(&limits, &log, at(5, 2), "before".into()).await;
    let unit = async {
        let unit = limits.together(&device, SECOND, three(&limits, &log, &device));
        assert!(tokio::time::timeout(ms(60), unit).await.is_err());
    };
    let next = async {
        tokio::time::sleep(ms(30)).await;
        ask(&limits, &log, &device, "poll", ms(10)).await
    };
    let ((), next) = tokio::join!(unit, next);
    next.unwrap();
    assert_eq!(log.names(), ["before", "poll"]);
    assert_eq!(log.when("poll"), [100], "in the place the unit had");

    // For its answer, and between two requests.
    for (hold, answer) in [(ms(300), SECOND), (ms(300), ms(10))] {
        let limits = Arc::new(RequestLimits::new(10));
        let log = Log::new();
        let unit = async {
            let unit = limits.together(&device, 9 * SECOND, async {
                ask(&limits, &log, &device, "unit", answer).await.unwrap();
                std::future::pending::<()>().await;
            });
            assert!(tokio::time::timeout(hold, unit).await.is_err());
        };
        let next = async {
            tokio::time::sleep(ms(30)).await;
            ask(&limits, &log, &device, "poll", ms(10)).await
        };
        let ((), next) = tokio::join!(unit, next);
        next.unwrap();
        assert_eq!(log.when("poll"), [300], "as the unit was dropped");
    }
}

/// A wait dropped at the global rate gives its network's place back too,
/// though that had come: its request never went.
#[tokio::test(start_paused = true)]
async fn a_wait_dropped_at_the_global_rate_gives_the_networks_place_back() {
    let limits = Arc::new(RequestLimits::new(2).with_network_rates(0, [(5, 1)]));
    let log = Log::new();
    ask(&limits, &log, &at(0, 1), "other", ms(0)).await.unwrap();
    // Its network's place comes at once, the global one at 500.
    let device = at(5, 1);
    let wait = limits.turn(&device);
    assert!(tokio::time::timeout(ms(400), wait).await.is_err());
    ask(&limits, &log, &at(5, 2), "next", ms(0)).await.unwrap();
    assert_eq!(
        log.when("next"),
        [500],
        "not a second after the dropped one"
    );
}

/// Once the longest time is over the next request fails, to another device
/// too, with nothing sent or charged, and the device's polls go on while
/// the future does. A request that is out by then isn't cut off, and one
/// whose place comes too late doesn't wait for it.
#[tokio::test(start_paused = true)]
async fn no_request_begins_after_the_longest_time() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(0, 1);
    let account = Arc::new(Account::new(None));
    let unit = limits.together(&device, SECOND, async {
        ask(&limits, &log, &device, "in time", ms(10))
            .await
            .unwrap();
        tokio::time::sleep(3 * SECOND).await;
        for device in [&device, &at(0, 2)] {
            let late = ask(&limits, &log, device, "late", ms(10)).await;
            assert_eq!(late, Err(TogetherError::TimeOver));
        }
        assert_eq!(
            limits.without_turn(None).await,
            Err(TogetherError::TimeOver)
        );
        assert_eq!(
            limits.without_turn(None).await,
            Err(TogetherError::TimeOver)
        );
        log.put("end");
    });
    let next = async {
        tokio::time::sleep(ms(500)).await;
        poll(&limits, &log, device.clone(), "poll".into()).await;
    };
    tokio::join!(charged(Arc::clone(&account), unit), next);
    assert_eq!(log.when("poll"), [1_000], "at the end of the longest time");
    assert_eq!(log.names(), ["in time", "poll", "end"]);
    assert_eq!(account.requests(), 1);

    let log = Log::new();
    let unit = limits.together(&device, SECOND, async {
        ask(&limits, &log, &device, "out", 2 * SECOND)
            .await
            .unwrap();
        ask(&limits, &log, &device, "late", ms(10)).await
    });
    let next = async {
        tokio::time::sleep(ms(500)).await;
        ask(&limits, &log, &device, "poll", ms(10)).await.unwrap();
    };
    let (late, ()) = tokio::join!(unit, next);
    assert_eq!(late, Err(TogetherError::TimeOver));
    assert_eq!(log.names(), ["out", "poll"]);
    assert_eq!(log.when("poll"), [2_000], "once the one that was out ended");

    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    let unit = limits.together(&device, ms(1_500), async {
        for name in ["one", "two"] {
            ask(&limits, &log, &device, name, ms(10)).await.unwrap();
        }
        let late = ask(&limits, &log, &device, "three", ms(10)).await;
        log.put("refused");
        late
    });
    assert_eq!(unit.await, Err(TogetherError::TimeOver));
    assert_eq!(log.when("refused"), [1_010], "its place would be at 2000");
    ask(&limits, &log, &device, "poll", ms(10)).await.unwrap();
    assert_eq!(log.when("poll"), [2_000], "in that place");
}

/// A renewal, which takes the bare gate, goes before a unit that came
/// after it, and after one that came before.
#[tokio::test(start_paused = true)]
async fn a_renewal_that_waited_goes_first() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(0, 1);
    let renew = async |name: &str, start| {
        tokio::time::sleep(ms(start)).await;
        let permit = limits.gate(&device).acquire_owned().await.unwrap();
        log.put(name);
        tokio::time::sleep(ms(20)).await;
        drop(permit);
    };
    let unit = async {
        tokio::time::sleep(ms(20)).await;
        limits
            .together(&device, 9 * SECOND, three(&limits, &log, &device))
            .await;
    };
    let polls = async {
        ask(&limits, &log, &device, "out", ms(100)).await.unwrap();
        ask(&limits, &log, &device, "poll", ms(10)).await.unwrap();
    };
    tokio::join!(polls, renew("before", 10), unit, renew("after", 30));
    let names = log.names();
    assert_eq!(names[..5], ["out", "before", "read", "write", "back"]);
    assert_eq!(names[5..], ["after", "poll"]);
}

/// A poll that waits at the gate gets it before a unit that came later,
/// gives it back, and goes after the unit; polls that do so keep their
/// order. The request that was out ends first.
#[tokio::test(start_paused = true)]
async fn a_poll_that_gets_the_gate_while_a_unit_waits_gives_it_back() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(0, 1);
    let polls = async {
        for name in ["out", "poll 1", "poll 2", "poll 3"] {
            poll(&limits, &log, device.clone(), name.into()).await;
        }
    };
    let unit = async {
        tokio::time::sleep(ms(10)).await;
        limits
            .together(&device, 9 * SECOND, three(&limits, &log, &device))
            .await;
    };
    tokio::join!(polls, unit);
    tokio::time::sleep(SECOND).await;
    let expected = [
        ("out", 0),
        ("read", 20),
        ("write", 50),
        ("back", 80),
        ("poll 1", 110),
        ("poll 2", 130),
        ("poll 3", 150),
    ];
    assert_eq!(log.all(), expected.map(|(name, at)| (name.to_string(), at)));
}

/// Joined requests of one unit go one after the other.
#[tokio::test(start_paused = true)]
async fn joined_requests_go_one_at_a_time() {
    let limits = RequestLimits::new(0);
    let log = Log::new();
    let device = at(0, 1);
    limits
        .together(&device, 9 * SECOND, async {
            let (a, b, c) = tokio::join!(
                ask(&limits, &log, &device, "a", ms(100)),
                ask(&limits, &log, &device, "b", ms(100)),
                ask(&limits, &log, &device, "c", ms(100)),
            );
            a.unwrap();
            b.unwrap();
            c.unwrap();
        })
        .await;
    let went = log.all().into_iter().map(|(_, at)| at);
    assert_eq!(went.collect::<Vec<_>>(), [0, 100, 200]);
}
