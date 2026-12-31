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
//! it is, [`naming`] says. Points that name the instance with the address have
//! a scheduler of their own, which takes nothing without the device's proof
//! ([`exact`]).
//!
//! A call may ask for a read of points at once ([`again`]).

mod again;
mod alone;
#[cfg(test)]
mod bare;
mod exact;
mod follow;
mod groups;
mod identity;
mod job;
mod missing;
mod moves;
mod naming;
mod pace;
mod polls;
mod presence;
mod restarts;
mod schedule;
mod service;
mod slots;
mod splits;
mod starts;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_client::client::{ManagedCovSubscription, ManagedCovSubscriptionEvent};
use bacnet_client::host::renewal_error;
use bacnet_transport::port::TransportPort;
use bacnet_types::error::Error;
use tokio::sync::broadcast;
use tokio::time::Instant;

use super::Why;
use super::asks;
use super::hub::{Inner, Phase, Source};
use super::jobs::group::Grouped;
use super::jobs::{self, Answer, CancelEnd, Polled, Started};
use super::shared::{Arrival, DeviceSlot, Running, Shared};
use super::support::NameAnswer;
use crate::client::batch::isolate::Probed;
use crate::client::batch::proof::Proved;
use crate::client::unreachable;
use crate::device::DeviceAddress;
use job::Job;
pub(super) use restarts::Known;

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
    /// The reads that calls asked for ([`again`]).
    again: again::Again,
}

enum Op {
    Start(u32),
    /// Ask for one property of a point by ReadPropertyMultiple, to tell
    /// whether the device answers that at all ([`service`]).
    Service(u32),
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
    /// Ask the device that answers in place of the points' which it is
    /// ([`exact`]).
    Other,
    Cancel {
        shared: Arc<Shared>,
        /// What the cancel keeps counted until it ends.
        holder: Holder,
        managed: Option<jobs::Renewing>,
    },
}

impl Op {
    /// Whether it goes only while the device answers: a start, an ask of a
    /// search or a cancel.
    fn waits(&self) -> bool {
        matches!(
            self,
            Self::Start(_) | Self::Service(_) | Self::Cancel { .. }
        )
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
    /// The start of several points in one request ([`groups`]).
    Grouped(Box<Grouped>),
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
    /// What the device in place of the points' named itself.
    Other(NameAnswer),
    /// What the probes found ([`presence`]).
    Probes(Probed<u32>),
    /// What came of points asked alone, and why they were.
    Alone(alone::Purpose, asks::Alone),
    /// Whether the device answers ReadPropertyMultiple ([`service`]).
    Served(asks::Served),
    /// What came of a request sent to test what the device's silence taught.
    Tested(alone::Tested, Result<Proved, Error>),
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
    /// Which device answers at the address.
    ids: identity::Ids,
    /// When it restarted, and what that leaves to do.
    restarts: restarts::Restarts,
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
    /// The first reads of several points it left unanswered ([`groups`]).
    search: groups::Search,
    /// Whether it takes ReadPropertyMultiple ([`service`]).
    service: service::Service,
    /// The instance its points name with the address, if they do.
    exact: Option<exact::Exact>,
    /// The reads that calls asked for ([`again`]).
    calls: again::Calls,
}

/// Run `device`'s points until it has none left.
pub(super) async fn run<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    slot: Arc<DeviceSlot>,
) {
    let key = (address.clone(), slot.exact);
    let left = inner.registry.table().lapsing.remove(&key);
    // The hub made no point of one that proves nothing.
    let exact = slot.exact.map(|instance| {
        exact::Exact::of(instance).expect("a point names an instance that has a proof")
    });
    let lifetime = inner.options.lifetime.duration();
    let mut device = Device {
        inner,
        address,
        slot: Arc::clone(&slot),
        locating: BTreeSet::new(),
        ids: identity::Ids::default(),
        restarts: restarts::Restarts::default(),
        moves: moves::Moves::default(),
        rows: BTreeMap::new(),
        ops: VecDeque::new(),
        line: presence::Line::new(slot.contact.tries()),
        schedule: schedule::Schedule::default(),
        checking: None,
        lingering: slots::Lingering::new(lifetime, left.unwrap_or_default()),
        splits: splits::Splits::default(),
        search: groups::Search::default(),
        service: service::Service::default(),
        exact,
        calls: again::Calls::default(),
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
            if let (Some(_), Some(exact)) = (&job, &mut device.exact) {
                exact.job_goes();
            }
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
                table.ends(&device.address, &slot);
                if slot.exact.is_none() {
                    table.replaced.retain(|_, addresses| {
                        addresses.remove(&device.address);
                        !addresses.is_empty()
                    });
                }
                // What may linger on the device still counts for the next
                // scheduler there.
                let now = Instant::now();
                table.lapsing.retain(|_, left| {
                    left.retain(|_, until| *until > now);
                    !left.is_empty()
                });
                let left = device.lingering.left();
                if !left.is_empty() {
                    table.lapsing.insert(key, left);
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
            false => device.poll_next(now),
        };
        let next = next.filter(|_| job.as_ref().is_none_or(|job| device.may_put_off(job)));
        let room = job.as_ref().and_then(|job| device.waits_until(job));
        let next = room.or(next);
        // Only what is told while it is silent matters.
        let silent = silent && !device.is_replaced();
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
        for arrival in arrivals {
            let Arrival {
                shared,
                running,
                restarted,
            } = arrival;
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
                again: again::Again::default(),
            };
            if let Some(restarted) = restarted {
                self.came_with(&row.shared, restarted);
            }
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
            Mode::Cov(managed, events) => Some((managed, events)),
            _ => None,
        };
        self.cancel(row, managed);
    }

    /// Queue `row`'s cancel if it holds or may hold a subscription;
    /// otherwise it is done.
    fn cancel(&mut self, row: Row, managed: Option<jobs::Renewing>) {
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
        managed: Option<jobs::Renewing>,
    ) {
        // A renewal that waits gives its place back, and one that is out has
        // its answer before the cancel goes. That goes the way of the device's
        // last answer to anything: a wrong one only if its router changed and
        // it has answered nothing since. Then the subscription runs out.
        if let Some((managed, _)) = &managed {
            managed.stop_renewing();
        }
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
    /// reads due, and last a point asked alone ([`alone`]), which goes before a
    /// poll that is early for a call ([`again`]); once a start or a cancel went
    /// unanswered, the others may have to wait for the next
    /// poll ([`Device::starts_wait`]), and so they do while a group is
    /// searched ([`Device::search_waits`]). On a silent device the ops go but
    /// starts and cancels, then its probe once the wait is over, or, the one
    /// before that unanswered, a cancel; with no points left the cancels end
    /// without a request ([`slots`]).
    fn launch(&mut self) -> Option<Job> {
        self.cancels_first();
        self.search_left();
        self.probe_for_calls();
        // With none waiting, a later start holds up no other.
        let starts = |op: &Op| matches!(op, Op::Start(_) | Op::Service(_));
        if !self.ops.iter().any(starts) {
            self.line.starts_whole();
        }
        if self.line.is_silent() && self.rows.is_empty() {
            self.drop_cancels();
        }
        let now = Instant::now();
        if self.line.is_silent() {
            if let Some(op) = self.take_op(|_, op| !op.waits()) {
                return self.run(op);
            }
            if self.cancel_goes(now)
                && let Some(op) = self.take_op(|_, op| matches!(op, Op::Cancel { .. }))
            {
                return self.run(op);
            }
            return self.probe_job(now);
        }
        if let Some(job) = self.probe_job(now) {
            return Some(job);
        }
        let mut polled = false;
        loop {
            let held = self.starts_wait() || (!polled && self.search_waits());
            if let Some(op) =
                self.take_op(|device, op| (!held || !op.waits()) && device.has_turn(op))
            {
                return self.run(op);
            }
            // Calls may never leave a pause between two polls: one that goes for
            // them leaves the last its gap.
            if !held
                && !self.schedule.is_due(Instant::now())
                && let Some(job) = self.gap_job()
            {
                return Some(job);
            }
            if let Some(job) = self.poll_job() {
                return Some(job);
            }
            polled = true;
            // Nothing to poll at this instant: what waited for it goes.
            if !held || self.starts_wait() {
                return self.gap_job().or_else(|| self.early_job());
            }
        }
    }

    /// Take the first op queued that `goes`.
    fn take_op(&mut self, goes: impl Fn(&Self, &Op) -> bool) -> Option<Op> {
        let at = self.ops.iter().position(|op| goes(self, op))?;
        self.ops.remove(at)
    }

    /// The job for `op`; the next one when there is nothing left to do for
    /// it.
    fn run(&mut self, op: Op) -> Option<Job> {
        let inner = Arc::clone(&self.inner);
        match op {
            Op::Start(process) => self.group_job(process).or_else(|| self.start_job(process)),
            Op::Locate(instance) => {
                let address = self.address.clone();
                Some(self.job(async move {
                    Done::Located(instance, jobs::locate(inner, address, instance).await)
                }))
            }
            Op::Service(process) => self.service_job(process).or_else(|| self.launch()),
            Op::Check(check) => Some(self.check_job(check)),
            Op::Other => {
                let address = self.address.clone();
                Some(self.job(async move { Done::Other(jobs::exact::other(inner, address).await) }))
            }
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
        self.serve(&done, went);
        self.heard_from(&done);
        let went = went.unwrap_or_else(Instant::now);
        match done {
            Done::Started(process, started) => self.started(process, *started, went.elapsed()),
            Done::Grouped(grouped) => self.grouped(*grouped),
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
            Done::Other(asked) => self.other_named(asked),
            Done::Probes(probed) => self.probes_done(probed, went),
            Done::Alone(purpose, asked) => self.asked_alone(purpose, went, asked),
            Done::Served(served) => self.served(served),
            Done::Tested(tested, came) => self.tested(tested, came),
        }
        self.tell_restarts();
    }

    /// Ask where the device of `instance` went, unless that is under way, or
    /// the points name its address with it.
    fn locate(&mut self, instance: u32) {
        if self.exact.is_none() && self.locating.insert(instance) {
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

    /// Every tick: count renewals, notice ended ones, and queue the starts
    /// due again.
    fn tick(&mut self) {
        let now = Instant::now();
        self.identity_due(now);
        self.restarts_due(now);
        self.moves_due(now);
        let retry_cov = self.inner.options.retry_cov;
        let seq = &self.inner.registry.seq;
        let mut accepted = false;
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
            let renewals = jobs::renewals(events);
            if renewals > 0 {
                row.shared.lock().snapshot.renewals += renewals;
                self.slot.contact.renewed(&managed.station());
                accepted = true;
            }
            if !managed.is_finished() {
                continue;
            }
            // The word of whoever answers there, until the device proves to.
            // None does while it is silent, and the subscription is over all
            // the same.
            let refused = renewal_error(managed).is_some_and(exact::refuses);
            let exact = self.exact.as_mut().filter(|_| refused);
            let unproven = exact.is_some_and(|exact| !exact.refusal_counts(*process));
            if unproven && !self.line.is_silent() {
                continue;
            }
            let failed = renewal_failure(managed);
            // Refused by the device, which is an answer, or failed by the
            // client, it says nothing of whether the device is there.
            let unanswered = unproven || renewal_error(managed).is_some_and(unreachable);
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
        self.exact_due(now, accepted);
    }
}

/// Why the renewal of `managed` failed, if it did.
fn renewal_failure(managed: &ManagedCovSubscription) -> Option<String> {
    match managed.last_event() {
        Some(ManagedCovSubscriptionEvent::RenewalFailed { error }) => Some(error),
        _ => None,
    }
}
