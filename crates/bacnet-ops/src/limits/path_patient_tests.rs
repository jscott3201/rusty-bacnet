//! A watch hub's request for what may not answer, to a device that the
//! application reads too (#3188): it waits for the path without the device's
//! gate at first, and with it once its own wait is over. So it goes in the
//! end, however much is read there.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use super::super::unit_tests::{SECOND, ms};
use super::super::*;
use super::doubt_tests::{DOUBT, SILENT};
use super::tests::{nothing_left, there};
use crate::watch::test_cases::by_case;

/// The application's tasks, and a hub's, until they are stopped.
struct Tasks {
    all: Vec<tokio::task::JoinHandle<()>>,
    /// The longest that an own request to device 1 waited for its turn.
    longest: Arc<Mutex<Duration>>,
    /// How often a hub's request to one of its silent devices went.
    asked: Arc<AtomicU32>,
}

impl Tasks {
    /// `same` tasks that read device 1 and `others` that read one of their
    /// own, each without a pause and 100 ms a read, and a hub that asks
    /// `silent` devices again and again, each of which leaves it unanswered
    /// for a second.
    fn start(limits: &Arc<RequestLimits>, same: u32, others: u32, silent: u32) -> Self {
        let longest = Arc::<Mutex<Duration>>::default();
        let asked = Arc::<AtomicU32>::default();
        let reads = (0..same + others).map(|i| {
            let (limits, longest) = (Arc::clone(limits), Arc::clone(&longest));
            let device = there(if i < same { 1 } else { 10 + i });
            tokio::spawn(async move {
                loop {
                    let from = Instant::now();
                    let turn = limits.turn(&device).await.unwrap();
                    if i < same {
                        let mut longest = longest.lock().unwrap();
                        *longest = longest.max(from.elapsed());
                    }
                    tokio::time::sleep(ms(100)).await;
                    drop(turn);
                }
            })
        });
        let asks = (0..silent).map(|i| {
            let (limits, asked) = (Arc::clone(limits), Arc::clone(&asked));
            tokio::spawn(async move {
                loop {
                    let turn = limits.hub_turn(&there(30 + i), SILENT).await.unwrap();
                    asked.fetch_add(1, Ordering::Relaxed);
                    tokio::time::sleep(SECOND).await;
                    drop(turn);
                }
            })
        });
        let all = reads.chain(asks).collect();
        Self {
            all,
            longest,
            asked,
        }
    }

    async fn stop(self) {
        for task in self.all {
            task.abort();
            let _ = task.await;
        }
    }
}

/// An application reads a device without a pause, by one to three tasks, and
/// up to four others there. What a hub asks that device goes all the same: at
/// once if nothing silent was asked before, and otherwise after the silent
/// ones that came first, each a second long with a wait three times as long
/// behind it. The device's own readers wait for one such ask on the path and
/// for that to their device, and for each other. All of those asks stay
/// within a quarter of the path's time.
async fn one_goes_though_the_application_reads_the_device(silent: u32) {
    for (rate, same, others) in grid() {
        for asks in [DOUBT, SILENT] {
            let what = format!("{silent} silent, rate {rate}, {same} and {others}: {asks:?}");
            let limits = Arc::new(RequestLimits::new(rate));
            let tasks = Tasks::start(&limits, same, others, silent);
            tokio::time::sleep(SECOND).await;
            let (device, start) = (there(1), Instant::now());
            let mut out = Duration::ZERO;
            for _ in 0..20 {
                let from = Instant::now();
                let turn = limits.hub_turn(&device, asks).await.unwrap();
                let waited = from.elapsed();
                let most = (silent + 2) * 4 * SECOND;
                assert!(waited <= most, "{what}: {waited:?}");
                tokio::time::sleep(SECOND).await;
                drop(turn);
                out += SECOND;
            }
            out += SECOND * tasks.asked.load(Ordering::Relaxed);
            let share = out.as_secs_f32() / start.elapsed().as_secs_f32();
            // One in doubt may use a path that is free otherwise for longer.
            assert!(
                share <= 0.26 || (others, asks.to) == (0, Whom::InDoubt),
                "{what}: {share}"
            );
            let longest = *tasks.longest.lock().unwrap();
            assert!(longest <= 3 * SECOND, "{what}: {longest:?}");
            tasks.stop().await;
            nothing_left(&limits);
        }
    }
}

/// How many silent devices.
const ASKED: [u32; 3] = [0, 1, 4];

by_case!(one_goes_though_the_application_reads_the_device in ASKED: none, one, four);

/// Which rate, and how many tasks read the device asked and others.
fn grid() -> impl Iterator<Item = (u32, u32, u32)> {
    [0, 10].into_iter().flat_map(|rate| {
        (1..=3).flat_map(move |same| (0..=4).map(move |others| (rate, same, others)))
    })
}

/// One in doubt may go before its wait is over, as nobody uses the path, but
/// a unit has the device's gate between its requests until after that. So it
/// waits for the gate past the end of the wait. It has the watches' turn as
/// it gets the gate, and one to a silent device goes a wait after it.
#[tokio::test(start_paused = true)]
async fn one_that_waits_for_the_gate_has_its_turn_as_its_wait_ends() {
    let limits = Arc::new(RequestLimits::new(0));
    let start = Instant::now();
    let silent = |device: u32| {
        let limits = Arc::clone(&limits);
        tokio::spawn(async move {
            let turn = limits.hub_turn(&there(device), SILENT).await.unwrap();
            let went = start.elapsed();
            tokio::time::sleep(SECOND).await;
            drop(turn);
            went
        })
    };
    let first = silent(30);
    assert_eq!(first.await.unwrap(), Duration::ZERO);
    let unit = {
        let limits = Arc::clone(&limits);
        tokio::spawn(async move {
            let unit = async {
                drop(limits.turn(&there(1)).await.unwrap());
                tokio::time::sleep_until(start + ms(4500)).await;
            };
            limits.together(&there(1), 9 * SECOND, unit).await;
        })
    };
    tokio::time::sleep(ms(100)).await;
    let asked = {
        let limits = Arc::clone(&limits);
        tokio::spawn(async move {
            let turn = limits.hub_turn(&there(1), DOUBT).await.unwrap();
            let went = start.elapsed();
            tokio::time::sleep(SECOND).await;
            drop(turn);
            went
        })
    };
    tokio::time::sleep(ms(100)).await;
    let second = silent(31);
    tokio::time::sleep_until(start + ms(4200)).await;
    let reads = Tasks::start(&limits, 0, 2, 0);
    let went = asked.await.unwrap();
    assert!((ms(4500)..=ms(4700)).contains(&went), "{went:?}");
    let after = second.await.unwrap() - went;
    assert!((4 * SECOND..=ms(4200)).contains(&after), "{after:?}");
    unit.await.unwrap();
    reads.stop().await;
    nothing_left(&limits);
}
