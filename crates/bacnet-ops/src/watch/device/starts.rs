//! The starts of a device's points: the job each is, and what becomes of the
//! point as it ends.

use std::sync::Arc;
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use bacnet_types::error::Error;
use tokio::time::Instant;

use super::super::Why;
use super::super::hub::{Phase, Source};
use super::super::jobs::{self, Asking, Outcome, Round, Skipped, Started};
use super::super::notes::REFUSED_BEFORE;
use super::super::shared::{FirstSample, Shared};
use super::super::support::fills_table;
use super::groups::Once;
use super::presence::Silence;
use super::{Device, Done, Job, Mode, Row};
use crate::client::batch::when;
use crate::client::{failed_locally, unreachable};
use crate::format::PropertyError;
use crate::limits::charged;

impl Row {
    /// A start of the point goes, the device last having named itself as
    /// `known` says, if it did.
    pub(super) fn starts(&mut self, known: Option<u32>) {
        self.alone.restart();
        if known.is_some() {
            self.shared.learn(known, true);
        }
        self.mode = Mode::Starting;
        // Nothing reported before stands; what its subscription reports, even
        // before the start ends, does.
        self.shared.lock().reference.restart();
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// The job that starts the point of `process`; `None` when it is gone.
    pub(super) fn start_job(&mut self, process: u32) -> Option<Job> {
        let inner = Arc::clone(&self.inner);
        let account = Arc::clone(&inner.account);
        self.supersede(process);
        // The device an answer named for the address's other points
        // is this one's too, unless an answer named one for it.
        let known = self.known();
        let slot = self.may_subscribe(process);
        let name = self.line.may_name();
        let probes = self.first_probes();
        let (round, once) = (self.search.round(process), self.search.asked(process));
        let row = self.rows.get_mut(&process)?;
        // In the first round nothing is told of the point yet.
        let answers = row.alone.answers() && round != Some(Round::First);
        let asking = Asking {
            attempts: self.line.start_goes(answers, row.alone.needed.take()),
            slot,
            name,
            unsaid: self.line.unsaid(),
            probes,
            mute: row.alone.mute(),
            round,
            whole: once.is_none_or(|once| once.whole),
            renewal_doubt: self.line.renewal_doubt.clone(),
        };
        row.starts(known);
        let shared = Arc::clone(&row.shared);
        let place = self.place();
        Some(self.job(async move {
            let start = jobs::start(inner, shared, place, asking);
            let started = charged(account, start).await;
            Done::Started(process, Box::new(started))
        }))
    }

    /// The start of `process` ended, as `started` says, having taken `took`
    /// from its first request.
    pub(super) fn started(&mut self, process: u32, mut started: Started, took: Duration) {
        if let Some(why) = started.unproven {
            return self.start_unproven(process, why, started);
        }
        self.asked_along(started.naming, true);
        let size = started.size;
        self.search.answered(size);
        if size > 0 {
            // What was lost before wasn't for its size, if no larger.
            self.inner.client.batch_answered(&self.address, size);
        }
        if started.serves {
            self.service.answered();
        }
        let found = started.found.as_ref();
        let mute = found.is_some_and(|found| !found.mute.is_empty());
        let at = found.map_or_else(Instant::now, |found| found.asked.1);
        let silence = self.first_unanswered(process, &mut started);
        if self.started_elsewhere(process, &started) {
            return;
        }
        if let Some(
            skipped @ (Skipped::Unconfirmed
            | Skipped::Ambiguous
            | Skipped::Unsent
            | Skipped::TableFull),
        ) = started.skipped
        {
            self.unconfirmed(process, skipped);
            return;
        }
        let unread = |error: &Error| unreachable(error) || failed_locally(error);
        let answered = started.first.as_ref();
        let answered = answered.is_some_and(|first| !first.as_ref().is_err_and(unread));
        if silence == Some(Silence::Once) {
            let once = Once {
                at,
                whole: started.whole,
                answered: 0,
            };
            return self.asked_once(process, once);
        }
        if answered && self.search.round(process).is_some() {
            self.read_in_search(process, size);
        }
        self.searched(process, answered && !mute);
        let retry_cov = self.inner.options.retry_cov;
        let tries = match (&started.first, &started.outcome) {
            (Some(Ok(_)), Outcome::Asked(Ok(_))) => self.tries(process, Instant::now() - took),
            _ => None,
        };
        let is_shown = tries.is_none();
        let seq = &self.inner.registry.seq;
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        let shared = Arc::clone(&row.shared);
        let leaving = row.removing || shared.is_stopped();
        // An unanswered subscription may have reached the device.
        let unheld = !matches!(started.outcome, Outcome::Asked(Ok(_)));
        if unheld && (started.asked_again || may_hold(&started.outcome)) {
            self.lingering.lapses(process);
        }
        {
            let mut entry = shared.lock();
            entry.snapshot.cov = started.cov;
            entry.reference.measured(started.increment);
        }
        let Some(first) = started.first else {
            self.no_route(process);
            return;
        };
        let read_first = first.is_ok();
        // While a group is searched the next point may be a silent one too.
        if answered && self.search.is_over() {
            self.line.starts_whole();
        }
        // Nobody watches it any more, so nothing is told of it.
        if leaving {
            let held = match started.outcome {
                Outcome::Asked(Ok(managed)) => {
                    let events = managed.events();
                    Some((Box::new(managed), events))
                }
                _ => None,
            };
            let row = self.rows.remove(&process).expect("looked up above");
            self.cancel(row, held);
            if silence == Some(Silence::Object) {
                self.line.start_lost(took, true);
            }
            return;
        }
        let read_at = started.read_at.unwrap_or_else(when);
        let first_at = read_at.0;
        // As of any read, but for one that proof and texts followed.
        let came = match self.exact {
            Some(_) => read_at,
            None => when(),
        };
        if read_first {
            row.alone.answered = Some(first_at);
        }
        // Handed on as this returns, whichever way.
        let _first_sample = FirstSample {
            shared: &shared,
            values: Some(
                first
                    .as_ref()
                    .map(Clone::clone)
                    .map_err(ToString::to_string),
            ),
            read_at,
        };
        let mut lost = false;
        match first {
            Ok(rows) => {
                *shared.lock().own_note() = tries;
                shared.read(seq, rows, false, Some(first_at), came);
            }
            // Said below, with the others the poll finds so.
            Err(_) if silence == Some(Silence::Object) => lost = true,
            Err(error) => {
                let note = error.to_string();
                let (source, state) = if unreachable(&error) {
                    lost = true;
                    shared.lock().snapshot.why = Some(Why::NoAnswer(note.clone()));
                    (Some(Source::Poll), Phase::Unreachable)
                } else {
                    shared.lock().failure = Some(PropertyError::from(error));
                    (None, Phase::Failed)
                };
                shared.set_state(seq, source, state, Some(note));
            }
        }
        // A subscription with no answer, one the client itself failed to
        // ask (its link reconnecting, say: no word of the device's), or one
        // refused for a full table, is asked for again; any other refusal
        // isn't.
        let unanswered = matches!(
            &started.outcome,
            Outcome::Asked(Err(e)) if unreachable(e) || failed_locally(e)
        );
        let full = matches!(&started.outcome, Outcome::Asked(Err(e)) if fills_table(e));
        let capped = matches!(started.outcome, Outcome::Capped);
        let transient = match &started.outcome {
            Outcome::Asked(Err(_)) => unanswered || full,
            Outcome::Refused | Outcome::PollOnly | Outcome::Capped => false,
            Outcome::Asked(Ok(_)) | Outcome::NotAsked => true,
        };
        // `None` when nothing was asked: the first read had no answer.
        let refusal = match started.outcome {
            Outcome::Asked(Ok(managed)) => {
                let events = managed.events();
                row.mode = Mode::Cov(Box::new(managed), events);
                row.resubscribe = None;
                row.capped = false;
                self.lingering.subscribed(process);
                row.checked = Some(Instant::now());
                if is_shown {
                    shared.subscribed(seq);
                }
                self.subscribed();
                if read_first {
                    self.answered_at(started.instance);
                }
                return;
            }
            Outcome::Asked(Err(error)) if unanswered => Some(Why::NoAnswer(error.to_string())),
            // `Refused` only for the device's own no.
            Outcome::Asked(Err(error)) => Some(refusal(&shared, &error)),
            Outcome::Refused => Some(refused(&shared, REFUSED_BEFORE.to_string())),
            Outcome::PollOnly => Some(Why::PollOnly),
            Outcome::Capped => Some(Why::Capped),
            Outcome::NotAsked => None,
        };
        row.capped = capped;
        lost |= unanswered;
        row.mode = Mode::Polled;
        if read_first {
            // The first read stands in for a poll.
            let every = self.inner.options.poll_every;
            self.schedule.read_first(Instant::now(), every);
        }
        // Transient failures retry; a refusal stops retries without
        // forgetting a subscription an earlier attempt may have made.
        row.resubscribe = transient.then(|| {
            let previous = row.resubscribe.map_or(Duration::ZERO, |(_, w)| w);
            let wait = retry_cov.next(previous);
            (Instant::now() + wait, wait)
        });
        if let Some(why) = refusal {
            let state = if unanswered {
                Phase::Unreachable
            } else {
                shared.lock().snapshot.state
            };
            let note = why.note(&self.address);
            shared.lock().snapshot.why = Some(why);
            shared.set_state(seq, Some(Source::Poll), state, note);
        }
        if let Some(silence) = silence {
            self.start_unanswered(process, silence, took);
        } else if lost {
            // The first read was answered, and its subscription not.
            self.line.doubt();
            self.line.start_lost(took, false);
            if let Some(instance) = shared.identity() {
                self.locate(instance);
            }
        } else if read_first {
            self.answered_at(started.instance);
        }
    }
}

/// Why the point of `shared` isn't subscribed: the device refused that, as
/// `error` says.
pub(super) fn refusal(shared: &Shared, error: &Error) -> Why {
    match fills_table(error) {
        true => Why::Full(error.to_string()),
        false => refused(shared, error.to_string()),
    }
}

/// The same, for a refusal that isn't for a full table.
fn refused(shared: &Shared, error: String) -> Why {
    match shared.increment {
        Some(_) => Why::IncrementRefused(error),
        None => Why::Refused(error),
    }
}

/// Whether the device may hold a subscription `outcome` asked for: it took
/// it, or the request ended with no word of the device's.
pub(super) fn may_hold(outcome: &Outcome) -> bool {
    match outcome {
        Outcome::Asked(Ok(_)) => true,
        Outcome::Asked(Err(e)) => unreachable(e) || failed_locally(e),
        _ => false,
    }
}
