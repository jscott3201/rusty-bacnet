//! What the client's renewals get of the limits (#3241): a turn with its
//! device and its place, that goes again behind a router, and that leaves
//! nothing behind wherever it is dropped. The clock is paused, so every
//! instant is exact.

use std::num::NonZeroU8;

use bacnet_client::client::{DueRenewal, RenewalTurn, RenewalWait};
use bacnet_types::enums::AbortReason;
use bacnet_types::error::{Error, RemoteError};

use super::renewal_tests::nothing_left;
use super::tests::at;
use super::unit_tests::{Log, SECOND, ms, poll};
use super::*;
use crate::client::tries::Tries;

/// One that is due now, a minute before its subscription ends, and may be sent
/// `attempts` times.
pub(super) fn due_now(attempts: u8) -> DueRenewal {
    let mut due = DueRenewal::new(Instant::now(), 60 * SECOND);
    due.attempts = NonZeroU8::new(attempts).unwrap();
    due
}

/// One that is due now with a margin of a minute, though its subscription ends
/// in `seconds`.
pub(super) fn ends_in(seconds: u32) -> DueRenewal {
    let mut due = due_now(1);
    due.ends = due.due + seconds * SECOND;
    due
}

/// As a request ends that no answer came to.
pub(super) fn unanswered() -> Error {
    Error::Timeout(3 * SECOND)
}

fn attempts(turn: &dyn RenewalTurn) -> Option<u8> {
    turn.attempts().map(NonZeroU8::get)
}

/// A renewal has its device until it has ended: nobody else goes there, and
/// others elsewhere do. Then the next one at the device goes at once.
#[tokio::test(start_paused = true)]
async fn a_renewal_has_its_device_until_it_ends() {
    for network in [0, 5] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let device = at(network, 1);
        let turn = limits.renewals(&device).turn(due_now(1)).await;
        assert!(!limits.is_free(&device));
        poll(&limits, &log, device.clone(), "there".into()).await;
        poll(&limits, &log, at(7, 1), "elsewhere".into()).await;
        tokio::time::sleep(SECOND).await;
        assert_eq!(log.names(), ["elsewhere"]);
        assert!(turn.ended(Ok(())).is_none());
        tokio::time::sleep(SECOND).await;
        assert_eq!(log.when("there"), [1_000]);
        nothing_left(&limits);
    }
}

/// Behind a router a renewal is sent once a turn, and goes again in another,
/// as often in all as the client's settings let it. The path is free for
/// another between. The hub's to a device that needs two attempts has both
/// in a turn. A local one has all of them in its only turn.
#[tokio::test(start_paused = true)]
async fn an_unanswered_one_goes_again_behind_a_router() {
    let slow = Tries::needing(2);
    // How often it is sent in each turn, of three times in all.
    let cases = [
        (5, None, vec![Some(1), Some(1), Some(1)]),
        (5, Some(Tries::default()), vec![Some(1), Some(1), Some(1)]),
        (5, Some(slow.clone()), vec![Some(2), Some(1)]),
        (0, None, vec![None]),
        (0, Some(slow), vec![None]),
    ];
    for (network, hub, expected) in cases {
        let what = format!("{network} {hub:?}");
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let device = at(network, 1);
        let turns = match &hub {
            Some(tries) => limits.hub_renewals(&device, tries, &Doubt::default()),
            None => limits.renewals(&device),
        };
        let mut wait = Some(turns.turn(due_now(3)));
        let mut sent = Vec::new();
        while let Some(turn) = wait.take() {
            let turn = turn.await;
            sent.push(attempts(&*turn));
            poll(&limits, &log, at(network, 2), "other".into()).await;
            tokio::time::sleep(3 * SECOND).await;
            if network != 0 {
                assert_eq!(log.names().len(), sent.len() - 1, "{what}");
            }
            wait = turn.ended(Err(&unanswered()));
        }
        assert_eq!(sent, expected, "{what}");
        tokio::time::sleep(SECOND).await;
        assert_eq!(log.names().len(), sent.len(), "{what}");
        nothing_left(&limits);
    }
}

/// Only one that timed out goes again: a refusal is an answer, and what the
/// client or the link refuses it would refuse again.
#[tokio::test(start_paused = true)]
async fn only_a_timeout_is_worth_another_turn() {
    let abort = |reason| Error::Remote(RemoteError::Abort { reason });
    let cases = [
        (Ok(()), false),
        (Err(unanswered()), true),
        (Err(abort(AbortReason::TSM_TIMEOUT)), true),
        (Err(abort(AbortReason::OUT_OF_RESOURCES)), false),
        (Err(Error::limit_reached("no invoke ID")), false),
        (Err(Error::Transport(std::io::Error::other("down"))), false),
    ];
    for (result, again) in cases {
        let limits = Arc::new(RequestLimits::new(0));
        let turn = limits.renewals(&at(5, 1)).turn(due_now(3)).await;
        let wait = turn.ended(result.as_ref().copied());
        assert_eq!(wait.is_some(), again, "{result:?}");
        drop(wait);
        nothing_left(&limits);
    }
}

/// Its place in line is from when it was due: it goes before one that was due
/// later and polled sooner, and before that in its second turn too.
#[tokio::test(start_paused = true)]
async fn it_keeps_its_place_in_line() {
    let limits = Arc::new(RequestLimits::new(1));
    drop(limits.turn(&at(0, 9)).await.unwrap());
    let first = limits.renewals(&at(5, 1)).turn(due_now(2));
    let second = limits.renewals(&at(5, 2)).turn(due_now(1));
    let log = Log::new();
    let later = async {
        let turn = second.await;
        log.put("second");
        assert!(turn.ended(Ok(())).is_none());
    };
    let sooner = async {
        tokio::task::yield_now().await;
        let turn = first.await;
        log.put("first");
        let again = turn.ended(Err(&unanswered())).expect("one more turn");
        let turn = again.await;
        log.put("again");
        assert!(turn.ended(Ok(())).is_none());
    };
    tokio::join!(later, sooner);
    assert_eq!(log.names(), ["first", "again", "second"]);
    nothing_left(&limits);
}

/// One whose subscription ends before its margin is over is urgent once half
/// of what there is has passed, here after 15 s: then it goes ahead of the
/// renewals that were due before it, which would take until second 27.
#[tokio::test(start_paused = true)]
async fn one_that_ends_sooner_than_its_margin_is_urgent_sooner() {
    let limits = Arc::new(RequestLimits::new(1));
    let log = Log::new();
    let renewal = async |mac: u32, what: &'static str, due: DueRenewal| {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        tokio::spawn(async move {
            let turn = limits.renewals(&at(0, mac)).turn(due).await;
            log.put(what);
            assert!(turn.ended(Ok(())).is_none());
        });
        tokio::task::yield_now().await;
    };
    for mac in 1..=20 {
        renewal(mac, "before", due_now(1)).await;
    }
    renewal(21, "short", ends_in(30)).await;
    for mac in 31..=40 {
        poll(&limits, &log, at(0, mac), "poll".into()).await;
    }
    tokio::time::sleep(40 * SECOND).await;
    let short = log.when("short");
    assert!((15_000..=16_000).contains(&short[0]), "{short:?}");
    assert_eq!(log.names().len(), 31);
    nothing_left(&limits);
}

/// Dropped or left unpolled at any point a renewal holds up nobody: before it
/// is polled, while it waits for its device or its place, with its turn, and
/// before its second one.
#[tokio::test(start_paused = true)]
async fn one_that_is_dropped_leaves_nothing() {
    let polled = async |wait: &mut RenewalWait| {
        assert!(tokio::time::timeout(ms(10), wait).await.is_err());
    };
    for rate in [0, 1] {
        let limits = Arc::new(RequestLimits::new(rate));
        let device = at(5, 1);
        let turns = limits.renewals(&device);
        drop(turns.turn(due_now(2)));
        nothing_left(&limits);

        let out = limits.turn(&device).await.unwrap();
        let mut waits = turns.turn(due_now(2));
        polled(&mut waits).await;
        drop(waits);
        // This one stays, and is polled no more as its device is free.
        let mut unpolled = turns.turn(due_now(2));
        polled(&mut unpolled).await;
        drop(out);
        let next = tokio::time::timeout(3 * SECOND, limits.turn(&device)).await;
        drop(next.expect("nobody waits for it").unwrap());
        drop(unpolled);
        nothing_left(&limits);

        drop(turns.turn(due_now(2)).await);
        nothing_left(&limits);
        let turn = turns.turn(due_now(2)).await;
        drop(turn.ended(Err(&unanswered())).expect("one more turn"));
        nothing_left(&limits);
    }
}

/// None comes at the end of its subscription or after, whatever it waits for,
/// and it takes no place then.
#[tokio::test(start_paused = true)]
async fn none_comes_after_the_end() {
    let limits = Arc::new(RequestLimits::new(0));
    let device = at(0, 1);
    let out = limits.turn(&device).await.unwrap();
    let mut late = limits.renewals(&device).turn(due_now(1));
    let ends = tokio::time::timeout(60 * SECOND, &mut late).await;
    assert!(ends.is_err(), "its device is busy");
    drop(out);
    let after = tokio::time::timeout(60 * SECOND, &mut late).await;
    assert!(after.is_err(), "its subscription is over");
    nothing_left(&limits);
}
