//! The device's polls, and the check reads of its subscribed points that
//! ride in them (#3137).
//!
//! A poll reads every polled point of the device together, one `poll_every`
//! after the last poll started ([`schedule`]); a silent device isn't polled
//! until it answers a probe. With [`WatchOptions::check_every`] set, a
//! subscribed point whose last check was due (or its subscription made)
//! that long ago is read in the same poll, under the same limits: the
//! device's gate, the client's rate and the hub's account. A request of
//! check reads alone is recorded as [`Origin::WatchCheck`], any other as
//! [`Origin::WatchPoll`].
//!
//! A check read's answer goes to its point if the point is still
//! subscribed when it comes ([`Shared::check`]); one that comes after the
//! point was capped, lapsed or removed changes nothing. One that disagrees
//! with what the device last reported marks the point suspect. The first of
//! the device's polls to go a `poll_every` or more after that read came back
//! reads the point again, and the polls before it leave the point out,
//! whether or not a check is due: two polls can lie close together, and a
//! notification still under way has that long to come. Only that read
//! disagreeing too, with no notification of the point in between, finds
//! the subscription silent: silence is seen within one check interval,
//! rounded up to whole poll intervals, and two poll intervals more, beside
//! the time the reads take. That stops its renewals and polls the point with
//! [`Why::Silent`], subscribed again after `retry_cov`'s first wait, and
//! after its next each time the point is found silent again with no
//! notification of it in between but its subscription's first (longer only
//! if `retry_cov` grows); the subscription the device may still
//! hold counts against a cap until it lapses, unless the next subscription
//! takes its place or the point's cancel ends it. A read
//! that gets no value is counted on the point and changes nothing else.
//!
//! The first poll after the device was silent also reads the subscribed
//! points it cut off, whether or not checks go ([`Row::cut_off`]), as polls
//! ([`Origin::WatchPoll`]).
//!
//! A call for a read of a point brings the next poll forward to now, and the
//! polls after it are counted from that. A subscribed point is in it as a check
//! read, which finds no silence unless one is due ([`again`]).
//!
//! A request of a poll that goes unanswered is looked into before the poll
//! ends (#3188, [`isolate`]): the device may be silent ([`presence`]), one of
//! its objects may be ([`alone`]), or the request may be too large. A point
//! the poll didn't come to by then keeps its state and goes first in the
//! next.
//!
//! [`isolate`]: crate::client::batch::isolate
//! [`presence`]: super::presence
//! [`again`]: super::again
//! [`alone`]: super::alone
//! [`schedule`]: super::schedule
//! [`WatchOptions::check_every`]: super::super::hub::WatchOptions::check_every
//! [`Shared::check`]: super::super::shared::Shared::check

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use bacnet_client::client::outcome::Origin;
use bacnet_client::host::with_origin;
use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::Why;
use super::super::hub::{MISSING, Phase, Source};
use super::super::jobs::time::InPoll;
use super::super::jobs::{self, IDENTITY_ROW, Polled};
use super::super::options::WatchOptions;
use super::super::sample::Via;
use super::super::shared::{Checks, Verdict, take_increment};
use super::again::INCREMENT;
use super::{Device, Done, Job, Mode, Row};
use crate::client::REMEMBERED_FOR;
use crate::client::batch::isolate::{ProbeEnd, Probed};
use crate::client::batch::proof::Unproven;
use crate::client::batch::{BatchRow, Missing, When, joined, when};
use crate::format::{PropertyError, RawRow};
use crate::limits::charged;

/// Why a poll finds a point's object silent: its requests in the poll, and
/// alone.
const UNANSWERED: &str = "asked twice, no answer";

/// The check reads out with a poll, and whose they are.
pub(super) struct Checking {
    asked: Asked,
    processes: BTreeSet<u32>,
}

/// When a poll went.
#[derive(Clone, Copy)]
pub(super) struct Asked {
    /// The instant it was due at.
    pub(super) due: Instant,
    pub(super) at: Instant,
    /// A check read due by then was due in it, and any other in it is for a
    /// call ([`again`](super::again)).
    by: Instant,
}

impl Asked {
    /// A point was asked alone `at` then, for what was due within a tick.
    pub(super) fn alone(at: Instant) -> Self {
        let by = at + super::TICK;
        Self { due: at, at, by }
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// The polled points as rows of one read, and those `checked` if so,
    /// without those asked alone.
    pub(super) fn together(&self, checked: bool) -> Vec<BatchRow<u32>> {
        let reads = &self.inner.options.reads;
        let read = |row: &Row| match row.mode {
            Mode::Polled => true,
            Mode::Cov(..) => checked,
            _ => false,
        };
        self.rows
            .iter()
            .filter(|(_, row)| read(row) && row.alone.joins())
            .map(|(process, row)| {
                let point = &row.shared.point;
                row.alone
                    .heard(jobs::poll_row(reads, *process, point, None))
            })
            .collect()
    }

    /// When the next check read of `row` is due, if any goes. A point whose
    /// last check disagreed is read again without waiting for its next, but
    /// not before a notification of what that read found has had a poll
    /// interval to come.
    pub(super) fn check_due(&self, row: &Row) -> Option<Instant> {
        check_due(&self.inner.options, row)
    }

    /// Whether the next poll has any point to read, or a check that is due
    /// by then.
    pub(super) fn next_reads(&self) -> bool {
        let now = Instant::now();
        let next = self.poll_next(now).unwrap_or(now);
        self.reads_after(next).any(|reads| reads == next)
    }

    /// When the next poll is due that has any point to read or a check that is
    /// due by then, if one is to come.
    pub(super) fn next_poll(&self, now: Instant) -> Option<Instant> {
        let next = self.poll_next(now).unwrap_or(now);
        self.reads_after(next).min()
    }

    /// When each point that polls read or check is due, `next` being the
    /// instant of the next poll: no sooner than then.
    fn reads_after(&self, next: Instant) -> impl Iterator<Item = Instant> {
        let joining = self.rows.values().filter(|row| row.alone.joins());
        joining.filter_map(move |row| match row.mode {
            Mode::Polled => Some(next),
            Mode::Cov(..) if row.cut_off() || row.is_owed() => Some(next),
            Mode::Cov(..) => self.check_due(row).map(|due| due.max(next)),
            _ => None,
        })
    }

    /// The rows of a poll at `at` in the order that they go, and the points
    /// that it checks.
    fn reads_at(&self, at: Instant) -> (Vec<BatchRow<u32>>, BTreeSet<u32>) {
        let options = &self.inner.options;
        // The polled points first, so a request of the checks at the end
        // holds checks alone more often.
        let mut rows = self.together(false);
        let mut checked = BTreeSet::new();
        let may_measure = self.calls.may_measure(at);
        for (process, row) in &self.rows {
            let Some(checks) = check(options, row, at) else {
                continue;
            };
            // Cut off, it is read as the polled points are.
            let origin = (!row.cut_off()).then_some(Origin::WatchCheck);
            let read = jobs::poll_row(&options.reads, *process, &row.shared.point, origin);
            let read = row.alone.heard(read);
            rows.push(match checks {
                Checks::Due => read,
                Checks::Called => row.measuring(read, may_measure),
            });
            checked.insert(*process);
        }
        // Those the last poll didn't come to.
        rows.sort_by_key(|row| !self.rows.get(&row.key).is_some_and(|row| row.alone.first));
        self.in_order(&mut rows);
        (rows, checked)
    }

    /// Whether the first request of a poll at `at` takes what only rides in
    /// one: not where its first point is read property by property.
    pub(super) fn takes_riders(&self, at: Instant) -> bool {
        let room = self.inner.client.batch_room(&self.address);
        joined(&self.reads_at(at).0, room) > 0
    }

    /// A poll of the polled points, the checks due and those that a call asks
    /// for, if the device is due a poll, or one for a call, and any is. An
    /// instant with none still counts as a poll for what waits for one
    /// ([`presence`](super::presence), [`alone`](super::alone)).
    pub(super) fn poll_job(&mut self) -> Option<Job> {
        let inner = Arc::clone(&self.inner);
        let now = Instant::now();
        let options = &inner.options;
        if self.poll_next(now).is_some() {
            return None;
        }
        // Before its instant for a call, it starts them again.
        let early = !self.schedule.is_due(now);
        self.line.polls();
        for row in self.rows.values_mut() {
            if check(options, row, now) == Some(Checks::Called) {
                row.checks_for_call(now);
            }
        }
        self.points_changed();
        let (due, processes) = self.reads_at(now);
        if due.is_empty() {
            if self.asks_alone() {
                self.schedule.started(now, false);
                self.schedule.ended(now, options.poll_every);
            } else {
                self.schedule.idle();
            }
            return None;
        }
        let asked = Asked {
            due: self.schedule.started(now, early),
            at: now,
            by: now,
        };
        self.calls.polled = due.iter().map(|row| row.key).collect();
        self.restarts.polls();
        self.checking = (!processes.is_empty()).then_some(Checking { asked, processes });
        let poll = jobs::Poll {
            rows: due,
            name: self.line.may_name(),
            time: self.asks_time(),
            probes: self.probes(options.silent_after),
        };
        let account = Arc::clone(&inner.account);
        let place = self.place();
        Some(self.job(async move {
            let poll = with_origin(Origin::WatchPoll, jobs::poll(inner, place, poll));
            Done::Polled(charged(account, poll).await)
        }))
    }

    pub(super) fn polled(&mut self, mut polled: Polled) {
        let checking = self.checking.take();
        self.search.answered(polled.size);
        if polled.size > 0 {
            self.service.answered();
        }
        let checks = |process: &u32| {
            let checking = checking.as_ref()?;
            let checked = checking.processes.contains(process);
            checked.then_some(checking.asked)
        };
        let now = Instant::now();
        let came = polled.came.unwrap_or_else(when);
        let unproven = polled.unproven;
        if let Some(why @ Unproven::Refuted) = unproven {
            return self.judged(why);
        }
        self.asked_together(&polled);
        self.asked_along(polled.unnamed, false);
        // Rows answered by another device than their points' are none of
        // theirs: given up, or left for the device there to say.
        let foreign = self.poll_identity(&polled);
        if polled.answered.is_some() {
            self.search.named();
            // Before the request it left unanswered, if that didn't ask: so
            // the question, lost as a probe after that, is doubtful.
            let lost = polled.found.as_ref();
            let lost = lost.filter(|found| !found.asked_for(&IDENTITY_ROW));
            self.line
                .named_in_poll(lost.map_or(now, |found| found.asked.1));
        }
        let every = self.inner.options.poll_every;
        self.schedule.ended(now, every);
        let unreachable = polled.unreachable();
        if (!polled.rows.is_empty() || polled.answered.is_some()) && unproven.is_none() {
            self.answered();
        }
        let found = polled.found.take();
        // Whether the device is there; `None` when the client failed the
        // probe that was to tell.
        let mut there = Some(!unreachable);
        let (silent, unasked) = match found {
            Some(found) => {
                self.line.doubt();
                self.missed(&found.asked.0, found.asked.1);
                let named = |probed: &Probed<u32>| {
                    matches!(probed.end, ProbeEnd::Answered(IDENTITY_ROW, _))
                };
                let named = found.probed.iter().any(named);
                let rode = found.asked_for(&IDENTITY_ROW);
                there = self.take_all(found.probed);
                if there == Some(true) && rode && !named {
                    self.line.nameless();
                }
                for (process, property) in found.mute {
                    if !self.left_unmeasured(process, property, now)
                        && let Some(row) = self.rows.get_mut(&process)
                    {
                        row.alone.silence([property], now + REMEMBERED_FOR);
                    }
                }
                (found.silent, found.unasked)
            }
            None => (Vec::new(), Vec::new()),
        };
        // Before the values, so that a point has one update of both.
        let device = self.slot.exact.or(polled.answered);
        let is_there = there.filter(|there| !there || unproven.is_none());
        let unfit = polled.time == InPoll::Unfit;
        self.time_polled(std::mem::take(&mut polled.time), device, is_there);
        let seq = &self.inner.registry.seq;
        let Polled {
            rows,
            stopped,
            unread,
            ..
        } = polled;
        let stopped = stopped.map(|error| error.to_string());
        let failed = |row: &Row, error: String, failure: PropertyError| {
            let shared = &row.shared;
            shared.fails(failure);
            shared.set_state(seq, Some(Source::Poll), Phase::Failed, Some(error.clone()));
            shared.sample(Err(error), Via::Poll);
        };
        // A point given up while the poll was out stays so.
        let live = |row: &&mut Row| {
            !matches!(row.mode, Mode::Gone) && !foreign.contains(&row.shared.process)
        };
        let reads = &self.inner.options.reads;
        let mut answers: Vec<(u32, Option<Vec<RawRow>>, Asked)> = Vec::new();
        for (process, rows) in rows {
            let Some(row) = self.rows.get_mut(&process).filter(live) else {
                continue;
            };
            row.alone.first = false;
            row.alone.answered = Some(now);
            let rows = rows.map(|mut rows| {
                let point = &row.shared.point;
                row.alone
                    .fill(&mut rows, |asked| jobs::shows(reads, point, asked));
                rows
            });
            if let Some(asked) = checks(&process) {
                // One left out of the answer was read all the same.
                answers.push((process, Some(rows.unwrap_or_default()), asked));
                continue;
            }
            match rows {
                Ok(rows) => row.shared.read(seq, rows, true, None, came),
                Err(Missing) => failed(row, MISSING.to_string(), PropertyError::NoValue),
            }
        }
        if unproven.is_some() {
            for process in unread {
                match checks(&process) {
                    Some(asked) => answers.push((process, None, asked)),
                    None => self.unconfirmed_exact(process, None),
                }
            }
        } else if let Some(error) = &stopped {
            for process in unread {
                if let Some(asked) = checks(&process) {
                    answers.push((process, None, asked));
                    continue;
                }
                let Some(row) = self.rows.get_mut(&process).filter(live) else {
                    continue;
                };
                if !unreachable {
                    failed(row, error.clone(), PropertyError::Other(error.clone()));
                } else if there.is_none() {
                    // Its last request went unanswered: no value for now,
                    // and the device is polled again as if it were there.
                    row.unreached(seq, error);
                }
            }
        }
        for process in unasked {
            if let Some(row) = self.rows.get_mut(&process) {
                row.alone.first = true;
            }
        }
        for process in silent {
            if let Some(asked) = checks(&process) {
                answers.push((process, None, asked));
            }
            self.object_silent(process, UNANSWERED);
        }
        for (process, read, asked) in answers {
            self.checked_read(process, read, asked, came);
        }
        if let Some(why) = unproven {
            return self.judged(why);
        }
        if unreachable
            && there == Some(false)
            && let Some(error) = stopped
        {
            self.went_silent(&error);
        } else {
            self.time_unlearnt(unfit);
        }
    }

    /// A check read of `process`, `asked` with a poll, came back with `read`,
    /// `None` when it went unanswered; or, the point cut off, its first read
    /// since. Its value `came` then.
    pub(super) fn checked_read(
        &mut self,
        process: u32,
        read: Option<Vec<RawRow>>,
        asked: Asked,
        came: When,
    ) {
        let options = &self.inner.options;
        let retry_cov = options.retry_cov;
        let seq = &self.inner.registry.seq;
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        // Its subscription ended while the read was out: nothing to check.
        if !matches!(row.mode, Mode::Cov(..)) || row.removing {
            return;
        }
        // Counted from when it was due, as the polls are: a check as often
        // as the polls rides in each, however long they take.
        let checks = match check_due(options, row).is_some_and(|due| due <= asked.by) {
            true => Checks::Due,
            false => Checks::Called,
        };
        let before = row.checked.replace(asked.due);
        if row.cut_off()
            && let Some(rows) = read
        {
            row.alone.cut = false;
            row.suspected = None;
            return row.shared.back(seq, rows, asked.at, came);
        }
        // One that went for a call may have asked for the increment, and be
        // judged as the check due by now: a notification ended the suspicion.
        let hidden = match checks {
            Checks::Called => row.hides_increment(&options.reads),
            Checks::Due => !jobs::shows(&options.reads, &row.shared.point, INCREMENT),
        };
        let read = read.map(|mut rows| {
            let increment = take_increment(&mut rows, hidden);
            if checks == Checks::Called {
                row.shared.lock().reference.measures(increment);
            }
            rows
        });
        let verdict = row.shared.check(seq, read, (checks, asked.at), came);
        let now = Instant::now();
        match verdict {
            Verdict::Agrees | Verdict::Silent => row.suspected = None,
            Verdict::Suspect => row.suspected = Some(now),
            Verdict::Still => {}
            // The hub's own check goes when it was to: calls hide no silence.
            Verdict::Unjudged => row.checked = before,
        }
        if verdict != Verdict::Silent {
            return;
        }
        // Silent again, with no notification since: a longer wait.
        let previous = match row.silenced {
            Some((at, wait)) if !row.shared.renotified_since(at) => wait,
            _ => Duration::ZERO,
        };
        let wait = retry_cov.next(previous);
        row.silenced = Some((now, wait));
        tracing::info!(
            "watch of {}: a check read found its subscription silent; polling, and \
             subscribing again in {} s",
            row.shared.point,
            wait.as_secs()
        );
        // Its managed subscription, dropped, stops renewing.
        row.mode = Mode::Polled;
        self.lingering.lapses(process);
        row.resubscribe = Some((now + wait, wait));
        row.shared.lock().snapshot.why = Some(Why::Silent);
        let note = Why::Silent.note(&self.address);
        row.shared
            .set_state(seq, Some(Source::Poll), Phase::Live, note);
    }
}

/// What a poll at `at` reads the subscribed point of `row` for, if it does: for
/// the hub, as it was cut off or its check is due, or for a call alone.
fn check(options: &WatchOptions, row: &Row, at: Instant) -> Option<Checks> {
    if !matches!(row.mode, Mode::Cov(..)) || !row.alone.joins() {
        return None;
    }
    if row.cut_off() || check_due(options, row).is_some_and(|due| due <= at) {
        return Some(Checks::Due);
    }
    row.is_owed().then_some(Checks::Called)
}

/// [`Device::check_due`] by the hub's `options`.
fn check_due(options: &WatchOptions, row: &Row) -> Option<Instant> {
    match row.suspected.filter(|_| row.shared.suspect()) {
        Some(back) => Some(back + options.poll_every),
        None => Some(row.checked? + options.check_every?),
    }
}
