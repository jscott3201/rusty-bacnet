//! One job of a device's scheduler, and what becomes of one that waits
//! while something better is to go (#3188).
//!
//! A **quiet** job is for what is known not to answer: a silent device's
//! probe, an ask of a silent object or property, the question which instance
//! the device is if it left that unanswered the last time, the test of a size
//! or a split. So is a read of the device's restart time in a gap, which can
//! wait. Behind a router its first request waits until the path had
//! three times as long for the others as the last such one of any device
//! there took ([`path`](crate::limits)), and for those before it, which may
//! take minutes. So until that goes the scheduler **puts it off** for whatever
//! else is to go to the device: a poll that is due, a start or a cancel, a
//! question that an announcement cued. What it stood for is due again then,
//! as before it was made, and its place in line on the path is kept
//! ([`Contact`](crate::client::contact::Contact)). Once its request went, a
//! job runs to its end.
//!
//! **It leaves the next poll its time.** On the local network such a job
//! goes right after a poll. Behind a router the wait may end at any moment,
//! also just before the next poll, which would be late for it, and with it
//! every one after that. So a quiet job that hasn't gone by the time that
//! leaves room for its request is put off until that poll is over
//! ([`Quiet::by`]).
//!
//! **It goes in the end.** Its turn may never come between two polls, as
//! other devices are asked too, or as the polls of a slow one leave no time
//! for it. So once those of the gaps were put off for a minute, the next has
//! no such limit, and a poll that comes due doesn't put it off any more if it
//! waits for no other silent one's time. That poll is late by the ask and
//! what goes before it. One put off for a poll that is to go now comes after
//! that, whether it is due or goes early for a call.
//!
//! On the local network nothing but the device's own requests holds a job
//! up, so none is put off.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::shared::Registry;
use super::alone::Tested;
use super::{Device, Done, Op};
use crate::client::contact::{self, Kind};

/// How long the asks of the gaps behind a router are put off, one after
/// another, before one goes whenever its turn comes.
const MAKES_ROOM: Duration = Duration::from_secs(60);

/// A job of the scheduler's.
pub(super) struct Job {
    /// When its first request went, and what it is for.
    of: Arc<contact::Job>,
    run: Pin<Box<dyn Future<Output = Done> + Send>>,
    /// What a quiet one stands for; `None` for any other.
    pub(super) quiet: Option<Quiet>,
    registry: Arc<Registry>,
    /// The last call for reads before its first request went
    /// ([`again`](super::again)).
    joined: u64,
}

/// What a quiet job stands for, beside the request itself.
#[derive(Debug, Default)]
pub(super) struct Quiet {
    /// It is the one of the gap after a poll, `asked_left_out` having been
    /// that before ([`Line::asked_left_out`]).
    ///
    /// [`Line::asked_left_out`]: super::presence::Line::asked_left_out
    pub(super) gap: Option<bool>,
    /// The test it is.
    pub(super) test: Option<Tested>,
    /// It goes no later than this, before the next poll; `None` when it may
    /// at any time.
    pub(super) by: Option<Instant>,
}

impl Job {
    /// When its first request went; `None` until then, or if it sent none.
    pub(super) fn went(&self) -> Option<Instant> {
        self.of.went()
    }
}

impl Future for Job {
    type Output = Done;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Done> {
        // Looked at before the request may go, so one that comes just then
        // counts as later and has a read of its own.
        if self.went().is_none() {
            self.joined = self.registry.calls();
        }
        self.run.as_mut().poll(cx)
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// A job that is `run`.
    pub(super) fn job(&self, run: impl Future<Output = Done> + Send + 'static) -> Job {
        self.new_job(run, None)
    }

    /// A quiet job that is `run`: see the module's docs.
    pub(super) fn quiet_job(&self, run: impl Future<Output = Done> + Send + 'static) -> Job {
        self.new_job(run, Some(Quiet::default()))
    }

    fn new_job(
        &self,
        run: impl Future<Output = Done> + Send + 'static,
        quiet: Option<Quiet>,
    ) -> Job {
        let quiet = quiet.map(|quiet| Quiet {
            by: self.leaves_room(),
            ..quiet
        });
        let kind = match quiet {
            Some(_) => Kind::Quiet,
            // The probes take their turns without it.
            None if self.line.is_silent() && self.watches() && !self.is_replaced() => Kind::Beside,
            None => Kind::Usual,
        };
        let of = contact::Job::new(Arc::clone(&self.slot.contact), kind);
        Job {
            run: Box::pin(of.run(run)),
            of,
            quiet,
            registry: Arc::clone(&self.inner.registry),
            joined: 0,
        }
    }

    /// Whether `job` waits for its turn still and may be put off for
    /// something better.
    pub(super) fn may_put_off(&self, job: &Job) -> bool {
        job.quiet.is_some() && job.went().is_none() && !self.address.is_local()
    }

    /// When an ask has to go at the latest to be over before the next poll.
    /// `None` where no poll waits for it, and where it is too late for that.
    fn leaves_room(&self) -> Option<Instant> {
        let now = Instant::now();
        let polls = !self.line.is_silent() && self.reads_any() && !self.address.is_local();
        let next = self.poll_next(now).filter(|_| polls)?;
        next.checked_sub(self.one_ask()).filter(|by| *by > now)
    }

    /// When `job`, if it still waits for its turn, is put off at the latest.
    pub(super) fn waits_until(&self, job: &Job) -> Option<Instant> {
        let by = job.quiet.as_ref()?.by;
        by.filter(|_| self.may_put_off(job))
    }

    /// Whether `job` is put off now: for something better that is to go, or
    /// as it would hold the next poll up.
    pub(super) fn gives_way(&self, job: &Job) -> bool {
        let late = || self.waits_until(job).is_some_and(|by| by <= Instant::now());
        self.may_put_off(job) && (self.better_waits(job) || late())
    }

    /// Whether the asks of the gaps were put off for long enough.
    pub(super) fn made_room(&self) -> bool {
        let since = self.line.made_room;
        since.is_some_and(|since| since.elapsed() >= MAKES_ROOM)
    }

    /// Whether something better than the quiet `job` is to go now.
    fn better_waits(&self, job: &Job) -> bool {
        if self.line.is_silent() {
            let goes = |op: &Op| !op.waits();
            return !self.watches() || self.ops.iter().any(goes);
        }
        let held = self.starts_wait();
        let goes = |op: &Op| !held || !op.waits();
        // One with a time of its own, an early second try say, can wait.
        let of_a_gap = job.quiet.as_ref().is_some_and(|quiet| quiet.gap.is_some());
        let limits = self.inner.client.limits();
        let network = self.address.network();
        let next = of_a_gap && (job.of.is_due() || limits.asks_silent(network));
        (self.poll_waits() && !next) || self.ops.iter().any(goes)
    }

    /// Whether a poll that has something to read is to go now.
    pub(super) fn poll_waits(&self) -> bool {
        self.reads_any() && self.poll_next(Instant::now()).is_none()
    }

    /// When the first request of `job`, which is over, went. Whether its ask
    /// was cut short is kept for what is made of its end.
    pub(super) fn went(&mut self, job: &Job) -> Option<Instant> {
        let went = job.went();
        self.line.short = job.of.cut_short();
        self.calls.joined = job.joined;
        if job.quiet.as_ref().is_some_and(|quiet| quiet.gap.is_some()) && went.is_some() {
            self.line.made_room = None;
        }
        went
    }

    /// `job` doesn't go: what it stood for is due again.
    pub(super) fn put_off(&mut self, job: Job) {
        let Some(quiet) = job.quiet else {
            return;
        };
        self.line.probe_put_off();
        if let Some(asked_left_out) = quiet.gap {
            // One too late for this gap goes in the next poll's, and so does
            // one that a poll waits for: or it would be before that again.
            let now = Instant::now();
            self.line.made_room.get_or_insert(now);
            self.line.gap = !self.poll_waits() && quiet.by.is_none_or(|by| by > now);
            self.line.asked_left_out = asked_left_out;
        }
        if let Some(test) = quiet.test {
            self.test_again(&test, Instant::now());
        }
    }

    /// The test `tested` is due `at` then.
    pub(super) fn test_again(&mut self, tested: &Tested, at: Instant) {
        match tested {
            Tested::Size(..) => self.inner.client.test_size_again(&self.address, at),
            Tested::Split(points) => self.splits.test_again(points, at),
        }
    }
}

#[cfg(test)]
mod tests;
