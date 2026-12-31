//! Check reads of subscribed points (#3137): a device that stops
//! notifying is seen within one check interval and, as its answers take no
//! time here, one poll interval (`suspect_tests.rs` has answers that do), a
//! change is weighed by the subscription's increment against what the
//! device last reported, a notification or a value back between the two
//! reads clears the suspicion, a failed check is only counted, a start
//! leaves nothing from before its first read to judge by but keeps a
//! notification that came before it ended, a point found silent again
//! waits longer to subscribe, and checks keep to the device's gate and the
//! client's rate.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::BytesMut;
use tokio::time::Instant;

use super::hub::{Lease, Phase, Reads, Snapshot, Source, WatchOptions};
use super::stream_tests::{latest, number, until};
use super::test_lab::{Lab, RP, RPM, SUBSCRIBE_COV, ai, lab_at, object, oid, settle};
use super::{PointOptions, State, Update, Via, Watch, Why};
use crate::limits::Overlay;

/// The check interval of these tests.
const EVERY: Duration = Duration::from_secs(30);

/// A lab whose hub checks every subscribed point every [`EVERY`].
async fn checking() -> Lab {
    checking_with(WatchOptions::default()).await
}

/// [`checking`], with `options` otherwise.
async fn checking_with(options: WatchOptions) -> Lab {
    let options = WatchOptions {
        check_every: Some(EVERY),
        ..options
    };
    Lab::start(options).await
}

/// A watch of `object`, once it is subscribed: its first update so.
async fn subscribed(lab: &Lab, options: PointOptions, object: ObjectIdentifier) -> (Watch, Update) {
    let watch = lab.hub.stream([]).unwrap();
    watch
        .control()
        .add_with([(super::test_lab::object(object), options)])
        .unwrap();
    let mut watch = watch;
    let update = until(&mut watch, |u| u.state == State::Subscribed).await;
    (watch, update)
}

/// Change the lab device's `object` to `value` with its notifications lost
/// on the way: a device whose subscription stopped notifying.
pub(super) async fn silently(lab: &Lab, object: ObjectIdentifier, value: PropertyValue) {
    lab.quirks.drop_cov.store(true, Ordering::Relaxed);
    match value {
        PropertyValue::Real(_) => lab.server.set_present_value_local(&object, value).await,
        // BV 1 takes commands: written as a client would.
        value => {
            let mut buf = BytesMut::new();
            bacnet_encoding::primitives::encode_property_value(&mut buf, &value).unwrap();
            let pv = PropertyIdentifier::PRESENT_VALUE;
            let low = lab.client.low_level();
            low.write_property(&[2u8][..], object, pv, None, buf.to_vec(), None)
                .await
        }
    }
    .unwrap();
}

fn is_silent(update: &Update) -> bool {
    matches!(update.state, State::Polled { why: Why::Silent })
}

pub(super) fn is_check(update: &Update) -> bool {
    update.via == Some(Via::Check)
}

/// Wait, a quarter second at a time, until `lease`'s snapshot passes
/// `test`; past a subscription's lifetime and then some, by the paused
/// clock, fail.
pub(super) async fn watching(lease: &Lease, test: fn(&Snapshot) -> bool) {
    let bound = WatchOptions::default().lifetime.duration() + Duration::from_secs(10);
    let wait = async {
        while !test(&lease.snapshot()) {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    if tokio::time::timeout(bound, wait).await.is_err() {
        panic!(
            "no snapshot passed within {bound:?}: {:?}",
            lease.snapshot()
        );
    }
}

/// Give the lab device's AI 1 a COV_Increment of `increment`, written as a
/// client would.
pub(super) async fn increment(lab: &Lab, increment: f32) {
    let mut buf = BytesMut::new();
    bacnet_encoding::primitives::encode_app_real(&mut buf, increment);
    let property = PropertyIdentifier::COV_INCREMENT;
    let low = lab.client.low_level();
    low.write_property(&[2u8][..], ai(1), property, None, buf.to_vec(), None)
        .await
        .unwrap();
}

/// A subscribed point whose device stops notifying: the check read that
/// first finds the change delivers it and the point stays subscribed; the
/// device's next poll reads it again and, the change still unnotified,
/// polls it, saying so, within one check interval and one poll interval.
/// The silence is counted, and the point subscribed again after the
/// backoff a failed renewal takes.
#[tokio::test(start_paused = true)]
async fn a_device_that_stops_notifying_is_seen_within_a_check_and_a_poll() {
    let lab = checking().await;
    let (mut watch, _) = subscribed(&lab, PointOptions::default(), ai(1)).await;
    let from = Instant::now();
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    let suspect = until(&mut watch, is_check).await;
    assert_eq!(suspect.state, State::Subscribed);
    assert_eq!((number(&suspect), suspect.silences), (Some(36.0), 0));
    let at = Instant::now();
    let silent = until(&mut watch, is_silent).await;
    let poll = WatchOptions::default().poll_every;
    let waited = at.elapsed();
    assert!(
        waited >= poll && waited <= poll + Duration::from_secs(1),
        "{waited:?}"
    );
    assert!(
        from.elapsed() <= EVERY + poll + Duration::from_secs(1),
        "{:?}",
        from.elapsed()
    );
    assert_eq!(number(&silent), Some(36.0));
    assert_eq!(silent.via, Some(Via::Check));
    assert_eq!((silent.silences, silent.check_failures), (1, 0));
    let at = Instant::now();
    let again = until(&mut watch, |u| u.state == State::Subscribed).await;
    let waited = at.elapsed();
    let backoff = WatchOptions::default().retry_cov.first;
    assert!(
        waited >= backoff && waited <= backoff + Duration::from_secs(1),
        "{waited:?}"
    );
    assert_eq!(lab.sent(SUBSCRIBE_COV, at), 1, "subscribed again");
    assert_eq!(again.silences, 1);
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// A change within the object's COV_Increment, which the device needn't
/// report, is no silence: the check read delivers it and the point stays
/// subscribed. A change past it is one. The increment comes from the first
/// read, which the hub's reads ask for only because checks need it.
#[tokio::test(start_paused = true)]
async fn a_change_past_the_objects_increment_is_a_silence() {
    let options = WatchOptions {
        reads: Reads::value(),
        ..WatchOptions::default()
    };
    let lab = checking_with(options).await;
    increment(&lab, 1.0).await;
    let (mut watch, _) = subscribed(&lab, PointOptions::default(), ai(1)).await;
    let lease = lab.hub.watch(super::test_lab::object(ai(1))).unwrap();
    let rows = lease.snapshot().rows;
    let shown = rows
        .iter()
        .any(|(p, _)| *p == PropertyIdentifier::COV_INCREMENT);
    assert!(!shown, "read for the checks alone, not a row: {rows:?}");
    silently(&lab, ai(1), PropertyValue::Real(10.5)).await;
    let checked = until(&mut watch, is_check).await;
    assert_eq!(checked.state, State::Subscribed);
    assert_eq!((number(&checked), checked.silences), (Some(10.5), 0));
    silently(&lab, ai(1), PropertyValue::Real(12.0)).await;
    let silent = until(&mut watch, is_silent).await;
    assert_eq!((number(&silent), silent.silences), (Some(12.0), 1));
    drop((watch, lease));
    settle().await;
    lab.stop().await;
}

/// A value that wanders within the object's COV_Increment of the value the
/// device last reported, over several checks, is never a silence, though
/// each check is further from the one before than the increment.
#[tokio::test(start_paused = true)]
async fn a_value_wandering_within_the_increment_is_never_silent() {
    let options = WatchOptions {
        reads: Reads::value(),
        ..WatchOptions::default()
    };
    let lab = checking_with(options).await;
    increment(&lab, 1.0).await;
    let (mut watch, _) = subscribed(&lab, PointOptions::default(), ai(1)).await;
    // Each value as written, and as an update shows it.
    for (value, shown) in [(10.9, 10.9), (9.85, 9.85), (10.9, 10.9), (9.85, 9.85)] {
        silently(&lab, ai(1), PropertyValue::Real(value)).await;
        let checked = until(&mut watch, |u| is_check(u) && number(u) == Some(shown)).await;
        assert_eq!((checked.state, checked.silences), (State::Subscribed, 0));
    }
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// The device's notification of a change, handled after the check read
/// that found it: the read that follows agrees, and the point stays
/// subscribed.
#[tokio::test(start_paused = true)]
async fn a_notification_between_the_two_reads_clears_the_suspicion() {
    let lab = checking().await;
    let lease = lab.hub.watch(super::test_lab::object(ai(1))).unwrap();
    watching(&lease, |s| s.source == Some(Source::Cov)).await;
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    watching(&lease, |s| s.checks == 1).await;
    lab.quirks.drop_cov.store(false, Ordering::Relaxed);
    lab.notify(lease.shared.process, super::test_lab::LAB, ai(1), 36.0);
    watching(&lease, |s| s.via == Some(Via::Notification)).await;
    // No read confirms a suspicion the notification cleared: the next is
    // the check due, which agrees with the notification.
    let poll = WatchOptions::default().poll_every;
    tokio::time::sleep(poll + Duration::from_secs(1)).await;
    assert_eq!(lease.snapshot().checks, 1);
    watching(&lease, |s| s.checks == 2).await;
    tokio::time::sleep(poll + Duration::from_secs(1)).await;
    let snapshot = lease.snapshot();
    assert_eq!((snapshot.checks, snapshot.silences), (2, 0), "{snapshot:?}");
    assert_eq!(snapshot.source, Some(Source::Cov));
    drop(lease);
    settle().await;
    lab.stop().await;
}

/// A value back within the increment when the device's next poll reads it
/// again clears the suspicion.
#[tokio::test(start_paused = true)]
async fn a_value_back_on_the_confirming_read_clears_the_suspicion() {
    let lab = checking().await;
    increment(&lab, 1.0).await;
    let (mut watch, _) = subscribed(&lab, PointOptions::default(), ai(1)).await;
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    until(&mut watch, is_check).await;
    silently(&lab, ai(1), PropertyValue::Real(10.5)).await;
    let back = until(&mut watch, |u| is_check(u) && number(u) == Some(10.5)).await;
    assert_eq!((&back.state, back.silences), (&State::Subscribed, 0));
    tokio::time::sleep(WatchOptions::default().poll_every + Duration::from_secs(1)).await;
    let now = latest(&mut watch).await.unwrap_or(back);
    assert_eq!((now.state, now.silences), (State::Subscribed, 0));
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// A point's own increment, which the device's COV_Increment of zero
/// doesn't share, weighs its checks.
#[tokio::test(start_paused = true)]
async fn a_points_own_increment_weighs_its_checks() {
    let lab = checking().await;
    let own = PointOptions::default().with_cov_increment(2.0);
    let (mut watch, _) = subscribed(&lab, own, ai(1)).await;
    silently(&lab, ai(1), PropertyValue::Real(11.5)).await;
    let checked = until(&mut watch, |u| u.via == Some(Via::Check)).await;
    assert_eq!((checked.state, checked.silences), (State::Subscribed, 0));
    silently(&lab, ai(1), PropertyValue::Real(14.0)).await;
    let silent = until(&mut watch, is_silent).await;
    assert_eq!((number(&silent), silent.silences), (Some(14.0), 1));
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// A binary point has no increment: any change a check read finds is a
/// silence.
#[tokio::test(start_paused = true)]
async fn a_binary_point_is_silent_at_any_change() {
    let lab = checking().await;
    let bv = oid(ObjectType::BINARY_VALUE, 1);
    let (mut watch, first) = subscribed(&lab, PointOptions::default(), bv).await;
    assert_eq!(
        first.value.as_ref().and_then(crate::Value::as_bool),
        Some(false)
    );
    silently(&lab, bv, PropertyValue::Enumerated(1)).await;
    let silent = until(&mut watch, is_silent).await;
    assert_eq!(
        silent.value.as_ref().and_then(crate::Value::as_bool),
        Some(true)
    );
    assert_eq!(silent.silences, 1);
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// A check read the device leaves unanswered, though it is there, is
/// counted, and nothing else: the point stays subscribed, its value and its
/// time as the last notification left them, and the notifications that still
/// come are taken.
#[tokio::test(start_paused = true)]
async fn a_failed_check_is_counted_and_marks_nothing_stale() {
    let lab = checking().await;
    let (mut watch, first) = subscribed(&lab, PointOptions::default(), ai(1)).await;
    let value = PropertyIdentifier::PRESENT_VALUE;
    lab.silent(|silent| silent.property = Some((ai(1), value)));
    tokio::time::sleep(EVERY + Duration::from_secs(5)).await;
    let failed = latest(&mut watch).await.expect("an update with the count");
    assert_eq!(failed.check_failures, 1);
    assert_eq!(failed.state, State::Subscribed);
    assert_eq!((failed.updated, failed.via), (first.updated, first.via));
    assert_eq!(number(&failed), number(&first));
    lab.server
        .set_present_value_local(&ai(1), PropertyValue::Real(20.0))
        .await
        .unwrap();
    let notified = until(&mut watch, |u| u.via == Some(Via::Notification)).await;
    assert_eq!(
        (number(&notified), notified.state),
        (Some(20.0), State::Subscribed)
    );
    tokio::time::sleep(EVERY + Duration::from_secs(5)).await;
    let again = latest(&mut watch).await.expect("an update with the count");
    assert_eq!((again.check_failures, again.silences), (2, 0));
    assert_eq!(again.state, State::Subscribed);
    drop(watch);
    lab.silent(|silent| silent.property = None);
    settle().await;
    lab.stop().await;
}

/// A check read waits for the device's gate, and keeps to the client's
/// rate beside the application's own reads.
#[tokio::test(start_paused = true)]
async fn a_check_takes_the_devices_gate_and_the_clients_rate() {
    let lab = checking().await;
    let (mut watch, _) = subscribed(&lab, PointOptions::default(), ai(1)).await;
    settle().await;
    let held = lab.client.limits().turn(&lab_at()).await.unwrap();
    let from = Instant::now();
    tokio::time::sleep(EVERY + Duration::from_secs(10)).await;
    assert_eq!(lab.sent(RPM, from), 0, "no check while the gate is held");
    drop(held);
    let checked = until(&mut watch, |u| u.via == Some(Via::Check)).await;
    assert_eq!(lab.sent(RPM, from), 1);
    settle().await;

    // One request a second: the application reads all the while, the next
    // check due among them.
    let overlay = Overlay {
        global: 1,
        network: 0,
        rates: Vec::new(),
    };
    lab.client.limits().set_overlay(Some(&overlay));
    let device = super::stream_tests::lab_device(&lab).await;
    let from = Instant::now();
    let reading = tokio::spawn(async move {
        loop {
            device.read("ai:2").await.unwrap();
        }
    });
    let next = until(&mut watch, |u| {
        u.via == Some(Via::Check) && u.updated != checked.updated
    });
    next.await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    reading.abort();
    let mut times: Vec<Instant> = [RP, RPM]
        .into_iter()
        .flat_map(|service| lab.sent_at(service))
        .filter(|at| *at >= from)
        .collect();
    times.sort();
    assert!(times.len() > 20, "{}", times.len());
    assert_eq!(lab.sent(RPM, from), 1, "the check among them");
    for pair in times.windows(2) {
        let gap = pair[1] - pair[0];
        assert!(gap >= Duration::from_millis(999), "{gap:?} apart");
    }
    lab.client.limits().set_overlay(None);
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// Without check reads a silent device goes unseen: the point stays
/// subscribed with the value it last notified.
#[tokio::test(start_paused = true)]
async fn without_checks_a_silent_device_goes_unseen() {
    let lab = Lab::start(WatchOptions::default()).await;
    let mut watch = lab.hub.stream([object(ai(1))]).unwrap();
    let first = until(&mut watch, |u| u.state == State::Subscribed).await;
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    tokio::time::sleep(Duration::from_secs(120)).await;
    let from = Instant::now();
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(lab.sent(RPM, from), 0, "nothing read");
    let now = latest(&mut watch).await.unwrap_or(first);
    assert_eq!(now.state, State::Subscribed);
    assert_ne!(number(&now), Some(36.0));
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// A client's watch takes check reads from its settings, the poll interval
/// to an hour; it reads a value its own way, the object's COV_Increment
/// added to its first read for the checks.
#[tokio::test(start_paused = true)]
async fn a_clients_watch_takes_checks_from_its_settings() {
    use super::WatchSettings;
    let settings = WatchSettings::default();
    let poll = settings.poll_every;
    let every = |every| settings.clone().with_check_every(every).validate();
    assert!(every(poll - Duration::from_millis(1)).is_err());
    assert!(every(super::hub::MAX_POLL + Duration::from_secs(1)).is_err());
    assert!(every(poll).is_ok());

    let lab = Lab::start(WatchOptions::default()).await;
    let device = super::stream_tests::lab_device(&lab).await;
    let point = device.point("ai:1").unwrap();
    let settings = settings.clone().with_check_every(EVERY);
    let mut watch = lab.client.watch_with([point], &settings).unwrap();
    until(&mut watch, |u| u.state == State::Subscribed).await;
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    let silent = until(&mut watch, is_silent).await;
    assert_eq!((number(&silent), silent.silences), (Some(36.0), 1));
    drop((watch, device));
    settle().await;
    lab.stop().await;
}

/// Change AI 1 to `value` unnotified, then wait for the silence the checks
/// find and for the subscription after it, the device notifying again but
/// only as it takes that subscription: how long that wait was.
async fn silenced(lab: &Lab, watch: &mut Watch, value: f32) -> Duration {
    silently(lab, ai(1), PropertyValue::Real(value)).await;
    until(watch, is_silent).await;
    let at = Instant::now();
    lab.quirks.drop_cov.store(false, Ordering::Relaxed);
    until(watch, |u| u.state == State::Subscribed).await;
    at.elapsed()
}

/// A point found silent again, with no notification of it in between but
/// the one its device sends as it takes each subscription, waits longer
/// each time to be subscribed again, up to the longest wait; a
/// notification of a change starts it over from the first.
#[tokio::test(start_paused = true)]
async fn repeated_silences_wait_longer_until_a_notification() {
    let retry_cov = super::hub::Backoff {
        first: Duration::from_secs(20),
        longest: Duration::from_secs(80),
    };
    let options = WatchOptions {
        retry_cov,
        ..WatchOptions::default()
    };
    let lab = checking_with(options).await;
    let (mut watch, _) = subscribed(&lab, PointOptions::default(), ai(1)).await;
    let near = |waited: Duration, wait: u64| {
        let wait = Duration::from_secs(wait);
        waited >= wait && waited <= wait + Duration::from_secs(1)
    };
    for (value, wait) in [(31.0, 20), (32.0, 40), (33.0, 80), (34.0, 80)] {
        let waited = silenced(&lab, &mut watch, value).await;
        assert!(near(waited, wait), "{wait} s: {waited:?}");
    }
    let pv = PropertyValue::Real(35.0);
    lab.server
        .set_present_value_local(&ai(1), pv)
        .await
        .unwrap();
    until(&mut watch, |u| {
        u.via == Some(Via::Notification) && number(u) == Some(35.0)
    })
    .await;
    let waited = silenced(&lab, &mut watch, 36.0).await;
    assert!(near(waited, 20), "started over: {waited:?}");
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// A start leaves nothing from before its first read to judge its checks
/// by: a point found suspect, ranked out of a capped device, then
/// subscribed again with its first read failing and its first notification
/// lost, isn't found silent by its next check.
#[tokio::test(start_paused = true)]
async fn a_start_whose_first_read_fails_judges_nothing_from_before() {
    let options = WatchOptions {
        max_subscriptions: Some(1),
        ..WatchOptions::default()
    };
    let lab = checking_with(options).await;
    let a = lab.hub.watch(object(ai(1))).unwrap();
    watching(&a, |s| s.source == Some(Source::Cov)).await;
    silently(&lab, ai(1), PropertyValue::Real(50.0)).await;
    watching(&a, |s| s.checks == 1).await;
    // Ranked out at once, before its confirming read; then its slot back,
    // the first read failing for the whole object.
    lab.quirks.fail_rpm.store(true, Ordering::Relaxed);
    let ahead = (object(ai(2)), PointOptions::default().with_priority(5));
    let b = lab.hub.watch_all(vec![ahead]).unwrap().remove(0);
    watching(&a, |s| s.why == Some(Why::Capped)).await;
    watching(&b, |s| s.source == Some(Source::Cov)).await;
    drop(b);
    watching(&a, |s| s.source == Some(Source::Cov)).await;
    lab.quirks.fail_rpm.store(false, Ordering::Relaxed);
    watching(&a, |s| s.checks == 2).await;
    let snapshot = a.snapshot();
    assert_eq!(snapshot.silences, 0, "{snapshot:?}");
    assert_eq!(snapshot.source, Some(Source::Cov), "{snapshot:?}");
    drop(a);
    settle().await;
    lab.stop().await;
}

/// The notification a device sends as it takes a subscription counts
/// though it comes before the start ends, its acknowledgement late: what
/// it reported is what the checks judge by, so the device then going
/// silent is found so within a check interval and a poll interval.
#[tokio::test(start_paused = true)]
async fn a_notification_before_its_start_ends_is_judged_by() {
    let lab = checking().await;
    lab.quirks.late_cov_ack.store(true, Ordering::Relaxed);
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    watching(&lease, |s| s.notifications > 0).await;
    assert_eq!(lease.snapshot().state, Phase::Starting, "before the ack");
    watching(&lease, |s| s.source == Some(Source::Cov)).await;
    lab.quirks.late_cov_ack.store(false, Ordering::Relaxed);
    let from = Instant::now();
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    watching(&lease, |s| s.silences == 1).await;
    let poll = WatchOptions::default().poll_every;
    let waited = from.elapsed();
    assert!(
        waited <= EVERY + poll + Duration::from_secs(1),
        "{waited:?}"
    );
    drop(lease);
    settle().await;
    lab.stop().await;
}
