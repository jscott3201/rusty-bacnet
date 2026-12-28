//! One device's scheduler: a task per watched device that starts, polls
//! and cancels its points, one job at a time.
//!
//! The loop's arms never await: a job (a start, a cancel or a poll of
//! every point due) is one owned future the loop polls beside its wake-up
//! and a tick, so nothing it waits for can sit unpolled while the loop is
//! busy, and it holds no lock across an await. Points arrive through the
//! device's inbox and leave by their stop flag; a point removed while its
//! start runs is cancelled once the start ends. When the device has no
//! points left the task ends, deciding so under the table's lock so no
//! arrival is stranded.
//!
//! The device's polled points are read together, every `poll_every` from
//! one poll's start to the next ([`schedule`]). The check reads of
//! its subscribed points ride in its polls ([`polls`]), as does the first
//! read of those its silence made unreachable, and a cap on its
//! subscriptions ranks its points for them ([`slots`]).
//!
//! A request left unanswered is followed by a probe, which tells a device
//! that stopped answering, probed after a wait from then on ([`presence`]),
//! from an object of it that never answers, which is asked for alone ([`alone`]).
//! Points it answers alone, and never together, are asked in two requests
//! ([`splits`]).
//!
//! When the device is silent, or left a subscription unanswered, a job asks
//! where the device's instance went. The address it finds, or one a following
//! handle moved to ([`DeviceSlot::moved`]), is a cue ([`moves`]): a job
//! reads which device answers there, and only one naming the instance
//! gives every pinned point up with [`Why::Moved`] and hands every
//! following one to the scheduler there ([`follow`]): their renewals here
//! stop and nothing more is sent for them here, cancels included, so a
//! subscription still held here lapses with its lifetime. The move doesn't
//! stick for pinned points: a point arriving later starts as any other, and
//! the given-up points start again once the address answers or announces
//! itself for the instance again.
//!
//! Cancels go while the device answers. After one it leaves unanswered the
//! others wait for the next poll, and while it is silent they wait with
//! everything else, holding no other request up. As a silent device's wait
//! ends the probe goes first; the cancels go once the device answers, or,
//! that probe left unanswered, one as the next wait ends, so a device that
//! answers no read still sees them. A cancel the client or its link failed
//! to send says nothing of the device. Once the device has no points left they are dropped
//! instead, so dropping every point of a silent device costs at most one
//! cancel's wait; what they would have cancelled lapses with its lifetime,
//! and counts against a cap on the device's subscriptions until then
//! ([`slots`]).
//!
//! Each point keeps the instance its address named when its watch started,
//! a following point the instance it follows ([`identity`]): another device
//! answering there is never taken for it, and the device announcing itself
//! again is subscribed again early. When the device is asked which instance
//! it is, [`naming`] says.

mod alone;
#[cfg(test)]
mod bare;
mod follow;
mod identity;
mod job;
mod missing;
mod moves;
mod naming;
mod polls;
mod presence;
mod schedule;
mod slots;
mod splits;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_client::client::{ManagedCovSubscription, ManagedCovSubscriptionEvent};
use bacnet_client::host::renewal_error;
use bacnet_transport::port::TransportPort;
use bacnet_types::error::Error;
use tokio::sync::broadcast::{self, error::TryRecvError};
use tokio::time::Instant;

use super::Why;
use super::asks;
use super::hub::{Inner, Phase, Source};
use super::jobs::{self, Answer, Asking, CancelEnd, Outcome, Polled, Skipped, Started};
use super::notes::REFUSED_BEFORE;
use super::shared::{Arrival, DeviceSlot, FirstSample, Running, Shared};
use super::support::fills_table;
use crate::client::batch::isolate::Probed;
use crate::client::{failed_locally, unreachable};
use crate::device::DeviceAddress;
use crate::format::PropertyError;
use crate::limits::charged;
use job::Job;
use presence::Silence;

/// How often the scheduler looks at renewals and what is due.
const TICK: Duration = Duration::from_millis(250);

enum Mode {
    /// Waiting for the device.
    Queued,
    /// Its start job is running.
    Starting,
    /// Subscribed; the client renews it.
    Cov(
        Box<ManagedCovSubscription>,
        broadcast::Receiver<ManagedCovSubscriptionEvent>,
    ),
    /// Polled.
    Polled,
    /// No route to its device is known: looked for again at
    /// `resubscribe`.
    Waiting,
    /// Its start was answered while its address was said to hold another
    /// device: it waits for the device there to say which it is
    /// ([`identity`]).
    Held,
    /// Given up ([`Phase::Gone`]).
    Gone,
}

struct Row {
    shared: Arc<Shared>,
    running: Running,
    mode: Mode,
    /// Removed while starting: cancel once the start ends.
    removing: bool,
    /// Given up because the device of this instance answers elsewhere
    /// now, or another answers at its address: started again if its
    /// address answers for that instance again.
    moved: Option<u32>,
    /// Given up as its device didn't say which it is ([`naming`]).
    unsaid: bool,
    /// When to start again, and the wait that led there.
    resubscribe: Option<(Instant, Duration)>,
    /// Polled because the device's subscriptions are capped and points
    /// ranked ahead hold them ([`slots`]): started again once one is its.
    capped: bool,
    /// When its subscription was made or its last check read was due
    /// ([`polls`]).
    checked: Option<Instant>,
    /// When the check read that last disagreed came back, if the last one
    /// did ([`polls`]).
    suspected: Option<Instant>,
    /// When a check read last found its subscription silent, and the wait
    /// before it subscribed again ([`polls`]).
    silenced: Option<(Instant, Duration)>,
    /// How its object answers, and what it is asked alone ([`alone`]).
    alone: alone::Alone,
}

enum Op {
    Start(u32),
    /// Ask where the device of an instance went.
    Locate(u32),
    /// Ask which device answers at an address the device of an instance
    /// is said to have moved to ([`moves`]).
    Arrived(u32, DeviceAddress),
    /// Ask whether the device of an instance still answers at the address,
    /// another having named itself so ([`moves`]).
    Left(u32),
    /// Which device answers at the address, or when it restarted.
    Check(identity::Check),
    Cancel {
        shared: Arc<Shared>,
        /// What the cancel keeps counted until it ends.
        holder: Holder,
        managed: Option<ManagedCovSubscription>,
    },
}

impl Op {
    /// Whether it goes only while the device answers: a start or a cancel.
    fn waits(&self) -> bool {
        matches!(self, Self::Start(_) | Self::Cancel { .. })
    }
}

/// What a cancel holds until it ends.
enum Holder {
    /// The point's row, done once cancelled.
    Row(Box<Row>),
    /// A count of its own: the cancel of an earlier attempt's subscription
    /// for a point that stays.
    Alone(Running),
}

enum Done {
    Started(u32, Box<Started>),
    /// The cancel of a process's subscription ended, as it did.
    Cancelled(u32, Holder, CancelEnd),
    Polled(Polled),
    /// Where the instance looked for is said to answer now, if anywhere
    /// else.
    Located(u32, Option<DeviceAddress>),
    /// The instance the device at an address named itself, asked for a
    /// move of an instance there.
    Arrived(u32, DeviceAddress, Option<u32>),
    /// What the device at the address answered, asked whether the device
    /// of an instance is still there.
    Left(u32, Answer),
    Checked(identity::Checked),
    /// What the probes found ([`presence`]).
    Probes(Probed<u32>),
    /// What came of points asked alone, and why they were.
    Alone(alone::Purpose, asks::Alone),
    /// What came of a request sent to test what the device's silence taught.
    Tested(alone::Tested, Result<(), Error>),
}

struct Device<T: TransportPort + 'static> {
    inner: Arc<Inner<T>>,
    /// Where the device answers: the scheduler's key.
    address: DeviceAddress,
    /// What the table knows of the scheduler: its inbox, and what was
    /// announced at the address.
    slot: Arc<DeviceSlot>,
    /// The instances whose locate is queued or running.
    locating: BTreeSet<u32>,
    /// Which device answers at the address, and when it restarted.
    ids: identity::Ids,
    /// The reads where the device is said to have moved.
    moves: moves::Moves,
    rows: BTreeMap<u32, Row>,
    ops: VecDeque<Op>,
    /// Whether the device answers, and what waits for that.
    line: presence::Line,
    /// When its polls are due.
    schedule: schedule::Schedule,
    /// The check reads out with the poll running.
    checking: Option<polls::Checking>,
    /// The subscriptions the device may hold that no subscribed point
    /// renews ([`slots`]).
    lingering: slots::Lingering,
    /// The points it never answers in one request ([`splits`]).
    splits: splits::Splits,
}

/// Run `device`'s points until it has none left.
pub(super) async fn run<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    slot: Arc<DeviceSlot>,
) {
    let left = inner.registry.table().lapsing.remove(&address);
    let lifetime = inner.options.lifetime.duration();
    let mut device = Device {
        inner,
        address,
        slot: Arc::clone(&slot),
        locating: BTreeSet::new(),
        ids: identity::Ids::default(),
        moves: moves::Moves::default(),
        rows: BTreeMap::new(),
        ops: VecDeque::new(),
        line: presence::Line::new(slot.contact.tries()),
        schedule: schedule::Schedule::default(),
        checking: None,
        lingering: slots::Lingering::new(lifetime, left.unwrap_or_default()),
        splits: splits::Splits::default(),
    };
    let mut job: Option<Job> = None;
    // Told of silent devices behind the same router that answer again.
    let mut back = device.inner.client.limits().back(device.address.network());
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        #[cfg(test)]
        device.inner.registry.turns.count(device.line.is_silent());
        let arrivals: Vec<Arrival> = slot.inbox().drain(..).collect();
        device.arrive(arrivals);
        if let Some((instance, to)) = slot.take_moved() {
            device.cue_move(instance, to, false);
        }
        device.heard();
        device.reap();
        device.rebalance();
        if job.as_ref().is_some_and(|job| device.gives_way(job))
            && let Some(job) = job.take()
        {
            device.put_off(job);
        }
        if job.is_none() {
            job = device.launch();
        }
        if job.is_none() && device.rows.is_empty() && device.ops.is_empty() {
            #[cfg(test)]
            {
                let hook = device.inner.registry.before_end.lock().unwrap().take();
                if let Some(hook) = hook {
                    hook();
                }
            }
            // An arrival may have come since the inbox was drained; under
            // the table's lock none can come, so an empty inbox ends it.
            let mut table = device.inner.registry.table();
            if slot.inbox().is_empty() {
                if table
                    .devices
                    .get(&device.address)
                    .is_some_and(|known| Arc::ptr_eq(known, &slot))
                {
                    table.devices.remove(&device.address);
                }
                table.replaced.retain(|_, addresses| {
                    addresses.remove(&device.address);
                    !addresses.is_empty()
                });
                // What may linger on the device still counts for the next
                // scheduler there.
                let now = Instant::now();
                table.lapsing.retain(|_, left| {
                    left.retain(|_, until| *until > now);
                    !left.is_empty()
                });
                let left = device.lingering.left();
                if !left.is_empty() {
                    table.lapsing.insert(device.address.clone(), left);
                }
                return;
            }
            continue;
        }
        // A poll, or a silent device's probe, goes at its instant, not at
        // the tick after it.
        let now = Instant::now();
        let silent = device.line.is_silent();
        let next = match silent {
            true => device.line.next(now),
            false => device.schedule.next(now),
        };
        let next = next.filter(|_| job.as_ref().is_none_or(|job| device.may_put_off(job)));
        let room = job.as_ref().and_then(|job| device.waits_until(job));
        let next = room.or(next);
        // Only what is told while it is silent matters.
        if let Some(back) = back.as_mut().filter(|_| !silent) {
            back.mark_unchanged();
        }
        // Unbiased: a flood of wake-ups can't keep the job or the tick
        // unpolled. Any order is safe, as each turn takes in everything
        // noted before it waits, and a wake-up not taken stays stored.
        tokio::select! {
            () = slot.wake.notified() => {}
            done = async { job.as_mut().expect("guarded by the arm's condition").await },
                if job.is_some() =>
            {
                let went = job.take().and_then(|job| device.went(&job));
                device.done(done, went);
            }
            told = async { back.as_mut().expect("guarded by the arm's condition").changed().await },
                if silent && back.is_some() =>
            {
                match told {
                    Ok(()) => device.line.probe_now(),
                    Err(_) => back = None,
                }
            }
            () = tokio::time::sleep_until(next.unwrap_or(now)), if next.is_some() => {}
            _ = tick.tick() => device.tick(),
        }
    }
}

impl<T: TransportPort + 'static> Device<T> {
    fn seq(&self) -> &std::sync::atomic::AtomicU64 {
        &self.inner.registry.seq
    }

    /// Take in points handed to the device.
    fn arrive(&mut self, arrivals: Vec<Arrival>) {
        for Arrival { shared, running } in arrivals {
            let process = shared.process;
            let row = Row {
                shared,
                running,
                mode: Mode::Queued,
                removing: false,
                moved: None,
                unsaid: false,
                resubscribe: None,
                capped: false,
                checked: None,
                suspected: None,
                silenced: None,
                alone: alone::Alone::default(),
            };
            self.ops.push_back(Op::Start(process));
            self.rows.insert(process, row);
            self.arrived_silent(process);
        }
    }

    /// Remove the points whose last lease went.
    fn reap(&mut self) {
        let stopped: Vec<u32> = self
            .rows
            .iter()
            .filter(|(_, row)| !row.removing && row.shared.is_stopped())
            .map(|(process, _)| *process)
            .collect();
        for process in stopped {
            self.remove(process);
        }
    }

    /// Stop watching `process`, cancelling what it holds on the device.
    fn remove(&mut self, process: u32) {
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        match row.mode {
            Mode::Starting => {
                // The start's end decides.
                row.removing = true;
                return;
            }
            Mode::Queued => self
                .ops
                .retain(|op| !matches!(op, Op::Start(start) if *start == process)),
            _ => {}
        }
        let Some(mut row) = self.rows.remove(&process) else {
            return;
        };
        let managed = match std::mem::replace(&mut row.mode, Mode::Gone) {
            Mode::Cov(managed, _) => Some(*managed),
            _ => None,
        };
        self.cancel(row, managed);
    }

    /// Queue `row`'s cancel if it holds or may hold a subscription;
    /// otherwise it is done.
    fn cancel(&mut self, row: Row, managed: Option<ManagedCovSubscription>) {
        if managed.is_none() && !self.lingering.uncancelled(row.shared.process) {
            return self.finish(row);
        }
        let shared = Arc::clone(&row.shared);
        self.queue_cancel(&shared, Holder::Row(Box::new(row)), managed);
    }

    fn queue_cancel(
        &mut self,
        shared: &Arc<Shared>,
        holder: Holder,
        managed: Option<ManagedCovSubscription>,
    ) {
        self.lingering.cancelling(shared.process, managed.is_some());
        self.inner
            .registry
            .cancelling
            .fetch_add(1, Ordering::Relaxed);
        self.ops.push_back(Op::Cancel {
            shared: Arc::clone(shared),
            holder,
            managed,
        });
    }

    /// `row` is done: say so, and count it out.
    fn finish(&self, row: Row) {
        let note = row.shared.lock().snapshot.note.clone();
        row.shared.set_state(self.seq(), None, Phase::Stopped, note);
        drop(row.running);
    }

    /// Start the next job, if the device is idle and one is due. On a device
    /// that answers, the probes that settle a doubt go first ([`presence`]),
    /// then a queued op, then a poll of its polled points and the check
    /// reads due, and last a point asked alone ([`alone`]); once a start or
    /// a cancel went unanswered, the others may have to wait for the next
    /// poll ([`Device::starts_wait`]). On a silent device the ops go but
    /// starts and cancels, then its probe once the wait is over, or, the one
    /// before that unanswered, a cancel; with no points left the cancels end
    /// without a request ([`slots`]).
    fn launch(&mut self) -> Option<Job> {
        self.cancels_first();
        // With none waiting, a later start holds up no other.
        if !self.ops.iter().any(|op| matches!(op, Op::Start(_))) {
            self.line.starts_whole();
        }
        if self.line.is_silent() && self.rows.is_empty() {
            self.drop_cancels();
        }
        if self.line.is_silent() {
            if let Some(op) = self.take_op(|op| !op.waits()) {
                return self.run(op);
            }
            if self.cancel_goes()
                && let Some(op) = self.take_op(|op| matches!(op, Op::Cancel { .. }))
            {
                return self.run(op);
            }
            return self.probe_job();
        }
        if let Some(job) = self.probe_job() {
            return Some(job);
        }
        loop {
            let held = self.starts_wait();
            if let Some(op) = self.take_op(|op| !held || !op.waits()) {
                return self.run(op);
            }
            if let Some(job) = self.poll_job() {
                return Some(job);
            }
            // Nothing to poll at this instant: what waited for it goes.
            if !held || self.starts_wait() {
                return self.gap_job().or_else(|| self.early_job());
            }
        }
    }

    /// Take the first op queued that `goes`.
    fn take_op(&mut self, goes: impl Fn(&Op) -> bool) -> Option<Op> {
        let at = self.ops.iter().position(goes)?;
        self.ops.remove(at)
    }

    /// The job for `op`; the next one when there is nothing left to do for
    /// it.
    fn run(&mut self, op: Op) -> Option<Job> {
        let inner = Arc::clone(&self.inner);
        let account = Arc::clone(&inner.account);
        match op {
            Op::Start(process) => {
                self.supersede(process);
                // The device an answer named for the address's other points
                // is this one's too, unless an answer named one for it.
                let known = self.known();
                let slot = self.may_subscribe(process);
                let name = self.line.may_name();
                let probes = self.probes(self.inner.options.silent_after);
                let row = self.rows.get_mut(&process)?;
                row.alone.restart();
                let asking = Asking {
                    attempts: self
                        .line
                        .start_goes(row.alone.answers(), row.alone.needed.take()),
                    slot,
                    name,
                    unsaid: self.line.unsaid(),
                    probes,
                    mute: row.alone.mute(),
                };
                if known.is_some() {
                    row.shared.learn(known, true);
                }
                row.mode = Mode::Starting;
                // Nothing reported before stands; what its subscription
                // reports, even before the start ends, does.
                row.shared.lock().reference.restart();
                let shared = Arc::clone(&row.shared);
                let address = self.address.clone();
                Some(self.job(async move {
                    let start = jobs::start(inner, shared, address, asking);
                    let started = charged(account, start).await;
                    Done::Started(process, Box::new(started))
                }))
            }
            Op::Locate(instance) => {
                let address = self.address.clone();
                Some(self.job(async move {
                    Done::Located(instance, jobs::locate(inner, address, instance).await)
                }))
            }
            Op::Check(check) => Some(self.check_job(check)),
            Op::Arrived(instance, to) => self.arrival_job(instance, to).or_else(|| self.launch()),
            Op::Left(instance) => self.left_job(instance).or_else(|| self.launch()),
            Op::Cancel {
                shared,
                holder,
                managed,
            } => {
                let process = shared.process;
                let point = (shared.point.clone(), shared.sends(), self.address.clone());
                Some(self.job(async move {
                    let ended = jobs::cancel(inner, process, point, managed).await;
                    Done::Cancelled(process, holder, ended)
                }))
            }
        }
    }

    /// Take in what came of a job, whose first request `went` then, `None`
    /// when it sent none. A job may wait for long before that, for the
    /// device's gate or the path to its network (#3188), and that says
    /// nothing of the device: what is timed from a request starts there.
    fn done(&mut self, done: Done, went: Option<Instant>) {
        self.heard_from(&done);
        let went = went.unwrap_or_else(Instant::now);
        match done {
            Done::Started(process, started) => self.started(process, *started, went.elapsed()),
            Done::Cancelled(process, holder, ended) => {
                self.lingering
                    .cancelled(process, ended == CancelEnd::Answered);
                self.inner
                    .registry
                    .cancelling
                    .fetch_sub(1, Ordering::Relaxed);
                match holder {
                    Holder::Row(row) => self.finish(*row),
                    Holder::Alone(running) => drop(running),
                }
                if ended == CancelEnd::Unanswered {
                    self.left_unanswered();
                }
            }
            Done::Polled(polled) => self.polled(polled),
            Done::Located(instance, to) => {
                self.locating.remove(&instance);
                if let Some(to) = to {
                    self.cue_move(instance, to, true);
                }
            }
            Done::Arrived(instance, to, found) => self.arrived(instance, to, found),
            Done::Left(instance, answer) => self.left(instance, answer),
            Done::Checked(checked) => self.checked(checked),
            Done::Probes(probed) => self.probes_done(probed),
            Done::Alone(purpose, asked) => self.asked_alone(purpose, went, asked),
            Done::Tested(tested, came) => self.tested(tested, came),
        }
    }

    /// Ask where the device of `instance` went, unless that is under way.
    fn locate(&mut self, instance: u32) {
        if self.locating.insert(instance) {
            self.ops.push_back(Op::Locate(instance));
        }
    }

    /// Ask where the devices of the points went, those that wait for their
    /// device's name included: each instance once.
    fn locate_all(&mut self) {
        let instances: BTreeSet<u32> = self
            .rows
            .values()
            .filter(|row| !matches!(row.mode, Mode::Gone) || row.waits_for_name())
            .filter_map(|row| row.shared.identity())
            .collect();
        for instance in instances {
            self.locate(instance);
        }
    }

    fn started(&mut self, process: u32, mut started: Started, took: Duration) {
        self.asked_along(started.naming, true);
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
        let retry_cov = self.inner.options.retry_cov;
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
        let unread = |error: &Error| unreachable(error) || failed_locally(error);
        if !first.as_ref().is_err_and(unread) {
            self.line.starts_whole();
        }
        let read_at = started
            .read_at
            .unwrap_or_else(|| (Instant::now(), std::time::SystemTime::now()));
        let first_at = read_at.0;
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
                *shared.lock().own_note() = None;
                shared.read(seq, rows, false, Some(first_at));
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
        let refused = match shared.increment {
            Some(_) => Why::IncrementRefused,
            None => Why::Refused,
        };
        // `None` when nothing was asked: the first read had no answer.
        let refusal = match started.outcome {
            Outcome::Asked(Ok(managed)) if leaving => {
                let row = self.rows.remove(&process).expect("looked up above");
                self.cancel(row, Some(managed));
                return;
            }
            Outcome::Asked(Ok(managed)) => {
                let events = managed.events();
                row.mode = Mode::Cov(Box::new(managed), events);
                row.resubscribe = None;
                row.capped = false;
                self.lingering.subscribed(process);
                row.checked = Some(Instant::now());
                {
                    let mut entry = shared.lock();
                    entry.snapshot.why = None;
                    // Subscribed: a first read's error no longer stands.
                    entry.failure = None;
                }
                shared.set_state(seq, Some(Source::Cov), Phase::Live, None);
                self.subscribed();
                if read_first {
                    self.answered_at(started.instance);
                }
                return;
            }
            Outcome::Asked(Err(error)) if full => Some(Why::Full(error.to_string())),
            Outcome::Asked(Err(error)) if unanswered => Some(Why::NoAnswer(error.to_string())),
            // `Refused` only for the device's own no.
            Outcome::Asked(Err(error)) => Some(refused(error.to_string())),
            Outcome::Refused => Some(refused(REFUSED_BEFORE.to_string())),
            Outcome::PollOnly => Some(Why::PollOnly),
            Outcome::Capped => Some(Why::Capped),
            Outcome::NotAsked => None,
        };
        row.capped = capped;
        lost |= unanswered;
        if leaving {
            let row = self.rows.remove(&process).expect("looked up above");
            self.cancel(row, None);
            return;
        }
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

    /// Every tick: count renewals, notice ended ones, and queue the starts
    /// due again.
    fn tick(&mut self) {
        let now = Instant::now();
        self.identity_due(now);
        self.moves_due(now);
        let retry_cov = self.inner.options.retry_cov;
        let seq = &self.inner.registry.seq;
        for (process, row) in &mut self.rows {
            if matches!(row.mode, Mode::Polled | Mode::Waiting)
                && !row.shared.is_stopped()
                && row.resubscribe.is_some_and(|(at, _)| at <= now)
            {
                row.mode = Mode::Queued;
                self.ops.push_back(Op::Start(*process));
                continue;
            }
            let Mode::Cov(managed, events) = &mut row.mode else {
                continue;
            };
            loop {
                match events.try_recv() {
                    Ok(ManagedCovSubscriptionEvent::Renewed { .. }) => {
                        row.shared.lock().snapshot.renewals += 1;
                    }
                    Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                    Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                }
            }
            if !managed.is_finished() {
                continue;
            }
            let failed = match managed.last_event() {
                Some(ManagedCovSubscriptionEvent::RenewalFailed { error }) => Some(error),
                _ => None,
            };
            // Refused by the device, which is an answer, or failed by the
            // client, it says nothing of whether the device is there.
            let unanswered = renewal_error(managed).is_some_and(unreachable);
            let stays = failed.is_some() && !unanswered;
            if unanswered {
                // The device was silent, or its object: the point is asked
                // alone first ([`alone`]).
                row.alone.unproven();
                self.line.doubt();
                self.slot.contact.doubt();
            }
            let why = Why::Lapsed(failed);
            let note = why.note(&self.address);
            let wait = retry_cov.first;
            tracing::info!(
                "watch of {}: {}; polling, and subscribing again in {} s",
                row.shared.point,
                note.as_deref().unwrap_or_default(),
                wait.as_secs()
            );
            row.mode = Mode::Polled;
            // The failed renewal may have reached the device.
            self.lingering.lapses(*process);
            row.resubscribe = Some((now + wait, wait));
            let state = {
                let mut entry = row.shared.lock();
                entry.snapshot.why = Some(why);
                match stays {
                    true => entry.snapshot.state,
                    false => Phase::Unreachable,
                }
            };
            row.shared.set_state(seq, Some(Source::Poll), state, note);
        }
    }
}

/// Whether the device may hold a subscription `outcome` asked for: it took
/// it, or the request ended with no word of the device's.
fn may_hold(outcome: &Outcome) -> bool {
    match outcome {
        Outcome::Asked(Ok(_)) => true,
        Outcome::Asked(Err(e)) => unreachable(e) || failed_locally(e),
        _ => false,
    }
}
