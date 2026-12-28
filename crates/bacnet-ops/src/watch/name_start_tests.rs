//! When a following point runs though nothing names its device (#2833): the
//! table in `device/naming.rs`, state by state, and every order of two
//! answers against the one rule behind it. Once the device's last answer to
//! the question which instance it is was no name, no following point runs at
//! its address until it names itself. On paused time, against the lab device.

use std::sync::atomic::Ordering;

use tokio::time::Instant;

use super::hub::*;
use super::name_refusal_tests::{
    EVERY, HOUR, LATE, REQUESTS, asked, fails, following, polling, start, waits_for_its_name,
};
use super::takeover_tests::present;
use super::test_lab::{LAB, Lab, READ_PROPERTY, RPM, SUBSCRIBE_COV, lab_at, settle};
use super::*;
use crate::device::test_bus::failure::Failure;

/// The device leaves the question unanswered, however asked, or takes it.
fn drops_the_question(lab: &Lab, drops: bool) {
    lab.silent(|silent| silent.wildcard = drops);
}

fn is_live(lease: &Lease) -> bool {
    lease.snapshot().state == Phase::Live
}

/// The device aborted the question or refused it, so the first point waits.
/// It announces itself, which ends the client's mark, and loses the next
/// answer to the question. A second point that starts then waits too, and
/// neither runs until the device names itself.
#[tokio::test(start_paused = true)]
async fn a_point_started_after_a_lost_answer_waits_as_the_one_before_it() {
    for (requests, how) in REQUESTS
        .into_iter()
        .flat_map(|r| [Failure::BUSY, Failure::UNKNOWN_OBJECT].map(|how| (r, how)))
    {
        let what = format!("{requests:?}, {how:?}");
        let lab = start(WatchOptions::default(), requests).await;
        fails(&lab, Some(how));
        let from = Instant::now();
        let first = lab.hub.watch(following(1)).unwrap();
        settle().await;
        assert!(waits_for_its_name(&first), "{what}");
        drops_the_question(&lab, true);
        lab.announce(LAB);
        settle().await;
        assert!(!lab.client.wildcard_refused(&lab_at()), "{what}");
        // With nothing else to ask, the device may count as silent by a
        // lost answer, until the second point's first read finds it there.
        tokio::time::sleep(EVERY * 8).await;
        let second = lab.hub.watch(following(2)).unwrap();
        tokio::time::sleep(EVERY * 24).await;
        assert!(
            waits_for_its_name(&second),
            "{what}: {:?}",
            second.snapshot()
        );
        for lease in [&first, &second] {
            assert!(!is_live(lease), "{what}: {:?}", lease.snapshot());
            assert!(present(lease).is_none(), "{what}");
        }
        assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0, "{what}");
        fails(&lab, None);
        drops_the_question(&lab, false);
        tokio::time::sleep(HOUR + EVERY).await;
        for lease in [&first, &second] {
            assert!(is_live(lease), "{what}: {:?}", lease.snapshot());
            assert_eq!(lease.shared.confirmed(), Some(LAB), "{what}");
        }
        drop((first, second));
        lab.stop().await;
    }
}

/// The device fails a point's whole first read, as one short of resources
/// aborts it: the question goes all the same, before anything is
/// subscribed, and decides.
#[tokio::test(start_paused = true)]
async fn a_point_whose_first_read_fails_is_asked_for_all_the_same() {
    for requests in REQUESTS {
        for how in [Some(Failure::BUSY), Some(Failure::UNKNOWN_OBJECT), None] {
            let what = format!("{requests:?}, {how:?}");
            let lab = start(WatchOptions::default(), requests).await;
            fails(&lab, how);
            lab.quirks.fail_rpm.store(true, Ordering::Relaxed);
            let from = Instant::now();
            let lease = lab.hub.watch(following(1)).unwrap();
            settle().await;
            assert_eq!(asked(&lab, from).len(), 1, "{what}");
            let snapshot = lease.snapshot();
            if how.is_some() {
                assert!(waits_for_its_name(&lease), "{what}: {snapshot:?}");
                assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0, "{what}");
            } else {
                assert!(is_live(&lease), "{what}: {snapshot:?}");
                assert_eq!(lease.shared.confirmed(), Some(LAB), "{what}");
            }
            drop(lease);
            lab.stop().await;
        }
    }
}

/// The question a start asks is lost, which says nothing of the device: the
/// point runs without a name. The next time the device is asked, it answers
/// with no name: the point waits from there, subscribed or polled, and runs
/// again once the device names itself.
#[tokio::test(start_paused = true)]
async fn a_point_running_without_a_name_waits_once_its_device_gives_none() {
    for (subscribe, how) in [(true, Failure::BUSY), (false, Failure::UNKNOWN_OBJECT)] {
        let what = format!("subscribed {subscribe}, {how:?}");
        let options = WatchOptions {
            subscribe,
            ..WatchOptions::default()
        };
        let lab = start(options, REQUESTS[0]).await;
        drops_the_question(&lab, true);
        let from = Instant::now();
        let lease = lab.hub.watch(following(1)).unwrap();
        tokio::time::sleep(EVERY * 6).await;
        assert!(is_live(&lease), "{what}: {:?}", lease.snapshot());
        assert_eq!(lease.shared.confirmed(), None, "{what}");
        assert!(present(&lease).is_some(), "{what}");
        // Asked again within the hour.
        fails(&lab, Some(how));
        drops_the_question(&lab, false);
        tokio::time::sleep(HOUR).await;
        assert!(waits_for_its_name(&lease), "{what}: {:?}", lease.snapshot());
        assert!(!asked(&lab, from).is_empty(), "{what}");
        fails(&lab, None);
        tokio::time::sleep(HOUR + EVERY).await;
        assert!(is_live(&lease), "{what}: {:?}", lease.snapshot());
        assert_eq!(lease.shared.confirmed(), Some(LAB), "{what}");
        drop(lease);
        lab.stop().await;
    }
}

/// The client's link fails a start's reads, so nothing was asked, and takes
/// its subscription: the point runs, and the question goes as soon as the
/// link takes it. Answered with no name, the point waits; so does one whose
/// device gave none before, whatever the link does.
#[tokio::test(start_paused = true)]
async fn a_start_the_client_failed_is_asked_for_once_the_link_is_back() {
    for how in [None, Some(Failure::BUSY), Some(Failure::UNKNOWN_OBJECT)] {
        let lab = start(WatchOptions::default(), REQUESTS[0]).await;
        fails(&lab, how);
        lab.quirks.unsent_reads.store(true, Ordering::Relaxed);
        let from = Instant::now();
        let first = lab.hub.watch(following(1)).unwrap();
        settle().await;
        assert!(asked(&lab, from).is_empty(), "{how:?}");
        lab.quirks.unsent_reads.store(false, Ordering::Relaxed);
        tokio::time::sleep(EVERY * 2 + LATE).await;
        assert!(!asked(&lab, from).is_empty(), "{how:?}");
        lab.quirks.unsent_reads.store(true, Ordering::Relaxed);
        let from = Instant::now();
        let second = lab.hub.watch(following(2)).unwrap();
        settle().await;
        for lease in [&first, &second] {
            let snapshot = lease.snapshot();
            match how {
                None => assert_eq!(lease.shared.confirmed(), Some(LAB), "{snapshot:?}"),
                Some(_) => assert!(waits_for_its_name(lease), "{how:?}: {snapshot:?}"),
            }
        }
        if how.is_some() {
            assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0, "{how:?}");
        }
        lab.quirks.unsent_reads.store(false, Ordering::Relaxed);
        drop((first, second));
        lab.stop().await;
    }
}

/// The first read of a second point is lost, and the client's link fails the
/// probes after it, so nobody's silence is shown: once the link is back, the
/// point is asked for alone. That its object answers doesn't let it run at a
/// device that gave no name before: it waits as the first one does.
#[tokio::test(start_paused = true)]
async fn a_point_whose_start_was_lost_waits_as_the_others_do() {
    for (requests, rpm) in [(3, 0), (1, 0)].map(|r| [(r, true), (r, false)]).concat() {
        let what = format!("{requests:?}, rpm {rpm}");
        let lab = start(polling(), requests).await;
        lab.quirks.refuse_rpm.store(!rpm, Ordering::Relaxed);
        fails(&lab, Some(Failure::BUSY));
        let first = lab.hub.watch(following(1)).unwrap();
        // Asked after 10, 30 and 70 s, the question goes next after 150: the
        // second point's object is asked for before that.
        tokio::time::sleep(EVERY * 9).await;
        assert!(waits_for_its_name(&first), "{what}");
        lab.silent(|silent| silent.next = 1);
        let second = lab.hub.watch(following(2)).unwrap();
        settle().await;
        lab.quirks.unsent_reads.store(true, Ordering::Relaxed);
        tokio::time::sleep(EVERY / 2).await;
        lab.quirks.unsent_reads.store(false, Ordering::Relaxed);
        let from = Instant::now();
        while from.elapsed() < EVERY * 12 {
            tokio::time::sleep(LATE / 4).await;
            assert!(!is_live(&second), "{what}: {:?}", second.snapshot());
            assert!(present(&second).is_none(), "{what}");
        }
        assert!(
            waits_for_its_name(&second),
            "{what}: {:?}",
            second.snapshot()
        );
        fails(&lab, None);
        tokio::time::sleep(EVERY * 24).await;
        assert!(is_live(&second), "{what}: {:?}", second.snapshot());
        drop((first, second));
        lab.stop().await;
    }
}

/// How the device, or the way to it, treats the question for a while.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Treats {
    Names,
    Aborts,
    Refuses,
    Drops,
    /// The client's own link refuses every read.
    Unsent,
}

const TREATS: [Treats; 5] = [
    Treats::Names,
    Treats::Aborts,
    Treats::Refuses,
    Treats::Drops,
    Treats::Unsent,
];

impl Treats {
    fn set(self, lab: &Lab) {
        fails(
            lab,
            match self {
                Self::Aborts => Some(Failure::BUSY),
                Self::Refuses => Some(Failure::UNKNOWN_OBJECT),
                _ => None,
            },
        );
        drops_the_question(lab, self == Self::Drops);
        let unsent = self == Self::Unsent;
        lab.quirks.unsent_reads.store(unsent, Ordering::Relaxed);
    }
}

/// Such spells one after another, a point watched at the start of each. What
/// the device last answered decides, by a model of two states: no answer
/// yet, or a name, and a point may run; no name, and every point without one
/// waits. While it names itself all run, confirmed. `n` chooses the rest: a
/// subscribed point or a polled one, a device without ReadPropertyMultiple,
/// and whether the device announces itself as each spell starts, which may
/// end the client's mark.
async fn spells_one_after_another(n: usize, spells: &[Treats]) {
    let options = WatchOptions {
        subscribe: n.is_multiple_of(2),
        poll_every: EVERY * 30,
        ..WatchOptions::default()
    };
    let mut lab = start(options, REQUESTS[0]).await;
    let rpm = !n.is_multiple_of(3);
    lab.quirks.refuse_rpm.store(!rpm, Ordering::Relaxed);
    lab.rest();
    // Whether its last answer was a name, once it gave one.
    let mut named = None;
    // How long the next question may take to come.
    let mut lasts = EVERY * 12;
    let mut leases = Vec::new();
    for (at, spell) in spells.iter().enumerate() {
        spell.set(&lab);
        if n.is_multiple_of(4) {
            lab.announce(LAB);
            settle().await;
        }
        let n_th = u32::try_from(at).unwrap() + 1;
        leases.push(lab.hub.watch(following(n_th)).unwrap());
        tokio::time::sleep(lasts).await;
        if *spell != Treats::Names {
            // Refused or lost, an hour; else twice the last wait at most.
            lasts = match spell {
                Treats::Refuses | Treats::Drops => HOUR + EVERY * 2,
                _ => (lasts * 3).min(HOUR + EVERY * 2),
            };
        }
        named = match spell {
            Treats::Names => Some(true),
            Treats::Aborts | Treats::Refuses => Some(false),
            Treats::Drops | Treats::Unsent => named,
        };
        for lease in &leases {
            let snapshot = lease.snapshot();
            let point = &lease.shared.point;
            let what = format!("run {n}, {spells:?}, spell {at}, {point}: {snapshot:?}");
            let confirmed = lease.shared.confirmed().is_some();
            if *spell == Treats::Names {
                assert!(confirmed && is_live(lease), "{what}");
            }
            if named == Some(false) && !confirmed {
                assert!(!is_live(lease), "{what}");
                assert!(
                    *spell == Treats::Unsent || snapshot.why == Some(Why::Unconfirmed),
                    "{what}"
                );
            }
            if named.is_none() && *spell == Treats::Drops {
                assert!(is_live(lease), "{what}");
            }
        }
    }
    lab.quirks.unsent_reads.store(false, Ordering::Relaxed);
    drop(leases);
    lab.stop().await;
}

/// Every order of two spells. All orders of three, by hand, with
/// `WATCH_ORDERS=3`.
#[tokio::test(start_paused = true)]
async fn what_the_device_answered_last_decides_in_every_order() {
    let spells = std::env::var("WATCH_ORDERS").map_or(2, |spells| spells.parse().unwrap());
    let orders = TREATS.len().pow(spells);
    for order in 0..orders {
        let digit = |place| TREATS[order / TREATS.len().pow(place) % TREATS.len()];
        let run: Vec<Treats> = (0..spells).map(digit).collect();
        spells_one_after_another(order, &run).await;
    }
}

/// A point that waits costs its device nothing but the question: no poll,
/// no renewal and no start.
#[tokio::test(start_paused = true)]
async fn a_point_that_waits_costs_only_the_question() {
    let lab = start(polling(), REQUESTS[0]).await;
    fails(&lab, Some(Failure::BUSY));
    let lease = lab.hub.watch(following(1)).unwrap();
    settle().await;
    assert!(waits_for_its_name(&lease));
    assert!(!lab.client.wildcard_refused(&lab_at()));
    let from = Instant::now();
    tokio::time::sleep(HOUR).await;
    let questions = asked(&lab, from).len();
    assert!((8..=9).contains(&questions), "{questions}");
    assert_eq!(lab.sent(READ_PROPERTY, from), questions);
    assert_eq!(lab.sent(RPM, from), 0);
    drop(lease);
    lab.stop().await;
}
