//! The note of a point that is live again (#3188): that of the reason it is
//! polled for, or none, whichever way it came back. While it was unreachable
//! its note said why.

use std::sync::atomic::Ordering;

use bacnet_types::primitives::PropertyValue;

use super::super::hub::{Backoff, Source};
use super::super::test_lab::{Quirks, ai};
use super::*;

/// What the note of a live point begins with, by why it is polled.
fn belongs(why: Option<&Why>) -> Option<&'static str> {
    Some(match why? {
        Why::PollOnly => "polled: the watch's settings poll every point",
        Why::Refused(_) => "COV refused: ",
        Why::Full(_) => "COV table full: ",
        Why::NoAnswer(_) => "no answer to the first read or the subscription: ",
        Why::Lapsed(_) => "COV renewal failed: ",
        Why::Capped => "polled: the device's subscriptions are capped",
        Why::Silent => "a check read found a change",
        why => panic!("no point is live for {why:?}"),
    })
}

/// The note of each live point of `leases` is the one of its reason.
fn belong(leases: &[Lease], what: &str) {
    for snapshot in leases.iter().map(Lease::snapshot) {
        if snapshot.state != Phase::Live {
            continue;
        }
        let (note, own) = (snapshot.note.as_deref(), belongs(snapshot.why.as_ref()));
        let same = match (note, own) {
            (Some(note), Some(own)) => note.starts_with(own),
            (note, own) => note == own,
        };
        assert!(same, "{what}: {snapshot:?}");
    }
}

/// Wait until `done`, with each live point's note its reason's meanwhile.
async fn until(leases: &[Lease], what: &str, done: impl Fn() -> bool) {
    let from = Instant::now();
    while !done() {
        belong(leases, what);
        let within = Duration::from_secs(1200);
        assert!(from.elapsed() < within, "not within {within:?}: {what}");
        tokio::time::sleep(TICK).await;
    }
    belong(leases, what);
}

/// The device answers no read from now on, or all again.
fn silent(case: &Case, on: bool) {
    case.lab.silent(|silent| silent.reads = on);
}

fn is_subscribed(lease: &Lease) -> bool {
    is_live(lease) && lease.snapshot().source == Some(Source::Cov)
}

/// For each reason a point is polled for: after an outage it is live by a
/// poll, with the note it had before.
#[tokio::test(start_paused = true)]
async fn a_polled_point_back_from_an_outage_has_the_note_of_its_reason() {
    type Set = fn(&Quirks);
    let nothing: Set = |_| {};
    let refused: Set = |quirks| quirks.refuse_cov.store(true, Ordering::Relaxed);
    let full: Set = |quirks| quirks.full_cov.store(1, Ordering::Relaxed);
    let unanswered: Set = |quirks| quirks.swallow_cov.store(1, Ordering::Relaxed);
    for (what, set) in [
        ("polls only", nothing),
        ("refused", refused),
        ("full", full),
        ("unanswered", unanswered),
    ] {
        let options = WatchOptions {
            subscribe: what != "polls only",
            // Past the end of this.
            retry_cov: Backoff::fixed(Duration::from_secs(7200)),
            ..values()
        };
        let case = Case::start(1, options, REQUESTS[0]).await;
        set(&case.lab.quirks);
        let leases = case.watch(1);
        let live = || is_live(&leases[0]);
        until(&leases, what, live).await;
        tokio::time::sleep(2 * EVERY).await;
        let before = leases[0].snapshot();
        assert!(before.note.is_some(), "{what}: {before:?}");
        silent(&case, true);
        until(&leases, what, || is_unreachable(&leases[0])).await;
        let gone = leases[0].snapshot();
        assert_ne!(gone.note, before.note, "{what}");
        silent(&case, false);
        until(&leases, what, live).await;
        let back = leases[0].snapshot();
        assert_eq!((&gone.why, &back.why), (&before.why, &before.why));
        assert_eq!(back.note, before.note, "{what}");
        drop(leases);
        case.lab.stop().await;
    }
}

/// A subscribed point and a polled one through every way back to live: a
/// notification, a poll, the first read of a device that answers again, the
/// ask alone of a silent object, that of a point whose renewal failed, and a
/// new start.
#[tokio::test(start_paused = true)]
async fn whichever_way_a_point_is_live_again_its_note_is_of_no_outage() {
    let options = WatchOptions {
        max_subscriptions: Some(1),
        reads: Reads::value(),
        ..WatchOptions::default()
    };
    let case = Case::start(2, options, REQUESTS[0]).await;
    let leases = case.watch(2);
    let settled = || is_subscribed(&leases[0]) && is_live(&leases[1]);
    until(&leases, "started", settled).await;

    silent(&case, true);
    until(&leases, "silent", || together(&leases)).await;
    let server = &case.lab.server;
    let value = PropertyValue::Real(42.0);
    server.set_present_value_local(&ai(1), value).await.unwrap();
    until(&leases, "a notification", || is_live(&leases[0])).await;
    assert!(is_unreachable(&leases[1]));
    silent(&case, false);
    until(&leases, "a poll", settled).await;

    silent(&case, true);
    until(&leases, "silent again", || together(&leases)).await;
    silent(&case, false);
    until(&leases, "the first read", settled).await;

    case.lab.silent(|silent| silent.objects = vec![ai(2)]);
    until(&leases, "a silent object", || unanswered(&leases[1])).await;
    case.lab.silent(|silent| silent.objects.clear());
    until(&leases, "an ask alone", settled).await;

    case.lab.quirks.swallow_cov.store(1, Ordering::Relaxed);
    let gone = || is_unreachable(&leases[0]);
    until(&leases, "a failed renewal", gone).await;
    let lapsed = || matches!(leases[0].snapshot().why, Some(Why::Lapsed(_)));
    until(&leases, "asked alone", || is_live(&leases[0]) && lapsed()).await;
    until(&leases, "a new start", settled).await;
    let notes = [0, 1].map(|n: usize| leases[n].snapshot().note.is_some());
    assert_eq!(notes, [false, true]);
    drop(leases);
    case.lab.stop().await;
}
