//! The points whose request is split (#3188): a device may answer each of
//! some points alone, and never all of them in one request, though it
//! answers other requests of that size. Its answer may be what is too large:
//! that says nothing of the size of a request, but something of these points.
//!
//! **Two misses in a row.** When the same points go unanswered together
//! twice, with no answer to them in the polls between, and each of them
//! answers alone each time ([`Found::missed`]), they are asked in two halves
//! from the next poll on. A half goes the same way, down to one point, which
//! is then read property by property. So the polls cost no request budget
//! any more, but one request more for each split; or, for a point read by
//! itself, one for each property.
//!
//! **One miss, one consequence.** A miss counts for the size of the
//! device's requests too, and that comes first: it is the client's to know,
//! for the address ([`Client::batch_missed`]). Only one that made no new limit there counts
//! here, so the two never act on the same miss: a device that drops by size
//! has its requests halved once for each two misses, and no points split.
//! Where a batch is dropped beside others of its size, that memory never
//! makes a limit: each batch answered that is as large clears the address's
//! count. Those are the misses that split it here.
//!
//! **The same points** are the same set, whatever their order, each read
//! for the same properties. A subscribed point's check read rides only in
//! some polls, so beside polled points it doesn't count: two requests for
//! the same polled points and other checks are the same. If both had checks,
//! it is those that are asked apart first. At most one miss is kept of any
//! point, so there is never more to keep than there are points.
//!
//! A split belongs to this watch and ends when one of its points leaves the
//! polls, by being removed or moved, silent, or subscribed and not checked,
//! or is read for other properties. A point that only starts again stays one
//! of them, and one added to the watch isn't one: it is asked with the
//! points of no split.
//!
//! **After an hour** ([`REMEMBERED_FOR`]) all points of a split are asked
//! together once more, in the gap after a poll, as the test of a size is
//! ([`alone`](super::alone)): so a device that ignores that request still
//! delays no point and changes no state. Answered, they go together again,
//! and unanswered, the split stands for another hour.
//!
//! [`Found::missed`]: crate::client::batch::isolate::Found::missed
//! [`Client::batch_missed`]: crate::client::Client::batch_missed

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::jobs::{self, IDENTITY_ROW, Polled};
use super::alone::Tested;
use super::{Device, Job, Mode, Row};
use crate::client::REMEMBERED_FOR;
use crate::client::batch::{Asked, BatchRow, Cut};

/// A point asked for with others: its process, and the properties it is read
/// for.
type Point = (u32, Vec<Asked>);

/// Points asked together.
#[derive(Debug, Clone)]
pub(super) struct Together {
    /// The polled points and then the checks, each by process.
    points: Vec<Point>,
    /// How many are polled.
    polled: usize,
}

impl Together {
    fn new(mut polled: Vec<Point>, mut checks: Vec<Point>) -> Self {
        polled.sort_unstable_by_key(|(process, _)| *process);
        checks.sort_unstable_by_key(|(process, _)| *process);
        let count = polled.len();
        polled.append(&mut checks);
        Self {
            points: polled,
            polled: count,
        }
    }

    fn processes(&self) -> impl Iterator<Item = u32> {
        self.points.iter().map(|(process, _)| *process)
    }

    fn has(&self, process: u32) -> bool {
        self.processes().any(|other| other == process)
    }

    fn within(&self, other: &Self) -> bool {
        self.processes().all(|process| other.has(process))
    }

    /// Whether they are the points of `other`: the polled ones, if both have
    /// any.
    fn same(&self, other: &Self) -> bool {
        let (polled, others) = (&self.points[..self.polled], &other.points[..other.polled]);
        polled == others && (self.polled > 0 || self.points == other.points)
    }

    /// Whether no check is among them.
    fn is_polled(&self) -> bool {
        self.polled == self.points.len()
    }

    /// Where the second half starts: the checks, beside polled points.
    fn middle(&self) -> usize {
        match self.polled {
            0 => self.points.len() / 2,
            polled if self.is_polled() => polled / 2,
            polled => polled,
        }
    }
}

/// What a scheduler knows of the points its device never answers together.
#[derive(Debug, Default)]
pub(super) struct Splits {
    /// Those left unanswered together when they were last asked so, once. No
    /// point is in two.
    missed: Vec<Together>,
    /// Those asked in two halves. Of two that share a point one holds the
    /// other: a half that was split too.
    halved: Vec<Halved>,
}

/// Points asked in two halves.
#[derive(Debug)]
struct Halved {
    points: Together,
    /// They are asked together again then.
    until: Instant,
}

/// The points of one half of one split: which, and whether it is the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Half {
    split: usize,
    second: bool,
    /// It is one point, the only one of its split.
    single: bool,
}

impl Splits {
    /// `points` went unanswered together at `now`, though each answered
    /// alone, and that made no limit for the address. Whether they are asked
    /// in halves from here.
    fn missed(&mut self, points: Together, now: Instant) -> bool {
        let before = self.missed.iter().find(|other| other.same(&points));
        // The polled ones by themselves, if one of the two was for those.
        let halved = before.map(|before| match before.is_polled() {
            true => before.clone(),
            false => points.clone(),
        });
        let apart = |other: &Together| !other.processes().any(|process| points.has(process));
        self.missed.retain(apart);
        let Some(halved) = halved else {
            self.missed.push(points);
            return false;
        };
        self.halved.push(Halved {
            points: halved,
            until: now + REMEMBERED_FOR,
        });
        true
    }

    /// The device answered the polls' requests for the points `read`: none
    /// of those missed counts any more whose points all are among them.
    fn answered(&mut self, read: &[u32]) {
        let missed = |points: &Together| !points.processes().all(|one| read.contains(&one));
        self.missed.retain(missed);
    }

    /// The device answered one request for all of `points`: they, and any
    /// of them, go together.
    fn joined(&mut self, points: &Together) {
        self.missed.retain(|other| !other.within(points));
        self.halved.retain(|split| !split.points.within(points));
    }

    /// The half the point of `process` is asked with: that of the smallest
    /// split that holds it.
    fn half(&self, process: u32) -> Option<Half> {
        let halves = self
            .halved
            .iter()
            .enumerate()
            .filter_map(|(split, halved)| {
                let points = &halved.points;
                let count = points.points.len();
                let half = Half {
                    split,
                    second: points.processes().position(|other| other == process)?
                        >= points.middle(),
                    single: count == 1,
                };
                Some((count, half))
            });
        let smallest = halves.min_by_key(|(count, _)| *count);
        smallest.map(|(_, half)| half)
    }

    /// Order `due`, the rows of one read, by the requests they go in, and
    /// cut it where one ends: the points of no split in their order, then
    /// each half, but before them one with a point the last poll didn't come
    /// to, which is `first`.
    fn order(&self, due: &mut [BatchRow<u32>], first: impl Fn(u32) -> bool) {
        let firsts: Vec<Half> = due
            .iter()
            .filter(|row| first(row.key))
            .filter_map(|row| self.half(row.key))
            .collect();
        due.sort_by_cached_key(|row| match self.half(row.key) {
            None => (1, None),
            Some(half) if firsts.contains(&half) => (0, Some(half)),
            half => (2, half),
        });
        let mut before = due.first().and_then(|row| self.half(row.key));
        for row in due {
            let half = self.half(row.key);
            row.cut = match half {
                Some(half) if half.single => Cut::Apart,
                _ if half != before => Cut::Before,
                _ => Cut::No,
            };
            before = half;
        }
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// What the point of `row` is read for in a poll.
    fn read_for(&self, row: &Row) -> Vec<Asked> {
        let shared = &row.shared;
        let reads = &self.inner.options.reads;
        let read = jobs::poll_row(reads, shared.process, &shared.point, None);
        row.alone.heard(read).wanted
    }

    /// End what is known of points of which one left the polls, or is read
    /// for other properties.
    fn points_changed(&mut self) {
        if self.splits.missed.is_empty() && self.splits.halved.is_empty() {
            return;
        }
        let mut splits = std::mem::take(&mut self.splits);
        let checks = self.inner.options.check_every.is_some();
        let stays = |row: &Row| match row.mode {
            _ if row.removing || row.alone.is_silent() => false,
            Mode::Queued | Mode::Starting | Mode::Polled => true,
            Mode::Cov(..) => checks || row.cut_off(),
            Mode::Waiting | Mode::Held | Mode::Gone => false,
        };
        let same = |points: &Together| {
            points.points.iter().all(|(process, wanted)| {
                let row = self.rows.get(process).filter(|row| stays(row));
                row.is_some_and(|row| self.read_for(row) == *wanted)
            })
        };
        splits.missed.retain(same);
        splits.halved.retain(|split| same(&split.points));
        self.splits = splits;
    }

    /// Order and cut `due`, the rows of one read, as [`Splits::order`] has
    /// it.
    pub(super) fn split(&mut self, due: &mut [BatchRow<u32>]) {
        self.points_changed();
        if self.splits.halved.is_empty() {
            return;
        }
        let first = |process| {
            let row = self.rows.get(&process);
            row.is_some_and(|row| row.alone.first)
        };
        self.splits.order(due, first);
    }

    /// Take in what `polled` says of the points asked together.
    pub(super) fn asked_together(&mut self, polled: &Polled) {
        let Some(found) = &polled.found else {
            if !self.splits.missed.is_empty() {
                let read: Vec<u32> = polled.rows.iter().map(|(process, _)| *process).collect();
                self.splits.answered(&read);
            }
            return;
        };
        self.splits.answered(&found.before);
        if found.missed.is_none() {
            return;
        }
        let (mut polled, mut checks) = (Vec::new(), Vec::new());
        for process in found.asked.0.iter().filter(|key| **key != IDENTITY_ROW) {
            // One given up meanwhile: they aren't the same any more.
            let Some(row) = self.rows.get(process) else {
                return;
            };
            let point = (*process, self.read_for(row));
            match row.mode {
                Mode::Cov(..) => checks.push(point),
                _ => polled.push(point),
            }
        }
        let count = polled.len() + checks.len();
        let points = Together::new(polled, checks);
        if self.splits.missed(points, Instant::now()) {
            tracing::info!(
                "device at {}: a request for {count} of its points goes unanswered, though each \
                 is answered alone; asking for them in two",
                self.address
            );
        }
    }

    /// The test of the split due longest `at` then, if any is and its points
    /// are all read: one request for all of them.
    pub(super) fn split_job(&mut self, at: Instant) -> Option<Job> {
        self.points_changed();
        if self.inner.client.refused_rpm(&self.address) {
            return None;
        }
        let read = |process: u32| {
            self.rows.get(&process).is_some_and(|row| {
                matches!(row.mode, Mode::Polled | Mode::Cov(..)) && row.alone.joins()
            })
        };
        let due = self
            .splits
            .halved
            .iter_mut()
            .filter(|split| split.until <= at && split.points.processes().all(read));
        let split = due.min_by_key(|split| split.until)?;
        split.until = at + REMEMBERED_FOR;
        let points = split.points.clone();
        let reads = &self.inner.options.reads;
        let rows = points.processes().filter_map(|process| {
            let row = self.rows.get(&process)?;
            let read = jobs::poll_row(reads, process, &row.shared.point, None);
            Some(row.alone.heard(read))
        });
        let rows = rows.collect();
        Some(self.test_job(Tested::Split(points), rows, at))
    }

    /// The device answered the test of the split of `points`, a request for
    /// all of them: they go together again.
    pub(super) fn split_over(&mut self, points: &Together) {
        let size = points.points.iter().map(|(_, wanted)| wanted.len()).sum();
        self.inner.client.batch_answered(&self.address, size);
        self.splits.joined(points);
        tracing::info!(
            "device at {} answers a request for {} of its points again",
            self.address,
            points.points.len()
        );
    }
}

#[cfg(test)]
#[path = "splits_tests.rs"]
mod tests;
