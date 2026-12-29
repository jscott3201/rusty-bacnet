//! A device in doubt, as a renewal of a hub's to it went unanswered (#3241):
//! the others there wait until something of the device is heard, but not for
//! longer than three quarters of their margins. The clock is paused, so every
//! instant is exact.

use bacnet_client::client::{DueRenewal, RenewalTurn};
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::Error;

use super::renewal_tests::nothing_left;
use super::renewal_turns_tests::{due_now, unanswered};
use super::tests::at;
use super::unit_tests::{Log, SECOND, ask, ms};
use super::*;
use crate::client::tries::Tries;

/// A turn of a hub's, of a renewal at `device` that is due.
async fn turn(
    limits: &RequestLimits,
    device: &DeviceAddress,
    due: DueRenewal,
) -> Box<dyn RenewalTurn> {
    let turns = limits.hub_renewals(device, &Tries::default());
    turns.turn(due).await
}

/// `count` renewals of a hub's at `device` that are `due`, each answered after
/// 20 ms.
async fn renewals(
    limits: &Arc<RequestLimits>,
    log: &Log,
    device: &DeviceAddress,
    count: usize,
    due: DueRenewal,
) {
    for _ in 0..count {
        let (limits, log, device) = (Arc::clone(limits), log.clone(), device.clone());
        tokio::spawn(async move {
            let turn = turn(&limits, &device, due).await;
            log.put("renewal");
            tokio::time::sleep(ms(20)).await;
            assert!(turn.ended(Ok(())).is_none());
        });
    }
    tokio::task::yield_now().await;
}

/// The others wait as one goes unanswered, and until the hub says that the
/// device answers. One of another device's goes meanwhile, and so do the
/// device's other requests.
#[tokio::test(start_paused = true)]
async fn the_others_of_a_device_wait_once_one_is_unanswered() {
    for network in [0, 5] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let device = at(network, 1);
        let lost = turn(&limits, &device, due_now(1)).await;
        renewals(&limits, &log, &device, 3, due_now(1)).await;
        tokio::time::sleep(3 * SECOND).await;
        assert!(lost.ended(Err(&unanswered())).is_none());
        // Due while it is in doubt.
        renewals(&limits, &log, &device, 1, due_now(1)).await;
        renewals(&limits, &log, &at(network, 2), 1, due_now(1)).await;
        tokio::time::sleep(ms(500)).await;
        assert_eq!(log.when("renewal"), [3_000], "the other device's");
        ask(&limits, &log, &device, "probe", ms(0)).await.unwrap();
        assert_eq!(log.when("probe"), [3_500]);
        limits.device_gate(&device).doubt(false);
        tokio::time::sleep(SECOND).await;
        let there = [3_500, 3_520, 3_540, 3_560];
        assert_eq!(log.when("renewal")[1..], there, "{network}");
        nothing_left(&limits);
    }
}

/// Behind a router the same renewal goes again while the others wait, and
/// they go once it is answered. An error is an answer too.
#[tokio::test(start_paused = true)]
async fn an_answer_to_a_later_attempt_ends_the_doubt() {
    let refused = Error::protocol(ErrorClass::SERVICES, ErrorCode::OTHER);
    for answer in [Ok(()), Err(&refused)] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let device = at(5, 1);
        let lost = turn(&limits, &device, due_now(4)).await;
        renewals(&limits, &log, &device, 2, due_now(4)).await;
        tokio::time::sleep(3 * SECOND).await;
        let again = lost.ended(Err(&unanswered())).expect("one more turn");
        let again = again.await;
        assert_eq!(log.elapsed(), 3 * SECOND);
        tokio::time::sleep(SECOND).await;
        assert!(log.names().is_empty(), "the others wait");
        assert!(again.ended(answer).is_none());
        tokio::time::sleep(SECOND).await;
        assert_eq!(log.when("renewal"), [4_000, 4_020]);
        nothing_left(&limits);
    }
}

/// Nobody hears anything of the device: each of the others goes once three
/// quarters of its margin are over. As one is answered the others go too.
#[tokio::test(start_paused = true)]
async fn they_wait_for_three_quarters_of_their_margins() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(0, 1);
    let lost = turn(&limits, &device, due_now(1)).await;
    renewals(&limits, &log, &device, 2, due_now(1)).await;
    let short = DueRenewal::new(Instant::now(), 24 * SECOND);
    renewals(&limits, &log, &device, 1, short).await;
    tokio::time::sleep(3 * SECOND).await;
    assert!(lost.ended(Err(&unanswered())).is_none());
    tokio::time::sleep(14 * SECOND).await;
    assert!(log.names().is_empty());
    tokio::time::sleep(SECOND + ms(10)).await;
    assert_eq!(log.when("renewal"), [18_000]);
    // That was answered.
    tokio::time::sleep(SECOND).await;
    assert_eq!(log.when("renewal"), [18_000, 18_020, 18_040]);
    nothing_left(&limits);
}

/// The same while the device stays in doubt, and has none of its renewals
/// answered: they go one after another, and the queue does nothing else
/// meanwhile.
#[tokio::test(start_paused = true)]
async fn a_doubt_that_outlasts_their_wait_holds_none_up() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(0, 1);
    limits.device_gate(&device).doubt(true);
    for _ in 0..3 {
        let (limits, log, device) = (Arc::clone(&limits), log.clone(), device.clone());
        tokio::spawn(async move {
            let turn = turn(&limits, &device, due_now(1)).await;
            log.put("lost");
            tokio::time::sleep(3 * SECOND).await;
            assert!(turn.ended(Err(&unanswered())).is_none());
        });
    }
    tokio::time::sleep(60 * SECOND).await;
    assert_eq!(log.when("lost"), [45_000, 48_000, 51_000]);
    nothing_left(&limits);
}

/// An application's own renewals, whose device nobody probes, go one after
/// another whatever becomes of them. What the client or its link refused says
/// nothing of the device, a hub's too.
#[tokio::test(start_paused = true)]
async fn only_an_unanswered_one_of_a_hub_is_a_doubt() {
    let refused = Error::limit_reached("no invoke ID");
    let limits = Arc::new(RequestLimits::new(0));
    let device = at(0, 1);
    let own = limits.renewals(&device).turn(due_now(1)).await;
    assert!(own.ended(Err(&unanswered())).is_none());
    let hubs = turn(&limits, &device, due_now(1)).await;
    assert!(hubs.ended(Err(&refused)).is_none());
    let start = Instant::now();
    drop(turn(&limits, &device, due_now(1)).await);
    assert_eq!(Instant::now(), start);
    nothing_left(&limits);
}
