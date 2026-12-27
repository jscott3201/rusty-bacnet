//! The starts of points that never answer, ahead of others that do: they
//! don't hold up the polls, and the others start as soon as that allows.

use std::collections::BTreeSet;
use std::ops::RangeInclusive;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::time::Instant;

use super::super::hub::{Lease, WatchOptions};
use super::super::test_lab::{Lost, ai, settle};
use super::{
    Case, EVERY, REQUESTS, TICK, is_live, is_unreachable, live, polling, unanswered, wait,
};

/// The client's defaults: a timeout of 6 s, and three retries.
const DEFAULTS: (u64, u8) = REQUESTS[2];

/// A poll interval much longer than any start.
const SELDOM: Duration = Duration::from_secs(300);

/// A watch start.
struct Start {
    case: Case,
    leases: Vec<Lease>,
    /// The points that never answer.
    silent: RangeInclusive<u32>,
}

impl Start {
    /// `points` points polled `every` so often, those of `silent` never
    /// answering, on a device the client never heard.
    async fn new(
        points: u32,
        silent: RangeInclusive<u32>,
        every: Duration,
        requests: (u64, u8),
    ) -> Self {
        let options = WatchOptions {
            poll_every: every,
            ..polling()
        };
        let case = Case::start(points, options, requests).await;
        case.lab.client.low_level().clear_devices().await;
        case.lab
            .silent(|quirk| quirk.objects = silent.clone().map(ai).collect());
        Self {
            leases: case.watch(points),
            case,
            silent,
        }
    }

    /// The device's first request is lost, and its retries, whatever it
    /// asks for.
    fn loses_the_first(self) -> Self {
        let sent = (self.case.budget.as_nanos() / self.case.one.as_nanos()) as usize;
        self.case.lab.silent(|quirk| quirk.next = sent);
        self
    }

    /// How long the start of the first silent point takes, and that of each
    /// right after it: a first read, with all its attempts or with one, and
    /// the ask alone.
    fn lost(&self) -> (Duration, Duration) {
        (self.case.budget + self.case.one, 2 * self.case.one)
    }

    /// How long the points behind the silent ones take to their values,
    /// which all come together. None is unreachable before.
    async fn values(&self) -> Duration {
        let from = Instant::now();
        let healthy = &self.leases[*self.silent.end() as usize..];
        loop {
            tokio::time::sleep(TICK).await;
            assert!(!healthy.iter().any(is_unreachable));
            let live = healthy.iter().filter(|lease| is_live(lease)).count();
            if live > 0 {
                assert_eq!(live, healthy.len(), "all together");
                return from.elapsed();
            }
        }
    }

    async fn stop(self) {
        drop(self.leases);
        self.case.lab.stop().await;
    }
}

/// Two silent points hold up those behind them for two lost starts, the
/// second a short one, however far apart the polls are. So they do behind a
/// point polled already, unless the next poll is due sooner.
#[tokio::test(start_paused = true)]
async fn healthy_points_start_soon_behind_silent_ones() {
    for requests in REQUESTS {
        for every in [10, 60, 300, 900].map(Duration::from_secs) {
            let in_front = Start::new(5, 1..=2, every, requests).await;
            let (first, next) = in_front.lost();
            let took = in_front.values().await;
            assert!(
                took <= first + next + TICK,
                "{requests:?}, {every:?}: {took:?}"
            );
            in_front.stop().await;

            let behind = Start::new(6, 2..=3, every, requests).await;
            let took = behind.values().await;
            let most = match 2 * first <= every {
                true => first + next,
                // Each after a poll, which the start before it made late.
                false => (2 * first).max(2 * every),
            };
            assert!(took <= most + TICK, "{requests:?}, {every:?}: {took:?}");
            behind.stop().await;
        }
    }
}

/// Eight silent points ahead of twenty others, on a device never heard
/// before: each start goes unanswered in turn, as nothing is polled yet, and
/// the device never counts as silent, as it says which one it is each time.
/// The others have their values within five request budgets at the client's
/// defaults, also when the first request is lost whatever it asks for.
#[tokio::test(start_paused = true)]
async fn many_silent_points_in_front_never_make_the_device_silent() {
    for requests in REQUESTS {
        for loses in [false, true] {
            let mut start = Start::new(28, 1..=8, SELDOM, requests).await;
            if loses {
                start = start.loses_the_first();
            }
            let took = start.values().await;
            let (first, next) = start.lost();
            assert!(took <= first + 7 * next + TICK, "{requests:?}: {took:?}");
            if requests == DEFAULTS {
                assert!(took <= 5 * start.case.budget, "{took:?}");
            }
            assert!(start.leases[..8].iter().all(unanswered));
            start.stop().await;
        }
    }
}

/// While a point is polled, a start on a silent one goes only if it would be
/// over before the next poll, were it as long as the last: no poll is late
/// for it.
#[tokio::test(start_paused = true)]
async fn no_poll_waits_for_a_second_silent_start() {
    // The first takes 30 s, and each right after it 12 s.
    for (every, fit) in [(59, 1), (60, 3), (72, 4)] {
        let every = Duration::from_secs(every);
        let start = Start::new(7, 2..=7, every, DEFAULTS).await;
        let from = Instant::now();
        settle().await;
        let oldest = live(&[&start.leases[0]], 7 * every).await;
        assert!(oldest <= every + 2 * TICK, "{every:?}: {oldest:?}");
        let lost = start.case.lab.lost(from).into_iter();
        let first = lost.filter(|lost| lost.at < from + every);
        let objects: BTreeSet<_> = first.map(|lost| lost.objects).collect();
        assert_eq!(objects.len(), fit, "{every:?}: {objects:?}");
        start.stop().await;
    }
}

/// How often each request that names point `n` was lost, those with the same
/// service in a row being one with its retries.
fn attempts(lost: &[Lost], n: u32) -> Vec<usize> {
    let of = lost.iter().filter(|lost| lost.objects == [ai(n)]);
    let services: Vec<_> = of.map(|lost| lost.service).collect();
    let runs = services.chunk_by(|one, next| one == next);
    runs.map(<[u8]>::len).collect()
}

/// A device that answers each request after a timeout and a half: the start
/// right after a lost one has the two attempts it needs, so the healthy
/// points behind the silent ones are read at once. An answered start ends
/// that: the next lost one has all its attempts.
#[tokio::test(start_paused = true)]
async fn a_start_after_a_lost_one_has_the_attempts_the_device_needs() {
    let start = Start::new(9, 2..=4, SELDOM, DEFAULTS).await;
    start.case.lab.silent(|quirk| quirk.objects.push(ai(6)));
    start.case.lab.quirks.late.lock().unwrap().all = start.case.one * 3 / 2;
    let from = Instant::now();
    let healthy = [1, 5, 7, 8, 9].map(|n| &start.leases[n - 1]);
    let read = || {
        assert!(!healthy.iter().any(|lease| is_unreachable(lease)));
        healthy.iter().all(|lease| is_live(lease))
    };
    wait(SELDOM, "read", read).await;
    let lost = start.case.lab.lost(from);
    let silent = [2, 3, 4, 6].map(|n| attempts(&lost, n));
    assert_eq!(silent, [[4, 2], [2, 2], [2, 2], [4, 2]]);
    start.stop().await;
}

/// A healthy point right behind a silent one that loses two requests in a
/// row, its first read and the ask alone, counts as silent too, and comes
/// back by itself: it is asked alone after a poll, in turn with the other,
/// and starts again after the next.
#[tokio::test(start_paused = true)]
async fn a_healthy_point_that_loses_two_requests_comes_back() {
    for every in [EVERY, SELDOM] {
        let start = Start::new(4, 1..=2, every, DEFAULTS).await;
        let from = Instant::now();
        let asked = || attempts(&start.case.lab.lost(from), 2).len();
        wait(SELDOM, "lost", || asked() == 2).await;
        start.case.lab.silent(|quirk| quirk.objects = vec![ai(1)]);
        let point = &start.leases[1];
        wait(SELDOM, "unanswered", || unanswered(point)).await;
        wait(3 * every, "back", || is_live(point)).await;
        assert!(unanswered(&start.leases[0]));
        start.stop().await;
    }
}

/// A start whose subscription goes unanswered holds the next up no longer
/// than one whose first read does. No probe says that the device is there,
/// so the next has all its attempts.
#[tokio::test(start_paused = true)]
async fn a_lost_subscription_holds_up_no_start_that_is_over_in_time() {
    let options = WatchOptions {
        poll_every: SELDOM,
        ..WatchOptions::default()
    };
    let case = Case::start(3, options, DEFAULTS).await;
    let sent = DEFAULTS.1 + 1;
    case.lab.quirks.swallow_cov.store(sent, Ordering::Relaxed);
    case.lab.silent(|quirk| quirk.objects = vec![ai(2)]);
    let from = Instant::now();
    let leases = case.watch(3);
    let took = wait(SELDOM, "started", || is_live(&leases[2])).await;
    let within = 2 * case.budget + case.one;
    assert!((within..=within + TICK).contains(&took), "{took:?}");
    assert!(is_unreachable(&leases[0]));
    assert_eq!(attempts(&case.lab.lost(from), 2), [4, 1]);
    drop(leases);
    case.lab.stop().await;
}
