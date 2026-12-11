//! The workspace's test timing helpers (#2917): one deadline for a step
//! that must finish, and the waits for a condition.
//!
//! Tests take these rather than writing their own `bounded`, `until`,
//! `eventually` or `wait_for`. Each helper records where it was called
//! (`#[track_caller]`), so a failure names the test line that waited, and
//! says what it waited for and for how long.
//!
//! | Helper | Bounded on | Between checks | For |
//! |---|---|---|---|
//! | [`bounded`], [`bounded_for`] | Tokio's clock | (one future) | a step that must finish: a receive, a join, a start |
//! | [`wait_until`], [`wait_until_for`] | Tokio's clock | sleeps 1 ms on it | a condition that may come after a timer, or one that real sockets on a real clock reach |
//! | [`spin_until`], [`spin_until_for`] | the wall clock, and 10,000 checks | yields | a condition other tasks reach with no timer, while a paused clock stays still |
//! | [`poll_io`], [`poll_io_for`] | the wall clock, and 10,000 polls | yields | a step on real sockets under a paused clock, which stays still |
//!
//! Each takes [`DEADLINE`]; its `_for` form takes a deadline of the test's
//! own.
//!
//! # Which clock
//!
//! A paused Tokio clock (`#[tokio::test(start_paused = true)]`) moves only
//! when every task is idle, and then jumps to the next timer. A deadline on
//! it therefore costs no real time: a step that is stuck fails at once, and
//! one that a timer ends waits no longer than that timer. [`wait_until`]
//! sleeps on it, so under a paused clock it moves time on a millisecond at
//! a time, and the timers due by then fire; on a real clock it polls every
//! millisecond.
//!
//! A paused clock also jumps while a task waits for a real socket, since
//! nothing the clock knows of is ready: a Tokio deadline then fires though
//! the socket was about to answer. [`poll_io`] and [`spin_until`] keep a
//! task ready (they yield between polls), so the clock stays where the test
//! put it, and bound the wait on the wall clock instead, failing only once
//! it has also polled 10,000 times, so a runner the host stalls doesn't
//! fail a test that would pass. Use them, too, when a test checks that a
//! deadline has *not* fired yet.
//!
//! # Which deadline
//!
//! A deadline only matters once a step is stuck, so [`DEADLINE`] is long:
//! a slow runner doesn't fail a test that would pass. But a timer in the
//! code under test can end a stuck step for it. A retransmission sends the
//! frame a test waits for, a handshake budget closes the socket a test
//! waits to see closed, a heartbeat timeout ends the link a test waits to
//! see ended: a regression that drops the event under test then passes, a
//! little late, through the timer. So a wait's deadline must be shorter
//! than any timer in the code under test that could produce what it waits
//! for, or the test must push that timer past the deadline.
//!
//! Prefer pushing the timer out, through the fixture's settings: the test
//! then proves the event, not the bound. Where the test needs the timer,
//! pass a deadline under it to the `_for` form, as a constant named for
//! that timer. Under a paused clock [`spin_until`] and [`poll_io`] hold
//! time still, so no timer fires inside them.
//!
//! # What not to add
//!
//! - Another deadline constant here. A test that needs a longer deadline,
//!   or one under a timer, passes its own to a `_for` form, named for why.
//! - A negative check. A test that proves something does *not* happen
//!   within a time keeps its own `tokio::time::timeout` and asserts the
//!   `Err`: that bound is part of what it tests, and these helpers panic.
//! - A variant per predicate shape. A predicate is an async closure: a
//!   plain check is `async || flag.load(SeqCst)`, and a check that takes a
//!   lock awaits it inside. What a wait waits for is any `Display`: a
//!   string, or `std::fmt::from_fn` to show the state it saw when it failed.
//! - A retry, or a longer deadline to quiet a flaky test. A test that only
//!   sometimes fails has a race in it: find the two things that race and
//!   order them.
//! - One fixture's wait (for a channel's next matching message, a count on
//!   a log). Keep it in that test's module, built on these.
//! - A dependency on a bacnet crate. Every crate's tests may take this one,
//!   so it depends on Tokio alone.
#![forbid(unsafe_code)]

use std::fmt::Display;
use std::future::{Future, IntoFuture, poll_fn};
use std::panic::Location;
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

#[cfg(test)]
mod tests;

/// How long a step or a wait may take before the test fails: on Tokio's
/// clock for [`bounded`] and [`wait_until`], on the wall clock for
/// [`spin_until`] and [`poll_io`]. Shorter than this only under a timer
/// that could stand in for the event (see the crate docs).
pub const DEADLINE: Duration = Duration::from_secs(10);

/// The fewest polls [`spin_until`] and [`poll_io`] give before they fail,
/// whatever the wall clock says: a runner the host stalls for the whole
/// deadline has not used them up, so it does not fail a test that would
/// have passed.
const ROUNDS: usize = 10_000;

/// What [`wait_until`] sleeps on Tokio's clock between checks.
const STEP: Duration = Duration::from_millis(1);

/// `future`'s output, or a panic naming the caller if it takes longer than
/// [`DEADLINE`] on Tokio's clock.
#[track_caller]
pub fn bounded<F: IntoFuture>(future: F) -> impl Future<Output = F::Output> {
    bounded_for(DEADLINE, future)
}

/// [`bounded`] with the test's own `deadline`: longer for a step that needs
/// it, or under a timer that could end the step (see the crate docs).
#[track_caller]
pub fn bounded_for<F: IntoFuture>(
    deadline: Duration,
    future: F,
) -> impl Future<Output = F::Output> {
    let caller = Location::caller();
    async move {
        match tokio::time::timeout(deadline, future).await {
            Ok(output) => output,
            Err(_) => panic!("{caller}: the step awaited here did not finish within {deadline:?}"),
        }
    }
}

/// Wait until `predicate` holds, sleeping 1 ms on Tokio's clock between
/// checks; panic naming the caller and `what` after [`DEADLINE`] on it.
///
/// Under a paused clock each sleep moves time on, so a condition that comes
/// after a timer (a retry, an expiry) is reached; on a real clock this polls
/// every millisecond.
#[track_caller]
pub fn wait_until(
    what: impl Display,
    predicate: impl AsyncFnMut() -> bool,
) -> impl Future<Output = ()> {
    wait_until_for(DEADLINE, what, predicate)
}

/// [`wait_until`] with the test's own `deadline` on Tokio's clock.
#[track_caller]
pub fn wait_until_for(
    deadline: Duration,
    what: impl Display,
    mut predicate: impl AsyncFnMut() -> bool,
) -> impl Future<Output = ()> {
    let caller = Location::caller();
    async move {
        let waited = async {
            while !predicate().await {
                tokio::time::sleep(STEP).await;
            }
        };
        if tokio::time::timeout(deadline, waited).await.is_err() {
            panic!("{caller}: still waiting, after {deadline:?}, for {what}");
        }
    }
}

/// Wait until `predicate` holds, yielding to the other tasks between
/// checks, so a paused clock does not move; panic naming the caller and
/// `what` after [`DEADLINE`] of the wall clock and at least 10,000 checks.
///
/// For a condition only other tasks have to reach, with no timer between:
/// a counter a spawned task bumps, a connection a listener accepts on a
/// real socket under a paused clock.
#[track_caller]
pub fn spin_until(
    what: impl Display,
    predicate: impl AsyncFnMut() -> bool,
) -> impl Future<Output = ()> {
    spin_until_for(DEADLINE, what, predicate)
}

/// [`spin_until`] with the test's own `deadline` on the wall clock.
#[track_caller]
pub fn spin_until_for(
    deadline: Duration,
    what: impl Display,
    mut predicate: impl AsyncFnMut() -> bool,
) -> impl Future<Output = ()> {
    held(deadline, Location::caller(), what, async move {
        while !predicate().await {
            tokio::task::yield_now().await;
        }
    })
}

/// `future`'s output, polled with a yield between polls so a paused clock
/// does not move while it waits on real I/O; panic naming the caller after
/// [`DEADLINE`] of the wall clock and at least 10,000 polls.
#[track_caller]
pub fn poll_io<F: IntoFuture>(future: F) -> impl Future<Output = F::Output> {
    poll_io_for(DEADLINE, future)
}

/// [`poll_io`] with the test's own `deadline` on the wall clock.
#[track_caller]
pub fn poll_io_for<F: IntoFuture>(
    deadline: Duration,
    future: F,
) -> impl Future<Output = F::Output> {
    held(
        deadline,
        Location::caller(),
        "the step awaited here to finish",
        future,
    )
}

/// `future`'s output, polled once per scheduler pass, with a yield between
/// polls so the task stays ready and a paused clock never auto-advances;
/// a panic once `deadline` of the wall clock has passed and [`ROUNDS`]
/// polls have been made.
async fn held<F: IntoFuture>(
    deadline: Duration,
    caller: &Location<'_>,
    what: impl Display,
    future: F,
) -> F::Output {
    let mut future = pin!(future.into_future());
    let started = std::time::Instant::now();
    let mut rounds = 0_usize;
    loop {
        if let Poll::Ready(output) = poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx))).await {
            return output;
        }
        rounds += 1;
        if rounds >= ROUNDS && started.elapsed() >= deadline {
            panic!(
                "{caller}: still waiting, after {deadline:?} of the wall clock, for {what} \
                 (a paused clock held still)"
            );
        }
        tokio::task::yield_now().await;
    }
}
