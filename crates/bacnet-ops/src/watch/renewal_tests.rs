//! When the renewals of a watch's subscriptions go (#3241), beside all else
//! that waits for the client's limits. On paused time, with every frame that a
//! device is sent seen on the link.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_client::client::outcome::{Origin, Service};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::primitives::PropertyValue;
use bacnet_types::request_settings::RequestSettings;
use bacnet_types::sync::MutexExt;
use tokio::time::{Instant, sleep, sleep_until};

use super::hub::{Hub, Source, WatchOptions};
use super::origin_tests::recorded;
use super::test_lab::{Lab, SUBSCRIBE_COV, ai, lab_at, object, settle};
use super::test_site::{NEAR, Site};
use crate::limits::{Overlay, RequestLimits};

mod load;
mod routed;

const fn secs(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

/// The first renewal of each subscription has a time of its own, from one
/// count for all hubs on the client. One that starts again is counted anew.
/// Each later renewal goes 240 s after the last.
#[tokio::test(start_paused = true)]
async fn subscriptions_have_first_renewals_at_times_of_their_own() {
    let lab = Lab::start(WatchOptions::default()).await;
    let start = Instant::now();
    let first = lab.hub.watch(object(ai(1))).unwrap();
    settle().await;
    let another = Hub::new(lab.client.clone(), WatchOptions::default()).unwrap();
    let second = another.watch(object(ai(2))).unwrap();
    // The first one's second renewal is refused, and it starts again after
    // 300 s.
    sleep_until(start + secs(380)).await;
    lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
    sleep(secs(20)).await;
    lab.quirks.refuse_cov.store(false, Ordering::Relaxed);
    assert_eq!(first.snapshot().source, Some(Source::Poll));
    sleep_until(start + secs(1_000)).await;
    let sent = lab.sent_at(SUBSCRIBE_COV).into_iter();
    let sent: Vec<_> = sent.map(|at| (at - start).as_secs()).collect();
    // Of 240 s 0.618, 0.236 and 0.854.
    let [one, two, again] = [148, 56, 388 + 300 + 205];
    let expected = [0, 0, two, one, two + 240, one + 240, two + 480];
    assert_eq!(sent[..7], expected);
    assert_eq!(sent[7..], [388 + 300, two + 720, again]);
    drop((first, second, another));
    lab.stop().await;
}

/// Each point's value changes every 10 s, and each notification says how long
/// its subscription still lasts. The renewals wait for the device 20 s each
/// time, and none is made twice for that.
#[tokio::test(start_paused = true)]
async fn points_that_notify_while_their_renewals_wait_are_renewed_once() {
    let lab = Lab::start(WatchOptions::default()).await;
    lab.client.limits().renew_together();
    let start = Instant::now();
    let leases = [1, 2, 3].map(|n| lab.hub.watch(object(ai(n))).unwrap());
    settle().await;
    let changes = async {
        for step in 1..80_u8 {
            sleep_until(start + secs(u64::from(step) * 10)).await;
            for n in 1..=3 {
                let (point, value) = (ai(n), PropertyValue::Real(f32::from(step) + 20.0));
                let set = lab.server.set_present_value_local(&point, value);
                set.await.unwrap();
            }
        }
    };
    let holds = async {
        // Each renewal is due 240 s after the last, which went 20 s late.
        for due in [240, 500, 760] {
            sleep_until(start + secs(due - 5)).await;
            let turn = lab.client.limits().turn(&lab_at()).await.unwrap();
            sleep_until(start + secs(due + 20)).await;
            drop(turn);
        }
    };
    tokio::join!(changes, holds);
    let sent = lab.sent_at(SUBSCRIBE_COV).into_iter();
    let sent: Vec<_> = sent.map(|at| (at - start).as_secs()).collect();
    let once = [0, 260, 520, 780].map(|at| [at; 3]).concat();
    assert_eq!(sent, once);
    drop(leases);
    lab.stop().await;
}

/// Without a rate a device's renewals go when each is due, one at a time.
#[tokio::test(start_paused = true)]
async fn without_a_rate_renewals_go_as_they_are_due() {
    let site = Site::start_with(
        &[NEAR],
        WatchOptions::default(),
        RequestSettings::default(),
        RequestLimits::new(0),
    )
    .await;
    site.client.limits().renew_together();
    let start = Instant::now();
    let leases = site.watch(NEAR, 3);
    sleep(secs(200)).await;
    site.device(NEAR, |device| device.late = secs(1));
    sleep(secs(500)).await;
    let sent = site.sent(start).into_iter();
    let sent = sent.filter(|one| one.service == SUBSCRIBE_COV);
    let sent: Vec<_> = sent.map(|one| (one.at - start).as_secs()).collect();
    assert_eq!(sent, [0, 0, 0, 240, 241, 242, 481, 482, 483]);
    drop(leases);
    site.stop().await;
}

/// Four renewals are due at once, for which there is a place a second. The
/// second one's point is let go of while its renewal waits: that is never
/// sent, and the others go a place earlier for it.
#[tokio::test(start_paused = true)]
async fn one_that_is_stopped_while_its_renewal_waits_gives_its_place_back() {
    let site = Site::start_with(
        &[NEAR],
        WatchOptions::default(),
        RequestSettings::default(),
        RequestLimits::new(0),
    )
    .await;
    let limits = site.client.limits();
    limits.renew_together();
    let start = Instant::now();
    let mut leases = site.watch(NEAR, 4);
    sleep(secs(200)).await;
    limits.set_overlay(Some(&Overlay {
        global: 1,
        network: 0,
        rates: Vec::new(),
    }));
    sleep_until(start + Duration::from_millis(240_500)).await;
    drop(leases.remove(1));
    sleep(secs(20)).await;
    let after = |at: &Instant| (*at - start).as_secs();
    let subscribed = site.devices.locked().subscribed.clone();
    let asked = subscribed.values().map(|times| {
        let asked = times.iter().map(|(at, _)| after(at));
        asked.collect::<Vec<_>>()
    });
    let asked: Vec<_> = asked.collect();
    assert_eq!(asked, [vec![0, 240], vec![0], vec![0, 241], vec![0, 242]]);
    let sent = site.sent(start + secs(200));
    let sent: Vec<_> = sent.iter().map(|one| after(&one.at)).collect();
    assert_eq!(sent, [240, 241, 242, 243], "the cancel is the last");
    drop(leases);
    site.stop().await;
}

/// A renewal's record says that the client made the request for itself, and
/// the limits' meter counts it.
#[tokio::test(start_paused = true)]
async fn a_renewal_is_recorded_as_one_and_metered() {
    let (client, mut records) = recorded();
    let lab = Lab::start_with(WatchOptions::default(), client).await;
    lab.client.limits().renew_together();
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    sleep(secs(239)).await;
    let mut origins = || {
        let subscribe = Service::Confirmed(ConfirmedServiceChoice::SUBSCRIBE_COV);
        let records = std::iter::from_fn(|| records.try_recv().ok());
        let records = records.filter(|record| record.service == subscribe);
        records.map(|record| record.origin).collect::<Vec<_>>()
    };
    assert_eq!(origins(), [Origin::Caller]);
    assert_eq!(lab.client.limits().recent(), 0);
    sleep(secs(2)).await;
    assert_eq!(origins(), [Origin::CovRenewal]);
    assert_eq!(lab.client.limits().recent(), 1);
    drop(lease);
    lab.stop().await;
}
