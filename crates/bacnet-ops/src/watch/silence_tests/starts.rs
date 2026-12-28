//! The starts of points that never answer, ahead of others that do: they
//! don't hold up the polls, and the others start as soon as that allows.

use std::collections::BTreeSet;
use std::ops::RangeInclusive;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::time::Instant;

use super::super::PointOptions;
use super::super::hub::{Lease, WatchOptions};
use super::super::test_lab::{Lost, RP, RPM, ai, settle};
use super::{
    Case, EVERY, REQUESTS, Requests, TICK, is_live, is_unreachable, live, polling, unanswered, wait,
};

/// The client's defaults: a timeout of 6 s, and three retries.
const DEFAULTS: Requests = REQUESTS[2];

/// A poll interval much longer than any start.
const SELDOM: Duration = Duration::from_secs(300);

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);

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
        requests: Requests,
    ) -> Self {
        let options = WatchOptions {
            poll_every: every,
            ..polling()
        };
        let case = Case::start(points, options, requests).await;
        case.lab.strange().await;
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
        let sent = (self.case.first().as_nanos() / self.case.one.as_nanos()) as usize;
        self.case.lab.silent(|quirk| quirk.next = sent);
        self
    }

    /// How long the start of the first silent point takes, and that of each
    /// right after it: a first read, with all its attempts or with one, and
    /// the ask alone.
    fn lost(&self) -> (Duration, Duration) {
        (self.case.first() + self.case.one, 2 * self.case.one)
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

/// How long a lost start that takes `takes`, sent right after a poll, holds
/// up the next behind a point polled `every` so often: that waits for the
/// next poll unless one as long would be over by then.
pub(super) fn holds(takes: Duration, every: Duration) -> Duration {
    match 2 * takes <= every {
        true => takes,
        false => takes.max(every),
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
            let most = holds(first, every) + holds(next, every);
            assert!(took <= most + TICK, "{requests:?}, {every:?}: {took:?}");
            behind.stop().await;
        }
    }
}

/// Eight silent points between one polled at the default interval and twenty
/// others: a poll goes after each lost start, and the next is a short one all
/// the same. So the twenty have their values within five request budgets at
/// the client's defaults, and only the first start makes a poll late by more
/// than what a short one takes past the interval.
#[tokio::test(start_paused = true)]
async fn the_polls_between_lost_starts_make_none_longer() {
    for requests in REQUESTS {
        let start = Start::new(29, 2..=9, EVERY, requests).await;
        let from = Instant::now();
        let (first, next) = start.lost();
        let took = start.values().await;
        let most = holds(first, EVERY) + 7 * holds(next, EVERY);
        assert!(took <= most + TICK, "{requests:?}: {took:?}");
        if requests == DEFAULTS {
            assert!(took <= 5 * start.case.budget, "{took:?}");
        }
        let polls = start.case.polls(from);
        let late: Vec<_> = polls.windows(2).map(|two| two[1] - two[0]).collect();
        assert!(late[0] <= EVERY.max(first) + TICK, "{requests:?}: {late:?}");
        let most = EVERY.max(next) + TICK;
        assert!(late[1..].iter().all(|late| *late <= most), "{late:?}");
        start.stop().await;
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

/// When each request that asks for point `n` alone was lost, and how often
/// it was sent, a timeout of `one` apart.
fn attempts(lost: &[Lost], n: u32, one: Duration) -> Vec<(Instant, usize)> {
    let of: Vec<_> = lost.iter().filter(|lost| lost.objects == [ai(n)]).collect();
    let again =
        |first: &&Lost, then: &&Lost| first.service == then.service && then.at - first.at <= one;
    let runs = of.chunk_by(again);
    runs.map(|run| (run[0].at, run.len())).collect()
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
    let silent = [2, 3, 4, 6].map(|n| {
        let asked = attempts(&lost, n, start.case.one);
        [asked[0].1, asked[1].1]
    });
    assert_eq!(silent, [[4, 2], [2, 2], [2, 2], [4, 2]]);
    start.stop().await;
}

/// The number of attempts is what the device needs when the start goes. It
/// got slow as the last one was lost, all but for the question which device
/// it is, which is the probe; so the poll between the two told.
#[tokio::test(start_paused = true)]
async fn a_start_after_a_poll_has_the_attempts_that_poll_needed() {
    let start = Start::new(4, 2..=4, EVERY, DEFAULTS).await;
    let lab = &start.case.lab;
    let from = Instant::now();
    let asked = |n| attempts(&lab.lost(from), n, start.case.one);
    wait(MINUTE, "asked alone", || asked(3).len() == 2).await;
    {
        let mut late = lab.quirks.late.lock().unwrap();
        late.all = start.case.one * 3 / 2;
        late.question = Some(Duration::ZERO);
    }
    wait(5 * MINUTE, "all lost", || {
        start.leases[1..].iter().all(unanswered)
    })
    .await;
    let first = [2, 3, 4].map(|n| asked(n)[0].1);
    assert_eq!(first, [4, 1, 2]);
    start.stop().await;
}

/// Once no start waits behind a lost one, the next has every attempt: that of
/// a point added an hour later, which holds up no other start. The one added
/// with it, behind it, is a short one again.
#[tokio::test(start_paused = true)]
async fn a_start_long_after_a_lost_one_has_every_attempt() {
    let case = Case::start(5, polling(), DEFAULTS).await;
    case.lab
        .silent(|quirk| quirk.objects = (2..=5).map(ai).collect());
    let first = case.watch(3);
    let from = Instant::now();
    tokio::time::sleep(HOUR).await;
    let later = [4, 5].map(|n| (case.lab.object(ai(n)), PointOptions::default()));
    let later = case.lab.hub.watch_all(later.into()).unwrap();
    wait(5 * MINUTE, "lost", || later.iter().all(unanswered)).await;
    let lost = case.lab.lost(from);
    let sent = [2, 3, 4, 5].map(|n| attempts(&lost, n, case.one)[0].1);
    assert_eq!(sent, [4, 1, 4, 1]);
    assert!(is_live(&first[0]));
    drop((first, later));
    case.lab.stop().await;
}

/// The device is silent for a while between two lost starts: the first once
/// it is back has every attempt, as at the start of the watch, and those
/// behind it only what the device needs.
#[tokio::test(start_paused = true)]
async fn a_start_after_a_silence_has_every_attempt() {
    let start = Start::new(7, 2..=7, EVERY, DEFAULTS).await;
    let lab = &start.case.lab;
    let lost = |n: usize| unanswered(&start.leases[n - 1]);
    wait(5 * MINUTE, "two lost", || lost(3)).await;
    lab.silent(|quirk| quirk.reads = true);
    let silent = || lab.hub.inner.registry.turns.silent_since().is_some();
    wait(5 * MINUTE, "silent", silent).await;
    lab.silent(|quirk| quirk.reads = false);
    let back = Instant::now();
    wait(5 * MINUTE, "all lost", || (2..=7).all(lost)).await;
    let after = lab.lost(back);
    let sent = [4, 5, 6, 7].map(|n| attempts(&after, n, start.case.one)[0].1);
    assert_eq!(sent, [4, 1, 1, 1]);
    start.stop().await;
}

/// A silent object that comes to need two attempts, on a device that needs
/// one, answers the fourth ask of it, which has them. Its start then has
/// every attempt too, though it waits behind a lost one: it is live at once,
/// and not only four asks later.
#[tokio::test(start_paused = true)]
async fn a_start_of_a_point_just_heard_has_every_attempt() {
    let case = Case::start(4, polling(), DEFAULTS).await;
    let lab = &case.lab;
    lab.silent(|quirk| quirk.objects = (2..=4).map(ai).collect());
    let from = Instant::now();
    let first = case.watch(2);
    // Its start's two, and three alone.
    let asked = |n| attempts(&lab.lost(from), n, case.one);
    wait(5 * MINUTE, "asked", || asked(2).len() == 5).await;
    tokio::time::sleep(case.one).await;
    lab.silent(|quirk| quirk.objects.retain(|object| *object != ai(2)));
    lab.quirks.late.lock().unwrap().object = Some((ai(2), case.one * 3 / 2));
    // The next ask is out, and two that never answer arrive.
    let healed = Instant::now();
    wait(5 * MINUTE, "asked again", || lab.sent(RP, healed) > 0).await;
    let more = [3, 4].map(|n| (case.lab.object(ai(n)), PointOptions::default()));
    let more = lab.hub.watch_all(more.into()).unwrap();
    let within = 2 * EVERY + case.budget + 7 * case.one;
    wait(within, "live", || is_live(&first[1])).await;
    assert!(more.iter().all(unanswered), "it was behind them");
    assert_eq!([3, 4].map(|n| asked(n)[0].1), [4, 1]);
    drop((first, more));
    case.lab.stop().await;
}

/// A healthy point behind eight silent ones loses two requests in a row,
/// its first read and the ask alone, so it counts as silent too. With the
/// polls far apart it is live again after the first wait and one timeout for
/// each of the others, which are asked early once too, one after another,
/// or behind a router four, as each of those asks waits there. Then one is
/// asked after each poll.
#[tokio::test(start_paused = true)]
async fn a_healthy_point_that_loses_two_requests_is_soon_back() {
    for requests in REQUESTS {
        let start = Start::new(12, 1..=9, SELDOM, requests).await;
        let one = start.case.one;
        // An ask, and what the next waits after it.
        let each = one + start.case.waits(Duration::ZERO);
        let from = Instant::now();
        let asked = |n| attempts(&start.case.lab.lost(from), n, one);
        wait(SELDOM, "lost", || asked(9).len() == 2).await;
        start.case.lab.silent(|quirk| {
            quirk.objects.pop();
        });
        let point = &start.leases[8];
        wait(SELDOM, "unanswered", || unanswered(point)).await;
        let back = wait(SELDOM, "back", || is_live(point)).await;
        let first = start.case.waits(EVERY);
        assert!(
            back <= first + 8 * each + 2 * TICK,
            "{requests:?}: {back:?}"
        );
        assert!(start.leases[..8].iter().all(unanswered));
        tokio::time::sleep(4 * SELDOM).await;
        let after_polls = (1..=8).map(|n| {
            let asked = asked(n);
            // The first read, the ask alone, and the early one, the first
            // wait after that and later only for the others' asks.
            assert!(asked[2].0 >= asked[1].0 + one + EVERY, "{asked:?}");
            assert!(asked[2].0 <= from + SELDOM / 2 + 8 * each, "{asked:?}");
            asked.len() - 3
        });
        let polls = usize::try_from(start.leases[11].snapshot().polls).unwrap();
        assert_eq!(after_polls.sum::<usize>(), polls, "one after each");
        start.stop().await;
    }
}

/// A silent object has one early try, whatever comes of it: another only
/// once it answered and was found silent again.
#[tokio::test(start_paused = true)]
async fn an_early_try_comes_back_with_an_answer() {
    let start = Start::new(2, 2..=2, SELDOM, DEFAULTS).await;
    let one = start.case.one;
    let point = &start.leases[1];
    let asked_early = |from: Instant| {
        // Between the polls, which go at multiples of the interval.
        let asked = attempts(&start.case.lab.lost(from), 2, one);
        let first = asked.iter().map(|(at, _)| *at).next();
        first.map(|first| first.duration_since(from))
    };
    wait(EVERY * 4, "unanswered", || unanswered(point)).await;
    let found = Instant::now();
    tokio::time::sleep(SELDOM / 2).await;
    let first = asked_early(found).expect("one early");
    assert!((EVERY - TICK..=EVERY + TICK).contains(&first), "{first:?}");
    let from = Instant::now();
    wait(2 * SELDOM, "asked after a poll", || {
        asked_early(from).is_some()
    })
    .await;
    tokio::time::sleep(SELDOM / 2).await;
    let lost = start.case.lab.lost(from);
    assert_eq!(attempts(&lost, 2, one).len(), 1, "that one only");

    start.case.lab.silent(|quirk| quirk.objects.clear());
    wait(2 * SELDOM, "back", || is_live(point)).await;
    start.case.lab.silent(|quirk| quirk.objects = vec![ai(2)]);
    wait(2 * SELDOM, "unanswered", || unanswered(point)).await;
    let found = Instant::now();
    tokio::time::sleep(SELDOM / 2).await;
    let second = asked_early(found).expect("one early again");
    assert!(
        (EVERY - TICK..=EVERY + TICK).contains(&second),
        "{second:?}"
    );
    start.stop().await;
}

/// An early try that would not be over before the next poll isn't sent: the
/// point is asked after that poll, and has had its try then.
#[tokio::test(start_paused = true)]
async fn no_poll_waits_for_an_early_try() {
    // Its start is over at 30 s, its first wait at 40 s, and the try at 46 s.
    for (every, tried) in [(45, 45), (50, 40)] {
        let every = Duration::from_secs(every);
        let start = Start::new(2, 2..=2, every, DEFAULTS).await;
        let from = Instant::now();
        settle().await;
        let oldest = live(&[&start.leases[0]], 6 * every).await;
        assert!(oldest <= every + 2 * TICK, "{every:?}: {oldest:?}");
        let asked = attempts(&start.case.lab.lost(from), 2, start.case.one);
        let asked: Vec<_> = asked.iter().map(|(at, _)| *at - from).collect();
        let tried = Duration::from_secs(tried);
        assert!((tried..=tried + TICK).contains(&asked[2]), "{asked:?}");
        // From then on, each right after a poll.
        for at in &asked[3..] {
            let after = at.as_millis() % every.as_millis();
            assert!(after <= 2 * TICK.as_millis(), "{every:?}: {asked:?}");
        }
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
    let asked = attempts(&case.lab.lost(from), 2, case.one);
    assert_eq!([asked[0].1, asked[1].1], [4, 1]);
    drop(leases);
    case.lab.stop().await;
}

/// A silent object that answers again starts at once only if its first read
/// and its subscription, each as slow as that answer, are over before the
/// next poll. Else it starts after that poll, which goes on time.
#[tokio::test(start_paused = true)]
async fn no_poll_waits_for_a_point_that_answers_again() {
    // Each poll, and the ask after it, take as long as an answer does.
    for (late, at_once) in [(2, true), (3, false)] {
        let options = WatchOptions {
            check_every: Some(EVERY),
            ..WatchOptions::default()
        };
        let case = Case::start(2, options, DEFAULTS).await;
        case.lab.silent(|quirk| quirk.objects = vec![ai(2)]);
        let leases = case.watch(2);
        wait(10 * EVERY, "known", || unanswered(&leases[1])).await;
        let late = Duration::from_secs(late);
        case.lab.quirks.late.lock().unwrap().all = late;
        tokio::time::sleep(30 * EVERY).await;
        case.lab.silent(|quirk| quirk.objects.clear());
        let healed = Instant::now();
        wait(10 * EVERY, "back", || is_live(&leases[1])).await;
        let back = Instant::now();
        tokio::time::sleep(2 * EVERY).await;
        let sent = case.lab.sent_at(RPM).into_iter();
        let sent: Vec<_> = sent.filter(|at| *at >= healed).collect();
        let polls = (0..).map(|n| sent[0] + EVERY * n);
        for poll in polls.take_while(|poll| *poll < back + EVERY) {
            let on_time = |at: &Instant| (poll..=poll + TICK).contains(at);
            assert!(sent.iter().any(on_time), "{late:?}: {poll:?}: {sent:?}");
        }
        // After the poll: the ask, if it was just now, the first read and
        // the subscription.
        let since = (back - sent[0]).as_millis() % EVERY.as_millis();
        let start = if at_once { 4 * late } else { 3 * late };
        let expected = start..=start + 2 * TICK;
        let since = Duration::from_millis(u64::try_from(since).unwrap());
        assert!(expected.contains(&since), "{late:?}: {since:?}");
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}
