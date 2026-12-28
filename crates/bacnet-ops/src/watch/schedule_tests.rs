//! The poll interval in a hub (#3188): it counts from the start of a poll,
//! whatever the polls take, and check reads as frequent as the polls ride
//! in each.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_client::client::ClientOptions;
use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::hub::{Backoff, Phase, WatchOptions};
use super::test_lab::{Lab, Place, RPM, ai, nc, object, settle};

/// The poll interval of these tests.
const EVERY: Duration = Duration::from_secs(5);

/// How late a poll that is due goes: the hub looks every 250 ms.
const TICK: Duration = Duration::from_millis(250);

/// A lab polled every [`EVERY`], whose device takes `takes` to answer an
/// RPM.
async fn lab(takes: Duration, options: WatchOptions) -> Lab {
    lab_at(Place::Local, takes, options).await
}

/// The same with the device at `place`.
async fn lab_at(place: Place, takes: Duration, options: WatchOptions) -> Lab {
    let options = WatchOptions {
        poll_every: EVERY,
        poll_floor: EVERY,
        ..options
    };
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_secs(10))
        .with_apdu_retries(0);
    let client = ClientOptions::default();
    let lab = Lab::start_holding((3, place), options, client, requests).await;
    *lab.quirks.rpm_takes.lock().unwrap() = takes;
    lab
}

/// When each poll of an hour went, from the first after the first read, of a
/// device at `place`.
async fn an_hour_of_polls(place: Place, takes: Duration) -> Vec<Instant> {
    let lab = lab_at(place, takes, WatchOptions::default()).await;
    let lease = lab.hub.watch(lab.object(nc(1))).unwrap();
    while lab.sent_at(RPM).len() < 2 {
        settle().await;
    }
    let first = lab.sent_at(RPM)[1];
    tokio::time::sleep_until(first + Duration::from_secs(3600) - TICK).await;
    assert_eq!(lease.snapshot().state, Phase::Live);
    let polls = lab.sent_at(RPM).split_off(1);
    lab.stop().await;
    polls
}

/// Every poll went a whole number of `every` after the first, give or take
/// a tick.
fn assert_apart(polls: &[Instant], every: Duration) {
    for (number, poll) in (0u32..).zip(polls) {
        let off = poll.duration_since(polls[0]).abs_diff(every * number);
        assert!(off <= TICK, "poll {number} is off by {off:?}");
    }
}

/// Acceptance: polls that take 1 s, every 5 s: 720 in an hour, where an
/// interval from a poll's end gave 600.
#[tokio::test(start_paused = true)]
async fn the_time_a_poll_takes_does_not_add_to_the_interval() {
    for place in [Place::Local, Place::Routed] {
        let polls = an_hour_of_polls(place, Duration::from_secs(1)).await;
        assert_eq!(polls.len(), 720, "{place:?}");
        assert_apart(&polls, EVERY);
    }
}

/// Acceptance: polls that take 6 s, every 5 s: each skips the instant it
/// runs past, so one goes every 10 s and no two are out at once.
#[tokio::test(start_paused = true)]
async fn a_poll_longer_than_the_interval_skips_an_instant() {
    for place in [Place::Local, Place::Routed] {
        let polls = an_hour_of_polls(place, Duration::from_secs(6)).await;
        assert_eq!(polls.len(), 360, "{place:?}");
        assert_apart(&polls, 2 * EVERY);
    }
}

/// A poll goes at the instant it is due, not at the scheduler's next look:
/// between looks no poll is late, so none moves the instants.
#[tokio::test(start_paused = true)]
async fn a_poll_goes_at_its_instant() {
    let takes = Duration::from_millis(100);
    let lab = lab(takes, WatchOptions::default()).await;
    let _lease = lab.hub.watch(object(nc(1))).unwrap();
    tokio::time::sleep(Duration::from_secs(21)).await;
    let reads = lab.sent_at(RPM);
    // The first read stands in for a poll when it is answered.
    let answered = reads[0] + takes;
    let after: Vec<Duration> = reads[1..]
        .iter()
        .map(|at| at.duration_since(answered))
        .collect();
    assert_eq!(after, [1, 2, 3, 4].map(|n| EVERY * n));
    lab.stop().await;
}

/// A poll the device's other work holds up starts late, and the next goes a
/// whole interval after its start, not at the instant it would have had.
#[tokio::test(start_paused = true)]
async fn a_poll_that_starts_late_is_followed_an_interval_later() {
    let takes = Duration::from_secs(3);
    let lab = lab(takes, WatchOptions::default()).await;
    let _polled = lab.hub.watch(object(nc(1))).unwrap();
    while lab.sent_at(RPM).len() < 2 {
        settle().await;
    }
    // Its first read runs from 4 s to 7 s, past the instant at 5 s.
    let first = lab.sent_at(RPM)[1];
    tokio::time::sleep_until(first + Duration::from_secs(4)).await;
    let _later = lab.hub.watch(object(nc(2))).unwrap();
    tokio::time::sleep_until(first + Duration::from_secs(13)).await;
    let after: Vec<Duration> = lab.sent_at(RPM)[2..]
        .iter()
        .map(|at| at.duration_since(first))
        .collect();
    let at = [4, 7, 12].map(Duration::from_secs);
    assert_eq!(after.len(), at.len(), "{after:?}");
    for (after, at) in after.iter().zip(at) {
        assert!(after.abs_diff(at) <= TICK, "{after:?} for {at:?}");
    }
    lab.stop().await;
}

/// A device that comes back is polled every interval from the first poll
/// it answers, not at the instants from before its silence.
#[tokio::test(start_paused = true)]
async fn a_silence_starts_the_instants_again() {
    // A wait that ends at no instant from before. The poll and the probe
    // after it take their 10 s each.
    let options = WatchOptions {
        poll_backoff: Backoff::fixed(Duration::from_secs(12)),
        ..WatchOptions::default()
    };
    let lab = lab(Duration::ZERO, options).await;
    let lease = lab.hub.watch(object(nc(1))).unwrap();
    tokio::time::sleep(Duration::from_secs(11)).await;
    lab.quirks.muted.store(true, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(26)).await;
    assert_eq!(lease.snapshot().state, Phase::Unreachable);
    lab.quirks.muted.store(false, Ordering::Relaxed);
    let from = Instant::now();
    while lab.sent(RPM, from) == 0 {
        settle().await;
    }
    tokio::time::sleep(Duration::from_secs(29)).await;
    assert_eq!(lease.snapshot().state, Phase::Live);
    let polls = lab.sent_at(RPM);
    let back = polls.partition_point(|at| *at < from);
    assert_eq!(polls[back..].len(), 6);
    assert_apart(&polls[back..], EVERY);
    lab.stop().await;
}

/// A device left with nothing to poll keeps no instants: the first read of
/// a point it gets later stands in for a poll.
#[tokio::test(start_paused = true)]
async fn a_point_added_later_is_polled_an_interval_after_its_first_read() {
    let lab = lab(Duration::ZERO, WatchOptions::default()).await;
    let _subscribed = lab.hub.watch(object(ai(1))).unwrap();
    let polled = lab.hub.watch(object(nc(1))).unwrap();
    tokio::time::sleep(Duration::from_secs(11)).await;
    drop(polled);
    tokio::time::sleep(Duration::from_secs(12)).await;
    let from = Instant::now();
    let _later = lab.hub.watch(object(nc(2))).unwrap();
    tokio::time::sleep(Duration::from_secs(14)).await;
    let reads: Vec<_> = lab
        .sent_at(RPM)
        .into_iter()
        .filter(|at| *at >= from)
        .collect();
    assert_eq!(reads.len(), 3, "its first read and two polls");
    assert_apart(&reads, EVERY);
    lab.stop().await;
}

/// A check read as often as the polls rides in every poll, also when a
/// poll takes a while (#3137).
#[tokio::test(start_paused = true)]
async fn checks_as_frequent_as_the_polls_ride_in_each() {
    let options = WatchOptions {
        check_every: Some(EVERY),
        ..WatchOptions::default()
    };
    let lab = lab(Duration::from_secs(1), options).await;
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    while lab.sent_at(RPM).len() < 2 {
        settle().await;
    }
    let first = lab.sent_at(RPM)[1];
    tokio::time::sleep_until(first + Duration::from_secs(60) - TICK).await;
    let checks = lab.sent_at(RPM).split_off(1);
    assert_eq!(checks.len(), 12);
    assert_apart(&checks, EVERY);
    assert_eq!(lease.snapshot().checks, 12);
    lab.stop().await;
}
