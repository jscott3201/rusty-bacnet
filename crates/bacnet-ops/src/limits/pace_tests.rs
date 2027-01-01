//! Both rates hold at the moment a request goes (#3237), and no place stays
//! empty while one that may go waits. The clock is paused, so every instant
//! is exact.

use super::share_tests::row;
use super::tests::at;
use super::unit_tests::{Log, SECOND, ms, poll};
use super::*;

/// Two networks of two requests a second each beside a global rate of 10.
const SLOW: [u16; 2] = [5, 6];

fn limits() -> Arc<RequestLimits> {
    let slow = SLOW.map(|network| (network, 2));
    Arc::new(RequestLimits::new(10).with_network_rates(0, slow))
}

/// `count` requests to devices of their own on `network`, all queued before
/// this returns.
async fn many(limits: &Arc<RequestLimits>, log: &Log, network: u16, count: u32) {
    for device in 1..=count {
        let name = network.to_string();
        poll(limits, log, at(network, device), name).await;
    }
}

/// The time between two that follow each other, at least.
fn closest(times: &[u128]) -> u128 {
    let between = times.windows(2).map(|two| two[1] - two[0]);
    between.min().unwrap_or(u128::MAX)
}

/// When all went, which is at the global rate at the most.
fn all_places(log: &Log) -> Vec<u128> {
    let all: Vec<_> = log.all().into_iter().map(|(_, at)| at).collect();
    assert!(closest(&all) >= 100, "the global rate: {all:?}");
    all
}

/// The table of the issue: requests to a slow network come after 0, 20, 40
/// and 50 to others that wait for the global rate.
#[tokio::test(start_paused = true)]
async fn a_slow_network_keeps_its_rate_behind_many_others() {
    for before in [0, 20, 40, 50] {
        let (limits, log) = (limits(), Log::new());
        many(&limits, &log, 0, before).await;
        many(&limits, &log, 5, 4).await;
        tokio::time::sleep(20 * SECOND).await;
        let slow = log.when("5");
        let all = all_places(&log);
        let case = format!("{before}: {slow:?} of {all:?}");
        assert_eq!(slow.len(), 4, "{case}");
        assert!(closest(&slow) >= 500, "{case}");
        // The first one's turn comes after the others: no place is empty.
        let first = u128::from(before) * 100;
        assert_eq!(slow[0], first, "{case}");
        assert_eq!(slow[3], first + 1_500, "{case}");
        let until = all.iter().take_while(|at| **at <= first);
        assert_eq!(until.count(), before as usize + 1, "{case}");
    }
}

/// Requests to a slow network came first, and those that wait for it hold up
/// nobody: the others use every place between.
#[tokio::test(start_paused = true)]
async fn others_use_the_places_between_a_slow_networks() {
    let (limits, log) = (limits(), Log::new());
    many(&limits, &log, 5, 10).await;
    many(&limits, &log, 0, 50).await;
    tokio::time::sleep(20 * SECOND).await;
    let slow = log.when("5");
    let expected: Vec<_> = (0..10).map(|i| i * 500).collect();
    assert_eq!(slow, expected);
    let expected: Vec<_> = (0..60).map(|place| place * 100).collect();
    assert_eq!(all_places(&log), expected, "one each, none empty");
}

/// Two slow networks keep a rate each, also behind others, and neither waits
/// for the other.
#[tokio::test(start_paused = true)]
async fn two_slow_networks_keep_a_rate_each() {
    for before in [0, 20, 50] {
        let (limits, log) = (limits(), Log::new());
        many(&limits, &log, 0, before).await;
        for network in SLOW {
            many(&limits, &log, network, 6).await;
        }
        tokio::time::sleep(20 * SECOND).await;
        let first = u128::from(before) * 100;
        all_places(&log);
        for (i, network) in SLOW.into_iter().enumerate() {
            let slow = log.when(&network.to_string());
            let first = first + 100 * i as u128;
            let expected: Vec<_> = (0..6).map(|i| first + i * 500).collect();
            assert_eq!(slow, expected, "{before}: {network}");
        }
    }
}

/// A unit on a slow network keeps that rate too, while 50 polls wait there
/// and elsewhere: it has the network's next places, one after another.
#[tokio::test(start_paused = true)]
async fn a_unit_on_a_slow_network_keeps_its_rate() {
    let (limits, log) = (limits(), Log::new());
    many(&limits, &log, 5, 25).await;
    many(&limits, &log, 0, 25).await;
    let device = at(5, 100);
    let unit = row(&limits, &log, &device, 3, ms(50));
    limits.together(&device, 9 * SECOND, unit).await.unwrap();
    assert_eq!(log.when("unit"), [500, 1_000, 1_500]);
    tokio::time::sleep(20 * SECOND).await;
    let times = log.all().into_iter();
    let of_5 = times.filter(|(name, _)| name != "0").map(|(_, at)| at);
    let of_5: Vec<_> = of_5.collect();
    assert_eq!(of_5.len(), 28);
    assert!(closest(&of_5) >= 500, "{of_5:?}");
    all_places(&log);
}

/// An overlay set, replaced or cleared between two requests, for a network's
/// rate and for the global one: the second goes the spacing then in force
/// after the last that went, whether it has waited since before the change
/// or not.
#[tokio::test(start_paused = true)]
async fn an_overlay_changes_the_spacing_and_forgets_no_request() {
    // The rate from the start, those from 100 and 200 ms on, 0 for no
    // overlay, and when the second and the third request go.
    let cases = [
        ([0, 2, 2], [500, 1_000]),
        ([2, 4, 4], [250, 500]),
        ([4, 2, 2], [500, 1_000]),
        ([2, 1, 1], [1_000, 2_000]),
        ([2, 0, 0], [200, 200]),
        ([2, 0, 2], [500, 1_000]),
        ([2, 2, 2], [500, 1_000]),
    ];
    for ([start, then, last], expected) in cases {
        for (of_network, waits) in [(true, false), (true, true), (false, false), (false, true)] {
            let limits = Arc::new(RequestLimits::new(0));
            let set = |rate| {
                let overlay = match of_network {
                    true => Overlay {
                        global: 0,
                        network: 0,
                        rates: vec![(0, rate)],
                    },
                    false => Overlay {
                        global: rate,
                        network: 0,
                        rates: vec![],
                    },
                };
                limits.set_overlay((rate > 0).then_some(&overlay));
            };
            let log = Log::new();
            set(start);
            many(&limits, &log, 0, 1).await;
            // Where there is no rate, one that came would go at once.
            let waits = waits && start > 0;
            if waits && then > 0 {
                many(&limits, &log, 0, 3).await;
            }
            for rate in [then, last] {
                tokio::time::sleep(ms(100)).await;
                set(rate);
            }
            if !(waits && then > 0) {
                many(&limits, &log, 0, 3).await;
            }
            tokio::time::sleep(9 * SECOND).await;
            let times = log.when("0");
            let case = format!("{start} {then} {last}, {of_network} {waits}: {times:?}");
            assert_eq!(times[1..3], expected, "{case}");
        }
    }
}
