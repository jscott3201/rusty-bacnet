//! More silent instances at one address on the local link than their waits
//! have room for: one's probe takes 6 s and the longest wait a minute, so from
//! about ten on one is due at any time. Each has its turn, the one that waits
//! longest first ([`Turn`](super::super::slot::Turn)).

use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;

use super::super::test_lab::oid;
use super::beside::{
    HOUR, LONGEST, ORDINARY, SILENT, TIMEOUT, gaps, gateway, is_for_another, longest, probes, site,
};
use super::*;

/// How long a probe has the turn: one timeout, and then the next one's
/// scheduler looks at its next tick.
const TURN: Duration = Duration::from_millis(6250);
/// The same of one with all four attempts.
const LONG_TURN: Duration = Duration::from_millis(24_250);

/// `silent` instances whose points came at the same instant, all silent since
/// half an hour, beside one that answers.
async fn row(silent: u32) -> (Bench, Seen, Vec<Lease>) {
    let bench = gateway(site(false)).await;
    let mut seen = Seen::of(&bench, 3);
    let others = (SILENT..SILENT + silent).map(|one| bench.watch_of(Some(one), 1).remove(0));
    let others: Vec<_> = others.collect();
    seen.after(15).await;
    assert!(seen.all_live() && others.iter().all(is_live));
    bench.meets(|_, asks| !is_for_another(asks));
    seen.after(HOUR / 2).await;
    assert!(!others.iter().any(is_live));
    (bench, seen, others)
}

/// Those that `answer` do so again, and the others are silent still.
pub(super) fn answer(bench: &Bench, answer: BTreeSet<u32>) {
    bench.meets(move |_, asks| match asks {
        Asks::Proof(one) | Asks::Batch(Some(one), _) => *one == N || answer.contains(one),
        _ => true,
    });
}

/// Every one has as many probes as any other, and one of them an hour with
/// all attempts. The one that answers is polled between them.
#[tokio::test(start_paused = true)]
async fn each_silent_instance_has_its_turn() {
    for silent in [12, 19] {
        let (bench, mut seen, others) = row(silent).await;
        let from = Instant::now();
        seen.after(2 * HOUR).await;
        assert!(seen.all_live() && seen.is_clean());
        let sent = bench.sent(from);
        let mut counts = Vec::new();
        let mut apart = Vec::new();
        for one in SILENT..SILENT + silent {
            let probes = probes(&sent, one);
            counts.push(probes.len());
            let two = probes.windows(2).map(|two| two[1].0 - two[0].0);
            apart.push(two.max().unwrap_or_else(|| panic!("{one}: {probes:?}")));
            let long = longest(&probes, from);
            assert_eq!(long.len(), 2, "{one}: {long:?}");
            assert!(long[1] - long[0] >= HOUR, "{one}: {long:?}");
        }
        // One is always out. So each has a turn in every round of them all,
        // but for the time the two long ones of each take more.
        let longer = (LONG_TURN - TURN) * 2 * silent;
        let rounds =
            (Duration::from_secs(2 * HOUR) - longer).as_millis() / (TURN * silent).as_millis();
        let (least, most) = (counts.iter().min().unwrap(), counts.iter().max().unwrap());
        assert!(*least as u128 >= rounds, "{silent}: {counts:?}");
        assert!(most - least <= 1, "{silent}: {counts:?}");
        // At the longest it is the round in which each has its long one.
        let longest = LONG_TURN * silent;
        assert!(apart.iter().all(|apart| *apart <= longest), "{apart:?}");
        let gaps = gaps(&sent);
        assert!(gaps.iter().all(|gap| *gap <= LONGEST), "{gaps:?}");
        let long = gaps.iter().filter(|gap| **gap > ORDINARY).count();
        assert!(long <= 2 * others.len(), "{gaps:?}");
        drop((seen, others));
        bench.stop().await;
    }
}

/// One that answers again is found in its next turn: that is after each of
/// the others has had one, and the probe of its own that was out already.
#[tokio::test(start_paused = true)]
async fn one_that_answers_again_is_found_in_its_turn() {
    let (bench, mut seen, others) = row(19).await;
    let mut back = BTreeSet::new();
    for (later, one) in [(0, 0), (7, 18), (31, 9), (50, 5)] {
        seen.after(later).await;
        back.insert(SILENT + one);
        answer(&bench, back.clone());
        let from = Instant::now();
        while !is_live(&others[one as usize]) {
            seen.after(1).await;
            assert!(from.elapsed() < TURN * 20, "{one}");
        }
    }
    assert!(seen.all_live());
    drop((seen, others));
    bench.stop().await;
}

/// A notification for the point of `lease` names its device, `of`.
pub(super) fn notifies(bench: &Bench, lease: &Lease, of: u32) {
    sends(bench, (lease.shared.process, lease.point().object), of);
}

/// Device `of` sends a notification of `object` for `process`.
fn sends(bench: &Bench, (process, object): (u32, ObjectIdentifier), of: u32) {
    bench.world(|world| {
        world.unit(N).sender = of;
        world.note(0, process, object);
        world.unit(N).sender = N;
    });
    bench.notify();
}

/// How a device says that it is back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Says {
    /// By the notice of a restart or an I-Am, which end the wait before its
    /// next probe too.
    Restarts,
    Announces,
    Notifies,
}

/// One that says it is back is asked before those that say nothing, though
/// its last probe went after all of theirs.
#[tokio::test(start_paused = true)]
async fn one_that_says_it_is_back_is_asked_first() {
    let (bench, mut seen, others) = row(19).await;
    let mut back = BTreeSet::new();
    for (one, says) in [
        (7, Says::Restarts),
        (3, Says::Announces),
        (11, Says::Notifies),
    ] {
        let of = SILENT + one;
        // Its probe just went, and is lost.
        let asked = bench.count(Instant::now(), |_| true);
        let from = Instant::now();
        while bench.count(from, |asks| *asks == Asks::Proof(of)) == asked {
            seen.after(1).await;
            assert!(from.elapsed() < TURN * 20);
        }
        seen.after(TIMEOUT.as_secs()).await;
        back.insert(of);
        answer(&bench, back.clone());
        let lease = &others[one as usize];
        let from = Instant::now();
        let most = match says {
            Says::Restarts => {
                sends(&bench, (0, oid(ObjectType::DEVICE, of)), of);
                TURN
            }
            Says::Announces => {
                bench.announce(of);
                TURN
            }
            Says::Notifies => {
                notifies(&bench, lease, of);
                Duration::from_secs(60) + TURN
            }
        };
        let probed = |bench: &Bench| bench.count(from, |asks| *asks == Asks::Proof(of)) > 0;
        while !probed(&bench) {
            seen.after(1).await;
            assert!(from.elapsed() < most + Duration::from_secs(1), "{says:?}");
        }
        seen.after(1).await;
        assert!(is_live(lease), "{says:?}: {:?}", lease.snapshot());
    }
    drop((seen, others));
    bench.stop().await;
}

/// Those that say so again and again and answer nothing don't keep the others
/// from their turns.
#[tokio::test(start_paused = true)]
async fn those_that_say_they_are_back_starve_nobody() {
    const SAY: u32 = 13;
    let (bench, mut seen, others) = row(16).await;
    let from = Instant::now();
    for second in 0..u32::try_from(2 * HOUR).unwrap() {
        bench.announce(SILENT + second % SAY);
        seen.after(1).await;
    }
    let sent = bench.sent(from);
    let count = |one| probes(&sent, one).len();
    let counts: Vec<usize> = (SILENT..SILENT + 16).map(count).collect();
    let (say, quiet) = counts.split_at(SAY as usize);
    // One is always out, but for the time the two long ones of each take more.
    // Those that say so have a turn in each round of them all, and the quiet
    // ones one in a wait of a minute, the ten that the others are ahead, and a
    // round.
    let time = Duration::from_secs(2 * HOUR) - (LONG_TURN - TURN) * 2 * 16;
    let times = |apart: Duration| (time.as_millis() / apart.as_millis()) as usize;
    let round = TURN * 16;
    assert!(say.iter().all(|count| *count >= times(round)), "{counts:?}");
    let apart = Duration::from_secs(60 + 600) + round;
    assert!(
        quiet.iter().all(|count| *count >= times(apart)),
        "{counts:?}"
    );
    assert!(seen.all_live());
    drop((seen, others));
    bench.stop().await;
}
