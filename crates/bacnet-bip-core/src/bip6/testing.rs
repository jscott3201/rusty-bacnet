//! A host for the state's tests, shaped as the hosted resolver is: it keeps
//! what waits under each [`ResolutionId`], passes every [`Action`] on to it,
//! and totals the drained counts. The tests then read a wait's end from the
//! receiver the wait gave them, as a send does, and a receiver they drop is
//! a send that gave up.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use core::cell::RefCell;
use core::marker::PhantomData;
use core::net::SocketAddrV6;
use core::ops::{Deref, DerefMut};

use bacnet_time::Instant;

use super::neighbours::{self, Action, Closed, Due, Failure, Hold, Learned, Limit, ResolutionId};
use super::table::Heard;
use super::{Bip6Vmac, Counters, Neighbours};

/// When the tests start: late enough to backdate five minutes from.
pub(super) const T0: Instant = Instant::from_secs(1_000_000);

/// Why a receiver has nothing to give.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum TryRecvError {
    /// The wait has not ended.
    Empty,
    /// The host dropped the wait unanswered, or its answer was taken.
    Closed,
}

/// What an [`Action`] carried to a wait.
#[derive(Clone, Copy, Debug)]
pub(super) enum Outcome {
    Address(SocketAddrV6),
    Vmac(Bip6Vmac),
    Failed(Failure),
}

/// What waits under one id.
#[derive(Debug, Default)]
struct Slot {
    outcome: Option<Outcome>,
    /// The host dropped the wait unanswered, or its answer was taken.
    closed: bool,
}

type Slots = Rc<RefCell<BTreeMap<ResolutionId, Slot>>>;

/// What a wait may end with: an address for a send, a VMAC for a lookup.
pub(super) trait Answer: Sized {
    fn of(outcome: Outcome) -> Result<Self, Failure>;
}

impl Answer for SocketAddrV6 {
    fn of(outcome: Outcome) -> Result<Self, Failure> {
        match outcome {
            Outcome::Address(addr) => Ok(addr),
            Outcome::Failed(reason) => Err(reason),
            Outcome::Vmac(vmac) => panic!("a send's wait was given the VMAC {vmac:?}"),
        }
    }
}

impl Answer for Bip6Vmac {
    fn of(outcome: Outcome) -> Result<Self, Failure> {
        match outcome {
            Outcome::Vmac(vmac) => Ok(vmac),
            Outcome::Failed(reason) => Err(reason),
            Outcome::Address(addr) => panic!("a lookup's wait was given the address {addr}"),
        }
    }
}

/// The receiving end of one wait. Dropping it is giving up.
#[derive(Debug)]
pub(super) struct Rx<T> {
    id: ResolutionId,
    slots: Slots,
    answer: PhantomData<T>,
}

impl<T: Answer> Rx<T> {
    /// How the wait ended, if it has.
    pub(super) fn try_recv(&mut self) -> Result<Result<T, Failure>, TryRecvError> {
        let mut slots = self.slots.borrow_mut();
        let slot = slots.get_mut(&self.id).expect("the wait's own slot");
        match slot.outcome.take() {
            Some(outcome) => {
                slot.closed = true;
                Ok(T::of(outcome))
            }
            None if slot.closed => Err(TryRecvError::Closed),
            None => Err(TryRecvError::Empty),
        }
    }
}

impl<T> Drop for Rx<T> {
    fn drop(&mut self) {
        self.slots.borrow_mut().remove(&self.id);
    }
}

/// [`neighbours::Route`] with a receiver where the state gives an id.
#[derive(Debug)]
pub(super) enum Route {
    Send { addr: SocketAddrV6, wake: bool },
    Unreachable,
    Full(Limit),
    Wait { rx: Rx<SocketAddrV6>, wake: bool },
    Queued { wake: bool },
    Closed(Closed),
}

/// [`neighbours::VirtualRoute`] with a receiver where the state gives an id.
#[derive(Debug)]
pub(super) enum VirtualRoute {
    Closed(Closed),
    Known(Bip6Vmac),
    Full(Limit),
    Wait { rx: Rx<Bip6Vmac>, wake: bool },
}

macro_rules! totals {
    ($($field:ident),* $(,)?) => {
        /// The host's totals of the state's counts.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub(super) struct Totals {
            $(pub(super) $field: u64,)*
        }

        impl Totals {
            fn add(&mut self, counters: Counters) {
                $(self.$field += u64::from(counters.$field);)*
            }
        }
    };
}

totals!(
    resolutions_started,
    resolutions_resolved,
    resolutions_timed_out,
    resolutions_refused,
    sends_unreachable,
    sends_over_limit,
    queued_dropped,
    virtual_resolved,
    virtual_timed_out,
    virtual_refused,
    revalidations_failed,
    binding_conflicts,
    binding_challenges_started,
    binding_challenges_limited,
    binding_challenges_limited_per_claimant,
    bindings_moved,
    carried_addresses_refused,
    peers_evicted,
    peers_evicted_per_source,
    peers_refused,
    peers_refused_per_source,
);

/// Where a test's host totals its counts.
#[derive(Debug, Default)]
pub(super) struct ResolutionCounts(RefCell<Totals>);

impl ResolutionCounts {
    /// The totals so far.
    pub(super) fn snapshot(&self) -> Totals {
        *self.0.borrow()
    }
}

/// The state and what waits on it.
#[derive(Debug, Default)]
pub(super) struct Host {
    state: Neighbours,
    slots: Slots,
}

impl Deref for Host {
    type Target = Neighbours;

    fn deref(&self) -> &Neighbours {
        &self.state
    }
}

impl DerefMut for Host {
    fn deref_mut(&mut self) -> &mut Neighbours {
        &mut self.state
    }
}

impl Host {
    /// Pass every ended wait on, and total the counts.
    fn settle(&mut self, counts: &ResolutionCounts) {
        counts.0.borrow_mut().add(self.state.take_counters());
        let mut slots = self.slots.borrow_mut();
        loop {
            let (id, outcome) = match self.state.poll_action() {
                Action::Idle => break,
                Action::Resolved { id, addr } => (id, Outcome::Address(addr)),
                Action::VirtualResolved { id, vmac } => (id, Outcome::Vmac(vmac)),
                Action::Failed { id, reason } => (id, Outcome::Failed(reason)),
            };
            // A wait whose receiver went has no slot: nobody to tell.
            if let Some(slot) = slots.get_mut(&id) {
                assert!(slot.outcome.is_none() && !slot.closed, "{id:?} ended twice");
                slot.outcome = Some(outcome);
            }
        }
    }

    /// A receiver for the wait `id`.
    fn receiver<T>(&self, id: ResolutionId) -> Rx<T> {
        let before = self.slots.borrow_mut().insert(id, Slot::default());
        assert!(before.is_none(), "{id:?} was handed out twice");
        Rx {
            id,
            slots: Rc::clone(&self.slots),
            answer: PhantomData,
        }
    }

    pub(super) fn route(
        &mut self,
        vmac: Bip6Vmac,
        npdu: &[u8],
        hold: Hold,
        now: Instant,
        counts: &ResolutionCounts,
    ) -> Route {
        let slots = Rc::clone(&self.slots);
        let waiting = |id| slots.borrow().contains_key(&id);
        let route = self.state.route(vmac, npdu, hold, now, waiting);
        self.settle(counts);
        match route {
            neighbours::Route::Send { addr, wake } => Route::Send { addr, wake },
            neighbours::Route::Unreachable => Route::Unreachable,
            neighbours::Route::Full(limit) => Route::Full(limit),
            neighbours::Route::Wait { id, wake } => Route::Wait {
                rx: self.receiver(id),
                wake,
            },
            neighbours::Route::Queued { wake } => Route::Queued { wake },
            neighbours::Route::Closed(closed) => Route::Closed(closed),
        }
    }

    pub(super) fn learn(
        &mut self,
        vmac: Bip6Vmac,
        addr: SocketAddrV6,
        heard: Heard,
        now: Instant,
        counts: &ResolutionCounts,
    ) -> Learned {
        let learned = self.state.learn(vmac, addr, heard, now);
        self.settle(counts);
        learned
    }

    pub(super) fn poll(&mut self, now: Instant, counts: &ResolutionCounts) -> Due {
        let due = self.state.poll(now);
        self.settle(counts);
        due
    }

    pub(super) fn resolve_virtual(&mut self, peer: SocketAddrV6, now: Instant) -> VirtualRoute {
        let slots = Rc::clone(&self.slots);
        let waiting = |id| slots.borrow().contains_key(&id);
        match self.state.resolve_virtual(peer, now, waiting) {
            neighbours::VirtualRoute::Closed(closed) => VirtualRoute::Closed(closed),
            neighbours::VirtualRoute::Known(vmac) => VirtualRoute::Known(vmac),
            neighbours::VirtualRoute::Full(limit) => VirtualRoute::Full(limit),
            neighbours::VirtualRoute::Wait { id, wake } => VirtualRoute::Wait {
                rx: self.receiver(id),
                wake,
            },
        }
    }

    pub(super) fn virtual_answered(
        &mut self,
        peer: SocketAddrV6,
        vmac: Bip6Vmac,
        counts: &ResolutionCounts,
    ) {
        self.state.virtual_answered(peer, vmac);
        self.settle(counts);
    }

    pub(super) fn virtual_refused(&mut self, peer: SocketAddrV6, counts: &ResolutionCounts) {
        self.state.virtual_refused(peer);
        self.settle(counts);
    }

    /// Clear the state and, as its `clear` asks, drop every wait
    /// unanswered.
    pub(super) fn clear(&mut self, counts: &ResolutionCounts) {
        self.state.clear();
        self.settle(counts);
        for slot in self.slots.borrow_mut().values_mut() {
            slot.closed |= slot.outcome.is_none();
        }
    }
}
