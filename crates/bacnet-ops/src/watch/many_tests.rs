//! Many devices behind one router, some of them silent (#3188): what one
//! that answers has to wait for them, how soon each is reported and read
//! again, and what the application's own requests there wait.

use std::time::Duration;

use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::hub::{Lease, Phase, WatchOptions};
use super::options::Reads;
use super::test_cases::by_case;
use super::test_lab::ai;
use super::test_site::{Site, station};
use crate::limits::RequestLimits;

/// A client's settings and a hub's: the defaults, and quick ones without a
/// retry.
#[derive(Debug, Clone, Copy)]
struct Settings {
    one: Duration,
    retries: u8,
    every: Duration,
    silent_after: u8,
}

const DEFAULTS: Settings = Settings {
    one: Duration::from_secs(6),
    retries: 3,
    every: Duration::from_secs(10),
    silent_after: 1,
};

const QUICK: Settings = Settings {
    one: Duration::from_secs(3),
    retries: 0,
    every: Duration::from_secs(5),
    silent_after: 2,
};

const SECOND: Duration = Duration::from_secs(1);

const STEP: Duration = Duration::from_millis(250);

impl Settings {
    fn options(self) -> WatchOptions {
        WatchOptions {
            subscribe: false,
            reads: Reads::value(),
            poll_every: self.every,
            poll_floor: SECOND,
            silent_after: self.silent_after,
            ..WatchOptions::default()
        }
    }

    fn requests(self) -> RequestSettings {
        RequestSettings::new()
            .with_apdu_timeout(self.one)
            .with_apdu_retries(self.retries)
    }

    async fn site(self, devices: u8) -> Site {
        let limits = RequestLimits::new(0);
        Site::start(devices, self.options(), self.requests(), limits).await
    }

    /// Every attempt of one request.
    fn budget(self) -> Duration {
        self.one * (u32::from(self.retries) + 1)
    }
}

/// How old the value of `lease` is.
fn age(lease: &Lease) -> Duration {
    lease.snapshot().updated.expect("a value").elapsed()
}

fn silent(site: &Site, devices: impl Iterator<Item = u8>, silent: bool) {
    devices.for_each(|n| site.device(n, |device| device.silent = silent));
}

fn all(leases: &[Lease], state: Phase) -> bool {
    leases.iter().all(|lease| lease.snapshot().state == state)
}

/// Devices behind one router go silent at once beside one that answers. That
/// one stays live, its value gets no older than `once` meanwhile, and all the
/// others are reported within `reported`. Of ten, asks of the first ones in
/// doubt go between the polls of the last ones, and asks of the first ones
/// reported between those of the last ones in doubt: each kind has its turn,
/// so that no flaky device keeps silent ones from being asked. From then on
/// it waits for one attempt more than its interval at the most, or a whole
/// budget as every fourth ask of a silent device takes that.
#[tokio::test(start_paused = true)]
async fn devices_silent_at_once_hold_the_others_up_for_a_moment() {
    let cases = [
        (DEFAULTS, 1, 16, 40),
        (DEFAULTS, 5, 37, 158),
        (DEFAULTS, 10, 78, 325),
        (QUICK, 1, 8, 14),
        (QUICK, 5, 19, 49),
        (QUICK, 10, 39, 103),
    ];
    for (settings, others, once, reported) in cases {
        let what = format!("{settings:?}, {others} silent");
        let site = settings.site(others + 1).await;
        let healthy = site.lease(others + 1, 1);
        let leases: Vec<_> = (1..=others).map(|n| site.lease(n, 1)).collect();
        tokio::time::sleep(5 * settings.every).await;
        silent(&site, 1..=others, true);
        let from = Instant::now();
        let mut oldest = Duration::ZERO;
        while !all(&leases, Phase::Unreachable) {
            assert!(from.elapsed() <= SECOND * reported, "{what}: reported");
            oldest = oldest.max(age(&healthy));
            tokio::time::sleep(STEP).await;
        }
        assert!(oldest <= SECOND * once, "{what}: {oldest:?} once");
        let most = settings.every + settings.budget() + STEP;
        let (from, mut late) = (Instant::now(), 0);
        while from.elapsed() < 600 * SECOND {
            assert_eq!(healthy.snapshot().state, Phase::Live, "{what}");
            let old = age(&healthy);
            assert!(old <= most, "{what}: {old:?}");
            late += u32::from(old > settings.every + settings.one + STEP);
            tokio::time::sleep(STEP).await;
        }
        assert!(late * STEP <= 60 * SECOND, "{what}: {late}");
        drop((leases, healthy));
        site.stop().await;
    }
}

/// Ten devices are silent as the watch starts, and one that answers comes
/// last in the order. Each is asked with one attempt first, so that one has
/// its first value after about a minute, and the last of the others is
/// reported after about six.
#[tokio::test(start_paused = true)]
async fn a_device_behind_ten_silent_ones_has_its_first_value_in_a_minute() {
    let site = DEFAULTS.site(11).await;
    silent(&site, 1..=10, true);
    let from = Instant::now();
    let mut leases: Vec<_> = (1..=11).map(|n| site.lease(n, 1)).collect();
    let healthy = leases.pop().unwrap();
    while healthy.snapshot().updated.is_none() {
        assert!(from.elapsed() <= 61 * SECOND);
        tokio::time::sleep(STEP).await;
    }
    while !all(&leases, Phase::Unreachable) {
        assert!(from.elapsed() <= 380 * SECOND);
        assert_eq!(healthy.snapshot().state, Phase::Live);
        tokio::time::sleep(STEP).await;
    }
    drop((leases, healthy));
    site.stop().await;
}

/// 30 devices behind one router are silent for half an hour, and answer
/// again at the same moment, none announcing itself: they were unreachable
/// all the while, and all are read again within a minute.
#[tokio::test(start_paused = true)]
async fn devices_that_come_back_together_are_read_within_a_minute() {
    let settings = Settings {
        silent_after: 1,
        ..QUICK
    };
    let site = settings.site(30).await;
    let leases: Vec<_> = (1..=30).map(|n| site.lease(n, 1)).collect();
    tokio::time::sleep(20 * SECOND).await;
    assert!(all(&leases, Phase::Live));
    silent(&site, 1..=30, true);
    let from = Instant::now();
    while !all(&leases, Phase::Unreachable) {
        assert!(from.elapsed() <= 600 * SECOND);
        tokio::time::sleep(STEP).await;
    }
    site.forget().await;
    let from = Instant::now();
    while from.elapsed() < 1_800 * SECOND {
        assert!(all(&leases, Phase::Unreachable));
        tokio::time::sleep(SECOND).await;
    }
    silent(&site, 1..=30, false);
    let from = Instant::now();
    while !all(&leases, Phase::Live) {
        let back = leases.iter().filter(|l| l.snapshot().state == Phase::Live);
        assert!(from.elapsed() <= 60 * SECOND, "{} back", back.count());
        tokio::time::sleep(STEP).await;
    }
    drop(leases);
    site.stop().await;
}

/// Three devices are silent for half an hour, each asked once a minute by
/// then, at times apart from each other's. As they answer again, the first one
/// asked shows that the line may be repaired: the others are asked at once.
#[tokio::test(start_paused = true)]
async fn one_that_is_back_has_the_others_asked_at_once() {
    let settings = Settings {
        silent_after: 1,
        ..QUICK
    };
    let site = settings.site(3).await;
    let leases: Vec<_> = (1..=3).map(|n| site.lease(n, 1)).collect();
    tokio::time::sleep(20 * SECOND).await;
    let state = |lease: &Lease| lease.snapshot().state;
    for round in 0..3 {
        assert!(all(&leases, Phase::Live), "round {round}");
        for n in 1..=3 {
            silent(&site, n..=n, true);
            tokio::time::sleep(17 * SECOND).await;
        }
        tokio::time::sleep(1_800 * SECOND + round * 7 * SECOND).await;
        assert!(all(&leases, Phase::Unreachable), "round {round}");
        silent(&site, 1..=3, false);
        let from = Instant::now();
        while !leases.iter().any(|lease| state(lease) == Phase::Live) {
            assert!(from.elapsed() <= 70 * SECOND, "round {round}");
            tokio::time::sleep(STEP).await;
        }
        tokio::time::sleep(2 * SECOND).await;
        assert!(all(&leases, Phase::Live), "round {round}");
        tokio::time::sleep(20 * SECOND).await;
    }
    drop(leases);
    site.stop().await;
}

/// The asks of silent devices never take more than a quarter of the path's
/// time, however many there are, and each device is asked in turn. A silent
/// point of a device that answers has its turn among them.
async fn silent_devices_take_a_quarter_of_the_path_at_most((settings, others): (Settings, u8)) {
    let what = format!("{settings:?}, {others} silent");
    let site = settings.site(others + 1).await;
    let healthy = site.watch(others + 1, 2);
    let leases: Vec<_> = (1..=others).map(|n| site.lease(n, 1)).collect();
    tokio::time::sleep(3 * settings.every).await;
    silent(&site, 1..=others, true);
    site.device(others + 1, |device| device.loses.objects.push(ai(2)));
    tokio::time::sleep(900 * SECOND).await;
    assert!(all(&leases, Phase::Unreachable), "{what}");
    let from = Instant::now();
    let hour = 3_600 * SECOND;
    tokio::time::sleep(hour).await;
    let sent = site.sent(from);
    let lost: Vec<_> = sent.iter().filter(|sent| sent.lost).collect();
    let share = settings.one * u32::try_from(lost.len()).unwrap();
    assert!(share <= hour / 4 + settings.budget(), "{what}: {share:?}");
    // By how often each was asked: every request's first attempt.
    let asks = |n: u8| lost.iter().filter(|sent| sent.to == n).count();
    let asked: Vec<_> = (1..=others + 1).map(asks).collect();
    let (least, most) = (asked.iter().min().unwrap(), asked.iter().max().unwrap());
    assert!(*least > 0, "{what}: {asked:?}");
    let fair = 2 * (usize::from(settings.retries) + 1);
    assert!(others < 12 || most - least <= fair, "{what}: {asked:?}");
    drop((leases, healthy));
    site.stop().await;
}

/// The settings, and how many are silent.
const SILENT: [(Settings, u8); 4] = [(DEFAULTS, 1), (DEFAULTS, 12), (QUICK, 3), (QUICK, 12)];

by_case!(silent_devices_take_a_quarter_of_the_path_at_most in SILENT:
    defaults_one, defaults_twelve, quick_three, quick_twelve);

/// Twenty devices are polled at the same moment as one that leaves its poll
/// unanswered, with at most ten requests a second: each poll takes its place
/// at the rate only as it has the path, so none leaves within 100 ms of the
/// one before.
#[tokio::test(start_paused = true)]
async fn polls_behind_a_silent_device_leave_by_the_rate() {
    for settings in [DEFAULTS, QUICK] {
        let limits = RequestLimits::new(10);
        let site = Site::start(21, settings.options(), settings.requests(), limits).await;
        let leases: Vec<_> = (1..=21).map(|n| site.lease(n, 1)).collect();
        tokio::time::sleep(2 * settings.every).await;
        assert!(all(&leases, Phase::Live), "{settings:?}");
        silent(&site, 1..=1, true);
        let from = Instant::now();
        tokio::time::sleep(300 * SECOND).await;
        assert_eq!(leases[0].snapshot().state, Phase::Unreachable);
        assert!(all(&leases[1..], Phase::Live), "{settings:?}");
        let sent = site.sent(from);
        assert!(sent.len() > 20 * 20, "{settings:?}: {}", sent.len());
        for two in sent.windows(2) {
            let gap = two[1].at - two[0].at;
            assert!(
                gap >= SECOND / 10,
                "{settings:?}: {gap:?} after {:?}",
                two[0]
            );
        }
        drop(leases);
        site.stop().await;
    }
}

/// Units follow each other without a pause to a device behind the router
/// where a silent one is due for its longer ask, with every attempt: only a
/// single attempt takes the gap between two units. So no unit waits for
/// longer than that, nor does the silent device's state change. The longer
/// one stays due, and the first ask after the units is it: that finds a
/// device that got slow.
#[tokio::test(start_paused = true)]
async fn no_unit_waits_for_a_longer_ask() {
    for settings in [DEFAULTS, QUICK] {
        let site = settings.site(3).await;
        site.device(1, |device| device.late = SECOND / 5);
        let gone = site.lease(2, 1);
        tokio::time::sleep(SECOND).await;
        silent(&site, 2..=2, true);
        tokio::time::sleep(120 * SECOND).await;
        assert_eq!(gone.snapshot().state, Phase::Unreachable);
        let from = Instant::now();
        let mut longest = Duration::ZERO;
        while from.elapsed() < 1_800 * SECOND {
            let (limits, device) = (site.client.limits(), station(1));
            let asked = Instant::now();
            let unit = async {
                let turn = limits.turn(&device).await.unwrap();
                longest = longest.max(asked.elapsed());
                tokio::time::sleep(SECOND / 5).await;
                drop(turn);
            };
            limits.together(&device, 60 * SECOND, unit).await;
            assert_eq!(gone.snapshot().state, Phase::Unreachable);
        }
        assert!(longest <= settings.one, "{settings:?}: {longest:?}");
        let sent = site.sent(from);
        let asks = sent.iter().filter(|sent| sent.to == 2).count();
        assert!(asks > 0, "{settings:?}: asked meanwhile");
        // Without units a longer one goes again, and finds a slow device.
        let late = settings.one / 2 + settings.one * u32::from(settings.retries.min(1));
        site.device(2, |device| {
            device.silent = false;
            device.late = late;
        });
        // Asked every minute.
        tokio::time::sleep(60 * SECOND + settings.budget() + SECOND).await;
        assert_eq!(gone.snapshot().state, Phase::Live, "{settings:?}");
        drop(gone);
        site.stop().await;
    }
}

/// Subscribed points of a device that answers are given up while others
/// behind the router are silent, and an application asks those again and
/// again: every cancel goes and is answered, and the points left stay live.
#[tokio::test(start_paused = true)]
async fn cancels_go_beside_silent_devices() {
    for others in [0, 1, 3, 6] {
        let options = WatchOptions {
            subscribe: true,
            ..DEFAULTS.options()
        };
        let limits = RequestLimits::new(0);
        let site = Site::start(8, options, DEFAULTS.requests(), limits).await;
        let mut leases = site.watch(8, 12);
        let polled: Vec<_> = (1..=others).map(|n| site.lease(n, 1)).collect();
        tokio::time::sleep(10 * SECOND).await;
        silent(&site, 1..=others, true);
        let readers: Vec<_> = (1..=others)
            .map(|n| {
                let (client, budget) = (site.client.clone(), DEFAULTS.budget());
                tokio::spawn(async move {
                    loop {
                        let turn = client.limits().turn(&station(n)).await.unwrap();
                        tokio::time::sleep(budget).await;
                        drop(turn);
                    }
                })
            })
            .collect();
        tokio::time::sleep(SECOND).await;
        leases.truncate(2);
        tokio::time::sleep(900 * SECOND).await;
        assert_eq!(site.held(8), 2, "{others} silent");
        assert!(all(&leases, Phase::Live), "{others} silent");
        readers.iter().for_each(tokio::task::JoinHandle::abort);
        for reader in readers {
            assert!(reader.await.unwrap_err().is_cancelled());
        }
        drop((leases, polled));
        site.stop().await;
    }
}
