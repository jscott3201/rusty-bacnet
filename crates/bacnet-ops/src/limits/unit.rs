//! Requests to one device kept together (#3231): what a
//! [`RequestLimits::together`] call holds, and how its requests go.
//!
//! The unit rides in a task-local, as an account does, so every request the
//! call's future makes takes part, and none of a task it spawns. It takes
//! the device's gate at its first request and keeps it between them.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_types::sync::MutexExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use super::gate::{Claim, DeviceGate, Family};
use super::schedule::Class;
use super::together::TogetherError;
use super::{Gates, RequestLimits};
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
    /// The gates held or waited for by this unit and those inside and
    /// around it.
    family: Arc<AtomicUsize>,
    /// One permit: its requests go one at a time, joined ones too.
    one: Arc<Semaphore>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The device's gate, from the first request to the end.
    claim: Option<Claim>,
    /// The network of the device whose gate it is.
    network: u16,
    /// When its longest time is over; set as it first gets the gate.
    deadline: Option<Instant>,
    /// Ends it at the deadline.
    timer: Option<AbortHandle>,
    /// A request of it has gone.
    begun: bool,
    /// A request of it is out: its [`UnitTurn`] lives.
    out: bool,
    /// Its longest time has ended.
    over: bool,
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

impl Drop for Unit {
    fn drop(&mut self) {
        if let Some(timer) = self.state.get_mut_locked().timer.take() {
            timer.abort();
        }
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
            Arc::ptr_eq(&unit.gates, gates) && (unit.holds(gate) || (unit.place)() == *device)
        })
    }

    fn holds(&self, gate: &Arc<DeviceGate>) -> bool {
        let state = self.state.locked();
        state.claim.as_ref().is_some_and(|claim| claim.is_of(gate))
    }

    /// Whether one of this unit and those around it, on `network`, has its
    /// device's turn out: a further request under that turn goes as the
    /// unit's own.
    pub(super) fn out_on(self: &Arc<Self>, network: u16) -> bool {
        self.outward().any(|unit| {
            let state = unit.state.locked();
            state.out && state.network == network
        })
    }

    /// What its next request takes its place as.
    pub(super) fn class(&self) -> Class {
        match self.state.locked().begun {
            true => Class::Later,
            false => Class::First,
        }
    }

    /// The first instant at which no request of this unit may begin any
    /// more, a unit around it over by then included.
    pub(super) fn deadline(self: &Arc<Self>) -> Option<Instant> {
        self.outward()
            .filter_map(|unit| unit.state.locked().deadline)
            .min()
    }

    /// Whether a request may still begin in this unit.
    pub(super) fn check(self: &Arc<Self>) -> Result<(), TogetherError> {
        let now = Instant::now();
        match self.outward().any(|unit| unit.state.locked().ended(now)) {
            true => Err(TogetherError::TimeOver),
            false => Ok(()),
        }
    }

    /// `wait`'s output, unless the unit's time is over before.
    pub(super) async fn within<F: Future>(
        self: &Arc<Self>,
        wait: F,
    ) -> Result<F::Output, TogetherError> {
        self.check()?;
        let waited = match self.deadline() {
            Some(deadline) => tokio::time::timeout_at(deadline, wait)
                .await
                .map_err(|_| TogetherError::TimeOver)?,
            None => wait.await,
        };
        self.check()?;
        Ok(waited)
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
        let ticket = limits.ticket(self.class());
        limits
            .pace(Some(network), ticket, agent, self.deadline())
            .await?;
        self.check()?;
        let mut state = self.state.locked();
        // The timer may have ended the unit since, and given the gate up.
        if state.ended(Instant::now()) {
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
        if self.holds(gate) {
            return Ok(());
        }
        let left = self.state.locked().claim.take();
        drop(left);
        let family = Family::one_more(&self.family);
        let claim = self.within(gate.claim(family)).await??;
        let around = self.around.as_ref().and_then(Unit::deadline);
        let mut state = self.state.locked();
        if state.over {
            drop(state);
            return Err(TogetherError::TimeOver);
        }
        state.claim = Some(claim);
        state.network = network;
        if state.deadline.is_none() {
            // A time past what the clock counts to is none.
            let own = Instant::now().checked_add(self.longest);
            state.deadline = own.into_iter().chain(around).min();
            state.timer = state.deadline.map(|deadline| self.end_at(deadline));
        }
        Ok(())
    }

    /// End the unit at `deadline`, whether or not its future is polled
    /// then: one left waiting in a `select!`, say, holds no device longer.
    fn end_at(self: &Arc<Self>, deadline: Instant) -> AbortHandle {
        let unit = Arc::downgrade(self);
        let timer = tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            if let Some(unit) = unit.upgrade() {
                unit.end();
            }
        });
        timer.abort_handle()
    }

    /// The longest time is over: no request of the unit begins from now on,
    /// and the gate is free, at once or when the request that is out ends.
    fn end(&self) {
        let mut state = self.state.locked();
        state.over = true;
        let claim = state.free();
        drop(state);
        drop(claim);
    }
}

impl State {
    /// Whether no request may begin any more at `now`.
    fn ended(&self, now: Instant) -> bool {
        self.over || self.deadline.is_some_and(|deadline| deadline <= now)
    }

    /// The gate, once the unit is over and none of its requests is out:
    /// dropped by the caller, outside the lock.
    fn free(&mut self) -> Option<Claim> {
        match self.over && !self.out {
            true => self.claim.take(),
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
        let claim = state.free();
        drop(state);
        drop(claim);
    }
}
