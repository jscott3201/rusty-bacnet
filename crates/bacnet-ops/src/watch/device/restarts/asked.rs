//! When the device is asked for its Time_Of_Device_Restart (#3233), by how it
//! answers that.
//!
//! The time rides in the first request of every poll that says which device
//! answers it: by the question, or by the proof that the points of an
//! instance need. It never costs a request there, and never keeps a poll from
//! its values for long:
//!
//! | The device | The time |
//! |---|---|
//! | answers it with an error, or fails or finds too large a request that it answers without it | is left out |
//! | leaves a request with it unanswered, and answers something else after that | is in the next poll all the same, if the device ever answered it in one: that may have been one lost answer. After two such polls in a row, or one if it never did, it is left out |
//! | fails or finds too large the same request without it too | isn't why. It is set aside |
//!
//! A request left unanswered with the time says nothing of the size that the
//! device takes, nor of its points ([`splits`](super::super::splits)): the next
//! one without it does. So a smaller size or a split is learnt a late poll
//! later, or two if the device gave the time in a poll before.
//!
//! **Left out**, it is asked alone after [`REMEMBERED_FOR`], in the gap after
//! a poll ([`alone`](super::super::alone)). An answer has it ride again, and
//! an error leaves it out for as long again. So does a lost answer, if the last
//! ask before was lost too, in a poll or alone. A first one goes once more
//! after [`AGAIN`].
//!
//! **Set aside**, it costs no poll the request that would fail again, and is
//! read alone for a cue ([`cues`](super::cues)), and an hour after its last
//! answer. It rides again once the device answered a poll's first request
//! whole. What it answers for the time alone says nothing of that. A device that
//! finds each poll too large, and is read a point at a time, gives it alone for
//! good.
//!
//! A time that moves by itself ([`known`](super::known)) is left out as well,
//! until it stands.

use std::num::NonZeroU8;
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::super::ToldBy;
use super::super::super::jobs::time::{self, InPoll};
use super::super::identity::Checked;
use super::super::{Device, Done, Job};
use crate::client::REMEMBERED_FOR;
use crate::client::tries::Attempts;
use crate::limits::charged;

/// The wait after a read alone that was lost, and the first in a row.
const AGAIN: Duration = Duration::from_secs(60);

/// Where the time is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Asked {
    /// In the polls.
    #[default]
    Rides,
    /// Alone, for a cue and then: the polls fail without it too.
    Aside(Instant),
    /// Alone then, and not before.
    Out(Instant),
}

/// How the device answers for its time.
#[derive(Debug, Default)]
pub(super) struct Answers {
    /// It did in a poll.
    polled: bool,
    /// The asks in a row that say nothing of it, in polls and alone.
    lost: u32,
    asked: Asked,
}

impl Answers {
    /// Whether the polls may ask for the time.
    pub(super) fn rides(&self) -> bool {
        self.asked == Asked::Rides
    }

    /// Whether a cue may have it read alone.
    pub(super) fn serve_cues(&self) -> bool {
        !matches!(self.asked, Asked::Out(_))
    }

    /// When it is asked alone whether a cue waits or not.
    fn due(&self) -> Option<Instant> {
        match self.asked {
            Asked::Rides => None,
            Asked::Aside(due) | Asked::Out(due) => Some(due),
        }
    }

    /// The device gave it, in a poll if `polled`.
    pub(super) fn given(&mut self, polled: bool) {
        self.polled |= polled;
        self.lost = 0;
        self.asked = match self.asked {
            Asked::Aside(_) if !polled => Asked::Aside(Instant::now() + REMEMBERED_FOR),
            _ => Asked::Rides,
        };
    }

    /// The device failed a poll with it, and without it too.
    fn set_aside(&mut self) {
        self.asked = Asked::Aside(Instant::now() + REMEMBERED_FOR);
    }

    /// The device answered the first request of a poll whole, that didn't ask
    /// for the time.
    fn polls_go(&mut self) {
        if matches!(self.asked, Asked::Aside(_)) {
            self.asked = Asked::Rides;
        }
    }

    /// The device doesn't give it: it is left out.
    pub(super) fn refused(&mut self) {
        self.lost = 0;
        self.leave_out();
    }

    pub(super) fn leave_out(&mut self) {
        self.asked = Asked::Out(Instant::now() + REMEMBERED_FOR);
    }

    /// A poll asked for it and says nothing of it, the device being there.
    fn lost_in_poll(&mut self) {
        self.lost = self.lost.saturating_add(1);
        if !self.polled || self.lost >= 2 {
            self.leave_out();
        }
    }

    /// The device left a read of it alone unanswered, being there.
    fn lost_alone(&mut self) {
        self.lost = self.lost.saturating_add(1);
        if self.lost >= 2 {
            self.leave_out();
        } else {
            self.again(AGAIN);
        }
    }

    /// If it was due alone, it goes again after `wait`.
    fn again(&mut self, wait: Duration) {
        if let Asked::Aside(due) | Asked::Out(due) = &mut self.asked {
            *due = (*due).max(Instant::now() + wait);
        }
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// Whether the next poll asks for the time, if it says which device
    /// answers it.
    pub(in crate::watch::device) fn asks_time(&self) -> bool {
        self.restarts.answers.rides()
    }

    /// What came of the time in a poll, whose answer named or proved device
    /// `instance`, or none, so that it is nobody's. After a request that went
    /// unanswered, `there` says whether the device answered what followed, if
    /// it was asked anything. A poll that was for a call is a cue, until the
    /// time came.
    pub(in crate::watch::device) fn time_polled(
        &mut self,
        time: InPoll,
        instance: Option<u32>,
        there: Option<bool>,
    ) {
        if self.calls.called {
            self.restarts.cues.called();
        }
        match (time, instance) {
            (InPoll::At(raw), Some(instance)) => {
                self.restarts.cues.served();
                self.restarts.answers.given(true);
                self.took_time(instance, &raw, ToldBy::Poll);
            }
            (InPoll::At(_), None) => self.cue_lost(false),
            // Alone the device may give it.
            (InPoll::Refused, _) => {
                self.cue_lost(false);
                self.restarts.answers.refused();
            }
            (InPoll::Failed, _) => {
                self.cue_lost(false);
                self.restarts.answers.set_aside();
            }
            (InPoll::Lost, _) => {
                self.cue_lost(there == Some(false));
                if there == Some(true) {
                    self.restarts.answers.lost_in_poll();
                }
            }
            (InPoll::Unasked, _) => self.restarts.cues.unasked(),
            (InPoll::Whole, _) => {
                self.restarts.cues.unasked();
                self.restarts.answers.polls_go();
            }
        }
    }

    /// Whether a poll says which device answers it, so that it may ask for
    /// the time beside that.
    pub(super) fn polls_name_device(&self) -> bool {
        let client = &self.inner.client;
        let named = || self.line.may_name() && !client.wildcard_refused(&self.address);
        !client.refused_rpm(&self.address) && (self.exact.is_some() || named())
    }

    /// When the time that the polls leave out is asked alone, if they would
    /// ask for it otherwise, or a cue waits for it, or to find whether it
    /// moves by itself still.
    pub(in crate::watch::device) fn time_due(&self) -> Option<Instant> {
        let due = self.restarts.answers.due()?;
        let polls = || self.reads_any() && self.polls_name_device();
        let wanted = self.restarts.cues.any() || self.time_moves() || polls();
        (wanted && self.watched().is_some()).then_some(due)
    }

    /// The job that reads the time alone in the gap after a poll.
    pub(in crate::watch::device) fn time_job(&mut self) -> Option<Job> {
        let instance = self.watched()?;
        self.restarts.cues.asked();
        Some(self.read_time((instance, ToldBy::Poll), true))
    }

    /// The job that reads the time of a device `instance` alone, as `told_by`
    /// made the hub look. It has as many attempts as fit before the next poll,
    /// or no more than the device needs if the last was lost. In the `gap`
    /// after a poll it makes nothing else wait, and behind a router it may be
    /// put off for the next.
    pub(in crate::watch::device) fn read_time(
        &self,
        (instance, told_by): (u32, ToldBy),
        gap: bool,
    ) -> Job {
        let silent = self.line.is_silent();
        let doubtful = self.restarts.answers.lost > 0;
        let needed = self.line.tries.needed();
        let attempts = match (silent, doubtful) {
            (true, _) => Attempts::Budget,
            (false, true) => self.fitting(Instant::now(), NonZeroU8::MIN..=needed),
            (false, false) => self.fitting(Instant::now(), needed..=NonZeroU8::MAX),
        };
        let probes = (self.probes(self.inner.options.silent_after), silent);
        let (inner, place) = (self.inner.clone(), self.place());
        let read = async move {
            let read = time::alone(&inner, &place, (instance, attempts), probes);
            let (time, probed) = charged(inner.account.clone(), read).await;
            Done::Checked(Checked::RestartTime {
                instance,
                told_by,
                time,
                probed,
            })
        };
        match gap {
            true => self.quiet_job(read),
            false => self.job(read),
        }
    }

    /// The time asked alone went unanswered, and the device answered
    /// something else since.
    pub(super) fn time_unheard(&mut self) {
        self.cue_lost(false);
        self.restarts.answers.lost_alone();
    }

    /// The client failed the read of the time alone, or the probe after it:
    /// that says nothing of the device.
    pub(super) fn time_failed(&mut self) {
        self.cue_lost(false);
        let first = self.inner.options.poll_backoff.first;
        self.restarts.answers.again(first);
    }
}

#[cfg(test)]
mod tests;
