//! Polls and first reads with the proof: how many requests they take, and
//! where they end once another device answers, or one that doesn't say.

use bacnet_types::enums::PropertyIdentifier;

use super::bench::{Rpm, World};
use super::*;

/// How a poll of the points goes, in more than one request.
#[derive(Debug, Clone, Copy)]
enum Way {
    /// Three batches.
    Batches,
    /// One, whose answer is too large, and then a row at a time.
    TooLarge,
    /// One property at a time.
    ByRp,
    /// One that is left unanswered, and then a row at a time.
    AfterSilence,
}

/// A bench of devices that are read that `way`, and how many points that
/// takes.
async fn bench(way: Way) -> (Bench, u32) {
    let of = |instance| {
        Unit::new(instance).with(|unit| match way {
            Way::Batches | Way::AfterSilence => {}
            Way::TooLarge => unit.most = 5,
            Way::ByRp => unit.rpm = Rpm::Refuses,
        })
    };
    let bench = Bench::start(vec![of(N), of(OTHER)], Some(N), polls()).await;
    let points = match way {
        Way::Batches => 9,
        _ => 6,
    };
    (bench, points)
}

/// The requests for values of one poll, from the right device: how many there
/// are.
async fn in_one_poll(bench: &Bench, seen: &mut Seen) -> usize {
    let from = Instant::now();
    seen.after(10).await;
    bench.count(from, Asks::reads)
}

/// The device is exchanged within a poll of several requests, after each of
/// them in turn, whatever way the poll goes: from there nothing is taken and
/// no value is asked for, and every point is given up, those read before the
/// exchange too.
#[tokio::test(start_paused = true)]
async fn a_poll_ends_where_the_device_is_exchanged() {
    for way in [Way::Batches, Way::TooLarge, Way::ByRp, Way::AfterSilence] {
        let mut after_request = 1;
        loop {
            let (bench, points) = bench(way).await;
            let mut seen = Seen::of(&bench, points);
            seen.after(35).await;
            assert!(seen.all_live(), "{way:?}: {:?}", seen.told());
            if let Way::AfterSilence = way {
                // From here one object doesn't answer, so each poll goes on
                // after a silence.
                bench.world(|world| world.unit(N).silent = BTreeSet::from([6]));
            }
            let mut reads = 0;
            bench.meets(move |world, asks| {
                // The exchange is just after that many.
                if reads == after_request {
                    world.put(Some(OTHER));
                }
                reads += usize::from(asks.reads());
                true
            });
            let from = Instant::now();
            seen.after(22).await;
            let sent = bench.sent(from);
            // Until it is asked for the proof, nothing shows that it is there.
            let mut sent = sent.iter().skip_while(|went| {
                let proves = went.asks.proves() || matches!(went.asks, Asks::Batch(..));
                went.to != Some(OTHER) || !proves
            });
            assert!(sent.next().is_some(), "{way:?} after {after_request}");
            let mut later = sent.map(|went| &went.asks);
            assert!(!later.any(Asks::reads), "{way:?} after {after_request}");
            seen.after(12).await;
            assert!(seen.is_clean(), "{way:?} after {after_request}");
            assert!(
                seen.all_replaced(Some(OTHER)),
                "{way:?} after {after_request}: {:?}",
                seen.told()
            );
            assert!(all_reads_carry_the_proof(&bench.asked(from)));
            if !matches!(way, Way::AfterSilence) {
                // Those of its rows that were proven aren't taken either.
                let snapshots = seen.snapshots();
                let polls: BTreeSet<u64> = snapshots.iter().map(|said| said.polls).collect();
                assert_eq!(polls.len(), 1, "{way:?} after {after_request}: {polls:?}");
            }
            drop(seen);
            bench.stop().await;
            after_request += 1;
            let most = if let Way::Batches = way { 3 } else { 7 };
            if after_request > most {
                break;
            }
        }
    }
}

/// Every ReadPropertyMultiple has the proof in front.
fn all_reads_carry_the_proof(asked: &[Asks]) -> bool {
    let mut asked = asked.iter();
    asked.all(|asks| !matches!(asks, Asks::Batch(proof, _) if *proof != Some(N)))
}

/// Ten points of three properties are read with the proof in one request, as
/// they start and in each poll, and so are sixteen of two. The proof counts
/// to no limit: 32 properties go with it.
#[tokio::test(start_paused = true)]
async fn the_proof_costs_no_request_by_read_property_multiple() {
    let two = super::super::hub::Reads {
        object: vec![
            PropertyIdentifier::PRESENT_VALUE,
            PropertyIdentifier::STATUS_FLAGS,
        ],
        first: Vec::new(),
        name: false,
        ..polls().reads
    };
    let three = super::super::hub::Reads {
        object: vec![
            PropertyIdentifier::PRESENT_VALUE,
            PropertyIdentifier::STATUS_FLAGS,
            PropertyIdentifier::UNITS,
        ],
        ..two.clone()
    };
    for (points, properties, reads) in [(10, 3, three), (16, 2, two)] {
        let options = WatchOptions { reads, ..polls() };
        let bench = Bench::start(both(), Some(N), options).await;
        let from = Instant::now();
        let mut seen = Seen::of(&bench, points);
        seen.after(35).await;
        assert!(seen.all_live());
        let asked = bench.asked(from);
        assert_eq!(asked.len(), 4, "one start and three polls: {asked:?}");
        for asks in &asked {
            let Asks::Batch(Some(N), rows) = asks else {
                panic!("{asks:?}");
            };
            assert_eq!(rows.len(), usize::try_from(points).unwrap());
            assert!(rows.iter().all(|(_, count)| *count == properties));
        }
        drop(seen);
        bench.stop().await;
    }
}

/// By ReadProperty a poll takes two requests more: the proof before the values
/// and after them.
#[tokio::test(start_paused = true)]
async fn by_read_property_the_proof_goes_before_and_after() {
    let unit = Unit::new(N).with(|unit| unit.rpm = Rpm::Refuses);
    let bench = Bench::start(vec![unit], Some(N), polls()).await;
    let mut seen = Seen::of(&bench, 3);
    seen.after(25).await;
    assert!(seen.all_live());
    let from = Instant::now();
    seen.after(10).await;
    let asked = bench.asked(from);
    assert_eq!(asked.first(), Some(&Asks::Proof(N)));
    assert_eq!(asked.last(), Some(&Asks::Proof(N)));
    let between = &asked[1..asked.len() - 1];
    assert!(
        between.iter().all(|asks| matches!(asks, Asks::Value(..))),
        "{asked:?}"
    );
    assert!(between.len() >= 3);
    drop(seen);
    bench.stop().await;
}

/// A device read by ReadProperty only loses the answer to the proof after the
/// values, once: that poll gives no value, no point says anything of it, and
/// the next poll gives them again.
#[tokio::test(start_paused = true)]
async fn a_lost_second_proof_costs_the_values_of_one_poll() {
    let unit = Unit::new(N).with(|unit| unit.rpm = Rpm::Refuses);
    let bench = Bench::start(vec![unit], Some(N), polls()).await;
    let mut seen = Seen::of(&bench, 3);
    seen.after(25).await;
    assert!(seen.all_live());
    let polls = |seen: &Seen| seen.leases[0].snapshot().polls;
    let (mut proofs, before) = (0, polls(&seen));
    bench.meets(move |_, asks| {
        proofs += usize::from(asks.proves());
        // The second is the one after the values.
        proofs != 2 || !asks.proves()
    });
    let changed: Vec<u64> = seen.snapshots().iter().map(|said| said.seq).collect();
    seen.after(9).await;
    let since: Vec<u64> = seen.snapshots().iter().map(|said| said.seq).collect();
    assert_eq!(
        bench
            .sent(Instant::now() - Duration::from_secs(9))
            .iter()
            .filter(|went| went.lost)
            .count(),
        1
    );
    assert_eq!((polls(&seen), since), (before, changed), "nothing is told");
    assert!(seen.all_live());
    seen.after(10).await;
    assert_eq!(polls(&seen), before + 1);
    assert!(seen.all_live());
    drop(seen);
    bench.stop().await;
}

/// A device that answers the proof with an error that may pass: the points of
/// that poll that weren't proven yet aren't confirmed, with the last value
/// they had, those before them keep what the poll brought, and the next poll
/// makes all of them live.
#[tokio::test(start_paused = true)]
async fn a_proof_with_no_word_leaves_the_last_value() {
    let bench = Bench::start(both(), Some(N), polls()).await;
    let mut seen = Seen::of(&bench, 9);
    seen.after(25).await;
    assert!(seen.all_live());
    let mut reads = 0;
    bench.meets(move |world: &mut World, asks| {
        reads += usize::from(asks.reads());
        // From the second of the poll's three requests.
        world.unit(N).unclear = (2..=3).contains(&reads);
        true
    });
    seen.after(10).await;
    let live = |said: &Snapshot| said.state == Phase::Live;
    let (proven, unproven): (Vec<_>, Vec<_>) = seen.snapshots().into_iter().partition(live);
    assert_eq!(proven.len(), 3, "the first request's");
    for said in &unproven {
        assert_eq!(said.why, Some(Why::Unconfirmed));
        assert_eq!(said.state, Phase::Unreachable);
        assert_eq!(marks(&said.rows), BTreeSet::from([1]), "its last value");
    }
    bench.meets(|world, _| {
        world.unit(N).unclear = false;
        true
    });
    seen.after(10).await;
    assert!(seen.all_live(), "{:?}", seen.told());
    assert!(
        seen.snapshots()
            .iter()
            .all(|said| said.why == Some(Why::PollOnly))
    );
    assert!(seen.is_clean());
    drop(seen);
    bench.stop().await;
}

/// While another device answers, what a proof with no word or none at all
/// says changes nothing: the points are given up for that one still.
#[tokio::test(start_paused = true)]
async fn given_up_points_stay_so_until_a_proof_holds() {
    let bench = Bench::start(both(), Some(N), polls()).await;
    let mut seen = Seen::of(&bench, 3);
    seen.after(5).await;
    bench.world(|world| world.put(Some(OTHER)));
    seen.after(30).await;
    assert!(seen.all_replaced(Some(OTHER)));
    bench.world(|world| world.unit(OTHER).unclear = true);
    seen.after(200).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    bench.world(|world| world.put(None));
    seen.after(200).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    let from = Instant::now();
    seen.after(300).await;
    let asked = bench.asked(from);
    assert!(asked.iter().all(|asks| *asks == Asks::Proof(N)));
    assert!((4..=6).contains(&asked.len()), "one a wait: {asked:?}");
    bench.world(|world| world.put(Some(N)));
    seen.after(62).await;
    assert!(seen.all_live());
    drop(seen);
    bench.stop().await;
}

/// The requests of a poll are as many as without an instance.
#[tokio::test(start_paused = true)]
async fn a_poll_takes_as_many_requests_as_without_an_instance() {
    for points in [3, 20, 40] {
        let bench = Bench::start(both(), Some(N), polls()).await;
        let mut seen = Seen::of(&bench, points);
        seen.after(25).await;
        let with = in_one_poll(&bench, &mut seen).await;
        drop(seen);
        after(1).await;
        let inputs = 1..=points;
        let object = |input| super::super::test_lab::ai(input);
        let bare = inputs.map(|input| super::bench::point_of(None, object(input)));
        let leases = bare.map(|point| bench.hub.watch(point).unwrap()).collect();
        let mut seen = Seen::new(leases);
        seen.after(25).await;
        assert_eq!(in_one_poll(&bench, &mut seen).await, with);
        drop(seen);
        bench.stop().await;
    }
}
