//! A subscribed point whose device turned silent (#3188). No notification
//! can be expected then, so the point is unreachable with the device's
//! others, though its subscription stands and is renewed as before: it is
//! **cut off**. A notification with its value makes it live, and so does the
//! first read once the device answers again, whatever is subscribed: neither
//! needs a new subscription.

use std::sync::atomic::AtomicU64;
use std::time::Duration;

use tokio::time::Instant;

use super::{EntryState, Shared, release};
use crate::client::batch::When;
use crate::format::RawRow;
use crate::watch::Why;
use crate::watch::hub::{MISSING, Phase, Source};
use crate::watch::sample::Via;

impl EntryState {
    /// Whether the point is subscribed, and cut off.
    fn cut_off(&self) -> bool {
        let snapshot = &self.snapshot;
        (snapshot.state, snapshot.source) == (Phase::Unreachable, Some(Source::Cov))
    }

    /// A point cut off has its value again: it is live. Whether it was cut
    /// off.
    pub(super) fn restored(&mut self) -> bool {
        let was = self.cut_off();
        if was {
            self.snapshot.state = Phase::Live;
            self.snapshot.why = None;
            *self.own_note() = None;
        }
        was
    }

    /// The point is read, by a poll if `polled`: it is live. The note of
    /// one polled that wasn't live said why, and gives way to that of the
    /// reason it is polled for. What a start's read leads to is said by its
    /// outcome.
    pub(super) fn lives(&mut self, polled: bool) {
        self.proves();
        let was = std::mem::replace(&mut self.snapshot.state, Phase::Live);
        if polled && was != Phase::Live {
            let why = self.snapshot.why.as_ref();
            *self.own_note() = why.and_then(|why| why.note(&self.at));
        }
    }

    /// The point has values that `came` then, or newer ones already.
    pub(super) fn updated(&mut self, (at, time): When) {
        if self.snapshot.updated.is_none_or(|updated| updated <= at) {
            self.snapshot.updated = Some(at);
            self.wall = Some(time);
        }
    }

    /// The point's own note. Under a claim of another device's the claim's
    /// is shown, and this one once that is settled.
    pub(in crate::watch) fn own_note(&mut self) -> &mut Option<String> {
        self.held.as_mut().unwrap_or(&mut self.snapshot.note)
    }
}

impl Shared {
    /// Whether the point is subscribed, and cut off.
    pub(in crate::watch) fn cut_off(&self) -> bool {
        self.lock().cut_off()
    }

    /// The device of the subscribed point turned silent, as `error` says,
    /// and `note` in the point's own. One sample says so too.
    pub(in crate::watch) fn cut(&self, seq: &AtomicU64, error: &str) {
        let mut entry = self.lock();
        if entry.ended() || entry.snapshot.state == Phase::Unreachable {
            return;
        }
        let snapshot = &mut entry.snapshot;
        snapshot.state = Phase::Unreachable;
        snapshot
            .why
            .get_or_insert_with(|| Why::NoAnswer(error.to_string()));
        *entry.own_note() = Some(error.to_string());
        self.changed(&mut entry, seq, Duration::ZERO);
        release(entry);
        self.sample(Err(error.to_string()), Via::Check);
    }

    /// The device answers again, but not for the point cut off, as `note`
    /// says: that is why from now on.
    pub(in crate::watch) fn still_cut_off(&self, seq: &AtomicU64, note: String) {
        let mut entry = self.lock();
        if !entry.cut_off() || entry.snapshot.why == Some(Why::Unanswered) {
            return;
        }
        entry.snapshot.why = Some(Why::Unanswered);
        *entry.own_note() = Some(note);
        self.changed(&mut entry, seq, Duration::ZERO);
        release(entry);
    }

    /// The device answered a read of the point cut off, asked at `asked`,
    /// with `rows`, which `came` then, none if its answer left the point out:
    /// it is live, and
    /// the next check read is judged by this value, as by a first read's. A
    /// change its subscription didn't report meanwhile says nothing against
    /// that. Counted as a check read.
    pub(in crate::watch) fn back(
        &self,
        seq: &AtomicU64,
        rows: Vec<RawRow>,
        asked: Instant,
        came: When,
    ) {
        let watched = self.point.property().0;
        let mut guard = self.lock();
        let state = &mut *guard;
        if !state.restored() {
            return;
        }
        let newer = |(property, _): &&RawRow| {
            let notified = state.notified.get(property);
            !notified.is_some_and(|at| *at >= asked)
        };
        let kept: Vec<RawRow> = rows.iter().filter(newer).cloned().collect();
        state.reference.first(watched, &kept);
        state.answered(&kept);
        let value = |(property, value): &RawRow| *property == watched && value.is_ok();
        match rows.iter().any(value) {
            true => state.snapshot.checks += 1,
            false => state.snapshot.check_failures += 1,
        }
        if !rows.is_empty() {
            state.updated(came);
            state.snapshot.via = Some(Via::Check);
            state.failure = None;
        }
        self.changed(state, seq, Duration::ZERO);
        release(guard);
        let read = if rows.is_empty() {
            Err(MISSING.to_string())
        } else {
            Ok(rows)
        };
        self.sample_of(read, Via::Check, came);
    }
}

#[cfg(test)]
mod tests;
