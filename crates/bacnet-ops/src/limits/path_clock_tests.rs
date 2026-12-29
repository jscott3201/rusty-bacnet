//! After an application's own request that a silent device behind a router
//! left unanswered, the next own one to such a device waits for as long as
//! that was out, while others need the path (#3270): when it does and when
//! it doesn't, and what counts as an answer. The clock is paused, so every
//! instant is exact.

use std::future::pending;

use bacnet_types::enums::RejectReason;
use bacnet_types::error::Error;

use super::super::unit_tests::{Log, SECOND, ask, ms};
use super::super::*;
use super::doubt_tests::{LIVE, SILENT};
use super::tests::{Wait, nothing_left, polled, sends, there};

/// Who else needs the path, each without a pause and for 20 ms a request.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Others {
    None,
    /// The first of a unit, one after another.
    Units,
    /// A hub's requests to a device that answers.
    Hub,
}

fn others(limits: &Arc<RequestLimits>, others: Others) {
    // Two of a kind, so that one always waits.
    for device in [50, 51] {
        let limits = Arc::clone(limits);
        tokio::spawn(async move {
            let (log, device) = (Log::new(), there(device));
            loop {
                match others {
                    Others::None => return,
                    Others::Units => {
                        let one = ask(&limits, &log, &device, "unit", ms(20));
                        limits.together(&device, 60 * SECOND, one).await.unwrap();
                    }
                    Others::Hub => {
                        let turn = limits.hub_turn(&device, LIVE).await.unwrap();
                        sends(&turn, ms(20), true).await;
                    }
                }
            }
        });
    }
}

/// An own request to `device` that is out for `time` and isn't answered.
async fn unanswered(limits: &RequestLimits, device: u32, time: Duration) {
    let turn = limits.turn(&there(device)).await.unwrap();
    sends(&turn, time, false).await;
}

/// How long an own request to `device` waits from now on. It is answered.
async fn waits(limits: &RequestLimits, device: u32) -> Duration {
    let from = Instant::now();
    let turn = limits.turn(&there(device)).await.unwrap();
    let waited = from.elapsed();
    sends(&turn, ms(0), true).await;
    waited
}

/// `waited` is one round of the others at the most.
fn in_its_turn(waited: Duration) -> bool {
    waited <= ms(60)
}

/// `waited` is `time`, and one round of the others at the most.
fn for_as_long_as(time: Duration, waited: Duration) -> bool {
    waited >= time && in_its_turn(waited - time)
}

/// The next own request to the device waits for as long as the last was out,
/// beside units and beside a hub's, however short that was. With nobody who
/// waits for the path it goes at once.
#[tokio::test(start_paused = true)]
async fn it_waits_for_as_long_as_the_last_was_out() {
    for who in [Others::Units, Others::Hub, Others::None] {
        for time in [ms(200), 2 * SECOND, 24 * SECOND] {
            let limits = Arc::new(RequestLimits::new(0));
            others(&limits, who);
            unanswered(&limits, 1, time).await;
            let waited = waits(&limits, 1).await;
            let case = format!("{who:?} {time:?}: {waited:?}");
            match who {
                Others::None => assert!(waited.is_zero(), "{case}"),
                _ => assert!(for_as_long_as(time, waited), "{case}"),
            }
        }
    }
}

/// There is one clock for the path: with two silent devices the later end
/// counts for both. A device that answers, and the first own request to one
/// that a hub knows as silent, are not held back by it.
#[tokio::test(start_paused = true)]
async fn one_clock_is_for_all_silent_devices_of_the_path() {
    let limits = Arc::new(RequestLimits::new(0));
    others(&limits, Others::Hub);
    unanswered(&limits, 2, ms(100)).await;
    unanswered(&limits, 1, 3 * SECOND).await;
    let from = Instant::now();
    let turn = limits.hub_turn(&there(3), SILENT).await.unwrap();
    sends(&turn, ms(100), false).await;
    drop(turn);
    assert!(in_its_turn(waits(&limits, 3).await), "the first to it");
    assert!(in_its_turn(waits(&limits, 4).await), "it answers");
    // The hub's own, which was out in that time, is added.
    waits(&limits, 2).await;
    let all = from.elapsed();
    assert!(for_as_long_as(3 * SECOND + ms(100), all), "{all:?}");
}

/// The time in which a hub's request to a silent device is out in that wait
/// is added to it, as the others have nothing of it.
#[tokio::test(start_paused = true)]
async fn a_hubs_ask_in_that_wait_is_added_to_it() {
    for ask in [ms(500), 6 * SECOND] {
        let limits = Arc::new(RequestLimits::new(0));
        others(&limits, Others::Hub);
        unanswered(&limits, 1, 4 * SECOND).await;
        let from = Instant::now();
        let hub = async {
            let turn = limits.hub_turn(&there(2), SILENT).await.unwrap();
            sends(&turn, ask, false).await;
        };
        let own = waits(&limits, 1);
        let (own, ()) = tokio::join!(own, hub);
        assert!(for_as_long_as(4 * SECOND + ask, own), "{ask:?}: {own:?}");
        assert!(from.elapsed() < 11 * SECOND);
    }
}

/// While it waits, its device's gate is free for others, as a renewal. The
/// others stop, and it goes at once.
#[tokio::test(start_paused = true)]
async fn its_device_is_free_meanwhile() {
    let limits = Arc::new(RequestLimits::new(0));
    let hub = {
        let limits = Arc::clone(&limits);
        tokio::spawn(async move {
            // One waits as the other is out.
            let one = async {
                loop {
                    let turn = limits.hub_turn(&there(50), LIVE).await.unwrap();
                    sends(&turn, ms(20), true).await;
                }
            };
            let other = async {
                loop {
                    let turn = limits.hub_turn(&there(51), LIVE).await.unwrap();
                    sends(&turn, ms(20), true).await;
                }
            };
            tokio::join!(one, other)
        })
    };
    unanswered(&limits, 1, 9 * SECOND).await;
    let own = tokio::spawn({
        let limits = Arc::clone(&limits);
        async move { waits(&limits, 1).await }
    });
    for _ in 0..3 {
        tokio::time::sleep(SECOND).await;
        let renewal = limits.gate(&there(1)).try_acquire_owned();
        assert!(renewal.is_ok(), "the gate is free");
        assert!(!own.is_finished());
    }
    hub.abort();
    let _ = hub.await;
    let waited = own.await.unwrap();
    assert!(for_as_long_as(3 * SECOND, waited), "{waited:?}");
    nothing_left(&limits);
}

/// One that is dropped in that wait, or not polled any more, holds up nobody:
/// the hub's go on, and one that nobody polls costs them 50 ms as its wait
/// is over.
#[tokio::test(start_paused = true)]
async fn dropped_or_unpolled_in_that_wait_it_holds_up_nobody() {
    for dropped in [true, false] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        for device in [50, 51] {
            let (limits, log) = (Arc::clone(&limits), log.clone());
            tokio::spawn(async move {
                loop {
                    let turn = limits.hub_turn(&there(device), LIVE).await.unwrap();
                    log.put("poll");
                    sends(&turn, ms(20), true).await;
                }
            });
        }
        tokio::time::sleep(ms(30)).await;
        unanswered(&limits, 1, SECOND).await;
        let device = there(1);
        let own: Wait<'_, _> = Box::pin(async { limits.turn(&device).await.map(drop) });
        let own = polled(own);
        let own = (!dropped).then_some(own);
        tokio::time::sleep(3 * SECOND).await;
        let polls = log.when("poll");
        let gaps = polls.windows(2).map(|two| two[1] - two[0]);
        let mut gaps: Vec<_> = gaps.filter(|gap| *gap > 20).collect();
        // The own request that wasn't answered.
        assert_eq!(gaps.remove(0) / 1_000, 1, "{dropped}");
        let expected = if dropped { vec![] } else { vec![70] };
        assert_eq!(gaps, expected, "{dropped}");
        drop(own);
    }
}

/// What became of the request before.
#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    Answer,
    Refusal,
    Timeout,
    Dropped,
    /// It failed here and never left.
    FailedHere,
    /// The turn was dropped with nothing sent.
    NothingSent,
    /// Sent without [`Turn::send`].
    Unsaid,
}

/// Each end, after a request that was out for as long, tells whether the
/// next own one to the device waits. An end that says nothing of the device
/// leaves it as it was, marked as silent or not.
#[tokio::test(start_paused = true)]
async fn each_end_of_a_request_counts_as_what_it_is() {
    let (short, long) = (ms(900), SECOND);
    for (end, time, marks) in [
        (End::Answer, long, Some(false)),
        (End::Refusal, long, Some(false)),
        (End::Timeout, short, Some(true)),
        (End::Timeout, long, Some(true)),
        (End::Dropped, short, Some(true)),
        (End::Dropped, long, Some(true)),
        (End::FailedHere, long, None),
        (End::NothingSent, Duration::ZERO, None),
        (End::Unsaid, short, None),
        (End::Unsaid, long, Some(true)),
    ] {
        for before in [false, true] {
            for again in [false, true] {
                let limits = Arc::new(RequestLimits::new(0));
                if before {
                    unanswered(&limits, 1, ms(500)).await;
                }
                let mut turn = limits.turn(&there(1)).await.unwrap();
                if again {
                    // A turn taken again begins anew: what came of the
                    // request before is no word on the next.
                    sends(&turn, ms(10), !before).await;
                    turn = limits.again(turn).await.unwrap();
                }
                let out = |answer: Result<(), Error>| async move {
                    tokio::time::sleep(time).await;
                    answer
                };
                let refused = Error::reject(RejectReason::OTHER);
                match end {
                    End::Answer => turn.send(out(Ok(()))).await.unwrap(),
                    End::Refusal => drop(turn.send(out(Err(refused))).await),
                    End::Timeout => sends(&turn, time, false).await,
                    End::Dropped => {
                        let never = turn.send(pending::<Result<(), Error>>());
                        assert!(tokio::time::timeout(time, never).await.is_err());
                    }
                    End::FailedHere => {
                        let failed = Err(Error::from(TogetherError::GateHeld));
                        drop(turn.send(out(failed)).await);
                    }
                    End::NothingSent => {}
                    End::Unsaid => tokio::time::sleep(time).await,
                }
                drop(turn);
                let ended = Instant::now();
                others(&limits, Others::Hub);
                tokio::task::yield_now().await;
                let _ = waits(&limits, 1).await;
                let waited = ended.elapsed();
                let case = format!("{end:?} after {time:?}, {before} {again}: {waited:?}");
                match marks {
                    Some(true) => assert!(for_as_long_as(time, waited), "{case}"),
                    Some(false) => assert!(in_its_turn(waited), "{case}"),
                    // Of a mark there was, the time ran on meanwhile.
                    None => assert!(waited <= ms(500) + ms(60), "{case}"),
                }
            }
        }
    }
}

/// An end that says nothing of the device leaves its mark: once another own
/// request sets the clock, this one's waits too.
#[tokio::test(start_paused = true)]
async fn only_an_answer_ends_a_devices_mark() {
    for (end, held) in [
        (End::NothingSent, true),
        (End::FailedHere, true),
        (End::Answer, false),
    ] {
        for hubs in [false, true] {
            let limits = Arc::new(RequestLimits::new(0));
            others(&limits, Others::Hub);
            unanswered(&limits, 1, ms(200)).await;
            unanswered(&limits, 2, ms(200)).await;
            tokio::time::sleep(SECOND).await;
            let turn = match hubs {
                true => limits.hub_turn(&there(1), LIVE).await,
                false => limits.turn(&there(1)).await,
            };
            let turn = turn.unwrap();
            match end {
                End::Answer => sends(&turn, ms(10), true).await,
                End::FailedHere => {
                    let failed = async { Err::<(), _>(Error::from(TogetherError::GateHeld)) };
                    assert!(turn.send(failed).await.is_err());
                }
                _ => {}
            }
            drop(turn);
            unanswered(&limits, 2, 2 * SECOND).await;
            let waited = waits(&limits, 1).await;
            let case = format!("{end:?} {hubs}: {waited:?}");
            assert_eq!(for_as_long_as(2 * SECOND, waited), held, "{case}");
            assert_eq!(in_its_turn(waited), !held, "{case}");
        }
    }
}
