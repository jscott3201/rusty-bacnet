//! One device's gate, and the units that go ahead of others at it
//! ([`RequestLimits::together`](super::RequestLimits::together), #3231).
//!
//! The gate is a semaphore of one permit, first come first served, because
//! a managed COV renewal takes it inside the low-level client, which knows
//! nothing of units. A unit goes ahead all the same: a request that gets
//! the permit while a unit waits queues again behind it and passes the
//! permit on. A renewal ahead of the unit goes first; one after it waits.

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;

use bacnet_types::sync::MutexExt;
use tokio::sync::futures::Notified;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::unconstrained;

use super::together::TogetherError;

/// A device's gate.
pub(super) struct DeviceGate {
    permit: Arc<Semaphore>,
    /// The units that hold the permit or wait for it. One is counted from
    /// the poll that puts it in the semaphore's queue, so whoever holds the
    /// permit and sees a unit counted finds it queued already.
    units: Mutex<usize>,
    /// Wakes the request that holds the permit and waits for its place, as
    /// a unit comes to wait.
    arrived: Notify,
}

impl DeviceGate {
    pub(super) fn new() -> Self {
        Self {
            permit: Arc::new(Semaphore::new(1)),
            units: Mutex::new(0),
            arrived: Notify::new(),
        }
    }

    /// The semaphore itself, for a renewal.
    pub(super) fn permit(&self) -> Arc<Semaphore> {
        Arc::clone(&self.permit)
    }

    /// Whether a unit holds the gate or waits for it.
    pub(super) fn claimed(&self) -> bool {
        *self.units.locked() > 0
    }

    /// The next unit to come; enable it before asking
    /// [`claimed`](Self::claimed), and none is missed.
    pub(super) fn arrival(&self) -> Notified<'_> {
        self.arrived.notified()
    }

    /// The gate, for one request, in turn. `None` only for a semaphore
    /// somebody closed, which nothing here does.
    pub(super) async fn pass(&self) -> Option<OwnedSemaphorePermit> {
        self.permit().acquire_owned().await.ok()
    }

    /// Give `permit` back for the unit that waits and queue behind it: in
    /// the queue first, so the requests that do so keep their order.
    pub(super) async fn requeue(
        &self,
        permit: OwnedSemaphorePermit,
    ) -> Option<OwnedSemaphorePermit> {
        // Unconstrained: a first poll that a spent task budget turned away
        // would leave this out of the queue.
        let mut again = pin!(unconstrained(self.permit().acquire_owned()));
        let mut held = Some(permit);
        poll_fn(|cx| {
            let polled = again.as_mut().poll(cx);
            held = None;
            polled
        })
        .await
        .ok()
    }

    /// The gate, for a unit of `family`, ahead of every request that
    /// waits. A unit whose family holds a gate already, or waits for one,
    /// doesn't wait for another unit: two families can then never wait for
    /// each other.
    pub(super) async fn claim(self: &Arc<Self>, family: Family) -> Result<Claim, TogetherError> {
        let mut acquire = pin!(unconstrained(self.permit().acquire_owned()));
        // Dropped before `acquire` leaves the queue, on every way out.
        let mut counted = None;
        let first = poll_fn(|cx| {
            let mut units = self.units.locked();
            if family.holds_more && *units > 0 {
                return Poll::Ready(Err(TogetherError::GateHeld));
            }
            *units += 1;
            counted = Some(Counted(Arc::clone(self)));
            Poll::Ready(Ok(acquire.as_mut().poll(cx)))
        })
        .await?;
        self.arrived.notify_waiters();
        let permit = match first {
            Poll::Ready(permit) => permit,
            Poll::Pending => acquire.await,
        };
        Ok(Claim {
            _counted: counted,
            _permit: permit.ok(),
            _family: family,
            gate: Arc::clone(self),
        })
    }
}

/// A unit's hold on a gate. The fields go in this order: a request that
/// gets the permit then no longer finds the unit counted.
pub(super) struct Claim {
    _counted: Option<Counted>,
    _permit: Option<OwnedSemaphorePermit>,
    _family: Family,
    gate: Arc<DeviceGate>,
}

impl Claim {
    /// Whether it is a hold on `gate`.
    pub(super) fn is_of(&self, gate: &Arc<DeviceGate>) -> bool {
        Arc::ptr_eq(&self.gate, gate)
    }
}

/// One unit counted at its gate until this is dropped.
struct Counted(Arc<DeviceGate>);

impl Drop for Counted {
    fn drop(&mut self) {
        *self.0.units.locked() -= 1;
    }
}

/// One gate held or waited for by a unit, or by one inside or around it,
/// until this is dropped.
pub(super) struct Family {
    gates: Arc<AtomicUsize>,
    /// Whether the family held or waited for another when this one began.
    holds_more: bool,
}

impl Family {
    /// One more gate for the family that counts in `gates`.
    pub(super) fn one_more(gates: &Arc<AtomicUsize>) -> Self {
        Self {
            gates: Arc::clone(gates),
            holds_more: gates.fetch_add(1, Ordering::AcqRel) > 0,
        }
    }
}

impl Drop for Family {
    fn drop(&mut self) {
        self.gates.fetch_sub(1, Ordering::AcqRel);
    }
}
