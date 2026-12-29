//! Subscriptions behind a router, where one request goes at a time, beside an
//! application's reads there and what it does on the local network.

use std::time::Duration;

use tokio::time::{Instant, sleep};

use super::load::{
    Application, between_polls, near, none_ended, options, polled, polling, site, subscribed,
};
use super::secs;
use crate::limits::RequestLimits;
use crate::watch::hub::Hub;
use crate::watch::test_lab::RP;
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

/// 480 subscriptions behind a router, two of an application's reads there that
/// always wait, and units of nine on the local network one after another. No
/// subscription ends, and the reads and the polls there go on.
#[tokio::test(start_paused = true)]
async fn subscriptions_behind_a_router_beside_local_units() {
    let devices = (1..=32).chain([near(0)]);
    let site = site(devices, options(secs(60)), RequestLimits::new(10)).await;
    slow(&site, 1..=32);
    let hub = Hub::new(site.client.clone(), polling(secs(10))).unwrap();
    let polls = polled(&hub, 1..=10);
    let mut application = Application::new(&site);
    application.reads([31, 32]);
    application.units(near(0), 9);
    let from = Instant::now();
    let (leases, _) = subscribed(&site, 1..=30, 16).await;
    let start = site.sent(from);
    // What waited for the start to be over has gone.
    sleep(secs(120)).await;
    let after = Instant::now();
    sleep(secs(900)).await;
    none_ended(&site, leases.len(), "behind the router");
    let sent = site.sent(after);
    // One request goes there at a time, and beside the units five go in 2 s.
    for (sent, polled) in [(&start, secs(180)), (&sent, secs(40))] {
        let polls = between_polls(sent, 1..=10);
        assert!(polls <= polled, "{polls:?} between two polls");
        let reads = [31, 32].map(|n| between_reads(sent, n));
        assert!(reads.iter().all(|time| *time <= secs(7)), "{reads:?}");
    }
    let waited = application.stop().await;
    assert!(waited <= secs(1), "a local unit waited {waited:?}");
    drop((leases, polls));
    assert!(hub.shutdown(secs(600)).await);
    drop(hub);
    site.stop().await;
}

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
