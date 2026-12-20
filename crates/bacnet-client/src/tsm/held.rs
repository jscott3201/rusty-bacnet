//! The invoke IDs of the transactions a client's stop or a closing seat
//! cancelled, kept leased until their frames can no longer be sent (#3024).
//!
//! A cancelled transaction's waiter ends at once, but its frame may not have
//! left yet: the request may still be in its send, and a link such as MS/TP
//! queues a frame it has accepted until it holds the token. On a node the
//! invoke IDs are one pool for every role, so an ID given back at the cancel
//! could be leased again, to the same device, while the old frame is still
//! on its way, and the answer to the old request would then complete the
//! new one.
//!
//! The mass cancels therefore end the transactions and hand their leases
//! back to the caller as a [`HeldLeases`], which gives them back to the
//! coordinator when it is dropped. A held ID is a lease still active
//! there, which it skips as it skips any other, counts against the
//! client's share of the pool (never against the server role's reserve),
//! and admits no answer the client would take, since the transaction has
//! left the TSM. Nothing a request does on its way to an answer reads or
//! writes any of this.
//!
//! Of the two shapes weighed, a list in the coordinator of IDs to skip and
//! a deferred release, this is the second, and the simpler: the first puts
//! a second kind of occupied slot, with its own expiry, under the lock every
//! request's lease takes. The coordinator only keeps a record of the held
//! leases, beside that lock, for the node to end the holds with.
//!
//! How long a caller holds them:
//!
//! - on a node whose link stops, until then: the node tells the
//!   coordinator, which releases every held lease
//!   (`OutboundTransactionCoordinator::link_stopped`), as nothing can be
//!   sent any more, by a send in progress either: it fails on the stopped
//!   link;
//! - a client with a link of its own, until that link has stopped (its
//!   coordinator is its own and a stopped client leases nothing again, so
//!   only the count of active leases shows this hold);
//! - a client on a node's seat, for one APDU timeout from the request's
//!   end ([`HeldLeases::release_after`]). The client can't see the shared
//!   link's queue drain, so the hold is timed: by then a request that was
//!   never cancelled would have given up on its frame too.
//!
//! # The request's end
//!
//! A stop doesn't end the request futures. One may be inside a send that
//! takes longer than any timeout of the client's (a BACnet/SC direct
//! connection being made, a B/IPv6 address being resolved) and put its
//! frame out only then. So a timed hold doesn't start at the stop: each
//! lease is left with its transaction's shared state ([`ParkedLease`]),
//! which every send of the request borrows through a [`TransactionOwner`],
//! and its timer starts when the last owner is dropped. No send of the
//! request is in progress after that, whichever way the request ended.
//!
//! A request future that is neither polled nor dropped keeps its invoke ID
//! until the node's link stops: nothing says that its send, left half
//! done, won't be finished.
//!
//! # One request dropped by its caller
//!
//! A request whose caller drops its future (#3037) may leave a frame
//! behind as a stopped one does: a link such as MS/TP takes a frame at
//! once and keeps it queued until it holds the token. Its lease is held the
//! same way, one at a time ([`hold_dropped`]): parked with the
//! transaction's shared state, then timed for one APDU timeout from the
//! request's end, or until the node's link stops. A client with a link of
//! its own holds it too: its own later requests to the same device lease
//! from the same pool. A request dropped before its frame went out, such
//! as one waiting for a full egress queue, is held as well: the guard
//! can't tell the two apart. A request that ends with an answer, a timeout
//! or a failed send gives its ID back as before. So does any error of its
//! own after its transaction is open, except one: an APDU the encoder
//! refuses (`?` on `encode_apdu` in the request path) drops the guard
//! unmarked and is held as a drop is. That refusal can't happen there:
//! every way a client is made checks its max-segments first, and the
//! advertised max-APDU is always a valid bucket. So the path keeps its `?`
//! rather than another release call.

use std::sync::Arc;
use std::time::Duration;

use bacnet_endpoint_core::coordinator::{LeaseToken, OutboundTransactionCoordinator};
use bacnet_endpoint_core::host::LeaseHolds as _;
use tokio::runtime::Handle;

use super::TransactionOwner;

/// Leases of cancelled transactions, given back when this is dropped: see
/// the [module docs](self). Each is given back by its exact token, so one
/// that ended some other way meanwhile is left alone, as is a later lease
/// of the same invoke ID.
#[must_use = "dropping it gives the invoke IDs back at once"]
pub(crate) struct HeldLeases(Option<Held>);

struct Held {
    coordinator: Arc<OutboundTransactionCoordinator>,
    tokens: Vec<LeaseToken>,
    /// The transactions' owners, one per token and in the tokens' order,
    /// as a cancel hands them over.
    owners: Vec<TransactionOwner>,
}

impl HeldLeases {
    /// Nothing held.
    pub(crate) const fn none() -> Self {
        Self(None)
    }

    /// The leases `tokens` of `coordinator`, each with its transaction's
    /// owner; nothing to hold with no token or, once the seat has closed,
    /// no coordinator.
    pub(super) fn of(
        coordinator: Option<&Arc<OutboundTransactionCoordinator>>,
        tokens: Vec<LeaseToken>,
        owners: Vec<TransactionOwner>,
    ) -> Self {
        Self(
            coordinator
                .filter(|_| !tokens.is_empty())
                .map(|coordinator| {
                    // On the coordinator's record, so a node whose link
                    // stops ends the hold there and then.
                    coordinator.hold(&tokens);
                    Held {
                        coordinator: Arc::clone(coordinator),
                        tokens,
                        owners,
                    }
                }),
        )
    }

    /// Give each lease back once its request has ended and `hold` has
    /// passed since, on a timer of its own: nothing waits for it, and no
    /// stop is held up by it.
    ///
    /// The lease is left with its transaction's owners
    /// ([`ParkedLease`]), and the timer starts when the last of them is
    /// dropped: here, for a request that has ended already. The timer's
    /// task owns the lease, so it goes back when the timer fires, when the
    /// node's link stops, or when the runtime drops the task as it shuts
    /// down. Called outside a runtime, where nothing can time a hold, the
    /// leases go back at once.
    pub(crate) fn release_after(mut self, hold: Duration) {
        let Some(held) = self.0.take() else {
            return;
        };
        let Ok(runtime) = Handle::try_current() else {
            held.coordinator.end_hold(&held.tokens);
            return;
        };
        for (token, owner) in held.tokens.into_iter().zip(held.owners) {
            owner.park(ParkedLease(Some(Parked {
                lease: OneLease {
                    coordinator: Arc::clone(&held.coordinator),
                    token,
                },
                hold,
                runtime: runtime.clone(),
            })));
        }
    }

    /// How many leases are held.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |held| held.tokens.len())
    }
}

impl Drop for HeldLeases {
    fn drop(&mut self) {
        if let Some(held) = self.0.take() {
            held.coordinator.end_hold(&held.tokens);
        }
    }
}

/// Hold `token`, the lease of the transaction `owner` names, which ended
/// because its request's caller dropped it (#3037): see the
/// [module docs](self). As [`HeldLeases::release_after`] does for one
/// lease, without the lists: the lease is on the coordinator's record at
/// once and left with the transaction's owners, and its timer of `hold`
/// starts when the last of them is dropped. Outside a runtime, which could
/// time nothing, it goes back at once.
pub(super) fn hold_dropped(
    coordinator: &Arc<OutboundTransactionCoordinator>,
    token: LeaseToken,
    owner: &TransactionOwner,
    hold: Duration,
) {
    coordinator.hold(&[token]);
    let lease = OneLease {
        coordinator: Arc::clone(coordinator),
        token,
    };
    match Handle::try_current() {
        Ok(runtime) => owner.park(ParkedLease(Some(Parked {
            lease,
            hold,
            runtime,
        }))),
        Err(_) => drop(lease),
    }
}

/// One lease of a cancelled transaction, waiting for its request to end:
/// it is kept in the transaction's shared state, and dropping it, which
/// the last [`TransactionOwner`] does, starts the lease's timed hold.
pub(super) struct ParkedLease(Option<Parked>);

struct Parked {
    lease: OneLease,
    hold: Duration,
    /// The runtime the hold began on, for the timer: the last owner may be
    /// dropped anywhere.
    runtime: Handle,
}

/// One held lease whose request has ended, given back when this is
/// dropped: what a [`ParkedLease`] and then its timer own.
///
/// Not a one-token [`HeldLeases`], on purpose. That type can hold
/// [`TransactionOwner`]s, so with it the drop of a transaction's shared
/// state could reach, by type, the drop of another owner: a cycle through
/// `Arc<TransactionShared>::drop_slow`. The optimizer then stops passing
/// that function its pointer in a register, every place that drops an
/// owner keeps the owner in memory for it, and a request costs 18 to 23
/// instructions more (perf-counts run 47929494557, #3024). Nothing
/// reachable from here may hold a `TransactionOwner`.
struct OneLease {
    coordinator: Arc<OutboundTransactionCoordinator>,
    token: LeaseToken,
}

impl Drop for OneLease {
    fn drop(&mut self) {
        self.coordinator.end_hold(&[self.token]);
    }
}

impl std::fmt::Debug for ParkedLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ParkedLease")
    }
}

impl Drop for ParkedLease {
    // Out of line, so the spawn's frame stays out of the drop of the
    // shared state every transaction makes.
    #[inline(never)]
    fn drop(&mut self) {
        let Some(parked) = self.0.take() else {
            return;
        };
        let hold = parked.hold;
        let coordinator = Arc::clone(&parked.lease.coordinator);
        // Moved into the task, not made in it: a runtime that is shutting
        // down drops the task unpolled, and the lease goes back with it.
        let lease = parked.lease;
        parked.runtime.spawn(async move {
            // A node whose link has stopped released the lease as it did:
            // the timer then has nothing to time, and ends. Neither wait
            // holds a lock, and the arms do nothing.
            tokio::select! {
                () = tokio::time::sleep(hold) => {}
                () = coordinator.until_link_stopped() => {}
            }
            drop(lease);
        });
    }
}

#[cfg(test)]
#[path = "held_tests.rs"]
mod tests;
