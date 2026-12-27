//! The second read of a point whose check read disagreed (#3137, #3188): it
//! goes no sooner than a poll interval after the first came back, though two
//! polls can lie close together, so a notification under way is no silence,
//! and a subscription that is silent is still found.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_client::client::ClientOptions;
use bacnet_types::primitives::PropertyValue;
use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::Why;
use super::hub::{Lease, Snapshot, Source, WatchOptions};
use super::test_lab::{LAB, Lab, RPM, ai, lab_at, nc, object, settle};

/// The poll interval of these tests, and the check interval.
const EVERY: Duration = Duration::from_secs(5);

/// How late a job goes at most: the hub looks every 250 ms.
const TICK: Duration = Duration::from_millis(250);

/// A lab that polls and checks every [`EVERY`], whose device takes `takes`
/// to answer an RPM; AI 1 subscribed there, and once it is, the instant of
/// a poll. NC 1 is polled beside it if `beside`.
async fn checked(takes: Duration, beside: bool) -> (Lab, Lease, Option<Lease>, Instant) {
    let options = WatchOptions {
        poll_every: EVERY,
        poll_floor: EVERY,
        check_every: Some(EVERY),
        ..WatchOptions::default()
    };
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_secs(10))
        .with_apdu_retries(0);
    let lab = Lab::start_asking(options, ClientOptions::default(), requests).await;
    *lab.quirks.rpm_takes.lock().unwrap() = takes;
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    let polled = beside.then(|| lab.hub.watch(object(nc(1))).unwrap());
    while lease.snapshot().checks < 2 {
        settle().await;
    }
    let at = *lab.sent_at(RPM).last().unwrap();
    (lab, lease, polled, at)
}

/// Change AI 1 on the device, its notification lost on the way.
async fn silently(lab: &Lab, value: f32) {
    lab.quirks.drop_cov.store(true, Ordering::Relaxed);
    let value = PropertyValue::Real(value);
    lab.server
        .set_present_value_local(&ai(1), value)
        .await
        .unwrap();
}

/// A check that waits at the device's gate for nearly the whole interval
/// and then reads a change 50 ms before the next poll is due, AI 1's
/// notification of it 200 ms behind if it `comes`. The snapshot 50 ms after
/// the next poll was answered, and when the change was read.
async fn read_just_before_a_poll(comes: bool) -> (Lab, Lease, Option<Lease>, Instant) {
    let takes = Duration::from_millis(50);
    let (lab, lease, polled, at) = checked(takes, true).await;
    tokio::time::sleep_until(at + EVERY - TICK).await;
    let gate = lab.client.limits().gate(&lab_at());
    let held = gate.acquire_owned().await.unwrap();
    tokio::time::sleep_until(at + EVERY + Duration::from_millis(4_900)).await;
    silently(&lab, 36.0).await;
    drop(held);
    let read = at + EVERY + Duration::from_millis(4_950);
    tokio::time::sleep_until(at + 2 * EVERY + Duration::from_millis(100)).await;
    let polls = lab.sent_at(RPM);
    let last = &polls[polls.len() - 2..];
    let gap = last[1] - last[0];
    assert!(gap <= Duration::from_millis(100), "polls {gap:?} apart");
    let snapshot = lease.snapshot();
    assert_eq!((snapshot.checks, snapshot.silences), (3, 0), "{snapshot:?}");
    if comes {
        tokio::time::sleep_until(read + Duration::from_millis(200)).await;
        lab.notify(lease.shared.process, LAB, ai(1), 36.0);
    }
    (lab, lease, polled, read)
}

fn subscribed(snapshot: &Snapshot) -> bool {
    snapshot.source == Some(Source::Cov)
}

/// How long after `from` the hub found AI 1's subscription silent.
async fn found_silent(lease: &Lease, from: Instant) -> Duration {
    for _ in 0..1_000 {
        let snapshot = lease.snapshot();
        if snapshot.why == Some(Why::Silent) {
            assert_eq!(snapshot.silences, 1);
            return from.elapsed();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never found silent: {:?}", lease.snapshot());
}

/// A healthy subscription whose notification comes after the next poll was
/// answered isn't silent: that poll leaves the point out, and by the one
/// after it the notification has come.
#[tokio::test(start_paused = true)]
async fn a_notification_behind_a_late_check_is_no_silence() {
    let (lab, lease, polled, _) = read_just_before_a_poll(true).await;
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let snapshot = lease.snapshot();
        assert_eq!(snapshot.silences, 0, "{snapshot:?}");
        assert!(subscribed(&snapshot), "{snapshot:?}");
    }
    assert!(lease.snapshot().checks > 10, "it is checked on");
    drop((lease, polled));
    settle().await;
    lab.stop().await;
}

/// The same with no notification at all: the poll after the one that left
/// the point out finds the silence, an interval after the first read.
#[tokio::test(start_paused = true)]
async fn a_silence_found_by_a_late_check_is_confirmed_an_interval_later() {
    let (lab, lease, polled, read) = read_just_before_a_poll(false).await;
    let waited = found_silent(&lease, read).await;
    let polled_at = EVERY + Duration::from_millis(100);
    assert!(waited.abs_diff(polled_at) <= TICK, "{waited:?}");
    drop((lease, polled));
    settle().await;
    lab.stop().await;
}

/// How long a silence takes to find when the device takes a second to
/// answer: beside polled points, the poll due before the interval is over
/// leaves the point out and the one after it finds it, two intervals after
/// the check that disagreed went; alone, a poll goes for it as soon as the
/// interval is over.
#[tokio::test(start_paused = true)]
async fn a_silence_is_found_within_two_intervals_of_the_check() {
    let takes = Duration::from_secs(1);
    for (beside, found) in [(true, 2 * EVERY + takes), (false, EVERY + 2 * takes)] {
        let (lab, lease, polled, at) = checked(takes, beside).await;
        silently(&lab, 36.0).await;
        let next = at + EVERY;
        tokio::time::sleep_until(next).await;
        let waited = found_silent(&lease, next).await;
        assert!(waited.abs_diff(found) <= TICK, "{beside}: {waited:?}");
        drop((lease, polled));
        settle().await;
        lab.stop().await;
    }
}
