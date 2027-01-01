//! Points that name their device's instance with its address (#3234): no
//! value of another device is ever theirs, whatever way it comes, and the
//! right one is taken whatever is remembered of the address.
//!
//! [`bench`] plays the devices. Every value it gives names the one that gave
//! it, and [`Seen`] looks at every sample and every state for one of
//! another's.

use std::collections::BTreeSet;
use std::time::Duration;

use tokio::time::Instant;

use super::Why;
use super::hub::{Lease, Phase, Snapshot, WatchOptions};
use super::sample::Samples;

mod again;
mod bench;
mod beside;
mod foreign;
mod holds;
mod in_turn;
mod left;
mod named;
mod polled;
mod random;
mod renewals;
mod replaced;
mod restarted;
mod silence;
mod subscribed;
mod times;
mod unproven;
mod waiting;
mod ways_out;

use bench::{Asks, Bench, N, OTHER, Unit, Went, after, is_live, is_replaced, marks};

/// Leases, and all that their points were told.
struct Seen {
    leases: Vec<Lease>,
    samples: Vec<Samples>,
    /// The units whose values were seen, by mark: the right one's is 1.
    marks: BTreeSet<u32>,
}

impl Seen {
    /// Watch AI 1 to `inputs` of device [`N`] from here.
    fn of(bench: &Bench, inputs: u32) -> Self {
        Self::new(bench.watch(inputs))
    }

    fn new(leases: Vec<Lease>) -> Self {
        let samples = leases.iter().map(Lease::samples).collect();
        Self {
            leases,
            samples,
            marks: BTreeSet::new(),
        }
    }

    fn look(&mut self) {
        for samples in &mut self.samples {
            while let Some(sample) = samples.try_next() {
                self.marks
                    .extend(sample.values.iter().flat_map(|rows| marks(rows)));
            }
            assert_eq!(samples.dropped(), 0, "every sample is seen");
        }
        for lease in &self.leases {
            self.marks.extend(marks(&lease.snapshot().rows));
        }
    }

    /// Let `seconds` go by, looking at every state on the way.
    async fn after(&mut self, seconds: u64) {
        for _ in 0..seconds * 4 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            self.look();
        }
    }

    /// Nothing but the right device's was ever seen.
    fn is_clean(&mut self) -> bool {
        self.look();
        self.marks.iter().all(|mark| *mark == 1)
    }

    fn snapshots(&self) -> Vec<Snapshot> {
        self.leases.iter().map(Lease::snapshot).collect()
    }

    fn all_live(&self) -> bool {
        self.leases.iter().all(is_live)
    }

    fn all_replaced(&self, found: Option<u32>) -> bool {
        let snapshots = self.snapshots();
        snapshots
            .iter()
            .all(|snapshot| is_replaced(snapshot, found))
    }

    /// How each point stands, for a failed assertion.
    fn told(&self) -> Vec<(Phase, Option<Why>)> {
        let snapshots = self.snapshots().into_iter();
        snapshots.map(|said| (said.state, said.why)).collect()
    }
}

/// Every point is only polled.
fn polls() -> WatchOptions {
    WatchOptions {
        subscribe: false,
        ..options()
    }
}

/// The defaults, but that every sample is kept.
fn options() -> WatchOptions {
    WatchOptions {
        samples: 1024,
        max_points: 4096,
        ..WatchOptions::default()
    }
}

/// The right device, and another.
fn both() -> Vec<Unit> {
    vec![Unit::new(N), Unit::new(OTHER)]
}

/// Whether each request asks for a value only with the proof in front, by
/// ReadPropertyMultiple.
fn all_proven(asked: &[Asks]) -> bool {
    let mut batches = asked.iter();
    batches.all(|asks| match asks {
        Asks::Batch(proof, _) => *proof == Some(N),
        Asks::Wildcard => false,
        _ => true,
    })
}
