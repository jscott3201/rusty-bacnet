//! One job of a device's scheduler, and what becomes of one that waits
//! while something better is to go (#3188).
//!
//! A **quiet** job is for what is known not to answer: a silent device's
//! probe, an ask of a silent object or property, the test of a size or a
//! split. Behind a router its first request waits until nobody else wants
//! the path, and that long again after the last such one, which may take
//! minutes. So until that goes the scheduler **puts it off** for whatever
//! else is to go to the device: a poll that is due, a start or a cancel, a
//! question that an announcement cued. What it stood for is due again then,
//! as before it was made, and its place in line on the path is kept
//! ([`Contact`](crate::client::contact::Contact)). Once its request went, a
//! job runs to its end.
//!
//! On the local network nothing but the device's own requests holds a job
//! up, so none is put off.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::alone::Tested;
use super::{Device, Done, Op};
use crate::client::contact;

/// A job of the scheduler's.
pub(super) struct Job {
    /// When its first request went, and what it is for.
    of: Arc<contact::Job>,
    run: Pin<Box<dyn Future<Output = Done> + Send>>,
    /// What a quiet one stands for; `None` for any other.
    pub(super) quiet: Option<Quiet>,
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
        let of = contact::Job::new(Arc::clone(&self.slot.contact), quiet.is_some());
        Job {
            run: Box::pin(of.run(run)),
            of,
            quiet,
        }
    }

    /// Whether `job` waits for its turn still and may be put off for
    /// something better.
    pub(super) fn may_put_off(&self, job: &Job) -> bool {
        job.quiet.is_some() && job.went().is_none() && !self.address.is_local()
    }

    /// Whether something better than a quiet job is to go now.
    pub(super) fn better_waits(&self) -> bool {
        if self.line.is_silent() {
            let goes = |op: &Op| !op.waits();
            return !self.watches() || self.ops.iter().any(goes);
        }
        let held = self.starts_wait();
        let goes = |op: &Op| !held || !op.waits();
        let polls = self.schedule.is_due(Instant::now()) && self.reads_any();
        polls || self.ops.iter().any(goes)
    }

    /// `job` doesn't go: what it stood for is due again.
    pub(super) fn put_off(&mut self, job: Job) {
        let Some(quiet) = job.quiet else {
            return;
        };
        self.line.probe_put_off();
        if let Some(asked_left_out) = quiet.gap {
            self.line.gap = true;
            self.line.asked_left_out = asked_left_out;
        }
        match quiet.test {
            Some(Tested::Size(..)) => self.inner.client.test_size_again(&self.address),
            Some(Tested::Split(points)) => self.splits.test_again(&points),
            None => {}
        }
    }
}
