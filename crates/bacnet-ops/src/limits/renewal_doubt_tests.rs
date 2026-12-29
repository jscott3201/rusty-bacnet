//! A device in doubt, as a renewal of a hub's to it went unanswered (#3241):
//! the others there wait until something of the device is heard, but not for
//! longer than three quarters of their margins. The clock is paused, so every
//! instant is exact.

use bacnet_client::client::{DueRenewal, RenewalTurn};
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::Error;

use super::renewal_tests::nothing_left;
use super::renewal_turns_tests::{due_now, ends_in, unanswered};
use super::tests::at;
use super::unit_tests::{Log, SECOND, ask, ms};
use super::*;
use crate::client::tries::Tries;

/// A turn of the scheduler's that has `doubt`, of a renewal at `device` that is
/// due.
async fn turn(
    limits: &RequestLimits,
    (device, doubt): (&DeviceAddress, &Doubt),
    due: DueRenewal,
) -> Box<dyn RenewalTurn> {
    let turns = limits.hub_renewals(device, &Tries::default(), doubt);
    turns.turn(due).await
}

/// `count` renewals of the same that are `due`, each answered after 20 ms.
async fn renewals(
    limits: &Arc<RequestLimits>,
    log: &Log,
    (device, doubt): (&DeviceAddress, &Doubt),
    count: usize,
    due: DueRenewal,
) {
    for _ in 0..count {
        let (limits, log) = (Arc::clone(limits), log.clone());
        let (device, doubt) = (device.clone(), doubt.clone());
        tokio::spawn(async move {
            let turn = turn(&limits, (&device, &doubt), due).await;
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
        let doubt = Doubt::default();
        let lost = turn(&limits, (&device, &doubt), due_now(1)).await;
        renewals(&limits, &log, (&device, &doubt), 3, due_now(1)).await;
        tokio::time::sleep(3 * SECOND).await;
        assert!(lost.ended(Err(&unanswered())).is_none());
        // Due while it is in doubt.
        renewals(&limits, &log, (&device, &doubt), 1, due_now(1)).await;
        renewals(
            &limits,
            &log,
            (&at(network, 2), &Doubt::default()),
            1,
            due_now(1),
        )
        .await;
        tokio::time::sleep(ms(500)).await;
        assert_eq!(log.when("renewal"), [3_000], "the other device's");
        ask(&limits, &log, &device, "probe", ms(0)).await.unwrap();
        assert_eq!(log.when("probe"), [3_500]);
        doubt.ends();
        tokio::time::sleep(SECOND).await;
        let there = [3_500, 3_520, 3_540, 3_560];
        assert_eq!(log.when("renewal")[1..], there, "{network}");
        nothing_left(&limits);
    }
}

/// Two schedulers at one address have a doubt each, as for two instances that
/// are named there: while one of them is silent the other's renewals go, one
/// after another as the device is free, and that they are answered lets none
/// of the silent one's go.
#[tokio::test(start_paused = true)]
async fn each_scheduler_at_an_address_has_a_doubt_of_its_own() {
    for network in [0, 5] {
        let limits = Arc::new(RequestLimits::new(0));
        let (silent, heard) = (Log::new(), Log::new());
        let device = at(network, 1);
        let (gone, there) = (Doubt::default(), Doubt::default());
        let lost = turn(&limits, (&device, &gone), due_now(1)).await;
        renewals(&limits, &silent, (&device, &gone), 2, due_now(1)).await;
        renewals(&limits, &heard, (&device, &there), 2, due_now(1)).await;
        tokio::time::sleep(3 * SECOND).await;
        assert!(lost.ended(Err(&unanswered())).is_none());
        tokio::time::sleep(SECOND).await;
        assert_eq!(heard.when("renewal"), [3_000, 3_020], "{network}");
        // One that comes due while the first is in doubt, and the hub's word
        // for the second as its device answers something else.
        renewals(&limits, &heard, (&device, &there), 1, due_now(1)).await;
        there.ends();
        tokio::time::sleep(SECOND).await;
        assert_eq!(heard.when("renewal")[2..], [4_000], "{network}");
        assert!(silent.names().is_empty(), "the silent one's wait");
        gone.ends();
        tokio::time::sleep(SECOND).await;
        assert_eq!(silent.when("renewal"), [5_000, 5_020], "{network}");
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
        let doubt = Doubt::default();
        let lost = turn(&limits, (&device, &doubt), due_now(4)).await;
        renewals(&limits, &log, (&device, &doubt), 2, due_now(4)).await;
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
    let doubt = Doubt::default();
    let lost = turn(&limits, (&device, &doubt), due_now(1)).await;
    renewals(&limits, &log, (&device, &doubt), 2, due_now(1)).await;
    let short = DueRenewal::new(Instant::now(), 24 * SECOND);
    renewals(&limits, &log, (&device, &doubt), 1, short).await;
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

/// One whose subscription ends before its margin is over has three quarters of
/// what there is, so that it still goes in time.
#[tokio::test(start_paused = true)]
async fn one_that_ends_sooner_than_its_margin_waits_for_less() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(0, 1);
    let doubt = Doubt::default();
    doubt.begins();
    renewals(&limits, &log, (&device, &doubt), 1, ends_in(30)).await;
    tokio::time::sleep(60 * SECOND).await;
    assert_eq!(log.when("renewal"), [22_500]);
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
    let doubt = Doubt::default();
    doubt.begins();
    for _ in 0..3 {
        let (limits, log) = (Arc::clone(&limits), log.clone());
        let (device, doubt) = (device.clone(), doubt.clone());
        tokio::spawn(async move {
            let turn = turn(&limits, (&device, &doubt), due_now(1)).await;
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
    let doubt = Doubt::default();
    let own = limits.renewals(&device).turn(due_now(1)).await;
    assert!(own.ended(Err(&unanswered())).is_none());
    let hubs = turn(&limits, (&device, &doubt), due_now(1)).await;
    assert!(hubs.ended(Err(&refused)).is_none());
    let start = Instant::now();
    drop(turn(&limits, (&device, &doubt), due_now(1)).await);
    assert_eq!(Instant::now(), start);
    nothing_left(&limits);
}
