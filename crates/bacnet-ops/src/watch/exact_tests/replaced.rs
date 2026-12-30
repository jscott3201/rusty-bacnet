//! Another device at the address: what the points say, what goes there
//! meanwhile, and how they start again.

use bacnet_types::enums::ObjectType;

use super::bench::{Cov, Rpm};
use super::*;

/// A device that isn't the points' is there as they start, and the client's
/// table names the right one, the other, or none: none has a value, all of
/// them say which device is there, and what goes to it is one question for all
/// and then a proof after each wait.
#[tokio::test(start_paused = true)]
async fn another_device_there_at_the_start_gives_no_value() {
    for said in [Some(N), Some(OTHER), None] {
        for options in [options(), polls()] {
            let bench = Bench::start(both(), said, options).await;
            bench.world(|world| world.put(Some(OTHER)));
            let from = Instant::now();
            let mut seen = Seen::of(&bench, 3);
            seen.after(3).await;
            assert!(
                seen.all_replaced(Some(OTHER)),
                "{said:?}: {:?}",
                seen.told()
            );
            seen.after(600).await;
            assert!(seen.is_clean() && seen.all_replaced(Some(OTHER)));
            let asked = bench.asked(from);
            assert!(asked[0].reads(), "{asked:?}");
            assert_eq!(asked[1], Asks::Wildcard);
            assert!(asked[2..].iter().all(|asks| *asks == Asks::Proof(N)));
            // 10, 20, 40 and then 60 s apart.
            let waits: Vec<u64> = bench.sent(from)[1..]
                .windows(2)
                .map(|two| (two[1].at - two[0].at).as_secs())
                .collect();
            assert_eq!(waits[..5], [10, 20, 40, 60, 60], "{waits:?}");
            drop(seen);
            bench.stop().await;
        }
    }
}

/// The same with one that refuses the wildcard instance: the points say that
/// it is another, and not which.
#[tokio::test(start_paused = true)]
async fn a_device_that_does_not_say_which_it_is_gives_no_value() {
    let other = Unit::new(OTHER).with(|unit| unit.unnamed = true);
    let bench = Bench::start(vec![Unit::new(N), other], Some(N), options()).await;
    bench.world(|world| world.put(Some(OTHER)));
    let mut seen = Seen::of(&bench, 3);
    seen.after(100).await;
    assert!(
        seen.is_clean() && seen.all_replaced(None),
        "{:?}",
        seen.told()
    );
    let note = seen.leases[0].snapshot().note.unwrap();
    assert!(note.contains("which one isn't known"), "{note}");
    drop(seen);
    bench.stop().await;
}

/// The client remembers another name for the address, of an answer and in its
/// table, and the right device is there and never says so: every point is
/// live, subscribed or polled, and none was given up on the way.
#[tokio::test(start_paused = true)]
async fn the_right_device_is_live_whatever_is_remembered_of_the_address() {
    for cov in [Cov::Takes, Cov::Refuses] {
        let units = vec![Unit::new(N).with(|unit| unit.cov = cov)];
        let bench = Bench::start(units, Some(OTHER), options()).await;
        bench.renews_together();
        bench.client.note_said(&super::bench::here(), OTHER);
        let mut seen = Seen::of(&bench, 3);
        for _ in 0..200 {
            seen.after(1).await;
            for (state, why) in seen.told() {
                assert_eq!(state, Phase::Live);
                assert!(!matches!(
                    why,
                    Some(Why::Replaced { .. } | Why::Unconfirmed)
                ));
            }
        }
        assert!(seen.is_clean() && seen.all_live());
        let subscribed = bench.count(Instant::now() - Duration::from_secs(300), |asks| {
            matches!(asks, Asks::Subscribe(_))
        });
        assert_eq!(subscribed, if cov == Cov::Takes { 3 } else { 1 });
        assert!(all_proven(
            &bench.asked(Instant::now() - Duration::from_secs(300))
        ));
        drop(seen);
        bench.stop().await;
    }
}

/// A device that refuses the wildcard instance is exchanged for another that
/// does, and neither announces itself: no value of the new one is taken.
#[tokio::test(start_paused = true)]
async fn an_exchange_shows_where_neither_device_says_which_it_is() {
    for options in [options(), polls()] {
        let unnamed = |instance| Unit::new(instance).with(|unit| unit.unnamed = true);
        let units = vec![unnamed(N), unnamed(OTHER)];
        let bench = Bench::start(units, Some(N), options).await;
        let mut seen = Seen::of(&bench, 3);
        seen.after(20).await;
        assert!(seen.all_live());
        bench.world(|world| world.put(Some(OTHER)));
        seen.after(300).await;
        assert!(
            seen.is_clean() && seen.all_replaced(None),
            "{:?}",
            seen.told()
        );
        drop(seen);
        bench.stop().await;
    }
}

/// The right device comes back, and says so or not: the points start again
/// with no new watch, at the next proof, and one is brought forward by the
/// announcement.
#[tokio::test(start_paused = true)]
async fn the_right_device_back_starts_the_points_again() {
    for (announced, options) in [
        (false, options()),
        (true, options()),
        (false, polls()),
        (true, polls()),
    ] {
        let subscribe = options.subscribe;
        let bench = Bench::start(both(), Some(N), options).await;
        if subscribe {
            bench.world(|world| world.put(Some(OTHER)));
        }
        let mut seen = Seen::of(&bench, 3);
        if !subscribe {
            // Exchanged while they are polled.
            seen.after(12).await;
            bench.world(|world| world.put(Some(OTHER)));
        }
        // Past the waits of 10, 20 and 40 s, into one of 60.
        seen.after(75).await;
        assert!(seen.all_replaced(Some(OTHER)));
        bench.world(|world| world.put(Some(N)));
        if announced {
            let from = Instant::now();
            bench.announce(N);
            seen.after(2).await;
            let asked = bench.asked(from);
            let of_point = |asks: &&Asks| match asks {
                Asks::Batch(_, objects) => {
                    let mut objects = objects.iter();
                    objects.any(|(object, _)| object.object_type() == ObjectType::ANALOG_INPUT)
                }
                _ => false,
            };
            let reads = asked.iter().filter(of_point).count();
            assert_eq!(asked[0], Asks::Proof(N));
            // Their first reads, and no poll on top.
            assert_eq!(reads, if subscribe { 3 } else { 1 }, "{asked:?}");
        } else {
            seen.after(2).await;
            assert!(seen.all_replaced(Some(OTHER)), "not asked yet");
            seen.after(60).await;
        }
        assert!(seen.all_live(), "{announced}: {:?}", seen.told());
        assert!(seen.is_clean());
        drop(seen);
        bench.stop().await;
    }
}

/// Another device that goes on announcing itself brings the proof forward no
/// more often than the hub asks any device which it is.
#[tokio::test(start_paused = true)]
async fn announcements_bring_the_proof_forward_at_a_pace() {
    let bench = Bench::start(both(), Some(N), options()).await;
    bench.world(|world| world.put(Some(OTHER)));
    let mut seen = Seen::of(&bench, 3);
    seen.after(300).await;
    let from = Instant::now();
    for _ in 0..600 {
        bench.announce(OTHER);
        bench.announce(N);
        seen.after(1).await;
    }
    let proofs = bench.count(from, |asks| *asks == Asks::Proof(N));
    // Ten by the waits, and those after 0, 60, 180 and 420 s.
    assert!((10..=14).contains(&proofs), "{proofs}");
    assert_eq!(bench.asked(from).len(), proofs);
    assert!(seen.is_clean() && seen.all_replaced(Some(OTHER)));
    drop(seen);
    bench.stop().await;
}

/// A point that arrives while another device is there says so at once, and
/// costs no request. One that leaves is gone, and nothing is cancelled.
#[tokio::test(start_paused = true)]
async fn a_point_that_arrives_meanwhile_waits_with_the_others() {
    let bench = Bench::start(both(), Some(N), options()).await;
    let mut seen = Seen::of(&bench, 2);
    seen.after(5).await;
    bench.world(|world| world.put(Some(OTHER)));
    seen.after(300).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    let from = Instant::now();
    let late = bench.hub.watch(super::bench::point(3)).unwrap();
    after(1).await;
    assert!(is_replaced(&late.snapshot(), Some(OTHER)));
    assert_eq!(bench.asked(from), []);
    drop((late, seen));
    after(100).await;
    let asked = bench.asked(from);
    assert!(
        asked.iter().all(|asks| *asks == Asks::Proof(N)),
        "{asked:?}"
    );
    assert!(
        asked.len() < 3,
        "with no point left nothing goes: {asked:?}"
    );
    bench.stop().await;
}

/// A gateway answers for the instance and names itself another by the
/// wildcard one: that is no reason to doubt it.
#[tokio::test(start_paused = true)]
async fn a_gateway_that_answers_for_the_instance_is_live() {
    let gateway = Unit::new(OTHER).with(|unit| {
        unit.also.insert(N);
        unit.sender = N;
    });
    let bench = Bench::start(vec![gateway], Some(OTHER), options()).await;
    let from = Instant::now();
    let mut seen = Seen::of(&bench, 3);
    for _ in 0..100 {
        bench.announce(OTHER);
        seen.after(3).await;
        assert!(seen.all_live());
    }
    let snapshots = seen.snapshots();
    assert!(
        snapshots
            .iter()
            .all(|said| said.source == Some(super::super::hub::Source::Cov))
    );
    assert_eq!(bench.count(from, |asks| *asks == Asks::Wildcard), 0);
    drop(seen);
    bench.stop().await;
}

/// A device fails a whole ReadPropertyMultiple for the Device object that it
/// doesn't have: it is another one, and no device that refuses the service.
#[tokio::test(start_paused = true)]
async fn a_request_failed_for_the_proof_leaves_the_service() {
    let other = Unit::new(OTHER).with(|unit| unit.rpm = Rpm::AllOrNothing);
    let bench = Bench::start(vec![Unit::new(N), other], Some(N), polls()).await;
    let mut seen = Seen::of(&bench, 3);
    seen.after(15).await;
    assert!(seen.all_live());
    bench.world(|world| world.put(Some(OTHER)));
    seen.after(60).await;
    assert!(
        seen.is_clean() && seen.all_replaced(Some(OTHER)),
        "{:?}",
        seen.told()
    );
    assert!(!bench.client.refused_rpm(&super::bench::here()));
    bench.world(|world| world.put(Some(N)));
    seen.after(100).await;
    assert!(seen.all_live());
    let asked = bench.asked(Instant::now() - Duration::from_secs(30));
    assert!(
        asked
            .iter()
            .all(|asks| matches!(asks, Asks::Batch(Some(N), rows) if rows.len() == 3))
    );
    drop(seen);
    bench.stop().await;
}
