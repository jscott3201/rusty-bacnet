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
//! coordinator when it is dropped. The coordinator is not told: a held ID is
//! a lease still active there, which it skips as it skips any other, counts
//! against the client's share of the pool (never against the server role's
//! reserve), and admits no answer the client would take, since the
//! transaction has left the TSM. Nothing a request does on its way to an
//! answer reads or writes any of this.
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
//!   sent any more;
//! - a client with a link of its own, until that link has stopped (its
//!   coordinator is its own and a stopped client leases nothing again, so
//!   only the count of active leases shows this hold);
//! - a client on a node's seat, for one APDU timeout
//!   ([`HeldLeases::release_after`]). The client can't see the shared
//!   link's queue drain, and its request futures ending says nothing of a
//!   frame the link has queued, so the hold is timed: by then a request
//!   that was never cancelled would have given up on its frame too.

use std::sync::Arc;
use std::time::Duration;

use bacnet_endpoint_core::coordinator::{LeaseToken, OutboundTransactionCoordinator};

/// Leases of cancelled transactions, given back when this is dropped: see
/// the [module docs](self). Each is given back by its exact token, so one
/// that ended some other way meanwhile is left alone, as is a later lease
/// of the same invoke ID.
#[must_use = "dropping it gives the invoke IDs back at once"]
pub(crate) struct HeldLeases(Option<(Arc<OutboundTransactionCoordinator>, Vec<LeaseToken>)>);

impl HeldLeases {
    /// The leases `tokens` of `coordinator`; nothing to hold with no token
    /// or, once the seat has closed, no coordinator.
    pub(super) fn of(
        coordinator: Option<&Arc<OutboundTransactionCoordinator>>,
        tokens: Vec<LeaseToken>,
    ) -> Self {
        Self(
            coordinator
                .filter(|_| !tokens.is_empty())
                .map(|coordinator| {
                    // On the coordinator's record, so a node whose link
                    // stops ends the hold there and then.
                    coordinator.hold(&tokens);
                    (Arc::clone(coordinator), tokens)
                }),
        )
    }

    /// Give the leases back once `hold` has passed, on a timer of their
    /// own: nothing waits for it, and no stop is held up by it.
    ///
    /// The hold always ends. The timer's task owns the leases, so they go
    /// back when it fires, or when the runtime drops the task as it shuts
    /// down. Called outside a runtime, where nothing can time a hold, they
    /// go back at once.
    ///
    /// Call it with no lock held: a runtime that is shutting down drops the
    /// task, and gives the leases back, inside this call.
    pub(crate) fn release_after(self, hold: Duration) {
        let Some((coordinator, _)) = &self.0 else {
            return;
        };
        let coordinator = Arc::clone(coordinator);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                // A node whose link has stopped released the leases as it
                // did: the timer then has nothing to time, and ends. Neither
                // wait holds a lock, and the arms do nothing.
                tokio::select! {
                    () = tokio::time::sleep(hold) => {}
                    () = coordinator.until_link_stopped() => {}
                }
                drop(self);
            });
        }
    }

    /// How many leases are held.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |(_, tokens)| tokens.len())
    }
}

impl Drop for HeldLeases {
    fn drop(&mut self) {
        if let Some((coordinator, tokens)) = self.0.take() {
            coordinator.end_hold(&tokens);
        }
    }
}

#[cfg(test)]
#[path = "held_tests.rs"]
mod tests;
