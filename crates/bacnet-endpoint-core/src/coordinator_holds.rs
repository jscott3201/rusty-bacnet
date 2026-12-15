//! Leases held past their transactions' end (#3024): the record behind
//! [`LeaseHolds`], whose documentation says what it
//! is for.

use std::sync::Mutex;

use bacnet_types::sync::MutexExt;

use super::{LeaseToken, OutboundTransactionCoordinator};
use crate::host::LeaseHolds;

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

impl LeaseHolds for OutboundTransactionCoordinator {
    fn hold(&self, tokens: &[LeaseToken]) {
        {
            let mut holds = locked(&self.holds);
            if !holds.link_stopped {
                holds.tokens.extend_from_slice(tokens);
                return;
            }
        }
        self.release_each(tokens);
    }

    fn end_hold(&self, tokens: &[LeaseToken]) {
        locked(&self.holds)
            .tokens
            .retain(|held| !tokens.contains(held));
        self.release_each(tokens);
    }

    fn link_stopped(&self) {
        let held = {
            let mut holds = locked(&self.holds);
            holds.link_stopped = true;
            std::mem::take(&mut holds.tokens)
        };
        self.release_each(&held);
        self.link_stop.notify_waiters();
    }

    fn until_link_stopped(&self) -> impl std::future::Future<Output = ()> + Send + '_ {
        self.wait_for_link_stop()
    }
}

impl OutboundTransactionCoordinator {
    /// [`LeaseHolds::until_link_stopped`].
    async fn wait_for_link_stop(&self) {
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
    /// ends, so this is no count of leases still active. For other crates'
    /// tests, with the `test-support` feature.
    #[cfg(any(test, feature = "test-support"))]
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
