//! A following point that waits for its device's name, as it stands beside
//! the others (#2833): it says nothing of whether the address answers, its
//! note goes by the device's last answer, it keeps no value that may be
//! another device's, and it takes a name the client learnt another way. On
//! paused time.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bacnet_types::enums::{ConfirmedServiceChoice, PropertyIdentifier};
use tokio::time::Instant;

use super::hub::*;
use super::name_refusal_tests::{
    EVERY, HOUR, LATE, REQUESTS, asked, fails, following, polling, start, waits_for_its_name,
    within,
};
use super::shared::Shared;
use super::stream_tests::{latest, until};
use super::takeover_tests::present;
use super::test_lab::{ELSEWHERE, LAB, ai, lab_at, object, routed_at, settle};
use super::*;
use crate::client::batch::when;
use crate::device::test_bus::failure::Failure;
use crate::device::test_bus::{self as bus, Bus, N, at, past_provisional, requests, server, stop};
use crate::device::{ClientEvent, DeviceAddress, QUIET};

/// What a waiting point's note says once the lab device answered the
/// question `how`.
fn note(how: Failure) -> Option<String> {
    let at = lab_at();
    Some(match how {
        Failure::BUSY => format!(
            "the device at {at} couldn't say which it is just now, so device {LAB} isn't \
             confirmed there yet; it is asked again later, or watch it by its address"
        ),
        _ => format!(
            "the device at {at} refuses the read that names it, so device {LAB} can't be \
             confirmed there; it is asked again after an hour, or watch it by its address"
        ),
    })
}

fn is_live(lease: &Lease) -> bool {
    lease.snapshot().state == Phase::Live
}

/// The point watched beside the one that waits: by the address, or by the
/// instance, confirmed before the device stopped saying its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Beside {
    Pinned,
    Confirmed,
}

/// Another device at the address is announced, and the points' own at
/// another one, while one point waits for the device's name. The hub's look
/// finds the instance there. A healthy point at the address is given up, or
/// goes there, only if its device, asked too, doesn't answer any more.
#[tokio::test(start_paused = true)]
async fn a_waiting_point_doesnt_make_its_address_a_failing_one() {
    let read = ConfirmedServiceChoice::READ_PROPERTY;
    for (beside, answers) in [Beside::Pinned, Beside::Confirmed]
        .into_iter()
        .flat_map(|beside| [(beside, true), (beside, false)])
    {
        let what = format!("{beside:?}, answers {answers}");
        let b = Bus::new();
        let (client, log) = bus::client(&b).await;
        let mut servers = vec![server(b.port(2), N, "watched").await];
        b.i_am(2, N);
        bus::settle().await;
        if beside == Beside::Pinned {
            b.unnamed(2, Some(Failure::UNKNOWN_OBJECT));
        }
        let follows = client.device(N).await.unwrap();
        past_provisional().await;
        tokio::time::sleep(QUIET).await;
        // The confirmed one's polls ask the device, so that it gives no name
        // before the other point starts.
        let subscribe = beside == Beside::Pinned;
        let settings = WatchSettings {
            subscribe,
            ..WatchSettings::default()
        };
        let runs = match subscribe {
            true => State::Subscribed,
            false => State::Polled { why: Why::PollOnly },
        };
        let device = match beside {
            Beside::Pinned => client.device(at(2)).await.unwrap(),
            Beside::Confirmed => follows.clone(),
        };
        let point = device.point("ai:1").unwrap();
        let mut healthy = client.watch_with([point], &settings).unwrap();
        until(&mut healthy, |u| u.state == runs).await;
        b.unnamed(2, Some(Failure::UNKNOWN_OBJECT));
        if beside == Beside::Confirmed {
            tokio::time::sleep(EVERY * 2).await;
            // The client forgets the name.
            b.i_am(2, N + 5);
            bus::settle().await;
            b.i_am(2, N);
            bus::settle().await;
            assert_eq!(client.said(&at(2)), None, "{what}");
        }
        let flags = follows.point("ai:1 status-flags").unwrap();
        let mut waiting = client.watch_with([flags], &settings).unwrap();
        let unconfirmed = State::Unreachable {
            why: Why::Unconfirmed,
        };
        until(&mut waiting, |u| u.state == unconfirmed).await;
        // Past the claim's and the look's own waits.
        tokio::time::sleep(HOUR).await;
        latest(&mut healthy).await;

        servers.push(server(b.port(3), N, "elsewhere").await);
        if !answers {
            b.silence(2);
        }
        let before = requests(&log, read, 2);
        b.i_am(2, N + 5);
        bus::settle().await;
        b.i_am(3, N);
        tokio::time::sleep(HOUR / 6).await;
        assert!(requests(&log, read, 3) > 0, "{what}: looked at");
        assert!(requests(&log, read, 2) > before, "{what}: asked too");
        let last = [latest(&mut healthy).await, latest(&mut waiting).await];
        let states = last.map(|update| update.map(|update| (update.state, update.at)));
        let [healthy_at, waiting_at] = states;
        let runs = |station| Some((runs.clone(), at(station)));
        match (beside, answers) {
            // At most a note that another device was announced there.
            (_, true) => assert_eq!(healthy_at.or(runs(2)), runs(2), "{what}"),
            (Beside::Pinned, false) => {
                let why = Why::Moved { to: at(3) };
                assert_eq!(healthy_at, Some((State::Gone { why }, at(2))), "{what}");
            }
            (Beside::Confirmed, false) => assert_eq!(healthy_at, runs(3), "{what}"),
        }
        if !answers {
            assert_eq!(waiting_at, runs(3), "{what}");
        }
        drop((healthy, waiting, follows));
        bus::settle().await;
        stop(servers).await;
    }
}

/// A waiting point's note says what the device's last answer was, and so
/// when it is asked again. An answer like the last one changes nothing, and
/// another one is a change of the point's.
#[tokio::test(start_paused = true)]
async fn the_note_of_a_waiting_point_goes_by_the_last_answer() {
    let (busy, refuses) = (Failure::BUSY, Failure::UNKNOWN_OBJECT);
    for order in [[busy, refuses, busy], [refuses, busy, refuses]] {
        let lab = start(polling(), REQUESTS[0]).await;
        fails(&lab, Some(order[0]));
        let lease = lab.hub.watch(following(1)).unwrap();
        settle().await;
        let mut seq = lease.snapshot().seq;
        for (at, how) in order.into_iter().enumerate() {
            let what = format!("{order:?}, answer {at}");
            fails(&lab, Some(how));
            for _ in 0..2 {
                // The longest a question waits.
                let from = Instant::now();
                tokio::time::sleep(HOUR + EVERY * 2).await;
                assert!(!asked(&lab, from).is_empty(), "{what}");
                assert!(waits_for_its_name(&lease), "{what}");
                let snapshot = lease.snapshot();
                assert_eq!(snapshot.note, note(how), "{what}");
                // The first is the start's own.
                assert_eq!(snapshot.seq, seq + u64::from(at > 0), "{what}");
            }
            seq = lease.snapshot().seq;
        }
        drop(lease);
        lab.stop().await;
    }
}

/// The device refused the question, and its announcement ended the client's
/// mark for that, so that the next start asks again. That answer lost, the
/// refusal stands, and the hub keeps to its hour: the later point's note
/// says so too. Answered with an error that may pass, both say that.
#[tokio::test(start_paused = true)]
async fn a_note_goes_by_the_last_answer_though_the_mark_is_gone() {
    for busy in [false, true] {
        let lab = start(WatchOptions::default(), REQUESTS[0]).await;
        fails(&lab, Some(Failure::UNKNOWN_OBJECT));
        let first = lab.hub.watch(following(1)).unwrap();
        settle().await;
        assert_eq!(first.snapshot().note, note(Failure::UNKNOWN_OBJECT));
        lab.silent(|silent| silent.wildcard = !busy);
        fails(&lab, Some(Failure::BUSY));
        lab.announce(LAB);
        settle().await;
        assert!(!lab.client.wildcard_refused(&lab_at()));
        let from = Instant::now();
        let second = lab.hub.watch(following(2)).unwrap();
        tokio::time::sleep(EVERY * 24).await;
        assert_eq!(asked(&lab, from).is_empty(), !busy);
        let last = match busy {
            true => Failure::BUSY,
            false => Failure::UNKNOWN_OBJECT,
        };
        for lease in [&first, &second] {
            assert!(waits_for_its_name(lease), "{:?}", lease.snapshot());
            assert_eq!(lease.snapshot().note, note(last), "busy {busy}");
        }
        drop((first, second));
        lab.stop().await;
    }
}

/// A device that never says its name: every following point there waits for
/// as long as it is watched, one watched hours later too, with the same
/// state and the same note throughout. The address isn't marked, the
/// question goes no more often than its wait allows, and a point at the
/// address goes on. Once the device says it, all start.
#[tokio::test(start_paused = true)]
async fn a_device_that_never_says_its_name_keeps_every_point_waiting() {
    for (rpm, pinned, hours) in [(true, false, 5), (true, true, 2), (false, true, 2)] {
        let what = format!("rpm {rpm}, pinned {pinned}");
        let lab = start(polling(), REQUESTS[0]).await;
        lab.quirks.refuse_rpm.store(!rpm, Ordering::Relaxed);
        fails(&lab, Some(Failure::BUSY));
        let beside = pinned.then(|| lab.hub.watch(object(ai(3))).unwrap());
        let from = Instant::now();
        let mut leases = vec![lab.hub.watch(following(1)).unwrap()];
        settle().await;
        let mut since = vec![leases[0].snapshot().seq];
        while from.elapsed() < HOUR * hours {
            if leases.len() == 1 && from.elapsed() > HOUR * hours / 2 {
                leases.push(lab.hub.watch(following(2)).unwrap());
                settle().await;
                since.push(leases[1].snapshot().seq);
            }
            tokio::time::sleep(EVERY).await;
            for (lease, since) in leases.iter().zip(&since) {
                assert!(waits_for_its_name(lease), "{what}: {:?}", lease.snapshot());
                assert_eq!(lease.snapshot().note, note(Failure::BUSY), "{what}");
                assert_eq!(lease.snapshot().seq, *since, "{what}: not one update");
            }
            assert!(!lab.client.wildcard_refused(&lab_at()), "{what}");
            assert!(beside.as_ref().is_none_or(is_live), "{what}");
        }
        // Each wait twice as long as the last, up to an hour: the tenth
        // question goes 5,110 s after the first.
        let asked = asked(&lab, from).len();
        let most = 10 + usize::try_from(hours).unwrap() - 1;
        assert!((most - 1..=most).contains(&asked), "{what}: {asked}");
        fails(&lab, None);
        tokio::time::sleep(HOUR + EVERY).await;
        assert!(leases.iter().all(is_live), "{what}");
        drop((leases, beside));
        lab.stop().await;
    }
}

/// How the client comes to forget which device is at the address.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Forgets {
    /// It doesn't.
    No,
    /// Another device is announced there.
    Announced,
    /// The device is away for so long that the discovery table loses its row.
    Away,
}

/// A point its device confirmed runs on through answers without a name. One
/// that has to start again, its subscription not taken, does so as long as
/// the client knows the name. Once that is forgotten, it waits for the name,
/// with the value of its own device. One that is only polled runs on then
/// too, as it doesn't start again.
#[tokio::test(start_paused = true)]
async fn a_confirmed_point_that_starts_again_needs_the_name_the_client_lost() {
    let ways = [Forgets::No, Forgets::Announced, Forgets::Away];
    for (forgets, subscribe) in ways.into_iter().flat_map(|w| [(w, true), (w, false)]) {
        let what = format!("{forgets:?}, subscribe {subscribe}");
        let loses = forgets != Forgets::No && subscribe;
        let options = WatchOptions {
            subscribe,
            ..WatchOptions::default()
        };
        let lab = start(options, REQUESTS[0]).await;
        lab.quirks.full_cov.store(2, Ordering::Relaxed);
        let lease = lab.hub.watch(following(1)).unwrap();
        settle().await;
        assert!(is_live(&lease));
        assert_eq!(lease.snapshot().source, Some(Source::Poll));
        assert_eq!(lease.shared.confirmed(), Some(LAB));
        fails(&lab, Some(Failure::BUSY));
        tokio::time::sleep(EVERY + LATE).await;
        match forgets {
            Forgets::No => {}
            Forgets::Announced => {
                for named in [LAB + 1, LAB] {
                    lab.announce(named);
                    settle().await;
                }
            }
            Forgets::Away => {
                lab.off_the_link(true);
                tokio::time::sleep(HOUR / 3).await;
                assert_eq!(lease.snapshot().state, Phase::Unreachable, "{what}");
                lab.off_the_link(false);
            }
        }
        let said = lab.client.said(&lab_at());
        assert_eq!(said.is_none(), forgets != Forgets::No, "{what}");
        tokio::time::sleep(HOUR / 6).await;
        let snapshot = lease.snapshot();
        assert_eq!(waits_for_its_name(&lease), loses, "{what}: {snapshot:?}");
        assert_eq!(is_live(&lease), !loses, "{what}: {snapshot:?}");
        assert!(present(&lease).is_some(), "{what}: {snapshot:?}");
        fails(&lab, None);
        tokio::time::sleep(HOUR / 3).await;
        assert!(is_live(&lease), "{:?}", lease.snapshot());
        drop(lease);
        lab.stop().await;
    }
}

/// The device names itself to the client in a question that isn't the
/// hub's, a handle's say: a point that waits, or runs, without that name
/// takes it at once, and the hub's own question doesn't go. Named as another
/// device, the point is given up for that one.
#[tokio::test(start_paused = true)]
async fn a_point_without_a_name_takes_the_one_the_client_learns() {
    let ways = [Some(Failure::BUSY), Some(Failure::UNKNOWN_OBJECT), None];
    for (how, found) in ways.into_iter().flat_map(|w| [(w, LAB), (w, LAB + 1)]) {
        let what = format!("{how:?}, named {found}");
        let lab = start(polling(), REQUESTS[0]).await;
        lab.quirks.refuse_rpm.store(true, Ordering::Relaxed);
        fails(&lab, how);
        lab.silent(|silent| silent.wildcard = how.is_none());
        let lease = lab.hub.watch(following(1)).unwrap();
        // The next question is far off.
        tokio::time::sleep(HOUR / 3).await;
        assert_eq!(waits_for_its_name(&lease), how.is_some(), "{what}");
        assert_eq!(lease.shared.confirmed(), None, "{what}");
        fails(&lab, None);
        lab.silent(|silent| silent.wildcard = false);
        *lab.quirks.named.lock().unwrap() = Some(found);
        let from = Instant::now();
        assert_eq!(lab.client.ask_instance(&lab_at()).await.unwrap(), found);
        tokio::time::sleep(EVERY + LATE).await;
        if found == LAB {
            assert!(is_live(&lease), "{what}: {:?}", lease.snapshot());
            assert_eq!(lease.shared.confirmed(), Some(LAB), "{what}");
            assert_eq!(asked(&lab, from).len(), 1, "{what}: the client's own");
        } else {
            let watched = LAB;
            let why = lease.snapshot().why;
            assert_eq!(
                why,
                Some(Why::Replaced {
                    watched,
                    found: Some(found)
                }),
                "{what}"
            );
        }
        drop(lease);
        lab.stop().await;
    }
}

/// Where no poll asks which device it is, a hub that only subscribes or a
/// device without ReadPropertyMultiple, a name given alone ends the waits
/// that grew: the next error that may pass is followed by the first again.
#[tokio::test(start_paused = true)]
async fn a_name_given_alone_brings_the_first_wait_back_where_no_poll_asks() {
    for options in [WatchOptions::default(), polling()] {
        let subscribe = options.subscribe;
        let what = format!("subscribe {subscribe}");
        let lab = start(options, REQUESTS[0]).await;
        lab.quirks.refuse_rpm.store(!subscribe, Ordering::Relaxed);
        fails(&lab, Some(Failure::BUSY));
        let polled = (!subscribe).then(|| lab.hub.watch(object(ai(3))).unwrap());
        settle().await;
        let lease = lab.hub.watch(following(1)).unwrap();
        // Asked after 10, 30, 70 and 150 s, and next after 310: it is
        // another device by then.
        tokio::time::sleep(EVERY * 16).await;
        fails(&lab, None);
        *lab.quirks.named.lock().unwrap() = Some(LAB + 1);
        tokio::time::sleep(EVERY * 17).await;
        let (watched, found) = (LAB, LAB + 1);
        let replaced = Some(Why::Replaced {
            watched,
            found: Some(found),
        });
        assert_eq!(lease.snapshot().why, replaced, "{what}");
        // The point's own comes back, as short of resources as before.
        *lab.quirks.named.lock().unwrap() = None;
        fails(&lab, Some(Failure::BUSY));
        lab.announce(LAB);
        let from = Instant::now();
        // The claim waits up to a minute for its turn.
        tokio::time::sleep(EVERY * 24).await;
        assert!(waits_for_its_name(&lease), "{what}: {:?}", lease.snapshot());
        // For the claim, for the start that follows it, and by the waits.
        let asked = asked(&lab, from);
        let since: Vec<Duration> = asked.iter().map(|at| *at - asked[0]).collect();
        let waits = [0, 0, 10, 30, 70, 150].map(Duration::from_secs);
        within(&since, &waits, LATE, &what);
        drop((lease, polled));
        lab.stop().await;
    }
}

/// A point that waits for its device's name keeps the values of the device
/// that named itself as its own, wherever it was read since, and none that a
/// device without a name gave: at the address where it waits, or at the one
/// it moved from.
#[test]
fn a_waiting_point_keeps_only_the_values_of_its_own_device() {
    type Step = fn(&Shared, &AtomicU64);
    let read: Step = |point, seq| {
        let row = (PropertyIdentifier::PRESENT_VALUE, Ok(vec![0x44].into()));
        point.read(seq, vec![row], true, None, when());
    };
    let named: Step = |point, _| assert_eq!(point.named(LAB, true), None);
    let moves: Step = |point, seq| {
        point.handed(seq, &lab_at(), &routed_at());
        assert_eq!(point.confirmed(), None);
    };
    let lost: Step = |point, seq| {
        let (source, note) = (Some(Source::Poll), Some("no answer".to_string()));
        point.set_state(seq, source, Phase::Unreachable, note);
    };
    for (what, steps, kept) in [
        ("its own, moved", &[named, read, moves][..], true),
        ("then a lost read", &[named, read, moves, lost], true),
        ("then read there", &[named, read, moves, read], false),
        ("without a name", &[read], false),
        ("without one, moved", &[read, moves], false),
        ("then a lost read", &[read, moves, lost], false),
        ("then named there", &[read, moves, named, lost], false),
        (
            "its own, named there",
            &[named, read, moves, named, lost],
            true,
        ),
        ("named since, moved", &[read, named, moves], true),
        (
            "moved, read, named",
            &[named, read, moves, read, named],
            true,
        ),
    ] {
        let point = (following(1), PointOptions::default());
        let point = Shared::new(point, (1, 0), 4, lab_at());
        let seq = AtomicU64::new(0);
        for step in steps {
            step(&point, &seq);
        }
        for wait in 0..2 {
            point.gone(&seq, Why::Unconfirmed, format!("waits {wait}"));
            assert_eq!(!point.snapshot().rows.is_empty(), kept, "{what}, {steps:?}");
            point.revive(&seq);
        }
    }
}

/// A following point ran on values of a device that never said which it was,
/// or of one that did, as the hub hands it over to where its device names
/// itself. Every read there is lost: it shows its own device's value still,
/// and none of the one without a name.
#[tokio::test(start_paused = true)]
async fn a_point_handed_over_shows_no_value_of_a_device_without_a_name() {
    for named in [true, false] {
        let lab = start(polling(), REQUESTS[0]).await;
        lab.silent(|silent| silent.wildcard = !named);
        let lease = lab.hub.watch(following(1)).unwrap();
        tokio::time::sleep(EVERY * 3).await;
        assert!(is_live(&lease), "{:?}", lease.snapshot());
        assert!(present(&lease).is_some(), "named {named}");
        assert_eq!(lease.shared.confirmed(), named.then_some(LAB));
        let to = DeviceAddress::local(&[ELSEWHERE]).unwrap();
        *lab.quirks.elsewhere.lock().unwrap() = Some(LAB);
        lab.quirks.muted.store(true, Ordering::Relaxed);
        let moved = ClientEvent::Moved {
            instance: LAB,
            from: lab_at(),
            to: to.clone(),
        };
        lab.client.shared.events.send(moved).unwrap();
        let until = Instant::now() + EVERY * 12;
        while lease.shared.at() != to {
            assert!(Instant::now() < until, "{:?}", lease.snapshot());
            assert!(present(&lease).is_some(), "named {named}, not moved yet");
            tokio::time::sleep(LATE / 10).await;
        }
        for _ in 0..30 {
            assert_eq!(present(&lease).is_some(), named, "{:?}", lease.snapshot());
            tokio::time::sleep(EVERY / 10).await;
        }
        assert_eq!(lease.shared.confirmed(), Some(LAB), "named {named}");
        assert!(!is_live(&lease), "{:?}", lease.snapshot());
        drop(lease);
        lab.stop().await;
    }
}
