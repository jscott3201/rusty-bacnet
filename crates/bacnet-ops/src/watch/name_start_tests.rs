//! When a following point runs though nothing names its device (#2833): the
//! table in `device/naming.rs`, state by state, and every order of two
//! answers against the one rule behind it. Once the device's last answer to
//! the question which instance it is was no name, no following point runs at
//! its address until it names itself. On paused time, against the lab device.

use std::sync::atomic::Ordering;

use tokio::time::Instant;

use super::hub::*;
use super::name_refusal_tests::{
    EVERY, HOUR, LATE, PLACED, REQUESTS, asked, fails, following, polling, start, start_at,
    waits_for_its_name,
};
use super::takeover_tests::present;
use super::test_lab::{
    LAB, Lab, Place, READ_PROPERTY, RPM, SUBSCRIBE_COV, ai, lab_at, object, settle,
};
use super::*;
use crate::device::test_bus::failure::Failure;

/// The device leaves the question unanswered, however asked, or takes it.
fn drops_the_question(lab: &Lab, drops: bool) {
    lab.silent(|silent| silent.wildcard = drops);
}

fn is_live(lease: &Lease) -> bool {
    lease.snapshot().state == Phase::Live
}

/// How often the first request to the device goes if none is answered:
/// behind a router once more than the client sends one, as nobody has heard
/// the device yet.
fn attempts(((_, retries), place): ((u64, u8), Place)) -> usize {
    let once_more = place != Place::Local && retries > 0;
    usize::from(retries) + 1 + usize::from(once_more)
}

/// The device aborted the question or refused it, so the first point waits.
/// It announces itself, which ends the client's mark, and loses the next
/// answer to the question. A second point that starts then waits too, and
/// neither runs until the device names itself. A point at the address,
/// polled without the question, tells that the device is there all the
/// while: that the answer is lost is then the question's alone.
#[tokio::test(start_paused = true)]
async fn a_point_started_after_a_lost_answer_waits_as_the_one_before_it() {
    for (requests, how, beside) in PLACED
        .into_iter()
        .flat_map(|r| [Failure::BUSY, Failure::UNKNOWN_OBJECT].map(|how| (r, how, false)))
        .chain([(PLACED[0], Failure::BUSY, true)])
    {
        let what = format!("{requests:?}, {how:?}, beside {beside}");
        let options = match beside {
            true => polling(),
            false => WatchOptions::default(),
        };
        let lab = start_at(options, requests).await;
        lab.quirks.refuse_rpm.store(beside, Ordering::Relaxed);
        fails(&lab, Some(how));
        let beside = beside.then(|| lab.hub.watch(lab.object(ai(3))).unwrap());
        let from = Instant::now();
        let first = lab.hub.watch(following(1)).unwrap();
        settle().await;
        assert!(waits_for_its_name(&first), "{what}");
        drops_the_question(&lab, true);
        lab.announce(LAB);
        settle().await;
        assert!(!lab.client.wildcard_refused(&lab.at), "{what}");
        // With nothing else to ask, the device may count as silent by a
        // lost answer, until the second point's first read finds it there.
        tokio::time::sleep(EVERY * 8).await;
        let second = lab.hub.watch(following(2)).unwrap();
        for _ in 0..24 {
            tokio::time::sleep(EVERY).await;
            for lease in [&first, &second] {
                assert!(!is_live(lease), "{what}: {:?}", lease.snapshot());
                assert!(present(lease).is_none(), "{what}");
            }
            assert!(beside.as_ref().is_none_or(is_live), "{what}");
        }
        assert!(
            waits_for_its_name(&second),
            "{what}: {:?}",
            second.snapshot()
        );
        assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0, "{what}");
        fails(&lab, None);
        drops_the_question(&lab, false);
        tokio::time::sleep(HOUR + EVERY).await;
        for lease in [&first, &second] {
            assert!(is_live(lease), "{what}: {:?}", lease.snapshot());
            assert_eq!(lease.shared.confirmed(), Some(LAB), "{what}");
        }
        drop((first, second, beside));
        lab.stop().await;
    }
}

/// The first read of a start is lost, and with it one request of those that
/// follow, whichever: a probe asks the device its name, or the start does
/// once the point is read alone. Whichever of them was answered decides: with
/// no name, the point doesn't run for a moment, though the other was lost;
/// with another device's, it is given up for that one, and nothing is
/// subscribed there.
#[tokio::test(start_paused = true)]
async fn an_answer_to_a_probe_is_the_start_s_own() {
    let other = LAB + 1;
    let answers = [
        (Some(Failure::BUSY), None),
        (Some(Failure::UNKNOWN_OBJECT), None),
        (None, Some(other)),
    ];
    let runs = PLACED
        .into_iter()
        .flat_map(|requests| answers.map(|answer| (requests, answer)));
    // The point's ten properties are read alone between the two questions.
    for ((requests, (how, named)), kept) in runs.flat_map(|run| (0..16).map(move |k| (run, k))) {
        let what = format!("{requests:?}, {how:?}, {named:?}, {kept} answered between");
        let lab = start_at(WatchOptions::default(), requests).await;
        fails(&lab, how);
        *lab.quirks.named.lock().unwrap() = named;
        // Every attempt of each of the two.
        let ((_, retries), _) = requests;
        let again = usize::from(retries) + 1;
        lab.silent(|silent| {
            silent.next = attempts(requests);
            let lost = std::iter::repeat_n(true, again);
            silent.then = std::iter::repeat_n(false, kept).chain(lost).collect();
        });
        let from = Instant::now();
        let lease = lab.hub.watch(following(1)).unwrap();
        // One that lost both starts again, behind a router later.
        let undecided =
            |lease: &Lease| matches!(lease.snapshot().why, None | Some(Why::NoAnswer(_)));
        while from.elapsed() < EVERY * 12 || undecided(&lease) {
            assert!(from.elapsed() < HOUR / 4, "{what}: {:?}", lease.snapshot());
            tokio::time::sleep(LATE / 2).await;
            assert!(!is_live(&lease), "{what}: {:?}", lease.snapshot());
            assert!(present(&lease).is_none(), "{what}");
        }
        assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0, "{what}");
        let why = lease.snapshot().why;
        let (watched, found) = (LAB, other);
        match named {
            Some(_) => assert_eq!(
                why,
                Some(Why::Replaced {
                    watched,
                    found: Some(found)
                }),
                "{what}"
            ),
            None => assert_eq!(why, Some(Why::Unconfirmed), "{what}"),
        }
        drop(lease);
        lab.stop().await;
    }
}

/// A probe that finds the device there by its name is answered for the
/// start: the question goes once, and the point runs, confirmed.
#[tokio::test(start_paused = true)]
async fn a_start_doesnt_ask_again_what_its_probe_was_told() {
    for (requests, how) in PLACED
        .into_iter()
        .flat_map(|r| [None, Some(Failure::BUSY)].map(|how| (r, how)))
    {
        let what = format!("{requests:?}, {how:?}");
        let lab = start_at(WatchOptions::default(), requests).await;
        fails(&lab, how);
        lab.silent(|silent| silent.next = attempts(requests));
        let from = Instant::now();
        let lease = lab.hub.watch(following(1)).unwrap();
        while from.elapsed() < EVERY * 4 {
            tokio::time::sleep(LATE / 10).await;
            let waits = waits_for_its_name(&lease);
            assert!(!waits || how.is_some(), "{what}: not for a moment");
        }
        // Then by the waits.
        let asked = asked(&lab, from);
        let soon = asked.iter().filter(|at| **at < asked[0] + EVERY / 2);
        assert_eq!(soon.count(), 1, "{what}: {asked:?}");
        match how {
            None => {
                assert!(is_live(&lease), "{what}: {:?}", lease.snapshot());
                assert_eq!(lease.shared.confirmed(), Some(LAB), "{what}");
                // The point started once: the first read lost, then the
                // question, its ten properties and the restart time.
                let lost = attempts(requests);
                assert_eq!(lab.sent(RPM, from), lost, "{what}");
                assert_eq!(lab.sent(READ_PROPERTY, from), 12, "{what}");
            }
            Some(_) => assert!(waits_for_its_name(&lease), "{what}"),
        }
        drop(lease);
        lab.stop().await;
    }
}

/// The name that a start is told, asked as nothing else names the device, is
/// that of every point there: one that ran by the discovery table's word
/// alone, its own question lost and nothing else asking, is of that device
/// from there on, though the table named another.
#[tokio::test(start_paused = true)]
async fn a_name_told_to_a_start_is_that_of_the_points_before_it() {
    let found = LAB + 1;
    let lab = start(WatchOptions::default(), REQUESTS[0]).await;
    lab.silent(|silent| silent.wildcard_alone = true);
    let before = lab.hub.watch(object(ai(1))).unwrap();
    tokio::time::sleep(EVERY * 2).await;
    assert!(is_live(&before), "{:?}", before.snapshot());
    assert_eq!(before.shared.identity(), Some(LAB));
    assert_eq!(before.shared.confirmed(), None);
    lab.client.low_level().clear_devices().await;
    lab.silent(|silent| silent.wildcard_alone = false);
    *lab.quirks.named.lock().unwrap() = Some(found);
    // Device `found`'s own object answers too.
    *lab.quirks.restart_time.lock().unwrap() = Some(1);
    let from = Instant::now();
    let started = lab.hub.watch(object(ai(2))).unwrap();
    settle().await;
    assert_eq!(asked(&lab, from).len(), 1);
    for lease in [&started, &before] {
        assert!(is_live(lease), "{:?}", lease.snapshot());
        assert_eq!(lease.shared.confirmed(), Some(found));
    }
    drop((before, started));
    lab.stop().await;
}

/// A device was away until the discovery table lost its row, and another has
/// its address now: a start for that one is told its name, and the point
/// confirmed as the first one's is given up, by the start's question alone.
#[tokio::test(start_paused = true)]
async fn a_name_told_to_a_start_gives_up_the_points_of_the_device_before() {
    let (watched, found) = (LAB, LAB + 1);
    // No poll asks before the start does.
    let options = WatchOptions {
        poll_every: EVERY * 60,
        ..WatchOptions::default()
    };
    let lab = start(options, REQUESTS[0]).await;
    lab.client.low_level().clear_devices().await;
    let before = lab.hub.watch(object(ai(1))).unwrap();
    settle().await;
    assert!(is_live(&before), "{:?}", before.snapshot());
    assert_eq!(before.shared.confirmed(), Some(watched));
    let table = lab.client.low_level();
    table.add_device(watched, &[2]).await.unwrap();
    lab.off_the_link(true);
    tokio::time::sleep(HOUR / 3).await;
    assert_eq!(lab.client.said(&lab_at()), None);
    lab.off_the_link(false);
    // The application's own word on the address, which asks nothing.
    table.add_device(found, &[2]).await.unwrap();
    *lab.quirks.named.lock().unwrap() = Some(found);
    // Device `found`'s own object answers too.
    *lab.quirks.restart_time.lock().unwrap() = Some(1);
    let from = Instant::now();
    let point = Point {
        device: Binding::Follows {
            instance: found,
            network: None,
        },
        ..following(2)
    };
    let started = lab.hub.watch(point).unwrap();
    settle().await;
    assert_eq!(asked(&lab, from).len(), 1);
    assert!(is_live(&started), "{:?}", started.snapshot());
    assert_eq!(started.shared.confirmed(), Some(found));
    let gone = before.snapshot();
    assert_eq!(
        gone.why,
        Some(Why::Replaced {
            watched,
            found: Some(found)
        }),
        "{gone:?}"
    );
    assert!(present(&before).is_none());
    drop((before, started));
    lab.stop().await;
}

/// A start loses its first read, and the probe after it is told that another
/// device answers there now than the one an answer named before, for this
/// pinned point as it started first, or for one beside it. Both are given up
/// for the device there, whatever the table names: nothing is subscribed
/// there, and the start's question is the only one asked for them.
#[tokio::test(start_paused = true)]
async fn a_pinned_point_isnt_subscribed_at_the_device_its_probe_found() {
    let (watched, found) = (LAB, LAB + 1);
    let beside = [None, Some(object(ai(2))), Some(following(2))];
    let runs = REQUESTS
        .into_iter()
        .flat_map(|requests| [watched, found].map(|row| (requests, row)));
    for ((requests, row), beside) in runs.flat_map(|run| beside.clone().map(|b| (run, b))) {
        let what = format!("{requests:?}, the table names {row}, beside {beside:?}");
        // No poll asks before the start does.
        let options = WatchOptions {
            poll_every: EVERY * 60,
            ..WatchOptions::default()
        };
        let retry = options.retry_cov.first;
        let follows = beside == Some(following(2));
        let lab = start(options, requests).await;
        // Nothing but an answer names the device.
        lab.client.low_level().clear_devices().await;
        let mut leases = Vec::new();
        if let Some(beside) = beside {
            lab.client.low_level().add_device(LAB, &[2]).await.unwrap();
            leases.push(lab.hub.watch(beside).unwrap());
            settle().await;
        } else {
            // Its first subscription isn't taken, so it starts again.
            lab.quirks.full_cov.store(1, Ordering::Relaxed);
            leases.push(lab.hub.watch(object(ai(1))).unwrap());
            tokio::time::sleep(retry - LATE * 2).await;
        }
        assert!(is_live(&leases[0]), "{what}");
        assert_eq!(leases[0].shared.confirmed(), Some(watched), "{what}");
        lab.client.low_level().add_device(row, &[2]).await.unwrap();
        *lab.quirks.named.lock().unwrap() = Some(found);
        lab.silent(|silent| silent.next = usize::from(requests.1) + 1);
        let from = Instant::now();
        if leases[0].snapshot().source == Some(Source::Cov) {
            leases.push(lab.hub.watch(object(ai(1))).unwrap());
        }
        tokio::time::sleep(HOUR).await;
        for lease in &leases {
            let snapshot = lease.snapshot();
            let why = Some(Why::Replaced {
                watched,
                found: Some(found),
            });
            assert_eq!(snapshot.why, why, "{what}: {snapshot:?}");
            assert!(present(lease).is_none(), "{what}");
        }
        // A following point's device is looked for elsewhere, with a question
        // of its own.
        assert_eq!(asked(&lab, from).len(), 1 + usize::from(follows), "{what}");
        assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0, "{what}");
        assert!(!lab.lost(from).is_empty(), "{what}");
        drop(leases);
        lab.stop().await;
    }
}

/// How the watched device is back after another was at its address.
#[derive(Debug, Clone, Copy)]
enum Back {
    /// It says nothing by itself.
    Silent,
    /// It announces itself as the point's start reads.
    Announced,
}

/// Another device was at the address for a moment, and only a handle asked
/// it, so that is the name the client remembers. The watched one is back as
/// a pinned point starts again, its subscription not taken before. The start
/// wasn't told that name: neither it nor the point beside it is given up, and
/// both are still the watched device's, whatever the table names.
#[tokio::test(start_paused = true)]
async fn a_name_from_before_a_start_gives_up_no_pinned_point() {
    let rows = [None, Some(LAB), Some(LAB + 1)];
    let backs = [Back::Silent, Back::Announced];
    let runs = rows
        .into_iter()
        .flat_map(|row| backs.map(|back| (row, back)))
        .flat_map(|run| [1, 60].map(|polls| (run, polls)));
    for ((row, back), polls) in runs {
        let what = format!("the table names {row:?}, {back:?}, polled each {polls}");
        let options = WatchOptions {
            poll_every: EVERY * polls,
            ..WatchOptions::default()
        };
        let retry = options.retry_cov.first;
        let lab = start(options, REQUESTS[0]).await;
        let table = lab.client.low_level();
        table.clear_devices().await;
        let beside = lab.hub.watch(object(ai(2))).unwrap();
        settle().await;
        lab.quirks.full_cov.store(1, Ordering::Relaxed);
        let lease = lab.hub.watch(object(ai(1))).unwrap();
        // Or a poll of this one asks the device.
        lab.quirks.refuse_rpm.store(polls == 1, Ordering::Relaxed);
        tokio::time::sleep(retry - LATE * 4).await;
        assert_eq!(beside.snapshot().source, Some(Source::Cov), "{what}");
        assert_eq!(lease.snapshot().source, Some(Source::Poll), "{what}");
        if let Some(row) = row {
            table.add_device(row, &[2]).await.unwrap();
        }
        *lab.quirks.named.lock().unwrap() = Some(LAB + 1);
        let asked = lab.client.ask_instance(&lab_at()).await;
        assert_eq!(asked.unwrap(), LAB + 1);
        *lab.quirks.named.lock().unwrap() = None;
        *lab.quirks.rpm_takes.lock().unwrap() = LATE * 2;
        let from = Instant::now();
        let mut announced = false;
        while from.elapsed() < EVERY * 12 {
            for lease in [&lease, &beside] {
                let snapshot = lease.snapshot();
                assert_eq!(snapshot.state, Phase::Live, "{what}: {snapshot:?}");
                assert_eq!(lease.shared.confirmed(), Some(LAB), "{what}");
            }
            let reads = lab.sent(RPM, from) + lab.sent(READ_PROPERTY, from) > 0;
            if matches!(back, Back::Announced) && reads && !announced {
                lab.announce(LAB);
                announced = true;
            }
            tokio::time::sleep(LATE / 2).await;
        }
        for lease in [&lease, &beside] {
            assert_eq!(lease.snapshot().source, Some(Source::Cov), "{what}");
        }
        drop((lease, beside));
        lab.stop().await;
    }
}

/// The name a start is told is the device's last answer, as one in a poll
/// is: a poll that then loses the question says nothing yet, and the next
/// one has it again.
#[tokio::test(start_paused = true)]
async fn a_name_told_to_a_start_outweighs_one_lost_answer() {
    let lab = start(polling(), REQUESTS[0]).await;
    let lease = lab.hub.watch(following(1)).unwrap();
    settle().await;
    assert_eq!(lease.shared.confirmed(), Some(LAB));
    drops_the_question(&lab, true);
    tokio::time::sleep(EVERY + LATE).await;
    drops_the_question(&lab, false);
    let from = Instant::now();
    tokio::time::sleep(EVERY * 6).await;
    let (_, polls) = lab.asked(from);
    assert!((5..=6).contains(&polls.len()), "{polls:?}");
    drop(lease);
    lab.stop().await;
}

/// The device fails a point's whole first read, as one short of resources
/// aborts it: the question goes all the same, before anything is
/// subscribed, and decides.
#[tokio::test(start_paused = true)]
async fn a_point_whose_first_read_fails_is_asked_for_all_the_same() {
    for requests in PLACED {
        for how in [Some(Failure::BUSY), Some(Failure::UNKNOWN_OBJECT), None] {
            let what = format!("{requests:?}, {how:?}");
            let lab = start_at(WatchOptions::default(), requests).await;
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
/// with no name: the point waits from there, subscribed or polled, with no
/// value of what may be another device, not even a notified one, and runs
/// again once the device names itself.
#[tokio::test(start_paused = true)]
async fn a_point_running_without_a_name_waits_once_its_device_gives_none() {
    for (subscribe, how, read) in [
        (true, Failure::BUSY, true),
        (true, Failure::BUSY, false),
        (false, Failure::UNKNOWN_OBJECT, true),
    ] {
        let what = format!("subscribed {subscribe}, {how:?}, read {read}");
        let options = WatchOptions {
            subscribe,
            ..WatchOptions::default()
        };
        let lab = start(options, REQUESTS[0]).await;
        drops_the_question(&lab, true);
        lab.quirks.fail_rpm.store(!read, Ordering::Relaxed);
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
        assert!(lease.snapshot().rows.is_empty(), "{what}");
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
    let places = [Place::Local, Place::Routed];
    let requests = places.map(|place| [((3, 0), place), ((1, 0), place)]);
    for (requests, rpm) in requests
        .concat()
        .into_iter()
        .flat_map(|r| [(r, true), (r, false)])
    {
        let what = format!("{requests:?}, rpm {rpm}");
        let lab = start_at(polling(), requests).await;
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
    let lab = start(options, REQUESTS[0]).await;
    let rpm = !n.is_multiple_of(3);
    lab.quirks.refuse_rpm.store(!rpm, Ordering::Relaxed);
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
    assert!(waits_for_its_name(&lease), "{:?}", lease.snapshot());
    drop(lease);
    lab.stop().await;
}
