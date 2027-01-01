//! The points whose request is split (#3188): a device may answer each of
//! some points alone, and never all of them in one request, though it
//! answers other requests of that size. Its answer may be what is too large:
//! that says nothing of the size of a request, but something of these points.
//!
//! **Two misses in a row.** When the same points go unanswered together
//! twice, not answered in one request in between, and each of them answers
//! alone each time ([`Found::missed`]), they are asked in two halves from the
//! next poll on. So the polls cost no request budget any more, but one
//! request more for each split, or two in a poll where the checks of two
//! groups (below) come to ride together.
//!
//! **One miss of a half** is enough to halve that too, as the fault is known
//! to be in there, down to one point, which is then read property by
//! property, a request for each. So one point at fault among 16 costs six
//! late polls. It is seven for one of 9 to 15 checks beside polled points: the
//! first split parts those from the checks, and to part these too at once
//! would cost each poll two requests more
//! (`a_check_never_answered_with_others_is_found_in_a_few_polls_of_its_group`
//! has both). A half lost by chance costs a request more a poll for an hour.
//!
//! **A request that asked for the time** of the device's restart too
//! ([`asked`](super::restarts)) is no miss, as the time may be why. That is one
//! late poll more, or two if the device gave the time in a poll before.
//!
//! **How long a miss is known.** The second may come as late as the points
//! are asked together again. So the first is kept for an hour, or for
//! [`check_every`], two poll intervals and the time of one request with its
//! retries, if that is longer: check reads due once an hour ride in a poll
//! that goes up to an interval later.
//!
//! **After the first miss they go last**, in a request of their own, until
//! they are answered or split. What is lost first in a poll says nothing of
//! the requests after it, as those are then read a row at a time. So
//! another as large goes before, and tells whether the size may be why.
//!
//! **One miss, one consequence.** A miss counts for the size of the
//! device's requests too, and that comes first: it is the client's to know,
//! for the address ([`Client::batch_missed`]). Only one that made no new
//! limit there counts here, so the two never act on the same miss: a device
//! that drops by size has its requests halved once for each two misses, and
//! no points split. Where a batch is dropped beside others of its size, that
//! memory makes no limit: each batch answered that is as large clears the
//! address's count. Those are the misses that split it here.
//!
//! **The points whose misses made a limit** are kept here for its test, an
//! hour later: that asks for them, as another request may be answered
//! though theirs never is, and the polls would lose it again each hour. The
//! limit goes once all that made it are answered. Two requests that are
//! both always dropped, with none as large between them, make one too. Where
//! the limit ends otherwise, by the test of another hub or as the client
//! forgets the address's sizes, those misses are over with it.
//!
//! **The same points** are the same set, whatever their order, each read
//! for the same properties. A subscribed point's check read rides only in
//! some polls, so beside polled points it doesn't count: two requests for
//! the same polled points and other checks are the same. If both had checks,
//! it is those that are asked apart first. So after a miss with checks, the
//! checks due ride with those polled points.
//!
//! **Checks ride in groups**: those of points subscribed at one time ride in
//! the same polls. A request may be dropped with one group only, and be
//! answered with the others in the polls between. So an answer to the polled
//! points with other checks doesn't end a miss, nor one with some of its own,
//! as one of a group says nothing of them all; it takes one to all of its
//! points. But after such an answer the next miss counts only if it shares a
//! check with the first: with two groups they are two single losses. Each is
//! kept then, as both groups may be at fault, with others between them that
//! aren't. In doubt a miss stands: a needless split costs a request or two
//! more a poll for an hour, and a fault that is never found a request budget
//! again and again. A split of the polled points from the checks of one
//! group parts them from every other's too: they go by themselves.
//!
//! So of any point one miss is kept, or of a polled one several for the same
//! polled points, each with checks of its own; beside those that made a
//! limit. There is little more to keep than there are points.
//!
//! A split belongs to this watch and ends when one of its points leaves the
//! polls, by being removed or moved, silent, or subscribed and not checked
//! (nor within the hour for a call, [`again`](super::again)), or is read for
//! other properties; and so does what is known of a miss. A point
//! that only starts again stays one of them, and one added to the watch isn't
//! one: it is asked with the points of no split.
//!
//! **After an hour** ([`REMEMBERED_FOR`]) all points of a split are asked
//! together once more, in the gap after a poll, as the test of a size is
//! ([`alone`](super::alone)): so a device that ignores that request still
//! delays no point and changes no state. Answered, they go together again,
//! and unanswered, the split stands for another hour.
//!
//! [`Found::missed`]: crate::client::batch::isolate::Found::missed
//! [`Client::batch_missed`]: crate::client::Client::batch_missed
//! [`check_every`]: super::super::hub::WatchOptions::check_every

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::jobs::time::TIME_ROW;
use super::super::jobs::{self, IDENTITY_ROW, Polled};
use super::alone::Tested;
use super::{Device, Job, Mode, Row};
use crate::client::batch::{Asked, BatchRow, Cut, largest};
use crate::client::{REMEMBERED_FOR, Tester};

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

    /// The polled points, or the checks where none is polled.
    fn core(&self) -> &[Point] {
        match self.polled {
            0 => &self.points,
            polled => &self.points[..polled],
        }
    }

    /// Whether `other` has a check of theirs.
    fn shares_check(&self, other: &Self) -> bool {
        let mut checks = self.points[self.polled..].iter();
        checks.any(|check| other.points[other.polled..].contains(check))
    }

    fn has(&self, process: u32) -> bool {
        self.processes().any(|other| other == process)
    }

    fn within(&self, other: &Self) -> bool {
        self.processes().all(|process| other.has(process))
    }

    /// Whether they share no point with `other`.
    fn apart(&self, other: &Self) -> bool {
        !self.processes().any(|process| other.has(process))
    }

    /// Whether a miss of theirs is known beside one of `other`: they share no
    /// point, or the same polled ones, and no check.
    fn beside(&self, other: &Self) -> bool {
        let group = self.points != other.points && !self.shares_check(other);
        self.apart(other) || (group && self.same(other))
    }

    /// Whether they are the points of `other`: the polled ones, if both have
    /// any.
    fn same(&self, other: &Self) -> bool {
        self.polled == other.polled && self.core() == other.core()
    }

    /// Whether no check is among them.
    fn is_polled(&self) -> bool {
        self.polled == self.points.len()
    }

    /// Whether they are polled points and checks.
    fn is_mixed(&self) -> bool {
        self.polled > 0 && !self.is_polled()
    }

    /// Where the second half starts: the checks, beside polled points.
    fn middle(&self) -> usize {
        match self.is_mixed() {
            true => self.polled,
            false => self.points.len() / 2,
        }
    }

    /// How many properties a request for all of them asks for.
    fn size(&self) -> usize {
        self.points.iter().map(|(_, wanted)| wanted.len()).sum()
    }
}

/// What a scheduler knows of the points its device never answers together.
#[derive(Debug, Default)]
pub(super) struct Splits {
    /// Those left unanswered together when they were last asked so, the
    /// latest last. Of two that share a point one made a limit, or they are
    /// [`beside`](Together::beside) each other.
    missed: Vec<Missed>,
    /// Those asked in two halves. Of two that share a point one holds the
    /// other: a half that was split too.
    halved: Vec<Halved>,
    /// What the client knows this scheduler by.
    tester: Tester,
}

/// Points left unanswered together, once.
#[derive(Debug)]
struct Missed {
    points: Together,
    /// The polled ones were answered since with checks, but not with all of
    /// these.
    others: bool,
    /// That made the limit of the device's request size, or was one of the
    /// misses that did: they are what its test asks for.
    limits: bool,
    /// It is over then, unless it `limits`: the limit's test says when.
    until: Instant,
}

impl Missed {
    /// Whether `points`, unanswered together now, are those of this miss,
    /// for the second time in a row.
    fn again(&self, points: &Together) -> bool {
        self.points.same(points) && (!self.others || self.points.shares_check(points))
    }
}

/// Points asked in two halves.
#[derive(Debug)]
struct Halved {
    points: Together,
    /// They are asked together again then.
    until: Instant,
}

impl Halved {
    /// Whether `points` are some of one of the halves, and not all there is.
    fn has_part(&self, points: &Together) -> bool {
        let all = &self.points.points;
        let (first, second) = all.split_at(self.points.middle());
        let of = |half: &[Point]| {
            let one = |process| half.iter().any(|(of, _)| *of == process);
            points.processes().all(one)
        };
        points.points.len() < all.len() && (of(first) || of(second))
    }
}

/// Which others a point is asked with, in the order of the requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    /// Those of the same half of the same split.
    Half {
        split: usize,
        second: bool,
        /// It is one point, the only one of its split.
        single: bool,
    },
    /// Those it went unanswered with, by the first miss of the same polled
    /// points.
    Missed(usize),
}

impl Splits {
    /// `points` just went unanswered together, though each answered alone,
    /// and that made a limit for the address if it `limits`. Whether they are
    /// asked in halves from here; if not, the miss is `kept` so long.
    fn missed(&mut self, points: Together, limits: bool, kept: Duration) -> bool {
        let now = Instant::now();
        let before = self.missed.iter().filter(|other| other.again(&points));
        let halved = match before.max_by_key(|before| before.points.is_polled()) {
            // The polled ones by themselves, if one of the two was for those.
            Some(before) if before.points.is_polled() => Some(before.points.clone()),
            Some(_) => Some(points.clone()),
            None => {
                let part = self.halved.iter().any(|split| split.has_part(&points));
                part.then(|| points.clone())
            }
        };
        let halved = halved.filter(|_| !limits);
        if limits {
            // So were those lost before, if they are too large for it.
            let limit = points.size() / 2;
            for missed in &mut self.missed {
                missed.limits |= missed.points.size() > limit;
            }
        }
        self.missed.retain(|other| {
            let limits = other.limits && !other.points.same(&points);
            limits
                || match &halved {
                    Some(_) => other.points.apart(&points),
                    None => other.points.beside(&points),
                }
        });
        let Some(halved) = halved else {
            self.missed.push(Missed {
                points,
                others: false,
                limits,
                until: now + kept,
            });
            return false;
        };
        self.halved.push(Halved {
            points: halved,
            until: now + REMEMBERED_FOR,
        });
        true
    }

    /// The device answered the polls' `requests`, each for these points, of
    /// which some are `checks`: what one of them answered whole doesn't count
    /// as missed any more, and for the rest it is kept if the polled points
    /// were answered with checks.
    fn answered(&mut self, requests: &[Vec<u32>], checks: impl Fn(u32) -> bool) {
        if self.missed.is_empty() {
            return;
        }
        let mut of = HashMap::new();
        for (at, request) in requests.iter().enumerate() {
            of.extend(request.iter().map(|process| (*process, at)));
        }
        // The request that was for all of them.
        let one = |points: &[Point]| {
            let mut asked = points.iter().map(|(process, _)| of.get(process));
            let at = asked.next()??;
            asked.all(|other| other == Some(at)).then_some(*at)
        };
        self.missed.retain_mut(|missed| {
            let points = &missed.points;
            let rode = |at: usize| requests[at].iter().any(|process| checks(*process));
            missed.others |= one(points.core()).is_some_and(rode);
            one(&points.points).is_none()
        });
    }

    /// End the misses that are over at `now`.
    fn lapse(&mut self, now: Instant) {
        self.missed
            .retain(|missed| missed.limits || missed.until > now);
    }

    /// The limit is gone, and with it the misses that made it.
    fn limit_over(&mut self) {
        self.missed.retain(|missed| !missed.limits);
    }

    /// The device answered one request for all of `points`: they, and any
    /// of them, go together.
    fn joined(&mut self, points: &Together) {
        self.missed.retain(|other| !other.points.within(points));
        self.halved.retain(|split| !split.points.within(points));
    }

    /// The test of the split of `points` told nothing: the next is due `at`
    /// then.
    pub(super) fn test_again(&mut self, points: &Together, at: Instant) {
        let split = self
            .halved
            .iter_mut()
            .find(|split| split.points.same(points));
        if let Some(split) = split {
            split.until = at;
        }
    }

    /// Whether a limit stands for points known here.
    fn limits(&self) -> bool {
        self.missed.iter().any(|missed| missed.limits)
    }

    /// The largest of those that made a limit whose points are all to be
    /// `read`: with an answer to them those within are answered too.
    fn limiting(&self, read: impl Fn(u32) -> bool) -> Option<&Together> {
        let limiting = self.missed.iter().filter(|missed| missed.limits);
        let points = limiting.map(|missed| &missed.points);
        let points = points.filter(|points| points.processes().all(&read));
        points.max_by_key(|points| points.size())
    }

    /// Where the points of `missed` go: all misses of the same polled ones
    /// in one place, as those would else go without the checks of some.
    fn place(&self, missed: &Missed) -> Place {
        let same = |other: &Missed| other.points.same(&missed.points);
        Place::Missed(self.missed.iter().position(same).unwrap_or_default())
    }

    /// Which others each point known here is asked with: by the smallest set
    /// that holds it.
    fn places(&self) -> HashMap<u32, Place> {
        let halved = self.halved.iter().enumerate();
        let halved = halved.map(|(split, halved)| {
            let single = halved.points.points.len() == 1;
            let half = |second| Place::Half {
                split,
                second,
                single,
            };
            (&halved.points, [half(false), half(true)])
        });
        let missed = self.missed.iter();
        let missed = missed.map(|missed| (&missed.points, [self.place(missed); 2]));
        let mut sets: Vec<_> = halved.chain(missed).collect();
        sets.sort_by_key(|(points, _)| Reverse(points.points.len()));
        let mut places = HashMap::new();
        for (points, [first, second]) in sets {
            for (at, process) in points.processes().enumerate() {
                let place = if at < points.middle() { first } else { second };
                places.insert(process, place);
            }
        }
        places
    }

    /// Order `due`, the rows of one read, by the requests they go in, and
    /// cut it where one ends: the points nothing is known of in their order,
    /// then each half, and last those of each miss. But before them all goes
    /// what holds a point the last poll didn't come to, which is `first`.
    /// With the points of a miss that had `checks` go the checks due.
    fn order(
        &self,
        due: &mut [BatchRow<u32>],
        first: impl Fn(u32) -> bool,
        checks: impl Fn(u32) -> bool,
    ) {
        let places = self.places();
        let mixed = |missed: &Missed| !missed.limits && missed.points.is_mixed();
        let mixed = self.missed.iter().find(|missed| mixed(missed));
        let mixed = mixed.map(|missed| self.place(missed));
        let place = |row: &BatchRow<u32>| {
            let known = places.get(&row.key).copied();
            known.or_else(|| mixed.filter(|_| checks(row.key)))
        };
        let firsts = due.iter().filter(|row| first(row.key));
        let firsts: Vec<Place> = firsts.filter_map(place).collect();
        due.sort_by_cached_key(|row| match place(row) {
            None => (1, None),
            Some(place) if firsts.contains(&place) => (0, Some(place)),
            place => (2, place),
        });
        let mut before = due.first().and_then(place);
        for row in due {
            let place = place(row);
            row.cut = match place {
                Some(Place::Half { single: true, .. }) => Cut::Apart,
                _ if place != before => Cut::Before,
                _ => Cut::No,
            };
            before = place;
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
    /// for other properties, and the misses that are over.
    pub(super) fn points_changed(&mut self) {
        if self.splits.missed.is_empty() && self.splits.halved.is_empty() {
            return;
        }
        self.splits.lapse(Instant::now());
        let missed = std::mem::take(&mut self.splits.missed);
        let halved = std::mem::take(&mut self.splits.halved);
        let checks = self.inner.options.check_every.is_some();
        let kept = self.miss_kept();
        let stays = |row: &Row| match row.mode {
            _ if row.removing || row.alone.is_silent() => false,
            Mode::Queued | Mode::Starting | Mode::Polled => true,
            Mode::Cov(..) => checks || row.cut_off() || row.checked_for_call(kept),
            Mode::Waiting | Mode::Held | Mode::Gone => false,
        };
        let same = |points: &Together| {
            points.points.iter().all(|(process, wanted)| {
                let row = self.rows.get(process).filter(|row| stays(row));
                row.is_some_and(|row| self.read_for(row) == *wanted)
            })
        };
        let missed = missed.into_iter().filter(|missed| same(&missed.points));
        let halved = halved.into_iter().filter(|split| same(&split.points));
        (self.splits.missed, self.splits.halved) = (missed.collect(), halved.collect());
    }

    /// Order and cut `due`, the rows of one read, as [`Splits::order`] has
    /// it.
    pub(super) fn split(&mut self, due: &mut [BatchRow<u32>]) {
        self.points_changed();
        self.in_order(due);
    }

    /// The same by what is known of the points now, whether one left the
    /// polls since or not.
    pub(super) fn in_order(&self, due: &mut [BatchRow<u32>]) {
        if self.splits.halved.is_empty() && self.splits.missed.is_empty() {
            return;
        }
        let rows = &self.rows;
        let first = |process| rows.get(&process).is_some_and(|row| row.alone.first);
        self.splits
            .order(due, first, |process| is_check(rows, process));
    }

    /// End the misses that made a limit if that has ended without this hub:
    /// another's test was answered, or the client forgot the address's
    /// sizes.
    fn limit_stands(&mut self) {
        let client = &self.inner.client;
        let due = client.size_test_due(&self.address, &self.splits.tester);
        if due.is_none() {
            self.splits.limit_over();
        }
    }

    /// Take in what `polled` says of the points asked together.
    pub(super) fn asked_together(&mut self, polled: &Polled) {
        self.limit_stands();
        let rows = &self.rows;
        let checks = |process| is_check(rows, process);
        self.splits.answered(&polled.together, checks);
        // One that asked for the time too may have been lost for that.
        let found = polled.found.as_ref();
        let found = found.filter(|found| !found.asked_for(&TIME_ROW));
        let Some((found, size)) = found.and_then(|found| Some((found, found.missed?))) else {
            return;
        };
        let limits = self.batch_missed((size, found.served), found.asked.1);
        let asked = found.asked.0.iter().filter(|key| **key != IDENTITY_ROW);
        // One given up meanwhile: they aren't the same any more.
        let Some(points) = self.those(asked.copied()) else {
            return;
        };
        let count = points.points.len();
        let kept = self.miss_kept();
        if self.splits.missed(points, limits, kept) {
            tracing::info!(
                "device at {}: a request for {count} of its points goes unanswered, though each \
                 is answered alone; asking for them in two",
                self.address
            );
        }
    }

    /// How long a miss is known: until its points were due together once
    /// more, whatever their checks wait for, and an hour at least.
    fn miss_kept(&self) -> Duration {
        let options = &self.inner.options;
        let checks = options.check_every.unwrap_or_default();
        let again = checks + 2 * options.poll_every + self.inner.client.request_budget();
        REMEMBERED_FOR.max(again)
    }

    /// The points of `processes` as they are asked for now; `None` if one is
    /// gone.
    fn those(&self, processes: impl Iterator<Item = u32>) -> Option<Together> {
        let (mut polled, mut checks) = (Vec::new(), Vec::new());
        for process in processes {
            let row = self.rows.get(&process)?;
            let point = (process, self.read_for(row));
            match row.mode {
                Mode::Cov(..) => checks.push(point),
                _ => polled.push(point),
            }
        }
        Some(Together::new(polled, checks))
    }

    /// What this scheduler is known by to the client's memory of sizes.
    pub(super) fn tester(&self) -> &Tester {
        &self.splits.tester
    }

    /// The device left a request for `size` properties unanswered, given up
    /// `at` then, though it answered each of its rows alone, at most `since`
    /// properties at once. Whether that makes a new limit for the address.
    pub(super) fn batch_missed(&self, (size, since): (usize, usize), at: Instant) -> bool {
        let client = &self.inner.client;
        client.batch_missed(&self.address, (size, since), at, &self.splits.tester)
    }

    /// Whether the device never answers the point of `process` in one request
    /// with some others.
    pub(super) fn halves(&self, process: u32) -> bool {
        let mut halved = self.splits.halved.iter();
        halved.any(|split| split.points.has(process))
    }

    /// Whether the point of `process` is read with others.
    fn is_read(&self, process: u32) -> bool {
        self.rows.get(&process).is_some_and(|row| {
            matches!(row.mode, Mode::Polled | Mode::Cov(..)) && row.alone.joins()
        })
    }

    /// The rows of one request for all of `points`.
    fn whole(&self, points: &Together) -> Vec<BatchRow<u32>> {
        let reads = &self.inner.options.reads;
        let rows = points.processes().filter_map(|process| {
            let row = self.rows.get(&process)?;
            let read = jobs::poll_row(reads, process, &row.shared.point, None);
            Some(row.alone.heard(read))
        });
        rows.collect()
    }

    /// When the test of the split due longest goes.
    pub(super) fn split_due(&self) -> Option<Instant> {
        self.next_split().map(|(_, until)| until)
    }

    /// The split tested next, of those whose points are all read, and when.
    fn next_split(&self) -> Option<(usize, Instant)> {
        if self.inner.client.refused_rpm(&self.address) {
            return None;
        }
        let read = |process| self.is_read(process);
        let splits = self.splits.halved.iter().enumerate();
        let read = splits.filter(|(_, split)| split.points.processes().all(read));
        let read = read.map(|(at, split)| (at, split.until));
        read.min_by_key(|(_, until)| *until)
    }

    /// The test of the split due longest, sent `at` then: one request for
    /// all of its points.
    pub(super) fn split_job(&mut self, at: Instant) -> Option<Job> {
        let (split, _) = self.next_split()?;
        let split = &mut self.splits.halved[split];
        split.until = at + REMEMBERED_FOR;
        let points = split.points.clone();
        let rows = self.whole(&points);
        Some(self.test_job(Tested::Split(points), rows, at))
    }

    /// When the limit the device's silence taught is tested, if this hub
    /// does it.
    pub(super) fn size_due(&self) -> Option<Instant> {
        let client = &self.inner.client;
        if client.refused_rpm(&self.address) {
            return None;
        }
        client.size_test_due(&self.address, &self.splits.tester)
    }

    /// The test of the limit the device's silence taught, sent `at` then,
    /// that being due by `soon`: one request larger than that, for points
    /// whose miss made it. With none known, any of those polled and checked:
    /// they were never lost here, or one of them left. `None` when they make
    /// none, or it is to wait for those that did.
    pub(super) fn size_job(&mut self, at: Instant, soon: Instant) -> Option<Job> {
        let room = self.inner.client.test_room(&self.address);
        let (rows, points) = if self.splits.limits() {
            let points = self.splits.limiting(|process| self.is_read(process))?;
            (self.whole(points), Some(points.clone()))
        } else {
            let checks = self.inner.options.check_every.is_some();
            let mut rows = self.together(checks);
            self.split(&mut rows);
            (rows, None)
        };
        let (batch, size) = largest(&rows, room)?;
        let points = points.filter(|_| batch.len() == rows.len());
        let client = &self.inner.client;
        let due = client.take_size_test(&self.address, (size, soon), &self.splits.tester);
        due.then(|| self.test_job(Tested::Size(size, points), batch.to_vec(), at))
    }

    /// The device answered the test of the split of `points`, a request for
    /// all of them: they go together again.
    pub(super) fn split_over(&mut self, points: &Together) {
        self.inner
            .client
            .batch_answered(&self.address, points.size());
        self.splits.joined(points);
        tracing::info!(
            "device at {} answers a request for {} of its points again",
            self.address,
            points.points.len()
        );
    }

    /// The device answered the test of the limit its silence taught, for
    /// `size` properties, or `refused` it as too large. The limit goes,
    /// unless others than `points` made it too: those are asked next.
    pub(super) fn size_over(&mut self, size: usize, points: Option<&Together>, refused: bool) {
        if let Some(points) = points.filter(|_| !refused) {
            self.splits.joined(points);
            if self.splits.limits() {
                let now = Instant::now();
                return self.inner.client.test_size_again(&self.address, now);
            }
        }
        self.splits.limit_over();
        self.inner.client.size_tested(&self.address, size, refused);
    }
}

/// Whether the point of `process` is subscribed, so a read of it is a check.
fn is_check(rows: &BTreeMap<u32, Row>, process: u32) -> bool {
    let row = rows.get(&process);
    row.is_some_and(|row| matches!(row.mode, Mode::Cov(..)))
}

#[cfg(test)]
#[path = "splits_tests.rs"]
mod tests;
