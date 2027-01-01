//! The points asked alone (#3188): a device that answers may still hold an
//! object, or a property of one, that never does.
//!
//! What the hub knows of how a point's object answers is its [`Standing`]:
//!
//! | State | Entered | How it is read |
//! |---|---|---|
//! | Together | at the start, and on any answer to an ask of it alone | in the polls, with the others |
//! | Unproven | its renewal went unanswered, so the object may be why | alone, after the next poll, before it joins one |
//! | Silent | unanswered both ways, the device being there: by a ReadPropertyMultiple of its own and a ReadProperty, or by its first read or renewal and a ReadProperty | alone, by one ReadProperty after a poll, one such point a poll, the one that has waited longest; each no more often than its own wait, which grows as [`WatchOptions::poll_backoff`] says; and once before that |
//!
//! A silent point that was polled, or failed its start, is unreachable for
//! [`Why::Unanswered`], alone. It isn't subscribed again meanwhile. Once an
//! ask of it is answered it starts again, as a new point would: a first
//! read, and its subscription. A silent point that is **subscribed** stays
//! so, in the state it had: its check reads are what goes unanswered, each
//! counted ([`Update::check_failures`]), and are sent alone no more often
//! than [`WatchOptions::check_every`]. One answered puts it back among the
//! others, with no new subscription. Only its renewal, unanswered, ends its
//! subscription. One cut off when its device turned silent
//! ([`Row::cut_off`]) is unreachable for [`Why::Unanswered`] until it is read
//! or notified, and asked as a polled one is, whether checks go or not.
//!
//! A property that never answers, of an object whose watched property does,
//! is left out of the reads for [`REMEMBERED_FOR`] and has no value
//! meanwhile; one ask of it alone then tells whether it does by now. So is
//! the question which instance the device is, for a device that leaves it
//! unanswered ([`presence`](super::presence)).
//!
//! **The gap.** All of these asks go one job at a time after a poll, or at the
//! instant of one with nothing to read, once nothing else is queued. Behind a
//! router one may wait there for its turn, until the next poll has to go
//! before it ([`job`](super::job)). A poll that goes early for a call comes
//! after the gap of the last ([`again`](super::again)). The unproven points go
//! first, all in one job. Then there are two turns, so that many of one kind
//! don't keep the other waiting. One turn is the silent points'. The other is
//! that of what the polls leave out, ask in two or in smaller requests: the
//! properties, the question, the device's time of restart
//! ([`restarts`](super::restarts)), the test of the request size
//! ([`Client::take_size_test`]) and those of points asked in two ([`splits`]).
//! Whatever comes of the ask, the next goes an interval later at the earliest.
//!
//! **The longest wait.** Within a turn the one that has waited longest goes,
//! and once it went it is due again only later than those waiting. So each
//! waits for each other of its turn once at most, and for a silent point
//! between two: with `n` in its turn it goes with the `2n`th gap after it is
//! due at the latest, however far apart the polls are. An unproven point
//! goes before, once for each renewal that fails. An ask that ends with the
//! device silent leaves its point first in the turn, so that goes once more
//! as the device is back, and the others wait one turn longer than that.
//!
//! **Between the polls.** Two asks go by their own time, whatever else was
//! asked since the last, if they end before the next poll is due
//! ([`Device::early_job`]). The question which instance the device is goes
//! once its wait is over: its first wait may be much shorter than an
//! interval, and following points may wait for the answer
//! ([`naming`](super::naming)). And, with many silent points, or polls far
//! apart, a point's turn after a poll may be long in coming, and one that
//! is healthy may have lost its answers. So each one just found silent,
//! unless it is subscribed, is asked once as soon as its first wait is
//! over: its early second try. One asked again since it was found, early or
//! after a poll, has had its try, until it answers and is found silent anew.
//!
//! **How often each is sent.** As often as the device's requests have to be
//! ([`Tries`](crate::client::tries::Tries)), which is once for nearly every
//! device; each fourth in a row left unanswered, as often as the client's
//! settings allow, for one that got slow meanwhile, and so is each test of a
//! size, as a large request may take longer than any other. But no more
//! often than ends one APDU timeout after the next poll is due: the healthy
//! points are read first, and wait no longer than that for an ask still
//! out. Only a device whose own polls take most of the interval may have
//! them wait longer, for each fourth ask of one and each test of a size,
//! which go as often as its polls do at least: a point that answers as the
//! others do is never out for good ([`Device::attempts`]), nor is a size it
//! takes. The same goes for an ask that found no turn behind a router for a
//! minute ([`Device::made_room`]).
//!
//! **What is known not to answer** goes as a quiet job, which behind a router
//! leaves the path to the others: an ask of a silent object or property, and
//! the question if the device left it unanswered the last time. An unproven
//! point may be healthy, and a device that answered the question, if with no
//! name, will answer it again, while following points wait for that. Both go
//! in the watches' turn there, as a poll does.
//!
//! [`splits`]: super::splits
//! [`WatchOptions::poll_backoff`]: super::super::hub::WatchOptions::poll_backoff
//! [`WatchOptions::check_every`]: super::super::hub::WatchOptions::check_every
//! [`Update::check_failures`]: super::super::Update::check_failures
//! [`REMEMBERED_FOR`]: crate::client::REMEMBERED_FOR
//! [`Client::take_size_test`]: crate::Client

use std::num::NonZeroU8;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use bacnet_types::error::Error;
use bytes::Bytes;
use tokio::time::Instant;

use super::super::Why;
use super::super::asks::{self, After};
use super::super::hub::{Phase, Source};
use super::super::jobs;
use super::super::sample::Via;
use super::polls;
use super::presence::{Presence, in_full};
use super::splits::Together;
use super::{Device, Done, Job, Mode, Op, Row};
use crate::client::batch::isolate::{Ask, Reply};
use crate::client::batch::proof::Proved;
use crate::client::batch::{Asked, BatchRow, when};
use crate::client::tries::{Attempts, Before};
use crate::client::{REMEMBERED_FOR, RpmFailure, failed_locally, rpm_failure, unreachable};
use crate::format::{PropertyError, RawRow};
use crate::limits::charged;

/// How a point's object answers: see the module's table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Standing {
    #[default]
    Together,
    Unproven,
    Silent {
        /// When it was last asked and left that unanswered.
        asked: Instant,
        /// How long it waits for the next.
        wait: Duration,
        /// How many of them it left unanswered in a row.
        unanswered: u32,
    },
}

/// What a scheduler knows of how one point answers.
#[derive(Debug, Default)]
pub(super) struct Alone {
    standing: Standing,
    /// When a read of its watched property was last answered.
    pub(super) answered: Option<Instant>,
    /// When a request that asked for it last went unanswered: a probe, a
    /// poll's, its start's first read, or one for it alone.
    pub(super) missed: Option<Instant>,
    /// The last poll ended before it came to the point: it goes first in
    /// the next.
    pub(super) first: bool,
    /// The device turned silent while the point was subscribed
    /// ([`Row::cut_off`]).
    pub(super) cut: bool,
    /// How often the ask that brought it back was sent, for the start that
    /// follows.
    pub(super) needed: Option<NonZeroU8>,
    /// The properties it reads that never answer.
    mute: Vec<Mute>,
}

/// A property that never answers.
#[derive(Debug, Clone, Copy)]
struct Mute {
    property: Asked,
    /// It is asked for alone again then.
    until: Instant,
    /// How often it was, and left that unanswered, in a row.
    unanswered: u32,
}

impl Alone {
    pub(super) fn is_silent(&self) -> bool {
        matches!(self.standing, Standing::Silent { .. })
    }

    /// When the silent object was last asked; `None` for one that isn't.
    pub(super) fn silent_since(&self) -> Option<Instant> {
        match self.standing {
            Standing::Silent { asked, .. } => Some(asked),
            _ => None,
        }
    }

    /// Whether the point is read with the others.
    pub(super) fn joins(&self) -> bool {
        self.standing == Standing::Together
    }

    /// Its renewal went unanswered: it is asked alone next.
    pub(super) fn unproven(&mut self) {
        self.standing = Standing::Unproven;
    }

    /// There is nothing to prove any more: another fault explains it.
    pub(super) fn proven(&mut self) {
        if self.standing == Standing::Unproven {
            self.standing = Standing::Together;
        }
    }

    /// A start of the point goes: it says anew how the object answers, but
    /// for the properties known never to.
    pub(super) fn restart(&mut self) {
        self.standing = Standing::Together;
        self.first = false;
    }

    /// Whether it was answered for when it was last asked for.
    pub(super) fn answers(&self) -> bool {
        self.answered.is_some() && self.answered >= self.missed
    }

    /// The properties that never answer.
    pub(super) fn mute(&self) -> Vec<Asked> {
        self.mute.iter().map(|mute| mute.property).collect()
    }

    /// Whether `property` never answers.
    pub(super) fn is_mute(&self, property: Asked) -> bool {
        self.mute.iter().any(|mute| mute.property == property)
    }

    /// The properties of `mute`, found so, never answer: they aren't asked
    /// for until then.
    pub(super) fn silence(&mut self, mute: impl IntoIterator<Item = Asked>, until: Instant) {
        for property in mute {
            if self.muted(property).is_none() {
                self.mute.push(Mute {
                    property,
                    until,
                    unanswered: 0,
                });
            }
        }
    }

    /// `property`, which never answered, did.
    pub(super) fn speaks(&mut self, property: Asked) {
        self.mute.retain(|mute| mute.property != property);
    }

    /// What is known of `property`, if it never answers.
    fn muted(&mut self, property: Asked) -> Option<&mut Mute> {
        self.mute.iter_mut().find(|mute| mute.property == property)
    }

    /// `row` without the properties that never answer.
    pub(super) fn heard(&self, mut row: BatchRow<u32>) -> BatchRow<u32> {
        if !self.mute.is_empty() {
            row.wanted.retain(|asked| !self.is_mute(*asked));
            row.one_by_one = row.one_by_one.min(row.wanted.len());
        }
        row
    }

    /// `rows` as read, with no value for the properties that never answer, of
    /// those that the point `shows` ([`jobs::shows`]): the hub's own stay out.
    pub(super) fn fill(&self, rows: &mut Vec<RawRow>, shows: impl Fn(Asked) -> bool) {
        let mute = self.mute.iter().map(|mute| mute.property);
        let mute = mute.filter(|asked| shows(*asked));
        rows.extend(mute.map(|(property, _)| (property, Err(PropertyError::NoValue))));
    }
}

/// What a larger request than the polls' finds out: whether the device's
/// silence still teaches it.
#[derive(Debug, Clone)]
pub(super) enum Tested {
    /// The limit of its request size, with so many properties, those of
    /// these points if their miss made it.
    Size(usize, Option<Together>),
    /// That it never answers these points together ([`splits`](super::splits)).
    Split(Together),
}

/// Why points are asked alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    /// They are unproven.
    Proof,
    /// The point is a silent object.
    Object,
    /// This property of the point never answers.
    Mute(Asked),
    /// The question which instance the device is, left out of the polls
    /// ([`naming`](super::naming)).
    Name,
}

/// What takes the turn of what the polls leave out, ask in two or in smaller
/// requests.
enum LeftOut {
    /// The test of the request size.
    Size,
    /// That of points asked in two.
    Split,
    /// The device's time of restart ([`restarts`](super::restarts)).
    Time,
    /// The question, or a property.
    Ask(Purpose, Ask<u32>),
}

impl<T: TransportPort + 'static> Device<T> {
    /// Whether any point is asked alone, so that the instants its asks
    /// follow are kept while nothing is polled.
    pub(super) fn asks_alone(&self) -> bool {
        let mut rows = self.rows.values();
        rows.any(|row| matches!(row.mode, Mode::Polled | Mode::Cov(..)) && !row.alone.joins())
    }

    /// The one job of the gap after a poll, if anything is to be asked
    /// alone: see the module's docs. With no poll due, it stands for one:
    /// whatever comes of it, the next goes an interval after it.
    pub(super) fn gap_job(&mut self) -> Option<Job> {
        if !std::mem::take(&mut self.line.gap) {
            return None;
        }
        let now = Instant::now();
        let asked_left_out = self.line.asked_left_out;
        let made_room = self.made_room();
        let mut job = self.next_alone(now)?;
        if let Some(quiet) = &mut job.quiet {
            quiet.gap = Some(asked_left_out);
            quiet.by = quiet.by.filter(|_| !made_room);
        }
        let every = self.inner.options.poll_every;
        self.schedule.read_first(now, every);
        Some(job)
    }

    /// What goes by its own time and not a poll's, if it ends before the
    /// next poll: the question which instance the device is, once its wait
    /// is over, or the early second try of a point just found silent, that
    /// of the one found first.
    pub(super) fn early_job(&mut self) -> Option<Job> {
        let now = Instant::now();
        // Behind a router it may have to wait for its turn, if not for long.
        let turn = match self.address.is_local() {
            true => Duration::ZERO,
            false => super::TICK,
        };
        if !self.in_time(self.one_ask() + turn) {
            return None;
        }
        self.name_wanted(now, false);
        if self.line.name_due().is_some_and(|due| due <= now) {
            return Some(self.alone_job(Purpose::Name, vec![jobs::identity_ask()], now));
        }
        let found = self.rows.values().filter_map(|row| {
            let Standing::Silent {
                asked,
                wait,
                unanswered: 0,
            } = row.alone.standing
            else {
                return None;
            };
            let unreachable = matches!(row.mode, Mode::Polled) || row.cut_off();
            let due = unreachable && asked + wait <= now;
            due.then_some((asked, row))
        });
        let (_, row) = found.min_by_key(|(asked, _)| *asked)?;
        let ask = self.watched_ask(row);
        Some(self.alone_job(Purpose::Object, vec![ask], now))
    }

    /// What is asked alone next, if anything is due by `now`.
    fn next_alone(&mut self, now: Instant) -> Option<Job> {
        let unproven: Vec<Ask<u32>> = self
            .rows
            .values()
            .filter(|row| matches!(row.mode, Mode::Polled))
            .filter(|row| row.alone.standing == Standing::Unproven)
            .map(|row| self.watched_ask(row))
            .collect();
        if !unproven.is_empty() {
            return Some(self.alone_job(Purpose::Proof, unproven, now));
        }
        self.name_wanted(now, true);
        // What waits by poll instants is due at the one its wait ends at.
        let soon = now + super::TICK;
        let silent = self.silent_due(soon);
        let silent_goes = self.line.asked_left_out && silent.is_some();
        if !silent_goes && let Some(job) = self.left_out_job(now, soon) {
            self.line.asked_left_out = true;
            return Some(job);
        }
        self.line.asked_left_out = false;
        silent.map(|ask| self.alone_job(Purpose::Object, vec![ask], now))
    }

    /// The job, sent `at` then, for what has been due longest by `soon` of
    /// what the polls leave out, ask in two or in smaller requests.
    fn left_out_job(&mut self, at: Instant, soon: Instant) -> Option<Job> {
        let name = || LeftOut::Ask(Purpose::Name, jobs::identity_ask());
        let due = [
            self.size_due().map(|due| (due, LeftOut::Size)),
            self.split_due().map(|due| (due, LeftOut::Split)),
            self.time_due().map(|due| (due, LeftOut::Time)),
            self.line.name_due().map(|due| (due, name())),
            self.mute_due(),
        ];
        let due = due.into_iter().flatten().filter(|(due, _)| *due <= soon);
        let mut due: Vec<_> = due.collect();
        due.sort_by_key(|(due, _)| *due);
        due.into_iter().find_map(|(_, one)| match one {
            LeftOut::Size => self.size_job(at, soon),
            LeftOut::Split => self.split_job(at),
            LeftOut::Time => self.time_job(),
            LeftOut::Ask(purpose, ask) => Some(self.alone_job(purpose, vec![ask], at)),
        })
    }

    /// The property left out that is due first, and when.
    fn mute_due(&self) -> Option<(Instant, LeftOut)> {
        let read = |row: &&Row| matches!(row.mode, Mode::Polled | Mode::Cov(..));
        let rows = self.rows.values().filter(read);
        let rows = rows.filter(|row| row.alone.joins());
        let mute = rows.flat_map(|row| row.alone.mute.iter().map(move |mute| (mute, row)));
        let (mute, row) = mute.min_by_key(|(mute, _)| mute.until)?;
        let ask = Ask {
            property: mute.property,
            ..self.watched_ask(row)
        };
        let purpose = Purpose::Mute(mute.property);
        Some((mute.until, LeftOut::Ask(purpose, ask)))
    }

    /// The silent object due by `soon` that was asked longest ago.
    fn silent_due(&self, soon: Instant) -> Option<Ask<u32>> {
        let check_every = self.inner.options.check_every;
        let silent = self.rows.values().filter_map(|row| {
            let Standing::Silent { asked, wait, .. } = row.alone.standing else {
                return None;
            };
            let due = match row.mode {
                // A call ends its wait.
                Mode::Polled | Mode::Cov(..) if row.is_owed() => asked,
                Mode::Polled => asked + wait,
                Mode::Cov(..) if row.cut_off() => asked + wait,
                Mode::Cov(..) => (asked + wait).max(row.checked? + check_every?),
                _ => return None,
            };
            (due <= soon).then_some((asked, row))
        });
        let (_, row) = silent.min_by_key(|(asked, _)| *asked)?;
        Some(self.watched_ask(row))
    }

    /// Ask `asks` alone, for `purpose`, from `at`.
    fn alone_job(&mut self, purpose: Purpose, asks: Vec<Ask<u32>>, at: Instant) -> Job {
        let after = match (purpose, self.line.presence()) {
            // That a silent object leaves another unanswered is no news.
            (Purpose::Object, Presence::Answering) => After::Known,
            _ => After::Answers,
        };
        let first = asks.first().map_or(jobs::IDENTITY_ROW, |ask| ask.key);
        let attempts = self.attempts(purpose, first, at);
        let probes = self.probes(self.inner.options.silent_after);
        let inner = Arc::clone(&self.inner);
        let account = Arc::clone(&inner.account);
        let place = self.place();
        let ask = async move {
            let asked = asks::alone(inner, place, (asks, attempts, after), probes);
            Done::Alone(purpose, charged(account, asked).await)
        };
        let quiet = match purpose {
            Purpose::Proof => false,
            Purpose::Object | Purpose::Mute(_) => true,
            // Unless it answered that the last time, if with no name.
            Purpose::Name => self.line.name_doubtful().is_some(),
        };
        match quiet {
            true => self.quiet_job(ask),
            false => self.job(ask),
        }
    }

    /// How many attempts an ask of the point `process` gets, sent for
    /// `purpose` at `at`: as many as the device's requests need, or, as
    /// each fourth in a row left unanswered, all the client's settings
    /// allow; but no more than fit before the next poll. A fourth has what
    /// the device needed in any case: where a slow device's polls leave no
    /// room, nothing else would find an object as slow as the others. So
    /// has a point not known to be silent, as in a poll.
    fn attempts(&mut self, purpose: Purpose, process: u32, at: Instant) -> Attempts {
        let needed = self.line.tries.needed();
        let alone = self.rows.get_mut(&process).map(|row| &mut row.alone);
        let unanswered = match (purpose, alone) {
            (Purpose::Proof, _) => return Attempts::Most(needed),
            (Purpose::Name, _) => self.line.unnamed(),
            (Purpose::Mute(property), Some(alone)) => {
                alone.muted(property).map_or(0, |mute| mute.unanswered)
            }
            (Purpose::Object, Some(alone)) => match alone.standing {
                Standing::Silent { unanswered, .. } => unanswered,
                _ => 0,
            },
            (_, None) => 0,
        };
        match in_full(unanswered) {
            true => self.fitting(at, needed..=NonZeroU8::MAX),
            // Put off for long, it goes though a poll waits for it.
            false if self.made_room() => Attempts::Most(needed),
            false => self.fitting(at, NonZeroU8::MIN..=needed),
        }
    }

    /// Whether the polls have any point to read, or to check.
    pub(super) fn reads_any(&self) -> bool {
        let checks = self.inner.options.check_every.is_some();
        self.rows.values().any(|row| match row.mode {
            Mode::Polled => row.alone.joins(),
            Mode::Cov(..) => (checks || row.cut_off() || row.is_owed()) && row.alone.joins(),
            _ => false,
        })
    }

    /// As many attempts as end one APDU timeout after the next poll is due
    /// at the latest, one at least, and in any case as many as `bounds` say:
    /// no point the polls read waits longer than that for an ask of
    /// something else. With none to read, nothing waits. They are counted
    /// from when the ask goes: it may wait long for its turn behind a
    /// router.
    pub(super) fn fitting(&self, at: Instant, bounds: RangeInclusive<NonZeroU8>) -> Attempts {
        if !self.reads_any() {
            return Attempts::Most(*bounds.end());
        }
        Attempts::Before(Before {
            next: self.poll_next(at).unwrap_or(at),
            timeout: self.inner.client.low_level().apdu_timeout(),
            least: *bounds.start(),
            most: *bounds.end(),
        })
    }

    /// One request for `rows`, sent `at` then to find out whether what the
    /// device's silence taught still holds.
    ///
    /// It has all the attempts that fit before the next poll, as that may be
    /// all that keeps the device quick: one that needs two for a large
    /// request and one for each small one would seem not to take it.
    pub(super) fn test_job(&self, tested: Tested, rows: Vec<BatchRow<u32>>, at: Instant) -> Job {
        let tries = self.line.tries.clone();
        let attempts = self.fitting(at, tries.needed()..=NonZeroU8::MAX);
        let inner = Arc::clone(&self.inner);
        let account = Arc::clone(&inner.account);
        let place = self.place();
        let test = tested.clone();
        let mut job = self.quiet_job(async move {
            let test = asks::large(inner, place, (rows, attempts), tries);
            Done::Tested(tested, charged(account, test).await)
        });
        if let Some(quiet) = &mut job.quiet {
            quiet.test = Some(test);
        }
        job
    }

    /// The test of `tested` came back.
    pub(super) fn tested(&mut self, tested: Tested, came: Result<Proved, Error>) {
        let refused = match &came {
            // Still too large, or lost: it stands until the next.
            Err(error) if unreachable(error) => {
                if self.line.short {
                    let first = self.inner.options.poll_backoff.first;
                    self.test_again(&tested, Instant::now() + first);
                }
                return self.line.doubt();
            }
            Err(error) if failed_locally(error) => return,
            Err(error) => rpm_failure(error) == RpmFailure::TooLarge,
            // No word of this device's.
            Ok(Err(why)) => return self.judged(*why),
            Ok(Ok(())) => false,
        };
        self.answered();
        match tested {
            Tested::Size(size, points) => self.size_over(size, points.as_ref(), refused),
            Tested::Split(points) if came.is_ok() => self.split_over(&points),
            // The halves are answered as they are.
            Tested::Split(_) => {}
        }
    }

    /// Points asked alone at `at`, for `purpose`, came back as `found`.
    pub(super) fn asked_alone(&mut self, purpose: Purpose, at: Instant, found: asks::Alone) {
        let mut unanswered = None;
        for (process, reply) in found.replies {
            match reply {
                Reply::Answer(_) if self.exact.is_some() => {
                    self.heard_alone(purpose, process, at);
                }
                Reply::Answer(value) => {
                    self.answered();
                    self.alone_answered(purpose, process, value, at);
                }
                Reply::Nothing(error) => unanswered = Some((process, error)),
                Reply::Failed(_) => self.ask_failed(purpose, process, at),
            }
        }
        let Some((process, error)) = unanswered else {
            return;
        };
        // That a silent object doesn't answer is no news of the device, and
        // the next poll tells whether that is there. If that reads nothing,
        // the probes after the next such ask do.
        if purpose != Purpose::Object || !self.next_reads() {
            self.line.doubt();
        }
        if matches!(purpose, Purpose::Proof | Purpose::Object) {
            self.missed(&[process], at);
        }
        let unproven = found.probed.as_ref();
        if let Some(why) = unproven.and_then(|probed| probed.end.unproven()) {
            // Nothing is known of the point's object by that.
            self.ask_failed(purpose, process, at);
            return self.judged(why);
        }
        let probed = found.probed.map(|probed| self.take_probes(probed));
        match probed.unwrap_or(Some(true)) {
            Some(true) => {}
            // The device's silence, not the object's.
            Some(false) => return self.went_silent(&error.to_string()),
            None => return self.ask_failed(purpose, process, at),
        }
        match purpose {
            Purpose::Proof => self.object_silent(process, &error.to_string()),
            Purpose::Object => self.still_silent(process, at),
            Purpose::Name => self.line.nameless(),
            Purpose::Mute(property) => {
                let row = self.rows.get_mut(&process);
                if let Some(mute) = row.and_then(|row| row.alone.muted(property)) {
                    mute.until = Instant::now() + REMEMBERED_FOR;
                    mute.unanswered = self.line.one_more(mute.unanswered);
                }
            }
        }
    }

    /// The client failed the ask of `process` sent at `at` for `purpose`, or
    /// the probe after it, itself. That is no word of the device's, so
    /// nothing is learnt; it goes again after a first wait, as whatever
    /// failed it may last.
    fn ask_failed(&mut self, purpose: Purpose, process: u32, at: Instant) {
        let first = self.inner.options.poll_backoff.next(Duration::ZERO);
        let until = Instant::now() + first;
        if purpose == Purpose::Name {
            return self.line.ask_name(until);
        }
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        if let Purpose::Mute(property) = purpose {
            if let Some(mute) = row.alone.muted(property) {
                mute.until = until;
            }
        } else if let Standing::Silent { asked, .. } = &mut row.alone.standing {
            *asked = at;
        }
        // One unproven is so still, and asked after the next poll.
    }

    /// A point asked alone answered with `value`.
    fn alone_answered(
        &mut self,
        purpose: Purpose,
        process: u32,
        value: Result<Bytes, PropertyError>,
        at: Instant,
    ) {
        if purpose == Purpose::Name {
            return self.name_answered(value);
        }
        let now = Instant::now();
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        let watched = row.shared.point.property().0;
        match purpose {
            Purpose::Mute(property) => row.alone.speaks(property),
            // Its start didn't get to ask which device this is.
            Purpose::Proof if row.lacks_name() => {
                row.alone.standing = Standing::Together;
                row.mode = Mode::Queued;
                self.ops.push_back(Op::Start(process));
            }
            Purpose::Proof => {
                if matches!(row.mode, Mode::Polled) && row.alone.standing == Standing::Unproven {
                    row.alone.standing = Standing::Together;
                    row.alone.answered = Some(now);
                    let seq = &self.inner.registry.seq;
                    row.shared
                        .read(seq, vec![(watched, value)], true, None, when());
                }
            }
            Purpose::Object if matches!(row.mode, Mode::Cov(..)) => {
                self.point_answered(process, now);
                let read = Some(vec![(watched, value)]);
                self.checked_read(process, read, polls::Asked::alone(at), when());
            }
            Purpose::Object | Purpose::Name => {
                row.alone.needed = Some(self.line.tries.needed());
                self.point_answered(process, now);
                self.line.start_again(now - at);
            }
        }
    }

    /// A read of the watched property of `process` was answered, at `now`:
    /// a silent object answers again. Subscribed, it goes back among the
    /// others; otherwise it starts again.
    pub(super) fn point_answered(&mut self, process: u32, now: Instant) {
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        row.alone.answered = Some(now);
        if !row.alone.is_silent() {
            return;
        }
        row.alone.standing = Standing::Together;
        if matches!(row.mode, Mode::Polled) && !row.removing && !row.shared.is_stopped() {
            row.mode = Mode::Queued;
            self.ops.push_back(Op::Start(process));
        }
    }

    /// The object of `process` left the device's requests for it unanswered,
    /// by `error`, though the device is there: it is asked alone from now
    /// on, and, unless it is subscribed and wasn't cut off, unreachable for
    /// that.
    pub(super) fn object_silent(&mut self, process: u32, error: &str) {
        let wait = self.inner.options.poll_backoff.next(Duration::ZERO);
        let seq = &self.inner.registry.seq;
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        if matches!(row.mode, Mode::Gone | Mode::Held | Mode::Waiting) || row.removing {
            return;
        }
        row.alone.standing = Standing::Silent {
            asked: Instant::now(),
            wait,
            unanswered: 0,
        };
        let note = format!("the device answers, but not for this point: {error}");
        if matches!(row.mode, Mode::Cov(..)) {
            return row.shared.still_cut_off(seq, note);
        }
        tracing::info!(
            "watch of {}: the device answers, but not for this point; asked alone from now on",
            row.shared.point
        );
        row.mode = Mode::Polled;
        row.resubscribe = None;
        row.capped = false;
        row.shared.lock().snapshot.why = Some(Why::Unanswered);
        let shared = &row.shared;
        shared.set_state(seq, Some(Source::Poll), Phase::Unreachable, Some(note));
    }

    /// The silent object of `process`, asked at `at`, left that unanswered
    /// too: a longer wait. A subscribed point's was a check read.
    fn still_silent(&mut self, process: u32, at: Instant) {
        let backoff = self.inner.options.poll_backoff;
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        if let Standing::Silent {
            asked,
            wait,
            unanswered,
        } = &mut row.alone.standing
        {
            *asked = at;
            *wait = backoff.next(*wait);
            *unanswered = self.line.one_more(*unanswered);
        }
        if matches!(row.mode, Mode::Cov(..)) {
            let note = format!("the device answers, but not for this point: {UNANSWERED}");
            row.shared.still_cut_off(&self.inner.registry.seq, note);
            self.checked_read(process, None, polls::Asked::alone(at), when());
        } else {
            let error = Err(UNANSWERED.to_string());
            row.shared.sample(error, Via::Poll);
        }
    }
}

/// A sample of a silent object asked again.
const UNANSWERED: &str = "no answer for this point";

#[cfg(test)]
mod tests;
