//! The fix round of #2115: the first notification after a subscription,
//! shutdown keeping to its wait, a scheduler's end racing an arrival, and
//! a one-row batch too large to answer; and from #2115's second PR, the
//! cancel of a point given up and a renewal behind a busy gate; and no
//! scheduler started after a shutdown (#3007).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_types::primitives::PropertyValue;
use tokio::time::Instant;

use super::hub::Phase;
use super::hub::*;
use super::test_lab::{Lab, RP, RPM, SUBSCRIBE_COV, ai, lab_at, nc, object, routed_at, settle};
use super::*;
use crate::client::batch::when;
use crate::client::contact::Contact;

/// The device notifies as soon as it takes a subscription, which can be
/// before the start job is back with its scheduler: the receiver must
/// already know where the device is. Real threads, so the race can land.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_notification_after_subscribing_is_kept() {
    let lab = Lab::start(WatchOptions::default()).await;
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let snapshot = lease.snapshot();
    assert_eq!(snapshot.source, Some(Source::Cov), "{snapshot:?}");
    assert!(snapshot.notifications >= 1, "{snapshot:?}");
    drop(lease);
    lab.stop().await;
}

/// A poll in flight doesn't hold shutdown past its wait: once every point
/// is done, what a scheduler still runs is aborted.
#[tokio::test(start_paused = true)]
async fn shutdown_keeps_to_its_wait_with_a_poll_in_flight() {
    let lab = Lab::start(WatchOptions::default()).await;
    let lease = lab.hub.watch(object(nc(1))).unwrap();
    settle().await;
    tokio::time::sleep(Duration::from_millis(9_800)).await;
    lab.quirks.muted.store(true, Ordering::Relaxed);
    let from = Instant::now();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(lab.sent(RPM, from), 1, "a poll is waiting for its answer");
    let start = Instant::now();
    assert!(lab.hub.shutdown(Duration::from_millis(200)).await);
    let took = start.elapsed();
    assert!(took <= Duration::from_millis(250), "shutdown took {took:?}");
    assert_eq!(lab.hub.stats().cancelling, 0);
    drop(lease);
    lab.quirks.muted.store(false, Ordering::Relaxed);
    lab.stop().await;
}

/// A scheduler that a watch or a move racing the shutdown would start
/// after the shutdown took the hub's tasks isn't started, so none outlives
/// the shutdown's join (#3007).
#[tokio::test(start_paused = true)]
async fn no_scheduler_starts_after_the_shutdown() {
    let lab = Lab::start(WatchOptions::default()).await;
    assert!(lab.hub.shutdown(Duration::from_secs(1)).await);
    let contact = Contact::of(lab.client.low_level(), lab_at());
    let slot = Arc::new(super::shared::DeviceSlot::new(contact, None));
    lab.hub.inner.spawn_device(lab_at(), slot);
    let started = lab.hub.inner.tasks.lock().unwrap().close();
    assert!(started.is_empty(), "nothing started");
    lab.stop().await;
}

/// A point arriving just as its device's scheduler, with nothing left,
/// goes to end is still served: the end is decided under the table's lock.
#[tokio::test(start_paused = true)]
async fn an_arrival_as_the_scheduler_ends_is_served() {
    let lab = Lab::start(WatchOptions::default()).await;
    let first = lab.hub.watch(object(nc(1))).unwrap();
    settle().await;
    let late: Arc<Mutex<Option<Lease>>> = Arc::new(Mutex::new(None));
    let hub = lab.hub.clone();
    let slot = Arc::clone(&late);
    *lab.hub.inner.registry.before_end.lock().unwrap() = Some(Box::new(move || {
        *slot.lock().unwrap() = Some(hub.watch(object(ai(1))).unwrap());
    }));
    drop(first);
    settle().await;
    let late = late.lock().unwrap().take().expect("the hook ran");
    let snapshot = late.snapshot();
    assert_eq!(snapshot.source, Some(Source::Cov), "{snapshot:?}");
    assert_eq!(snapshot.state, Phase::Live);
    assert_eq!(lab.table().await.len(), 1);
    drop(late);
    lab.stop().await;
}

/// A one-row batch the device still can't answer without the time of restart
/// isn't asked again: that poll reads the row property by property.
#[tokio::test(start_paused = true)]
async fn a_row_too_large_alone_is_read_property_by_property() {
    let lab = Lab::start(WatchOptions::default()).await;
    let lease = lab.hub.watch(object(nc(1))).unwrap();
    settle().await;
    lab.quirks.abort_rpm.store(3, Ordering::Relaxed);
    let from = Instant::now();
    tokio::time::sleep(Duration::from_secs(11)).await;
    assert_eq!(lab.sent(RPM, from), 2);
    // And the time of restart, alone, as the poll didn't have it.
    assert_eq!(lab.sent(RP, from), POINT_PROPERTIES.len() + 1);
    let snapshot = lease.snapshot();
    assert_eq!((snapshot.polls, snapshot.state), (1, Phase::Live));
    // And, once, the device's name by the wildcard instance: the poll's
    // question of which device answers had no answer, so it goes alone
    // after a wait (#2833).
    let (alone, polls) = lab.asked(from);
    assert_eq!((alone.len(), polls.len()), (0, 2));
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(lab.asked(from).0.len(), 1);
    lab.stop().await;
}

/// A remote point whose subscription went unanswered is dropped: the
/// subscription that attempt may have made is cancelled, the way it went. A
/// shutdown inside that cancel's window, queued behind another request at
/// the device's gate, waits for it: the cancel is still sent.
#[tokio::test(start_paused = true)]
async fn shutdown_waits_for_the_cancel_of_a_dropped_point() {
    let lab = Lab::start(WatchOptions::default()).await;
    lab.route().await;
    lab.quirks.swallow_cov.store(1, Ordering::Relaxed);
    let point = Point {
        device: Binding::At(routed_at()),
        ..object(ai(1))
    };
    let lease = lab.hub.watch(point).unwrap();
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    assert_eq!(lab.services(), [RPM, SUBSCRIBE_COV], "unanswered");
    // Past the poll that shows the device there.
    tokio::time::sleep(Duration::from_secs(10)).await;
    // Another request holds the device's gate, so the cancel waits.
    let held = lab.client.limits().turn(&routed_at()).await.unwrap();
    drop(lease);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(lab.hub.stats().cancelling, 1);
    let hub = lab.hub.clone();
    let shutdown = tokio::spawn(async move { hub.shutdown(Duration::from_secs(5)).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!shutdown.is_finished(), "it waits for the cancel");
    drop(held);
    assert!(shutdown.await.unwrap());
    let services = lab.services();
    assert_eq!(
        services.iter().filter(|s| **s == SUBSCRIBE_COV).count(),
        2,
        "the cancel went: {services:?}"
    );
    assert_eq!(services.last(), Some(&SUBSCRIBE_COV));
    assert_eq!(lab.hub.stats().cancelling, 0);
    lab.stop().await;
}

/// A renewal queued behind a request that holds the device's gate for a
/// whole budget still lands a budget before the lifetime ends (#1791; port
/// of the TUI's margin test).
#[tokio::test(start_paused = true)]
async fn a_renewal_behind_a_full_budget_request_lands_before_expiry() {
    let budget = Duration::from_secs(24);
    let lifetime = Duration::from_secs(120);
    let margin = renewal_margin(120, budget);
    let options = WatchOptions {
        lifetime: Lifetime::new(120).unwrap(),
        renewal_margin: margin,
        ..WatchOptions::default()
    };
    let lab = Lab::start(options).await;
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    settle().await;
    let start = lab.sent_at(SUBSCRIBE_COV)[0];
    let due = start + lifetime - margin;
    tokio::time::sleep_until(due - Duration::from_secs(1)).await;
    let held = lab.client.limits().turn(&lab_at()).await.unwrap();
    tokio::time::sleep(budget).await;
    drop(held);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let renewed = *lab.sent_at(SUBSCRIBE_COV).get(1).expect("renewed");
    assert!(
        renewed + budget <= start + lifetime,
        "renewal at {:?} leaves less than a budget before expiry",
        renewed - start
    );
    assert_eq!(lease.snapshot().renewals, 1);
    lab.stop().await;
}

/// A notification that reaches the hub before the start's first read is
/// folded keeps its value: the read is older (#2169). The device's
/// acknowledgement comes late, after the notification of a change made
/// once it took the subscription.
#[tokio::test(start_paused = true)]
async fn a_first_read_folded_late_keeps_the_newer_notification() {
    let lab = Lab::start(WatchOptions::default()).await;
    lab.quirks.late_cov_ack.store(true, Ordering::Relaxed);
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    lab.server
        .set_present_value_local(&ai(1), PropertyValue::Real(99.0))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    let early = lease.snapshot();
    assert!(early.notifications > 0, "the notification overtook the ack");
    assert_eq!(early.state, Phase::Starting, "the first read waits");
    assert_eq!(super::tests::present_value(&early), Some(99.0));
    tokio::time::sleep(Duration::from_secs(2)).await;
    let snapshot = lease.snapshot();
    assert_eq!(super::tests::present_value(&snapshot), Some(99.0));
    assert_eq!(snapshot.state, Phase::Live);
    drop(lease);
    lab.stop().await;
}

/// A first read fills the rows no notification set, a read that ended at
/// the instant of a notification counts as older, one that ended after it
/// is newer, and each first read's fold drops the notes (#2169).
#[tokio::test(start_paused = true)]
async fn a_first_read_skips_only_what_a_notification_set() {
    use bacnet_types::enums::PropertyIdentifier;
    let shared =
        super::shared::Shared::new((object(ai(1)), Default::default()), (1, 0), 4, lab_at());
    let seq = std::sync::atomic::AtomicU64::new(0);
    let pv = PropertyIdentifier::PRESENT_VALUE;
    let units = PropertyIdentifier::UNITS;
    let real = |v: f32| {
        let mut buf = bytes::BytesMut::new();
        bacnet_encoding::primitives::encode_app_real(&mut buf, v);
        buf.freeze()
    };
    let notify = |value: f32, at: Instant| {
        let mut state = shared.lock();
        super::shared::fold(&mut state.snapshot.rows, &[(pv, Ok(real(value)))]);
        state.mark_notified(pv, at);
    };
    let read = vec![
        (pv, Ok(real(10.0))),
        (units, Ok(bytes::Bytes::from_static(&[0x91, 98]))),
    ];

    // A notification before the read ended is older.
    notify(50.0, Instant::now());
    tokio::time::sleep(Duration::from_millis(1)).await;
    shared.read(&seq, read.clone(), false, Some(Instant::now()), when());
    assert_eq!(shared.snapshot().rows[0].1, Ok(real(10.0)));

    // One at the instant the read ended is newer.
    let tied = Instant::now();
    notify(99.0, tied);
    shared.read(&seq, read.clone(), false, Some(tied), when());
    let rows = shared.snapshot().rows;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0].1, Ok(real(99.0)), "a tie keeps the notification");
    assert_eq!(rows[1].0, units, "the other rows still fold");

    // That fold dropped the note: the next start's read folds.
    shared.read(&seq, read, false, Some(tied), when());
    assert_eq!(shared.snapshot().rows[0].1, Ok(real(10.0)));
}

/// A property a first read's answer left out is weighed as one it read
/// (#3158): having no value replaces an older notification's, and not one
/// that came at the instant the read ended or just after it.
#[tokio::test(start_paused = true)]
async fn a_first_read_s_gap_replaces_only_an_older_notification() {
    use crate::format::PropertyError;
    use bacnet_types::enums::PropertyIdentifier;
    let (pv, flags) = (
        PropertyIdentifier::PRESENT_VALUE,
        PropertyIdentifier::STATUS_FLAGS,
    );
    let notified = bytes::Bytes::from_static(&[0x44, 0x42, 0xC6, 0, 0]);
    let a_moment = Duration::from_millis(1);
    let start = Instant::now() + a_moment;
    let cases = [
        (start - a_moment, Err(PropertyError::NoValue)),
        (start, Ok(notified.clone())),
        (start + a_moment, Ok(notified.clone())),
    ];
    for (at, value) in cases {
        let point = (object(ai(1)), Default::default());
        let shared = super::shared::Shared::new(point, (1, 0), 4, lab_at());
        let seq = std::sync::atomic::AtomicU64::new(0);
        {
            let mut state = shared.lock();
            super::shared::fold(&mut state.snapshot.rows, &[(pv, Ok(notified.clone()))]);
            state.mark_notified(pv, at);
        }
        let gap = |property| (property, Err(PropertyError::NoValue));
        shared.read(&seq, vec![gap(pv), gap(flags)], false, Some(start), when());
        let rows = shared.snapshot().rows;
        assert_eq!(rows, [(pv, value), gap(flags)], "notified {at:?}");
    }
}
