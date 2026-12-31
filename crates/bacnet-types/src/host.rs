//! What the workspace's own crates that host the stack use of this one
//! (#2929, #3189): `bacnet-objects` keeps a durable log's files by the rules
//! [`durable`](crate::durable) keeps its own by, and `bacnet-endpoint`
//! settles which segment timeout a node's client waits.
//!
//! **Not a supported API.** Everything here is outside this crate's semver
//! promise: it changes with the crates that use it, in any release.
//! Applications publish a file with `durable`, and set how a requester waits
//! with [`RequestSettings`]'s own methods.
//!
//! - `lock_unsupported`, `link_unsupported` and `open_as_itself` (feature
//!   `std`): what a failed lock or hard link says about the filesystem, and
//!   an open that never goes through a link.
//! - [`segment_timeout_is_set`] and [`without_segment_timeout`]: the node's
//!   rule for its two holders of a segment timeout, its identity and its
//!   request settings. Both functions go when #2928 leaves one holder.

#[cfg(feature = "std")]
pub use crate::durable::file_rules::{link_unsupported, lock_unsupported, open_as_itself};
use crate::request_settings::RequestSettings;

/// Whether `requests` had a segment timeout set, rather than following its
/// APDU timeout: a node refuses one that differs from its identity's. It
/// goes with the second holder (#2928).
pub const fn segment_timeout_is_set(requests: &RequestSettings) -> bool {
    requests.segment_timeout_is_set()
}

/// `requests` with no segment timeout set, so that it follows the APDU
/// timeout: for the client of a node whose identity doesn't segment. It
/// goes with the second holder (#2928).
pub const fn without_segment_timeout(requests: RequestSettings) -> RequestSettings {
    requests.without_segment_timeout()
}
