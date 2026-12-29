//! The time of a value is that of the answer it came with, however long the
//! proof takes that follows.

use super::super::hub::Reads;
use super::super::sample::{Sample, Via};
use super::bench::{Rpm, World};
use super::*;

/// How long an answer with a value takes, and one with the proof alone.
const VALUE: Duration = Duration::from_millis(100);
const PROOF: Duration = Duration::from_millis(900);

fn slow_proofs(world: &mut World, asks: &Asks) -> bool {
    world.turn.late = if asks.proves() { PROOF } else { VALUE };
    true
}

fn values(options: WatchOptions) -> WatchOptions {
    WatchOptions {
        reads: Reads::value(),
        ..options
    }
}

/// The next sample of each point.
fn samples(samples: &mut [Samples]) -> Vec<Option<Sample>> {
    samples.iter_mut().map(Samples::try_next).collect()
}

/// The samples of a poll have one time, that of its last value: the same for
/// points that name the instance as for those of the address alone. By
/// ReadProperty the first of six has it 500 ms after its own answer, and by
/// ReadPropertyMultiple each its own.
#[tokio::test(start_paused = true)]
async fn a_poll_has_the_time_of_its_last_value() {
    for rpm in [Rpm::Refuses, Rpm::Takes] {
        for instance in [Some(N), None] {
            let unit = Unit::new(N).with(|unit| unit.rpm = rpm);
            let bench = Bench::start(vec![unit], Some(N), values(polls())).await;
            let leases = bench.watch_of(instance, 6);
            let mut seen: Vec<_> = leases.iter().map(Lease::samples).collect();
            after(25).await;
            bench.meets(slow_proofs);
            while samples(&mut seen).iter().any(Option::is_some) {}
            let from = Instant::now();
            after(11).await;
            let answers = bench.answers(from);
            let late = samples(&mut seen)
                .into_iter()
                .zip(1..)
                .map(|(sample, input)| {
                    let sample = sample.expect("polled once");
                    assert_eq!(sample.via, Via::Poll);
                    let its = answers.iter().find(|(inputs, _)| inputs.contains(&input));
                    (sample.at - its.unwrap().1).as_millis()
                });
            let late: Vec<_> = late.collect();
            let expected: &[u128] = match rpm {
                Rpm::Takes => &[0; 6],
                _ => &[500, 400, 300, 200, 100, 0],
            };
            assert_eq!(late, expected, "{rpm:?} {instance:?}");
            let last = answers.last().unwrap().1;
            assert!(
                leases
                    .iter()
                    .all(|lease| lease.snapshot().updated == Some(last))
            );
            drop((seen, leases));
            bench.stop().await;
        }
    }
}

/// So has a first read, that of a point whose neighbour is silent and which
/// is asked alone for that, and a check read of a subscribed one. The point is
/// as old as that says, but for what a notification says since.
#[tokio::test(start_paused = true)]
async fn any_read_has_the_time_of_its_last_value() {
    let every = Duration::from_secs(10);
    for (subscribe, check_every) in [(false, None), (true, Some(every))] {
        for rpm in [Rpm::Refuses, Rpm::Takes] {
            let unit = Unit::new(N).with(|unit| (unit.rpm, unit.steady) = (rpm, true));
            let options = WatchOptions {
                subscribe,
                check_every,
                ..values(options())
            };
            let bench = Bench::start(vec![unit], Some(N), options).await;
            bench.meets(slow_proofs);
            let from = Instant::now();
            let leases = bench.watch(4);
            let mut seen: Vec<_> = leases.iter().map(Lease::samples).collect();
            let mut read = BTreeSet::new();
            for tick in 0..1200 {
                if tick == 600 {
                    bench.world(|world| world.unit(N).silent = [2].into());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                for (sample, lease) in samples(&mut seen).into_iter().zip(&leases) {
                    let Some(sample) = sample.filter(|sample| sample.values.is_ok()) else {
                        continue;
                    };
                    if sample.via == Via::Notification {
                        continue;
                    }
                    let what = format!("{rpm:?} {tick}: {sample:?}");
                    let answers = bench.answers(from);
                    assert!(answers.iter().any(|(_, at)| *at == sample.at), "{what}");
                    let updated = lease.snapshot().updated.unwrap();
                    let notified = subscribe && sample.via == Via::First;
                    assert!(updated == sample.at || notified, "{what}: {updated:?}");
                    read.insert((tick >= 600, format!("{:?}", sample.via)));
                }
            }
            let via = if subscribe { "Check" } else { "Poll" };
            let expected = [(false, via), (false, "First"), (true, via)];
            let expected = expected.map(|(silent, via)| (silent, via.to_string()));
            assert!(read.is_superset(&BTreeSet::from(expected)), "{read:?}");
            drop((seen, leases));
            bench.stop().await;
        }
    }
}
