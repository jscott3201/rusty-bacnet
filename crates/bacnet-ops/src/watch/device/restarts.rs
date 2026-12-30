//! When the device restarted (#2603), and what follows (#3233): its points
//! are told, and those that lost their subscriptions are subscribed again.
//!
//! Only its Time_Of_Device_Restart says so, read by the hub itself: another
//! one than the last read. An I-Am or a restart notification (Clause 19.3)
//! says nothing by itself, as any station can send one: it is a cue to read
//! the time, no more. The first reading only teaches the time. It is kept for
//! each instance that points name here, and stays when they are given up, so
//! a device that restarts while it is away is told of once it is back.
//!
//! The time is asked for in each poll that says which device answers
//! ([`asked`]). It is read alone once when the points are first subscribed,
//! and after a cue, at most once a lifetime. A cue waits a part of [`SPREAD`]
//! set by the address and the hub, so devices answering one Who-Is are asked
//! one after another. A read finding no such Device object learns nothing, and
//! asks the device its name. A restart notification's own time isn't taken.
//!
//! The points of a device that restarted are subscribed again at once, but
//! not within [`QUIET`] of the last time, or of the first subscription: then
//! they are when that is over. Those polled after a failure are tried again
//! with them. A device without that property, or without a clock that moves,
//! tells nothing, and its points are recovered at their renewal.

mod asked;
mod reading;

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::time::{Duration, SystemTime};

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::jobs::time::Restart;
use super::super::{Restarted, ToldBy};
use super::identity::Check;
use super::{Device, Mode, Op, Row};
use crate::client::batch::isolate::{ProbeEnd, Probed};
use crate::device::{DeviceAddress, QUIET};
use asked::Answers;
use reading::Reading;

/// The longest a restart check waits after an announcement: a part of it
/// set by the device's address and the hub.
const SPREAD: Duration = Duration::from_secs(10);

/// What a scheduler knows of its device's restarts.
#[derive(Debug, Default)]
pub(super) struct Restarts {
    /// The time last read of each instance that points name here.
    known: BTreeMap<u32, Reading>,
    /// It was asked for at the first subscription since the points were last
    /// given up, or read since.
    learnt: bool,
    /// How the device answers for it.
    answers: Answers,
    /// A read of the time alone is queued or running, for a cue or the first
    /// subscription.
    asking: bool,
    /// What said that the device may have restarted, and when to read the
    /// time for it.
    cue: Option<(ToldBy, Instant)>,
    /// When the time was last read for a cue.
    gated: Option<Instant>,
    /// When the points were first subscribed, or last subscribed again.
    subscribed: Option<Instant>,
    /// The points to subscribe again, as the device restarted: once
    /// [`QUIET`] is over, if they are still subscribed then or wait to be.
    owed: BTreeSet<u32>,
    /// A restart was noted on the points, and may not be told to each yet.
    noted: bool,
}

/// The part of [`SPREAD`] the device at `address` waits in the hub whose
/// process identifiers start at `hub`.
fn spread(address: &DeviceAddress, hub: u32) -> Duration {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (address, hub).hash(&mut hasher);
    SPREAD.mul_f64((hasher.finish() % 1000) as f64 / 1000.0)
}

impl Restarts {
    /// A start of the point of `process` goes, which subscribes it.
    pub(super) fn starts(&mut self, process: u32) {
        self.owed.remove(&process);
    }

    /// The points were given up, and what waits for the device was dropped,
    /// if `dropped`.
    pub(super) fn given_up(&mut self, dropped: bool) {
        *self = Self {
            known: std::mem::take(&mut self.known),
            asking: self.asking && !dropped,
            ..Self::default()
        };
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// A point of the device was subscribed: the first time, [`QUIET`] starts
    /// and its Time_Of_Device_Restart is read once, so its first restart can
    /// be told from it.
    pub(super) fn restart_learnt(&mut self) {
        let restarts = &mut self.restarts;
        restarts.subscribed.get_or_insert_with(Instant::now);
        if !std::mem::replace(&mut restarts.learnt, true) {
            self.read_restart_time(ToldBy::Poll);
        }
    }

    /// Some of the points were given up for another device, or for the move
    /// of theirs. With the last of them goes what the device was to be asked
    /// or to be subscribed for, but not the time it last gave.
    pub(super) fn restarts_given_up(&mut self) {
        let gone = |row: &Row| row.removing || matches!(row.mode, Mode::Gone);
        if self.rows.values().all(gone) {
            self.restarts.given_up(false);
        }
    }

    /// Read the points' device's Time_Of_Device_Restart, as `told_by` made
    /// the hub look, unless that is under way.
    fn read_restart_time(&mut self, told_by: ToldBy) {
        let Some(instance) = self.watched().filter(|_| !self.restarts.asking) else {
            return;
        };
        self.restarts.asking = true;
        let check = Check::RestartTime { instance, told_by };
        self.ops.push_back(Op::Check(check));
    }

    /// Device `instance` at the address may have restarted, by `told_by`: read
    /// its restart time within the spread, if it is the points' device.
    pub(super) fn restart_cue(&mut self, instance: u32, told_by: ToldBy) {
        if self.watched() == Some(instance) && self.restarts.cue.is_none() {
            let hub = self.inner.registry.process_base;
            let due = Instant::now() + spread(&self.address, hub);
            self.restarts.cue = Some((told_by, due));
        }
    }

    /// Every tick: read the time for a cue whose spread is over, and
    /// subscribe the points again that wait for that.
    pub(super) fn restarts_due(&mut self, now: Instant) {
        if let Some((told_by, _)) = self.restarts.cue.take_if(|(_, due)| *due <= now) {
            self.restart_check(now, told_by);
        }
        self.subscribe_owed(now);
    }

    /// Read the device's restart time for a cue, at most once a lifetime.
    /// A device without that property is recovered at its next renewal.
    fn restart_check(&mut self, now: Instant, told_by: ToldBy) {
        let lifetime = self.lifetime();
        let read = self.restarts.gated.is_some_and(|at| now < at + lifetime);
        let waits = self.restarts.answers.waits(now);
        if !waits && !read && !self.restarts.asking {
            self.restarts.gated = Some(now);
            self.read_restart_time(told_by);
        }
    }

    /// What came of reading device `instance`'s Time_Of_Device_Restart alone,
    /// as `told_by` made the hub look, and what the probes after found if
    /// nothing came. A read finding no such Device object learns nothing, and
    /// asks the device its name; one finding no such property is kept only for
    /// an instance an answer named.
    pub(super) fn timed(
        &mut self,
        (instance, told_by): (u32, ToldBy),
        time: Restart,
        probed: Option<Probed<u32>>,
    ) {
        self.restarts.asking = false;
        match time {
            Restart::Silent => self.time_lost(probed),
            Restart::Failed => self.time_failed(),
            Restart::Unproven(why) => self.judged(why),
            Restart::NoDevice => self.name_device(),
            // Of an instance no answer named (a forged row's, say): it may
            // not be the device's, so it doesn't turn restart reads off.
            Restart::Absent if self.known() != Some(instance) => {}
            Restart::Absent => self.restarts.answers.refused(),
            Restart::At(raw) => {
                self.restarts.answers.given(false);
                self.took_time(instance, &raw, told_by);
            }
        }
    }

    /// Nothing came for the time asked alone, and `probed` says whether the
    /// device is there: `None` for one known to be silent.
    fn time_lost(&mut self, probed: Option<Probed<u32>>) {
        let Some(probed) = probed else { return };
        self.line.doubt();
        if let Some(why) = probed.end.unproven() {
            return self.judged(why);
        }
        let error = match &probed.end {
            ProbeEnd::Silent(Some(error)) => error.to_string(),
            _ => String::from("the device isn't answering"),
        };
        match self.take_probes(probed) {
            Some(true) => self.time_unheard(),
            Some(false) => self.went_silent(&error),
            None => self.time_failed(),
        }
    }

    /// Device `instance` gave `raw` as its Time_Of_Device_Restart, asked for
    /// it as `told_by` made the hub look: another than the last is a restart.
    fn took_time(&mut self, instance: u32, raw: &[u8], told_by: ToldBy) {
        let now = Reading::of(raw);
        let names = |row: &Row| row.shared.identity() == Some(instance);
        let restarts = &mut self.restarts;
        restarts.learnt = true;
        // As many as the points name, whatever the device calls itself.
        let rows = &self.rows;
        restarts.known.retain(|known, _| {
            let names = |row: &Row| row.shared.identity() == Some(*known);
            rows.values().any(names)
        });
        if !rows.values().any(names) {
            return;
        }
        let before = restarts.known.insert(instance, now.clone());
        if before.is_some_and(|before| !before.agrees(&now)) {
            self.restarted(instance, now, told_by);
        }
    }

    /// Device `instance` restarted, by its time `at`: tell its points, and
    /// subscribe again those that were subscribed or wait to be.
    fn restarted(&mut self, instance: u32, at: Reading, told_by: ToldBy) {
        tracing::info!("device {instance} at {} restarted", self.address);
        // Octets that say no time say that it is another, and not which.
        if let Reading::At(at) = at {
            let restarted = Restarted {
                count: 1,
                when: SystemTime::now(),
                told_by,
                at,
            };
            for row in self.rows.values() {
                if row.shared.identity().is_none_or(|own| own == instance) {
                    row.shared.restarted(restarted.clone());
                    self.restarts.noted = true;
                }
            }
        }
        let owed = self.rows.iter().filter(|(_, row)| row.resubscribes());
        self.restarts.owed.extend(owed.map(|(process, _)| *process));
        self.subscribe_owed(Instant::now());
    }

    /// The end of a job was taken in: tell the points of a restart that
    /// nothing else in it told them of.
    pub(super) fn tell_restarts(&mut self) {
        if std::mem::take(&mut self.restarts.noted) {
            for row in self.rows.values() {
                row.shared.tell_restart(self.seq());
            }
        }
    }

    /// Subscribe the points again that the device lost as it restarted, if
    /// it answers. A subscription held is dropped, so it stops renewing (the
    /// start's own takes its place on the device, which keeps one a
    /// subscriber and object), and may still be cancelled.
    fn subscribe_owed(&mut self, now: Instant) {
        let restarts = &mut self.restarts;
        let since = |at: Instant| now.saturating_duration_since(at);
        let quiet = restarts.subscribed.is_some_and(|at| since(at) < QUIET);
        if restarts.owed.is_empty() || quiet || self.line.is_silent() {
            return;
        }
        let mut again = Vec::new();
        for process in std::mem::take(&mut restarts.owed) {
            // It may have been given up, or be polled for good, since.
            let row = self.rows.get_mut(&process);
            let Some(row) = row.filter(|row| row.resubscribes()) else {
                continue;
            };
            if matches!(row.mode, Mode::Cov(..)) {
                self.lingering.lapses(process);
            }
            row.mode = Mode::Queued;
            again.push(process);
        }
        if again.is_empty() {
            return;
        }
        tracing::info!(
            "subscribing the {} points at {} again, as the device restarted",
            again.len(),
            self.address
        );
        restarts.subscribed = Some(now);
        self.ops.extend(again.into_iter().map(Op::Start));
    }
}

impl Row {
    /// Whether a restart of the device has it subscribed again: it is
    /// subscribed, or waits to be after a failure.
    fn resubscribes(&self) -> bool {
        let wanted = !self.removing && !self.shared.is_stopped();
        wanted
            && match self.mode {
                Mode::Cov(..) => true,
                Mode::Polled | Mode::Waiting => self.resubscribe.is_some(),
                Mode::Queued | Mode::Starting | Mode::Held | Mode::Gone => false,
            }
    }
}
