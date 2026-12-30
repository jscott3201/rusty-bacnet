//! A subscription the device may still hold counts against the cap on its
//! subscriptions until a cancel of it is answered or it lapses (#3138), a
//! cancel that never went out included, and a cancel that waits for a silent
//! device holds no probe up, nor waits for more than one unanswered after
//! a wait. The lab counts the most of the hub's subscriptions the
//! device held at once.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::primitives::PropertyValue;
use tokio::time::Instant;

use super::hub::{Backoff, Lease, Phase, Snapshot, Source, WatchOptions};
use super::test_lab::{Lab, RP, RPM, SUBSCRIBE_COV, ai, lab_at, object, settle};
use super::{PointOptions, Why};

/// The check interval of these tests.
const EVERY: Duration = Duration::from_secs(30);

/// The most requests a test here sends: a few hundred at most, so more is
/// a hub sending without end.
const BUDGET: usize = 2_000;

/// A lab whose hub subscribes at most `max` points of a device, with
/// `options` otherwise, taking at most [`BUDGET`] requests.
async fn capped(max: usize, options: WatchOptions) -> Lab {
    let options = WatchOptions {
        max_subscriptions: Some(max),
        ..options
    };
    let lab = Lab::start(options).await;
    lab.quirks.budget.store(BUDGET, Ordering::Relaxed);
    lab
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

/// The longest any wait here takes, by the paused clock: a subscription's
/// lifetime and then some.
fn bound() -> Duration {
    WatchOptions::default().lifetime.duration() + Duration::from_secs(10)
}

/// Wait, a quarter second at a time, until `done`; past [`bound`], fail,
/// saying `what` was waited for.
async fn waiting_for(done: impl Fn() -> bool, what: impl FnOnce() -> String) {
    let wait = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    if tokio::time::timeout(bound(), wait).await.is_err() {
        panic!("not within {:?}: {}", bound(), what());
    }
}

/// Wait until `lease`'s snapshot passes `test`.
async fn watching(lease: &Lease, test: impl Fn(&Snapshot) -> bool) {
    let what = || {
        format!(
            "a snapshot passing the test; the last {:?}",
            lease.snapshot()
        )
    };
    waiting_for(|| test(&lease.snapshot()), what).await;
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
/// second has passed unanswered, and the probe's after it: the device is
/// silent.
async fn unanswered(lab: &Lab, service: u8, from: Instant) {
    lab.quirks.muted.store(true, Ordering::Relaxed);
    let what = || format!("a request of service {service}");
    waiting_for(|| lab.sent(service, from) > 0, what).await;
    tokio::time::sleep(Duration::from_millis(2_250)).await;
    lab.quirks.muted.store(false, Ordering::Relaxed);
}

/// Cap 2, A and B subscribed, the device silent: A removed then keeps its
/// slot while its cancel waits, so a point added next subscribes only once
/// that cancel is answered, after the poll that goes first as the device
/// answers again.
#[tokio::test(start_paused = true)]
async fn a_point_removed_in_a_silence_keeps_its_slot_until_its_cancel_is_answered() {
    let options = WatchOptions {
        check_every: Some(EVERY),
        ..WatchOptions::default()
    };
    let lab = capped(2, options).await;
    let a = lease(&lab, 1, PointOptions::default());
    let b = lease(&lab, 2, PointOptions::default());
    watching(&a, subscribed).await;
    watching(&b, subscribed).await;
    // A check read goes unanswered, and so does the point added next.
    lab.quirks.muted.store(true, Ordering::Relaxed);
    let from = Instant::now();
    waiting_for(|| lab.sent(RPM, from) > 0, || "a check".into()).await;
    tokio::time::sleep(Duration::from_millis(2_250)).await;
    let dropped = Instant::now();
    drop(a);
    settle().await;
    let e = lease(&lab, 3, PointOptions::default());
    let unanswered = |s: &Snapshot| matches!(s.why, Some(Why::NoAnswer(_)));
    watching(&e, unanswered).await;
    tokio::time::sleep(Duration::from_millis(1_250)).await;
    lab.quirks.muted.store(false, Ordering::Relaxed);
    assert_eq!(lab.sent(SUBSCRIBE_COV, dropped), 0, "the cancel waits");
    watching(&e, subscribed).await;
    assert_eq!(most(&lab), 2, "{:?}", lab.services());
    let cancel = first_sent(&lab, SUBSCRIBE_COV, dropped).unwrap();
    let poll = lab.sent_at(RPM).into_iter().rfind(|at| *at <= cancel);
    assert!(
        poll.is_some_and(|at| at > dropped),
        "the poll goes first as the device answers again"
    );
    let table: Vec<_> = lab.table().await;
    assert_eq!(table.len(), 2, "{table:?}");
    drop((b, e));
    settle().await;
    lab.stop().await;
}

/// Cap 1, A subscribed, B not started yet: B raised while the device is
/// silent ranks A out, and A's cancel waits for the device to answer, so B
/// subscribes only once the device has let A's subscription go.
#[tokio::test(start_paused = true)]
async fn a_raise_in_a_silence_waits_for_the_cancel_it_needs() {
    let options = WatchOptions {
        retry_cov: Backoff::fixed(Duration::from_secs(20)),
        ..WatchOptions::default()
    };
    let lab = capped(1, options).await;
    let a = lease(&lab, 1, PointOptions::default());
    watching(&a, subscribed).await;
    // B's first read and the probe after it go unanswered.
    let from = Instant::now();
    lab.quirks.muted.store(true, Ordering::Relaxed);
    let b = lease(&lab, 2, PointOptions::default());
    unanswered(&lab, RPM, from).await;
    assert!(b.snapshot().why.is_some(), "{:?}", b.snapshot());
    let raised = Instant::now();
    let ahead = lease(&lab, 2, PointOptions::default().with_priority(5));
    watching(&b, subscribed).await;
    assert_eq!(most(&lab), 1, "{:?}", lab.services());
    let cancel = first_sent(&lab, SUBSCRIBE_COV, raised).unwrap();
    assert!(
        cancel > raised + Duration::from_secs(5),
        "after the wait: {:?}",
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

/// Cap 1: A let go of while its renewal waits for its turn, which so gives
/// that up, and then its cancel lost. The device keeps the subscription until
/// it runs out. It counts for a lifetime, and what it notifies changes no
/// point, not even A's, which is watched again meanwhile.
#[tokio::test(start_paused = true)]
async fn a_subscription_left_to_run_out_counts_and_changes_no_point() {
    let options = WatchOptions::default();
    let (lifetime, margin) = (options.lifetime.duration(), options.renewal_margin);
    let lab = capped(1, options).await;
    lab.client.limits().renew_together();
    let a = lease(&lab, 1, PointOptions::default());
    let b = lease(&lab, 2, PointOptions::default());
    watching(&a, subscribed).await;
    watching(&b, capped_now).await;
    // The device is busy as the renewal falls due.
    tokio::time::sleep(lifetime - margin - Duration::from_secs(5)).await;
    let turn = lab.client.limits().turn(&lab_at()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    let dropped = Instant::now();
    drop(a);
    settle().await;
    lab.quirks.swallow_cov.store(1, Ordering::Relaxed);
    drop(turn);
    let ended = || lab.hub.stats().cancelling == 0;
    waiting_for(ended, || "the cancel's end".into()).await;
    assert_eq!(lab.sent(SUBSCRIBE_COV, dropped), 1, "the cancel alone");
    let table = lab.table().await;
    assert_eq!(table.len(), 1, "A's still: {table:?}");
    assert!(table[0].time_remaining < 60, "not renewed: {table:?}");

    let again = lease(&lab, 1, PointOptions::default());
    watching(&again, capped_now).await;
    let polls = b.snapshot().polls;
    watching(&b, |s| s.polls > polls).await;
    let mut heard = lab.client.low_level().cov_notifications();
    let seen = [&again, &b].map(|point| point.snapshot().seq);
    let value = PropertyValue::Real(55.0);
    let server = &lab.server;
    server.set_present_value_local(&ai(1), value).await.unwrap();
    settle().await;
    assert!(heard.try_recv().is_ok(), "the device notifies");
    for (point, seen) in [&again, &b].into_iter().zip(seen) {
        let now = point.snapshot();
        assert_eq!((now.seq, now.notifications), (seen, 0), "{now:?}");
    }

    let one_is = || subscribed(&again.snapshot()) || subscribed(&b.snapshot());
    waiting_for(one_is, || "a free slot".into()).await;
    let next = first_sent(&lab, SUBSCRIBE_COV, dropped + Duration::from_secs(5));
    let waited = next.unwrap() - dropped;
    assert!(
        waited >= lifetime && waited <= lifetime + Duration::from_secs(5),
        "{waited:?}"
    );
    assert_eq!(most(&lab), 1, "{:?}", lab.services());
    drop((again, b));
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
    let ended = || lab.hub.inner.registry.table().devices.is_empty();
    waiting_for(ended, || "the scheduler's end".into()).await;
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

/// A cancel that waits for a silent device holds no probe up: that goes
/// first as the wait ends, and, that probe unanswered, the cancel goes as
/// the next wait ends. Unanswered too, its subscription counts until it
/// lapses, and only then does the polled point subscribe. The subscribed
/// point's checks wait for the device, so none counts as failed.
#[tokio::test(start_paused = true)]
async fn probes_go_while_a_cancel_waits() {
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
    // C's poll goes unanswered, and the device is silent.
    lab.quirks.muted.store(true, Ordering::Relaxed);
    let from = Instant::now();
    waiting_for(|| lab.sent(RPM, from) > 0, || "C's poll".into()).await;
    tokio::time::sleep(Duration::from_millis(2_250)).await;
    let dropped = Instant::now();
    drop(a);
    tokio::time::sleep(Duration::from_secs(80)).await;
    let probes = lab.sent(RP, dropped);
    assert!(probes >= 2, "{probes} probes");
    assert_eq!(lab.sent(RPM, dropped), 0, "no poll");
    assert_eq!(lab.sent(SUBSCRIBE_COV, dropped), 1, "the cancel, once");
    let cancel = first_sent(&lab, SUBSCRIBE_COV, dropped).unwrap();
    assert!(first_sent(&lab, RP, dropped).is_some_and(|probe| probe < cancel));
    let cut = b.snapshot();
    assert_eq!((cut.state, cut.check_failures), (Phase::Unreachable, 0));
    lab.quirks.muted.store(false, Ordering::Relaxed);
    watching(&c, subscribed).await;
    let lifetime = WatchOptions::default().lifetime.duration();
    assert!(cancel.elapsed() >= lifetime, "{:?}", cancel.elapsed());
    assert_eq!(most(&lab), 2, "{:?}", lab.services());
    drop((b, c));
    settle().await;
    lab.stop().await;
}

/// Cap 1: a cancel the client's own link fails to send leaves the device
/// holding the subscription, so the next point subscribes only once it
/// has lapsed, a lifetime after the cancel failed, not before.
#[tokio::test(start_paused = true)]
async fn a_cancel_never_sent_frees_its_slot_when_its_subscription_lapses() {
    let lab = capped(1, WatchOptions::default()).await;
    let a = lease(&lab, 1, PointOptions::default());
    watching(&a, subscribed).await;
    lab.quirks.unsent_cov.store(true, Ordering::Relaxed);
    let dropped = Instant::now();
    drop(a);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(lab.hub.stats().cancelling, 0, "the cancel ended");
    lab.quirks.unsent_cov.store(false, Ordering::Relaxed);
    assert_eq!(lab.sent(SUBSCRIBE_COV, dropped), 0, "nothing went out");
    let b = lease(&lab, 2, PointOptions::default());
    watching(&b, capped_now).await;
    watching(&b, subscribed).await;
    let lifetime = WatchOptions::default().lifetime.duration();
    let waited = first_sent(&lab, SUBSCRIBE_COV, dropped)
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

/// Cap 1, the device answering everything but reads: a cancel queued while
/// it counts as silent waits for the one probe that goes first as the wait
/// ends, and, that probe unanswered too, goes as the next wait ends, so the
/// slot it holds frees.
#[tokio::test(start_paused = true)]
async fn a_cancel_waits_for_one_unanswered_probe_at_most() {
    let lab = capped(1, WatchOptions::default()).await;
    let a = lease(&lab, 1, PointOptions::default());
    let b = lease(&lab, 2, PointOptions::default());
    watching(&a, subscribed).await;
    watching(&b, capped_now).await;
    lab.silent(|silent| silent.reads = true);
    let from = Instant::now();
    waiting_for(|| lab.sent(RPM, from) > 0, || "B's poll".into()).await;
    tokio::time::sleep(Duration::from_millis(2_250)).await;
    let dropped = Instant::now();
    drop(a);
    let gone = || lab.sent(SUBSCRIBE_COV, dropped) > 0;
    let what = || format!("the cancel, after {:?}", lab.sent_at(RP));
    waiting_for(gone, what).await;
    let cancel = first_sent(&lab, SUBSCRIBE_COV, dropped).unwrap();
    let probes = lab.sent_at(RP);
    let between = probes.iter().filter(|at| **at > dropped && **at < cancel);
    assert_eq!(between.count(), 1, "one probe went first: {probes:?}");
    let table = lab.table().await;
    let of_a = table
        .iter()
        .any(|s| s.monitored_property_reference.object_identifier == ai(1));
    assert!(!of_a, "A's cancelled: {table:?}");
    // The cancel answered: the device is there, and polled at once.
    settle().await;
    assert!(lab.sent(RPM, cancel) > 0, "{:?}", lab.services());
    drop(b);
    settle().await;
    lab.stop().await;
}
