//! How often the scheduler asks a device which it is, for whatever others say
//! of its address.

use std::time::Duration;

use tokio::time::Instant;

/// The wait after the first ask of which device answers, which doubles at
/// each ask up to the subscription lifetime and stays there.
const ASK_AGAIN: Duration = Duration::from_secs(60);

/// When asks of which device answers may go: the first at once, the next
/// [`ASK_AGAIN`] after it, the wait doubling at each ask up to a cap (the
/// subscription lifetime) and staying there. A claim's asks keep one, and
/// so do the reads at an address the device is said to have moved to
/// (#2812).
#[derive(Debug, Default)]
pub(super) struct Pace {
    /// When the last ask went.
    asked: Option<Instant>,
    /// The wait after it.
    wait: Duration,
}

impl Pace {
    /// Whether an ask may go at `now`.
    pub(super) fn ready(&self, now: Instant) -> bool {
        self.asked.is_none_or(|at| now >= at + self.wait)
    }

    /// An ask goes at `now`, which sets the wait before the next.
    pub(super) fn spend(&mut self, now: Instant, cap: Duration) {
        let first = ASK_AGAIN.min(cap);
        self.wait = match self.asked {
            Some(_) => (self.wait * 2).clamp(first, cap),
            None => first,
        };
        self.asked = Some(now);
    }
}
