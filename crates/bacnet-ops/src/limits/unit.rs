//! Requests to one device kept together (#3231): what a
//! [`RequestLimits::together`] call holds, and how its requests go.
//!
//! The unit rides in a task-local, as an account does, so every request the
//! call's future makes takes part, and none of a task it spawns. It takes
//! the device's gate at its first request and keeps it between them.
//!
//! Its longest time holds whether or not its future is polled: tasks of its
//! own, which end with it, wait for the gate and then for the deadline. So
//! a unit left in a `select!` or a stream neither keeps the gate when it is
//! handed over nor between two of its requests. Two of its requests can
//! hold a device's gate for longer in a future nobody polls, as any request
//! can, until that future is polled on or dropped: one that is out
//! ([`UnitTurn`], or a plain turn at another device), as whether its answer
//! has come isn't known; and a plain one to another device that waits
//! there ([`Unit::elsewhere`]), which the gate is handed to or stays with.
//! No task of the unit watches that gate: its timer frees its own alone.

use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use bacnet_types::sync::MutexExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use super::gate::{Claim, DeviceGate, Family, Member};
use super::pace::{Tickets, unless};
use super::schedule::Class;
use super::{Gates, RequestLimits, TogetherError};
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
    /// The number of its last claim on a gate.
    claims: u64,
    /// When its longest time is over; set as it first gets the gate.
    deadline: Option<Instant>,
    /// Ends it at the deadline.
    timer: Option<Task>,
    /// A request of it has gone.
    begun: bool,
    /// A request of it is out: its [`UnitTurn`] lives.
    out: bool,
    /// Its longest time has ended.
    over: bool,
}

/// A unit's claim on its device's gate, held or waited for.
struct Kept {
    claim: Claim,
    /// The device's network.
    network: u16,
    /// What [`waiter`](Self::waiter) knows this claim by.
    number: u64,
    /// Polls a claim that has to wait.
    waiter: Option<Task>,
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
                && (unit.kept(|kept| kept.claim.is_of(gate)) || (unit.place)() == *device)
        })
    }

    /// Whether it has a claim, held or waited for, that is as `which` says.
    fn kept(&self, which: impl FnOnce(&Kept) -> bool) -> bool {
        self.state.locked().kept.as_ref().is_some_and(which)
    }

    /// Of this unit and those around it, the one that has the turn of its
    /// device, on `network`, out: a further request under that turn goes as
    /// that unit's own.
    fn out_on(self: &Arc<Self>, network: u16) -> Option<&Arc<Self>> {
        self.outward().find(|unit| {
            let state = unit.state.locked();
            state.out && state.kept.as_ref().is_some_and(|k| k.network == network)
        })
    }

    /// The unit that a further request on `network`, made in this one
    /// without a turn of its own, belongs to, and what it takes its places
    /// as.
    pub(super) fn further(self: &Arc<Self>, network: Option<u16>) -> (&Arc<Self>, Class) {
        match network.and_then(|network| self.out_on(network)) {
            Some(unit) => (unit, Class::Later),
            None => (self, Class::Other),
        }
    }

    /// What its next request takes its place as.
    fn class(&self) -> Class {
        match self.state.locked().begun {
            true => Class::Later,
            false => Class::First,
        }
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

    /// The places of a further request, one this unit or one around it
    /// makes as [`further`](Self::further) says, on the heap as
    /// [`turn`](Self::turn) is.
    #[inline(never)]
    pub(super) fn slot<'a>(
        self: &'a Arc<Self>,
        limits: &'a RequestLimits,
        network: Option<u16>,
        class: Class,
        agent: bool,
    ) -> Pin<Box<impl Future<Output = Result<(), TogetherError>> + 'a>> {
        Box::pin(async move {
            let mut tickets = Tickets::new(class);
            let paced = limits.pace(network, &mut tickets, agent, self.deadline());
            self.within(paced).await?
        })
    }

    /// The gate and the places of a request to another device than the
    /// unit's, on the heap as [`turn`](Self::turn) is.
    #[inline(never)]
    pub(super) fn elsewhere<'a>(
        self: &'a Arc<Self>,
        limits: &'a RequestLimits,
        at: (u16, &'a DeviceGate),
        agent: bool,
    ) -> Pin<Box<impl Future<Output = Result<Option<OwnedSemaphorePermit>, TogetherError>> + 'a>>
    {
        Box::pin(async move {
            let single = limits.single(at, agent, true, self.deadline());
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
    ) -> Pin<Box<impl Future<Output = Result<UnitTurn, TogetherError>> + 'a>> {
        Box::pin(self.next(limits, at, agent))
    }

    /// The turn of one request to the unit's device, at `gate` on
    /// `network`: after the unit's request before it, then, for the first,
    /// the gate, then its place.
    async fn next(
        self: &Arc<Self>,
        limits: &RequestLimits,
        (network, gate): (u16, &Arc<DeviceGate>),
        agent: bool,
    ) -> Result<UnitTurn, TogetherError> {
        let one = self.within(Arc::clone(&self.one).acquire_owned()).await?;
        self.hold(network, gate).await?;
        let mut tickets = Tickets::new(self.class());
        let paced = limits.pace(Some(network), &mut tickets, agent, self.deadline());
        self.within(paced).await??;
        let mut state = self.state.locked();
        // The timer may have ended the unit since, and given the gate up.
        if state.over {
            return Err(TogetherError::TimeOver);
        }
        state.begun = true;
        state.out = true;
        drop(state);
        Ok(UnitTurn {
            unit: Arc::clone(self),
            _one: one.ok(),
        })
    }

    /// Take `gate`, unless the unit holds it: at its first request, or
    /// once its device answers elsewhere, the gate it held given up first.
    async fn hold(
        self: &Arc<Self>,
        network: u16,
        gate: &Arc<DeviceGate>,
    ) -> Result<(), TogetherError> {
        if self.kept(|kept| kept.claim.is_of(gate)) {
            return Ok(());
        }
        let left = self.state.locked().kept.take();
        drop(left);
        let claim = gate.claim(Member::one_more(&self.family))?;
        let held = claim.is_held();
        self.keep(network, claim)?;
        if held {
            return Ok(());
        }
        // Dropped, or refused below: a gate not yet its own is left.
        let _leaves = Leaves(self);
        loop {
            // Made before the look at it, it misses no change after it.
            let changed = self.family.changed.notified();
            self.check()?;
            if self.kept(|kept| kept.claim.is_held()) {
                return Ok(());
            }
            changed.await;
        }
    }

    /// Keep `claim`, on the gate of a device on `network`; one that has to
    /// wait is polled by a task from here on, not by the request.
    fn keep(self: &Arc<Self>, network: u16, claim: Claim) -> Result<(), TogetherError> {
        let around = self.around_until();
        let mut state = self.state.locked();
        if state.over {
            drop(state);
            return Err(TogetherError::TimeOver);
        }
        state.claims += 1;
        let number = state.claims;
        let held = claim.is_held();
        let kept = state.kept.insert(Kept {
            claim,
            network,
            number,
            waiter: None,
        });
        if held {
            self.count_down(&mut state, around);
            return Ok(());
        }
        let unit = Arc::downgrade(self);
        kept.waiter = Some(Task::spawn(poll_fn(move |cx| match unit.upgrade() {
            Some(unit) => unit.poll_gate(number, cx),
            None => Poll::Ready(()),
        })));
        Ok(())
    }

    /// Ready once the claim with `number` holds its gate, or is gone. The
    /// number keeps a task whose claim another replaced from polling that
    /// one, whose own task then wouldn't be woken.
    pub(super) fn poll_gate(self: &Arc<Self>, number: u64, cx: &mut Context<'_>) -> Poll<()> {
        let around = self.around_until();
        let mut state = self.state.locked();
        let Some(kept) = state.kept.as_mut().filter(|kept| kept.number == number) else {
            return Poll::Ready(());
        };
        ready!(kept.claim.poll_held(cx));
        self.count_down(&mut state, around);
        drop(state);
        self.family.changed.notify_waiters();
        Poll::Ready(())
    }

    /// The [`deadline`](Self::deadline) of the units around this one.
    fn around_until(&self) -> Option<Instant> {
        self.around.as_ref().and_then(Unit::deadline)
    }

    /// The unit has its gate: its longest time runs from the first one, and
    /// not past `around`. A task ends it then, so one whose future nobody
    /// polls, left waiting in a `select!` say, holds no device longer.
    fn count_down(self: &Arc<Self>, state: &mut State, around: Option<Instant>) {
        if state.deadline.is_some() {
            return;
        }
        // A time past what the clock counts to is none.
        let own = Instant::now().checked_add(self.longest);
        state.deadline = own.into_iter().chain(around).min();
        state.timer = state.deadline.map(|deadline| {
            let unit = Arc::downgrade(self);
            Task::spawn(async move {
                tokio::time::sleep_until(deadline).await;
                if let Some(unit) = unit.upgrade() {
                    unit.end();
                }
            })
        });
    }

    /// The longest time is over: no request of the unit begins from now on,
    /// the ones that wait fail, and the gate is free, at once or when the
    /// request that is out ends.
    fn end(&self) {
        let mut state = self.state.locked();
        state.over = true;
        let kept = state.free();
        drop(state);
        drop(kept);
        self.family.changed.notify_waiters();
    }
}

/// While a request waits for its unit's gate: dropped before the gate is
/// the unit's, it leaves the gate's queue.
struct Leaves<'a>(&'a Unit);

impl Drop for Leaves<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.locked();
        let left = state.kept.take_if(|kept| !kept.claim.is_held());
        drop(state);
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

/// The turn of one of a unit's requests: dropped, the next one goes.
pub(super) struct UnitTurn {
    unit: Arc<Unit>,
    _one: Option<OwnedSemaphorePermit>,
}

impl Drop for UnitTurn {
    fn drop(&mut self) {
        let mut state = self.unit.state.locked();
        state.out = false;
        let kept = state.free();
        drop(state);
        drop(kept);
    }
}
