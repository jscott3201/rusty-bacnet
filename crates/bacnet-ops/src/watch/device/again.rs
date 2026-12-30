//! The reads that a call asks for
//! ([`WatchControl::read_again`](super::super::WatchControl::read_again),
//! #3232).
//!
//! | The point | Is read |
//! |---|---|
//! | read with the others | in a poll that goes at once: the device's next, brought forward with all that is in it ([`Device::poll_next`]). Subscribed, it is in that as a check read, whether checks go or not |
//! | silent alone | in its next turn after a poll, without the rest of its wait |
//! | of a silent device | as the device answers. The next probe goes at once for that, but no sooner than [`APART`] after the last that a call brought forward |
//! | waiting for its start | by that |
//! | given up, as another device answers for its instance ([`exact`](super::exact)) | as the proof holds. The next proof goes at once for that, under the same limit. Refuted, it changes nothing: neither the point nor when the hub's own next proof goes |
//! | given up for good | not at all |
//!
//! Any read of a point that goes after a call serves that ([`shared`]), and so
//! does one that fails. A point that a poll didn't come to is in the next,
//! which isn't brought forward for it: what kept the poll from it would hold
//! up the others again and again.
//!
//! **What it changes.** The next polls, and the next check read of the point,
//! are counted from this read. It asks for the object's COV_Increment too if
//! that isn't known, as nothing but the checks asks for it otherwise, and for
//! an hour not again if the device leaves that unanswered. While it isn't
//! known, the value says nothing of the subscription, and the hub's own check
//! read is due when it was. A
//! subscription is found silent by a check that is due and never by a read
//! that a call asked for: two calls in a row leave a notification no time to
//! come ([`Shared::check`]).
//!
//! [`shared`]: super::super::shared
//! [`Shared::check`]: super::super::shared::Shared::check

use std::collections::BTreeSet;
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use tokio::time::Instant;

use super::super::asks;
use super::super::jobs;
use super::super::options::Reads;
use super::super::shared::by_increment;
use super::alone::Purpose;
use super::{Device, Done, Mode, Row};
use crate::client::REMEMBERED_FOR;
use crate::client::batch::isolate::Reply;
use crate::client::batch::{Asked, BatchRow};

/// How far apart the probes that calls bring forward are at least: those of a
/// silent device, and the proofs while another answers for the instance. A
/// scheduler has one or the other, so the limit is one.
const APART: Duration = Duration::from_secs(10);

/// The object's COV_Increment, as a read asks for it.
const INCREMENT: Asked = (PropertyIdentifier::COV_INCREMENT, None);

/// What a scheduler knows of the calls for one point.
#[derive(Debug, Default)]
pub(super) struct Again {
    /// The last call that a read of the point served.
    served: u64,
    /// The last that a poll was to serve, whether it came to the point or not.
    tried: u64,
    /// When a poll last checked the point for a call.
    checked: Option<Instant>,
    /// The object left its COV_Increment unanswered: it isn't asked for it
    /// until then.
    unmeasured: Option<Instant>,
}

/// What a scheduler knows of the calls for its points.
#[derive(Debug, Default)]
pub(super) struct Calls {
    /// The last call before the first request of the job that ended last.
    pub(super) joined: u64,
    /// The points in the poll that is out.
    pub(super) polled: Vec<u32>,
    /// The last call that a request to the device went after, for as long as
    /// that is silent.
    asked: u64,
    /// The next probe goes for a call.
    cued: bool,
    /// When the last that did went.
    went: Option<Instant>,
}

impl Row {
    /// Whether a call waits for a read of the point.
    pub(super) fn is_owed(&self) -> bool {
        self.shared.asked_again() > self.again.served
    }

    /// Whether the next poll is to go at once for the point.
    fn wants_poll(&self) -> bool {
        let read = matches!(self.mode, Mode::Polled | Mode::Cov(..)) && self.alone.joins();
        read && self.shared.asked_again() > self.again.served.max(self.again.tried)
    }

    /// Whether a poll checked the point for a call within `kept`.
    pub(super) fn checked_for_call(&self, kept: Duration) -> bool {
        let checked = self.again.checked;
        checked.is_some_and(|checked| checked.elapsed() <= kept)
    }

    /// `read`, which goes at `now` for a call, with the object's
    /// COV_Increment if the point is weighed by one that isn't known.
    pub(super) fn measuring(&mut self, mut read: BatchRow<u32>, now: Instant) -> BatchRow<u32> {
        self.again.checked = Some(now);
        let waits = self.again.unmeasured.is_some_and(|until| until > now);
        let unknown = self.shared.increment.is_none()
            && by_increment(&self.shared.point)
            && self.shared.lock().reference.is_unmeasured();
        if unknown && !waits && !read.wanted.contains(&INCREMENT) {
            read.wanted.push(INCREMENT);
        }
        read
    }

    /// Whether `property`, which the point is read for by `reads` and left
    /// unanswered, is only what [`measuring`](Self::measuring) asked for: it
    /// isn't until an hour from `now`.
    pub(super) fn stays_unmeasured(
        &mut self,
        reads: &Reads,
        property: Asked,
        now: Instant,
    ) -> bool {
        let only = property == INCREMENT && self.hides_increment(reads);
        if only {
            self.again.unmeasured = Some(now + REMEMBERED_FOR);
        }
        only
    }

    /// Whether the object's COV_Increment is none of what the point is read
    /// for by `reads`.
    pub(super) fn hides_increment(&self, reads: &Reads) -> bool {
        !jobs::wanted(reads, &self.shared.point).contains(&INCREMENT)
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// When the next poll is due after `now`; `None` if one is to go now, at
    /// its instant or for a call.
    pub(super) fn poll_next(&self, now: Instant) -> Option<Instant> {
        let next = self.schedule.next(now)?;
        let called = self.rows.values().any(Row::wants_poll);
        (!called).then_some(next)
    }

    /// The silent device's next probe goes now if a call waits for one, and
    /// the last that went for a call is long enough ago. That is the proof for
    /// points that wait for their instance, as another device answers.
    pub(super) fn probe_for_calls(&mut self) {
        if !self.line.is_silent() {
            self.calls.cued = false;
            return;
        }
        let Calls { asked, went, .. } = self.calls;
        if went.is_some_and(|went| went.elapsed() < APART) {
            return;
        }
        let rows = self.rows.values();
        let mut waiting = rows.filter(|row| row.watched() || self.is_awaited(row));
        if waiting.any(|row| row.shared.asked_again() > asked) {
            self.line.probe_for_call();
            self.calls.cued = true;
        }
    }

    /// The job whose first request `went` then, if it sent any, ended as
    /// `done` says: the calls before that are served for the points it read.
    pub(super) fn serve(&mut self, done: &Done, went: Option<Instant>) {
        let joined = self.calls.joined;
        let served: Vec<u32> = match done {
            Done::Started(process, started) if started.first.is_some() => vec![*process],
            Done::Grouped(grouped) => {
                let started = grouped.started.iter();
                let read = started.filter(|(_, started)| started.first.is_some());
                read.map(|(process, _)| *process).collect()
            }
            Done::Polled(polled) => {
                let found = polled.found.as_ref().filter(|_| polled.unproven.is_none());
                let unasked = found.into_iter().flat_map(|found| &found.unasked);
                let unasked: BTreeSet<u32> = unasked.copied().collect();
                let mut asked = std::mem::take(&mut self.calls.polled);
                for process in &asked {
                    if let Some(row) = self.rows.get_mut(process) {
                        row.again.tried = joined;
                    }
                }
                asked.retain(|process| !unasked.contains(process));
                asked
            }
            Done::Alone(Purpose::Proof | Purpose::Object, asked) => self.served_alone(asked),
            Done::Probes(_) => {
                if std::mem::take(&mut self.calls.cued) {
                    self.calls.went = Some(went.unwrap_or_else(Instant::now));
                }
                Vec::new()
            }
            Done::Started(..) | Done::Alone(..) | Done::Tested(..) | Done::Served(_) => Vec::new(),
            // Nothing that a probe would ask again.
            _ => return,
        };
        self.calls.asked = joined;
        for process in served {
            if let Some(row) = self.rows.get_mut(&process) {
                row.again.served = joined;
            }
        }
    }

    /// The points that `asked` read. One whose device is known by a proof has
    /// no value of that ([`exact`](super::exact)), but of the next poll.
    fn served_alone(&self, asked: &asks::Alone) -> Vec<u32> {
        let replies = asked.replies.iter().filter(|(_, reply)| match reply {
            Reply::Answer(_) => self.exact.is_none(),
            Reply::Nothing(_) => true,
            Reply::Failed(_) => false,
        });
        replies.map(|(process, _)| *process).collect()
    }
}
