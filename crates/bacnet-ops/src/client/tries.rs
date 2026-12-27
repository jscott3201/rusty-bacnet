//! How often a request to a device is sent before it counts as unanswered
//! (#3188).
//!
//! The client sends a request again when no answer came within one APDU
//! timeout, as often as its settings allow, and takes the answer to any of
//! those. A device that needs longer than one timeout is read so, and would
//! seem silent to an ask that is sent once. So a watch hub keeps, for each
//! device, how often the last request the device answered had to be sent
//! ([`Tries`]), and gives its extra asks as many attempts. The client says
//! it ([`with_attempts`]), and no clock: a wait at the device's gate, for
//! the rate or for a routed path is no sign of a slow device.

use std::future::Future;
use std::num::NonZeroU8;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use bacnet_client::host::with_attempts;
use bacnet_types::error::Error;

use super::{failed_locally, unreachable};

/// How often a request is sent before it counts as unanswered. The fewer
/// sort first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Attempts {
    /// So often at most, and no more often than the client's settings allow.
    Most(NonZeroU8),
    /// As often as those allow.
    Budget,
}

/// How often one device's requests have to be sent, as its answers showed.
/// Its clones share that; one request goes at a time.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tries {
    /// How often the last request it answered had been sent again.
    needed: Arc<AtomicU8>,
    /// How often the request that is out was.
    resent: Arc<AtomicU8>,
}

impl Tries {
    /// As many attempts as the last request the device answered needed.
    pub(crate) fn needed(&self) -> NonZeroU8 {
        NonZeroU8::MIN.saturating_add(self.needed.load(Ordering::Relaxed))
    }

    /// Poll `requests`, each sent with `attempts`.
    pub(crate) fn within<F: Future>(
        &self,
        attempts: Attempts,
        requests: F,
    ) -> impl Future<Output = F::Output> {
        let most = match attempts {
            Attempts::Budget => None,
            Attempts::Most(most) => Some(most),
        };
        with_attempts(most, &self.resent, requests)
    }

    /// Send `request` with `attempts`, and remember how often it was sent if
    /// the device answers. Of several requests in one, that is the last
    /// that was sent again.
    ///
    /// # Errors
    ///
    /// The request's own.
    pub(crate) async fn send<R>(
        &self,
        attempts: Attempts,
        request: impl Future<Output = Result<R, Error>>,
    ) -> Result<R, Error> {
        let sent = self.within(attempts, request).await;
        let answered = |error: &Error| !unreachable(error) && !failed_locally(error);
        if sent.as_ref().err().is_none_or(answered) {
            let resent = self.resent.load(Ordering::Relaxed);
            self.needed.store(resent, Ordering::Relaxed);
        }
        sent
    }
}

#[cfg(test)]
#[path = "tries_tests.rs"]
mod tests;
