//! Requests to one device kept together (#3231): what a
//! [`RequestLimits::together`] call holds, and how its requests go.
//!
//! The unit rides in a task-local, as an account does, so every request the
//! call's future makes takes part, and none of a task it spawns. It takes
//! the device's gate at its first request and keeps it between them. The
//! turn on the path to a device behind a router ([`path`](super::path)) is
//! no unit's to keep: each of its requests waits for its own, ahead of the
//! others'.
//!
//! **Its first request waits in line without the gate** ([`queue`]), so the
//! device's other requests go meanwhile as if it weren't there. As its place
//! comes it takes the gate, and claims it if that was busy for a second then.
//!
//! Its longest time begins once its first request could go: with the gate,
//! with a place at the rates there, and behind a router with the path free.
//! It holds whether or not the unit's future is polled: a task of its own,
//! which ends with it, watches for that and takes no place, and another waits
//! for the deadline. So a unit left in a `select!` or a stream neither keeps
//! the gate as it gets it nor between two of its requests. Two of its
//! requests can hold a device's gate, or a path's turn, for longer in a
//! future nobody polls, as any request can, until that future is polled on or
//! dropped: one that is out ([`UnitTurn`], or a plain turn at another
//! device), as whether its answer has come isn't known; and a plain one to
//! another device that waits there ([`Unit::elsewhere`]), which the gate is
//! handed to. No task of the unit watches that gate: its timer frees its own
//! alone.
//!
//! [`queue`]: super::queue

use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex, Weak};
use std::task::Poll;
use std::time::Duration;

use bacnet_types::sync::MutexExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use super::gate::{DeviceGate, Family, Holds, Member};
use super::path::Rank;
use super::queue::{Ask, Came, Goes, PathTurn, Queue, Waiting};
use super::{Gates, RequestLimits, TogetherError, Turn};
use crate::device::DeviceAddress;

tokio::task_local! {
    static UNIT: Arc<Unit>;
}

/// The innermost unit the running code is in, if any.
pub(super) fn current() -> Option<Arc<Unit>> {
    UNIT.try_with(Arc::clone).ok()
}

/// Whether the running code is in a [`RequestLimits::together`] call.
pub(crate) fn kept_together() -> bool {
    UNIT.try_with(|_| ()).is_ok()
}

/// Where a unit's device answers now: a following handle's may move.
type Place = Box<dyn Fn() -> DeviceAddress + Send + Sync>;

/// One `together` call.
pub(super) struct Unit {
    place: Place,
    /// The limits it belongs to, by their gates.
    gates: Arc<Gates>,
    longest: Duration,
    /// The unit this one is inside of.
    around: Option<Arc<Unit>>,
    /// What it shares with those inside and around it.
    family: Arc<Family>,
    /// One permit: its requests go one at a time, joined ones too.
    one: Arc<Semaphore>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The device's gate, from the first request to the end.
    kept: Option<Kept>,
    /// The request of the unit's own that waits for its place, by what the
    /// queue knows it by.
    waits: Option<(Arc<Queue>, u64)>,
    /// Its longest time has begun.
    counting: bool,
    /// When that is over, or a unit around it is.
    deadline: Option<Instant>,
    /// Ends it at the deadline.
    timer: Option<Task>,
    /// A request of it has gone.
    begun: bool,
    /// A request of it is out.
    out: bool,
    /// Its longest time has ended.
    over: bool,
}

/// A unit's device's gate, held or in line for.
struct Kept {
    gate: Arc<DeviceGate>,
    /// `None` until its first request there goes: the queue has it, or is to
    /// take it.
    holds: Option<Holds>,
    _member: Member,
    /// Watches over that first request ([`Unit::watch`]).
    watcher: Option<Task>,
}

/// A task that ends with this.
struct Task(AbortHandle);

impl Task {
    fn spawn(future: impl Future<Output = ()> + Send + 'static) -> Self {
        Self(tokio::spawn(future).abort_handle())
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl RequestLimits {
    /// [`together`](Self::together), for a device that `place` says the
    /// address of, asked anew at each request.
    pub(crate) async fn together_at<F: Future>(
        &self,
        place: impl Fn() -> DeviceAddress + Send + Sync + 'static,
        longest: Duration,
        future: F,
    ) -> F::Output {
        let around = current();
        if let Some(around) = &around {
            let device = place();
            if around
                .of(&self.gates, &device, &self.device_gate(&device))
                .is_some()
            {
                // Its requests are the outer unit's already.
                return future.await;
            }
        }
        let family = around.as_ref().map(|unit| Arc::clone(&unit.family));
        let unit = Arc::new(Unit {
            place: Box::new(place),
            gates: Arc::clone(&self.gates),
            longest,
            around,
            family: family.unwrap_or_default(),
            one: Arc::new(Semaphore::new(1)),
            state: Mutex::new(State::default()),
        });
        // The unit goes with its future, done or dropped, and with it the
        // gate; a turn that outlives the future keeps both until it ends.
        UNIT.scope(unit, future).await
    }
}

impl Unit {
    /// This unit and those around it, from the inside out.
    fn outward(self: &Arc<Self>) -> impl Iterator<Item = &Arc<Self>> {
        std::iter::successors(Some(self), |unit| unit.around.as_ref())
    }

    /// Of this unit and those around it, the one of `device`, whose `gate`
    /// it is among `gates`.
    pub(super) fn of(
        self: &Arc<Self>,
        gates: &Arc<Gates>,
        device: &DeviceAddress,
        gate: &Arc<DeviceGate>,
    ) -> Option<&Arc<Self>> {
        self.outward().find(|unit| {
            Arc::ptr_eq(&unit.gates, gates)
                && (unit.kept(|kept| Arc::ptr_eq(&kept.gate, gate)) || (unit.place)() == *device)
        })
    }

    /// Whether it has a gate, held or in line for, that is as `which` says.
    fn kept(&self, which: impl FnOnce(&Kept) -> bool) -> bool {
        self.state.locked().kept.as_ref().is_some_and(which)
    }

    /// What its next request to its device asks for its place as.
    fn asks(&self, limits: &RequestLimits, network: u16, agent: bool) -> Ask {
        let rank = match self.state.locked().begun {
            true => Rank::Later,
            false => Rank::First,
        };
        limits.asks(Some(network), rank, agent)
    }

    /// The first instant at which no request of this unit may begin any
    /// more, a unit around it over by then included.
    fn deadline(self: &Arc<Self>) -> Option<Instant> {
        self.outward()
            .filter_map(|unit| unit.state.locked().deadline)
            .min()
    }

    /// Whether a request may still begin in this unit.
    fn check(self: &Arc<Self>) -> Result<(), TogetherError> {
        let now = Instant::now();
        match self.outward().any(|unit| unit.state.locked().ended(now)) {
            true => Err(TogetherError::TimeOver),
            false => Ok(()),
        }
    }

    /// `wait`'s output, unless the unit's time is over before; that time may
    /// begin while this waits, with the gate of a request nobody polls.
    pub(super) async fn within<F: Future>(
        self: &Arc<Self>,
        wait: F,
    ) -> Result<F::Output, TogetherError> {
        let mut wait = pin!(wait);
        loop {
            // Made before the check, it misses no end after it.
            let changed = pin!(self.family.changed.notified());
            self.check()?;
            if let Some(waited) = unless(wait.as_mut(), changed).await {
                self.check()?;
                return Ok(waited);
            }
        }
    }

    /// The place of a request that waits for nothing else: to no device, or
    /// in a turn it has, whose `gate` that is. On the heap as
    /// [`turn`](Self::turn) is.
    #[inline(never)]
    pub(super) fn placed<'a>(
        self: &'a Arc<Self>,
        limits: &'a RequestLimits,
        asks: impl FnOnce() -> Ask + 'a,
        gate: Option<&'a Arc<DeviceGate>>,
    ) -> Pin<Box<impl Future<Output = Result<Option<Box<PathTurn>>, TogetherError>> + 'a>> {
        Box::pin(async move {
            let placed = limits.placed(asks(), gate, || self.deadline());
            self.within(placed).await?
        })
    }

    /// The turn of a request to another device than the unit's, on the heap
    /// as [`turn`](Self::turn) is.
    #[inline(never)]
    pub(super) fn elsewhere<'a>(
        self: &'a Arc<Self>,
        limits: &'a RequestLimits,
        asks: impl FnOnce() -> Ask + 'a,
        gate: &'a Arc<DeviceGate>,
    ) -> Pin<Box<impl Future<Output = Result<Turn, TogetherError>> + 'a>> {
        Box::pin(async move {
            let single = limits.single(asks(), gate, true, || self.deadline());
            self.within(single).await?
        })
    }

    /// [`next`](Self::next) on the heap, created in a frame of its own: a
    /// request outside any unit doesn't pay for its size (#2656).
    #[inline(never)]
    pub(super) fn turn<'a>(
        self: &'a Arc<Self>,
        limits: &'a RequestLimits,
        at: (u16, &'a Arc<DeviceGate>),
        agent: bool,
    ) -> Pin<Box<impl Future<Output = Result<Turn, TogetherError>> + 'a>> {
        Box::pin(self.next(limits, at, agent))
    }

    /// The turn of one request to the unit's device, at `gate` on
    /// `network`: after the unit's request before it, and then for its place,
    /// with the gate for the first.
    async fn next(
        self: &Arc<Self>,
        limits: &RequestLimits,
        (network, gate): (u16, &Arc<DeviceGate>),
        agent: bool,
    ) -> Result<Turn, TogetherError> {
        let one = self.within(Arc::clone(&self.one).acquire_owned()).await?;
        let asks = self.asks(limits, network, agent);
        let path = match self.kept(|kept| Arc::ptr_eq(&kept.gate, gate)) {
            true => self.goes(limits, asks, gate).await?,
            false => self.begins_at(limits, asks, gate).await?,
        };
        Ok(Turn {
            _holds: None,
            path,
            unit: Some(UnitTurn {
                unit: Arc::clone(self),
                _one: one.ok(),
            }),
            gate: Arc::clone(gate),
        })
    }

    /// The place of the unit's next request to its device, whose `gate` it
    /// holds: it is out from here on.
    async fn goes(
        self: &Arc<Self>,
        limits: &RequestLimits,
        asks: Ask,
        gate: &Arc<DeviceGate>,
    ) -> Result<Option<Box<PathTurn>>, TogetherError> {
        let waiting = limits.queue.enters_as(asks, Some(gate));
        let _waits = self.waits(limits, &waiting)?;
        let goes = self.comes(waiting).await?;
        self.is_out(None, Instant::now())?;
        Ok(goes.path)
    }

    /// The place of the unit's first request, or of its next one after its
    /// device has moved, the gate it held given up first; and `gate`, which
    /// it has from there on. Behind a router a first one begins the unit's
    /// longest time as it could go.
    async fn begins_at(
        self: &Arc<Self>,
        limits: &RequestLimits,
        asks: Ask,
        gate: &Arc<DeviceGate>,
    ) -> Result<Option<Box<PathTurn>>, TogetherError> {
        let left = self.state.locked().kept.take();
        drop(left);
        let member = Member::one_more(&self.family);
        let queue = &limits.queue;
        let waiting = queue.enters_unit(asks, gate, member.holds_more)?;
        let _waits = self.waits(limits, &waiting)?;
        self.state.locked().kept = Some(Kept {
            gate: Arc::clone(gate),
            holds: None,
            _member: member,
            watcher: None,
        });
        // Dropped, or refused below: a gate not yet its own is left.
        let _leaves = Leaves(self);
        let id = waiting.id();
        let mut comes = pin!(self.comes(waiting));
        let mut watched = false;
        let goes = poll_fn(|cx| {
            let polled = comes.as_mut().poll(cx);
            if polled.is_pending() && !std::mem::replace(&mut watched, true) {
                self.watch(queue, id);
            }
            polled
        });
        let goes = goes.await?;
        self.is_out(goes.holds, goes.begun.unwrap_or_else(Instant::now))?;
        Ok(goes.path)
    }

    /// One of the unit's own requests is `waiting`, until what this gives is
    /// dropped: it leaves the queue as the unit's time is over.
    fn waits<'a>(
        &'a self,
        limits: &RequestLimits,
        waiting: &Waiting,
    ) -> Result<Waits<'a>, TogetherError> {
        let mut state = self.state.locked();
        if state.over {
            return Err(TogetherError::TimeOver);
        }
        state.waits = Some((Arc::clone(&limits.queue), waiting.id()));
        Ok(Waits(self))
    }

    /// The place of the unit's own request that is `waiting`.
    async fn comes(self: &Arc<Self>, waiting: Waiting) -> Result<Goes, TogetherError> {
        match self.within(waiting.comes(|| self.deadline())).await?? {
            Came::Goes(goes) => Ok(goes),
            // Only a request with a gate of its own leaves for that.
            Came::Back(_) | Came::Aside(_) => Err(TogetherError::GateHeld),
        }
    }

    /// One of the unit's own requests goes, and the first has the gate that
    /// it `holds` from here on. The unit's longest time began then at the
    /// latest.
    fn is_out(self: &Arc<Self>, holds: Option<Holds>, began: Instant) -> Result<(), TogetherError> {
        let around = self.around_until();
        let mut state = self.state.locked();
        // The timer may have ended the unit since, and given the gate up.
        let kept = state.kept.is_some() && !state.over;
        if !kept {
            drop(state);
            drop(holds);
            return Err(TogetherError::TimeOver);
        }
        self.count(&mut state, began, around);
        state.begun = true;
        state.out = true;
        let mut watcher = None;
        if let (Some(kept), Some(holds)) = (state.kept.as_mut(), holds) {
            kept.holds = Some(holds);
            watcher = kept.watcher.take();
        }
        drop(state);
        drop(watcher);
        Ok(())
    }

    /// A task of the unit's watches over its request with `id` from here on,
    /// as its future may be polled no more: the longest time begins once that
    /// could go.
    fn watch(self: &Arc<Self>, queue: &Arc<Queue>, id: u64) {
        let (unit, queue) = (Arc::downgrade(self), Arc::clone(queue));
        let watcher = Task::spawn(Self::watches(unit, queue, id));
        let mut state = self.state.locked();
        let before = match state.kept.as_mut() {
            Some(kept) => kept.watcher.replace(watcher),
            // Over since.
            None => Some(watcher),
        };
        drop(state);
        drop(before);
    }

    async fn watches(unit: Weak<Self>, queue: Arc<Queue>, id: u64) {
        let began = queue.watched(id).await;
        if let (Some(began), Some(unit)) = (began, unit.upgrade()) {
            let around = unit.around_until();
            unit.count(&mut unit.state.locked(), began, around);
        }
    }

    /// The [`deadline`](Self::deadline) of the units around this one.
    fn around_until(&self) -> Option<Instant> {
        self.around.as_ref().and_then(Unit::deadline)
    }

    /// The unit's longest time runs since it `began`, unless it does already;
    /// and it ends with the units `around` it.
    fn count(self: &Arc<Self>, state: &mut State, began: Instant, around: Option<Instant>) {
        self.ends_by(state, around);
        if !std::mem::replace(&mut state.counting, true) {
            // A time past what the clock counts to is none.
            self.ends_by(state, began.checked_add(self.longest));
        }
    }

    /// The unit ends at `until` at the latest, if that is any. A task ends
    /// it then, so one whose future nobody polls, left waiting in a
    /// `select!` say, holds no device longer.
    fn ends_by(self: &Arc<Self>, state: &mut State, until: Option<Instant>) {
        let earlier = |until: &Instant| state.deadline.is_none_or(|deadline| *until < deadline);
        let Some(until) = until.filter(earlier) else {
            return;
        };
        let unit = Arc::downgrade(self);
        state.deadline = Some(until);
        state.timer = Some(Task::spawn(async move {
            tokio::time::sleep_until(until).await;
            if let Some(unit) = unit.upgrade() {
                unit.end();
            }
        }));
    }

    /// The longest time is over: no request of the unit begins from now on,
    /// the ones that wait fail, polled or not, and the gate is free, at once
    /// or when the request that is out ends.
    fn end(&self) {
        let mut state = self.state.locked();
        state.over = true;
        let waits = state.waits.take();
        let kept = state.free();
        drop(state);
        if let Some((queue, id)) = waits {
            queue.leaves(id);
        }
        drop(kept);
        self.family.changed.notify_waiters();
    }
}

/// While a request waits for its unit's gate: dropped before the gate is
/// the unit's, the unit is in line for it no more.
struct Leaves<'a>(&'a Unit);

impl Drop for Leaves<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.locked();
        let left = state.kept.take_if(|kept| kept.holds.is_none());
        drop(state);
        drop(left);
    }
}

/// While one of the unit's own requests waits in the queue.
struct Waits<'a>(&'a Unit);

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        let left = self.0.state.locked().waits.take();
        drop(left);
    }
}

impl State {
    /// Whether no request may begin any more at `now`.
    fn ended(&self, now: Instant) -> bool {
        self.over || self.deadline.is_some_and(|deadline| deadline <= now)
    }

    /// The gate, once the unit is over and none of its requests is out:
    /// dropped by the caller, outside the lock.
    fn free(&mut self) -> Option<Kept> {
        match self.over && !self.out {
            true => self.kept.take(),
            false => None,
        }
    }
}

/// `future`'s output, unless `stop` comes first; `future` wins a tie.
async fn unless<F: Future>(
    mut future: Pin<&mut F>,
    mut stop: Pin<&mut impl Future<Output = ()>>,
) -> Option<F::Output> {
    poll_fn(|cx| {
        if let Poll::Ready(output) = future.as_mut().poll(cx) {
            return Poll::Ready(Some(output));
        }
        stop.as_mut().poll(cx).map(|()| None)
    })
    .await
}

/// The turn of one of a unit's requests: dropped, the next one goes.
pub(super) struct UnitTurn {
    unit: Arc<Unit>,
    _one: Option<OwnedSemaphorePermit>,
}

impl UnitTurn {
    /// The unit whose it is.
    pub(super) fn unit(&self) -> &Arc<Unit> {
        &self.unit
    }

    /// The place of one more request in this turn, whose `gate` that is, the
    /// one before it having ended: a later one of the unit's, on the heap as
    /// [`Unit::turn`] is.
    #[inline(never)]
    pub(super) fn again<'a>(
        &'a self,
        limits: &'a RequestLimits,
        (network, gate): (u16, &'a Arc<DeviceGate>),
        agent: bool,
    ) -> Pin<Box<impl Future<Output = Result<Option<Box<PathTurn>>, TogetherError>> + 'a>> {
        self.ended();
        Box::pin(async move {
            let asks = self.unit.asks(limits, network, agent);
            self.unit.goes(limits, asks, gate).await
        })
    }

    /// None of the unit's requests is out any more.
    fn ended(&self) {
        let mut state = self.unit.state.locked();
        state.out = false;
        let kept = state.free();
        drop(state);
        drop(kept);
    }
}

impl Drop for UnitTurn {
    fn drop(&mut self) {
        self.ended();
    }
}
