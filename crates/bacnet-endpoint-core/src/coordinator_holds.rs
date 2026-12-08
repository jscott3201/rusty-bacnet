//! Leases held past their transactions' end (#3024).
//!
//! A role that cancels its open transactions in one go (a client's stop,
//! its drop, its seat's close), or a request whose caller dropped it
//! (#3037), can't give the invoke IDs back at once: a frame may still be on
//! its way out through the node's link, and another role leasing the ID
//! for the same device would take the old request's answer as its own.
//! The role keeps such a lease active and records it here with
//! [`hold`](OutboundTransactionCoordinator::hold), then ends the hold
//! itself, on its own timer
//! ([`end_hold`](OutboundTransactionCoordinator::end_hold)).
//!
//! The record is for the one moment the role can't see: the node's link
//! stopping. From then on no frame can leave, so the node calls
//! [`link_stopped`](OutboundTransactionCoordinator::link_stopped), which
//! releases every held lease and every one held afterwards (a seat closing
//! behind the stop).
//!
//! A held lease is an active lease like any other: nothing here changes
//! what a lease, an admission or a release does, and the record has a lock
//! of its own, which none of those takes. That lock is let go of before a
//! lease is released, so the state lock stays the last in any order.
//!
//! These methods are for the client's TSM and the node alone, and are
//! hidden from the crate's documentation: they are public only because
//! those live in other crates. Anything else that called
//! [`link_stopped`](OutboundTransactionCoordinator::link_stopped) would end
//! every hold on a link that still sends.

use std::sync::Mutex;

use bacnet_types::sync::MutexExt;

use super::{LeaseToken, OutboundTransactionCoordinator};

/// The leases on hold, and whether the link has stopped.
#[derive(Default)]
pub(super) struct Holds {
    link_stopped: bool,
    tokens: Vec<LeaseToken>,
}

/// The record's lock. A panic under it leaves a list of tokens that is
/// still a list of tokens, so poisoning is ignored: every release is by
/// exact token, and a stale one changes nothing.
fn locked(holds: &Mutex<Holds>) -> std::sync::MutexGuard<'_, Holds> {
    holds.locked()
}

impl OutboundTransactionCoordinator {
    /// Record that `tokens`, still leased, are held past their
    /// transactions' end until [`Self::end_hold`] or [`Self::link_stopped`],
    /// whichever comes first. Once the link has stopped nothing is held:
    /// the leases are released here.
    #[doc(hidden)]
    pub fn hold(&self, tokens: &[LeaseToken]) {
        {
            let mut holds = locked(&self.holds);
            if !holds.link_stopped {
                holds.tokens.extend_from_slice(tokens);
                return;
            }
        }
        self.release_each(tokens);
    }

    /// End the hold on `tokens` and release them. One that
    /// [`Self::link_stopped`] released already, or that ended some other
    /// way, is left as it is, as is a later lease of its invoke ID.
    #[doc(hidden)]
    pub fn end_hold(&self, tokens: &[LeaseToken]) {
        locked(&self.holds)
            .tokens
            .retain(|held| !tokens.contains(held));
        self.release_each(tokens);
    }

    /// The node's link has stopped, for good: no frame of an ended
    /// transaction can leave any more. Every held lease is released, and
    /// each [`Self::hold`] after this releases at once.
    #[doc(hidden)]
    pub fn link_stopped(&self) {
        let held = {
            let mut holds = locked(&self.holds);
            holds.link_stopped = true;
            std::mem::take(&mut holds.tokens)
        };
        self.release_each(&held);
        self.link_stop.notify_waiters();
    }

    /// Wait until [`Self::link_stopped`] has been called; at once if it
    /// was. For a hold's timer, which has nothing left to time then. No
    /// lock is held across the wait, and dropping it gives up nothing.
    #[doc(hidden)]
    pub async fn until_link_stopped(&self) {
        let stopped = self.link_stop.notified();
        tokio::pin!(stopped);
        // Registered before the flag is read, so a stop between the two
        // still wakes this wait.
        stopped.as_mut().enable();
        if locked(&self.holds).link_stopped {
            return;
        }
        stopped.await;
    }

    /// How many holds are on the record: every lease held whose hold has
    /// not ended. One an answer released early is counted until its hold
    /// ends, so this is no count of leases still active.
    #[doc(hidden)]
    pub fn held_count(&self) -> usize {
        locked(&self.holds).tokens.len()
    }

    fn release_each(&self, tokens: &[LeaseToken]) {
        for token in tokens {
            let _ = self.cancel(*token);
        }
    }
}

#[cfg(test)]
#[path = "coordinator_holds_tests.rs"]
mod tests;
