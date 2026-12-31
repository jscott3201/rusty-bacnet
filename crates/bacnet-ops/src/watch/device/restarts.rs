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
//! ([`asked`]). It is read alone once when the points are first subscribed.
//! With none subscribed, and where the polls lack it, it is read alone once in
//! the gap after the first that is answered (#3343), so that the first restart
//! that is announced is told too. The points' instance has to be known for
//! that: it isn't where the device refuses to say it, the discovery table had
//! none as they were added, and each is polled. After that it is read alone for
//! a cue, where no poll asks for it soon ([`cues`]). A read finding no such
//! Device object learns nothing, and asks the device its name. A restart
//! notification's own time isn't taken.
//!
//! A device that takes ReadPropertyMultiple and doesn't say which it is, and
//! that is watched by its address alone, gives the time in no poll. So a restart
//! that it doesn't announce is found by a call only. A poll could ask for the
//! time of the instance that it is known by, but nothing in the answer would
//! prove whose that is. That is what watching an instance at an address is for
//! ([`exact`](super::exact)).
//!
//! As the time is kept for each instance, units of different ones that answer
//! in turn at an address tell of no restart. Two of the same instance can't be
//! told apart: each change between them is a restart.
//!
//! A following point takes the time along as its device moves, so a restart on
//! the way is told as the device is first asked where it is then. Where other
//! points of the device are already, the reading taken last is kept: whichever
//! side has the older one is told of what it missed.
//!
//! The points of a device that restarted are subscribed again at once, but
//! not within [`QUIET`] of the last time, or of the first subscription: then
//! they are when that is over. Those polled after a failure are tried again
//! with them. A device without that property, or without a clock that moves,
//! or whose time moves by itself ([`known`]), tells nothing, and its points
//! are recovered at their renewal.

mod asked;
mod cues;
mod known;
mod reading;

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use bacnet_transport::port::TransportPort;
use bacnet_types::primitives::BACnetTimeStamp;
use tokio::time::Instant;

use super::super::jobs::time::Restart;
use super::super::shared::Shared;
use super::super::{Restarted, ToldBy};
use super::{Device, Mode, Op, Row};
use crate::client::batch::isolate::{ProbeEnd, Probed};
use crate::device::QUIET;
use asked::Answers;
use cues::Cues;
pub(in crate::watch) use known::Known;
use known::Says;
use reading::Reading;

/// The first reading of the time since the points were last given up, which a
/// restart is told from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum First {
    /// Nothing asked for it yet.
    #[default]
    Unasked,
    /// It goes in the gap after a poll.
    Due,
    /// It was taken, or asked for alone.
    Asked,
}

/// What a scheduler knows of its device's restarts.
#[derive(Debug, Default)]
pub(super) struct Restarts {
    /// The time of each instance that points name here.
    known: BTreeMap<u32, Known>,
    /// Whether it was read since the points were last given up.
    first: First,
    /// How the device answers for it.
    answers: Answers,
    /// What has it read alone.
    cues: Cues,
    /// When the points were first subscribed, or last subscribed again.
    subscribed: Option<Instant>,
    /// The points to subscribe again, as the device restarted: once
    /// [`QUIET`] is over, if they are still subscribed then or wait to be.
    owed: BTreeSet<u32>,
    /// A restart was noted on the points, and may not be told to each yet.
    noted: bool,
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
            cues: self.cues.given_up(dropped),
            ..Self::default()
        };
    }

    /// A poll goes, which may ask for the time.
    pub(super) fn polls(&mut self) {
        self.cues.asked();
    }

    /// The silent device answered something.
    pub(super) fn answers_again(&mut self) {
        self.cues.answers_again();
    }

    /// What is known of the time of device `instance`, for its points that go
    /// elsewhere with it.
    pub(super) fn time_of(&self, instance: u32) -> Option<Known> {
        self.known.get(&instance).cloned()
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// A point of the device was subscribed: the first time, [`QUIET`] starts
    /// and its Time_Of_Device_Restart is read once, so its first restart can
    /// be told from it.
    pub(super) fn restart_learnt(&mut self) {
        let restarts = &mut self.restarts;
        restarts.subscribed.get_or_insert_with(Instant::now);
        if restarts.first == First::Unasked {
            restarts.first = First::Asked;
            self.learn_time();
        }
    }

    /// A poll is taken in that found the device there. If it left the time
    /// unknown, that is read alone once, in the gap after it, for the first
    /// restart to be told from it (#3343). A cue that waits has it read as
    /// well, and not before its wait is over: if the poll was lost, a read
    /// right after it may be too, and two in a row leave the time out. Left
    /// out, it waits for the hourly read, but not where the poll was only
    /// `unfit` with it: the device may give it alone.
    pub(super) fn time_unlearnt(&mut self, unfit: bool) {
        let Restarts { answers, cues, .. } = &self.restarts;
        let goes = unfit || (answers.serve_cues() && !cues.any());
        if goes && self.restarts.first == First::Unasked && self.watched().is_some() {
            self.restarts.first = First::Due;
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

    /// The point `shared` is about to come here with its device, of whose time
    /// `before` was known where it was. If the points here had another from
    /// the device since, that restart is told to this one now. If theirs is
    /// the older, as the device was elsewhere and is back, the restart is told
    /// to them.
    pub(super) fn came_with(&mut self, shared: &Shared, before: Known) {
        let Some(instance) = shared.identity() else {
            return;
        };
        let known = self.restarts.known.entry(instance);
        let known = known.or_insert_with(|| before.clone());
        if before.is_newer(known) {
            let missed = before.since(known).cloned();
            *known = before;
            if let Some(at) = missed {
                self.changed(instance, at, ToldBy::Poll);
            }
        } else if let Some(Reading::At(at)) = known.since(&before) {
            shared.restarted(restarted(at.clone(), ToldBy::Poll));
            self.restarts.noted = true;
        }
    }

    /// Every tick: read the time for a cue, and subscribe the points again
    /// that wait for that.
    pub(super) fn restarts_due(&mut self, now: Instant) {
        self.cue_due(now);
        self.subscribe_owed(now);
    }

    /// What came of reading device `instance`'s Time_Of_Device_Restart alone,
    /// as `told_by` made the hub look, and what the probes after found if
    /// nothing came. A read finding no such Device object learns nothing, and
    /// asks the device its name. Without a cue, that instance isn't read again
    /// within the hour. One finding no such property, of an instance that no
    /// answer named, says so of that instance only.
    pub(super) fn timed(
        &mut self,
        (instance, told_by): (u32, ToldBy),
        time: Restart,
        probed: Option<Probed<u32>>,
    ) {
        self.restarts.cues.read();
        let first = std::mem::replace(&mut self.restarts.first, First::Asked);
        if first == First::Due && !matches!(time, Restart::At(_)) {
            // Left out, no cue has it read again: its hour does.
            self.restarts.answers.goes_alone();
        }
        if matches!(time, Restart::NoDevice | Restart::Absent | Restart::At(_)) {
            self.restarts.cues.served();
        }
        match time {
            Restart::Silent => self.time_lost(probed),
            Restart::Failed => self.time_failed(),
            Restart::Unproven(why) => {
                self.cue_lost(false);
                self.judged(why);
            }
            Restart::NoDevice => {
                self.restarts.answers.not_there(instance);
                self.name_device();
            }
            // Of an instance no answer named (a forged row's, say): it may
            // not be the device's, so only its own reads are off.
            Restart::Absent if self.known() != Some(instance) => {
                self.restarts.answers.refused_by(instance);
            }
            Restart::Absent => self.restarts.answers.refused(),
            Restart::At(raw) => {
                self.restarts.answers.given(false);
                self.took_time(instance, &raw, told_by);
            }
        }
        // The device named itself another meanwhile: that one's isn't known.
        if self.watched().is_some_and(|watched| watched != instance) {
            self.restarts.cues.own();
        }
    }

    /// Nothing came of the request that went for a cue, the device being
    /// silent if `silent`.
    fn cue_lost(&mut self, silent: bool) {
        let cap = self.lifetime();
        self.restarts.cues.lost(Instant::now(), cap, silent);
    }

    /// Nothing came for the time asked alone, and `probed` says whether the
    /// device is there: `None` for one known to be silent.
    fn time_lost(&mut self, probed: Option<Probed<u32>>) {
        let Some(probed) = probed else {
            return self.cue_lost(true);
        };
        self.line.doubt();
        if let Some(why) = probed.end.unproven() {
            self.cue_lost(false);
            return self.judged(why);
        }
        let error = match &probed.end {
            ProbeEnd::Silent(Some(error)) => error.to_string(),
            _ => String::from("the device isn't answering"),
        };
        match self.take_probes(probed) {
            Some(true) => self.time_unheard(),
            Some(false) => {
                self.cue_lost(true);
                self.went_silent(&error);
            }
            None => self.time_failed(),
        }
    }

    /// Device `instance` gave `raw` as its Time_Of_Device_Restart, asked for
    /// it as `told_by` made the hub look: another than the last is a restart,
    /// unless the time moves by itself.
    fn took_time(&mut self, instance: u32, raw: &[u8], told_by: ToldBy) {
        let now = Reading::of(raw);
        let names = |row: &Row| row.shared.identity() == Some(instance);
        let restarts = &mut self.restarts;
        restarts.first = First::Asked;
        // As many as the points name, whatever the device calls itself.
        let rows = &self.rows;
        restarts.known.retain(|known, _| {
            let names = |row: &Row| row.shared.identity() == Some(*known);
            rows.values().any(names)
        });
        if !rows.values().any(names) {
            return;
        }
        let read = Instant::now();
        let Some(known) = restarts.known.get_mut(&instance) else {
            restarts.known.insert(instance, Known::first(read, now));
            return;
        };
        let moved = known.moves();
        match known.takes(read, now.clone()) {
            Says::Same => {}
            Says::Restarted => self.changed(instance, now, told_by),
            Says::Nothing => {
                restarts.answers.leave_out();
                if !moved {
                    tracing::info!(
                        "the restart time of device {instance} at {} moves by itself: it \
                         tells of no restart until it stands, and is read once an hour",
                        self.address
                    );
                }
            }
        }
    }

    /// Whether the time of the points' device moves by itself.
    fn time_moves(&self) -> bool {
        let known = |instance| self.restarts.known.get(&instance);
        self.watched().and_then(known).is_some_and(Known::moves)
    }

    /// Device `instance` restarted, by its time `at`: tell its points,
    /// subscribe again those that were subscribed or wait to be, and have the
    /// time read once more ([`cues`]).
    fn changed(&mut self, instance: u32, at: Reading, told_by: ToldBy) {
        let cap = self.lifetime();
        self.restarts.cues.changed(Instant::now(), cap);
        tracing::info!("device {instance} at {} restarted", self.address);
        // Octets that say no time say that it is another, and not which.
        if let Reading::At(at) = at {
            let restarted = restarted(at, told_by);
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

/// A restart that the hub learnt of now, for a point: its count is the
/// point's own ([`Shared::restarted`](super::super::shared::Shared::restarted)).
fn restarted(at: BACnetTimeStamp, told_by: ToldBy) -> Restarted {
    Restarted {
        count: 1,
        when: SystemTime::now(),
        told_by,
        at,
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
