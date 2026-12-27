//! What a caller of `together` gives and may get back (#3231):
//! [`TogetherOptions`] and [`TogetherError`].

use std::fmt;
use std::time::Duration;

use bacnet_types::error::{Error, Refusal};

/// How [`Device::together`](crate::Device::together) holds its device.
///
/// ```
/// use std::time::Duration;
///
/// use bacnet_ops::limits::TogetherOptions;
///
/// // Four times what one request may take with its retries.
/// assert_eq!(TogetherOptions::default().longest, None);
/// let short = TogetherOptions::new().with_longest(Duration::from_secs(5));
/// assert_eq!(short.longest, Some(Duration::from_secs(5)));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TogetherOptions {
    /// The longest the device is held, from when it is free for the first
    /// request; none begins after it. `None`, the default, is four times the
    /// client's APDU timeout with its retries: a read, a write and a read
    /// back that each take as long as they may, and one more.
    pub longest: Option<Duration>,
}

impl TogetherOptions {
    /// The default time.
    pub fn new() -> Self {
        Self::default()
    }

    /// The same options, holding the device for `longest` at most.
    pub fn with_longest(mut self, longest: Duration) -> Self {
        self.longest = Some(longest);
        self
    }
}

/// Why a request inside [`Device::together`](crate::Device::together) or
/// [`RequestLimits::together`](super::RequestLimits::together) wasn't
/// sent. It is this client's own doing: nothing left, for a write too, and
/// it says nothing of whether the device answers. Outside such a call no
/// request fails with it.
///
/// A [`Device`](crate::Device) or [`Client`](crate::Client) call fails with
/// it as [`OpsError::Together`](crate::OpsError::Together). The calls that
/// report the low-level client's [`Error`] carry it as an
/// [`Error::LimitReached`], which [`of`](Self::of) tells from others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TogetherError {
    /// The requests kept together have held their device for the longest
    /// time they may ([`TogetherOptions::longest`]), so no more of them
    /// begin.
    TimeOver,
    /// The request was for another device, which other requests kept
    /// together hold or wait for. Waiting there could leave the two calls
    /// waiting for each other.
    GateHeld,
}

impl TogetherError {
    const ALL: [Self; 2] = [Self::TimeOver, Self::GateHeld];

    /// The one `error` carries, if it does.
    pub fn of(error: &Error) -> Option<Self> {
        let Error::LimitReached(refusal) = error else {
            return None;
        };
        Self::ALL
            .into_iter()
            .find(|one| *refusal == Refusal::new(one.text()))
    }

    const fn text(self) -> &'static str {
        match self {
            Self::TimeOver => {
                "not sent: the requests kept together have held their device for the longest \
                 time allowed"
            }
            Self::GateHeld => {
                "not sent: other requests kept together hold this device, and requests kept \
                 together don't wait for another device's"
            }
        }
    }
}

impl fmt::Display for TogetherError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text())
    }
}

impl std::error::Error for TogetherError {}

impl From<TogetherError> for Error {
    /// [`Error::LimitReached`], with the same text.
    fn from(error: TogetherError) -> Self {
        Self::limit_reached(error.text())
    }
}
