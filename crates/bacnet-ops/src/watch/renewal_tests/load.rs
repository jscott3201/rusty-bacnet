//! Whole sites under load: many subscriptions at a rate that they need most
//! of, started all at once through the hub, beside requests and units of an
//! application's that never stop.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::request_settings::RequestSettings;
use bacnet_types::sync::MutexExt;
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, sleep_until};

use super::secs;
use crate::client::Client;
use crate::device::path_to;
use crate::limits::{Overlay, RequestLimits};
use crate::watch::hub::{Hub, Lease, Lifetime, Phase, Source, WatchOptions};
use crate::watch::options::Reads;
use crate::watch::test_cases::by_case;
use crate::watch::test_lab::{RP, RPM, SUBSCRIBE_COV, ai};
use crate::watch::test_site::{NEAR, Sent, Site, point, station};
use crate::watch::{PointOptions, Why};

/// The requests a second that the limits let go.
const RATE: usize = 10;

/// How long nobody may go without being noticed.
const HOUR: Duration = secs(3_600);

/// An application's requests and units, which come until this is stopped.
pub(super) struct Application {
    client: Client<TestTransport>,
    over: Arc<AtomicBool>,
    tasks: JoinSet<()>,
    /// The longest that one of its units waited for its first request.
    waited: Arc<Mutex<Duration>>,
}

/// One read of device `n`, in its turn, and when it went.
async fn read(client: &Client<TestTransport>, n: u8) -> Instant {
    let device = station(n);
    let turn = client.limits().turn(&device).await.unwrap();
    let went = Instant::now();
    let low = client.low_level();
    let to = path_to(low, &device).await.unwrap();
    let value = PropertyIdentifier::PRESENT_VALUE;
    low.read_property(&to, ai(1), value, None).await.unwrap();
    drop(turn);
    went
}

impl Application {
    pub(super) fn new(site: &Site) -> Self {
        Self {
            client: site.client.clone(),
            over: Arc::default(),
            tasks: JoinSet::new(),
            waited: Arc::default(),
        }
    }

    /// Reads each of `devices`, each time without a pause after the last one.
    pub(super) fn reads(&mut self, devices: impl IntoIterator<Item = u8>) {
        for n in devices {
            let (client, over) = (self.client.clone(), Arc::clone(&self.over));
            self.tasks.spawn(async move {
                while !over.load(Ordering::Relaxed) {
                    read(&client, n).await;
                }
            });
        }
    }

    /// One unit of `size` reads of device `n`.
    pub(super) fn unit(&mut self, n: u8, size: usize) {
        let (client, waited) = (self.client.clone(), Arc::clone(&self.waited));
        self.tasks.spawn(one_unit(client, n, size, waited));
    }

    /// Units of `size` reads of device `n`, each without a pause after the
    /// last one.
    pub(super) fn units(&mut self, n: u8, size: usize) {
        let (client, over) = (self.client.clone(), Arc::clone(&self.over));
        let waited = Arc::clone(&self.waited);
        self.tasks.spawn(async move {
            while !over.load(Ordering::Relaxed) {
                one_unit(client.clone(), n, size, Arc::clone(&waited)).await;
            }
        });
    }

    /// Wait until all that end by themselves have.
    async fn done(&mut self) {
        while let Some(ended) = self.tasks.join_next().await {
            ended.unwrap();
        }
    }

    pub(super) async fn stop(mut self) -> Duration {
        self.over.store(true, Ordering::Relaxed);
        self.done().await;
        *self.waited.locked()
    }
}

async fn one_unit(client: Client<TestTransport>, n: u8, size: usize, waited: Arc<Mutex<Duration>>) {
    let asked = Instant::now();
    let work = async {
        let first = read(&client, n).await - asked;
        {
            let mut waited = waited.locked();
            *waited = first.max(*waited);
        }
        for _ in 1..size {
            read(&client, n).await;
        }
    };
    client.limits().together(&station(n), HOUR, work).await;
}

/// What a hub that subscribes is set to, with a renewal due `margin` before
/// its subscription ends.
pub(super) fn options(margin: Duration) -> WatchOptions {
    WatchOptions {
        renewal_margin: margin,
        reads: Reads::value(),
        max_points: 2_000,
        ..WatchOptions::default()
    }
}

/// And one that polls.
pub(super) fn polling(every: Duration) -> WatchOptions {
    WatchOptions {
        subscribe: false,
        poll_every: every,
        poll_floor: secs(1),
        reads: Reads::value(),
        ..WatchOptions::default()
    }
}

/// These devices, with a request timeout of 3 s and no retries.
pub(super) async fn site(
    devices: impl IntoIterator<Item = u8>,
    options: WatchOptions,
    limits: RequestLimits,
) -> Site {
    let devices: Vec<u8> = devices.into_iter().collect();
    let requests = RequestSettings::new()
        .with_apdu_timeout(secs(3))
        .with_apdu_retries(0);
    Site::start_with(&devices, options, requests, limits).await
}

/// Device `n` of those on the local network, from 0.
pub(super) fn near(n: u8) -> u8 {
    NEAR + n
}

pub(super) fn is_subscribed(lease: &Lease) -> bool {
    lease.snapshot().source == Some(Source::Cov)
}

/// Subscriptions for `inputs` points of each of `devices`, all at once, and how
/// long it took until all were made.
pub(super) async fn subscribed(
    site: &Site,
    devices: impl IntoIterator<Item = u8>,
    inputs: u32,
) -> (Vec<Lease>, Duration) {
    let leases = devices.into_iter().flat_map(|n| site.watch(n, inputs));
    let leases: Vec<_> = leases.collect();
    let took = all_made(&leases).await;
    (leases, took)
}

/// How long it takes from now until all subscriptions are made.
async fn all_made(leases: &[Lease]) -> Duration {
    let from = Instant::now();
    while !leases.iter().all(is_subscribed) {
        assert!(from.elapsed() < HOUR);
        sleep(secs(1)).await;
    }
    from.elapsed()
}

/// Leases on AI 1 of each of `devices`, which `hub` polls.
pub(super) fn polled(
    hub: &Hub<TestTransport>,
    devices: impl IntoIterator<Item = u8>,
) -> Vec<Lease> {
    let points = devices.into_iter();
    let points = points.map(|n| (point(n, 1), PointOptions::default()));
    hub.watch_all(points.collect()).unwrap()
}

/// No second had more requests than the rate lets go.
pub(super) fn keep_the_rate(sent: &[Sent], rate: usize, what: &str) {
    for some in sent.windows(rate + 1) {
        let time = some[rate].at - some[0].at;
        assert!(time >= secs(1), "{what}: {time:?} from {:?}", some[0]);
    }
}

/// Not one of `count` subscriptions ended at its device before it was
/// renewed.
pub(super) fn none_ended(site: &Site, count: usize, what: &str) {
    let now = Instant::now();
    let devices = site.devices.locked();
    assert_eq!(devices.subscribed.len(), count, "{what}");
    for (of, at) in &devices.subscribed {
        let next = at[1..].iter().map(|(at, _)| *at).chain([now]);
        for ((_, ends), next) in at.iter().zip(next) {
            assert!(next < *ends, "{what}: {of:?} by {:?}", next - *ends);
        }
    }
}

/// How many of `sent` were of `service`, to devices for which `to` holds.
fn count(sent: &[Sent], service: u8, to: impl Fn(u8) -> bool) -> usize {
    let of = |one: &&Sent| one.service == service && to(one.to);
    sent.iter().filter(of).count()
}

/// The longest between two polls of one of `devices`.
pub(super) fn between_polls(sent: &[Sent], devices: impl IntoIterator<Item = u8>) -> Duration {
    let mut longest = Duration::ZERO;
    for n in devices {
        let polls = sent.iter().filter(|one| one.service == RPM && one.to == n);
        let polls: Vec<_> = polls.map(|one| one.at).collect();
        assert!(polls.len() > 1);
        for two in polls.windows(2) {
            longest = longest.max(two[1] - two[0]);
        }
    }
    longest
}

/// The most renewals in a row, without what makes a subscription first.
fn renewals_in_a_row(site: &Site, sent: &[Sent]) -> usize {
    let devices = site.devices.locked();
    let made = devices.subscribed.iter();
    let again = made.flat_map(|((n, _), at)| at[1..].iter().map(|(at, _)| (*n, *at)));
    let again: HashSet<_> = again.collect();
    let others = sent.split(|one| !again.contains(&(one.to, one.at)));
    others.map(<[Sent]>::len).max().unwrap_or(0)
}

/// How many others wait at all times, whether they are at the devices of the
/// subscriptions, the margin in seconds, and whether the rate is the
/// network's own.
type Others = (usize, bool, u64, bool);

const OTHERS: [Others; 7] = [
    (20, false, 60, false),
    (20, false, 30, false),
    (20, false, 60, true),
    (300, false, 60, false),
    (300, false, 30, false),
    (300, true, 60, false),
    (300, true, 30, false),
];

/// 1,600 subscriptions at 100 devices take two of three places. All start at
/// once, while others wait at all times. Over three lifetimes or more the rate
/// is kept, none ends, no place is empty, and others have every fourth place
/// at the least.
///
/// Beside 20 others that is three lifetimes with all of them made. Beside 300
/// it takes seven until they are, so there it is the first five of the start:
/// more wait then than ever after, and a renewal has to pass a request that
/// waits at its device for a minute and more. If each one that does so counted
/// against the next, subscriptions would end in the fifth.
async fn subscriptions_beside_others_that_always_wait((others, same, margin, own): Others) {
    let what = format!("{others} others, same devices {same}, {margin} s, own rate {own}");
    let rate = u32::try_from(RATE).unwrap();
    let limits = match own {
        true => RequestLimits::new(0).with_network_rates(0, [(0, rate)]),
        false => RequestLimits::new(rate),
    };
    let from = Instant::now();
    let site = site(near(0)..near(120), options(secs(margin)), limits).await;
    let mut application = Application::new(&site);
    let devices = if same { 0..100 } else { 100..120 };
    application.reads(devices.map(near).cycle().take(others));
    let leases = (near(0)..near(100)).flat_map(|n| site.watch(n, 16));
    let leases: Vec<_> = leases.collect();
    let few = others < 300;
    if few {
        all_made(&leases).await;
    }
    sleep(secs(if few { 3 } else { 5 } * 300)).await;
    let made = leases.iter().filter(|lease| is_subscribed(lease)).count();
    let least = if few { leases.len() } else { leases.len() / 2 };
    assert!(made >= least, "{what}: {made}");
    none_ended(&site, made, &what);
    let sent = site.sent(from);
    keep_the_rate(&sent, RATE, &what);
    let places = from.elapsed().as_secs() as usize * RATE;
    assert!(sent.len() >= places - 1, "{what}: {}", sent.len());
    assert!(renewals_in_a_row(&site, &sent) <= 3, "{what}");
    application.stop().await;
    drop(leases);
    site.stop().await;
}

by_case!(subscriptions_beside_others_that_always_wait in OTHERS:
    twenty, twenty_short, own_rate, many, many_short, many_there, many_there_short);

/// How many subscriptions, at 100 devices, and the margin in seconds.
type Subscriptions = (u32, u64);

const BESIDE_UNITS: [Subscriptions; 4] = [(500, 60), (500, 30), (1_000, 60), (1_000, 30)];

/// One unit of 1,000 requests, and 20 others that always wait: the unit gets
/// every second place at the least, the others go on, and no subscription
/// ends, then or after.
async fn subscriptions_beside_one_long_unit((subscriptions, margin): Subscriptions) {
    let what = format!("{subscriptions}, {margin} s");
    let limits = RequestLimits::new(10);
    let site = site(near(0)..near(121), options(secs(margin)), limits).await;
    let mut application = Application::new(&site);
    application.reads(near(100)..near(120));
    let (leases, _) = subscribed(&site, near(0)..near(100), subscriptions / 100).await;
    // Every subscription has had its first renewal.
    sleep(secs(300)).await;
    let from = Instant::now();
    let mut unit = Application::new(&site);
    unit.unit(near(120), 1_000);
    unit.done().await;
    unit.stop().await;
    let sent = site.sent(from);
    let first = sent.iter().position(|sent| sent.to == near(120)).unwrap();
    let sent = &sent[first..];
    let is_own = |one: &Sent| one.service == RP && one.to == near(120);
    let own = sent.iter().filter(|one| is_own(one)).count();
    assert_eq!(own, 1_000, "{what}");
    assert!(sent.len() <= 2 * own, "{what}: {}", sent.len());
    // Another has a place after eight of the unit's, and after three renewals
    // before that, each with one more of the unit's behind it.
    let others = sent.split(|one| one.service == RP && !is_own(one));
    let most = others.map(<[Sent]>::len).max();
    assert!(most <= Some(8 + 3 * 2), "{what}: {most:?}");
    sleep(secs(300)).await;
    none_ended(&site, leases.len(), &what);
    assert!(leases.iter().all(is_subscribed), "{what}");
    application.stop().await;
    drop(leases);
    site.stop().await;
}

by_case!(subscriptions_beside_one_long_unit in BESIDE_UNITS:
    half, half_short, thousand, thousand_short);

/// 360 renewals fall due at 30 devices within one second, while ten others
/// wait at all times: no second has more requests than the rate, for renewals
/// and others together.
#[tokio::test(start_paused = true)]
async fn renewals_due_together_keep_the_rate() {
    let site = site(near(0)..near(40), options(secs(60)), RequestLimits::new(0)).await;
    let limits = site.client.limits();
    limits.renew_together();
    let (leases, _) = subscribed(&site, near(0)..near(30), 12).await;
    limits.set_overlay(Some(&Overlay {
        global: RATE as u32,
        network: 0,
        rates: Vec::new(),
    }));
    let mut application = Application::new(&site);
    application.reads(near(30)..near(40));
    sleep(secs(230)).await;
    let from = Instant::now();
    sleep(secs(70)).await;
    let sent = site.sent(from);
    keep_the_rate(&sent, RATE, "due together");
    assert!(sent.len() >= 70 * RATE - 1, "{}", sent.len());
    assert_eq!(count(&sent, SUBSCRIBE_COV, |_| true), leases.len());
    none_ended(&site, leases.len(), "due together");
    application.stop().await;
    drop(leases);
    site.stop().await;
}

/// A unit's requests, if there are units, and how many of forty places the
/// renewals have then at the most.
type Share = (Option<usize>, usize);

const SHARES: [Share; 3] = [(None, 30), (Some(2_000), 15), (Some(3), 24)];

/// More renewals are due than the rate carries, while 20 others wait at all
/// times: they have three quarters of the rate, three eighths beside a unit
/// that goes on, and three fifths beside short ones that follow each other.
/// Those are the limits that the documentation of [`RequestLimits`] names.
async fn renewals_have_their_share((unit, places): Share) {
    let options = options(secs(60));
    let site = site(near(0)..near(150), options, RequestLimits::new(0)).await;
    // At a rate of 10 they need 8.3 places a second.
    let (leases, _) = subscribed(&site, near(0)..near(125), 16).await;
    let limits = site.client.limits();
    limits.set_overlay(Some(&Overlay {
        global: RATE as u32,
        network: 0,
        rates: Vec::new(),
    }));
    let mut application = Application::new(&site);
    application.reads(near(125)..near(145));
    if let Some(size) = unit {
        application.units(near(149), size);
    }
    sleep(secs(120)).await;
    let from = Instant::now();
    sleep(secs(80)).await;
    let sent = site.sent(from);
    let renewals = count(&sent, SUBSCRIBE_COV, |_| true);
    assert!(sent.len() >= 80 * RATE - 1, "{unit:?}: {}", sent.len());
    let expected = sent.len() * places / 40;
    assert!(
        renewals.abs_diff(expected) <= 80 * RATE / 100,
        "{unit:?}: {renewals} of {}",
        sent.len()
    );
    limits.set_overlay(None);
    application.stop().await;
    drop(leases);
    site.stop().await;
}

by_case!(renewals_have_their_share in SHARES: beside_others, beside_one_unit, beside_short_units);

const MARGINS: [u64; 2] = [60, 30];

/// 1,000 subscriptions start together, and 200 units of nine come at once
/// after 260 s, when each subscription has been renewed or is about to be.
async fn many_units_at_once_end_no_subscription(margin: u64) {
    let what = format!("{margin} s");
    let limits = RequestLimits::new(10);
    let from = Instant::now();
    let site = site(near(0)..near(120), options(secs(margin)), limits).await;
    let (leases, _) = subscribed(&site, near(0)..near(100), 10).await;
    sleep_until(from + secs(260)).await;
    let mut application = Application::new(&site);
    for n in (0..20).cycle().take(200) {
        application.unit(near(100 + n), 9);
    }
    application.done().await;
    application.stop().await;
    sleep(secs(300)).await;
    none_ended(&site, leases.len(), &what);
    assert!(leases.iter().all(is_subscribed), "{what}");
    keep_the_rate(&site.sent(from), RATE, &what);
    drop(leases);
    site.stop().await;
}

by_case!(many_units_at_once_end_no_subscription in MARGINS: a_minute, half_a_minute);

const SIZES: [usize; 2] = [3, 9];

/// A site of 63 devices with 16 subscriptions each, 20 of them also polled
/// every 5 s, and units one after another for a quarter of an hour: no poll
/// waits longer than 10 s, none ends, and units and polls have as many places
/// as each other.
async fn units_and_polls_beside_subscriptions(size: usize) {
    let limits = RequestLimits::new(10);
    let site = site(near(0)..near(64), options(secs(60)), limits).await;
    let hub = Hub::new(site.client.clone(), polling(secs(5))).unwrap();
    let polls = polled(&hub, near(0)..near(20));
    let (leases, _) = subscribed(&site, near(0)..near(63), 16).await;
    sleep(secs(300)).await;
    let from = Instant::now();
    let mut application = Application::new(&site);
    application.units(near(63), size);
    sleep(secs(900)).await;
    application.stop().await;
    let sent = site.sent(from);
    let longest = between_polls(&sent, near(0)..near(20));
    let units = count(&sent, RP, |n| n == near(63));
    let polled = count(&sent, RPM, |_| true);
    assert!(longest <= secs(5 + 10), "{size}: {longest:?}");
    assert!(
        units.abs_diff(polled) * 20 <= polled,
        "{size}: {units} and {polled}"
    );
    none_ended(&site, leases.len(), &format!("{size}"));
    assert!(leases.iter().all(is_subscribed), "{size}");
    drop((leases, polls));
    assert!(hub.shutdown(HOUR).await);
    drop(hub);
    site.stop().await;
}

by_case!(units_and_polls_beside_subscriptions in SIZES: three, nine);

/// Two hubs share the limits: one has 1,200 subscriptions of 300 s and a
/// margin of 60 s, and one 40 of 60 s with a margin of 6 s.
#[tokio::test(start_paused = true)]
async fn two_hubs_on_one_set_of_limits_end_no_subscription() {
    let limits = RequestLimits::new(10);
    let site = site(near(0)..near(120), options(secs(60)), limits).await;
    let short = WatchOptions {
        lifetime: Lifetime::new(60).unwrap(),
        ..options(secs(6))
    };
    let hub = Hub::new(site.client.clone(), short).unwrap();
    let mut application = Application::new(&site);
    application.reads(near(100)..near(120));
    let quick = polled(&hub, near(0)..near(40));
    let (leases, _) = subscribed(&site, near(0)..near(100), 12).await;
    sleep(secs(900)).await;
    none_ended(&site, leases.len() + quick.len(), "two hubs");
    assert!(leases.iter().chain(&quick).all(is_subscribed));
    application.stop().await;
    drop((leases, quick));
    assert!(hub.shutdown(HOUR).await);
    drop(hub);
    site.stop().await;
}

/// 320 subscriptions need 80 renewals a minute, and the rate drops to 60
/// requests a minute, for which 20 others wait at all times. These have every
/// fourth place still. A renewal that would come too late isn't sent, and its
/// point is polled, live as before, until the next start.
#[tokio::test(start_paused = true)]
async fn more_renewals_than_the_rate_carries() {
    let limits = RequestLimits::new(10);
    let site = site(near(0)..near(40), options(secs(60)), limits).await;
    let mut application = Application::new(&site);
    let (leases, _) = subscribed(&site, near(0)..near(20), 16).await;
    site.client.limits().set_overlay(Some(&Overlay {
        global: 1,
        network: 0,
        rates: Vec::new(),
    }));
    application.reads(near(20)..near(40));
    // The first are late after a lifetime.
    let from = Instant::now();
    sleep(secs(1_800)).await;
    let sent = site.sent(from);
    assert!(sent.len() >= 1_799, "{}", sent.len());
    keep_the_rate(&sent, 1, "too many");
    let (mut late, mut renewed) = (0, HashSet::new());
    for ((n, _), at) in &site.devices.locked().subscribed {
        for two in at.windows(2) {
            // Or it starts again, 300 s after the renewal was given up.
            let ((last, ends), (at, _)) = (two[0], two[1]);
            assert!(at < ends || at >= ends + secs(300), "{:?}", at - last);
            late += usize::from(at >= ends);
            if at < ends {
                renewed.insert((*n, at));
            }
        }
    }
    assert!(late > 0 && renewed.len() > late, "{late} late");
    let others = sent.split(|one| !renewed.contains(&(one.to, one.at)));
    let row = others.map(<[Sent]>::len).max();
    assert_eq!(row, Some(3), "in a row");
    let mut lapsed = 0;
    for lease in &leases {
        let now = lease.snapshot();
        assert_eq!(now.state, Phase::Live, "{now:?}");
        if matches!(now.why, Some(Why::Lapsed(_))) {
            assert_eq!(now.source, Some(Source::Poll), "{now:?}");
            lapsed += 1;
        }
    }
    assert!(lapsed > 0 && count(&sent, RPM, |_| true) > 0);
    application.stop().await;
    drop(leases);
    site.stop().await;
}
