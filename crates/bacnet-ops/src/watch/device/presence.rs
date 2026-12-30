//! Whether the device answers at all (#3188).
//!
//! A request left unanswered says nothing of why: the device may be gone,
//! one of its objects may never answer, or the request may be too large for
//! it. So a **probe** follows it: one small read of something else, sent as
//! often as the device's requests have to be ([`Tries`]), which is once for
//! nearly every device. What the hub knows of the device meanwhile is its
//! [`Presence`]:
//!
//! | State | Entered | What goes to the device |
//! |---|---|---|
//! | In doubt | at the start, nothing answered yet; and on the first request left unanswered | after a request left unanswered, the probes at once, one after another: any answer ends the doubt, and [`WatchOptions::silent_after`] unanswered in a row make the device silent |
//! | Answering | on any answer, an Error, a Reject or an Abort included; a router's refusal is none | everything |
//! | Silent | on the last of those probes | one probe after each wait of [`WatchOptions::poll_backoff`], every fourth in a row with all the attempts the client's settings allow (once an hour for an instance whose address others share: [`Device::silent_proof`]); no poll, no start and no point asked alone; a cancel only as the module above says; a question that an announcement at the address cues still goes, as that is a sign of life |
//!
//! One of them goes with every attempt the client's settings allow: the last
//! after a request for several points ([`groups`](super::groups)) of a device
//! that never answered. That request had them all in vain, for a silent point
//! or the question, so nothing has shown yet how often a slow device's requests
//! have to be sent.
//!
//! **After a first read** the question goes too if the only probe was for a
//! point the device never answered for ([`Device::first_probes`]): that may be
//! a silent one like the point before it, and the device be there.
//!
//! What follows an unanswered request is part of the job that sent it when
//! that is a poll, a start or a point asked alone, so the answer is known as
//! the job ends. After a cancel, or a question of which device answers, the
//! probes are a job of their own ([`Line::owed`]), which goes before
//! anything else.
//!
//! As the device turns silent every point is unreachable, all at once
//! ([`Device::went_silent`]), whether polled, waiting for its start or
//! subscribed. Those that have a reason keep it. Nothing changes any of them
//! while the device is silent, however long that lasts, but what becomes of
//! a subscription: it stands, and is renewed as before. A notification makes
//! its point live, and a renewal that fails has it polled, for that reason,
//! once the device is. No check read goes, so none counts as failed. The
//! first answer has the device polled at once ([`Device::came_back`]), the
//! subscribed points still cut off ([`Row::cut_off`]) read in the same
//! batches: that makes them live with no new subscription. The starts
//! waiting go after that poll.
//!
//! **Every second probe is the question which instance the device is**: its
//! Device object's Object_Identifier by the wildcard instance, which needs
//! none of its other objects, and to which a refusal is an answer. So a
//! device most of whose points never answer is found all the same. It goes
//! first after an unanswered request, but for two cases, where a point goes
//! first: the device left it unanswered when it was last asked, or never
//! answered it and the unanswered request asked it too ([`Goes`]). One that
//! never answers it would else be silent with the first of its objects that
//! is.
//!
//! **The probes between go to the points**, each for its watched property:
//! the latest answered first, then those the device never answered for, the
//! last watched first, as silent ones are often watched one after another, and
//! those the unanswered request asked for last, as one may be why. A point
//! left unanswered when it was last asked comes after all others, in the same
//! way, the longest ago first, so that no one of them hides a device that is
//! there ([`Device::probes`]). A point known to be a silent object is asked
//! only while the device is silent and every other was asked: when it is all
//! that still answers, nothing else would find that out.
//!
//! **A silent device** is probed on in the same turns
//! ([`Device::silent_probe`]). The probes that go with every attempt the
//! client's settings allow, for one that got slow in its silence, have turns
//! of their own, from the question; those for a point take the points one
//! after another, as that slowness left every one of them unanswered. One
//! that goes with no more than any other, as a unit waits behind a router
//! ([`contact`](crate::client::contact)), is still to go: the next probe
//! takes its place, for the next of its targets.
//!
//! **Where two ways lead to a silent device**, by an announcement and by its
//! last answer, they have turns of their own too. The contact counts those
//! by the probes left unanswered, and the way changes out of step with what
//! is asked and how long. So whatever a device answers since, by whichever
//! router and however late, one of any 16 probes in a row is that; if one of
//! them was cut short, it can take longer once. A point's turn is two of the
//! probes in full then, one each way.
//!
//! One that names itself in its polls and ignores the question asked alone
//! isn't known for that: each poll's answer counts for the question, so it
//! is the first probe the next time too. Where one probe is enough
//! ([`WatchOptions::silent_after`]), a poll that finds a silent object, or a
//! property that never answers, asked for alone once an hour, then makes the
//! device silent for one wait, until the next probe goes to a point.
//!
//! **Starts and cancels** wait for the next poll once a cancel went
//! unanswered, or the device came back ([`Line::held`]). Once a start did,
//! they wait only if another as long would not be over by then
//! ([`Device::starts_wait`]). So requests to silent objects never hold up
//! the healthy points one after another; and where the polls are far apart,
//! or no point is polled yet, the healthy ones behind them start soon. Nor
//! are the starts behind a lost one sent with all the client's attempts,
//! whatever polls go between them, until one is answered
//! ([`Line::start_goes`]).
//!
//! [`WatchOptions::silent_after`]: super::super::hub::WatchOptions::silent_after
//! [`WatchOptions::poll_backoff`]: super::super::hub::WatchOptions::poll_backoff

use std::cmp::Reverse;
use std::num::NonZeroU8;
use std::sync::Arc;
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use bytes::Bytes;
use tokio::time::Instant;

use super::super::Why;
use super::super::asks;
use super::super::hub::{Phase, Source};
use super::super::jobs::{self, Answer, CancelEnd, IDENTITY_ROW, Outcome, Restart, Round, Started};
use super::super::options::Backoff;
use super::super::sample::Via;
use super::super::support::NameAnswer;
use super::identity::Checked;
use super::naming::Naming;
use super::{Device, Done, Job, Mode, Op, Row};
use crate::client::batch::MAX_BATCH;
use crate::client::batch::isolate::{self, Ask, Goes, Probed, Probes, Question};
use crate::client::tries::{Attempts, Tries};
use crate::client::{REMEMBERED_FOR, failed_locally, unreachable};
use crate::device::confirm::{named, unnamed};
use crate::format::PropertyError;
use crate::limits::{Doubt, charged};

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

/// Whose silence a first read met.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Silence {
    /// No probe was answered either.
    Device,
    /// The device is there, but doesn't answer for the point.
    Object,
    /// The device is there, and the point has a second ask: its group is
    /// searched ([`groups`](super::groups)).
    Once,
    /// The client failed a probe itself: it can't be told.
    Unknown,
}

/// Every so manieth ask in a row goes with more attempts than the device's
/// requests need.
const IN_FULL: u32 = 4;

/// How long after one a silent instance whose address others share has the
/// next such probe.
pub(super) const HOUR: Duration = Duration::from_secs(3600);

/// Whether an ask of something goes so, `unanswered` in a row having been
/// left unanswered, of a silent device and a silent object alike: one that
/// got slow in its silence is found by that.
pub(super) fn in_full(unanswered: u32) -> bool {
    unanswered % IN_FULL == IN_FULL - 1
}

/// Whether a silent device's next probe is the question which instance it
/// is, `unanswered` in a row having been left unanswered: every second is,
/// going on from the last before it was silent, `name_last` if that was the
/// question. Those [`in_full`] have turns of their own, from the question,
/// the ones `cut_short` among them.
fn asks_name(unanswered: u32, cut_short: u32, name_last: bool) -> bool {
    let fulls = unanswered / IN_FULL;
    match in_full(unanswered) {
        true => (fulls + cut_short).is_multiple_of(2),
        false => ((unanswered - fulls) % 2 == 1) == name_last,
    }
}

/// A point a probe may ask for.
struct Target {
    /// Its class, the best first: one the device answered for, one it never
    /// did, and a silent object; and within a class the latest answered
    /// first.
    rank: (u8, Reverse<Option<Instant>>),
    /// Since when, if it went unanswered as it was last asked.
    doubtful: Option<Instant>,
    ask: Ask<u32>,
}

/// A device's presence, and what waits for it.
#[derive(Debug, Default)]
pub(super) struct Line {
    presence: Presence,
    /// It answered a request of the scheduler's, however long ago.
    pub(super) known: bool,
    /// The probes that settle the doubt are to go before anything else.
    owed: bool,
    /// The wait after the last probe a silent device left unanswered, and
    /// when it ends.
    wait: Duration,
    until: Option<Instant>,
    /// How many probes in a row it left unanswered since it is silent,
    /// those `cut_short` aside.
    unanswered: u32,
    /// How many of those that were to go [`in_full`] didn't, as a unit
    /// waited, since then.
    cut_short: u32,
    /// The ask of the job that ended last went so.
    pub(super) short: bool,
    /// The probe that is out is to go with every attempt.
    whole: bool,
    /// When the next is to, at an address that others share: an hour after
    /// the last went, or after the device turned silent.
    pub(super) hourly: Option<Instant>,
    /// The last probe it left unanswered before that was the question which
    /// instance it is.
    name_last: bool,
    /// How often its requests have to be sent.
    pub(super) tries: Tries,
    /// Whether the renewals of its points wait.
    pub(super) renewal_doubt: Doubt,
    /// Since when the next probe is to go without the wait: a point arrived
    /// while the device is silent, say.
    early: Option<Instant>,
    /// The same for a call ([`again`](super::again)).
    called: Option<Instant>,
    /// The probe that is out cut into the wait for that alone.
    for_call: bool,
    /// A probe went first once a wait ended with a cancel queued, and
    /// wasn't answered: the cancel's turn is next, so a device that answers
    /// no read still sees it.
    cancel_turn: bool,
    /// No start or cancel goes before the next poll.
    held: bool,
    /// How long the next start may take, by the last if that went
    /// unanswered, or by the ask that brought a silent object back: it goes
    /// only if that is over before the next poll. `None` once one went.
    start_takes: Option<Duration>,
    /// A start went unanswered, the device being there, and none that waited
    /// behind it was answered yet.
    starts_short: bool,
    /// A poll went, or there was nothing to poll, since the last point was
    /// asked alone.
    pub(super) gap: bool,
    /// The last ask in a gap was for something the polls leave out, ask in
    /// two or in smaller requests, not for a silent object: one of those
    /// goes next, if it is due.
    pub(super) asked_left_out: bool,
    /// Since when the asks of the gaps are put off, with none sent
    /// ([`job`](super::job)).
    pub(super) made_room: Option<Instant>,
    /// What is known of how it answers the question which instance it is.
    pub(super) name: Naming,
}

impl Line {
    /// For a device whose requests have to be sent as often as `tries` say.
    pub(super) fn new(tries: &Tries) -> Self {
        Self {
            tries: tries.clone(),
            ..Self::default()
        }
    }

    pub(super) fn presence(&self) -> Presence {
        self.presence
    }

    pub(super) fn is_silent(&self) -> bool {
        self.presence == Presence::Silent
    }

    /// Whether the silent device's wait is still on.
    fn waits(&self, now: Instant) -> bool {
        self.is_silent()
            && self.early.is_none()
            && self.called.is_none()
            && self.until.is_some_and(|until| until > now)
    }

    /// How many asks in a row went unanswered, now that one more did after
    /// `unanswered` of them. One that was to go [`in_full`] and didn't isn't
    /// counted, so the next is to go so.
    pub(super) fn one_more(&self, unanswered: u32) -> u32 {
        match self.short && in_full(unanswered) {
            true => unanswered,
            false => unanswered + 1,
        }
    }

    /// The silent device's next probe goes without the wait, which goes on
    /// if it isn't answered.
    pub(super) fn probe_now(&mut self) {
        self.early.get_or_insert_with(Instant::now);
    }

    /// The same for a call.
    pub(super) fn probe_for_call(&mut self) {
        self.called.get_or_insert_with(Instant::now);
    }

    /// Whether only a call has the silent device's next request go at `now`:
    /// the hub's own waits still.
    fn cuts_for_call(&self, now: Instant) -> bool {
        let waits = self.until.is_some_and(|until| until > now);
        self.called.is_some() && self.early.is_none() && waits
    }

    /// The silent device's probe is to go at `now`.
    fn probe_goes(&mut self, now: Instant) {
        self.for_call = self.cuts_for_call(now);
    }

    /// Since when the silent device's probe is to go, once it is.
    pub(super) fn waited(&self) -> Option<Instant> {
        let early = self.early.into_iter().chain(self.called);
        early.chain(self.until).min()
    }

    /// The probe that was to go doesn't yet: it still is the next to. One for a
    /// call had no turn of the hub's own.
    pub(super) fn probe_put_off(&mut self) {
        if !std::mem::take(&mut self.for_call) {
            self.cancel_turn = false;
        }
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

    /// A start goes: how often its first read is sent. All the client's
    /// settings allow, but behind one that went unanswered on a device that
    /// is there, as often as the device's requests have to be: the next
    /// points may never answer either, and each is asked alone too before
    /// it counts as silent. That lasts until one is answered, the device
    /// was silent, or no start waits any more ([`Line::starts_whole`]), and
    /// isn't for a point that `answers` ([`Alone::answers`]). Behind a
    /// router the hub repeats the read, sent once at a time for a quick
    /// device; a point that was just `heard` after so many attempts has as
    /// many at a time.
    ///
    /// [`Alone::answers`]: super::alone::Alone::answers
    pub(super) fn start_goes(&mut self, answers: bool, heard: Option<NonZeroU8>) -> Attempts {
        self.start_takes = None;
        match self.starts_short && !answers {
            true => Attempts::Most(self.tries.needed()),
            false => heard.map_or(Attempts::Budget, Attempts::Turns),
        }
    }

    /// The start that went took `took` and was left unanswered, the device
    /// being `there` as a probe told: the next may be too.
    pub(super) fn start_lost(&mut self, took: Duration, there: bool) {
        self.start_takes = Some(took);
        self.starts_short = there;
    }

    /// The next start has every attempt the client's settings allow.
    pub(super) fn starts_whole(&mut self) {
        self.starts_short = false;
    }

    /// A silent object answered an ask that took `took`, and starts again:
    /// its first read and its subscription may each take as long.
    pub(super) fn start_again(&mut self, took: Duration) {
        self.start_takes = Some(2 * took);
    }

    /// A poll goes, or there is nothing to poll now.
    pub(super) fn polls(&mut self) {
        self.held = false;
        self.start_takes = None;
        self.gap = true;
    }

    /// Another device answers in place of the points', which are probed for as
    /// those of a silent device are: from the first wait on if that is news.
    /// It said so to a probe sent early as well as to any, so the next is a
    /// whole wait away. But one that went for a call ([`probe_for_call`]) is
    /// as if it hadn't: `true`, and the wait it cut into goes on, or what
    /// brought the next forward since stands.
    ///
    /// [`probe_for_call`]: Self::probe_for_call
    pub(super) fn replaced(&mut self, backoff: Backoff, now: Instant, first: bool) -> bool {
        (self.unanswered, self.cut_short) = (0, 0);
        if !first && self.leaves_wait(now) {
            return true;
        }
        self.early = None;
        if first {
            (self.wait, self.until) = (Duration::ZERO, None);
            self.cancel_turn = false;
        }
        self.silence(backoff, now);
        false
    }

    /// Whether the probe that ended by `now` went for a call alone, and so
    /// leaves the wait it cut into, or what brought the next forward since.
    fn leaves_wait(&mut self, now: Instant) -> bool {
        self.called = None;
        let waits = self.early.is_some() || self.until.is_some_and(|until| until > now);
        std::mem::take(&mut self.for_call) && waits
    }

    /// The wait that begins `now` ends no later than the hour does.
    pub(super) fn by_the_hour(&mut self, now: Instant) {
        let hour = self.hourly.filter(|hour| *hour > now);
        self.until = self.until.map(|until| until.min(hour.unwrap_or(until)));
    }

    /// The device left a probe or a cancel unanswered: the next wait, longer
    /// than the last. A probe sent early leaves the wait it cut into.
    fn silence(&mut self, backoff: Backoff, now: Instant) {
        if !self.is_silent() {
            self.hourly = Some(now + HOUR);
        }
        self.presence = Presence::Silent;
        self.owed = false;
        if self.leaves_wait(now) {
            return;
        }
        if self.early.take().is_some() && self.until.is_some_and(|until| until > now) {
            return;
        }
        self.wait = backoff.next(self.wait);
        self.until = Some(now + self.wait);
    }
}

/// Since when a target is doubtful: it went unanswered at `missed`, after it
/// was last `answered`.
pub(super) fn doubtful(missed: Option<Instant>, answered: Option<Instant>) -> Option<Instant> {
    missed.filter(|missed| answered.is_none_or(|answered| *missed > answered))
}

/// Whether `done` shows that the device at the scheduler's address answered
/// a request. A poll, probes and points asked alone say so themselves.
fn answered_by(done: &Done) -> bool {
    let said = |answer: &Answer| match answer {
        Answer::Silent | Answer::Failed | Answer::Together(_) | Answer::Announced(_) => false,
        Answer::Is(_) | Answer::Has(_) | Answer::Not | Answer::Unclear => true,
    };
    match done {
        Done::Started(_, started) if started.unproven.is_some() => false,
        Done::Started(_, started) => {
            let first = matches!(started.first, Some(Ok(_)));
            let own = |error| !unreachable(error) && !failed_locally(error);
            first
                || match &started.outcome {
                    Outcome::Asked(asked) => asked.as_ref().err().is_none_or(own),
                    _ => false,
                }
        }
        Done::Grouped(grouped) => grouped.answered,
        Done::Served(served) => served.answered,
        Done::Cancelled(.., ended) => *ended == CancelEnd::Answered,
        Done::Left(_, answer) => said(answer),
        Done::Checked(checked) => match checked {
            Checked::Table(_) => false,
            Checked::Named(asked) => !matches!(asked, NameAnswer::Silent | NameAnswer::Unasked),
            Checked::Confirmed { answer, .. }
            | Checked::Probed(.., answer)
            | Checked::Alias { answer, .. } => said(answer),
            Checked::RestartTime(_, time) => {
                !matches!(time, Restart::Silent | Restart::Unproven(_))
            }
        },
        // Sent to another address, or nothing sent.
        Done::Located(..) | Done::Arrived(..) => false,
        Done::Other(_) => false,
        Done::Polled(_) | Done::Probes(_) | Done::Alone(..) | Done::Tested(..) => false,
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// Whether the device is silent and isn't due its next probe yet.
    pub(super) fn backing_off(&self) -> bool {
        self.line.waits(Instant::now())
    }

    /// Take in whether `done` shows the device answering.
    pub(super) fn heard_from(&mut self, done: &Done) {
        match done {
            // Something is there, and the next probe tells whether it is the
            // points' device. If none is to go, the renewals that wait for an
            // answer have it.
            Done::Cancelled(.., CancelEnd::Answered) if self.exact.is_some() => {
                match self.line.is_silent() {
                    true => self.line.probe_now(),
                    false => self.line.renewal_doubt.ends(),
                }
            }
            done if answered_by(done) => self.answered(),
            _ => {}
        }
    }

    /// The device answered a request, with its proof if the points name it.
    pub(super) fn answered(&mut self) {
        self.there();
        self.proven();
    }

    /// Something answered a request of this scheduler's at the address. So a
    /// renewal of its points would be answered too, whoever that is.
    pub(super) fn there(&mut self) {
        let was = std::mem::replace(&mut self.line.presence, Presence::Answering);
        self.line.known = true;
        self.line.owed = false;
        self.line.name_last = false;
        self.line.renewal_doubt.ends();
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

    /// Whether any point is read or subscribed, is to start, or waits for
    /// the device's name, or for the device: with none the device is not
    /// probed.
    pub(super) fn watches(&self) -> bool {
        let mut rows = self.rows.values();
        rows.any(|row| row.watched() || row.waits_for_name()) || self.waits_for_device()
    }

    /// The silent device answered: it is polled at once, its subscribed
    /// points cut off too, and the starts waiting go after that. The points
    /// whose renewals failed meanwhile are polled with the others, as its
    /// silence is why.
    fn came_back(&mut self) {
        tracing::info!("device at {} answers again", self.address);
        self.line.wait = Duration::ZERO;
        self.line.until = None;
        (self.line.unanswered, self.line.cut_short) = (0, 0);
        (self.line.early, self.line.called) = (None, None);
        self.line.for_call = false;
        self.line.cancel_turn = false;
        self.line.starts_whole();
        self.line.hold();
        self.schedule.idle();
        for row in self.rows.values_mut() {
            row.alone.proven();
            row.alone.cut = row.cut_off();
        }
        let limits = self.inner.client.limits();
        limits.answers_again(self.address.network());
    }

    /// The device answers nothing, its last probe ending with `error`: every
    /// point is unreachable, it is probed again after a wait, and the hub
    /// asks where it went. A subscribed point a notification made live since
    /// the device is silent stays so.
    pub(super) fn went_silent(&mut self, error: &str) {
        let backoff = self.inner.options.poll_backoff;
        let turns = !self.line.is_silent();
        let now = Instant::now();
        self.trials_end();
        self.line.silence(backoff, now);
        self.line.renewal_doubt.begins();
        self.search.forget();
        self.service.forget();
        self.ops.retain(|op| !matches!(op, Op::Service(_)));
        let left = self.line.until.map_or(Duration::ZERO, |until| until - now);
        tracing::info!(
            "device at {} isn't answering; next try in {} s",
            self.address,
            left.as_secs()
        );
        let seq = &self.inner.registry.seq;
        for row in self.rows.values_mut().filter(|row| !row.removing) {
            // Not read since the device was silent before, it is cut off
            // still, and unreachable for what the device does now.
            let still = row.cut_off() && !row.alone.is_silent();
            if turns && matches!(row.mode, Mode::Cov(..)) {
                row.alone.cut = true;
                row.shared.cut(seq, error);
            }
            if still && turns {
                let (source, note) = (Some(Source::Cov), Some(error.to_string()));
                row.shared.set_state(seq, source, Phase::Unreachable, note);
            }
            row.unreached(seq, error);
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
        self.missed(&found.asked.0, found.asked.1);
        let once = self.search.asked(process);
        if let Some(size) = found.missed
            && once.is_none_or(|once| size > once.answered)
        {
            self.service.in_vain(process);
            // Of a second ask, the first was what went unanswered.
            self.batch_missed((size, 0), once.map_or(found.asked.1, |once| once.at));
        }
        if let Some(row) = self.rows.get_mut(&process) {
            let mute = found.mute.iter().map(|(_, mute)| *mute);
            row.alone.silence(mute, Instant::now() + REMEMBERED_FOR);
        }
        match self.take_all(found.probed) {
            None => Some(Silence::Unknown),
            Some(true) if found.silent.contains(&process) => Some(Silence::Object),
            Some(true) => {
                let first = self.search.round(process) == Some(Round::First);
                (first && found.unasked.contains(&process)).then_some(Silence::Once)
            }
            Some(false) => {
                let first = started.first.as_ref();
                let error = first.and_then(|first| first.as_ref().err());
                let error = error.map_or(SILENT.to_string(), ToString::to_string);
                self.went_silent(&error);
                Some(Silence::Device)
            }
        }
    }

    /// A request that asked for the points of `processes` was given up `at`
    /// then, or sent, and one of them may be why: the probes go to others
    /// first. That is before the probes that followed it, so one of these
    /// points that a probe asked for too comes last. One read since isn't
    /// doubtful for it ([`doubtful`]).
    pub(super) fn missed(&mut self, processes: &[u32], at: Instant) {
        for process in processes {
            if let Some(row) = self.rows.get_mut(process) {
                row.alone.missed = Some(at);
            }
        }
    }

    /// Whether starts and cancels wait for the next poll: it tells whether
    /// the device is there, or the next start may hold it up.
    pub(super) fn starts_wait(&self) -> bool {
        let takes = self.line.start_takes;
        let held = self.line.held || takes.is_some_and(|takes| !self.in_time(takes));
        held && !self.rows.is_empty()
    }

    /// How long an ask that is left unanswered takes, sent as often as the
    /// device's requests have to be.
    pub(super) fn one_ask(&self) -> Duration {
        let needed = u32::from(self.line.tries.needed().get());
        self.inner.client.low_level().apdu_timeout() * needed
    }

    /// Whether something that takes `takes`, going now, is over before the
    /// next poll is due. With nothing to poll, none is.
    pub(super) fn in_time(&self, takes: Duration) -> bool {
        let now = Instant::now();
        let next = self.poll_next(now);
        !self.reads_any() || next.is_some_and(|due| now + takes <= due)
    }

    /// The start of `process`, which took `took`, ended with its first read
    /// unanswered, whose `silence` that was found. On a silent device it
    /// waits for the device at the head of the starts queued.
    pub(super) fn start_unanswered(&mut self, process: u32, silence: Silence, took: Duration) {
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
            // Taken before ([`Device::started`]).
            Silence::Once => return,
            Silence::Unknown => {
                row.alone.unproven();
                self.locate_all();
            }
        }
        self.line.start_lost(took, silence == Silence::Object);
    }

    /// A point arrives: on a silent device it is unreachable from the start,
    /// and the next probe goes now, as the start would have.
    pub(super) fn arrived_silent(&mut self, process: u32) {
        if !self.line.is_silent() {
            return;
        }
        if self.is_replaced() {
            // It waits for the device with the others.
            self.ops
                .retain(|op| !matches!(op, Op::Start(start) if *start == process));
            return self.give_up_replaced(process);
        }
        self.line.probe_now();
        if let Some(row) = self.rows.get_mut(&process) {
            row.unreached(&self.inner.registry.seq, SILENT);
        }
    }

    /// The job for a silent device's next request, or the probes that settle
    /// a doubt, if either is to go now.
    pub(super) fn probe_job(&mut self) -> Option<Job> {
        let now = Instant::now();
        let silent = self.line.is_silent();
        let mut turn = None;
        let probes = if silent {
            if self.line.waits(now) || !self.watches() {
                self.no_turn();
                return None;
            }
            self.line.probe_goes(now);
            let Some(its) = self.probe_turn(now) else {
                self.line.probe_put_off();
                return None;
            };
            turn = its;
            let probes = self.silent_probe();
            self.line.whole = probes.in_full;
            probes
        } else if self.line.owed || self.proof_due(now) {
            self.probes(self.inner.options.silent_after)
        } else {
            self.no_turn();
            return None;
        };
        let inner = Arc::clone(&self.inner);
        let account = Arc::clone(&inner.account);
        let place = self.place();
        let probe = async move {
            let _turn = turn;
            Done::Probes(charged(account, asks::probe(inner, place, probes)).await)
        };
        // Another device answers for one that is replaced.
        Some(match silent && !self.is_replaced() {
            true => self.quiet_job(probe),
            false => self.job(probe),
        })
    }

    /// Whether a cancel goes in place of the silent device's next probe:
    /// the one before went first and wasn't answered, or there is nothing
    /// to probe for. None does for a call: that asks for a probe, and a cancel
    /// left unanswered starts the next, longer wait.
    pub(super) fn cancel_goes(&mut self) -> bool {
        let queued = self.ops.iter().any(|op| matches!(op, Op::Cancel { .. }));
        if !self.line.is_silent() || !queued || self.backing_off() {
            return false;
        }
        if self.line.cuts_for_call(Instant::now()) {
            return false;
        }
        if !self.watches() {
            return true;
        }
        let turn = self.line.cancel_turn;
        self.line.cancel_turn = !turn;
        turn
    }

    /// The question which instance the device is, and when it goes.
    fn question(&self) -> Question<u32> {
        let refused = self.inner.client.wildcard_refused(&self.address);
        let answered = refused || self.line.name.answered.is_some();
        Question {
            ask: jobs::identity_ask(),
            goes: match self.line.name_doubtful() {
                Some(_) => Goes::Second,
                // Failed in a poll, it may still go unanswered alone.
                None if answered && !self.line.untried() => Goes::First,
                None => Goes::Unasked,
            },
        }
    }

    /// The points the device may be asked for to tell whether it is there;
    /// its silent objects only while it is silent itself.
    fn targets(&self) -> Vec<Target> {
        let watched = self.rows.values().filter(|row| row.watched());
        let points = watched.filter_map(|row| {
            let answered = row.alone.answered;
            let (class, doubtful) = match row.alone.silent_since() {
                None => {
                    let class = if answered.is_some() { 0 } else { 1 };
                    (class, doubtful(row.alone.missed, answered))
                }
                Some(_) if !self.line.is_silent() => return None,
                Some(since) => (2, row.alone.missed.max(Some(since))),
            };
            Some(Target {
                rank: (class, Reverse(answered)),
                doubtful,
                ask: self.watched_ask(row),
            })
        });
        points.collect()
    }

    /// What tells whether the device is there, by the module's order, once
    /// `count` go unanswered in a row.
    pub(super) fn probes(&self, count: u8) -> Probes<u32> {
        if let Some(proofs) = self.proofs(count, false) {
            return proofs;
        }
        let count = usize::from(count);
        let (mut doubtful, mut targets): (Vec<_>, Vec<_>) = self
            .targets()
            .into_iter()
            .partition(|target| target.doubtful.is_some());
        // Those that never answer are often watched one after another, so of
        // the points never heard the last is the likelier to answer.
        let last = |target: &Target| target.rank.1.0.is_none().then_some(Reverse(target.ask.key));
        targets.sort_by_key(|target| (target.rank, last(target)));
        doubtful.sort_by_key(|target| target.doubtful);
        // Enough for one that no batch asked for with the others.
        targets.truncate(count + MAX_BATCH);
        doubtful.truncate(count + MAX_BATCH);
        let asks = |targets: Vec<Target>| targets.into_iter().map(|target| target.ask).collect();
        Probes {
            question: Some(self.question()),
            targets: asks(targets),
            doubtful: asks(doubtful),
            count,
            in_full: false,
            unheard: Vec::new(),
            tries: self.line.tries.clone(),
        }
    }

    /// [`probes`](Self::probes) for a first read, as many as make a device
    /// silent. The question goes too after one for a point never heard.
    pub(super) fn first_probes(&self) -> Probes<u32> {
        let mut probes = self.probes(self.inner.options.silent_after);
        let unheard = |ask: &Ask<u32>| {
            let row = self.rows.get(&ask.key);
            row.is_some_and(|row| row.alone.answered.is_none())
        };
        let targets = probes.targets.iter().chain(&probes.doubtful);
        probes.unheard = targets
            .filter(|ask| unheard(ask))
            .map(|ask| ask.key)
            .collect();
        probes
    }

    /// The silent device's next probe: the question which instance it is
    /// every second time ([`asks_name`]), as however many of its objects are
    /// gone, it may answer that, and one point by the module's order between
    /// them. Each [`IN_FULL`]th in a row has every attempt the client's
    /// settings allow: those take the points in turn, whether doubtful or
    /// not, so none that never answers has them all.
    fn silent_probe(&self) -> Probes<u32> {
        let (before, cut_short) = (self.line.unanswered, self.line.cut_short);
        let in_full = in_full(before);
        if let Some(proof) = self.silent_proof(in_full) {
            return proof;
        }
        let mut targets = match asks_name(before, cut_short, self.line.name_last) {
            true => Vec::new(),
            false => self.targets(),
        };
        let turn = if in_full {
            // The same order each time: nothing answers meanwhile. Where two
            // ways are tried in turn, a point has as many turns.
            targets.sort_by_key(|target| target.rank);
            let turn = (before / IN_FULL + cut_short) / 2;
            usize::try_from(turn / self.slot.contact.ways()).unwrap_or(0)
        } else {
            targets.sort_by_key(|target| (target.doubtful, target.rank));
            0
        };
        let point = match targets.len() {
            0 => None,
            points => Some(targets.swap_remove(turn % points).ask),
        };
        Probes {
            question: point.is_none().then(|| self.question()),
            targets: point.into_iter().collect(),
            doubtful: Vec::new(),
            count: 1,
            in_full,
            unheard: Vec::new(),
            tries: self.line.tries.clone(),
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

    /// What runs of [`probes`](Self::probes) found, one after another, as
    /// [`take_probes`](Self::take_probes) says of the last.
    pub(super) fn take_all(&mut self, probed: Vec<Probed<u32>>) -> Option<bool> {
        let runs = probed.into_iter();
        runs.fold(None, |_, probed| self.take_probes(probed))
    }

    /// What a run of [`probes`](Self::probes) found. Whether the device is
    /// there, `None` when the client itself failed one. So it is if it answered
    /// without proving to be the points', which the caller looks at first
    /// ([`Device::judged`]).
    pub(super) fn take_probes(&mut self, probed: Probed<u32>) -> Option<bool> {
        let now = Instant::now();
        for asked in probed.missed {
            if !self.line.is_silent() {
                self.line.name_last = asked == IDENTITY_ROW;
            }
            self.line.doubt();
            match self.rows.get_mut(&asked) {
                Some(row) => row.alone.missed = Some(now),
                None if asked == IDENTITY_ROW => self.line.name.missed = Some(now),
                None => {}
            }
        }
        let (key, value) = match probed.end {
            isolate::ProbeEnd::Answered(key, value) => (key, value),
            isolate::ProbeEnd::Proved(proved) => {
                if proved.is_ok() {
                    self.answered();
                }
                return Some(true);
            }
            isolate::ProbeEnd::Silent(_) => return Some(false),
            isolate::ProbeEnd::Failed(_) => return None,
        };
        self.answered();
        self.service
            .heard(Some(key).filter(|key| *key != IDENTITY_ROW));
        if !self.search.is_over() {
            self.search_begins();
        }
        if key == IDENTITY_ROW {
            self.name_answered(value);
        } else {
            self.point_answered(key, now);
        }
        Some(true)
    }

    /// The device answered which instance it is with `value`, or didn't say.
    pub(super) fn name_answered(&mut self, value: Result<Bytes, PropertyError>) {
        let rows = [(PropertyIdentifier::OBJECT_IDENTIFIER, value)];
        match named(&rows) {
            Some(found) => self.settle(found, None),
            None if self.inner.client.unnamed(&self.address, &unnamed(&rows)) => {
                self.name_refused(true);
            }
            None => self.name_unsaid(true),
        }
    }

    /// The probes of a job of their own came back, whose first `went` then.
    pub(super) fn probes_done(&mut self, probed: Probed<u32>, went: Instant) {
        if let Some(why) = probed.end.unproven() {
            return self.judged(why);
        }
        let error = match &probed.end {
            isolate::ProbeEnd::Silent(error) => error.as_ref(),
            isolate::ProbeEnd::Failed(error) => Some(error),
            isolate::ProbeEnd::Answered(..) | isolate::ProbeEnd::Proved(_) => None,
        };
        let error = error.map_or(SILENT.to_string(), ToString::to_string);
        match self.take_probes(probed) {
            Some(true) => {}
            Some(false) => {
                if self.line.is_silent() {
                    if self.line.whole && !self.line.short {
                        self.line.hourly = Some(went + HOUR);
                    }
                    let unanswered = self.line.one_more(self.line.unanswered);
                    self.line.cut_short += u32::from(unanswered == self.line.unanswered);
                    self.line.unanswered = unanswered;
                }
                self.went_silent(&error);
                self.probe_hourly();
            }
            // The client's own failure is no word of the device's: tried
            // again after the same wait, or as the next request.
            None if self.line.is_silent() => {
                let wait = Backoff::fixed(self.line.wait.max(super::TICK));
                self.line.silence(wait, Instant::now());
            }
            None => {
                self.line.owed = false;
                self.proof_failed();
            }
        }
    }
}

/// Why a start finds a point's object silent.
const FIRST: &str = "its first read went unanswered";

/// The note of a point that arrives on a silent device.
const SILENT: &str = "the device isn't answering";

impl Row {
    /// Whether the point names its device by the address.
    pub(super) fn pinned(&self) -> bool {
        self.shared.point.device.address().is_some()
    }

    /// Whether the point is read or subscribed, or is to start.
    pub(super) fn watched(&self) -> bool {
        let read = matches!(
            self.mode,
            Mode::Queued | Mode::Starting | Mode::Polled | Mode::Cov(..)
        );
        read && !self.removing
    }

    /// Whether the point is subscribed and was cut off as its device turned
    /// silent, and neither read nor notified since.
    pub(super) fn cut_off(&self) -> bool {
        self.alone.cut && matches!(self.mode, Mode::Cov(..)) && self.shared.cut_off()
    }

    /// The device is silent, as `error` says: a polled point and one waiting
    /// for its start are unreachable, and each gets a sample that says so,
    /// with every probe unanswered as with a poll. The reason either had
    /// stays. A silent object keeps its state and note too.
    pub(super) fn unreached(&mut self, seq: &std::sync::atomic::AtomicU64, error: &str) {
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

#[cfg(test)]
mod tests;
