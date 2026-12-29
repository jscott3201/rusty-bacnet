//! What units owe to the others at a rate doesn't grow with the time that
//! units followed one another (#3270): the next unit behind a router goes
//! after a few requests of the others there, and half of the places are the
//! others' still, whatever the size of the units. The clock is paused.

use super::overtaken_tests::{Asks, Lab, of};
use super::path::random_tests::Rng;
use super::queue_random_tests::seeds;
use super::tests::at;
use super::unit_tests::{SECOND, ms};
use super::*;
use crate::watch::test_cases::by_case;

/// Local units one after another from so many callers for `time`, then none.
async fn local_units(limits: &Arc<RequestLimits>, callers: u32, size: u64, time: Duration) {
    let until = Instant::now() + time;
    let callers = (0..callers).map(|caller| {
        let limits = Arc::clone(limits);
        tokio::spawn(async move {
            let device = at(0, 900 + caller);
            while Instant::now() < until {
                let unit = async {
                    for _ in 0..size {
                        let _turn = limits.turn(&device).await?;
                        tokio::time::sleep(ms(50)).await;
                    }
                    Ok::<_, TogetherError>(())
                };
                let unit = limits.together(&device, 3_600 * SECOND, unit);
                unit.await.unwrap();
            }
        })
    });
    for caller in callers.collect::<Vec<_>>() {
        caller.await.unwrap();
    }
}

/// How long a unit behind router 5 waits that comes now.
async fn wait_of_a_unit(limits: &RequestLimits) -> Duration {
    let device = at(5, 900);
    let from = Instant::now();
    let unit = async {
        let _turn = limits.turn(&device).await?;
        Ok::<_, TogetherError>(from.elapsed())
    };
    let unit = limits.together(&device, SECOND, unit);
    let waited = tokio::time::timeout(3_600 * SECOND, unit).await;
    waited.expect("it goes within an hour").unwrap()
}

/// For how many seconds local units ran, and how many requests each made;
/// and the own readers behind router 5, with their answers' milliseconds.
/// The unit that came after them waited for 1.05 times as long as they ran
/// in the first two, and for 901 s in the last.
const RAN: [(u64, u64, u32, u64); 4] = [
    (60, 9, 2, 150),
    (600, 9, 2, 150),
    (600, 9, 4, 120),
    (600, 9, 2, 250),
];

async fn a_unit_goes_soon_after_local_ones((seconds, size, readers, answer): (u64, u64, u32, u64)) {
    let mut lab = Lab::new(RequestLimits::new(10), false);
    lab.add(readers, Asks::Own, (5, 1..readers + 1), answer);
    local_units(&lab.limits, 1, size, Duration::from_secs(seconds)).await;
    let waited = wait_of_a_unit(&lab.limits).await;
    // What one unit took is owed at the most.
    assert!(waited <= size as u32 * ms(answer + 100), "{waited:?}");
}

by_case!(
    a_unit_goes_soon_after_local_ones in RAN:
    after_a_minute,
    after_ten_minutes,
    beside_four_readers,
    beside_slower_readers,
);

/// The same after random bursts: a pile that comes at once, or some callers
/// for a while, of units of any size, beside readers and polls behind the
/// router, at a rate of its network or none. The unit waits for no more
/// requests of the others than the largest unit made.
#[tokio::test(start_paused = true)]
async fn a_unit_goes_soon_after_any_burst() {
    for seed in seeds(0..12) {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let spacing = [0, 250, 500][rng.below(3) as usize];
        let rate = 1_000_u64.checked_div(spacing).unwrap_or(0) as u32;
        let limits = RequestLimits::new(10).with_network_rates(0, [(5, rate)]);
        let mut lab = Lab::new(limits, false);
        let answer = 20 + rng.below(400);
        lab.add(1 + rng.below(4) as u32, Asks::Own, (5, 1..10), answer);
        let polls = rng.below(3) as u32 * 20;
        lab.add(polls, Asks::Polls(5 * SECOND), (5, 100..200), answer);
        let size = 1 + rng.below(30);
        if rng.below(2) == 0 {
            let units = 1 + rng.below(60) as u32;
            lab.all_at_once(units, size, 50).await;
        } else {
            let time = 10 + rng.below(300) as u32;
            let callers = 1 + rng.below(3) as u32;
            local_units(&lab.limits, callers, size, time * SECOND).await;
        }
        let waited = wait_of_a_unit(&lab.limits).await;
        // From one of the others there to the next, and one that is out.
        let next = ms((answer + 100).max(spacing));
        let most = (size as u32 + 1) * next;
        let case = format!("seed {seed}: units of {size}, {answer} ms, {rate} a second");
        assert!(waited <= most, "{case}: {waited:?} of {most:?}");
    }
}

/// Where the others can go at any time they have half of the places beside
/// units of any size, here behind a router.
#[tokio::test(start_paused = true)]
async fn the_others_behind_a_router_have_half_beside_units_of_any_size() {
    for size in [3, 9, 30, 100] {
        let mut lab = Lab::new(RequestLimits::new(10), false);
        lab.add(1, Asks::Units(size), (0, 900..901), 50);
        let others = lab.add(2, Asks::Own, (5, 1..3), 50);
        tokio::time::sleep(600 * SECOND).await;
        let (_, times) = of(&others);
        // Each of the two a quarter of 6,000, less a last unit's.
        assert!(times >= 1_450, "units of {size}: {times}");
    }
}
