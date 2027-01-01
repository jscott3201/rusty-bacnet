//! [`RequestSettings`]: how a requester waits (#2928).
//!
//! One value holds the four timers a requester needs (the APDU timeout, the
//! retry count, the segment timeout and the pacing interval), as
//! [`Duration`]s, with one [`validate`](RequestSettings::validate). A
//! client, a node and a session each embed it where they kept fields named
//! in milliseconds.

use core::time::Duration;

use crate::error::{Error, Refusal};

/// How a requester waits: one value for a client, a node, or a server's
/// own requests.
///
/// The defaults are the suggested APDU_Timeout and Number_Of_APDU_Retries
/// of Clauses 12.11.28 and 12.11.29: 6 s and 3 retries, with no pacing.
///
/// ```
/// use core::time::Duration;
/// use bacnet_types::request_settings::RequestSettings;
///
/// let requests = RequestSettings::new()
///     .with_apdu_timeout(Duration::from_secs(3))
///     .with_apdu_retries(1);
/// assert_eq!(requests.apdu_timeout(), Duration::from_secs(3));
/// // A segment timeout that was not set follows the APDU timeout.
/// assert_eq!(requests.segment_timeout(), Duration::from_secs(3));
/// assert!(requests.validate().is_ok());
/// assert!(requests.with_apdu_timeout(Duration::ZERO).validate().is_err());
/// ```
#[must_use = "request settings do nothing until a client, a node or a session is given them"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestSettings {
    apdu_timeout: Duration,
    apdu_retries: u8,
    /// `None`: not set. What that means is this type's to say.
    segment_timeout: Option<Duration>,
    min_request_interval: Duration,
}

/// The longest timeout a Device can state: its two timeout properties are
/// unsigned 32-bit counts of milliseconds.
const LONGEST_TIMEOUT: Duration = Duration::from_millis(u32::MAX as u64);

impl RequestSettings {
    /// The longest pacing interval: an hour.
    pub const MAX_MIN_REQUEST_INTERVAL: Duration = Duration::from_secs(3600);

    /// The defaults: 6 s, 3 retries, no pacing.
    pub const fn new() -> Self {
        Self {
            apdu_timeout: Duration::from_secs(6),
            apdu_retries: 3,
            segment_timeout: None,
            min_request_interval: Duration::ZERO,
        }
    }

    /// How long one attempt of a confirmed request waits for its answer:
    /// 1 ms to `u32::MAX` ms, in whole milliseconds.
    pub const fn with_apdu_timeout(mut self, timeout: Duration) -> Self {
        self.apdu_timeout = timeout;
        self
    }

    /// How many times a confirmed request is sent again after a timeout.
    pub const fn with_apdu_retries(mut self, retries: u8) -> Self {
        self.apdu_retries = retries;
        self
    }

    /// How long a segmented exchange waits for the next segment or its
    /// acknowledgement: 1 ms to `u32::MAX` ms, in whole milliseconds. One
    /// that is not set follows the APDU timeout.
    pub const fn with_segment_timeout(mut self, timeout: Duration) -> Self {
        self.segment_timeout = Some(timeout);
        self
    }

    /// The segment timeout not set again, so it follows the APDU timeout.
    /// For a node, whose identity may state none (#2928):
    /// [`host::without_segment_timeout`](crate::host::without_segment_timeout).
    pub(crate) const fn without_segment_timeout(mut self) -> Self {
        self.segment_timeout = None;
        self
    }

    /// The least time between two confirmed requests to one device, at most
    /// [`MAX_MIN_REQUEST_INTERVAL`](Self::MAX_MIN_REQUEST_INTERVAL). Zero,
    /// the default, is no pacing.
    pub const fn with_min_request_interval(mut self, interval: Duration) -> Self {
        self.min_request_interval = interval;
        self
    }

    /// The APDU timeout.
    pub const fn apdu_timeout(&self) -> Duration {
        self.apdu_timeout
    }

    /// The retry count.
    pub const fn apdu_retries(&self) -> u8 {
        self.apdu_retries
    }

    /// The segment timeout in force: the one set, or the APDU timeout.
    pub const fn segment_timeout(&self) -> Duration {
        match self.segment_timeout {
            Some(timeout) => timeout,
            None => self.apdu_timeout,
        }
    }

    /// Whether a segment timeout was set. For a node, whose identity also
    /// states one, until one holder remains (#2928):
    /// [`host::segment_timeout_is_set`](crate::host::segment_timeout_is_set).
    pub(crate) const fn segment_timeout_is_set(&self) -> bool {
        self.segment_timeout.is_some()
    }

    /// The pacing interval; zero is no pacing.
    pub const fn min_request_interval(&self) -> Duration {
        self.min_request_interval
    }

    /// Every check, in one place.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] for an APDU timeout, or a segment timeout
    /// that was set, that is zero, more than `u32::MAX` ms or not a whole
    /// number of milliseconds, and for a pacing interval of more than an
    /// hour.
    pub fn validate(&self) -> Result<(), Error> {
        check_timeout(self.apdu_timeout, &APDU_TIMEOUT)?;
        if let Some(timeout) = self.segment_timeout {
            check_timeout(timeout, &SEGMENT_TIMEOUT)?;
        }
        if self.min_request_interval > Self::MAX_MIN_REQUEST_INTERVAL {
            return Err(interval_refused(self.min_request_interval));
        }
        Ok(())
    }
}

impl Default for RequestSettings {
    fn default() -> Self {
        Self::new()
    }
}

/// The two messages one timeout can be refused with. They name the setting
/// in words, never a setter, so they read correctly in any front end.
struct TimeoutText {
    range: &'static str,
    fraction: &'static str,
}

const APDU_TIMEOUT: TimeoutText = TimeoutText {
    range: "APDU timeout {} ms: must be 1 ms to {} ms",
    fraction: "APDU timeout: must be a whole number of milliseconds",
};

const SEGMENT_TIMEOUT: TimeoutText = TimeoutText {
    range: "APDU segment timeout {} ms: must be 1 ms to {} ms",
    fraction: "APDU segment timeout: must be a whole number of milliseconds",
};

fn check_timeout(timeout: Duration, text: &TimeoutText) -> Result<(), Error> {
    // Refused, not rounded: what a Device states must be what it does.
    // Checked first, so the range's refusal only ever prints a whole count.
    if !is_whole_ms(timeout) {
        return Err(refused_label(text.fraction));
    }
    if timeout.is_zero() || timeout > LONGEST_TIMEOUT {
        return Err(refused(text.range, timeout, LONGEST_TIMEOUT));
    }
    Ok(())
}

const fn is_whole_ms(time: Duration) -> bool {
    time.subsec_nanos().is_multiple_of(1_000_000)
}

/// A pacing interval over the hour. Pacing may be any fraction of a
/// millisecond, and a count cut short could read as the limit itself, so
/// only a whole count is printed.
#[cold]
#[inline(never)]
fn interval_refused(interval: Duration) -> Error {
    if is_whole_ms(interval) {
        refused(
            "minimum request interval {} ms: must be at most {} ms",
            interval,
            RequestSettings::MAX_MIN_REQUEST_INTERVAL,
        )
    } else {
        Error::InvalidConfig(
            Refusal::new("minimum request interval: must be at most {} ms")
                .with_value(whole_ms(RequestSettings::MAX_MIN_REQUEST_INTERVAL)),
        )
    }
}

/// Whole milliseconds of `time`, without 64-bit division; a time too long
/// for the count is its largest value.
const fn whole_ms(time: Duration) -> u64 {
    time.as_secs()
        .saturating_mul(1000)
        .saturating_add(time.subsec_millis() as u64)
}

// Built out of line: `validate` runs on start paths that sit near request
// code, where an error built inline can stop a small function inlining
// (#2817).
#[cold]
#[inline(never)]
fn refused(label: &'static str, got: Duration, limit: Duration) -> Error {
    Error::InvalidConfig(Refusal::new(label).with_values(whole_ms(got), whole_ms(limit)))
}

#[cold]
#[inline(never)]
fn refused_label(label: &'static str) -> Error {
    Error::InvalidConfig(Refusal::new(label))
}

#[cfg(test)]
mod tests;
