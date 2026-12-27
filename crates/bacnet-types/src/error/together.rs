//! [`TogetherError`]: a request a client held back from the ones it keeps
//! together (#3231).

/// Why a request was held back, with nothing of it sent, from the ones its
/// caller keeps together at one device ([`Error::Together`]): in
/// `bacnet-ops`, inside `Device::together` or `RequestLimits::together`,
/// outside of which no request fails so.
///
/// It is this side's own doing, for a write too, and says nothing of
/// whether the device answers. It speaks of the one request that was
/// refused: in a call that sends several, an earlier one may have gone.
///
/// [`Error::Together`]: super::Error::Together
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum TogetherError {
    /// The requests kept together have held their device for the longest
    /// time they may, so no more of them begin.
    #[error("not sent: the requests kept together are past their longest time")]
    TimeOver,
    /// The request was for another device, which other requests kept
    /// together hold or wait for. Waiting there could leave the two calls
    /// waiting for each other.
    #[error("not sent: other requests kept together hold this device")]
    GateHeld,
}
