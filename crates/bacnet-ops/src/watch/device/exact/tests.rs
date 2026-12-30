//! The turns of the probes of several silent instances at one address, on
//! schedulers built bare (#3234).

use std::sync::Arc;
use std::time::Duration;

use bacnet_transport::test_transport::TestTransport;
use tokio::time::Instant;

use super::super::bare::{add, bare, lab, subscribed};
use super::super::{Device, Done, Holder, Job, Mode, Op};
use super::{Exact, Renewal, Renewals};
use crate::client::contact::Contact;
use crate::watch::hub::WatchOptions;
use crate::watch::jobs::CancelEnd;
use crate::watch::shared::{DeviceSlot, Running};
use crate::watch::slot::Notes;
use crate::watch::test_lab::{Lab, lab_at};

/// The first wait after a silent device's last probe.
const WAIT: Duration = Duration::from_secs(10);

/// The scheduler of `instance` at the lab device's address, in the hub's
/// table, silent from now on with one point polled.
fn silent(lab: &Lab, instance: u32) -> Device<TestTransport> {
    let mut device = bare(lab);
    let contact = Contact::of(lab.client.low_level(), lab_at());
    device.slot = Arc::new(DeviceSlot::new(contact, Some(instance)));
    device.exact = Exact::of(instance);
    add(&mut device, instance, 1, Mode::Polled);
    let mut table = lab.hub.inner.registry.table();
    let slot = Arc::clone(&device.slot);
    table.exact.insert((lab_at(), instance), slot);
    drop(table);
    device.went_silent("no answer");
    device
}

/// What the scheduler does once it has no job.
fn next(device: &mut Device<TestTransport>) -> Option<Job> {
    let job = device.launch();
    if job.is_some() {
        device.exact.as_mut().unwrap().job_goes();
    }
    job
}

/// Its probe is over, and wasn't answered.
fn unanswered(device: &mut Device<TestTransport>, probe: Job) {
    drop(probe);
    device.went_silent("no answer");
}

/// The proof that is left to a poll is owed until one held or a notification
/// named the instance, and waits for one request's time at the most, counted
/// anew for each. It leaves the time to the next one alone as it was.
#[tokio::test(start_paused = true)]
async fn a_proof_left_to_a_poll_is_owed() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let (request, apart) = (Duration::from_secs(24), Duration::from_secs(240));
    let accepted = |renewals: &mut Renewals, job, since| {
        let late = since;
        renewals.look(Some(Renewal { since, job, late }), late);
    };
    let mut renewals = Renewals::default();
    accepted(&mut renewals, 1, start);
    assert!(renewals.proof_due((None, 1), start));
    assert!(renewals.left_to(at(24), start, request));
    assert!(renewals.proof_due((None, 1), at(20)));
    assert!(renewals.left_to(at(24), at(20), request));
    assert!(!renewals.left_to(at(25), at(20), request));
    // A notification does for it.
    assert!(!renewals.proof_due((Some(at(20)), 1), at(20)));
    accepted(&mut renewals, 1, at(60));
    assert!(renewals.proof_due((Some(at(20)), 1), at(60)));
    assert!(renewals.left_to(at(84), at(60), request));
    // The poll is job 2, and another is accepted while that is out. Its proof
    // does for the one before.
    accepted(&mut renewals, 2, at(75));
    renewals.held(at(80), apart);
    assert!(renewals.proof_due((None, 2), at(80)));
    assert!(renewals.left_to(at(104), at(80), request));
    renewals.held(at(90), apart);
    assert!(!renewals.proof_due((None, 3), at(90)));
    // The first that goes alone.
    accepted(&mut renewals, 3, at(100));
    assert!(renewals.proof_due((None, 3), at(100)));
    assert!(!renewals.left_to(at(125), at(100), request));
    renewals.proof_goes(at(100), apart);
    assert!(!renewals.proof_due((None, 3), at(100)));
    accepted(&mut renewals, 3, at(110));
    assert!(!renewals.proof_due((None, 3), at(339)));
    assert!(renewals.proof_due((None, 3), at(340)));
    assert!(renewals.left_to(at(364), at(340), request));
}

/// The next poll a proof may be left to is one that reads any point: one that
/// is polled with the others, or was cut off as the device turned silent.
#[tokio::test(start_paused = true)]
async fn the_next_poll_is_one_that_reads() {
    let lab = lab(None).await;
    let mut device = bare(&lab);
    let now = Instant::now();
    assert_eq!(device.next_poll(now), None);
    subscribed(&lab, &mut device, 1).await;
    assert_eq!(device.next_poll(now), None, "no check read goes");
    // Asked alone, it is in no poll.
    add(&mut device, 2, 2, Mode::Polled).alone.unproven();
    assert_eq!(device.next_poll(now), None);
    device.rows.get_mut(&2).unwrap().alone.proven();
    assert_eq!(device.next_poll(now), Some(now));
    device.rows.remove(&2);
    device.went_silent("no answer");
    assert_eq!(device.next_poll(now), Some(now), "cut off");
    drop(device);
    lab.stop().await;
}

/// A check read that was due before the next poll goes with that poll and no
/// sooner, so a proof is left to the poll's instant and not to one gone by.
#[tokio::test(start_paused = true)]
async fn a_check_that_is_overdue_counts_from_the_next_poll() {
    let minute = Duration::from_secs(60);
    let lab = Lab::start(WatchOptions {
        check_every: Some(minute),
        ..WatchOptions::default()
    })
    .await;
    let mut device = bare(&lab);
    subscribed(&lab, &mut device, 1).await;
    let start = Instant::now();
    device.rows.get_mut(&1).unwrap().checked = Some(start);
    device.schedule.started(start, false);
    device.schedule.ended(start, minute / 2);
    assert_eq!(device.next_poll(start), Some(start + minute), "the check");
    // The polls are further apart than the checks.
    device.schedule.ended(start + minute / 2, minute);
    assert_eq!(device.next_poll(start), Some(start + minute * 3 / 2));
    drop(device);
    lab.stop().await;
}

/// The proof that a refused renewal wants goes at once, also while the one for
/// an accepted renewal is left to a poll.
#[tokio::test(start_paused = true)]
async fn a_refusal_has_its_proof_while_another_is_left_to_a_poll() {
    let lab = lab(None).await;
    let mut device = bare(&lab);
    device.exact = Exact::of(1);
    add(&mut device, 1, 1, Mode::Polled);
    let now = Instant::now();
    let (since, late) = (now, now);
    let accepted = Renewal {
        since,
        job: 0,
        late,
    };
    let exact = device.exact.as_mut().unwrap();
    exact.renewals.look(Some(accepted), now);
    assert!(!device.proof_due(now), "left to the poll that is due");
    assert!(!device.exact.as_mut().unwrap().refusal_counts(2));
    assert!(device.proof_due(now), "the refusal's goes alone");
    drop(device);
    lab.stop().await;
}

/// The answer to a cancel ends the doubt that holds the renewals up, but not
/// while the instance is silent. Something is there then, and the probe that
/// goes for it at once says what.
#[tokio::test(start_paused = true)]
async fn a_cancel_answered_in_silence_ends_no_doubt() {
    let lab = lab(None).await;
    let mut device = silent(&lab, 1);
    let cancelled = |device: &mut Device<TestTransport>| {
        let holder = Holder::Alone(Running::new(&device.inner.registry));
        device.heard_from(&Done::Cancelled(1, holder, CancelEnd::Answered));
        device.line.renewal_doubt.is_on()
    };
    assert!(next(&mut device).is_none(), "its wait is on");
    assert!(cancelled(&mut device));
    assert!(next(&mut device).is_some());
    device.answered();
    assert!(!device.line.renewal_doubt.is_on());
    device.line.renewal_doubt.begins();
    assert!(!cancelled(&mut device));
    drop(device);
    lab.stop().await;
}

/// The probes go one at a time, that of the one that waits longest first and
/// of the lesser instance if two wait as long, whichever scheduler looks
/// first.
#[tokio::test(start_paused = true)]
async fn the_probe_that_waits_longest_goes_first() {
    let lab = lab(None).await;
    let (mut one, mut other) = (silent(&lab, 2), silent(&lab, 3));
    tokio::time::sleep(WAIT / 2).await;
    let mut late = silent(&lab, 1);
    assert!(next(&mut other).is_none(), "its wait is on");
    tokio::time::sleep(WAIT).await;
    let first = next(&mut late).expect("no other waited as it looked");
    for _ in 0..2 {
        assert!(next(&mut other).is_none() && next(&mut one).is_none());
    }
    unanswered(&mut late, first);
    assert!(next(&mut late).is_none() && next(&mut other).is_none());
    let second = next(&mut one).expect("the lesser of two");
    assert!(next(&mut other).is_none(), "one is out");
    unanswered(&mut one, second);
    let third = next(&mut other).expect("it waited longest");
    // All wait for as long from here.
    tokio::time::sleep(2 * WAIT).await;
    assert!(next(&mut one).is_none() && next(&mut late).is_none());
    unanswered(&mut other, third);
    assert!(next(&mut other).is_none() && next(&mut one).is_none());
    assert!(next(&mut late).is_some());
    drop((late, one, other));
    lab.stop().await;
}

/// A probe that waits has a place only while it is what its scheduler sends
/// next: not while that sends something else, nor once the device answers,
/// none of its points is watched or the scheduler is gone.
#[tokio::test(start_paused = true)]
async fn one_that_would_not_go_now_holds_up_nobody() {
    let lab = lab(None).await;
    for case in ["sends", "answers", "unwatched", "gone"] {
        let (mut one, mut other) = (silent(&lab, 1), silent(&lab, 2));
        let mut third = silent(&lab, 3);
        tokio::time::sleep(WAIT).await;
        let out = next(&mut third).unwrap();
        assert!(next(&mut one).is_none() && next(&mut other).is_none());
        unanswered(&mut third, out);
        assert!(next(&mut other).is_none(), "{case}: the first is before it");
        let mut sent = None;
        match case {
            "sends" => {
                one.ops.push_back(Op::Other);
                sent = next(&mut one);
                assert!(sent.is_some());
            }
            "answers" => {
                one.answered();
                one.rows.clear();
                assert!(next(&mut one).is_none());
            }
            "unwatched" => {
                one.rows.clear();
                assert!(next(&mut one).is_none());
            }
            _ => drop(one),
        }
        assert!(next(&mut other).is_some(), "{case}");
        drop((sent, other, third));
        lab.hub.inner.registry.table().exact.clear();
    }
    lab.stop().await;
}

/// A probe brought forward waits since it first was, and not since its wait
/// would have been over.
#[tokio::test(start_paused = true)]
async fn one_brought_forward_waits_since_then() {
    let lab = lab(None).await;
    let mut third = silent(&lab, 3);
    tokio::time::sleep(WAIT).await;
    let mut one = silent(&lab, 1);
    let out = next(&mut third).unwrap();
    tokio::time::sleep(WAIT / 5).await;
    let mut other = silent(&lab, 2);
    // Each a second later: the wait of the first ends before the other's.
    for again in [false, true] {
        for device in [&mut other, &mut one] {
            tokio::time::sleep(WAIT / 10).await;
            device.line.probe_now();
            assert!(next(device).is_none(), "{again}");
        }
    }
    // The first of the two was brought forward again last.
    other.line.probe_now();
    unanswered(&mut third, out);
    assert!(next(&mut one).is_none());
    assert!(next(&mut other).is_some());
    drop((one, other, third));
    lab.stop().await;
}

/// One whose device said that it is back goes first, but for those that wait
/// for ten minutes longer.
#[tokio::test(start_paused = true)]
async fn one_that_is_back_goes_first_for_ten_minutes() {
    let lab = lab(None).await;
    for (later, first) in [(599, true), (601, false)] {
        let (mut one, mut third) = (silent(&lab, 1), silent(&lab, 3));
        tokio::time::sleep(Duration::from_secs(later)).await;
        let mut back = silent(&lab, 2);
        tokio::time::sleep(WAIT).await;
        back.exact.as_mut().unwrap().back = true;
        let out = next(&mut third).unwrap();
        assert!(next(&mut one).is_none() && next(&mut back).is_none());
        unanswered(&mut third, out);
        let jobs = (next(&mut one), next(&mut back));
        let went = (jobs.0.is_some(), jobs.1.is_some());
        assert_eq!(went, (!first, first), "{later}");
        if let (_, Some(probe)) = jobs {
            // It has to say so again for the next.
            unanswered(&mut back, probe);
            back.line.probe_now();
            assert!(next(&mut back).is_none() && next(&mut one).is_some());
        }
        drop((one, back, third));
        lab.hub.inner.registry.table().exact.clear();
    }
    lab.stop().await;
}

/// A silent instance is back by its own word only: a new I-Am, the notice of a
/// restart or a notification that names it, each for one probe. Once it answers
/// that is over.
#[tokio::test(start_paused = true)]
async fn only_its_own_word_says_that_a_device_is_back() {
    let lab = lab(None).await;
    let mut device = silent(&lab, 1);
    let is_back = |device: &mut Device<TestTransport>| {
        device.exact_due(Instant::now(), false);
        std::mem::take(&mut device.exact.as_mut().unwrap().back)
    };
    for (announced, restart, back) in [
        (vec![(2, true)], None, false),
        // The client learned the network of a row it had.
        (vec![(1, false)], None, false),
        (vec![], Some(2), false),
        (vec![(1, true), (2, true)], None, true),
        (vec![], Some(1), true),
    ] {
        tokio::time::sleep(WAIT).await;
        let what = format!("{announced:?} {restart:?}");
        device.heard_exact(Notes {
            announced,
            restart,
            ..Notes::default()
        });
        assert_eq!(is_back(&mut device), back, "{what}");
    }
    device.slot.named();
    tokio::time::sleep(WAIT).await;
    assert!(is_back(&mut device));
    tokio::time::sleep(WAIT).await;
    assert!(!is_back(&mut device), "that was before its last probe");
    device.exact.as_mut().unwrap().back = true;
    device.answered();
    assert!(!is_back(&mut device));
    drop(device);
    lab.stop().await;
}
