//! One device's gate, and the units that go ahead of others at it
//! ([`RequestLimits::together`](super::RequestLimits::together), #3231).
//!
//! The gate is a semaphore of one permit, first come first served, because
//! a managed COV renewal takes it inside the low-level client, which knows
//! nothing of units. A unit goes ahead all the same: a request that gets
//! the permit while a unit waits queues again behind it and passes the
//! permit on. A renewal ahead of the unit goes first; one after it waits.

use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker, ready};

use bacnet_types::sync::MutexExt;
use tokio::sync::futures::Notified;
use tokio::sync::{AcquireError, Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::unconstrained;

use super::TogetherError;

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

    /// Claim the gate for a unit, ahead of every request that waits: held at
    /// once, or waited for ([`Claim::poll_held`]). A unit whose family holds
    /// a gate already, or waits for one, doesn't wait for another unit: two
    /// families can then never wait for each other.
    pub(super) fn claim(self: &Arc<Self>, member: Member) -> Result<Claim, TogetherError> {
        let mut acquire: Acquire = Box::pin(unconstrained(self.permit().acquire_owned()));
        let mut units = self.units.locked();
        if member.holds_more && *units > 0 {
            return Err(TogetherError::GateHeld);
        }
        *units += 1;
        // In the queue by this poll, whoever polls it from here on.
        let mut nobody = Context::from_waker(Waker::noop());
        let permit = match acquire.as_mut().poll(&mut nobody) {
            Poll::Ready(permit) => Permit::Held(permit.ok()),
            Poll::Pending => Permit::Waiting(acquire),
        };
        drop(units);
        self.arrived.notify_waiters();
        Ok(Claim {
            _counted: Counted(Arc::clone(self)),
            permit,
            _member: member,
            gate: Arc::clone(self),
        })
    }
}

/// A wait for a gate's permit.
type Acquire = Pin<Box<dyn Future<Output = Result<OwnedSemaphorePermit, AcquireError>> + Send>>;

/// A unit's hold on a gate, or its wait for one; dropped, it leaves the
/// queue or frees the gate at once. The fields go in this order: a request
/// that gets the permit then no longer finds the unit counted.
pub(super) struct Claim {
    _counted: Counted,
    permit: Permit,
    _member: Member,
    gate: Arc<DeviceGate>,
}

/// A [`Claim`]'s permit.
enum Permit {
    /// Queued for it. The semaphore hands it over even when nobody polls
    /// this, so somebody has to.
    Waiting(Acquire),
    /// `None` only for a semaphore somebody closed, which nothing here does.
    Held(#[expect(dead_code, reason = "held until dropped")] Option<OwnedSemaphorePermit>),
}

impl Claim {
    /// Whether it is on `gate`, held or waited for.
    pub(super) fn is_of(&self, gate: &Arc<DeviceGate>) -> bool {
        Arc::ptr_eq(&self.gate, gate)
    }

    /// Whether the gate is held.
    pub(super) fn is_held(&self) -> bool {
        matches!(self.permit, Permit::Held(_))
    }

    /// Ready once the gate is held.
    pub(super) fn poll_held(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if let Permit::Waiting(acquire) = &mut self.permit {
            let permit = ready!(acquire.as_mut().poll(cx));
            self.permit = Permit::Held(permit.ok());
        }
        Poll::Ready(())
    }
}

/// One unit counted at its gate until this is dropped.
struct Counted(Arc<DeviceGate>);

impl Drop for Counted {
    fn drop(&mut self) {
        *self.0.units.locked() -= 1;
    }
}

/// What a unit and those inside it share.
#[derive(Default)]
pub(super) struct Family {
    /// The gates they hold or wait for.
    gates: AtomicUsize,
    /// Wakes the requests that wait in them, as one of them gets its gate
    /// and as the time of one ends.
    pub(super) changed: Notify,
}

/// One gate held or waited for by a unit of a [`Family`], until this is
/// dropped.
pub(super) struct Member {
    family: Arc<Family>,
    /// Whether the family held or waited for another when this one began.
    holds_more: bool,
}

impl Member {
    /// One more gate for `family`.
    pub(super) fn one_more(family: &Arc<Family>) -> Self {
        Self {
            family: Arc::clone(family),
            holds_more: family.gates.fetch_add(1, Ordering::AcqRel) > 0,
        }
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        self.family.gates.fetch_sub(1, Ordering::AcqRel);
    }
}
