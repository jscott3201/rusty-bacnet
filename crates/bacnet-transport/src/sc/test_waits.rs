//! Waits for SC tests on tokio's paused clock (#1547, #1549).
//!
//! A paused clock moves only when every task is idle, and then straight to
//! the next timer, so a wait that needs a transport timer to fire is written
//! against tokio's clock (a `timeout`, or a poll that sleeps) and steps in
//! virtual time. A wait for progress that needs no timer spins on
//! [`until`] instead: yielding never idles the runtime, so a time bound
//! on tokio's clock could never end such a spin there.

use std::future::Future;

/// [`bacnet_test_support::spin_until`] for the SC tests' checks that build a
/// future: yield until `done` resolves true, holding a paused clock still.
/// A failure names the test line that waited and `what`, after the wall
/// clock's deadline and a floor of polls a stalled runner can't use up.
#[track_caller]
pub(super) fn until<F: Future<Output = bool>>(
    what: &str,
    mut done: impl FnMut() -> F,
) -> impl Future<Output = ()> {
    bacnet_test_support::spin_until(what, async move || done().await)
}
