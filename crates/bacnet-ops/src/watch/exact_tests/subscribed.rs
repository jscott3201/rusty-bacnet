//! Subscribed points: what a device says of a subscription counts only with
//! the proof, and an exchange shows at the renewal at the latest.

use super::super::hub::Source;
use super::bench::{Cov, Since, Site, World};
use super::*;

/// One lifetime less the margin, in seconds: a renewal goes so often.
pub(super) const RENEWS: u64 = 300 - 60;

pub(super) fn is_subscribe(asks: &Asks) -> bool {
    matches!(asks, Asks::Subscribe(_))
}

/// Every point is live and subscribed, by the snapshot.
pub(super) fn subscribed(seen: &Seen) -> bool {
    let snapshots = seen.snapshots();
    seen.all_live()
        && snapshots
            .iter()
            .all(|said| said.source == Some(Source::Cov))
}

pub(super) async fn live(units: Vec<Unit>, inputs: u32, options: WatchOptions) -> (Bench, Seen) {
    let bench = Bench::start(units, Some(N), options).await;
    go_live(bench, inputs).await
}

/// The same with all first renewals [`RENEWS`] after the start.
pub(super) async fn live_together(
    units: Vec<Unit>,
    inputs: u32,
    options: WatchOptions,
) -> (Bench, Seen) {
    let bench = Bench::start(units, Some(N), options).await;
    bench.renews_together();
    go_live(bench, inputs).await
}

pub(super) async fn go_live(bench: Bench, inputs: u32) -> (Bench, Seen) {
    let mut seen = Seen::of(&bench, inputs);
    seen.after(5).await;
    assert!(seen.all_live(), "{:?}", seen.told());
    (bench, seen)
}

/// Subscribed points whose device is exchanged: no value of the new one's
/// notifications appears, the renewals that reach it included, and all points
/// are given up by the renewal at the latest.
#[tokio::test(start_paused = true)]
async fn an_exchange_shows_at_the_renewal_at_the_latest() {
    let (bench, mut seen) = live_together(both(), 3, options()).await;
    assert!(subscribed(&seen));
    bench.world(|world| {
        // It took the subscriptions over, as from a backup.
        let held = std::mem::take(&mut world.held);
        let held = held
            .into_iter()
            .map(|((_, process), holds)| ((1, process), holds));
        world.held = held.collect();
    });
    let last = marks(&seen.leases[0].snapshot().rows);
    bench.world(|world| world.put(Some(OTHER)));
    seen.after(60).await;
    assert_eq!(
        marks(&seen.leases[0].snapshot().rows),
        last,
        "the right one's stands"
    );
    seen.after(RENEWS - 60).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    assert!(seen.is_clean());
    drop(seen);
    bench.stop().await;
}

/// The same as soon as the new device sends a notification that names itself:
/// one proof finds that out, however many come.
#[tokio::test(start_paused = true)]
async fn a_foreign_notification_brings_the_proof() {
    let (bench, mut seen) = live(both(), 3, options()).await;
    bench.world(|world| {
        let held = std::mem::take(&mut world.held);
        let held = held
            .into_iter()
            .map(|((_, process), holds)| ((1, process), holds));
        world.held = held.collect();
        world.put(Some(OTHER));
    });
    let from = Instant::now();
    bench.notify();
    seen.after(1).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    assert_eq!(bench.asked(from), [Asks::Proof(N), Asks::Wildcard]);
    assert!(seen.is_clean());
    drop(seen);
    bench.stop().await;
}

/// The new device accepts the renewals and all of its notifications are lost:
/// one proof for the instance goes, and the points are given up.
#[tokio::test(start_paused = true)]
async fn renewals_that_another_device_accepts_silently_show_after_one_proof() {
    let quiet = Unit::new(OTHER).with(|unit| unit.notifies = false);
    let (bench, mut seen) = live_together(vec![Unit::new(N), quiet], 5, options()).await;
    bench.world(|world| world.put(Some(OTHER)));
    let from = Instant::now();
    seen.after(RENEWS + 2).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    assert!(seen.is_clean());
    let asked = bench.asked(from);
    assert_eq!(asked.iter().filter(|asks| is_subscribe(asks)).count(), 5);
    assert_eq!(asked.iter().filter(|asks| asks.proves()).count(), 1);
    drop(seen);
    bench.stop().await;
}

/// Sixteen points with no check reads on a device that notifies after each
/// renewal, over ten lifetimes: no proof goes alone.
#[tokio::test(start_paused = true)]
async fn a_device_that_notifies_costs_no_proof() {
    let (bench, mut seen) = live(both(), 16, options()).await;
    let from = Instant::now();
    seen.after(3000).await;
    assert!(subscribed(&seen));
    let asked = bench.asked(from);
    assert!(asked.iter().all(is_subscribe), "{asked:?}");
    assert!(asked.len() >= 16 * 12);
    drop(seen);
    bench.stop().await;
}

/// One that doesn't: one proof in each lifetime less the margin.
#[tokio::test(start_paused = true)]
async fn a_device_that_does_not_notify_costs_one_proof_a_lifetime() {
    let units = vec![Unit::new(N).with(|unit| unit.notifies = false)];
    let (bench, mut seen) = live_together(units, 16, options()).await;
    let from = Instant::now();
    seen.after(3000).await;
    assert!(subscribed(&seen));
    let proofs = proofs(&bench, from);
    assert_eq!(proofs.len(), 12, "{proofs:?}");
    assert_eq!(
        bench.count(from, |asks| !is_subscribe(asks) && !asks.proves()),
        0
    );
    drop(seen);
    bench.stop().await;
}

/// When each proof went alone, from `from`, in seconds.
fn proofs(bench: &Bench, from: Instant) -> Vec<u64> {
    let sent = bench.sent(from).into_iter();
    let proofs = sent.filter(|went| went.asks.proves());
    proofs.map(|went| (went.at - from).as_secs()).collect()
}

/// The renewals of an instance are spread over the lifetime: there is still
/// no more than one proof in a lifetime less the margin, and one that goes
/// follows an accepted renewal by one APDU timeout.
#[tokio::test(start_paused = true)]
async fn spread_renewals_cost_one_proof_a_lifetime() {
    let units = vec![Unit::new(N).with(|unit| unit.notifies = false)];
    let bench = Bench::start(units, Some(N), options()).await;
    let mut leases = Vec::new();
    // One each 15 s.
    for input in 1..=16 {
        leases.push(bench.hub.watch(super::bench::point(input)).unwrap());
        after(15).await;
    }
    let mut seen = Seen::new(leases);
    let from = Instant::now();
    seen.after(3000).await;
    assert!(subscribed(&seen));
    let sent = bench.sent(from);
    let renewed: Vec<Instant> = sent
        .iter()
        .filter(|went| is_subscribe(&went.asks))
        .map(|went| went.at)
        .collect();
    let proofs: Vec<Instant> = sent
        .iter()
        .filter(|went| went.asks.proves())
        .map(|went| went.at)
        .collect();
    assert!((11..=13).contains(&proofs.len()), "{proofs:?}");
    for two in proofs.windows(2) {
        assert!(two[1] - two[0] >= Duration::from_secs(RENEWS), "{two:?}");
    }
    let timeout = Duration::from_secs(1);
    // The scheduler looks at the renewals four times a second.
    let late = Duration::from_millis(500);
    for proof in proofs {
        let after = renewed
            .iter()
            .map(|renewed| proof.saturating_duration_since(*renewed));
        let mut after = after.filter(|after| *after >= timeout);
        assert!(
            after.any(|after| after <= timeout + late),
            "none follows a renewal so"
        );
    }
    drop(seen);
    bench.stop().await;
}

/// A proof that a poll or a check read brings after a renewal does as well as
/// a notification, and a notification that names another device doesn't.
#[tokio::test(start_paused = true)]
async fn only_the_devices_own_word_replaces_the_proof() {
    // Check reads in every poll, which find no change it didn't tell of. Two
    // are due within the timeout after a renewal: where one alone is, and that
    // in the tick in which the renewal is seen, the proof may go all the same.
    let site = Site {
        timeout: Duration::from_secs(3),
        ..Site::QUICK
    };
    let units = vec![Unit::new(N).with(|unit| (unit.notifies, unit.steady) = (false, true))];
    let checked = WatchOptions {
        poll_every: Duration::from_secs(1),
        poll_floor: Duration::from_secs(1),
        check_every: Some(Duration::from_secs(1)),
        ..options()
    };
    let bench = Bench::start_at(site, units, Some(N), checked).await;
    let (bench, mut seen) = go_live(bench, 4).await;
    let from = Instant::now();
    seen.after(1000).await;
    assert!(subscribed(&seen));
    assert_eq!(proofs(&bench, from), [] as [u64; 0]);
    drop(seen);
    bench.stop().await;
    // A notification that names another, with the first renewal: the proof goes
    // for that at once, and the points are polled from there.
    let gateway = Unit::new(N).with(|unit| unit.notifies = false);
    let (bench, mut seen) = live_together(vec![gateway], 4, options()).await;
    bench.world(|world| world.unit(N).sender = OTHER);
    let from = Instant::now();
    let mut renewed = false;
    bench.meets(move |world: &mut World, asks| {
        renewed |= is_subscribe(asks);
        world.unit(N).notifies = renewed;
        true
    });
    seen.after(RENEWS + 5).await;
    assert!(!proofs(&bench, from).is_empty());
    let polled = seen.snapshots();
    let foreign = Some(Why::ForeignSender { sender: OTHER });
    assert!(
        polled.iter().all(|said| said.why == foreign),
        "{:?}",
        seen.told()
    );
    assert!(seen.is_clean() && seen.all_live());
    drop(seen);
    bench.stop().await;
}

/// The renewals are refused: that counts only with a proof asked for since,
/// one for all of them. The right device refused them, so the points are
/// polled for that.
#[tokio::test(start_paused = true)]
async fn refused_renewals_count_with_one_proof() {
    let (bench, mut seen) = live_together(both(), 8, options()).await;
    bench.world(|world| world.unit(N).cov = Cov::Full);
    let from = Instant::now();
    seen.after(RENEWS + 2).await;
    let told = seen.told();
    let lapsed = |why: &Option<Why>| matches!(why, Some(Why::Lapsed(Some(_))));
    assert!(told.iter().all(|(_, why)| lapsed(why)), "{told:?}");
    let sent = bench.sent(from);
    let first = sent.iter().position(|went| went.asks.proves()).unwrap();
    assert_eq!(
        sent[..first]
            .iter()
            .filter(|went| is_subscribe(&went.asks))
            .count(),
        8
    );
    assert_eq!(sent.iter().filter(|went| went.asks.proves()).count(), 1);
    assert!(seen.is_clean() && seen.all_live());
    drop(seen);
    bench.stop().await;
}

/// Another device refuses them: the points are given up for it, and nothing
/// says that theirs refuses.
#[tokio::test(start_paused = true)]
async fn renewals_refused_by_another_device_are_not_the_devices() {
    let other = Unit::new(OTHER).with(|unit| unit.cov = Cov::Refuses);
    let (bench, mut seen) = live_together(vec![Unit::new(N), other], 4, options()).await;
    bench.world(|world| world.put(Some(OTHER)));
    let from = Instant::now();
    seen.after(RENEWS + 2).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    assert_eq!(bench.count(from, Asks::proves), 1);
    bench.world(|world| world.put(Some(N)));
    seen.after(100).await;
    assert!(subscribed(&seen), "{:?}", seen.told());
    drop(seen);
    bench.stop().await;
}

/// A refused renewal, and then a proof that says nothing: the point isn't
/// confirmed, with its last value, until a poll proves the device, and says
/// then that the renewal was refused.
#[tokio::test(start_paused = true)]
async fn a_refused_renewal_with_no_word_leaves_the_last_value() {
    let (bench, mut seen) = live_together(both(), 2, options()).await;
    bench.world(|world| world.unit(N).cov = Cov::Full);
    bench.meets(|world: &mut World, asks| {
        // From the proof that goes for them.
        world.unit(N).unclear |= asks.proves();
        true
    });
    seen.after(RENEWS - 6).await;
    assert!(subscribed(&seen));
    seen.after(3).await;
    for said in seen.snapshots() {
        assert_eq!(
            (said.state, said.why),
            (Phase::Unreachable, Some(Why::Unconfirmed))
        );
        assert_eq!(marks(&said.rows), BTreeSet::from([1]));
    }
    bench.meets(|world: &mut World, _| {
        world.unit(N).unclear = false;
        true
    });
    seen.after(12).await;
    let told = seen.told();
    assert!(
        told.iter()
            .all(|(_, why)| matches!(why, Some(Why::Lapsed(_)))),
        "{told:?}"
    );
    assert!(seen.all_live());
    drop(seen);
    bench.stop().await;
}

/// Another device at the address refused the service and is exchanged for the
/// right one, which takes it: the points are subscribed there. What that one
/// refused said nothing of the instance.
#[tokio::test(start_paused = true)]
async fn a_refusal_of_another_device_leaves_the_subscription() {
    // It answers for the instance too, so its refusal counts, but for that of
    // the points without one alone.
    let other = Unit::new(OTHER).with(|unit| unit.cov = Cov::Refuses);
    let bench = Bench::start(vec![Unit::new(N), other], None, options()).await;
    bench.world(|world| world.put(Some(OTHER)));
    let bare = super::super::test_lab::ai(1);
    let bare = bench.hub.watch(super::bench::point_of(None, bare)).unwrap();
    let mut seen = Seen::of(&bench, 3);
    seen.after(5).await;
    let refused = bare.snapshot();
    assert!(matches!(refused.why, Some(Why::Refused(_))), "{refused:?}");
    assert!(seen.all_replaced(Some(OTHER)));
    drop(bare);
    bench.world(|world| world.put(Some(N)));
    seen.after(100).await;
    assert!(subscribed(&seen), "{:?}", seen.told());
    drop(seen);
    bench.stop().await;
}

/// The subscription is refused as a point starts: the device's word, with one
/// proof after it, for the service once and for a full table each time.
#[tokio::test(start_paused = true)]
async fn a_refused_subscription_counts_with_a_proof() {
    for (cov, subscriptions) in [(Cov::Refuses, 1), (Cov::Full, 3)] {
        let units = vec![Unit::new(N).with(|unit| unit.cov = cov)];
        let bench = Bench::start(units, Some(N), options()).await;
        let from = Instant::now();
        let mut seen = Seen::of(&bench, 3);
        seen.after(5).await;
        for (state, why) in seen.told() {
            assert_eq!(state, Phase::Live);
            let told = match cov {
                Cov::Full => matches!(why, Some(Why::Full(_))),
                _ => matches!(why, Some(Why::Refused(_))),
            };
            assert!(told, "{why:?}");
        }
        assert_eq!(bench.count(from, is_subscribe), subscriptions);
        assert_eq!(bench.count(from, Asks::proves), subscriptions);
        drop(seen);
        bench.stop().await;
    }
}

/// The device is exchanged between a point's first read and the refusal of its
/// subscription: the point has no value of either, and nothing is learnt.
#[tokio::test(start_paused = true)]
async fn a_subscription_refused_by_another_device_gives_the_point_up() {
    let other = Unit::new(OTHER).with(|unit| unit.cov = Cov::Refuses);
    let bench = Bench::start(vec![Unit::new(N), other], Some(N), options()).await;
    bench.meets(|world: &mut World, asks| {
        if is_subscribe(asks) {
            world.put(Some(OTHER));
        }
        true
    });
    let mut seen = Seen::of(&bench, 1);
    seen.after(5).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    bench.meets(|world: &mut World, _| {
        world.put(Some(N));
        true
    });
    seen.after(70).await;
    assert!(subscribed(&seen), "{:?}", seen.told());
    drop(seen);
    bench.stop().await;
}

/// Two instances at one address, of a gateway: one stops answering, and the
/// points of the other, and those without an instance, stay as they are.
#[tokio::test(start_paused = true)]
async fn an_instance_that_goes_silent_takes_no_other_with_it() {
    for options in [options(), polls()] {
        let gateway = Unit::new(N).with(|unit| unit.also = BTreeSet::from([OTHER]));
        let bench = Bench::start(vec![gateway], Some(N), options).await;
        let ai = super::super::test_lab::ai;
        let of = |instance, input| super::bench::point_of(instance, ai(input));
        let watch = |instance| {
            let leases = (1..=3).map(|input| bench.hub.watch(of(instance, input)).unwrap());
            Seen::new(leases.collect())
        };
        let (mut first, mut second, mut bare) = (watch(Some(N)), watch(Some(OTHER)), watch(None));
        after(15).await;
        assert!(first.all_live() && second.all_live() && bare.all_live());
        // What asks for the second instance is lost.
        bench.meets(|_, asks| !matches!(asks, Asks::Proof(OTHER) | Asks::Batch(Some(OTHER), _)));
        // A lone ask of it: the notifications name the first.
        for _ in 0..30 {
            after(10).await;
            assert!(first.all_live() && bare.all_live(), "{:?}", first.told());
        }
        let cut = second.told();
        assert!(
            cut.iter().all(|(state, _)| *state == Phase::Unreachable),
            "{cut:?}"
        );
        first.look();
        bare.look();
        second.look();
        drop((first, second, bare));
        bench.stop().await;
    }
}

/// Another device refuses the renewals, and the answer to the proof takes a
/// while: until it is there nothing says that a subscription is over.
#[tokio::test(start_paused = true)]
async fn a_refused_renewal_waits_for_the_answer_to_the_proof() {
    let other = Unit::new(OTHER).with(|unit| unit.cov = Cov::Full);
    let (bench, mut seen) = live_together(vec![Unit::new(N), other], 3, options()).await;
    bench.world(|world| world.put(Some(OTHER)));
    bench.meets(|world: &mut World, asks| {
        if asks.proves() {
            world.turn.late = Duration::from_millis(900);
        }
        true
    });
    let from = Instant::now();
    while !seen.all_replaced(Some(OTHER)) {
        tokio::time::sleep(Duration::from_millis(50)).await;
        seen.look();
        let told = seen.told();
        let lapsed = |why: &Option<Why>| matches!(why, Some(Why::Lapsed(_)));
        assert!(!told.iter().any(|(_, why)| lapsed(why)), "{told:?}");
        assert!(from.elapsed() < Duration::from_secs(RENEWS + 5), "{told:?}");
    }
    assert_eq!(bench.count(from, Asks::proves), 1);
    drop(seen);
    bench.stop().await;
}

/// The renewals are refused and then nobody is there to prove anything: the
/// subscriptions are over all the same, and a late notification makes no
/// point live again that has none.
#[tokio::test(start_paused = true)]
async fn a_refused_renewal_is_over_once_the_device_is_silent() {
    let (bench, mut seen) = live_together(both(), 3, options()).await;
    bench.world(|world| world.unit(N).cov = Cov::Full);
    bench.meets(|world: &mut World, asks| {
        if asks.proves() {
            world.put(None);
        }
        true
    });
    seen.after(RENEWS + 5).await;
    let gone = |seen: &Seen| {
        let told = seen.told();
        let over = |(state, why): &(Phase, Option<Why>)| {
            *state == Phase::Unreachable && matches!(why, Some(Why::Lapsed(Some(_))))
        };
        assert!(told.iter().all(over), "{told:?}");
    };
    gone(&seen);
    bench.world(|world| world.put(Some(N)));
    bench.notify();
    bench.world(|world| world.put(None));
    seen.after(30).await;
    gone(&seen);
    bench.meets(|world: &mut World, _| {
        world.put(Some(N));
        true
    });
    seen.after(70).await;
    assert!(seen.all_live(), "{:?}", seen.told());
    drop(seen);
    bench.stop().await;
}

/// A check read whose proof has no clear answer gives no verdict: the point
/// stays subscribed and live, with the value it had.
#[tokio::test(start_paused = true)]
async fn a_check_read_with_no_word_changes_nothing() {
    let checked = WatchOptions {
        check_every: Some(Duration::from_secs(20)),
        ..options()
    };
    let steady = Unit::new(N).with(|unit| unit.steady = true);
    let (bench, mut seen) = live(vec![steady], 3, checked).await;
    bench.world(|world| world.unit(N).unclear = true);
    let before = seen.snapshots();
    seen.after(100).await;
    assert!(subscribed(&seen), "{:?}", seen.told());
    for (before, now) in before.iter().zip(seen.snapshots()) {
        assert_eq!(before.rows, now.rows);
        assert_eq!(before.checks, now.checks, "none ended with a verdict");
    }
    bench.world(|world| world.unit(N).unclear = false);
    seen.after(30).await;
    assert!(seen.snapshots().iter().all(|said| said.checks > 0));
    assert!(subscribed(&seen));
    drop(seen);
    bench.stop().await;
}

/// The device doesn't say which it is as the points start: they are polled,
/// and subscribed as soon as a poll proves it, not after the wait for a new
/// subscription.
#[tokio::test(start_paused = true)]
async fn a_start_with_no_word_goes_again_with_the_first_proof() {
    let unit = Unit::new(N).with(|unit| unit.unclear = true);
    let bench = Bench::start(vec![unit], Some(N), options()).await;
    let mut seen = Seen::of(&bench, 3);
    seen.after(35).await;
    for said in seen.snapshots() {
        assert_eq!(
            (said.state, said.why),
            (Phase::Unreachable, Some(Why::Unconfirmed))
        );
        assert!(marks(&said.rows).is_empty());
    }
    assert_eq!(
        bench.count(Instant::now() - Duration::from_secs(40), is_subscribe),
        0
    );
    bench.world(|world| world.unit(N).unclear = false);
    seen.after(11).await;
    assert!(subscribed(&seen), "{:?}", seen.told());
    drop(seen);
    bench.stop().await;
}

/// A subscription is to be cancelled as its device is away. It isn't
/// cancelled at another one.
#[tokio::test(start_paused = true)]
async fn nothing_is_cancelled_at_another_device() {
    let (bench, mut seen) = live(both(), 3, options()).await;
    bench.world(|world| world.put(None));
    let from = Instant::now();
    let gone = seen.leases.pop().unwrap();
    seen.samples.pop();
    drop(gone);
    seen.after(3).await;
    let is_cancel = |asks: &Asks| matches!(asks, Asks::Cancel(_));
    assert_eq!(bench.count(from, is_cancel), 1, "and that was lost");
    bench.world(|world| world.put(Some(OTHER)));
    let from = Instant::now();
    seen.after(300).await;
    assert!(seen.all_replaced(Some(OTHER)));
    assert_eq!(bench.count(from, is_cancel), 0);
    drop(seen);
    bench.stop().await;
}

/// The device restarts and announces itself, or sends the notice of that: it
/// is found by a read that carries the proof as well, and the points are
/// subscribed again at once. Another device that announces itself so there is
/// found by it to be another.
#[tokio::test(start_paused = true)]
async fn a_restart_is_found_with_the_proof() {
    let device = super::super::test_lab::oid(bacnet_types::enums::ObjectType::DEVICE, N);
    for (other, notice) in [(false, false), (false, true), (true, false)] {
        let mut units = both();
        units[0].restarted = Some(Since::Number(1));
        units[1].restarted = Some(Since::Number(2));
        let (bench, mut seen) = live_together(units, 3, options()).await;
        // It has read the time it goes by.
        bench.announce(N);
        seen.after(400).await;
        bench.world(|world| {
            world.held.clear();
            world.unit(N).restarted = Some(Since::Number(3));
            world.put(Some(if other { OTHER } else { N }));
        });
        let from = Instant::now();
        if notice {
            bench.world(|world| world.note(0, 0, device));
            bench.notify();
        } else {
            bench.announce(N);
        }
        seen.after(60).await;
        let asked = bench.asked(from);
        assert_eq!(
            asked[0],
            Asks::Batch(Some(N), vec![(device, 1)]),
            "{asked:?}"
        );
        match other {
            true => assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told()),
            false => {
                assert_eq!(asked.iter().filter(|asks| is_subscribe(asks)).count(), 3);
                assert!(subscribed(&seen));
            }
        }
        assert!(seen.is_clean());
        drop(seen);
        bench.stop().await;
    }
}

/// The cap on the subscriptions of a device counts those of each instance: a
/// gateway's devices have a table each.
#[tokio::test(start_paused = true)]
async fn each_instance_has_its_own_cap() {
    let gateway = Unit::new(N).with(|unit| unit.also = BTreeSet::from([OTHER]));
    let capped = WatchOptions {
        max_subscriptions: Some(2),
        ..options()
    };
    let bench = Bench::start(vec![gateway], Some(N), capped).await;
    bench.world(|world| world.unit(N).notifies = false);
    let ai = super::super::test_lab::ai;
    let points = [N, OTHER].map(|instance| {
        let of = |input| super::bench::point_of(Some(instance), ai(input));
        (1..=3).map(of).collect::<Vec<_>>()
    });
    let leases = points.into_iter().flatten();
    let leases = leases.map(|point| bench.hub.watch(point).unwrap());
    let mut seen = Seen::new(leases.collect());
    seen.after(5).await;
    let told = seen.told();
    for of_one in told.chunks(3) {
        let capped = of_one
            .iter()
            .filter(|(_, why)| matches!(why, Some(Why::Capped)));
        assert_eq!(capped.count(), 1, "{told:?}");
    }
    drop(seen);
    bench.stop().await;
}

/// A cancel that waited as another device was found there isn't sent, and its
/// subscription counts to the cap until it lapses, not for good.
#[tokio::test(start_paused = true)]
async fn a_cancel_that_is_dropped_frees_its_slot_in_time() {
    let capped = WatchOptions {
        max_subscriptions: Some(1),
        ..options()
    };
    let (bench, mut seen) = live(both(), 2, capped).await;
    let source = |seen: &Seen, at: usize| seen.leases[at].snapshot().source;
    assert_eq!(source(&seen, 0), Some(Source::Cov));
    assert_eq!(source(&seen, 1), Some(Source::Poll));
    bench.world(|world| world.put(Some(OTHER)));
    bench.meets(|world: &mut World, asks| {
        if asks.reads() {
            world.turn.late = Duration::from_millis(900);
        }
        true
    });
    let from = Instant::now();
    while bench.count(from, Asks::reads) == 0 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // While the poll of the other point is out.
    drop((seen.leases.remove(0), seen.samples.remove(0)));
    seen.after(20).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    assert_eq!(bench.count(from, |asks| matches!(asks, Asks::Cancel(_))), 0);
    bench.world(|world| world.put(Some(N)));
    seen.after(30).await;
    assert!(seen.all_live());
    assert_eq!(source(&seen, 0), Some(Source::Poll), "it may still be held");
    seen.after(300).await;
    assert_eq!(source(&seen, 0), Some(Source::Cov), "{:?}", seen.told());
    drop(seen);
    bench.stop().await;
}
