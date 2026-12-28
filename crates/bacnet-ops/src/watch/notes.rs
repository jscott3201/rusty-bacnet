//! What the note of a polled point says by its reason ([`Why`]). While such
//! a point is unreachable or failed, its note says what the device did last;
//! read again it has this one, which belongs to its reason.

use super::Why;
use crate::device::DeviceAddress;

/// Why a point is polled whose device refused the COV service itself for
/// an earlier point.
pub(super) const REFUSED_BEFORE: &str =
    "the device refused this COV service before; not asked again";

impl Why {
    /// The note of a point polled for this reason, its device at `at`;
    /// `None` if no point is polled for it.
    pub(super) fn note(&self, at: &DeviceAddress) -> Option<String> {
        Some(match self {
            Self::Refused(error) => format!("COV refused: {error}"),
            Self::PollOnly => "polled: the watch's settings poll every point".to_string(),
            Self::NoAnswer(error) => {
                format!("no answer to the first read or the subscription: {error}")
            }
            Self::Full(error) => format!("COV table full: {error}"),
            Self::Lapsed(Some(error)) => format!("COV renewal failed: {error}"),
            Self::Lapsed(None) => "COV renewal stopped".to_string(),
            Self::ForeignSender { sender } => format!(
                "its notifications name device {sender}, which can't be told from another \
                 device at {at}; polled instead"
            ),
            Self::Capped => "polled: the device's subscriptions are capped, and points ranked \
                             ahead of this one hold them"
                .to_string(),
            Self::IncrementRefused(error) => {
                format!("COV with the point's own increment refused: {error}")
            }
            Self::Silent => "a check read found a change the subscription didn't notify; polled \
                             until it is subscribed again"
                .to_string(),
            Self::Unanswered
            | Self::Missing
            | Self::Moved { .. }
            | Self::Replaced { .. }
            | Self::Unconfirmed => return None,
        })
    }
}
