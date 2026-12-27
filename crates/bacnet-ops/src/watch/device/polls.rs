//! The device's polls, and the check reads of its subscribed points that
//! ride in them (#3137).
//!
//! A poll reads every polled point of the device together, one `poll_every`
//! after the last poll started ([`schedule`]), or after the backoff of a
//! device that stopped answering. With [`WatchOptions::check_every`] set, a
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
//! that gets no value is counted on the point and changes nothing else,
//! but a poll the device left unanswered puts it in its backoff and asks
//! where it went, whichever rows it carried.
//!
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
use super::super::jobs::{self, Polled};
use super::super::sample::Via;
use super::super::shared::Verdict;
use super::{Device, Done, Job, Mode, Row};
use crate::client::batch::Missing;
use crate::format::{PropertyError, RawRow};
use crate::limits::charged;

/// The check reads out with a poll, and whose they are.
pub(super) struct Checking {
    asked: Asked,
    processes: BTreeSet<u32>,
}

/// When a poll went.
#[derive(Clone, Copy)]
struct Asked {
    /// The instant it was due at.
    due: Instant,
    at: Instant,
}

impl<T: TransportPort + 'static> Device<T> {
    /// A poll of the polled points and the checks due, if the device is due
    /// a poll and any is.
    pub(super) fn poll_job(&mut self) -> Option<Job> {
        let inner = Arc::clone(&self.inner);
        let now = Instant::now();
        let options = &inner.options;
        if self.backing_off() || !self.schedule.is_due(now) {
            return None;
        }
        let reads = &options.reads;
        // The polled points first, so a request of the checks at the end
        // holds checks alone more often.
        let mut due: Vec<_> = self
            .rows
            .iter()
            .filter(|(_, row)| matches!(row.mode, Mode::Polled))
            .map(|(process, row)| jobs::poll_row(reads, *process, &row.shared.point, None))
            .collect();
        let checked = |row: &Row| {
            let every = options.check_every?;
            // A point whose last check disagreed is read again without
            // waiting for its next, but not before a notification of what
            // that read found has had a poll interval to come.
            let due = match row.suspected.filter(|_| row.shared.suspect()) {
                Some(back) => back + options.poll_every,
                None => row.checked? + every,
            };
            (matches!(row.mode, Mode::Cov(..)) && due <= now).then_some(())
        };
        let processes: BTreeSet<u32> = self
            .rows
            .iter()
            .filter(|(_, row)| checked(row).is_some())
            .map(|(process, row)| {
                let check = Some(Origin::WatchCheck);
                due.push(jobs::poll_row(reads, *process, &row.shared.point, check));
                *process
            })
            .collect();
        if due.is_empty() {
            self.schedule.idle();
            return None;
        }
        // Still set, a backoff that is over: no poll was answered since.
        let silent = self.retry_at.is_some();
        let asked = Asked {
            due: self.schedule.started(now, silent),
            at: now,
        };
        self.checking = (!processes.is_empty()).then_some(Checking { asked, processes });
        let account = Arc::clone(&inner.account);
        let address = self.address.clone();
        Some(Box::pin(async move {
            let poll = with_origin(Origin::WatchPoll, jobs::poll(inner, address, due));
            Done::Polled(charged(account, poll).await)
        }))
    }

    pub(super) fn polled(&mut self, polled: Polled) {
        let checking = self.checking.take();
        let checks = |process: &u32| {
            let checking = checking.as_ref()?;
            let checked = checking.processes.contains(process);
            checked.then_some(checking.asked)
        };
        // Rows answered by another device than their points' are none of
        // theirs: given up, or left for the device there to say.
        let foreign = self.poll_identity(&polled);
        let every = self.inner.options.poll_every;
        self.schedule.ended(Instant::now(), every);
        let unreachable = polled.unreachable();
        if unreachable {
            self.back_off();
            tracing::info!(
                "device at {} isn't answering polls; next try in {} s",
                self.address,
                self.backoff.as_secs()
            );
            self.locate_all();
        } else {
            self.backoff = Duration::ZERO;
            self.retry_at = None;
            self.cancel_turn = false;
        }
        let state = if unreachable {
            Phase::Unreachable
        } else {
            Phase::Failed
        };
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
            if !unreachable {
                shared.lock().failure = Some(failure);
            }
            shared.set_state(seq, Some(Source::Poll), state, Some(error.clone()));
            shared.sample(Err(error), Via::Poll);
        };
        // A point given up while the poll was out stays so.
        let live =
            |row: &&Row| !matches!(row.mode, Mode::Gone) && !foreign.contains(&row.shared.process);
        let mut answers: Vec<(u32, Option<Vec<RawRow>>, Asked)> = Vec::new();
        for (process, rows) in rows {
            let Some(row) = self.rows.get(&process).filter(live) else {
                continue;
            };
            if let Some(asked) = checks(&process) {
                answers.push((process, rows.ok(), asked));
                continue;
            }
            match rows {
                Ok(rows) => row.shared.read(seq, rows, true, None),
                Err(Missing) => failed(row, MISSING.to_string(), PropertyError::NoValue),
            }
        }
        if let Some(error) = stopped {
            for process in unread {
                if let Some(asked) = checks(&process) {
                    answers.push((process, None, asked));
                } else if let Some(row) = self.rows.get(&process).filter(live) {
                    failed(row, error.clone(), PropertyError::Other(error.clone()));
                }
            }
        }
        for (process, read, asked) in answers {
            self.checked_read(process, read, asked);
        }
    }

    /// A check read of `process`, `asked` with a poll, came back with `read`.
    fn checked_read(&mut self, process: u32, read: Option<Vec<RawRow>>, asked: Asked) {
        let retry_cov = self.inner.options.retry_cov;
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
        row.checked = Some(asked.due);
        let verdict = row.shared.check(seq, read, asked.at);
        let now = Instant::now();
        row.suspected = (verdict == Verdict::Suspect).then_some(now);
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
        let note = format!(
            "a check read found a change the subscription didn't notify; polled, and \
             subscribed again in {} s",
            wait.as_secs()
        );
        row.shared
            .set_state(seq, Some(Source::Poll), Phase::Live, Some(note));
    }
}
