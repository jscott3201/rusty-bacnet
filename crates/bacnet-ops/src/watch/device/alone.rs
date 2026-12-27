//! The points asked alone (#3188): a device that answers may still hold an
//! object, or a property of one, that never does.
//!
//! What the hub knows of how a point's object answers is its [`Standing`]:
//!
//! | State | Entered | How it is read |
//! |---|---|---|
//! | Together | at the start, and on any answer to an ask of it alone | in the polls, with the others |
//! | Unproven | its renewal went unanswered, so the object may be why | alone, after the next poll, before it joins one |
//! | Silent | unanswered both ways, the device being there: by a ReadPropertyMultiple of its own and a ReadProperty, or by its first read or renewal and a ReadProperty | alone, by one ReadProperty after a poll, one such point a poll, the one that has waited longest; each no more often than its own wait, which grows as [`WatchOptions::poll_backoff`] says |
//!
//! A silent point that was polled, or failed its start, is unreachable for
//! [`Why::Unanswered`], alone. It isn't subscribed again meanwhile. Once an
//! ask of it is answered it starts again, as a new point would: a first
//! read, and its subscription. A silent point that is **subscribed** stays
//! so, in the state it had: its check reads are what goes unanswered, each
//! counted ([`Update::check_failures`]), and are sent alone no more often
//! than [`WatchOptions::check_every`]. One answered puts it back among the
//! others, with no new subscription. Only its renewal, unanswered, ends its
//! subscription.
//!
//! A property that never answers, of an object whose watched property does,
//! is left out of the reads for [`REMEMBERED_FOR`] and has no value
//! meanwhile; one ask of it alone then tells whether it does by now. So is
//! the question which instance the device is, for a device that leaves it
//! unanswered ([`presence`](super::presence)).
//!
//! **The gap.** All of these asks go one job at a time after a poll, or at
//! the instant of one with nothing to read, once nothing else is queued:
//! first the unproven points, then the test of a request size
//! ([`Client::take_size_test`]), then one property due, the question due, or
//! one silent point.
//! So the healthy points are read first, and wait one APDU timeout at most
//! for an ask that is still out when their next poll is due.
//!
//! [`WatchOptions::poll_backoff`]: super::super::hub::WatchOptions::poll_backoff
//! [`WatchOptions::check_every`]: super::super::hub::WatchOptions::check_every
//! [`Update::check_failures`]: super::super::Update::check_failures
//! [`REMEMBERED_FOR`]: crate::client::REMEMBERED_FOR
//! [`Client::take_size_test`]: crate::Client

use std::sync::Arc;
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use bacnet_types::error::Error;
use bytes::Bytes;
use tokio::time::Instant;

use super::super::Why;
use super::super::asks;
use super::super::hub::{Phase, Source};
use super::super::jobs;
use super::super::sample::Via;
use super::polls;
use super::presence::Presence;
use super::{Device, Done, Job, Mode, Op};
use crate::client::batch::isolate::{Ask, Reply};
use crate::client::batch::{Asked, BatchRow, largest};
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
    },
}

/// What a scheduler knows of how one point answers.
#[derive(Debug, Default)]
pub(super) struct Alone {
    standing: Standing,
    /// When a read of its watched property was last answered.
    pub(super) answered: Option<Instant>,
    /// When a probe that asked for it last went unanswered.
    pub(super) missed: Option<Instant>,
    /// The last poll ended before it came to the point: it goes first in
    /// the next.
    pub(super) first: bool,
    /// The properties it reads that never answer, each until it is asked
    /// for alone again.
    mute: Vec<(Asked, Instant)>,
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

    /// The properties that never answer.
    pub(super) fn mute(&self) -> Vec<Asked> {
        self.mute.iter().map(|(property, _)| *property).collect()
    }

    /// The properties of `mute` never answer, as found at `now`.
    pub(super) fn silence(&mut self, mute: impl IntoIterator<Item = Asked>, now: Instant) {
        for property in mute {
            self.mute.retain(|(known, _)| *known != property);
            self.mute.push((property, now + REMEMBERED_FOR));
        }
    }

    /// `row` without the properties that never answer.
    pub(super) fn heard(&self, mut row: BatchRow<u32>) -> BatchRow<u32> {
        if !self.mute.is_empty() {
            let mute = |asked: &Asked| self.mute.iter().any(|(mute, _)| mute == asked);
            row.wanted.retain(|asked| !mute(asked));
            row.one_by_one = row.one_by_one.min(row.wanted.len());
        }
        row
    }

    /// `rows` as read, with no value for the properties that never answer.
    pub(super) fn fill(&self, rows: &mut Vec<RawRow>) {
        let mute = self.mute.iter().map(|((property, _), _)| *property);
        rows.extend(mute.map(|property| (property, Err(PropertyError::NoValue))));
    }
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
    /// The device never answered which instance it is.
    Name,
}

impl<T: TransportPort + 'static> Device<T> {
    /// Whether any point is asked alone, so that the instants its asks
    /// follow are kept while nothing is polled.
    pub(super) fn asks_alone(&self) -> bool {
        let mut rows = self.rows.values();
        rows.any(|row| matches!(row.mode, Mode::Polled | Mode::Cov(..)) && !row.alone.joins())
    }

    /// The one job of the gap after a poll, if anything is to be asked
    /// alone: see the module's docs.
    pub(super) fn gap_job(&mut self) -> Option<Job> {
        if !std::mem::take(&mut self.line.gap) {
            return None;
        }
        let now = Instant::now();
        let polled = |mode: &Mode| matches!(mode, Mode::Polled);
        let unproven: Vec<Ask<u32>> = self
            .rows
            .values()
            .filter(|row| polled(&row.mode) && row.alone.standing == Standing::Unproven)
            .map(|row| self.watched_ask(row))
            .collect();
        if !unproven.is_empty() {
            return Some(self.alone_job(Purpose::Proof, unproven));
        }
        if let Some(job) = self.size_job() {
            return Some(job);
        }
        // What waits by poll instants is due at the one its wait ends at.
        let soon = now + super::TICK;
        let mute = self.rows.values().find_map(|row| {
            let read = polled(&row.mode) || matches!(row.mode, Mode::Cov(..));
            let due = row.alone.mute.iter().find(|(_, until)| *until <= soon);
            let (property, _) = due.filter(|_| read && row.alone.joins())?;
            let ask = Ask {
                property: *property,
                ..self.watched_ask(row)
            };
            Some((*property, ask))
        });
        if let Some((property, ask)) = mute {
            return Some(self.alone_job(Purpose::Mute(property), vec![ask]));
        }
        if self.line.name_due(soon) {
            return Some(self.alone_job(Purpose::Name, vec![jobs::identity_ask()]));
        }
        let check_every = self.inner.options.check_every;
        let silent = self.rows.values().filter_map(|row| {
            let Standing::Silent { asked, wait } = row.alone.standing else {
                return None;
            };
            let due = match row.mode {
                Mode::Polled => asked + wait,
                Mode::Cov(..) => (asked + wait).max(row.checked? + check_every?),
                _ => return None,
            };
            (due <= soon).then_some((asked, row))
        });
        let (_, row) = silent.min_by_key(|(asked, _)| *asked)?;
        let ask = self.watched_ask(row);
        Some(self.alone_job(Purpose::Object, vec![ask]))
    }

    /// Ask `asks` alone, for `purpose`.
    fn alone_job(&mut self, purpose: Purpose, asks: Vec<Ask<u32>>) -> Job {
        let alive = self.line.presence() == Presence::Answering;
        let probes = self.probes(self.inner.options.silent_after);
        let inner = Arc::clone(&self.inner);
        let account = Arc::clone(&inner.account);
        let address = self.address.clone();
        let at = Instant::now();
        Box::pin(async move {
            let asked = asks::alone(inner, address, (asks, alive), probes);
            Done::Alone(purpose, at, charged(account, asked).await)
        })
    }

    /// The test of the limit the device's silence taught, if it is due: one
    /// request larger than that, of the points polled together. `None` too
    /// when they make none.
    fn size_job(&mut self) -> Option<Job> {
        let inner = Arc::clone(&self.inner);
        let client = &inner.client;
        if client.refused_rpm(&self.address) {
            return None;
        }
        let rows = self.together();
        let (batch, size) = largest(&rows, client.test_room(&self.address))?;
        if !client.take_size_test(&self.address, size) {
            return None;
        }
        let rows = batch.to_vec();
        let account = Arc::clone(&inner.account);
        let address = self.address.clone();
        Some(Box::pin(async move {
            let test = asks::large(inner, address, rows);
            Done::Sized(size, charged(account, test).await)
        }))
    }

    /// The test of a request of `size` properties came back.
    pub(super) fn sized(&mut self, size: usize, tested: Result<(), Error>) {
        let refused = match &tested {
            // Still too large, or lost: the limit stands until the next.
            Err(error) if unreachable(error) => return self.line.doubt(),
            Err(error) if failed_locally(error) => return,
            Err(error) => rpm_failure(error) == RpmFailure::TooLarge,
            Ok(()) => false,
        };
        self.answered();
        self.inner.client.size_tested(&self.address, size, refused);
    }

    /// Points asked alone at `at`, for `purpose`, came back as `found`.
    pub(super) fn asked_alone(&mut self, purpose: Purpose, at: Instant, found: asks::Alone) {
        let mut unanswered = None;
        for (process, reply) in found.replies {
            match reply {
                Reply::Answer(value) => {
                    self.answered();
                    self.alone_answered(purpose, process, value, at);
                }
                Reply::Nothing(error) => unanswered = Some((process, error)),
                // The client's own failure: no word of the device's, so it
                // is asked again when it is next due.
                Reply::Failed(_) => {}
            }
        }
        let Some((process, error)) = unanswered else {
            return;
        };
        self.line.doubt();
        if let Some(probed) = found.probed
            && self.take_probes(probed) != Some(true)
        {
            // The device's silence, not the object's.
            self.went_silent(&error.to_string());
            return;
        }
        match purpose {
            Purpose::Proof => self.object_silent(process, &error.to_string()),
            Purpose::Object => self.still_silent(process, at),
            Purpose::Name => self.line.nameless(),
            Purpose::Mute(property) => {
                if let Some(row) = self.rows.get_mut(&process) {
                    row.alone.silence([property], Instant::now());
                }
            }
        }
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
            Purpose::Mute(property) => row.alone.mute.retain(|(mute, _)| *mute != property),
            Purpose::Proof => {
                if matches!(row.mode, Mode::Polled) && row.alone.standing == Standing::Unproven {
                    row.alone.standing = Standing::Together;
                    row.alone.answered = Some(now);
                    let seq = &self.inner.registry.seq;
                    row.shared.read(seq, vec![(watched, value)], true, None);
                }
            }
            Purpose::Object if matches!(row.mode, Mode::Cov(..)) => {
                self.point_answered(process, now);
                let read = Some(vec![(watched, value)]);
                self.checked_read(process, read, polls::Asked { due: at, at });
            }
            Purpose::Object | Purpose::Name => self.point_answered(process, now),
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
    /// on, and, unless it is subscribed, unreachable for that.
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
        };
        if matches!(row.mode, Mode::Cov(..)) {
            return;
        }
        tracing::info!(
            "watch of {}: the device answers, but not for this point; asked alone from now on",
            row.shared.point
        );
        row.mode = Mode::Polled;
        row.resubscribe = None;
        row.capped = false;
        row.shared.lock().snapshot.why = Some(Why::Unanswered);
        let note = format!("the device answers, but not for this point: {error}");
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
        if let Standing::Silent { asked, wait } = &mut row.alone.standing {
            *asked = at;
            *wait = backoff.next(*wait);
        }
        if matches!(row.mode, Mode::Cov(..)) {
            self.checked_read(process, None, polls::Asked { due: at, at });
        } else {
            let error = Err(UNANSWERED.to_string());
            row.shared.sample(error, Via::Poll);
        }
    }
}

/// A sample of a silent object asked again.
const UNANSWERED: &str = "no answer for this point";
