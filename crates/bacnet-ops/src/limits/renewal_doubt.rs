//! Whether a device answers, as far as the renewals of its subscriptions are
//! concerned ([`renewal_turns`](super::renewal_turns), #3241).

use std::sync::Arc;

use tokio::sync::watch;
use tokio::time::{Instant, timeout_at};

/// The doubt whether a device answers, since a renewal of a hub's wasn't
/// answered, so that the others wait. Its clones share it.
///
/// **Each scheduler of a watch has one of its own**, for the renewals of its
/// points, and none is the device's gate's: the gate is the address's, and an
/// address may have more than one scheduler. Two hubs with the same limits
/// have one each, and with #3234 a hub has one for each instance that is named
/// there. An instance that is silent for good says nothing of its neighbours,
/// whose renewals would each go late for it, and their answers say nothing of
/// that one.
#[derive(Debug, Clone)]
pub(crate) struct Doubt(Arc<watch::Sender<bool>>);

impl Default for Doubt {
    /// None yet.
    fn default() -> Self {
        Self(Arc::new(watch::Sender::new(false)))
    }
}

impl Doubt {
    /// Whether it answers is in doubt from here on: its renewals wait.
    pub(crate) fn begins(&self) {
        self.set(true);
    }

    /// It answered: its renewals go.
    pub(crate) fn ends(&self) {
        self.set(false);
    }

    /// Whether there is one.
    #[cfg(test)]
    pub(crate) fn is_on(&self) -> bool {
        *self.0.borrow()
    }

    fn set(&self, is: bool) {
        self.0
            .send_if_modified(|was| std::mem::replace(was, is) != is);
    }

    /// Wait until there is none, but not past `until`.
    pub(super) async fn over(&self, until: Instant) {
        let mut doubt = self.0.subscribe();
        let _ = timeout_at(until, doubt.wait_for(|is| !is)).await;
    }

    /// Wait until there is one, before `until`: for ever, if that is over or
    /// `None`.
    pub(super) async fn comes(&self, until: Option<Instant>) {
        // One that outlasts `until` would end this at once, each time.
        if let Some(until) = until.filter(|until| Instant::now() < *until) {
            let mut doubt = self.0.subscribe();
            if let Ok(Ok(_)) = timeout_at(until, doubt.wait_for(|is| *is)).await {
                return;
            }
        }
        std::future::pending().await
    }
}
