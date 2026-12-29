//! One device's gate, and the units that go ahead of others at it
//! ([`RequestLimits::together`](super::RequestLimits::together), #3231).
//!
//! The gate is a semaphore of one permit, first come first served. A request
//! that waits in the [`queue`](super::queue) holds the permit there. A unit
//! goes ahead all the same: as its place comes it takes the permit over from
//! such a request, or claims the gate if that is out. A request that gets the
//! permit while a unit has a claim queues again behind it and passes the
//! permit on. A renewal of a managed subscription waits in the queue without
//! the permit, and takes it as its place comes, as a unit does
//! ([`renewals`](super::renewals)).

use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use bacnet_types::sync::MutexExt;
use tokio::sync::{AcquireError, Notify, OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::unconstrained;
use tokio::time::{Instant, timeout_at};

use super::queue::Queue;
use super::queue::renewals::InLine;

/// A device's gate. What it counts changes under the queue's lock, but for
/// what only ever makes the gate free sooner.
pub(super) struct DeviceGate {
    /// The device's network.
    pub(super) network: u16,
    permit: Arc<Semaphore>,
    /// The units that hold the permit or have claimed it. One is counted
    /// only with the permit or in the semaphore's queue, so whoever gets the
    /// permit and sees a unit counted finds it queued already.
    units: AtomicUsize,
    /// Wakes those that wait here and mustn't wait for a unit, as one comes.
    pub(super) unit_came: Notify,
    /// The numbers of the requests that gave the permit up again, for a unit,
    /// a renewal or another of these: none that came later goes before them.
    gave_way: Mutex<Vec<u64>>,
    /// The requests that wait for the permit here, in the order they came.
    line: Mutex<Vec<InLine>>,
    /// The request that holds the permit and waits in the queue, by its
    /// number there; 0 for none.
    waits: AtomicU64,
    /// A unit had the gate while a renewal waited for it, and none of those
    /// went since: one does before the next unit.
    renewal_next: AtomicBool,
    /// The device left the last request of the application's own unanswered,
    /// and has answered none since.
    silent: AtomicBool,
    /// Whether it answers is in doubt since a renewal of a hub's wasn't
    /// answered, so that its others wait
    /// ([`renewal_turns`](super::renewal_turns)).
    doubt: watch::Sender<bool>,
}

impl DeviceGate {
    pub(super) fn new(network: u16) -> Self {
        Self {
            network,
            permit: Arc::new(Semaphore::new(1)),
            units: AtomicUsize::new(0),
            unit_came: Notify::new(),
            gave_way: Mutex::default(),
            line: Mutex::default(),
            waits: AtomicU64::new(0),
            renewal_next: AtomicBool::new(false),
            silent: AtomicBool::new(false),
            doubt: watch::Sender::new(false),
        }
    }

    pub(super) fn permit(&self) -> Arc<Semaphore> {
        Arc::clone(&self.permit)
    }

    /// Whether a unit holds the gate or has claimed it.
    pub(super) fn claimed(&self) -> bool {
        self.units.load(Ordering::Acquire) > 0
    }

    /// Whether a request that gave the permit up waits for the gate again.
    pub(super) fn owes(&self) -> bool {
        !self.gave_way.locked().is_empty()
    }

    /// Whether one of those came before the request with this `number`.
    pub(super) fn owes_one_before(&self, number: u64) -> bool {
        self.gave_way.locked().iter().any(|other| *other < number)
    }

    /// `one` waits for the permit in line.
    pub(super) fn stands(&self, one: InLine) {
        self.line.locked().push(one);
    }

    /// The one with `id` does so no more: what it was.
    pub(super) fn stands_no_more(&self, id: u64) -> Option<InLine> {
        let mut line = self.line.locked();
        let at = line.iter().position(|one| one.id == id)?;
        Some(line.remove(at))
    }

    /// The one in line that gets the permit next.
    pub(super) fn first_in_line(&self) -> Option<InLine> {
        let line = self.line.locked();
        let mut line = line.iter();
        line.find(|one| !self.owes_one_before(one.asks.number))
            .copied()
    }

    /// The one in line with `id` lost a place to the renewal with that
    /// `number`.
    pub(super) fn loses(&self, id: u64, number: u64) {
        let mut line = self.line.locked();
        let one = line.iter_mut().find(|one| one.id == id);
        one.into_iter().for_each(|one| one.gave.lost.loses(number));
    }

    /// Whether nobody holds the gate or goes before others at it.
    pub(super) fn is_free(&self) -> bool {
        !self.claimed() && !self.owes() && self.permit.available_permits() > 0
    }

    /// The permit, if it is to be had at once.
    pub(super) fn take_now(&self) -> Option<OwnedSemaphorePermit> {
        self.permit().try_acquire_owned().ok()
    }

    /// The request in the queue that holds the permit.
    pub(super) fn waits(&self) -> Option<u64> {
        Some(self.waits.load(Ordering::Relaxed)).filter(|id| *id != 0)
    }

    pub(super) fn waits_as(&self, id: u64) {
        self.waits.store(id, Ordering::Relaxed);
    }

    /// The one with `id` has the permit no more, or waits no more, if it did.
    pub(super) fn waits_no_more(&self, id: u64) {
        if self.waits() == Some(id) {
            self.waits.store(0, Ordering::Relaxed);
        }
    }

    /// Whether one of its renewals, if any waits, goes before the next unit.
    pub(super) fn is_renewal_next(&self) -> bool {
        self.renewal_next.load(Ordering::Relaxed)
    }

    pub(super) fn set_renewal_next(&self, next: bool) {
        self.renewal_next.store(next, Ordering::Relaxed);
    }

    pub(super) fn is_silent(&self) -> bool {
        self.silent.load(Ordering::Relaxed)
    }

    pub(super) fn set_silent(&self, silent: bool) {
        self.silent.store(silent, Ordering::Relaxed);
    }

    /// Whether it answers is in doubt from here on, or no more.
    pub(super) fn doubt(&self, is: bool) {
        self.doubt
            .send_if_modified(|was| std::mem::replace(was, is) != is);
    }

    /// Wait until that is in no doubt, but not past `until`.
    pub(super) async fn trusted(&self, until: Instant) {
        let mut doubt = self.doubt.subscribe();
        let _ = timeout_at(until, doubt.wait_for(|is| !is)).await;
    }

    /// Wait until it is in doubt, before `until`: for ever, if that is over
    /// or `None`.
    pub(super) async fn doubted(&self, until: Option<Instant>) {
        // A doubt that outlasts `until` would end this at once, each time.
        if let Some(until) = until.filter(|until| Instant::now() < *until) {
            let mut doubt = self.doubt.subscribe();
            if let Ok(Ok(_)) = timeout_at(until, doubt.wait_for(|is| *is)).await {
                return;
            }
        }
        std::future::pending().await
    }

    /// One unit more has the gate, or is queued for it. The caller wakes
    /// those that wait for [`unit_came`](Self::unit_came), without a lock.
    pub(super) fn unit_comes(&self) {
        self.units.fetch_add(1, Ordering::AcqRel);
    }

    /// One less, before it lets its permit go.
    pub(super) fn unit_leaves(&self) {
        self.units.fetch_sub(1, Ordering::AcqRel);
    }

    /// The gate, for one request, in turn. `None` only for a semaphore
    /// somebody closed, which nothing here does.
    pub(super) async fn pass(&self) -> Option<OwnedSemaphorePermit> {
        self.permit().acquire_owned().await.ok()
    }

    /// [`pass`](Self::pass) for a request that was handed the gate before:
    /// it gives `held` back for one that goes first, if it still has it. From
    /// then on none with a higher number than its own goes before it: it is
    /// in the semaphore's queue again before anybody else gets the permit,
    /// and those that do give that back too.
    pub(super) async fn pass_again(
        &self,
        mut held: Option<OwnedSemaphorePermit>,
        number: u64,
    ) -> Option<OwnedSemaphorePermit> {
        // Unconstrained: a first poll that a spent task budget turned away
        // would leave this out of the queue.
        let mut again = pin!(unconstrained(self.permit().acquire_owned()));
        // Dropped before that, so nobody lets one go first that has left.
        let mut counted = None;
        poll_fn(|cx| {
            let polled = again.as_mut().poll(cx);
            if polled.is_pending() && counted.is_none() {
                self.gave_way.locked().push(number);
                counted = Some(GaveWay(self, number));
            }
            held = None;
            polled
        })
        .await
        .ok()
    }

    /// The output of `wait`, a wait for the gate, or `None` as soon as a unit
    /// holds or claims that. A unit may take the permit past those in the
    /// semaphore's queue, and a request inside another unit mustn't wait for
    /// that: the two could wait for each other.
    pub(super) async fn unclaimed<F: Future>(&self, wait: F) -> Option<F::Output> {
        let mut wait = pin!(wait);
        loop {
            // Made before the check, it misses no unit after it.
            let mut came = pin!(self.unit_came.notified());
            if self.claimed() {
                return None;
            }
            let waited = poll_fn(|cx| match wait.as_mut().poll(cx) {
                Poll::Ready(waited) => Poll::Ready(Some(waited)),
                Poll::Pending => came.as_mut().poll(cx).map(|()| None),
            });
            if let Some(waited) = waited.await {
                return Some(waited);
            }
        }
    }

    /// A place in the semaphore's queue as of now, whoever polls it from
    /// here on; or the permit.
    pub(super) fn queued(&self) -> Queued {
        let mut acquire: Acquire = Box::pin(unconstrained(self.permit().acquire_owned()));
        let mut nobody = Context::from_waker(Waker::noop());
        match acquire.as_mut().poll(&mut nobody) {
            Poll::Ready(permit) => Queued::Held(permit.ok()),
            Poll::Pending => Queued::Waits(acquire),
        }
    }
}

/// One that gave way, by its number, until this is dropped.
struct GaveWay<'a>(&'a DeviceGate, u64);

impl Drop for GaveWay<'_> {
    fn drop(&mut self) {
        let mut gave_way = self.0.gave_way.locked();
        let own = gave_way.iter().position(|number| *number == self.1);
        if let Some(own) = own {
            gave_way.swap_remove(own);
        }
    }
}

/// A wait for a gate's permit. The semaphore hands it over even when nobody
/// polls this, so somebody has to.
pub(super) type Acquire =
    Pin<Box<dyn Future<Output = Result<OwnedSemaphorePermit, AcquireError>> + Send>>;

/// What [`DeviceGate::queued`] gives.
pub(super) enum Queued {
    /// `None` only for a semaphore somebody closed, which nothing here does.
    Held(Option<OwnedSemaphorePermit>),
    Waits(Acquire),
}

/// The permit of a gate that a request or a unit holds; as it lets that go,
/// the queue looks who may go now.
pub(super) struct Holds {
    /// For a unit, which is counted there until this is dropped.
    unit_at: Option<Arc<DeviceGate>>,
    /// For a renewal: what the queue knows it by.
    renewal: Option<u64>,
    /// `None` only for a semaphore somebody closed, which nothing here does.
    permit: Option<OwnedSemaphorePermit>,
    queue: Arc<Queue>,
}

impl Holds {
    /// That of a request of no unit.
    pub(super) fn new(permit: Option<OwnedSemaphorePermit>, queue: &Arc<Queue>) -> Self {
        Self {
            unit_at: None,
            renewal: None,
            permit,
            queue: Arc::clone(queue),
        }
    }

    /// That of the renewal with `id`.
    pub(super) fn renewals(
        id: u64,
        permit: Option<OwnedSemaphorePermit>,
        queue: &Arc<Queue>,
    ) -> Self {
        let mut holds = Self::new(permit, queue);
        holds.renewal = Some(id);
        holds
    }

    /// That of a unit, counted at `gate` already.
    pub(super) fn units(
        gate: &Arc<DeviceGate>,
        permit: Option<OwnedSemaphorePermit>,
        queue: &Arc<Queue>,
    ) -> Self {
        let mut holds = Self::new(permit, queue);
        holds.unit_at = Some(Arc::clone(gate));
        holds
    }
}

impl Drop for Holds {
    fn drop(&mut self) {
        // In this order: a request that gets the permit no longer finds the
        // unit counted.
        if let Some(gate) = self.unit_at.take() {
            gate.unit_leaves();
        }
        // While nobody has the permit who may read what it lost.
        if let Some(renewal) = self.renewal.take() {
            self.queue.renewal_ends(renewal);
        }
        drop(self.permit.take());
        self.queue.look();
    }
}

/// What a unit and those inside it share.
#[derive(Default)]
pub(super) struct Family {
    /// The gates they hold or wait for.
    gates: AtomicUsize,
    /// Wakes the requests that wait in them, as the time of one ends.
    pub(super) changed: Notify,
}

/// One gate held or waited for by a unit of a [`Family`], until this is
/// dropped.
pub(super) struct Member {
    family: Arc<Family>,
    /// Whether the family held or waited for another when this one began.
    /// Such a unit doesn't wait for another unit's gate, so two families can
    /// never wait for each other.
    pub(super) holds_more: bool,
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
