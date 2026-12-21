//! Check reads of subscribed points (#3137): a device that stops
//! notifying is seen within one check interval, a change is weighed by the
//! subscription's increment, a failed check is only counted, and checks
//! keep to the device's gate and the client's rate.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::BytesMut;
use tokio::time::Instant;

use super::hub::{Reads, WatchOptions};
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
async fn silently(lab: &Lab, object: ObjectIdentifier, value: PropertyValue) {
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

/// A subscribed point whose device stops notifying is polled within one
/// check interval, saying so: the value read is delivered by the check
/// read, the silence counted, and the point subscribed again after the
/// backoff a failed renewal takes.
#[tokio::test(start_paused = true)]
async fn a_device_that_stops_notifying_is_seen_within_one_check() {
    let lab = checking().await;
    let (mut watch, _) = subscribed(&lab, PointOptions::default(), ai(1)).await;
    let from = Instant::now();
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    let silent = until(&mut watch, is_silent).await;
    assert!(
        from.elapsed() <= EVERY + Duration::from_secs(1),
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
    let mut buf = BytesMut::new();
    bacnet_encoding::primitives::encode_app_real(&mut buf, 1.0);
    let increment = PropertyIdentifier::COV_INCREMENT;
    let low = lab.client.low_level();
    low.write_property(&[2u8][..], ai(1), increment, None, buf.to_vec(), None)
        .await
        .unwrap();
    let (mut watch, _) = subscribed(&lab, PointOptions::default(), ai(1)).await;
    silently(&lab, ai(1), PropertyValue::Real(10.5)).await;
    let checked = until(&mut watch, |u| u.via == Some(Via::Check)).await;
    assert_eq!(checked.state, State::Subscribed);
    assert_eq!((number(&checked), checked.silences), (Some(10.5), 0));
    silently(&lab, ai(1), PropertyValue::Real(12.0)).await;
    let silent = until(&mut watch, is_silent).await;
    assert_eq!((number(&silent), silent.silences), (Some(12.0), 1));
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

/// A check read the device leaves unanswered is counted, and nothing
/// else: the point stays subscribed, its value and its time as the last
/// notification left them, and the notifications that still come are
/// taken.
#[tokio::test(start_paused = true)]
async fn a_failed_check_is_counted_and_marks_nothing_stale() {
    let lab = checking().await;
    let (mut watch, first) = subscribed(&lab, PointOptions::default(), ai(1)).await;
    lab.quirks.muted.store(true, Ordering::Relaxed);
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
    lab.quirks.muted.store(false, Ordering::Relaxed);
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
    let gate = lab.client.limits().gate(&lab_at());
    let held = gate.acquire_owned().await.unwrap();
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
