//! Renewals of an instance's subscriptions that wait for their turn (#3241),
//! at the address's gate or for a place at the rate: what goes for them and
//! when, what one leaves that never had a turn, and what an instance's cap
//! counts once a point is let go of while its renewal waits.

use super::super::hub::Source;
use super::super::test_lab::ai;
use super::bench::point_of;
use super::beside::SILENT;
use super::holds::held;
use super::subscribed::{RENEWS, is_subscribe, live_together, subscribed};
use super::*;
use crate::DeviceAddress;
use crate::limits::Overlay;

/// A gateway that answers for [`N`] and [`SILENT`], and sends nothing after a
/// subscription: so the proof goes alone after a renewal.
fn quiet_gateway() -> Unit {
    Unit::new(N).with(|unit| {
        unit.also = BTreeSet::from([SILENT]);
        (unit.notifies, unit.steady) = (false, true);
    })
}

/// When the renewals and the proofs that went alone did, in seconds since
/// `start`.
fn went(bench: &Bench, start: Instant) -> [Vec<f64>; 2] {
    let sent = bench.sent(start + Duration::from_secs(5));
    let of = |is: fn(&Asks) -> bool| {
        let its = sent.iter().filter(|went| is(&went.asks));
        its.map(|went| (went.at - start).as_secs_f64()).collect()
    };
    [of(is_subscribe), of(Asks::proves)]
}

/// Cap 2 for each of two instances. A point of the first is let go of while
/// its renewal waits for the device, and its cancel is lost: that renewal
/// never goes, and the subscription counts for a lifetime. So the point of the
/// first that waits for room has it after that. The other instance has nothing
/// from it: its own subscription is renewed, and its second one goes at once
/// meanwhile. Only its third has no room.
#[tokio::test(start_paused = true)]
async fn a_subscription_that_runs_out_counts_for_its_instance_alone() {
    let capped = WatchOptions {
        max_subscriptions: Some(2),
        ..options()
    };
    let bench = Bench::start(vec![quiet_gateway()], Some(N), capped).await;
    bench.renews_together();
    let watch = |instance, input| bench.hub.watch(point_of(Some(instance), ai(input)));
    let [a, b, waits] = [1, 2, 3].map(|input| watch(N, input).unwrap());
    let c = watch(SILENT, 11).unwrap();
    let is_subscribed = |lease: &Lease| lease.snapshot().source == Some(Source::Cov);
    let is_capped = |lease: &Lease| lease.snapshot().why == Some(Why::Capped);
    after(RENEWS - 5).await;
    assert!([&a, &b, &c].into_iter().all(is_subscribed) && is_capped(&waits));
    let from = Instant::now();
    // The device is busy as the renewals fall due.
    let turn = bench.client.limits().turn(&bench.at()).await.unwrap();
    after(10).await;
    let (process, dropped) = (a.shared.process, Instant::now());
    drop(a);
    after(1).await;
    let mut lost = false;
    bench.meets(move |_, asks| {
        let goes = lost || !matches!(asks, Asks::Cancel(_));
        lost |= !goes;
        goes
    });
    drop(turn);
    after(20).await;
    let [d, e] = [12, 13].map(|input| watch(SILENT, input).unwrap());
    after(5).await;
    while !is_subscribed(&waits) {
        assert!(dropped.elapsed() < Duration::from_secs(310));
        assert!([&b, &c, &d].into_iter().all(is_subscribed));
        assert!(is_capped(&waits) && is_capped(&e));
        let held = held(&bench, 0);
        let of = |ten: u32| held.iter().filter(|input| **input / 10 == ten).count();
        assert!(of(0) <= 2 && of(1) == 2, "{held:?}");
        after(1).await;
    }
    let lasted = dropped.elapsed();
    assert!(lasted >= Duration::from_secs(300), "{lasted:?}");
    assert!([&b, &c, &d].into_iter().all(is_subscribed) && is_capped(&e));
    let asked = bench.asked(from);
    assert!(!asked.contains(&Asks::Subscribe(process)), "{asked:?}");
    let cancels = asked.iter().filter(|asks| matches!(asks, Asks::Cancel(_)));
    assert_eq!(cancels.count(), 1);
    drop((b, waits, c, d, e));
    bench.stop().await;
}

/// Another device accepts the renewals and sends nothing. As not each has a
/// proof, that shows after a lifetime less the margin, and two timeouts for
/// the proof, at the latest. Whenever the device was exchanged, no value of
/// the other's is taken.
#[tokio::test(start_paused = true)]
async fn an_exchange_shows_within_the_time_between_two_proofs() {
    for exchanged in (0..RENEWS).step_by(20) {
        let quiet = both().into_iter();
        let quiet = quiet.map(|unit| unit.with(|unit| unit.notifies = false));
        let bench = Bench::start(quiet.collect(), Some(N), options()).await;
        let mut seen = Seen::of(&bench, 5);
        seen.after(RENEWS + exchanged).await;
        assert!(subscribed(&seen), "{:?}", seen.told());
        bench.world(|world| world.put(Some(OTHER)));
        seen.after(RENEWS + 3).await;
        assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
        assert!(seen.is_clean());
        drop(seen);
        bench.stop().await;
    }
}

/// The renewals of a device that sends nothing after them wait for it until
/// some are urgent, and then go in a row. The proof follows the last one by a
/// timeout, once for all. None goes while they wait.
#[tokio::test(start_paused = true)]
async fn the_proof_counts_from_the_answers_to_renewals_that_waited() {
    let start = Instant::now();
    let (bench, seen) = live_together(vec![quiet_gateway()], 6, options()).await;
    after(RENEWS - 10).await;
    let turn = bench.client.limits().turn(&bench.at()).await.unwrap();
    // Half the margin after they are due they are urgent.
    after(45).await;
    drop(turn);
    after(30).await;
    let [renewed, proofs] = went(&bench, start);
    let turn = RENEWS as f64 + 40.0;
    assert_eq!(renewed, [turn; 6]);
    let [proof] = proofs[..] else {
        panic!("{proofs:?}");
    };
    assert!((turn + 1.0..=turn + 1.5).contains(&proof), "{proof}");
    assert!(subscribed(&seen));
    drop(seen);
    bench.stop().await;
}

/// There are more requests than places at times, and renewals and proofs wait
/// for theirs among them: the first proof for the better part of a minute.
/// Still an instance has one alone in a lifetime less the margin at the most,
/// by when they went, each after a renewal that was accepted. No subscription
/// ends.
#[tokio::test(start_paused = true)]
async fn at_a_rate_there_is_still_one_proof_a_lifetime() {
    let start = Instant::now();
    let (bench, seen) = live_together(vec![quiet_gateway()], 8, options()).await;
    let limits = bench.client.limits();
    limits.set_overlay(Some(&Overlay {
        global: 1,
        network: 0,
        rates: Vec::new(),
    }));
    let others: Vec<_> = (0..40)
        .map(|_| {
            let client = bench.client.clone();
            tokio::spawn(async move {
                let elsewhere = DeviceAddress::local(&[9]).unwrap();
                loop {
                    drop(client.limits().turn(&elsewhere).await);
                }
            })
        })
        .collect();
    after(400).await;
    for other in others {
        other.abort();
    }
    after(2_600).await;
    let [renewed, proofs] = went(&bench, start);
    assert!(subscribed(&seen), "{:?}", seen.told());
    assert!(proofs.len() > 5, "{proofs:?}");
    for two in proofs.windows(2) {
        assert!(two[1] - two[0] >= RENEWS as f64, "{proofs:?}");
    }
    for proof in proofs {
        let before = renewed.iter().filter(|renewed| **renewed <= proof - 1.0);
        assert!(before.count() > 0, "{proof}: {renewed:?}");
    }
    limits.set_overlay(None);
    drop(seen);
    bench.stop().await;
}

/// The device is busy for so long that the renewals have no turn before their
/// subscriptions end. None goes, and that is no word of the device's: no proof
/// goes for it. The points are polled for that, live, and subscribed again
/// after the wait.
#[tokio::test(start_paused = true)]
async fn a_renewal_that_never_had_a_turn_is_no_refusal() {
    let (bench, mut seen) = live_together(vec![quiet_gateway()], 4, options()).await;
    let from = Instant::now();
    seen.after(RENEWS - 10).await;
    let turn = bench.client.limits().turn(&bench.at()).await.unwrap();
    seen.after(75).await;
    assert_eq!(bench.count(from, |_| true), 0);
    for (state, why) in seen.told() {
        let too_late = |why: &str| why.contains("turn didn't come");
        assert!(
            matches!(&why, Some(Why::Lapsed(Some(why))) if too_late(why)),
            "{why:?}"
        );
        assert_eq!(state, Phase::Live);
    }
    drop(turn);
    seen.after(100).await;
    let asked = bench.asked(from);
    assert!(asked.iter().all(Asks::reads), "{asked:?}");
    assert!(seen.all_live());
    seen.after(210).await;
    assert!(subscribed(&seen), "{:?}", seen.told());
    drop(seen);
    bench.stop().await;
}

/// The schedulers of an address, two for instances and one for the points of
/// the address alone, have one gate: no request goes there while another is
/// out, renewals and probes of a silent instance included.
#[tokio::test(start_paused = true)]
async fn one_request_at_a_time_goes_to_an_address() {
    let checked = WatchOptions {
        check_every: Some(Duration::from_secs(10)),
        ..options()
    };
    let bench = Bench::start(vec![quiet_gateway()], Some(N), checked).await;
    let mut points = Vec::new();
    for (tens, instance) in (0..).zip([Some(N), Some(SILENT), None]) {
        for input in 1..=5 {
            points.push(bench.hub.watch(point_of(instance, ai(10 * tens + input))));
        }
    }
    let points: Vec<Lease> = points.into_iter().map(Result::unwrap).collect();
    let mut asked = 0;
    let start = Instant::now();
    bench.meets(move |world, asks| {
        asked += 1;
        world.turn.late = Duration::from_millis([50, 400, 900][asked % 3]);
        let silent = start.elapsed() > Duration::from_secs(400);
        !silent || !matches!(asks, Asks::Proof(SILENT) | Asks::Batch(Some(SILENT), _))
    });
    after(1_200).await;
    let sent = bench.sent(start);
    let mut waited = 0;
    for two in sent.windows(2) {
        let over = two[0]
            .answered
            .unwrap_or(two[0].at + Duration::from_secs(1));
        assert!(two[1].at >= over, "{two:?}");
        waited += u32::from(two[1].at == over);
    }
    assert!(waited > 100, "{waited} waited for the one before");
    let renewals = sent.iter().filter(|went| is_subscribe(&went.asks)).count();
    assert!(renewals >= 15 * 4, "{renewals}");
    drop(points);
    bench.stop().await;
}
