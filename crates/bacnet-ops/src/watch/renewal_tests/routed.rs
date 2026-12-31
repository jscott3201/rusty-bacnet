//! Subscriptions behind a router, where one request goes at a time, beside an
//! application's reads there and what it does on the local network.

use std::collections::HashSet;
use std::time::Duration;

use bacnet_types::sync::MutexExt;
use tokio::time::{Instant, sleep};

use super::load::{
    Application, between_polls, is_subscribed, near, none_ended, options, polled, polling, site,
    subscribed,
};
use super::secs;
use crate::limits::{Overlay, RequestLimits};
use crate::watch::hub::Hub;
use crate::watch::test_cases::by_case;
use crate::watch::test_lab::{RP, SUBSCRIBE_COV};
use crate::watch::test_site::{NEAR, Sent, Site};

/// How late the devices behind the router answer.
const LATE: Duration = Duration::from_millis(150);

fn slow(site: &Site, devices: impl IntoIterator<Item = u8>) {
    for n in devices {
        site.device(n, |device| device.late = LATE);
    }
}

/// The longest between two reads of device `n`.
fn between_reads(sent: &[Sent], n: u8) -> Duration {
    let reads = sent.iter().filter(|one| (one.service, one.to) == (RP, n));
    let reads: Vec<_> = reads.map(|one| one.at).collect();
    let gaps = reads.windows(2).map(|two| two[1] - two[0]);
    gaps.max().expect("reads")
}

/// How many points of each of 30 devices are subscribed as a part begins, how
/// many subscriptions there are at all as it ends, and within how many seconds
/// they are made, if it is a part of the start.
type Part = (u32, usize, Option<u64>);

/// The start of 16 for each device in two halves, which have an hour between
/// them, and what follows it.
const PARTS: [Part; 3] = [
    (0, 240, Some(1_700)),
    (8, 480, Some(1_900)),
    (16, 480, None),
];

/// 480 subscriptions behind a router, two of an application's reads there that
/// always wait, and units of nine on the local network one after another. No
/// subscription ends, and the reads and the polls there go on: while they are
/// made, which takes 53 minutes, and for a quarter of an hour after it.
///
/// It is one run in three parts, to share the time (#3323). The first is how
/// the run begins. For each other, what the parts before it made is made
/// without a rate, which takes less long, and then all goes on as in the run.
async fn subscriptions_behind_a_router_beside_local_units(part: Part) {
    subscriptions_beside_local_units(part, false).await;
}

/// Where the polled devices are `timeless`, each is asked alone when it
/// restarted (#3233), an hour after its first poll: that is ten turns of the
/// router more, all within two minutes. So the polls have most of that hour
/// for themselves, which takes less long, and it ends in the quarter of an
/// hour after the start.
async fn subscriptions_beside_local_units((ready, made, within): Part, timeless: bool) {
    let devices = (1..=32).chain([near(0)]);
    let site = site(devices, options(secs(60)), RequestLimits::new(0)).await;
    slow(&site, 1..=32);
    for n in 1..=10 {
        site.device(n, |device| device.timeless = timeless);
    }
    let hub = Hub::new(site.client.clone(), polling(secs(10))).unwrap();
    let polls = polled(&hub, 1..=10);
    if timeless {
        sleep(secs(2_900)).await;
        // The client forgot those that nothing was sent to.
        for n in 11..=32 {
            site.announce(n).await;
        }
    }
    // This has to end before the client forgets devices 31 and 32, after 10 to
    // 15 minutes: the application's reads there fail then. It takes 219 s at most.
    let (mut leases, _) = subscribed(&site, 1..=30, ready).await;
    let mut application = Application::new(&site);
    application.reads([31, 32]);
    application.units(near(0), 9);
    site.client.limits().set_overlay(Some(&Overlay {
        global: 10,
        network: 0,
        rates: Vec::new(),
    }));
    let mut from = Instant::now();
    let polled = if let Some(within) = within {
        let rest = (1..=30).flat_map(|n| (ready + 1..=16).map(move |input| (n, input)));
        leases.extend(rest.map(|(n, input)| site.lease(n, input)));
        while leases.iter().filter(|lease| is_subscribed(lease)).count() < made {
            assert!(from.elapsed() < secs(within));
            sleep(secs(1)).await;
        }
        secs(180)
    } else {
        // What waited for the start to be over has gone.
        sleep(secs(120)).await;
        from = Instant::now();
        sleep(secs(900)).await;
        secs(if timeless { 60 } else { 40 })
    };
    // Each is of a lease, and the answer to one more may be on its way.
    let own: HashSet<_> = leases.iter().map(|lease| lease.shared.process).collect();
    let asked: Vec<_> = site.devices.locked().subscribed.keys().copied().collect();
    let is_own = |(_, process): &(u8, u32)| own.contains(process);
    assert!(asked.iter().all(is_own), "one is of no lease");
    let asked = asked.len();
    let most = leases.len().min(made + 1);
    assert!((made..=most).contains(&asked), "{asked} of {made}");
    none_ended(&site, asked, "behind the router");
    let sent = site.sent(from);
    // One request goes there at a time, and beside the units five go in 2 s.
    let polls_apart = between_polls(&sent, 1..=10);
    assert!(polls_apart <= polled, "{polls_apart:?} between two polls");
    let reads = [31, 32].map(|n| between_reads(&sent, n));
    assert!(reads.iter().all(|time| *time <= secs(7)), "{reads:?}");
    let asked_once = |n| {
        let alone = sent.iter().filter(|one| (one.service, one.to) == (RP, n));
        alone.count() == 1
    };
    assert!(!timeless || (1..=10).all(asked_once), "each is asked once");
    let waited = application.stop().await;
    assert!(waited <= secs(1), "a local unit waited {waited:?}");
    drop((leases, polls));
    assert!(hub.shutdown(secs(600)).await);
    drop(hub);
    site.stop().await;
}

by_case!(subscriptions_behind_a_router_beside_local_units in PARTS:
    first_half_of_the_start, second_half_of_the_start, after_the_start);

#[tokio::test(start_paused = true)]
async fn subscriptions_of_devices_that_dont_say_when_they_restarted() {
    subscriptions_beside_local_units(PARTS[2], true).await;
}

/// How many points of each of 30 devices behind a router are subscribed, and
/// how many places its other requests have in 300 s.
const PLACES: [(u32, usize); 2] = [(0, 300), (16, 188)];

/// Beside units on the local network that follow each other without a pause, a
/// network behind a router has one place a second for requests that always wait
/// there, and 0.6 where its renewals need two. The documentation of the limits
/// names both as measured, and this holds it to that. It is no rule: both are
/// due to change with #3303, and the documentation with them.
async fn places_of_a_network_beside_local_units((inputs, places): (u32, usize)) {
    let devices = (1..=32).chain([near(0)]);
    // They start without a rate, which takes less long.
    let site = site(devices, options(secs(60)), RequestLimits::new(0)).await;
    slow(&site, 1..=32);
    let (leases, _) = subscribed(&site, 1..=30, inputs).await;
    let mut application = Application::new(&site);
    application.reads([31, 32]);
    application.units(near(0), 9);
    site.client.limits().set_overlay(Some(&Overlay {
        global: 10,
        network: 0,
        rates: Vec::new(),
    }));
    // Every subscription has had its first renewal.
    sleep(secs(300)).await;
    let after = Instant::now();
    sleep(secs(300)).await;
    let sent = site.sent(after).into_iter();
    let own = sent.filter(|one| one.to < NEAR && one.service != SUBSCRIBE_COV);
    let own = own.count();
    assert!(own.abs_diff(places) <= 15, "{inputs}: {own} in 300 s");
    application.stop().await;
    drop(leases);
    site.stop().await;
}

by_case!(places_of_a_network_beside_local_units in PLACES: no_renewals, two_a_second);

/// How long units of device 13 behind the router waited at most, and the most
/// requests that went there between two of them, while two of an application's
/// reads there and 100 on the local network always wait, and `inputs` points
/// of each of ten devices there are subscribed.
async fn between_units(inputs: u32) -> (Duration, usize) {
    let devices = (1..=13).chain(near(0)..near(100));
    let site = site(devices, options(secs(60)), RequestLimits::new(10)).await;
    slow(&site, 1..=13);
    let mut application = Application::new(&site);
    application.reads(near(0)..near(100));
    application.reads([11, 12]);
    let (leases, _) = subscribed(&site, 1..=10, inputs).await;
    let after = Instant::now();
    // The client may have forgotten it by now.
    site.announce(13).await;
    application.units(13, 9);
    sleep(secs(900)).await;
    none_ended(&site, leases.len(), "behind the router");
    let mut sent = site.sent(after);
    sent.retain(|one| one.to < NEAR);
    let others = sent.split(|one| one.to == 13);
    let most = others.map(<[Sent]>::len).max();
    let waited = application.stop().await;
    drop(leases);
    site.stop().await;
    (waited, most.expect("units"))
}

/// 160 subscriptions behind a router, and units there one after another. No
/// subscription ends, and a unit waits for one renewal more at most than it
/// waits without any.
#[tokio::test(start_paused = true)]
async fn units_behind_a_router_beside_many_local_requests() {
    let (waited, between) = between_units(16).await;
    let (alone, others) = between_units(0).await;
    assert!(between <= others + 1, "{between} and {others}");
    assert!(waited <= alone + LATE, "{waited:?} and {alone:?}");
}
