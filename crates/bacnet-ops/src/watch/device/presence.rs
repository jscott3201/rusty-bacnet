//! Whether the device answers at all (#3188).
//!
//! A request left unanswered says nothing of why: the device may be gone,
//! one of its objects may never answer, or the request may be too large for
//! it. So a **probe** follows it: one small read of something else, sent
//! once. What the hub knows of the device meanwhile is its [`Presence`]:
//!
//! | State | Entered | What goes to the device |
//! |---|---|---|
//! | In doubt | at the start, nothing answered yet; and on the first request left unanswered | after a request left unanswered, the probes at once, one after another: any answer ends the doubt, and [`WatchOptions::silent_after`] unanswered in a row make the device silent |
//! | Answering | on any answer, an Error, a Reject or an Abort included; a router's refusal is none | everything |
//! | Silent | on the last of those probes | one probe after each wait of [`WatchOptions::poll_backoff`]; no poll, no start and no point asked alone; a cancel only as the module above says; a question that an announcement at the address cues still goes, as that is a sign of life |
//!
//! What follows an unanswered request is part of the job that sent it when
//! that is a poll, a start or a point asked alone, so the answer is known as
//! the job ends. After a cancel, or a question of which device answers, the
//! probes are a job of their own ([`Line::owed`]), which goes before
//! anything else.
//!
//! As the device turns silent every polled point is unreachable, and so is
//! every point waiting for its start, all at once ([`Device::went_silent`]).
//! They keep the reason they had. A subscribed point stays as it is until
//! its renewal fails: its notifications may still come, and only its check
//! reads due go on counting as failed, one with each probe unanswered.
//! Nothing else changes any of them while the device is silent, however
//! long that lasts. The first answer has it polled at once
//! ([`Device::came_back`]), and the starts waiting go after that poll.
//!
//! **A probe asks something the device has answered before**: its Device
//! object's Object_Identifier by the wildcard instance (a refusal is an
//! answer), which needs none of its other objects, and then a point's
//! watched property, the latest answered first and those the unanswered
//! request asked for last, as one may be why. When the device has answered
//! nothing yet, each probe takes another point, and the question by the
//! wildcard follows them. A target left unanswered when it was last asked
//! comes after all others, the longest ago first, so that no one of them
//! hides a device that is there ([`Device::probes`]). A point known to be a
//! silent object is asked only while the device is silent and everything
//! else was asked: when it is all that still answers, nothing else would
//! find that out.
//!
//! **Starts and cancels** wait for the next poll once one of them went
//! unanswered, or the device came back ([`Line::held`]), so requests to
//! silent objects never hold up the healthy points one after another.
//!
//! [`WatchOptions::silent_after`]: super::super::hub::WatchOptions::silent_after
//! [`WatchOptions::poll_backoff`]: super::super::hub::WatchOptions::poll_backoff

use std::cmp::Reverse;
use std::sync::Arc;
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use bytes::Bytes;
use tokio::time::Instant;

use super::super::Why;
use super::super::asks;
use super::super::hub::{Phase, Source};
use super::super::jobs::{self, Answer, CancelEnd, IDENTITY_ROW, Outcome, Restart, Started};
use super::super::options::Backoff;
use super::super::sample::Via;
use super::identity::Checked;
use super::{Device, Done, Job, Mode, Op, Row};
use crate::client::batch::MAX_BATCH;
use crate::client::batch::isolate::{self, Ask, Probed, Probes};
use crate::client::{REMEMBERED_FOR, failed_locally, unreachable};
use crate::device::confirm::named;
use crate::format::PropertyError;
use crate::limits::charged;

/// What the hub knows of whether the device answers: see the module's
/// table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Presence {
    /// Nothing was answered yet, or a request went unanswered since the
    /// last answer.
    #[default]
    InDoubt,
    /// Its last request was answered.
    Answering,
    /// No probe was answered: it is probed again after a wait.
    Silent,
}

/// Whether the device answers the question which instance it is, by the
/// wildcard instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Name {
    /// Not known.
    #[default]
    Open,
    /// It named itself, last then.
    Answered(Instant),
    /// It left requests that asked unanswered, and never named itself, or
    /// not since: the question is left out of its polls and starts until
    /// then, when it is asked alone once ([`alone`](super::alone)). The
    /// address isn't marked as refusing it, as it said nothing.
    LeftOut(Instant),
}

/// Whose silence a first read met.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Silence {
    /// No probe was answered either.
    Device,
    /// The device is there, but doesn't answer for the point.
    Object,
    /// The client failed a probe itself: it can't be told.
    Unknown,
}

/// A device's presence, and what waits for it.
#[derive(Debug, Default)]
pub(super) struct Line {
    presence: Presence,
    /// The probes that settle the doubt are to go before anything else.
    owed: bool,
    /// The wait after the last probe a silent device left unanswered, and
    /// when it ends.
    wait: Duration,
    until: Option<Instant>,
    /// A point arrived while the device is silent: the next probe goes
    /// without the wait.
    early: bool,
    /// A probe went first once a wait ended with a cancel queued, and
    /// wasn't answered: the cancel's turn is next, so a device that answers
    /// no read still sees it.
    cancel_turn: bool,
    /// No start or cancel goes before the next poll.
    held: bool,
    /// A poll went, or there was nothing to poll, since the last point was
    /// asked alone.
    pub(super) gap: bool,
    name: Name,
    /// When a request that asked which instance it is last went unanswered,
    /// the device being there or not.
    name_missed: Option<Instant>,
}

impl Line {
    pub(super) fn presence(&self) -> Presence {
        self.presence
    }

    pub(super) fn is_silent(&self) -> bool {
        self.presence == Presence::Silent
    }

    /// Whether the silent device's wait is still on.
    fn waits(&self, now: Instant) -> bool {
        self.is_silent() && !self.early && self.until.is_some_and(|until| until > now)
    }

    /// When a silent device is next probed, for the scheduler to wake at.
    pub(super) fn next(&self, now: Instant) -> Option<Instant> {
        self.until.filter(|until| self.is_silent() && *until > now)
    }

    /// A request went unanswered. While the device is silent that is no
    /// news.
    pub(super) fn doubt(&mut self) {
        if !self.is_silent() {
            self.presence = Presence::InDoubt;
        }
    }

    /// No start or cancel goes before the next poll.
    pub(super) fn hold(&mut self) {
        self.held = true;
    }

    /// Whether starts and cancels wait for the next poll.
    pub(super) fn held(&self) -> bool {
        self.held
    }

    /// A poll goes, or there is nothing to poll now.
    pub(super) fn polls(&mut self) {
        self.held = false;
        self.gap = true;
    }

    /// The device left a probe or a cancel unanswered: the next wait, longer
    /// than the last. A probe sent early leaves the wait it cut into.
    fn silence(&mut self, backoff: Backoff, now: Instant) {
        self.presence = Presence::Silent;
        self.owed = false;
        if std::mem::take(&mut self.early) && self.until.is_some_and(|until| until > now) {
            return;
        }
        self.wait = backoff.next(self.wait);
        self.until = Some(now + self.wait);
    }

    /// Whether the device may be asked, in a poll or a start, which
    /// instance it is.
    pub(super) fn may_name(&self) -> bool {
        !matches!(self.name, Name::LeftOut(_))
    }

    /// Whether it is to be asked that alone, by `now`.
    pub(super) fn name_due(&self, now: Instant) -> bool {
        matches!(self.name, Name::LeftOut(until) if until <= now)
    }

    /// The device named itself.
    pub(super) fn named(&mut self) {
        self.name = Name::Answered(Instant::now());
    }

    /// Whether it left the question unanswered when it was last asked;
    /// since when.
    fn name_doubtful(&self) -> Option<Instant> {
        let answered = match self.name {
            Name::Answered(at) => Some(at),
            _ => None,
        };
        doubtful(self.name_missed, answered)
    }

    /// A request that asked the device its name went unanswered, though the
    /// device is there. The question is left out from here, unless it
    /// answered that when it was last asked.
    pub(super) fn nameless(&mut self) {
        let now = Instant::now();
        let answers = matches!(self.name, Name::Answered(_)) && self.name_doubtful().is_none();
        self.name_missed = Some(now);
        if !answers {
            self.name = Name::LeftOut(now + REMEMBERED_FOR);
        }
    }
}

/// Since when a target is doubtful: it went unanswered at `missed`, after it
/// was last `answered`.
fn doubtful(missed: Option<Instant>, answered: Option<Instant>) -> Option<Instant> {
    missed.filter(|missed| answered.is_none_or(|answered| *missed > answered))
}

/// Whether `done` shows that the device at the scheduler's address answered
/// a request. A poll, probes and points asked alone say so themselves.
fn answered_by(done: &Done) -> bool {
    let said = |answer: &Answer| !matches!(answer, Answer::Silent | Answer::Failed);
    match done {
        Done::Started { started, .. } => {
            let first = matches!(started.first, Some(Ok(_)));
            let own = |error| !unreachable(error) && !failed_locally(error);
            first
                || match &started.outcome {
                    Outcome::Asked(asked) => asked.as_ref().err().is_none_or(own),
                    _ => false,
                }
        }
        Done::Cancelled(.., ended) => *ended == CancelEnd::Answered,
        Done::Left(_, answer) => said(answer),
        Done::Checked(checked) => match checked {
            Checked::Table(_) | Checked::Named(None) => false,
            Checked::Named(Some(_)) => true,
            Checked::Confirmed { answer, .. }
            | Checked::Probed(.., answer)
            | Checked::Alias { answer, .. } => said(answer),
            Checked::RestartTime(_, time) => *time != Restart::Silent,
        },
        // Sent to another address, or nothing sent.
        Done::Located(..) | Done::Arrived(..) => false,
        Done::Polled(_) | Done::Probes(_) | Done::Alone(..) | Done::Sized(..) => false,
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// Whether the device is silent and isn't due its next probe yet.
    pub(super) fn backing_off(&self) -> bool {
        self.line.waits(Instant::now())
    }

    /// Take in whether `done` shows the device answering.
    pub(super) fn heard_from(&mut self, done: &Done) {
        if answered_by(done) {
            self.answered();
        }
    }

    /// The device answered a request.
    pub(super) fn answered(&mut self) {
        let was = std::mem::replace(&mut self.line.presence, Presence::Answering);
        self.line.owed = false;
        if was == Presence::Silent {
            self.came_back();
        }
    }

    /// The device left a cancel or a question of the scheduler's own
    /// unanswered: the probes go next, or, silent already, it waits again.
    pub(super) fn left_unanswered(&mut self) {
        self.line.hold();
        // With nothing read of it there is nothing to find out: it counts
        // as silent, and the cancels left wait, or are dropped.
        if self.line.is_silent() || !self.watches() {
            let backoff = self.inner.options.poll_backoff;
            self.line.silence(backoff, Instant::now());
            return;
        }
        self.line.doubt();
        self.line.owed = true;
    }

    /// Whether any point is read or subscribed, or is to start: with none
    /// the device is not probed.
    fn watches(&self) -> bool {
        self.rows.values().any(Row::watched)
    }

    /// The silent device answered: it is polled at once, and the starts
    /// waiting go after that. The points whose renewals failed meanwhile are
    /// polled with the others, as its silence is why.
    fn came_back(&mut self) {
        tracing::info!("device at {} answers again", self.address);
        self.line.wait = Duration::ZERO;
        self.line.until = None;
        self.line.early = false;
        self.line.cancel_turn = false;
        self.line.hold();
        self.schedule.idle();
        for row in self.rows.values_mut() {
            row.alone.proven();
        }
    }

    /// The device answers nothing, its last probe ending with `error`: every
    /// polled point and every point waiting for its start is unreachable, it
    /// is probed again after a wait, and the hub asks where it went.
    pub(super) fn went_silent(&mut self, error: &str) {
        let backoff = self.inner.options.poll_backoff;
        let now = Instant::now();
        self.line.silence(backoff, now);
        let left = self.line.until.map_or(Duration::ZERO, |until| until - now);
        tracing::info!(
            "device at {} isn't answering; next try in {} s",
            self.address,
            left.as_secs()
        );
        for row in self.rows.values_mut().filter(|row| !row.removing) {
            row.unreached(&self.inner.registry.seq, error);
        }
        self.locate_all();
    }

    /// What was found once the first read of `process` went unanswered, as
    /// `started` says: whose silence it was, `None` when it was read after
    /// all, or answered at once. A silent device's other points are
    /// unreachable from here, whatever becomes of this one.
    pub(super) fn first_unanswered(
        &mut self,
        process: u32,
        started: &mut Started,
    ) -> Option<Silence> {
        let found = started.found.take()?;
        self.line.doubt();
        if let Some(row) = self.rows.get_mut(&process) {
            row.alone
                .silence(found.mute.iter().map(|(_, mute)| *mute), Instant::now());
        }
        match self.take_probes(found.probed) {
            None => Some(Silence::Unknown),
            Some(true) => found.silent.contains(&process).then_some(Silence::Object),
            Some(false) => {
                let first = started.first.as_ref();
                let error = first.and_then(|first| first.as_ref().err());
                self.went_silent(&error.map_or(SILENT.to_string(), ToString::to_string));
                Some(Silence::Device)
            }
        }
    }

    /// The start of `process` ended with its first read unanswered, whose
    /// `silence` that was found. On a silent device it waits for the device
    /// at the head of the starts queued; otherwise no other goes before the
    /// next poll.
    pub(super) fn start_unanswered(&mut self, process: u32, silence: Silence) {
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        match silence {
            Silence::Device => {
                row.mode = Mode::Queued;
                self.ops.push_front(Op::Start(process));
                return;
            }
            Silence::Object => self.object_silent(process, FIRST),
            Silence::Unknown => {
                row.alone.unproven();
                self.locate_all();
            }
        }
        self.line.hold();
    }

    /// A point arrives: on a silent device it is unreachable from the start,
    /// and the next probe goes now, as the start would have.
    pub(super) fn arrived_silent(&mut self, process: u32) {
        if !self.line.is_silent() {
            return;
        }
        self.line.early = true;
        if let Some(row) = self.rows.get_mut(&process) {
            row.unreached(&self.inner.registry.seq, SILENT);
        }
    }

    /// The job for a silent device's next request, or the probes that settle
    /// a doubt, if either is to go now.
    pub(super) fn probe_job(&mut self) -> Option<Job> {
        let now = Instant::now();
        let probes = if self.line.is_silent() {
            if self.line.waits(now) || !self.watches() {
                return None;
            }
            1
        } else if self.line.owed {
            self.inner.options.silent_after
        } else {
            return None;
        };
        let probes = self.probes(probes);
        let inner = Arc::clone(&self.inner);
        let account = Arc::clone(&inner.account);
        let address = self.address.clone();
        Some(Box::pin(async move {
            Done::Probes(charged(account, asks::probe(inner, address, probes)).await)
        }))
    }

    /// Whether a cancel goes in place of the silent device's next probe:
    /// the one before went first and wasn't answered, or there is nothing
    /// to probe for.
    pub(super) fn cancel_goes(&mut self) -> bool {
        let queued = self.ops.iter().any(|op| matches!(op, Op::Cancel { .. }));
        if !self.line.is_silent() || !queued || self.backing_off() {
            return false;
        }
        if !self.watches() {
            return true;
        }
        let turn = self.line.cancel_turn;
        self.line.cancel_turn = !turn;
        turn
    }

    /// What tells whether the device is there, by the module's order, once
    /// `count` go unanswered in a row.
    pub(super) fn probes(&self, count: u8) -> Probes<u32> {
        let count = usize::from(count);
        let mut targets = Vec::new();
        let mut doubtful = Vec::new();
        let refused = self.inner.client.wildcard_refused(&self.address);
        match self.line.name_doubtful() {
            Some(since) if !refused => doubtful.push((since, jobs::identity_ask())),
            _ => {
                let answers = refused || matches!(self.line.name, Name::Answered(_));
                let class = if answers { 0 } else { 3 };
                targets.push(((class, Reverse(None)), jobs::identity_ask()));
            }
        }
        for row in self.rows.values().filter(|row| row.watched()) {
            let answered = row.alone.answered;
            let since = match row.alone.silent_since() {
                None => self::doubtful(row.alone.missed, answered),
                Some(_) if !self.line.is_silent() => continue,
                Some(since) => row.alone.missed.max(Some(since)),
            };
            let ask = self.watched_ask(row);
            match since {
                Some(since) => doubtful.push((since, ask)),
                None => {
                    let class = if answered.is_some() { 1 } else { 2 };
                    targets.push(((class, Reverse(answered)), ask));
                }
            }
        }
        targets.sort_by_key(|(rank, _)| *rank);
        doubtful.sort_by_key(|(since, _)| *since);
        // Enough for one that no batch asked for with the others.
        targets.truncate(count + MAX_BATCH + 1);
        doubtful.truncate(count);
        Probes {
            targets: targets.into_iter().map(|(_, ask)| ask).collect(),
            doubtful: doubtful.into_iter().map(|(_, ask)| ask).collect(),
            count,
        }
    }

    /// One ReadProperty of what `row` watches.
    pub(super) fn watched_ask(&self, row: &Row) -> Ask<u32> {
        let point = &row.shared.point;
        Ask {
            key: row.shared.process,
            object: point.object,
            property: point.property(),
        }
    }

    /// What a run of [`probes`](Self::probes) found. Whether the device is
    /// there, `None` when the client itself failed one.
    pub(super) fn take_probes(&mut self, probed: Probed<u32>) -> Option<bool> {
        let now = Instant::now();
        for asked in probed.missed {
            self.line.doubt();
            match self.rows.get_mut(&asked) {
                Some(row) => row.alone.missed = Some(now),
                None if asked == IDENTITY_ROW => self.line.name_missed = Some(now),
                None => {}
            }
        }
        let (key, value) = match probed.end {
            isolate::ProbeEnd::Answered(key, value) => (key, value),
            isolate::ProbeEnd::Silent(_) => return Some(false),
            isolate::ProbeEnd::Failed(_) => return None,
        };
        self.answered();
        if key == IDENTITY_ROW {
            self.name_answered(value);
        } else {
            self.point_answered(key, now);
        }
        Some(true)
    }

    /// The device answered which instance it is with `value`, or refused to.
    pub(super) fn name_answered(&mut self, value: Result<Bytes, PropertyError>) {
        let rows = [(PropertyIdentifier::OBJECT_IDENTIFIER, value)];
        match named(&rows) {
            Some(found) => self.settle(found, None),
            None => self.inner.client.refuse_wildcard(&self.address),
        }
    }

    /// The probes of a job of their own came back.
    pub(super) fn probes_done(&mut self, probed: Probed<u32>) {
        let error = match &probed.end {
            isolate::ProbeEnd::Silent(error) => error.as_ref().map(ToString::to_string),
            isolate::ProbeEnd::Failed(error) => Some(error.to_string()),
            isolate::ProbeEnd::Answered(..) => None,
        };
        let error = error.unwrap_or_else(|| SILENT.to_string());
        match self.take_probes(probed) {
            Some(true) => {}
            Some(false) => {
                self.checks_missed();
                self.went_silent(&error);
            }
            // The client's own failure is no word of the device's: tried
            // again after the same wait, or as the next request.
            None if self.line.is_silent() => {
                let wait = Backoff::fixed(self.line.wait.max(super::TICK));
                self.line.silence(wait, Instant::now());
            }
            None => self.line.owed = false,
        }
    }
}

/// Why a start finds a point's object silent.
const FIRST: &str = "its first read went unanswered";

/// The note of a point that arrives on a silent device.
const SILENT: &str = "the device isn't answering";

impl Row {
    /// Whether the point is read or subscribed, or is to start.
    fn watched(&self) -> bool {
        let read = matches!(
            self.mode,
            Mode::Queued | Mode::Starting | Mode::Polled | Mode::Cov(..)
        );
        read && !self.removing
    }

    /// The device is silent, as `error` says: a polled point and one
    /// waiting for its start are unreachable, and each gets a sample that
    /// says so, with every probe unanswered as with a poll. The reason
    /// either had stays. A silent object keeps its state and note too, and a
    /// subscribed point everything.
    fn unreached(&mut self, seq: &std::sync::atomic::AtomicU64, error: &str) {
        let shared = &self.shared;
        match self.mode {
            Mode::Polled if !self.alone.is_silent() => {}
            Mode::Queued => {}
            _ => return,
        }
        self.alone.proven();
        {
            let mut entry = shared.lock();
            let why = &mut entry.snapshot.why;
            why.get_or_insert_with(|| Why::NoAnswer(error.to_string()));
        }
        let note = Some(error.to_string());
        shared.set_state(seq, Some(Source::Poll), Phase::Unreachable, note);
        shared.sample(Err(error.to_string()), Via::Poll);
    }
}
