//! By which time the dispatch loop judges the segmented requests that are
//! open, when it was held up itself (#3277).
//!
//! The loop waits for each Segment-ACK and Abort it sends, and for the stored
//! answer to a repeated LifeSafetyOperation. A link may hold such a send for
//! longer than a transfer may stay silent (it looks up an address, or
//! connects). What came meanwhile is in the loop's queue, without the time it
//! came at. Judged by the time now, a transfer whose next segment waits there
//! would end just before that segment is taken.
//!
//! # The rule
//!
//! - A turn begins when the loop has a frame, or when it sends the Aborts of
//!   transfers that ended. While a transfer is open, the loop notes that time.
//! - The frames in the queue as the turn ends came after it began, or were
//!   counted before. [`HeldTurns`] keeps the number of the new ones with that
//!   beginning. Those counted in an earlier turn keep the earlier one.
//! - Before each counted frame is taken, only what was due at its beginning
//!   ends. For any other frame, and once the counted ones are through, that is
//!   what is due now.
//!
//! # What that allows
//!
//! A segment that came too late, but while the loop was held, is taken all the
//! same. A transfer that falls due in a held turn stays until the frames
//! counted at that turn's end are through: longer by the hold, and by the
//! turns of those frames, of which there are at most as many as the queue has
//! places. A busy peer adds nothing to that. The frames that come after the
//! turn have a later beginning, by which the transfer was due, so it ends
//! before the first of them.
//!
//! # A table at its limit
//!
//! A transfer that stays past its time keeps its place, and the bytes it
//! saved. When a limit (transfers at once, or from one peer, or saved bytes)
//! would refuse a segment for that, the rule gives way: of the transfers that
//! are due by the time now, those the segment needs gone end first, with their
//! Aborts as always. The peer that sent the segment pays first: its own end
//! before those of others, and of each the longest due first. A segment that
//! waited for one of them, even one that came in time, then finds it ended.
//!
//! What the next section says of a first segment gives way too. When a peer has
//! used the invoke ID of such a transfer again, and that first segment is
//! further back in the queue, the old transfer's Abort goes out before the new
//! request is taken.
//!
//! # A first segment
//!
//! The loop can't tell whether a first segment that waited came before its
//! transfer was due or after. By the time now the transfer is over, so the
//! segment opens a new one, and the old one ends without an Abort. Joined to
//! the old transfer, it could mix two requests. A requester that only repeated
//! its first segment sends the others again after the acknowledgement.
//!
//! # Counted frames are taken without waiting
//!
//! The number counts NPDUs. Network messages are among them, and the queue
//! hands none of those out. [`Apdus::try_recv`] says how many it passed over,
//! and they go off the count with the frame it found: left on it, they would
//! lend their beginning to frames that came after the turn.
//!
//! With only network messages left, there is no frame to find. The loop's wait
//! for the next deadline is off while frames are counted, so if it waited for
//! one, no transfer would end until it came. `try_recv` doesn't wait: when it
//! finds none, none is left, and the loop goes back to waiting in a
//! `select!`.
//!
//! What the other branches of that `select!` wait for, meanwhile:
//!
//! - finished notifications are joined first, all of them before the next
//!   counted frame;
//! - finished requests are joined at the top of every turn, as always, so the
//!   idle tick, which only makes such a turn, isn't needed;
//! - closed ingress is met by the `select!` once the queue is drained, and the
//!   loop awaits finished requests only after that.
//!
//! # With no transfer open
//!
//! Nothing is noted and no clock is read: the loop has a wait of its own for
//! that, and the one with a transfer open is [`WhileOpen`]. What an earlier
//! transfer left here is dropped when the next one opens.

use std::collections::VecDeque;
use std::time::Instant;

#[cfg(doc)]
use super::{segmented_receive::WhileOpen, server_seat::Apdus};

/// The time now, for the dispatch loop's transfers.
pub(super) fn now() -> Instant {
    #[cfg(test)]
    CLOCK_READS.with(|reads| reads.set(reads.get() + 1));
    super::runtime_clock::now()
}

#[cfg(test)]
thread_local! {
    /// How often [`now`] was read on this thread: a test on a current-thread
    /// runtime sees the dispatch loop's reads.
    pub(super) static CLOCK_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Frames that were in the queue when a turn ended, and that turn's beginning.
struct Waiting {
    began: Instant,
    frames: usize,
}

/// The dispatch loop's notes on its own turns; see the [module docs](self).
/// They hold only while a transfer is open.
#[derive(Default)]
pub(super) struct HeldTurns {
    /// When the turn under way began.
    began: Option<Instant>,
    /// In the order the frames are taken. No entry is empty.
    waiting: VecDeque<Waiting>,
    /// The frames in `waiting`.
    counted: usize,
}

impl HeldTurns {
    /// Drop every note, as the first transfer opens.
    pub(super) fn clear(&mut self) {
        self.began = None;
        self.none_waiting();
    }

    /// A turn begins at `now`.
    pub(super) fn begin(&mut self, now: Instant) {
        self.began = Some(now);
    }

    /// The turn under way, if any, ends at `now`, with `queued` frames in the
    /// queue. If it took no time, none of them waited for it.
    pub(super) fn end(&mut self, queued: usize, now: Instant) {
        let Some(began) = self.began.take() else {
            return;
        };
        let frames = queued.saturating_sub(self.counted);
        if frames > 0 && now > began {
            self.waiting.push_back(Waiting { began, frames });
            self.counted += frames;
        }
    }

    /// The beginning that goes for the next frame, while any is counted.
    pub(super) fn next_began(&self) -> Option<Instant> {
        self.waiting.front().map(|waiting| waiting.began)
    }

    /// The next `taken` frames are gone, the last of them to be judged: the
    /// beginning that goes for it, if it was counted.
    pub(super) fn take(&mut self, mut taken: usize) -> Option<Instant> {
        if taken > self.counted {
            self.none_waiting();
            return None;
        }
        self.counted -= taken;
        while let Some(next) = self.waiting.front_mut() {
            let began = next.began;
            if taken < next.frames {
                next.frames -= taken;
                return Some(began);
            }
            taken -= next.frames;
            self.waiting.pop_front();
            if taken == 0 {
                return Some(began);
            }
        }
        None
    }

    /// The queue had none left.
    pub(super) fn none_waiting(&mut self) {
        self.waiting.clear();
        self.counted = 0;
    }
}
