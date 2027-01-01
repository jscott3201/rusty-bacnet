//! How often a confirmed request is sent (#3188): inside [`scope`], a
//! request whose timer runs out for the last time the scope allows ends
//! there, as a timeout, whatever retries the client's settings leave. And
//! the scope says how often the requests in it were sent again, so its
//! caller learns what a device needed to answer. `bacnet-ops`'s watch hub
//! asks so when it wants to know whether a device, or one of its objects,
//! answers.
//!
//! Only the resend is left out. The timer starts once the frame is out, as
//! for every request, so a wait for the pacing or for a routed path isn't
//! part of it; the request ends as any does, its transaction closed and a
//! busy router named; and an answer that has begun to come in segments runs
//! under the segment timer to its end. A request that goes out in segments
//! ends when a window of them, sent as often as that, gets no
//! acknowledgement; a window sent again isn't counted.
//!
//! The scope is looked at only when a timer runs out, so a request that is
//! answered in time pays nothing for it. A node with a source Audit
//! Reporter may run the request in a task of its own, which the scope is
//! carried into where the request is handed over.

use std::future::Future;
use std::num::NonZeroU8;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

tokio::task_local! {
    /// Set around the requests a [`scope`] holds.
    static SCOPE: Scope;
}

/// What a [`scope`] says of its requests.
#[derive(Debug, Clone)]
pub(super) struct Scope {
    /// How often each is sent at most; the client's settings, if `None`.
    most: Option<NonZeroU8>,
    /// How often the last one sent again was.
    resent: Arc<AtomicU8>,
}

/// Run `requests`, each sent `most` times at most, and never more often than
/// the client's settings allow. `resent` is 0 from here, and then how often
/// the last of them that was sent again was.
pub(crate) fn scope<F: Future>(
    most: Option<NonZeroU8>,
    resent: &Arc<AtomicU8>,
    requests: F,
) -> impl Future<Output = F::Output> {
    resent.store(0, Ordering::Relaxed);
    let resent = Arc::clone(resent);
    SCOPE.scope(Scope { most, resent }, requests)
}

/// Whether the request this task is polling, sent again `resent` times, was
/// sent as often as its scope allows. Asked when a timer has run out.
#[inline(never)]
pub(super) fn spent(resent: u16) -> bool {
    let most = SCOPE.try_with(|scope| scope.most).ok().flatten();
    most.is_some_and(|most| resent + 1 >= u16::from(most.get()))
}

/// The request this task is polling is sent again, the `resent`th time.
#[inline(never)]
pub(super) fn again(resent: u16) {
    let resent = u8::try_from(resent).unwrap_or(u8::MAX);
    let _ = SCOPE.try_with(|scope| scope.resent.store(resent, Ordering::Relaxed));
}

/// The scope this task is polling a request in, if it is in one: for the
/// task the request is handed to.
#[inline(never)]
pub(super) fn current() -> Option<Scope> {
    SCOPE.try_with(Scope::clone).ok()
}

/// Run `request` in the `scope` it was handed over from.
pub(super) fn within<F: Future>(scope: Scope, request: F) -> impl Future<Output = F::Output> {
    SCOPE.scope(scope, request)
}

#[cfg(test)]
#[path = "attempts_tests.rs"]
mod tests;
