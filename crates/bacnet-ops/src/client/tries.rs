//! How often a request to a device is sent before it counts as unanswered
//! (#3188).
//!
//! The client sends a request again when no answer came within one APDU
//! timeout, as often as its settings allow, and takes the answer to any of
//! those. A device that needs longer than one timeout is read so, and would
//! seem silent to an ask that is sent once. So a watch hub learns, for each
//! device, how often its requests have to be sent ([`Tries`]), and gives its
//! extra asks as many attempts. The client says how often one was
//! ([`with_attempts`]), and no clock: a wait at the device's gate, for the
//! rate or for a routed path is no sign of a slow device.
//!
//! **What changes the number.** Any answer raises it, to as many attempts as
//! that took. Only a poll that was answered throughout, the check reads in
//! it included, lowers it, to the most that any of its requests took. A
//! quick answer to a probe, a start, a point asked alone or the test of a
//! size doesn't: a gateway may answer for itself, or for one of its objects,
//! at once, and need longer for the others. So the number stays while
//! nothing is polled or checked; the extra asks take longer then, and find
//! no less.

use std::future::Future;
use std::num::NonZeroU8;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use bacnet_client::host::with_attempts;
use bacnet_types::error::Error;
use tokio::time::Instant;

use super::{failed_locally, unreachable};

/// How often a request is sent before it counts as unanswered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Attempts {
    /// So often at most, and no more often than the client's settings allow.
    Most(NonZeroU8),
    /// As often as those allow. Behind a router a hub's request has several
    /// turns for them ([`in_turns`](super::contact::in_turns)).
    Budget,
    /// The same, and so often in each of those turns at least: what it asks
    /// for was heard only then.
    Turns(NonZeroU8),
    /// As often as those allow, in one turn.
    InOne,
    /// As often as there is time for, as it goes: it may have waited for its
    /// turn for long.
    Before(Before),
}

/// So many attempts that the last ends one APDU timeout after `next` at the
/// latest, but `least` in any case and no more than `most`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Before {
    pub(crate) next: Instant,
    pub(crate) timeout: Duration,
    pub(crate) least: NonZeroU8,
    pub(crate) most: NonZeroU8,
}

impl Attempts {
    /// The number for a request that goes now; `None` for as many as the
    /// client's settings allow.
    fn now(self) -> Option<NonZeroU8> {
        let before = match self {
            Self::Budget | Self::Turns(_) | Self::InOne => return None,
            Self::Most(most) => return Some(most),
            Self::Before(before) => before,
        };
        let left = before.next.saturating_duration_since(Instant::now());
        let whole = left.as_nanos() / before.timeout.as_nanos().max(1);
        let whole = u8::try_from(whole).unwrap_or(u8::MAX);
        let fit = NonZeroU8::MIN.saturating_add(whole);
        Some(fit.min(before.most).max(before.least))
    }

    /// The most it may come to, of `budget` that the client's settings
    /// allow.
    pub(crate) fn most(self, budget: NonZeroU8) -> NonZeroU8 {
        match self {
            Self::Budget | Self::Turns(_) | Self::InOne => budget,
            Self::Most(most) => most.min(budget),
            Self::Before(before) => before.most.max(before.least).min(budget),
        }
    }
}

tokio::task_local! {
    /// How the requests of the running code are sent.
    static SENDING: (Tries, Attempts);
}

/// How the requests of the running code are sent, if anything says so:
/// what counts them, and how often each is.
pub(crate) fn sending() -> Option<(Tries, Attempts)> {
    SENDING.try_with(Clone::clone).ok()
}

/// How often one device's requests have to be sent, as its answers showed.
/// Its clones share that; one request goes at a time.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tries {
    /// How often a request it answers may have to be sent again.
    needed: Arc<AtomicU8>,
    /// For requests that count only with a proof of the device (#3234): how
    /// often those answered since the last one had to be. Another device may
    /// have answered them.
    unproven: Option<Arc<AtomicU8>>,
    /// How often the request that is out was.
    resent: Arc<AtomicU8>,
}

impl Tries {
    /// Of a device whose requests need so many `attempts`.
    #[cfg(test)]
    pub(crate) fn needing(attempts: u8) -> Self {
        let tries = Self::default();
        tries.needed.store(attempts - 1, Ordering::Relaxed);
        tries
    }

    /// As many attempts as the device's requests need.
    pub(crate) fn needed(&self) -> NonZeroU8 {
        let unproven = self.unproven.as_deref().unwrap_or(&self.needed);
        let known = [&*self.needed, unproven].map(|known| known.load(Ordering::Relaxed));
        NonZeroU8::MIN.saturating_add(known[0].max(known[1]))
    }

    /// The same, for requests that count only with a proof of the device:
    /// what their answers teach waits for one ([`proved`](Self::proved)).
    pub(crate) fn proving(&self) -> Self {
        Self {
            unproven: Some(Arc::default()),
            ..self.clone()
        }
    }

    /// The device answered with its proof, which `held` or didn't: what the
    /// answers since the last one taught counts from here, or never does.
    pub(crate) fn proved(&self, held: bool) {
        let unproven = self.unproven.as_ref();
        let resent = unproven.map_or(0, |unproven| unproven.swap(0, Ordering::Relaxed));
        if held {
            self.needed.fetch_max(resent, Ordering::Relaxed);
        }
    }

    /// Whether the request that is out, or the last one that was, was sent
    /// again.
    pub(crate) fn sent_again(&self) -> bool {
        self.resent.load(Ordering::Relaxed) > 0
    }

    /// Poll `requests`, each of which has its turn and is sent with
    /// `attempts` ([`sending`]).
    pub(crate) fn within<F: Future>(
        &self,
        attempts: Attempts,
        requests: F,
    ) -> impl Future<Output = F::Output> + use<F> {
        SENDING.scope((self.clone(), attempts), requests)
    }

    /// Poll `request`, which goes now, sent with `attempts`, as many as those
    /// are now, and count them.
    pub(crate) fn count<F: Future>(
        &self,
        attempts: Attempts,
        request: F,
    ) -> impl Future<Output = F::Output> {
        with_attempts(attempts.now(), &self.resent, request)
    }

    /// Send `request` with `attempts`, and remember how often it was sent if
    /// the device answers and that is more than was known. Of several
    /// requests in one, that is the last that was sent again.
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
            let known = self.unproven.as_ref().unwrap_or(&self.needed);
            known.fetch_max(resent, Ordering::Relaxed);
        }
        sent
    }

    /// A test's request that is out was sent again so often.
    #[cfg(test)]
    pub(crate) fn sent_again_for_test(&self, resent: u8) {
        self.resent.store(resent, Ordering::Relaxed);
    }

    /// What the requests of one poll of the same device teach, for
    /// [`learn`](Self::learn).
    pub(crate) fn of_a_poll(&self) -> Self {
        Self {
            needed: Arc::default(),
            unproven: self.unproven.as_ref().map(|_| Arc::default()),
            resent: Arc::clone(&self.resent),
        }
    }

    /// A poll taught `poll`: the most any of its requests needed, which is
    /// what the device needs if it was `answered` throughout, and at least
    /// that otherwise. What waits for a proof still, waits on.
    pub(crate) fn learn(&self, poll: &Self, answered: bool) {
        if let (Some(waits), Some(more)) = (&self.unproven, &poll.unproven) {
            waits.fetch_max(more.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        let resent = poll.needed.load(Ordering::Relaxed);
        if answered {
            self.needed.store(resent, Ordering::Relaxed);
        } else {
            self.needed.fetch_max(resent, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
#[path = "tries_tests.rs"]
mod tests;
