//! Tokio's clock, as the stack's crates read it (#2925): [`now`] for the
//! windows they keep in std instants, and [`tokio_clock`] for the portable
//! cores' timeline, which the hosted MS/TP and B/IP nodes and
//! bacnet-network's router run on.
//!
//! Both read `tokio::time::Instant`. Only tokio's `test-util` feature can
//! pause that clock, so a build without it reads the system's monotonic
//! clock, with or without a runtime; under
//! `#[tokio::test(start_paused = true)]` they read the paused clock, and a
//! test steps every window and deadline with `tokio::time::advance`.
//!
//! The stack's crates and an application share it (#2929): an application
//! that keeps its own windows beside the stack's, or drives a portable core
//! on Tokio, reads the same clock here, so a paused-time test moves its
//! windows and the stack's together.

use bacnet_time::HostClock;

/// Now, on Tokio's clock, as a std instant.
///
/// A window that stores or compares instants takes every one of them from
/// here, never from `std::time::Instant::now()`: under a paused clock the
/// two differ, and a window measured between them would be wrong.
#[inline]
pub fn now() -> std::time::Instant {
    tokio::time::Instant::now().into_std()
}

/// Tokio's time on the cores' timeline, from now: its zero is this call.
///
/// It reads [`now`], so paused-time tests drive the cores' deadlines with
/// `tokio::time::advance`, and a timer set at the host instant of a
/// deadline fires on the same clock.
pub fn tokio_clock() -> HostClock {
    HostClock::new(now()).reading(now)
}

/// Tokio's time on the cores' timeline with this call at the timeline's
/// middle, so instants before it map exactly too.
///
/// The B/IPv6 resolver runs on it: its tests on real sockets move the times
/// the neighbour state recorded minutes into the past, which a timeline
/// that starts at zero now has no room for.
#[cfg(feature = "ipv6")]
pub(crate) fn tokio_clock_centred() -> HostClock {
    HostClock::centred(now()).reading(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bacnet_time::Instant;

    /// Paused time moves the clock, and a core deadline maps to a Tokio
    /// instant and back exactly, so a timer set there never wakes early.
    #[tokio::test(start_paused = true)]
    async fn the_clock_follows_paused_time_and_round_trips() {
        let clock = tokio_clock();
        assert_eq!(clock.now(), Instant::ZERO);
        tokio::time::advance(std::time::Duration::from_nanos(2_500)).await;
        let now = clock.now();
        assert_eq!(now, Instant::from_nanos(2_500));
        assert_eq!(
            clock.to_std(now).map(tokio::time::Instant::from_std),
            Some(tokio::time::Instant::now())
        );
        let deadline = Instant::from_nanos(10_001);
        let wake = clock.to_std(deadline).unwrap();
        assert_eq!(clock.instant(wake), deadline);
    }
}
