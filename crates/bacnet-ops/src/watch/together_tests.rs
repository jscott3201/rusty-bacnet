//! Requests kept together (#3231) beside a hub that watches the same
//! device: its polls, renewals and cancels wait for the end, and none of
//! that waiting is taken for the device's silence.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_client::client::ClientOptions;
use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::Watched;
use super::hub::{Lifetime, Phase, Snapshot, WatchOptions};
use super::jobs::{self, CancelEnd};
use super::test_lab::{LAB, Lab, RP, RPM, SUBSCRIBE_COV, ai, lab_at, nc, object, settle};
use crate::client::contact::{self, Contact, Kind};
use crate::error::OpsError;
use crate::limits::{TogetherError, TogetherOptions};
use crate::write::Priority;

/// WriteProperty.
const WP: u8 = 15;

fn polled_every_second() -> WatchOptions {
    WatchOptions {
        poll_every: Duration::from_secs(1),
        poll_floor: Duration::from_secs(1),
        ..WatchOptions::default()
    }
}

/// What a front end shows of a point, the values and counts aside.
fn state(snapshot: &Snapshot) -> String {
    let Snapshot {
        state, why, note, ..
    } = snapshot;
    format!("{state:?} {why:?} {note:?}")
}

/// The hub polls the device every second and a renewal falls due while a
/// read, a write and a read back go to it, half a second apart: nothing
/// goes between them. The renewal and the poll go after.
#[tokio::test(start_paused = true)]
async fn no_poll_or_renewal_goes_between_the_requests_of_a_unit() {
    let options = WatchOptions {
        lifetime: Lifetime::new(60).unwrap(),
        renewal_margin: Duration::from_secs(20),
        ..polled_every_second()
    };
    let lab = Lab::start(options).await;
    lab.client.limits().renew_together();
    let polled = lab.hub.watch(object(nc(1))).unwrap();
    let subscribed = lab.hub.watch(object(ai(1))).unwrap();
    settle().await;
    let renewal = lab.sent_at(SUBSCRIBE_COV)[0] + Duration::from_secs(40);
    tokio::time::sleep_until(renewal - Duration::from_millis(600)).await;
    assert_eq!(polled.snapshot().state, Phase::Live);
    let before = lab.services().len();
    let device = lab.client.device(LAB).await.unwrap();
    let pause = || tokio::time::sleep(Duration::from_millis(500));
    let work = async {
        let old = device.read("bv:1 pv").await?;
        pause().await;
        let written = device.write("bv:1 pv", "active", Priority::new(8).ok());
        written.await?;
        pause().await;
        let new = device.read("bv:1 pv").await?;
        Ok::<_, OpsError>((old.text, new.text))
    };
    let (old, new) = device
        .together(TogetherOptions::default(), work)
        .await
        .unwrap();
    assert_ne!(old, new, "the write took effect");
    assert!(
        Instant::now() > renewal,
        "the renewal fell due in the middle"
    );
    assert_eq!(lab.services()[before..], [RP, WP, RP]);
    settle().await;
    let mut after = lab.services().split_off(before + 3);
    after.sort();
    assert_eq!(after, [SUBSCRIBE_COV, RPM]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(subscribed.snapshot().renewals, 1);
    drop((polled, subscribed, device));
    lab.stop().await;
}

/// A unit that holds the device for 45 s, longer than a cancel waits for
/// its turn, changes no point's state, while its polls wait and a cancel
/// gives up; and the polls go on at its end, the device in no backoff.
#[tokio::test(start_paused = true)]
async fn a_long_unit_changes_no_points_state() {
    let lab = Lab::start(polled_every_second()).await;
    let polled = lab.hub.watch(object(nc(1))).unwrap();
    let subscribed = lab.hub.watch(object(ai(1))).unwrap();
    let dropped = lab.hub.watch(object(ai(2))).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let shown = [&polled, &subscribed].map(|lease| state(&lease.snapshot()));
    let device = lab.client.device(LAB).await.unwrap();
    let options = TogetherOptions::new().with_longest(Duration::from_secs(90));
    let from = Instant::now();
    device
        .together(options, async {
            device.read("bv:1 pv").await.unwrap();
            drop(dropped);
            for _ in 0..45 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let now = [&polled, &subscribed].map(|lease| state(&lease.snapshot()));
                assert_eq!(now, shown);
            }
            device.read("bv:1 pv").await.unwrap();
        })
        .await;
    let end = Instant::now();
    assert_eq!(lab.sent(RPM, from) + lab.sent(SUBSCRIBE_COV, from), 0);
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    let polls = lab.sent(RPM, end);
    assert!((3..=4).contains(&polls), "{polls} polls after the unit");
    let now = [&polled, &subscribed].map(|lease| state(&lease.snapshot()));
    assert_eq!(now, shown);
    drop((polled, subscribed, device));
    lab.stop().await;
}

/// A poll that waits for a unit is running, not late (#3188): it goes at
/// the unit's end, the polls due while it waited are skipped, and the next
/// go at the instants they were due at before.
#[tokio::test(start_paused = true)]
async fn a_poll_behind_a_unit_keeps_the_instants_of_the_next() {
    let lab = Lab::start(polled_every_second()).await;
    let polled = lab.hub.watch(object(nc(1))).unwrap();
    tokio::time::sleep(Duration::from_millis(3_500)).await;
    let last = *lab.sent_at(RPM).last().unwrap();
    let device = lab.client.device(LAB).await.unwrap();
    let work = async {
        device.read("bv:1 pv").await.unwrap();
        tokio::time::sleep_until(last + Duration::from_millis(2_750)).await;
    };
    device.together(TogetherOptions::default(), work).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut polls = lab.sent_at(RPM);
    polls.retain(|at| *at > last);
    let polls: Vec<u128> = polls.iter().map(|at| (*at - last).as_millis()).collect();
    assert_eq!(polls, [2_750, 3_000, 4_000]);
    drop((polled, device));
    lab.stop().await;
}

/// A cancel that gives up waiting for its turn behind a unit is no silence
/// of the device's: the poll that waits behind it goes at the unit's end,
/// not after the backoff an unanswered request brings.
#[tokio::test(start_paused = true)]
async fn a_cancel_that_never_got_its_turn_starts_no_backoff() {
    let options = WatchOptions {
        poll_every: Duration::from_secs(5),
        ..polled_every_second()
    };
    let lab = Lab::start(options).await;
    let polled = lab.hub.watch(object(nc(1))).unwrap();
    let dropped = lab.hub.watch(object(ai(2))).unwrap();
    settle().await;
    let device = lab.client.device(LAB).await.unwrap();
    // Just after a poll, so the cancel is the hub's next job.
    let asked = lab.sent_at(RPM).len();
    while lab.sent_at(RPM).len() == asked {
        settle().await;
    }
    let from = Instant::now();
    let options = TogetherOptions::new().with_longest(Duration::from_secs(90));
    device
        .together(options, async {
            device.read("bv:1 pv").await.unwrap();
            drop(dropped);
            // The cancel waits 30 s for its turn.
            tokio::time::sleep(Duration::from_secs(31)).await;
            assert_eq!(lab.hub.stats().cancelling, 0, "it has given up");
        })
        .await;
    assert_eq!(lab.sent(RPM, from) + lab.sent(SUBSCRIBE_COV, from), 0);
    settle().await;
    assert_eq!(lab.sent(RPM, from), 1, "the poll went as the unit ended");
    assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0, "the cancel never does");
    assert_eq!(polled.snapshot().state, Phase::Live);
    drop((polled, device));
    lab.stop().await;
}

/// The cancel's two waits, each of 30 s: a cancel whose turn doesn't come
/// in the first ends as unsent, with nothing sent then or later, and one
/// whose turn comes after 29 s has the whole second one for its answer.
#[tokio::test(start_paused = true)]
async fn a_cancel_waits_for_its_turn_and_then_as_long_for_its_answer() {
    let patient = RequestSettings::new()
        .with_apdu_timeout(Duration::from_secs(90))
        .with_apdu_retries(0);
    let lab = Lab::start_asking(polled_every_second(), ClientOptions::default(), patient).await;
    lab.quirks.muted.store(true, Ordering::Relaxed);
    for (turn, end, took, sent) in [
        (45, CancelEnd::Unsent, 30, 0),
        (29, CancelEnd::Unanswered, 59, 1),
    ] {
        let limits = lab.client.limits();
        let device = lab_at();
        let from = Instant::now();
        let held = limits.together(&device, Duration::from_secs(90), async {
            drop(limits.turn(&device).await.unwrap());
            tokio::time::sleep(Duration::from_secs(turn)).await;
        });
        let cancel = async {
            settle().await;
            let from = Instant::now();
            let inner = Arc::clone(&lab.hub.inner);
            let point = (object(ai(1)), Watched::Object, lab_at());
            let contact = Contact::of(lab.client.low_level(), lab_at());
            let job = contact::Job::new(Arc::new(contact), Kind::Usual);
            let ended = job.run(jobs::cancel(inner, 7, point, None)).await;
            (ended, from.elapsed())
        };
        let ((), (ended, waited)) = tokio::join!(held, cancel);
        assert_eq!(ended, end);
        // It came a moment after the unit, whose end it waits for.
        let settled = Duration::from_secs(took) - waited;
        assert!(settled <= Duration::from_millis(200), "{waited:?}");
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(lab.sent(SUBSCRIBE_COV, from), sent);
    }
    lab.stop().await;
}

/// A shutdown ends after the time its caller gives, though a cancel waits
/// for its turn behind a unit; that one is given up with nothing sent, and
/// the shutdown says that not every cancel finished.
#[tokio::test(start_paused = true)]
async fn a_shutdown_keeps_to_its_wait_with_a_cancel_behind_a_unit() {
    let lab = Lab::start(polled_every_second()).await;
    let dropped = lab.hub.watch(object(ai(2))).unwrap();
    settle().await;
    let device = lab.client.device(LAB).await.unwrap();
    let options = TogetherOptions::new().with_longest(Duration::from_secs(90));
    device
        .together(options, async {
            device.read("bv:1 pv").await.unwrap();
            let from = Instant::now();
            drop(dropped);
            tokio::time::sleep(Duration::from_secs(1)).await;
            assert_eq!(lab.hub.stats().cancelling, 1);
            let wait = Duration::from_secs(2);
            assert!(!lab.hub.shutdown(wait).await, "the cancel didn't finish");
            assert_eq!(from.elapsed(), Duration::from_secs(3));
            assert_eq!(lab.hub.stats().cancelling, 0);
            tokio::time::sleep(Duration::from_secs(40)).await;
            assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0);
        })
        .await;
    drop(device);
    lab.stop().await;
}

/// Past the longest time a write fails here, says that nothing was sent,
/// and sends nothing; the point it names shows no change, and the device's
/// polls have gone on since.
#[tokio::test(start_paused = true)]
async fn a_write_after_the_longest_time_changes_no_point() {
    let lab = Lab::start(polled_every_second()).await;
    let polled = lab.hub.watch(object(nc(1))).unwrap();
    let watched = lab.hub.watch(object(ai(1))).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let shown = [&polled, &watched].map(|lease| state(&lease.snapshot()));
    let device = lab.client.device(LAB).await.unwrap();
    let options = TogetherOptions::new().with_longest(Duration::from_secs(2));
    let from = Instant::now();
    device
        .together(options, async {
            device.read("ai:1 pv").await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
            let error = device.write("ai:1 oos", "true", None).await.unwrap_err();
            assert!(
                matches!(error, OpsError::Together(TogetherError::TimeOver)),
                "{error:?}"
            );
            assert!(error.failed_locally());
        })
        .await;
    assert_eq!(lab.sent(WP, from), 0);
    assert!(lab.sent(RPM, from) >= 3, "polls from 2 s on");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let now = [&polled, &watched].map(|lease| state(&lease.snapshot()));
    assert_eq!(now, shown);
    drop((polled, watched, device));
    lab.stop().await;
}
