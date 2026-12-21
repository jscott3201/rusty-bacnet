//! A subscription the device may still hold counts against the cap on its
//! subscriptions until a cancel of it is answered or it lapses (#3138),
//! and a cancel that waits out the device's backoff holds no poll or check
//! up. The lab counts the most of the hub's subscriptions the device held
//! at once.

use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::time::Instant;

use super::hub::{Backoff, Lease, Snapshot, Source, WatchOptions};
use super::test_lab::{Lab, RPM, SUBSCRIBE_COV, ai, object, settle};
use super::{PointOptions, Why};

/// The check interval of these tests.
const EVERY: Duration = Duration::from_secs(30);

/// A lab whose hub subscribes at most `max` points of a device, with
/// `options` otherwise.
async fn capped(max: usize, options: WatchOptions) -> Lab {
    let options = WatchOptions {
        max_subscriptions: Some(max),
        ..options
    };
    Lab::start(options).await
}

/// The most of the hub's subscriptions the lab device held at once.
fn most(lab: &Lab) -> usize {
    lab.quirks.held.lock().unwrap().most()
}

/// A lease on AI `instance`, with `options`.
fn lease(lab: &Lab, instance: u32, options: PointOptions) -> Lease {
    let point = (object(ai(instance)), options);
    lab.hub.watch_all(vec![point]).unwrap().remove(0)
}

/// Wait, a quarter second at a time, until `lease`'s snapshot passes
/// `test`.
async fn watching(lease: &Lease, test: impl Fn(&Snapshot) -> bool) {
    while !test(&lease.snapshot()) {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn subscribed(snapshot: &Snapshot) -> bool {
    snapshot.source == Some(Source::Cov)
}

fn capped_now(snapshot: &Snapshot) -> bool {
    snapshot.why == Some(Why::Capped)
}

/// The first request of `service` sent at or after `from`.
fn first_sent(lab: &Lab, service: u8, from: Instant) -> Option<Instant> {
    lab.sent_at(service).into_iter().find(|at| *at >= from)
}

/// Mute the device until a request is sent at or after `from` and its one
/// second has passed unanswered: the device backs off.
async fn unanswered(lab: &Lab, service: u8, from: Instant) {
    lab.quirks.muted.store(true, Ordering::Relaxed);
    while lab.sent(service, from) == 0 {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    lab.quirks.muted.store(false, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(1_250)).await;
}

/// Cap 2, A and B subscribed, the device backing off: A removed then, with
/// no start queued, keeps its slot while its cancel waits, so a point added
/// next is polled until that cancel is answered after the backoff, the poll
/// due then going first.
#[tokio::test(start_paused = true)]
async fn a_point_removed_in_a_backoff_keeps_its_slot_until_its_cancel_is_answered() {
    let options = WatchOptions {
        check_every: Some(EVERY),
        ..WatchOptions::default()
    };
    let lab = capped(2, options).await;
    let a = lease(&lab, 1, PointOptions::default());
    let b = lease(&lab, 2, PointOptions::default());
    watching(&a, subscribed).await;
    watching(&b, subscribed).await;
    // A check read goes unanswered.
    unanswered(&lab, RPM, Instant::now()).await;
    let dropped = Instant::now();
    drop(a);
    settle().await;
    let e = lease(&lab, 3, PointOptions::default());
    watching(&e, capped_now).await;
    assert_eq!(lab.sent(SUBSCRIBE_COV, dropped), 0, "the cancel waits");
    watching(&e, subscribed).await;
    assert_eq!(most(&lab), 2, "{:?}", lab.services());
    let cancel = first_sent(&lab, SUBSCRIBE_COV, dropped).unwrap();
    let poll = lab
        .sent_at(RPM)
        .into_iter()
        .rfind(|at| *at <= cancel)
        .unwrap();
    assert!(
        poll > dropped + Duration::from_secs(5),
        "the backoff's poll went first: {:?}",
        poll - dropped
    );
    let table: Vec<_> = lab.table().await;
    assert_eq!(table.len(), 2, "{table:?}");
    drop((b, e));
    settle().await;
    lab.stop().await;
}

/// Cap 1, A subscribed, B polled with its subscription due again after a
/// wait: B raised while the device backs off ranks A out, and A's cancel
/// waits for the backoff to end, so B subscribes only once the device has
/// let A's subscription go.
#[tokio::test(start_paused = true)]
async fn a_raise_in_a_backoff_waits_for_the_cancel_it_needs() {
    let options = WatchOptions {
        retry_cov: Backoff::fixed(Duration::from_secs(20)),
        ..WatchOptions::default()
    };
    let lab = capped(1, options).await;
    let a = lease(&lab, 1, PointOptions::default());
    watching(&a, subscribed).await;
    // B's first read and its first poll go unanswered: it waits to be
    // subscribed again, and the device backs off.
    lab.quirks.muted.store(true, Ordering::Relaxed);
    let from = Instant::now();
    let b = lease(&lab, 2, PointOptions::default());
    while lab.sent(RPM, from) < 2 {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    lab.quirks.muted.store(false, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(1_250)).await;
    assert!(b.snapshot().why.is_some(), "{:?}", b.snapshot());
    let raised = Instant::now();
    let ahead = lease(&lab, 2, PointOptions::default().with_priority(5));
    watching(&b, subscribed).await;
    assert_eq!(most(&lab), 1, "{:?}", lab.services());
    let cancel = first_sent(&lab, SUBSCRIBE_COV, raised).unwrap();
    assert!(
        cancel > raised + Duration::from_secs(5),
        "after the backoff: {:?}",
        cancel - raised
    );
    assert!(capped_now(&a.snapshot()), "{:?}", a.snapshot());
    drop((a, b, ahead));
    settle().await;
    lab.stop().await;
}

/// Cap 1: a cancel the device never answers leaves its subscription
/// counting until a lifetime after the cancel ended, so the next point
/// subscribes then, not before.
#[tokio::test(start_paused = true)]
async fn an_unanswered_cancel_frees_its_slot_when_its_subscription_lapses() {
    let lab = capped(1, WatchOptions::default()).await;
    let a = lease(&lab, 1, PointOptions::default());
    let b = lease(&lab, 2, PointOptions::default());
    watching(&a, subscribed).await;
    watching(&b, capped_now).await;
    let dropped = Instant::now();
    lab.quirks.muted.store(true, Ordering::Relaxed);
    drop(a);
    unanswered(&lab, SUBSCRIBE_COV, dropped).await;
    let lifetime = WatchOptions::default().lifetime.duration();
    tokio::time::sleep(lifetime - Duration::from_secs(3)).await;
    assert_eq!(lab.sent(SUBSCRIBE_COV, dropped), 1, "the cancel alone");
    assert!(capped_now(&b.snapshot()), "{:?}", b.snapshot());
    let reads = lab.sent(RPM, dropped);
    assert!(reads <= 32, "B polled, not started over and over: {reads}");
    watching(&b, subscribed).await;
    let waited = first_sent(&lab, SUBSCRIBE_COV, dropped + Duration::from_secs(1))
        .unwrap()
        .duration_since(dropped);
    assert!(
        waited >= lifetime && waited <= lifetime + Duration::from_secs(3),
        "{waited:?}"
    );
    assert_eq!(most(&lab), 1, "{:?}", lab.services());
    drop(b);
    settle().await;
    lab.stop().await;
}

/// Cap 1: A's subscription the device took but never acknowledged, then A
/// refused, keeps A's slot though A asks for nothing more; A's cancel goes
/// first, and only then does B subscribe.
#[tokio::test(start_paused = true)]
async fn a_refused_point_that_may_hold_a_subscription_keeps_its_slot() {
    let options = WatchOptions {
        retry_cov: Backoff::fixed(Duration::from_secs(20)),
        ..WatchOptions::default()
    };
    let lab = capped(1, options).await;
    lab.quirks.lose_cov_ack.store(1, Ordering::Relaxed);
    let a = lease(&lab, 1, PointOptions::default());
    // B subscribes by SubscribeCOVProperty, which the refusal below spares.
    let b = lease(&lab, 2, PointOptions::default().with_cov_increment(0.5));
    watching(&a, |s| matches!(s.why, Some(Why::NoAnswer(_)))).await;
    watching(&b, capped_now).await;
    lab.quirks.short_lifetimes.store(true, Ordering::Relaxed);
    watching(&a, |s| matches!(s.why, Some(Why::Refused(_)))).await;
    let refused = Instant::now();
    watching(&b, subscribed).await;
    assert!(
        refused.elapsed() < Duration::from_secs(5),
        "A's cancel freed it"
    );
    assert_eq!(most(&lab), 1, "{:?}", lab.services());
    let table = lab.table().await;
    assert_eq!(table.len(), 1, "B's alone: {table:?}");
    drop((a, b));
    settle().await;
    lab.stop().await;
}

/// What may linger when a device's last point goes counts for the next
/// scheduler there: a point added after the cancel went unanswered and the
/// scheduler ended waits for that subscription to lapse.
#[tokio::test(start_paused = true)]
async fn what_may_linger_counts_for_the_next_scheduler() {
    let lab = capped(1, WatchOptions::default()).await;
    let a = lease(&lab, 1, PointOptions::default());
    watching(&a, subscribed).await;
    let dropped = Instant::now();
    lab.quirks.muted.store(true, Ordering::Relaxed);
    drop(a);
    unanswered(&lab, SUBSCRIBE_COV, dropped).await;
    while !lab.hub.inner.registry.table().devices.is_empty() {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(lab.hub.inner.registry.table().lapsing.len(), 1);
    let b = lease(&lab, 2, PointOptions::default());
    watching(&b, capped_now).await;
    let lifetime = WatchOptions::default().lifetime.duration();
    watching(&b, subscribed).await;
    let waited = dropped.elapsed();
    assert!(
        waited >= lifetime && waited <= lifetime + Duration::from_secs(3),
        "{waited:?}"
    );
    assert_eq!(most(&lab), 1, "{:?}", lab.services());
    drop(b);
    settle().await;
    lab.stop().await;
}

/// A cancel that waits out the device's backoffs holds no poll or check
/// up: each backoff's poll goes, the subscribed point's check riding in
/// it, the cancel waiting until the device answers one.
#[tokio::test(start_paused = true)]
async fn polls_and_checks_go_while_a_cancel_waits() {
    let options = WatchOptions {
        check_every: Some(EVERY),
        ..WatchOptions::default()
    };
    let lab = capped(2, options).await;
    let a = lease(&lab, 1, PointOptions::default());
    let b = lease(&lab, 2, PointOptions::default());
    let c = lease(&lab, 3, PointOptions::default());
    watching(&a, subscribed).await;
    watching(&b, subscribed).await;
    watching(&c, capped_now).await;
    // C's poll goes unanswered, and the device stays silent.
    lab.quirks.muted.store(true, Ordering::Relaxed);
    let from = Instant::now();
    while lab.sent(RPM, from) == 0 {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    tokio::time::sleep(Duration::from_millis(1_250)).await;
    let dropped = Instant::now();
    drop(a);
    tokio::time::sleep(Duration::from_secs(80)).await;
    let polls = lab.sent(RPM, dropped);
    assert!(polls >= 3, "{polls} polls");
    assert_eq!(lab.sent(SUBSCRIBE_COV, dropped), 0, "the cancel waits");
    assert!(b.snapshot().check_failures >= 1, "{:?}", b.snapshot());
    lab.quirks.muted.store(false, Ordering::Relaxed);
    watching(&c, subscribed).await;
    assert_eq!(lab.sent(SUBSCRIBE_COV, dropped), 2, "the cancel, then C's");
    assert_eq!(most(&lab), 2, "{:?}", lab.services());
    drop((b, c));
    settle().await;
    lab.stop().await;
}
