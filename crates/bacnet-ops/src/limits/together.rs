//! What a caller of `together` gives (#3231): [`TogetherOptions`]. What it
//! may get back is `bacnet-types`' [`TogetherError`](super::TogetherError).

use std::time::Duration;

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
    /// The longest the device is held, from when it is held and the first
    /// request has its place; none begins after it. The wait before that
    /// isn't counted. `None`, the default, is four times the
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
