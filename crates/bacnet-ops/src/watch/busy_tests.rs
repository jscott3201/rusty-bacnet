//! A watch behind a router that an application uses without a pause (#3188):
//! what the hub asks of a device in doubt, or of a silent one, goes all the
//! same, and holds the application up for one timeout at the most. Nor do
//! such asks keep a device that answers from being polled.

use std::ops::{Range, RangeInclusive};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_types::request_settings::RequestSettings;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::hub::{Lease, Phase, WatchOptions};
use super::options::Reads;
use super::test_cases::by_case;
use super::test_lab::ai;
use super::test_site::{Sent, Site, station};
use crate::limits::RequestLimits;

/// An APDU timeout, in seconds, and its retries.
type Requests = (u64, u8);

/// The client's defaults, and a short pair without retries.
const REQUESTS: [Requests; 2] = [(6, 3), (3, 0)];

const SECOND: Duration = Duration::from_secs(1);

const EVERY: Duration = Duration::from_secs(10);

/// How long one of the application's requests to a device that answers is out.
const READ: Duration = Duration::from_millis(100);

const STEP: Duration = Duration::from_millis(250);

async fn site(devices: u8, requests: Requests) -> Site {
    site_every(EVERY, devices, requests).await
}

async fn site_every(poll_every: Duration, devices: u8, (timeout, retries): Requests) -> Site {
    let options = WatchOptions {
        subscribe: false,
        reads: Reads::value(),
        poll_every,
        poll_floor: SECOND,
        ..WatchOptions::default()
    };
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_secs(timeout))
        .with_apdu_retries(retries);
    Site::start(devices, options, requests, RequestLimits::new(0)).await
}

fn state(lease: &Lease) -> Phase {
    lease.snapshot().state
}

fn age(lease: &Lease) -> Duration {
    lease.snapshot().updated.expect("a value").elapsed()
}

/// The application's tasks, until they are stopped, and the longest that a
/// request of theirs waited for its turn.
struct App {
    tasks: Vec<JoinHandle<()>>,
    longest: Arc<Mutex<Duration>>,
}

impl App {
    /// One task that reads each of `devices` again and again.
    fn reads(site: &Site, devices: &[u8]) -> Self {
        Self::of(site, devices, (READ, false))
    }

    /// The same for silent devices, where each request takes the whole
    /// `budget`.
    fn reads_silent(site: &Site, devices: &[u8], budget: Duration) -> Self {
        Self::of(site, devices, (budget, false))
    }

    /// One routine for each of `devices`: units of one request, without a
    /// pause.
    fn units(site: &Site, devices: &[u8]) -> Self {
        Self::of(site, devices, (READ, true))
    }

    fn of(site: &Site, devices: &[u8], (out, units): (Duration, bool)) -> Self {
        let longest = Arc::<Mutex<Duration>>::default();
        let task = devices.iter().map(|&n| {
            let (client, longest) = (site.client.clone(), Arc::clone(&longest));
            tokio::spawn(async move {
                let (limits, device) = (client.limits(), station(n));
                loop {
                    let from = Instant::now();
                    let read = async {
                        let turn = limits.turn(&device).await.unwrap();
                        {
                            let mut longest = longest.lock().unwrap();
                            *longest = longest.max(from.elapsed());
                        }
                        tokio::time::sleep(out).await;
                        drop(turn);
                    };
                    match units {
                        true => limits.together(&device, 60 * SECOND, read).await,
                        false => read.await,
                    }
                }
            })
        });
        let tasks = task.collect();
        Self { tasks, longest }
    }

    async fn stop(self) {
        self.tasks.iter().for_each(JoinHandle::abort);
        for task in self.tasks {
            assert!(task.await.unwrap_err().is_cancelled());
        }
    }

    /// [`stop`](Self::stop), and the longest wait.
    async fn waited(self) -> Duration {
        let longest = Arc::clone(&self.longest);
        self.stop().await;
        *longest.lock().unwrap()
    }
}

/// One answer of a device is lost while an application reads that device and
/// another there, each by several tasks and without a pause: the poll that
/// follows goes once the wait for what may not answer is over, three times as
/// long as the lost one took. So the value gets no older than that. Beside
/// silent devices one of their asks may go first, with such a wait of its
/// own, however many of them there are.
async fn a_lost_answer_is_made_good_beside(others: u8, (requests, reads): (Requests, &[u8])) {
    let one = Duration::from_secs(requests.0);
    let budget = one * (u32::from(requests.1) + 1);
    let what = format!("{requests:?}, {others} silent, {reads:?} read");
    let site = site(2 + others, requests).await;
    let lease = site.lease(1, 1);
    let gone = silent(&site, 3..3 + others).await;
    let app = App::reads(&site, reads);
    tokio::time::sleep(100 * SECOND).await;
    let most = match others {
        0 => 4 * one,
        _ => 2 * one + 4 * budget,
    };
    // At different points of the silent ones' waits.
    for i in 0..10 {
        site.device(1, |device| device.loses.next = 1);
        let from = Instant::now();
        while from.elapsed() < (150 + 17 * i) * SECOND {
            assert_eq!(state(&lease), Phase::Live, "{what}");
            let age = age(&lease);
            assert!(age <= EVERY + most + 2 * SECOND, "{what}: {age:?}");
            tokio::time::sleep(STEP).await;
        }
        let sent = site.sent(from);
        let lost = sent.iter().filter(|sent| sent.to == 1 && sent.lost);
        assert_eq!(lost.count(), 1, "{what}");
    }
    app.stop().await;
    drop((lease, gone));
    site.stop().await;
}

/// For each of [`REQUESTS`], the device that each of the application's tasks
/// reads.
const READS: [(Requests, &[u8]); 6] = [
    (REQUESTS[0], &[1, 2]),
    (REQUESTS[0], &[1, 1, 2]),
    (REQUESTS[0], &[1, 1, 1, 2, 2]),
    (REQUESTS[1], &[1, 2]),
    (REQUESTS[1], &[1, 1, 2]),
    (REQUESTS[1], &[1, 1, 1, 2, 2]),
];

async fn a_lost_answer_is_made_good_beside_an_application(reads: (Requests, &[u8])) {
    a_lost_answer_is_made_good_beside(0, reads).await;
}

by_case!(
    a_lost_answer_is_made_good_beside_an_application in READS:
    defaults_two_tasks,
    defaults_three_tasks,
    defaults_five_tasks,
    three_seconds_two_tasks,
    three_seconds_three_tasks,
    three_seconds_five_tasks,
);

async fn a_lost_answer_is_made_good_beside_three_silent_devices(reads: (Requests, &[u8])) {
    a_lost_answer_is_made_good_beside(3, reads).await;
}

by_case!(
    a_lost_answer_is_made_good_beside_three_silent_devices in READS:
    defaults_two_tasks,
    defaults_three_tasks,
    defaults_five_tasks,
    three_seconds_two_tasks,
    three_seconds_three_tasks,
    three_seconds_five_tasks,
);

async fn a_lost_answer_is_made_good_beside_ten_silent_devices(reads: (Requests, &[u8])) {
    a_lost_answer_is_made_good_beside(10, reads).await;
}

by_case!(
    a_lost_answer_is_made_good_beside_ten_silent_devices in READS:
    defaults_two_tasks,
    defaults_three_tasks,
    defaults_five_tasks,
    three_seconds_two_tasks,
    three_seconds_three_tasks,
    three_seconds_five_tasks,
);

async fn a_lost_answer_is_made_good_beside_thirty_silent_devices(reads: (Requests, &[u8])) {
    a_lost_answer_is_made_good_beside(30, reads).await;
}

by_case!(
    a_lost_answer_is_made_good_beside_thirty_silent_devices in READS:
    defaults_two_tasks,
    defaults_three_tasks,
    defaults_five_tasks,
    three_seconds_two_tasks,
    three_seconds_three_tasks,
    three_seconds_five_tasks,
);

/// The number of devices that answer in the two tests that follow.
const ANSWERING: u8 = 5;

/// One answer of a device is lost beside four that answer and one or 30
/// silent ones. The next request goes to the device again if no other waits,
/// and else once the ask of a silent one that is out is over. So no value
/// gets older than an interval, the lost request and one such ask.
async fn no_value_gets_old_by_a_lost_answer_beside_silent_devices(
    (requests, every, most, gone, rounds): (Requests, u32, u32, u8, Range<u8>),
) {
    let what = format!("{requests:?}, {gone} silent");
    let site = site_every(every * SECOND, ANSWERING + gone, requests).await;
    let leases: Vec<_> = (1..=ANSWERING).map(|n| site.lease(n, 1)).collect();
    let lost = silent(&site, ANSWERING + 1..ANSWERING + 1 + gone).await;
    // At different points of the silent ones' waits.
    for i in rounds {
        let to = 1 + i % ANSWERING;
        site.device(to, |device| device.loses.next = 1);
        let from = Instant::now();
        while from.elapsed() < 100 * SECOND + u32::from(i) * 13 % 97 * STEP {
            for lease in &leases {
                assert_eq!(state(lease), Phase::Live, "{what}");
                assert!(age(lease) <= most * SECOND, "{what}: {:?}", age(lease));
            }
            tokio::time::sleep(STEP).await;
        }
        let sent = site.sent(from);
        let lost = sent.iter().filter(|sent| sent.to == to && sent.lost);
        assert_eq!(lost.count(), 1, "{what}");
    }
    drop((leases, lost));
    site.stop().await;
}

/// The requests, the poll interval and the oldest a value may get, both in
/// seconds, how many devices are silent, and which of the 40 answers are lost:
/// beside 30 devices in two halves, to share the time (#3323).
const SILENT: [(Requests, u32, u32, u8, Range<u8>); 6] = [
    (REQUESTS[1], 5, 15, 1, 0..40),
    (REQUESTS[1], 5, 15, 30, 0..20),
    (REQUESTS[1], 5, 15, 30, 20..40),
    (REQUESTS[0], 10, 40, 1, 0..40),
    (REQUESTS[0], 10, 40, 30, 0..20),
    (REQUESTS[0], 10, 40, 30, 20..40),
];

by_case!(
    no_value_gets_old_by_a_lost_answer_beside_silent_devices in SILENT:
    three_seconds_one,
    three_seconds_thirty,
    three_seconds_thirty_2,
    defaults_one,
    defaults_thirty,
    defaults_thirty_2,
);

/// The same with an application that reads one of 30 silent devices without
/// a pause, each time with all of its timeouts. The polls and the asks of
/// silent devices both go on, each kind in the order it came: between two of
/// one device each other has one, and at most one of them, which came before
/// this one was due again, has two. A lost answer costs its device a round of
/// them more, as it is polled again only once it has answered an ask.
///
/// It goes on for `span`, in which each silent device is asked twice at the
/// least. At the defaults a round of the 30 takes 2,160 s if each ask has all of
/// its timeouts, with a read before it and one after: 30 times 72 s. So two
/// rounds end within 4,320 s; and in 5,300 s each has an ask that long, the last
/// of them after 5,219 s (measured on 2026-12-31). Without retries no ask is
/// longer than another: a round takes 360 s, and 2,400 s have six.
async fn polls_and_asks_go_on_in_order_beside_reads_of_a_silent_device(
    (requests, every, span): (Requests, Duration, Duration),
) {
    const GONE: u8 = 30;
    let what = format!("{requests:?}");
    let one = Duration::from_secs(requests.0);
    let budget = one * (u32::from(requests.1) + 1);
    let site = site_every(every, ANSWERING + GONE, requests).await;
    let leases: Vec<_> = (1..=ANSWERING).map(|n| site.lease(n, 1)).collect();
    let lost = silent(&site, ANSWERING + 1..ANSWERING + 1 + GONE).await;
    let app = App::reads_silent(&site, &[ANSWERING + 1], budget);
    tokio::time::sleep(600 * SECOND).await;

    // An ask before each poll, and one read before each of the two.
    let round = 3 * u32::from(ANSWERING) * budget;
    let from = Instant::now();
    while from.elapsed() < span {
        for lease in &leases {
            assert_eq!(state(lease), Phase::Live, "{what}");
            assert!(age(lease) <= every + round, "{what}: {:?}", age(lease));
        }
        tokio::time::sleep(SECOND).await;
    }
    let asks = asks(&site.sent(from), one);
    let (polls, silent): (Vec<u8>, Vec<u8>) = asks.into_iter().partition(|n| *n <= ANSWERING);
    in_order(&polls, 1..=ANSWERING, &what);
    in_order(&silent, ANSWERING + 1..=ANSWERING + GONE, &what);

    for to in 1..=ANSWERING {
        site.device(to, |device| device.loses.next = 1);
        let from = Instant::now();
        let answered = |sent: &Sent| sent.to == to && !sent.lost;
        // The poll that is lost, the ask, and the poll after it.
        while site.sent(from).iter().filter(|sent| answered(sent)).count() < 2 {
            for lease in &leases {
                assert_eq!(state(lease), Phase::Live, "{what}");
                let most = every + 2 * round;
                assert!(age(lease) <= most, "{what}: {:?}", age(lease));
            }
            tokio::time::sleep(SECOND).await;
        }
    }
    app.stop().await;
    drop((leases, lost));
    site.stop().await;
}

/// The requests, the poll interval, and how long the test goes on.
const POLLS: [(Requests, Duration, Duration); 2] = [
    (
        REQUESTS[1],
        Duration::from_secs(5),
        Duration::from_secs(2_400),
    ),
    (REQUESTS[0], EVERY, Duration::from_secs(5_300)),
];

by_case!(
    polls_and_asks_go_on_in_order_beside_reads_of_a_silent_device in POLLS:
    three_seconds, defaults,
);

/// Between two of `asks` for one of `devices` there is one for each other,
/// and at most one second.
fn in_order(asks: &[u8], devices: RangeInclusive<u8>, what: &str) {
    for n in devices {
        let mut rounds = asks.split(|to| *to == n);
        assert!(rounds.clone().count() > 2, "{what}: {n} isn't asked");
        let once = |round: &[u8]| {
            let mut others = round.to_vec();
            others.sort_unstable();
            others.windows(2).filter(|two| two[0] == two[1]).count() <= 1
        };
        assert!(rounds.all(once), "{what}: {n} in {asks:?}");
    }
}

/// Leases on `devices`, which answered once and are known to be silent.
async fn silent(site: &Site, devices: Range<u8>) -> Vec<Lease> {
    let leases: Vec<_> = devices.clone().map(|n| site.lease(n, 1)).collect();
    tokio::time::sleep(30 * SECOND).await;
    for n in devices {
        site.device(n, |device| device.silent = true);
    }
    let from = Instant::now();
    while leases.iter().any(|lease| state(lease) == Phase::Live) {
        assert!(from.elapsed() <= 7_200 * SECOND, "not silent");
        tokio::time::sleep(SECOND).await;
    }
    leases
}

/// The asks among what was sent, each of a device: attempts of one request
/// follow each other by the timeout, `one`.
fn asks(sent: &[Sent], one: Duration) -> Vec<u8> {
    let mut last: Option<Sent> = None;
    let mut asks = Vec::new();
    for sent in sent {
        let again = last.is_some_and(|last| last.to == sent.to && last.at + one == sent.at);
        if !again {
            asks.push(sent.to);
        }
        last = Some(*sent);
    }
    asks
}

/// An application reads one of many silent devices without a pause, or each
/// by a task of its own, and every such read has all of its timeouts. So the
/// wait after the hub's asks of silent devices is over before each of its
/// turns. Of those at most one goes before each poll of a device that
/// answers, and each poll waits for that and for the application's requests
/// on both sides of it. So the values of three healthy devices have a
/// bound, whatever the number of silent ones, and each of those is asked
/// still.
///
/// That takes one round of the silent ones, which `span` has. At the defaults
/// an ask takes 72 s at the most, with a read before it and one after: 720 s for
/// ten of them, and 2,160 s for 30.
async fn healthy_devices_are_polled_beside(
    (gone, span): (u8, Duration),
    (requests, each): (Requests, bool),
) {
    const HEALTHY: u8 = 3;
    let one = Duration::from_secs(requests.0);
    let budget = one * (u32::from(requests.1) + 1);
    let read = if each { gone } else { 1 };
    let what = format!("{requests:?}, {gone} silent, {read} of them read");
    let site = site(HEALTHY + gone, requests).await;
    let devices = HEALTHY + 1..HEALTHY + 1 + gone;
    let leases: Vec<_> = (1..=HEALTHY).map(|n| site.lease(n, 1)).collect();
    let lost = silent(&site, devices.clone()).await;
    let of = devices.clone().take(read.into()).collect::<Vec<_>>();
    let app = App::reads_silent(&site, &of, budget);
    tokio::time::sleep(300 * SECOND).await;
    let from = Instant::now();
    // The read that is out as a poll comes due, and then before each
    // of the three polls one ask, with a read before it and after.
    // The one after is the next one's before.
    let most = EVERY + 9 * budget + SECOND;
    while from.elapsed() < span {
        for lease in &leases {
            assert_eq!(state(lease), Phase::Live, "{what}");
            assert!(age(lease) <= most, "{what}: {:?}", age(lease));
        }
        tokio::time::sleep(SECOND).await;
    }
    let asks = asks(&site.sent(from), one);
    let two = |pair: &[u8]| pair.iter().all(|n| *n > HEALTHY);
    assert!(!asks.windows(2).any(two), "{what}: {asks:?}");
    for n in devices {
        assert!(asks.contains(&n), "{what}: {n}");
    }
    app.stop().await;
    drop((leases, lost));
    site.stop().await;
}

/// The requests, and whether each silent device is read, not only one.
const SILENT_READ: [(Requests, bool); 4] = [
    (REQUESTS[0], false),
    (REQUESTS[0], true),
    (REQUESTS[1], false),
    (REQUESTS[1], true),
];

async fn healthy_devices_are_polled_beside_ten_silent_ones_that_are_read(read: (Requests, bool)) {
    healthy_devices_are_polled_beside((10, 3_600 * SECOND), read).await;
}

by_case!(
    healthy_devices_are_polled_beside_ten_silent_ones_that_are_read in SILENT_READ:
    defaults_one,
    defaults_each,
    three_seconds_one,
    three_seconds_each,
);

async fn healthy_devices_are_polled_beside_thirty_silent_ones_that_are_read(
    read: (Requests, bool),
) {
    healthy_devices_are_polled_beside((30, 2_200 * SECOND), read).await;
}

by_case!(
    healthy_devices_are_polled_beside_thirty_silent_ones_that_are_read in SILENT_READ:
    defaults_one,
    defaults_each,
    three_seconds_one,
    three_seconds_each,
);

/// A device loses every second answer for an hour, beside ten silent ones,
/// with and without an application. Those are asked in turn all the same,
/// each about as often as without it.
async fn a_flaky_device_doesnt_hold_silent_ones_back((requests, reads): (Requests, &[u8])) {
    const HOUR: Duration = Duration::from_secs(3_600);
    let one = Duration::from_secs(requests.0);
    let budget = one * (u32::from(requests.1) + 1);
    let what = format!("{requests:?}, {reads:?} read");
    let site = site(12, requests).await;
    let lease = site.lease(1, 1);
    let gone = silent(&site, 3..13).await;
    let app = App::reads(&site, reads);
    let losses = [true, false].into_iter().cycle();
    site.device(1, |device| device.loses.then = losses.take(4_000).collect());
    let from = Instant::now();
    tokio::time::sleep(HOUR).await;
    let asks = asks(&site.sent(from), one);
    let asked = |n| asks.iter().filter(|to| **to == n).count();
    let asked: Vec<_> = (3..13).map(asked).collect();
    let (least, most) = (asked.iter().min().unwrap(), asked.iter().max().unwrap());
    assert!(most - least <= 1, "{what}: {asked:?}");
    // Each fourth has the whole budget, and three times as long is
    // left after each.
    let four = 10 * 4 * (3 * one + budget);
    let alone = 4.0 * HOUR.as_secs_f32() / four.as_secs_f32();
    let least = u16::try_from(*least).unwrap();
    assert!(
        f32::from(least) >= 0.8 * alone,
        "{what}: {asked:?} of {alone}"
    );
    app.stop().await;
    drop((lease, gone));
    site.stop().await;
}

/// The requests, and the device that each of the application's tasks reads.
const FLAKY: [(Requests, &[u8]); 4] = [
    (REQUESTS[0], &[]),
    (REQUESTS[0], &[2, 2]),
    (REQUESTS[1], &[]),
    (REQUESTS[1], &[2, 2]),
];

by_case!(
    a_flaky_device_doesnt_hold_silent_ones_back in FLAKY:
    defaults,
    defaults_read,
    three_seconds,
    three_seconds_read,
);

/// Units follow each other without a pause while a device and an object of
/// another are silent, for so long that each is due for an ask with every
/// attempt. As they answer again they are found all the same, also a device
/// that ignores the question which instance it is; and a device watched only
/// then has its value soon. No unit waits for more than one attempt of what
/// goes before it.
///
/// How long it takes depends on `shift`, the moment at which they answer
/// again. The asks for the two silent ones come when they are due, each about
/// every 66 to 70 s at the defaults. But the first poll of a device that
/// ignores the question has that in it, and goes unanswered up to four times,
/// 24 s apart (#3272). The object's next ask waits behind those too. At the
/// moments other than 0 only that case runs, with two routines.
async fn what_answers_again_is_found_between_units((requests, shift): (Requests, u32)) {
    let one = Duration::from_secs(requests.0);
    for routines in [1, 2] {
        for ignores in [false, true] {
            if shift > 0 && !(ignores && routines == 2) {
                continue;
            }
            let what = format!("{requests:?} at {shift}, {routines} routines, ignores {ignores}");
            let site = site(5, requests).await;
            let gone = site.lease(2, 1);
            let object = site.watch(3, 2);
            tokio::time::sleep(SECOND).await;
            site.device(2, |device| {
                device.silent = true;
                device.loses.wildcard = ignores;
            });
            site.device(3, |device| device.loses.objects.push(ai(1)));
            let app = App::units(&site, &[1, 4][..routines]);
            tokio::time::sleep((1_800 + shift) * SECOND).await;
            assert_eq!(state(&gone), Phase::Unreachable, "{what}");
            assert_eq!(state(&object[0]), Phase::Unreachable, "{what}");
            site.device(2, |device| device.silent = false);
            site.device(3, |device| device.loses.objects.clear());
            site.announce(5).await;
            let new = site.lease(5, 1);
            let within = async |lease: &Lease, seconds: u32| {
                let from = Instant::now();
                while state(lease) != Phase::Live {
                    let long = from.elapsed();
                    assert!(long <= seconds * SECOND, "{what}: {long:?}");
                    tokio::time::sleep(STEP).await;
                }
            };
            // Beside a device that ignores the question these are no design
            // but measured: the longest of all shifts from 0 to 660 s, and
            // one interval of 5 s (`PHASES`). #3292 brings them back to 90
            // and 180 s.
            let (object_in, device_in) = match (ignores, requests == REQUESTS[0]) {
                (false, _) => (90, 90),
                (true, true) => (137, 233),
                (true, false) => (74, 206),
            };
            tokio::join!(
                within(&new, 30),
                within(&object[0], object_in),
                within(&gone, device_in)
            );
            let most = one * u32::try_from(routines).unwrap() + SECOND;
            let longest = app.waited().await;
            assert!(longest <= most, "{what}: {longest:?}");
            drop((gone, object, new));
            site.stop().await;
        }
    }
}

/// The moments of [`what_answers_again_is_found_between_units`]: none, and
/// those at which it took longest with a device that ignores the question
/// and two routines, for the object and for the device. Measured on
/// 2026-12-29 (#3270), before the limits had one queue and with it:
///
/// | | object | device |
/// | --- | --- | --- |
/// | defaults, before | 131.5 s at 280 | 227.5 s at 184 |
/// | defaults, now | 131.25 s at 520 | 227.25 s at 160 |
/// | 3 s, before and now | 68.25 s at 101 | 200.5 s at 278 |
const PHASES: [(Requests, u32); 6] = [
    (REQUESTS[0], 0),
    (REQUESTS[0], 520),
    (REQUESTS[0], 160),
    (REQUESTS[1], 0),
    (REQUESTS[1], 101),
    (REQUESTS[1], 278),
];

by_case!(
    what_answers_again_is_found_between_units in PHASES:
    defaults,
    defaults_worst_for_the_object,
    defaults_worst_for_the_device,
    three_seconds,
    three_seconds_worst_for_the_object,
    three_seconds_worst_for_the_device,
);
