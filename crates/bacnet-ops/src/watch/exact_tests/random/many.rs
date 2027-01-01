//! Up to nineteen instances at one address on the local link, beside one that
//! answers always (#3234). In each phase some answer and the others are
//! silent. Any of them may say that it is back, whether it is or not, and any
//! point may be let go and watched again.
//!
//! | It holds each hub to this |
//! |---|
//! | At the end of a phase the points of those that answer are live, and the others' are unreachable. |
//! | Until then each silent one was probed, in the time that all may go before it. |

use super::super::beside::{SILENT, gateway, site};
use super::super::in_turn::{answer, notifies};
use super::*;

/// The seeds of the runs in CI.
const SEEDS: Range<u64> = 0..12;

/// The last phase of a run.
const LAST: usize = 3;

const STREAM: u64 = 0x3A17_0000_0000;

/// The longest that a silent one waits for its probe, in seconds: ten minutes
/// for those that say they are back, and then one probe with all attempts of
/// each other one.
const TURNS: u64 = 600 + 19 * 25;

/// How long a phase is: until all that fall silent did, each with its last
/// poll, and then that.
const PHASE: u64 = 19 * 25 + TURNS;

async fn run((seed, last): Run) {
    let mut rng = Rng::new(seed, STREAM);
    let all = SILENT..SILENT + 10 + u32::try_from(rng.below(10)).unwrap();
    let bench = gateway(site(false)).await;
    let mut seen = Seen::of(&bench, 2);
    let watch = |one| bench.watch_of(Some(one), 1).remove(0);
    let mut watched = BTreeMap::new();
    let together = rng.chance(50);
    for one in all.clone() {
        watched.insert(one, (watch(one), Instant::now()));
        if !together {
            tokio::time::sleep(Duration::from_millis(rng.below(400) as u64)).await;
        }
    }
    let any = |rng: &mut Rng| SILENT + u32::try_from(rng.below(all.len())).unwrap();
    for phase in 0..=last {
        let some = [0, 10, 50][rng.below(3)];
        let answers: BTreeSet<u32> = all.clone().filter(|_| rng.chance(some)).collect();
        answer(&bench, answers.clone());
        let what = format!("seed {seed}, phase {phase}, {all:?}: {answers:?} answer");
        let (says, goes) = ([0, 5, 50][rng.below(3)], [0, 0, 2][rng.below(3)]);
        let begun = Instant::now();
        for _ in 0..PHASE {
            after(1).await;
            if rng.chance(says) {
                let one = any(&mut rng);
                match watched.get(&one) {
                    Some((lease, _)) if rng.chance(50) => notifies(&bench, lease, one),
                    _ => bench.announce(one),
                }
            }
            if begun.elapsed() < Duration::from_secs(PHASE - TURNS) && rng.chance(goes) {
                let one = any(&mut rng);
                if watched.remove(&one).is_none() {
                    watched.insert(one, (watch(one), Instant::now()));
                }
            }
        }
        let from = Instant::now() - Duration::from_secs(TURNS);
        for (one, (lease, since)) in &watched {
            let what = format!("{what}: {one}, watched {:?}", since.elapsed());
            let said = lease.snapshot();
            assert_eq!(is_live(lease), answers.contains(one), "{what}: {said:?}");
            let probed = bench.count(from, |asks| *asks == Asks::Proof(*one));
            assert!(answers.contains(one) || probed > 0, "{what}: {said:?}");
        }
        assert!(seen.all_live() && seen.is_clean(), "{what}");
        bench.world(|world| world.sent.clear());
    }
    drop((seen, watched));
    bench.stop().await;
}

/// Each sixth run from the one of number `first`, to share the time.
fn many_are_watched(first: usize) {
    passes(runs(&[], SEEDS, LAST).skip(first).step_by(6), run);
}

#[test]
fn many_instances_are_silent_at_random_1() {
    many_are_watched(0);
}

#[test]
fn many_instances_are_silent_at_random_2() {
    many_are_watched(1);
}

#[test]
fn many_instances_are_silent_at_random_3() {
    many_are_watched(2);
}

#[test]
fn many_instances_are_silent_at_random_4() {
    many_are_watched(3);
}

#[test]
fn many_instances_are_silent_at_random_5() {
    many_are_watched(4);
}

#[test]
fn many_instances_are_silent_at_random_6() {
    many_are_watched(5);
}
