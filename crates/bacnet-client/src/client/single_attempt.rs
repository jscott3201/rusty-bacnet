//! A request sent once (#3188): inside [`scope`], a confirmed request whose
//! timer runs out ends there, as a timeout, whatever retries the client
//! allows. `bacnet-ops`'s watch hub asks so when it only wants to know
//! whether a device, or one of its objects, answers.
//!
//! Only the resend is left out. The timer starts once the frame is out, as
//! for every request, so a wait for the pacing or for a routed path isn't
//! part of it; the request ends as any does, its transaction closed and a
//! busy router named; and an answer that has begun to come in segments runs
//! under the segment timer to its end. A request that goes out in segments
//! ends when a window of them gets no acknowledgement in one segment
//! timeout.
//!
//! The scope is looked at only when a timer runs out, so a request that is
//! answered in time pays nothing for it. A node with a source Audit
//! Reporter may run the request in a task of its own, which the scope is
//! carried into where the request is handed over.

use std::future::Future;

tokio::task_local! {
    /// Set around the requests that are sent once.
    static SINGLE: ();
}

/// Run `requests` with a single attempt each.
pub(crate) fn scope<F: Future>(requests: F) -> impl Future<Output = F::Output> {
    SINGLE.scope((), requests)
}

/// Whether the request this task is polling is sent once. Asked when a
/// timer has run out, and as a request is handed to its node.
#[inline(never)]
pub(super) fn is_set() -> bool {
    SINGLE.try_with(|()| ()).is_ok()
}

#[cfg(test)]
#[path = "single_attempt_tests.rs"]
mod tests;
