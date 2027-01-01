//! Units have at most half of the places at a rate while others wait
//! (#3270): how old polled values get beside many units, whether each unit
//! goes at all, and what is owed to whom. The clock is paused, so every
//! instant is exact.

use std::collections::BTreeMap;

use tokio::task::JoinSet;

use super::tests::at;
use super::unit_tests::{Log, SECOND, ask, ms, poll};
use super::*;
use crate::watch::test_cases::by_case;

/// When each polled device answered.
#[derive(Clone, Default)]
pub(super) struct Answers(Arc<Mutex<BTreeMap<DeviceAddress, Vec<Instant>>>>);

impl Answers {
    /// Each of `devices` polled from now on, `every` so often and not before
    /// the last poll was answered, `answer` after it went.
    pub(super) async fn of(
        limits: &Arc<RequestLimits>,
        devices: impl IntoIterator<Item = DeviceAddress>,
        (every, answer): (Duration, Duration),
    ) -> Self {
        let answers = Self::default();
        for (i, device) in devices.into_iter().enumerate() {
            answers
                .0
                .locked()
                .insert(device.clone(), vec![Instant::now()]);
            let (limits, answers) = (Arc::clone(limits), answers.clone());
            let log = Log::new();
            tokio::spawn(async move {
                tokio::time::sleep(ms(i as u64 * 7)).await;
                loop {
                    let next = Instant::now() + every;
                    ask(&limits, &log, &device, "poll", answer).await.unwrap();
                    let now = Instant::now();
                    answers.0.locked().get_mut(&device).unwrap().push(now);
                    tokio::time::sleep_until(next).await;
                }
            });
        }
        tokio::task::yield_now().await;
        answers
    }

    /// The longest time between two answers of a device, or since its last.
    pub(super) fn oldest(&self) -> Duration {
        let now = Instant::now();
        let all = self.0.locked();
        let ages = all.values().flat_map(|times| {
            let next = times[1..].iter().chain([&now]);
            times.iter().zip(next).map(|(one, next)| *next - *one)
        });
        ages.max().unwrap()
    }
}

/// `requests` to `device` one after another, each answered after `answer`.
pub(super) async fn row(
    limits: &RequestLimits,
    log: &Log,
    device: &DeviceAddress,
    requests: u32,
    answer: Duration,
) -> Result<(), TogetherError> {
    for _ in 0..requests {
        ask(limits, log, device, "unit", answer).await?;
    }
    Ok(())
}

/// How the units of a case come, at 10 a second beside 40 devices polled
/// every five seconds.
struct Units {
    count: u32,
    requests: u32,
    at_once: bool,
    pause: Duration,
    answer: Duration,
    /// Of the first unit; the polled ones are 1 to 40.
    device: u32,
}

const UNITS: Units = Units {
    count: 50,
    requests: 3,
    at_once: false,
    pause: Duration::ZERO,
    answer: Duration::from_millis(50),
    device: 101,
};

/// The cases of `units`, each for the global rate and for a network's.
/// How old a polled value got, and how long all units took.
async fn beside_polls(units: &Units, of_network: bool) -> (Duration, Duration) {
    let limits = Arc::new(match of_network {
        false => RequestLimits::new(10),
        true => RequestLimits::new(0).with_network_rates(10, []),
    });
    let polled = (1..=40).map(|device| at(0, device));
    let answers = Answers::of(&limits, polled, (5 * SECOND, ms(50))).await;
    // The polls have settled in.
    tokio::time::sleep(10 * SECOND).await;
    let log = Log::new();
    let mut all = JoinSet::new();
    for i in 0..units.count {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        let (device, requests, answer) = (at(0, units.device + i), units.requests, units.answer);
        all.spawn(async move {
            let row = row(&limits, &log, &device, requests, answer);
            limits.together(&device, 12 * SECOND, row).await
        });
        if !units.at_once {
            while let Some(ended) = all.join_next().await {
                ended.unwrap().unwrap();
            }
            tokio::time::sleep(units.pause).await;
        }
    }
    while let Some(ended) = all.join_next().await {
        ended
            .unwrap()
            .expect("no unit is refused for its longest time");
    }
    let took = log.elapsed();
    tokio::time::sleep(10 * SECOND).await;
    let requests = (units.count * units.requests) as usize;
    assert_eq!(log.names().len(), requests);
    (answers.oldest(), took)
}

/// The first table of the issue, 100 units of nine in a row, and many at
/// once, to other devices than the polled ones and to those too.
async fn polled_values_stay_young_beside_many_units((at_once, of_network): (bool, bool)) {
    let cases = [
        Units { count: 10, ..UNITS },
        Units { count: 30, ..UNITS },
        UNITS,
        Units {
            count: 100,
            ..UNITS
        },
        Units {
            pause: ms(300),
            ..UNITS
        },
        Units {
            answer: ms(150),
            ..UNITS
        },
        Units {
            count: 100,
            requests: 9,
            ..UNITS
        },
        Units {
            at_once: true,
            ..UNITS
        },
        Units {
            at_once: true,
            count: 100,
            ..UNITS
        },
        Units {
            at_once: true,
            requests: 9,
            ..UNITS
        },
        Units {
            at_once: true,
            device: 1,
            ..UNITS
        },
        Units {
            at_once: true,
            device: 1,
            count: 100,
            ..UNITS
        },
    ];
    let cases = cases.iter().enumerate();
    for (i, units) in cases.filter(|(_, units)| units.at_once == at_once) {
        let (oldest, took) = beside_polls(units, of_network).await;
        let case = format!("case {i}, {of_network}: {oldest:?}, units {took:?}");
        assert!(oldest <= 10 * SECOND, "{case}");
        // The polls need 8 of the 10 places a second, the units have the
        // other two and up to half.
        let places = units.count * units.requests;
        assert!(took <= places * ms(225) + 2 * SECOND, "{case}");
    }
}

/// If the units come at once, and if the rate is a network's.
const MANY_UNITS: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];

by_case!(
    polled_values_stay_young_beside_many_units in MANY_UNITS:
    in_a_row,
    at_once,
    in_a_row_at_a_networks_rate,
    at_once_at_a_networks_rate,
);

/// Of `names`, how many of each came in a row.
fn rows(names: &[String]) -> Vec<(&str, usize)> {
    let mut rows: Vec<(&str, usize)> = Vec::new();
    for name in names {
        match rows.last_mut() {
            Some((last, count)) if *last == name => *count += 1,
            _ => rows.push((name, 1)),
        }
    }
    rows
}

/// The only other request that waits is on the network that the next unit
/// keeps free. One of a unit's elsewhere goes on place after place: as the
/// ninth goes the other one all the same.
#[tokio::test(start_paused = true)]
async fn one_goes_between_from_a_network_that_a_unit_keeps() {
    let limits = Arc::new(RequestLimits::new(10).with_network_rates(0, [(6, 5)]));
    let log = Log::new();
    let long = async {
        let device = at(0, 1);
        let all = row(&limits, &log, &device, 20, ms(20));
        limits.together(&device, 60 * SECOND, all).await
    };
    let others = async {
        tokio::time::sleep(ms(50)).await;
        poll(&limits, &log, at(6, 1), "poll".into()).await;
        let device = at(6, 2);
        let one = ask(&limits, &log, &device, "next", ms(20));
        limits.together(&device, SECOND, one).await
    };
    let (long, others) = tokio::join!(long, others);
    long.and(others).unwrap();
    // Nobody waited as the first went, and eight since.
    assert_eq!(log.when("poll"), [900]);
    assert_eq!(log.when("next"), [2_100]);
}

/// The paths of two units are busy as a younger one begins and goes on. Both
/// keep their networks from then on, not only the one that is next: what the
/// younger one owes goes to those on the local network first, though one
/// behind a router came before them.
#[tokio::test(start_paused = true)]
async fn an_overtaken_unit_keeps_its_network_too() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let mut all = JoinSet::new();
    for network in [5, 6] {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        all.spawn(async move {
            let out = ms(950 - 100 * (u64::from(network) - 5));
            ask(&limits, &log, &at(network, 1), "out", out).await?;
            Ok(())
        });
    }
    tokio::time::sleep(ms(150)).await;
    for (network, requests) in [(5, 1), (6, 1), (0, 8)] {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        all.spawn(async move {
            let device = at(network, 2);
            let unit = row(&limits, &log, &device, requests, ms(20));
            limits.together(&device, 60 * SECOND, unit).await
        });
        tokio::time::sleep(ms(10)).await;
    }
    tokio::time::sleep(ms(50)).await;
    poll(&limits, &log, at(6, 3), "behind a router".into()).await;
    for device in 11..=13 {
        poll(&limits, &log, at(0, device), "local".into()).await;
    }
    while let Some(ended) = all.join_next().await {
        ended.unwrap().unwrap();
    }
    assert_eq!(log.when("local"), [1_000, 1_100, 1_200]);
    let behind = log.when("behind a router");
    assert!(behind[0] > 1_200, "{behind:?}");
}

/// A unit of six is owed for with six places, and the first of the others is
/// out for a second or longer: the next unit goes after that one, though five
/// places are owed still, at the global rate or at the network's own. After a
/// quick one it waits for all of these, and until the others had the path for as
/// long as the unit.
#[tokio::test(start_paused = true)]
async fn a_unit_goes_after_a_long_request_whatever_is_owed() {
    for limits in [
        || RequestLimits::new(10),
        || RequestLimits::new(0).with_network_rates(10, []),
    ] {
        for (out, others) in [(20, 10), (1_500, 1)] {
            let limits = Arc::new(limits());
            let log = Log::new();
            let (device, silent, other) = (at(5, 1), at(5, 10), at(5, 2));
            let first = async {
                row(&limits, &log, &device, 1, ms(80)).await?;
                row(&limits, &log, &device, 6, ms(20)).await
            };
            let first = limits.together(&device, 60 * SECOND, first);
            let rest = async {
                tokio::time::sleep(ms(50)).await;
                let slow = ask(&limits, &log, &silent, "poll", ms(out));
                let quick = async {
                    for device in 11..=20 {
                        poll(&limits, &log, at(5, device), "poll".into()).await;
                    }
                    let next = ask(&limits, &log, &other, "next", ms(20));
                    limits.together(&other, SECOND, next).await
                };
                let (slow, quick) = tokio::join!(slow, quick);
                slow.and(quick)
            };
            let (first, rest) = tokio::join!(first, rest);
            first.and(rest).unwrap();
            let names = log.names();
            let next = names.iter().position(|name| name == "next").unwrap();
            let before = names[..next].iter().filter(|name| *name == "poll");
            assert_eq!(before.count(), others, "{out}: {names:?}");
        }
    }
}

/// Units that have begun have eight places in a row, all together, and then
/// one other request goes: one unit of 100 requests, and seven of nine that
/// have all begun. On the local network a rate of its own does the same.
#[tokio::test(start_paused = true)]
async fn one_other_goes_after_eight_places_of_units() {
    for of_network in [false, true] {
        for (units, requests) in [(1, 100), (7, 9)] {
            let limits = Arc::new(match of_network {
                false => RequestLimits::new(10),
                true => RequestLimits::new(0).with_network_rates(10, []),
            });
            let log = Log::new();
            let mut all = JoinSet::new();
            for unit in 0..units {
                let (limits, log) = (Arc::clone(&limits), log.clone());
                all.spawn(async move {
                    let device = at(0, 101 + unit);
                    let unit = async {
                        // Long enough for the others to begin.
                        let first = ms(100 * u64::from(units) - 20);
                        row(&limits, &log, &device, 1, first).await?;
                        row(&limits, &log, &device, requests - 1, ms(20)).await
                    };
                    limits.together(&device, 60 * SECOND, unit).await
                });
            }
            // The first request of each has gone.
            tokio::time::sleep(ms(100 * u64::from(units) - 50)).await;
            let begun = log.names().len();
            for device in 1..=50 {
                poll(&limits, &log, at(0, device), "poll".into()).await;
            }
            while let Some(ended) = all.join_next().await {
                ended.unwrap().unwrap();
            }
            let names = log.names();
            let case = format!("{of_network} {units}: {names:?}");
            let mut rows = rows(&names);
            let (last, _) = rows.pop().unwrap();
            assert_eq!(last, "unit", "{case}");
            // Nobody waited as each began.
            assert_eq!(begun, units as usize);
            assert_eq!(rows.remove(0), ("unit", begun + 8), "{case}");
            assert!(
                rows.iter()
                    .all(|row| [("unit", 8), ("poll", 1)].contains(row)),
                "{case}"
            );
            let since = log.all().split_off(begun);
            let spaced = since.windows(2).all(|two| two[1].1 - two[0].1 == 100);
            assert!(spaced, "no place stays empty: {case}");
        }
    }
}

/// While nothing else waits, nothing is owed: units have every place, at the
/// global rate and at a network's.
#[tokio::test(start_paused = true)]
async fn units_alone_use_the_whole_rate() {
    for of_network in [false, true] {
        let limits = Arc::new(match of_network {
            false => RequestLimits::new(10),
            true => RequestLimits::new(0).with_network_rates(10, []),
        });
        let log = Log::new();
        for unit in 0..40 {
            let device = at(0, 101 + unit);
            let row = row(&limits, &log, &device, 3, ms(50));
            limits.together(&device, 9 * SECOND, row).await.unwrap();
        }
        let times = log.when("unit");
        let expected: Vec<_> = (0..120).map(|place| place * 100).collect();
        assert_eq!(times, expected, "{of_network}");
    }
}

/// Requests wait for a slow network's next place, and nothing else does:
/// they could not go anyway, so nothing is owed, and units elsewhere have
/// every other place.
#[tokio::test(start_paused = true)]
async fn units_use_the_places_that_a_slow_network_cant() {
    let limits = Arc::new(RequestLimits::new(10).with_network_rates(0, [(5, 1)]));
    let log = Log::new();
    for device in 1..=30 {
        poll(&limits, &log, at(5, device), "slow".into()).await;
    }
    for unit in 0..60 {
        let device = at(0, 101 + unit);
        let row = row(&limits, &log, &device, 3, ms(50));
        limits.together(&device, 9 * SECOND, row).await.unwrap();
    }
    let times: Vec<_> = log.all().iter().map(|&(_, at)| at).collect();
    let expected: Vec<_> = (0..times.len() as u128).map(|place| place * 100).collect();
    assert_eq!(times, expected, "no place stays empty");
    assert!(log.when("unit").len() == 180);
    let slow = log.when("slow");
    assert!(
        slow.windows(2).all(|two| two[1] - two[0] <= 1_300),
        "{slow:?}"
    );
}

/// A device is read without a pause and a unit for it waits behind 20
/// others: once its turn has come it goes after the request that is out, and
/// claims the device a second later if none ended until then.
#[tokio::test(start_paused = true)]
async fn a_unit_for_a_busy_device_goes_after_the_request_that_is_out() {
    for read in [300, 700, 3_000] {
        let limits = Arc::new(RequestLimits::new(10));
        let log = Log::new();
        let device = at(0, 1);
        for _ in 0..3 {
            let (limits, log, device) = (Arc::clone(&limits), log.clone(), device.clone());
            tokio::spawn(async move {
                loop {
                    ask(&limits, &log, &device, "read", ms(read)).await.unwrap();
                }
            });
        }
        tokio::task::yield_now().await;
        let mut others = JoinSet::new();
        for unit in 0..20 {
            let (limits, log) = (Arc::clone(&limits), log.clone());
            others.spawn(async move {
                let device = at(0, 101 + unit);
                let other = ask(&limits, &log, &device, "other", ms(20));
                limits.together(&device, SECOND, other).await.unwrap();
            });
        }
        tokio::task::yield_now().await;
        let ours = ask(&limits, &log, &device, "unit", ms(20));
        limits.together(&device, SECOND, ours).await.unwrap();
        let others = *log.when("other").last().unwrap();
        let unit = log.when("unit")[0];
        // What is out as the claim is made, and the place that comes next.
        let latest = others + 1_000 + u128::from(read) + 200;
        let case = format!("{read}: others until {others}, the unit at {unit}");
        assert!(unit > others && unit <= latest, "{case}");
        let reads = log.when("read").len();
        assert!(
            reads >= others as usize / 2 / read as usize,
            "{case}: {reads}"
        );
    }
}

/// A unit of `requests` to `device` on a task of its own, in line before this
/// returns.
async fn unit(limits: &Arc<RequestLimits>, log: &Log, device: u32, requests: u32) {
    let (limits, log) = (Arc::clone(limits), log.clone());
    tokio::spawn(async move {
        let device = at(0, device);
        let row = row(&limits, &log, &device, requests, ms(20));
        limits.together(&device, 60 * SECOND, row).await.unwrap();
    });
    tokio::task::yield_now().await;
}

/// Someone waits as a unit takes a place, but could not go: nothing is owed
/// for that place, and what was owed before it still is.
#[tokio::test(start_paused = true)]
async fn what_is_owed_stays_while_others_wait_and_cant_go() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        tokio::spawn(async move {
            ask(&limits, &log, &at(5, 1), "out", SECOND).await.unwrap();
        });
    }
    tokio::time::sleep(ms(10)).await;
    poll(&limits, &log, at(5, 2), "behind it".into()).await;
    poll(&limits, &log, at(0, 1), "first poll".into()).await;
    // Three places before that poll, which pays one.
    unit(&limits, &log, 101, 3).await;
    tokio::time::sleep(ms(400)).await;
    assert_eq!(log.when("first poll"), [400]);
    unit(&limits, &log, 102, 1).await;
    tokio::time::sleep(ms(100)).await;
    // Two are owed still.
    unit(&limits, &log, 103, 1).await;
    for device in 2..=4 {
        poll(&limits, &log, at(0, device), "poll".into()).await;
    }
    tokio::time::sleep(SECOND).await;
    assert_eq!(log.when("unit"), [100, 200, 300, 500, 800]);
    assert_eq!(log.when("poll"), [600, 700, 900]);
}

/// One waits for its slow network's next place only: it could not go in
/// place of a unit's requests, so these owe nothing, and the next unit goes
/// ahead of a poll.
#[tokio::test(start_paused = true)]
async fn nothing_is_owed_to_one_whose_network_has_no_place() {
    let limits = Arc::new(RequestLimits::new(10).with_network_rates(0, [(6, 1)]));
    let log = Log::new();
    for device in 1..=2 {
        poll(&limits, &log, at(6, device), "slow".into()).await;
    }
    unit(&limits, &log, 101, 5).await;
    tokio::time::sleep(ms(510)).await;
    poll(&limits, &log, at(0, 1), "poll".into()).await;
    unit(&limits, &log, 102, 1).await;
    tokio::time::sleep(SECOND).await;
    assert_eq!(log.when("slow"), [0, 1_000]);
    assert_eq!(log.when("unit"), [100, 200, 300, 400, 500, 600]);
    assert_eq!(log.when("poll"), [700]);
}

/// A place came and nobody waited for it: nothing is owed from then on, at
/// the global rate and at a network's.
#[tokio::test(start_paused = true)]
async fn nothing_is_owed_once_a_place_came_and_nobody_waited() {
    for of_network in [false, true] {
        let limits = Arc::new(match of_network {
            false => RequestLimits::new(10),
            true => RequestLimits::new(0).with_network_rates(10, []),
        });
        let log = Log::new();
        poll(&limits, &log, at(0, 1), "poll".into()).await;
        poll(&limits, &log, at(0, 2), "poll".into()).await;
        // Five places before the second poll, which pays one.
        unit(&limits, &log, 101, 5).await;
        tokio::time::sleep(ms(1_010)).await;
        assert_eq!(log.when("poll"), [0, 600], "{of_network}");
        for device in 3..=4 {
            poll(&limits, &log, at(0, device), "poll".into()).await;
        }
        unit(&limits, &log, 102, 1).await;
        tokio::time::sleep(SECOND).await;
        let units = log.when("unit");
        assert_eq!(units, [100, 200, 300, 400, 500, 1_110], "{of_network}");
        assert_eq!(log.when("poll"), [0, 600, 1_010, 1_210], "{of_network}");
    }
}

/// A unit behind a router was overtaken, and the path is busy: at places that
/// are owed, requests there that take no turn go, and it goes once the path
/// is free.
#[tokio::test(start_paused = true)]
async fn an_overtaken_unit_takes_no_place_while_its_path_is_busy() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let mut all = JoinSet::new();
    let behind = |device, answer, name: &'static str| {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        async move {
            let device = at(5, device);
            let one = ask(&limits, &log, &device, name, answer);
            match name {
                "out" => one.await.unwrap(),
                _ => limits.together(&device, SECOND, one).await.unwrap(),
            }
        }
    };
    all.spawn(behind(1, 2 * SECOND, "out"));
    tokio::time::sleep(ms(10)).await;
    all.spawn(behind(2, ms(20), "behind"));
    tokio::task::yield_now().await;
    for _ in 0..6 {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        all.spawn(async move {
            limits.without_turn(Some(5)).await.unwrap();
            log.put("no turn");
        });
    }
    tokio::task::yield_now().await;
    unit(&limits, &log, 101, 3).await;
    while let Some(ended) = all.join_next().await {
        ended.unwrap();
    }
    assert_eq!(log.when("unit"), [100, 200, 300]);
    assert_eq!(log.when("no turn"), [400, 500, 600, 700, 800, 900]);
    assert_eq!(log.when("behind"), [2_000]);
}

/// A unit's device was busy as its turn came, and a younger unit went on the
/// local network, at the global rate alone. The older one goes once nothing
/// is owed for the younger, and not at a place that is.
#[tokio::test(start_paused = true)]
async fn a_local_unit_waits_until_nothing_is_owed_though_overtaken() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        tokio::spawn(async move {
            ask(&limits, &log, &at(0, 101), "out", ms(350))
                .await
                .unwrap();
        });
    }
    tokio::time::sleep(ms(10)).await;
    for device in 1..=10 {
        poll(&limits, &log, at(0, device), "poll".into()).await;
    }
    unit(&limits, &log, 101, 1).await;
    unit(&limits, &log, 102, 4).await;
    tokio::time::sleep(2 * SECOND).await;
    assert_eq!(log.when("unit"), [100, 200, 300, 400, 900]);
}
