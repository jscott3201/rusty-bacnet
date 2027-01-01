//! A check read answered after its point stopped being subscribed changes
//! nothing (#3137): capped, lapsed or removed while the read was out.

use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::time::Instant;

use super::hub::{Lease, Snapshot, Source, WatchOptions};
use super::test_lab::{Lab, RPM, ai, object, settle};
use super::{PointOptions, Via, Why};

/// Wait, a quarter second at a time for at most ten minutes, until `lease`'s
/// snapshot passes `test`.
async fn until(lease: &Lease, test: impl Fn(&Snapshot) -> bool) -> Snapshot {
    for _ in 0..2400 {
        let snapshot = lease.snapshot();
        if test(&snapshot) {
            return snapshot;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    panic!("never: {:?}", lease.snapshot());
}

fn subscribed(snapshot: &Snapshot) -> bool {
    snapshot.source == Some(Source::Cov)
}

/// No check read's answer reached the point.
fn unchecked(snapshot: &Snapshot) -> bool {
    (snapshot.checks, snapshot.check_failures, snapshot.silences) == (0, 0, 0)
        && snapshot.via != Some(Via::Check)
}

/// Wait until the check read of a subscribed point is out: its device
/// answers ReadPropertyMultiple half a second late from here.
async fn check_out(lab: &Lab, from: Instant) {
    lab.quirks.slow_rpm_ack.store(true, Ordering::Relaxed);
    while lab.sent(RPM, from) == 0 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A point capped while its check read is out: the answer, though the
/// device gave one, is not the point's.
#[tokio::test(start_paused = true)]
async fn a_check_answered_after_its_point_was_capped_changes_nothing() {
    let options = WatchOptions {
        max_subscriptions: Some(1),
        check_every: Some(Duration::from_secs(30)),
        ..WatchOptions::default()
    };
    let lab = Lab::start(options).await;
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    until(&lease, subscribed).await;
    check_out(&lab, Instant::now()).await;
    let watch = lab.hub.stream([]).unwrap();
    let ahead = PointOptions::default().with_priority(5);
    watch.control().add_with([(object(ai(2)), ahead)]).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let snapshot = lease.snapshot();
    assert_eq!(snapshot.why, Some(Why::Capped), "{snapshot:?}");
    assert!(unchecked(&snapshot), "{snapshot:?}");
    drop((lease, watch));
    settle().await;
    lab.stop().await;
}

/// A point whose renewal fails while its check read is out: the check,
/// unanswered too, is not counted on it.
#[tokio::test(start_paused = true)]
async fn a_check_answered_after_its_point_lapsed_changes_nothing() {
    // Due half a second after the renewal goes, which a lifetime of 300 s
    // sends at 240 s.
    let options = WatchOptions {
        check_every: Some(Duration::from_millis(240_500)),
        ..WatchOptions::default()
    };
    let lab = Lab::start(options).await;
    lab.client.limits().renew_together();
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    until(&lease, subscribed).await;
    let at = Instant::now();
    lab.quirks.muted.store(true, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(245)).await;
    let asked = lab.sent_at(RPM);
    let window = at + Duration::from_secs(240)..at + Duration::from_millis(241_250);
    assert!(asked.iter().any(|at| window.contains(at)), "{asked:?}");
    let snapshot = lease.snapshot();
    assert!(matches!(snapshot.why, Some(Why::Lapsed(_))), "{snapshot:?}");
    assert!(unchecked(&snapshot), "{snapshot:?}");
    drop(lease);
    lab.quirks.muted.store(false, Ordering::Relaxed);
    settle().await;
    lab.stop().await;
}

/// A point unwatched while its check read is out, and watched again at
/// once: the answer reaches neither the old watch nor the new.
#[tokio::test(start_paused = true)]
async fn a_check_answered_after_its_point_was_removed_changes_nothing() {
    let options = WatchOptions {
        check_every: Some(Duration::from_secs(30)),
        ..WatchOptions::default()
    };
    let lab = Lab::start(options).await;
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    until(&lease, subscribed).await;
    check_out(&lab, Instant::now()).await;
    drop(lease);
    let again = lab.hub.watch(object(ai(1))).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let snapshot = again.snapshot();
    assert!(subscribed(&snapshot), "{snapshot:?}");
    assert!(unchecked(&snapshot), "{snapshot:?}");
    drop(again);
    settle().await;
    lab.stop().await;
}
