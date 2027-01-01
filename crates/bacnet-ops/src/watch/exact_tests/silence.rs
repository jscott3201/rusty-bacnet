//! Silent points and devices, and requests that are lost: where these points
//! go another way than those that name no instance, as the proof stands in
//! for what a device says of itself.

use super::super::test_lab::ai;
use super::bench::{Rpm, World};
use super::*;

/// Whether `asks` is for one property of AI `input`, alone and by
/// ReadProperty.
fn is_alone(asks: &Asks, input: u32) -> bool {
    matches!(asks, Asks::Value(object, _) if *object == ai(input))
}

fn has(asks: &Asks, input: u32) -> bool {
    matches!(asks, Asks::Batch(_, objects) if objects.iter().any(|(object, _)| *object == ai(input)))
}

/// A point that didn't answer is asked alone, with no proof, so whatever
/// answers that says only that it may start again: its value comes with the
/// first read of that, and the proof there. The value of another device that
/// got the lone request is never seen.
#[tokio::test(start_paused = true)]
async fn the_answer_to_a_lone_request_is_no_value() {
    for (exchanged, started) in [(false, true), (true, true), (false, false), (true, false)] {
        let bench = Bench::start(both(), Some(N), polls()).await;
        let ignores = |world: &mut World| world.unit(N).silent = [2].into();
        if !started {
            bench.world(ignores);
        }
        let mut seen = Seen::of(&bench, 3);
        seen.after(12).await;
        bench.world(ignores);
        seen.after(120).await;
        let told = seen.leases[1].snapshot();
        assert_eq!(told.why, Some(Why::Unanswered), "{told:?}");
        assert_eq!(marks(&told.rows).is_empty(), !started);
        bench.world(|world| world.unit(N).silent.clear());
        bench.meets(move |world: &mut World, asks| {
            let there = if exchanged && is_alone(asks, 2) {
                OTHER
            } else {
                N
            };
            world.put(Some(there));
            true
        });
        let from = Instant::now();
        while !seen.leases[1].snapshot().why.eq(&Some(Why::PollOnly)) {
            tokio::time::sleep(Duration::from_millis(50)).await;
            seen.look();
            assert!(
                from.elapsed() < Duration::from_secs(100),
                "{:?}",
                seen.told()
            );
        }
        assert!(seen.is_clean() && seen.all_live());
        let sent = bench.sent(from);
        let alone = sent.iter().position(|went| is_alone(&went.asks, 2));
        let alone = alone.expect("it was asked alone first");
        let next = &sent[alone + 1..];
        let values: Vec<_> = next.iter().filter(|went| has(&went.asks, 2)).collect();
        assert_eq!(values.len(), 1, "with the next poll, once: {next:?}");
        let Asks::Batch(Some(N), objects) = &values[0].asks else {
            panic!("{:?}", values[0]);
        };
        assert_eq!(objects.len(), 1, "its start");
        drop(seen);
        bench.stop().await;
    }
}

/// A point whose renewal was lost is asked alone before it is polled with the
/// others. Another device that gets that request gives no value either: the
/// next poll does.
#[tokio::test(start_paused = true)]
async fn the_answer_after_a_lost_renewal_is_no_value() {
    let bench = Bench::start(both(), Some(N), options()).await;
    bench.renews_together();
    let mut seen = Seen::of(&bench, 3);
    seen.after(5).await;
    bench.meets(|world: &mut World, asks| {
        let alone = (1..=3).any(|input| is_alone(asks, input));
        world.put(Some(if alone { OTHER } else { N }));
        !matches!(asks, Asks::Subscribe(_))
    });
    let from = Instant::now();
    // The first renewal is lost at 240 s. The second goes with the answer to
    // the point asked alone, a second later, and the third with that to the
    // second point (#3241), as one is asked alone after each poll: at 251 s.
    // So the third point is asked at 261 s, and has its value 10 s later.
    seen.after(270).await;
    let sent = bench.sent(from);
    assert!(sent.iter().any(|went| went.to == Some(OTHER)), "{sent:?}");
    assert!(seen.is_clean(), "{:?}", seen.told());
    let lapsed = |why: &Option<Why>| matches!(why, Some(Why::Lapsed(_)));
    assert!(
        seen.told().iter().all(|(_, why)| lapsed(why)),
        "{:?}",
        seen.told()
    );
    assert!(seen.all_live(), "{:?}", seen.snapshots());
    drop(seen);
    bench.stop().await;
}

/// A lost group of first reads is followed by the proof, by ReadProperty and
/// then, that having held, by ReadPropertyMultiple at once, before any point
/// is asked alone. The wildcard question goes neither then nor with a group.
#[tokio::test(start_paused = true)]
async fn a_lost_group_is_followed_by_the_proof_alone() {
    let bench = Bench::start(both(), None, polls()).await;
    bench.world(|world| world.unit(N).silent = [3].into());
    let from = Instant::now();
    let mut seen = Seen::of(&bench, 3);
    seen.after(60).await;
    let asked = bench.asked(from);
    assert!(asked[0].reads() && has(&asked[0], 3), "{asked:?}");
    assert_eq!(asked[1..3], [Asks::Proof(N), Asks::Batch(Some(N), vec![])]);
    let again = asked[3..].iter().filter(|asks| **asks == asked[2]).count();
    assert_eq!(again, 0, "that is known now: {asked:?}");
    assert!(!asked.contains(&Asks::Wildcard), "{asked:?}");
    drop(seen);
    bench.stop().await;
}

/// The same where the device answers no ReadPropertyMultiple at all: it is
/// read by ReadProperty from there, and proven so.
#[tokio::test(start_paused = true)]
async fn a_device_that_ignores_the_service_is_read_by_read_property() {
    let unit = Unit::new(N).with(|unit| (unit.most, unit.drops) = (0, true));
    let bench = Bench::start(vec![unit], Some(N), polls()).await;
    let mut seen = Seen::of(&bench, 3);
    seen.after(100).await;
    assert!(seen.all_live(), "{:?}", seen.told());
    let from = Instant::now();
    seen.after(20).await;
    let asked = bench.asked(from);
    let batch = |asks: &Asks| matches!(asks, Asks::Batch(..));
    assert!(!asked.iter().any(batch), "{asked:?}");
    assert!(seen.all_live());
    drop(seen);
    bench.stop().await;
}

/// Every probe of a silent device is the proof, and none is a point or the
/// wildcard question, however long the silence.
#[tokio::test(start_paused = true)]
async fn every_probe_of_a_silent_device_is_the_proof() {
    for options in [options(), polls()] {
        let bench = Bench::start(both(), Some(N), options).await;
        let mut seen = Seen::of(&bench, 3);
        seen.after(12).await;
        bench.world(|world| world.put(None));
        seen.after(300).await;
        let unreachable = |said: &Snapshot| said.state == Phase::Unreachable;
        assert!(
            seen.snapshots().iter().all(unreachable),
            "{:?}",
            seen.told()
        );
        let from = Instant::now();
        seen.after(4000).await;
        let asked = bench.asked(from);
        assert!(asked.len() > 60);
        assert!(
            asked.iter().all(|asks| *asks == Asks::Proof(N)),
            "{asked:?}"
        );
        bench.world(|world| world.put(Some(N)));
        seen.after(70).await;
        assert!(seen.all_live(), "{:?}", seen.told());
        drop(seen);
        bench.stop().await;
    }
}

/// Request sizes and services are kept for the address, and what another
/// device there fails teaches neither: the right one is read in one request
/// again.
#[tokio::test(start_paused = true)]
async fn another_device_teaches_no_size_and_no_service() {
    let others: [fn(&mut Unit); 3] = [
        |unit| unit.most = 3,
        |unit| (unit.most, unit.drops) = (3, true),
        |unit| unit.rpm = Rpm::AllOrNothing,
    ];
    for other in others {
        let units = vec![Unit::new(N), Unit::new(OTHER).with(other)];
        let bench = Bench::start(units, Some(N), polls()).await;
        let mut seen = Seen::of(&bench, 3);
        seen.after(12).await;
        for _ in 0..3 {
            bench.world(|world| world.put(Some(OTHER)));
            seen.after(30).await;
            assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
            bench.world(|world| world.put(Some(N)));
            seen.after(70).await;
            assert!(seen.all_live());
        }
        let from = Instant::now();
        seen.after(10).await;
        let asked = bench.asked(from);
        let [Asks::Batch(Some(N), objects)] = &asked[..] else {
            panic!("one request a poll: {asked:?}");
        };
        assert_eq!(objects.len(), 3);
        drop(seen);
        bench.stop().await;
    }
}

/// The client can't send the proof that goes alone: that says nothing of any
/// device. The points stay as they are, and it goes again after the first
/// wait.
#[tokio::test(start_paused = true)]
async fn a_proof_the_client_cannot_send_goes_again() {
    let units = vec![Unit::new(N).with(|unit| unit.notifies = false)];
    let bench = Bench::start(units, Some(N), options()).await;
    let mut seen = Seen::of(&bench, 3);
    seen.after(5).await;
    let mut failed = 0;
    bench.meets(move |world: &mut World, asks| {
        let fails = asks.proves() && failed < 2;
        failed += u32::from(fails);
        world.turn.unsent = fails;
        !fails
    });
    let from = Instant::now();
    seen.after(280).await;
    assert!(seen.all_live(), "{:?}", seen.told());
    let sent = bench.sent(from);
    let proofs = sent.iter().filter(|went| went.asks.proves());
    let at: Vec<u64> = proofs
        .map(|went| (went.at - sent[0].at).as_secs())
        .collect();
    assert_eq!(at, [1, 11, 21], "{sent:?}");
    drop(seen);
    bench.stop().await;
}
