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
//! | answers it with an error, or fails or finds too large a request that it answers without it | is left out of the polls |
//! | leaves a request with it unanswered, and answers something else after that | is in the next poll all the same, if the device ever answered it in one: that may have been one lost answer. After two such polls in a row, or one if it never did, it is left out |
//! | fails the request without it too | the same, as nothing says that the time isn't why |
//!
//! A request left unanswered with the time says nothing of the size that the
//! device takes: the next one without it does.
//!
//! **Left out**, it is asked alone after [`REMEMBERED_FOR`], in the gap after
//! a poll ([`alone`](super::super::alone)). An answer has it ride again, and
//! an error leaves it out for as long again. So does a lost answer, if the last
//! ask before was lost too, in a poll or alone. A first one goes once more
//! after [`AGAIN`].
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

/// How the device answers for its time.
#[derive(Debug, Default)]
pub(super) struct Answers {
    /// It did in a poll.
    polled: bool,
    /// The asks in a row that say nothing of it, in polls and alone.
    lost: u32,
    /// It is left out of the polls, and asked alone then.
    out: Option<Instant>,
}

impl Answers {
    /// Whether the polls may ask for the time.
    pub(super) fn rides(&self) -> bool {
        self.out.is_none()
    }

    /// The device gave it, in a poll if `polled`.
    pub(super) fn given(&mut self, polled: bool) {
        self.polled |= polled;
        (self.lost, self.out) = (0, None);
    }

    /// The device doesn't give it: it is left out.
    pub(super) fn refused(&mut self) {
        self.lost = 0;
        self.leave_out();
    }

    pub(super) fn leave_out(&mut self) {
        self.out = Some(Instant::now() + REMEMBERED_FOR);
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

    /// Left out, it is asked alone after `wait`.
    fn again(&mut self, wait: Duration) {
        if let Some(until) = &mut self.out {
            *until = Instant::now() + wait;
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
    /// it was asked anything.
    pub(in crate::watch::device) fn time_polled(
        &mut self,
        time: Option<InPoll>,
        instance: Option<u32>,
        there: Option<bool>,
    ) {
        match (time, instance) {
            (Some(InPoll::At(raw)), Some(instance)) => {
                self.restarts.cues.served();
                self.restarts.answers.given(true);
                self.took_time(instance, &raw, ToldBy::Poll);
            }
            (Some(InPoll::At(_)), None) => self.cue_lost(false),
            // Alone the device may give it.
            (Some(InPoll::Refused), _) => {
                self.cue_lost(false);
                self.restarts.answers.refused();
            }
            (Some(InPoll::Lost), _) => {
                self.cue_lost(there == Some(false));
                if there == Some(true) {
                    self.restarts.answers.lost_in_poll();
                }
            }
            (None, _) => {
                self.restarts.cues.unasked();
                if self.calls.called {
                    self.restarts.cues.own();
                }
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
        let due = self.restarts.answers.out?;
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
