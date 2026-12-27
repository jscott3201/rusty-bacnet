//! What a routed path remembers of the requests that ended on it (#3240).
//!
//! A router's refusal, a Reject-Message-To-Network, gives a reason and a
//! network but no invoke ID, so nothing in it says which request it is for.
//! One request at a time runs on a path, and the next goes out as soon as
//! it ended, whatever ended it. A refusal that comes then may be for a
//! frame of the earlier request. The path therefore remembers, for each
//! request that ended with a frame that may still draw a refusal, how large
//! its largest frame was and when it ended. Two rules use that:
//!
//! - A reason 4 (too long) is judged by size. Path limits fall with size,
//!   so one that comes while the request on the path has sent a frame at
//!   least as large as every remembered one ends that request, whichever
//!   frame it was for: this request's cannot pass either. Clause 19.4
//!   attributes a reason 4 on the same grounds. For a smaller request it is
//!   ignored and counted.
//! - Every other reason says nothing of size, so time decides, and the end
//!   of the earlier request says how much.
//!
//! *The window* is the APDU timeout times the attempts, from the request's
//! end: how long its frames are remembered. How a request can end, what the
//! path then remembers, and what a refusal in that time does to the next
//! request:
//!
//! | The request | Remembered | Reason 4 | Reasons 0, 1, 2, 5, 6, 7 and up |
//! | --- | --- | --- | --- |
//! | was answered by the device after one frame | nothing: that frame crossed the path | its own | its own |
//! | was answered after several (a retry, or segments) | its largest frame, for the window | by size | ignored for the window |
//! | timed out | its largest frame, for the window | by size | taken at once: its last frame had been out for an APDU timeout, longer than the client waits for anything |
//! | was dropped by its caller, cut off by a stop, or ended by DeviceCommunicationControl withholding its retry, with a frame out, one segment or many | its largest frame, for the window | by size | ignored for one APDU timeout |
//! | failed on a send, its first or a later one | its largest frame, the failed one included, for the window | by size | ignored for one APDU timeout |
//! | was refused after several frames, for reason 4 or another | its largest frame, for the window | by size | ignored for one APDU timeout |
//! | was refused after one frame, with no other to be remembered | nothing: the refusal was that frame's | its own | its own |
//! | was refused after one frame, while the refusal may have been for a remembered one | its frame, for the window: it may yet draw its own | by size | taken at once, so a router that refuses the network ends each request that follows |
//! | never sent a frame | nothing | its own | its own |
//!
//! "Its own" is as far as this list goes; [`super::rejects`] has the other
//! checks a refusal passes first, and no refusal is taken for a request of
//! 228 octets or fewer as too long. For the same reason a remembered frame
//! that small draws no reason 4, so it puts none in doubt.
//!
//! A segmented request can time out on its segment timer. When that is set
//! shorter than the APDU timeout, its last frame may not have been out for
//! as long as the third row says. Its end doesn't say which timer ran out,
//! so every segmented request that times out then counts as cut off, also
//! one that waited an APDU timeout for its answer and one whose answer
//! stopped arriving. An unsegmented request whose segmented answer stopped
//! arriving timed out: its last frame had been out for four segment
//! timeouts, and the answer had begun to cross the path.
//!
//! What follows for the request on the path:
//!
//! - While anything is remembered, a request a router refuses never says
//!   that the device did not get it
//!   ([`NetworkReject::single_frame`](bacnet_types::error::NetworkReject::single_frame)
//!   is `false`), not even after one frame: the refusal may have been for
//!   another request.
//! - What is remembered goes with time alone. No refusal, answer or
//!   timeout, and no change of the path's limit, clears or shortens it, and
//!   the path's entry is not reclaimed for another path before it has gone.
//! - A later end adds to it and lengthens nothing that was there: the
//!   frames of each request count for that request's window, and the time
//!   the reasons with no size are ignored is the longest any one request
//!   asks for. A timeout asks for none. Two sizes are kept, the largest and
//!   the largest since, so of three or more the middle ones can count for
//!   longer than their own window, though never for two.
//! - Requests that keep following each other to a network its router
//!   refuses keep saying that the device may have them: each is refused
//!   while the one before it is remembered, and is remembered in turn.
//! - A caller that gives its requests less time than the APDU timeout hears
//!   no refusal with no size once it has given one up, for as long as its
//!   requests follow each other: every request it drops has them ignored
//!   for another APDU timeout, so it sees only its own deadline. The same
//!   goes for segmented requests that follow each other when the segment
//!   timeout times the attempts is shorter than the APDU timeout: they only
//!   time out. A request that runs for longer than the APDU timeout hears
//!   one at a retry.
//!
//! Only the frames of confirmed requests that take a path are counted here.
//! The client's other frames to the network (its unconfirmed requests, its
//! acknowledgements of notifications and the like) are noted apart, in
//! [`super::other_frames`]: they change what a refused request says, and
//! nothing of the above (#3244). Those of a node's server are in neither:
//! the client can't see them, so beside a server a refused request never says
//! that the device did not get it. Another router to the same network is
//! another path.

use std::time::Duration;

use tokio::time::Instant as TokioInstant;

/// What ended the request on a path, as far as its frames go: which row of
/// the [module's list](self) it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GenerationEnd {
    /// Nothing has, or something cut it off: its caller, a failed send, a
    /// stop, or a router's refusal after several frames.
    Open,
    /// The device answered, with an acknowledgment or its Error, Reject or
    /// Abort, so the size of each frame crossed the path (Clause 19.4).
    Answered,
    /// It ran out of time, its last frame out for an APDU timeout or more.
    TimedOut,
    /// A router refused it after one frame, and no other frame of this
    /// client's confirmed requests on the path could have drawn that
    /// refusal.
    Refused,
    /// A router refused it after one frame, but the refusal may have been
    /// for an earlier request's.
    RefusedInDoubt,
}

/// Frames of ended requests: the largest one's NPDU, and until when any of
/// them may draw a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Frames {
    largest_npdu: u16,
    until: TokioInstant,
}

/// The frames of ended requests that may still draw a refusal: what the
/// [module's list](self) calls remembered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct EarlierFrames {
    /// The largest, for its request's window.
    largest: Frames,
    /// Those of requests that ended after the largest's, all smaller.
    since: Option<Frames>,
    /// Until when a refusal that carries no size is ignored; a time gone by
    /// when it isn't.
    sizeless_until: TokioInstant,
}

/// What the frames of ended requests put in doubt at one moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct InDoubt {
    /// The largest of them: a reason 4 may be for it.
    pub(super) largest_npdu: u16,
    /// Whether a refusal that carries no size is ignored.
    pub(super) sizeless: bool,
}

impl EarlierFrames {
    /// What `earlier` becomes once a request whose largest frame is
    /// `largest_npdu` ended at `now`. `window` is how long its frames
    /// count, and `sizeless_for` how long the refusals with no size are
    /// ignored for it, never longer than the window.
    pub(super) fn after(
        earlier: Option<Self>,
        largest_npdu: u16,
        now: TokioInstant,
        window: Duration,
        sizeless_for: Duration,
    ) -> Self {
        let until = now + window;
        let sent = Frames {
            largest_npdu,
            until,
        };
        // A frame as large as those before it stands for them too, and for
        // longer. A smaller one leaves the largest its own time.
        let (largest, since) = match earlier.and_then(|earlier| earlier.at(now)) {
            Some((largest, since)) if largest_npdu < largest.largest_npdu => {
                let largest_npdu =
                    since.map_or(largest_npdu, |since| since.largest_npdu.max(largest_npdu));
                let since = Frames {
                    largest_npdu,
                    until,
                };
                (largest, Some(since))
            }
            _ => (sent, None),
        };
        let sizeless_until = now + sizeless_for;
        Self {
            largest,
            since,
            sizeless_until: earlier.map_or(sizeless_until, |earlier| {
                earlier.sizeless_until.max(sizeless_until)
            }),
        }
    }

    /// The largest frames that still count at `now` and those since, if any
    /// do.
    fn at(&self, now: TokioInstant) -> Option<(Frames, Option<Frames>)> {
        let since = self.since.filter(|since| since.until > now);
        if self.largest.until > now {
            Some((self.largest, since))
        } else {
            since.map(|since| (since, None))
        }
    }

    /// What they put in doubt at `now`: `None` once nothing is remembered.
    pub(super) fn in_doubt(&self, now: TokioInstant) -> Option<InDoubt> {
        self.at(now).map(|(largest, _)| InDoubt {
            largest_npdu: largest.largest_npdu,
            sizeless: self.sizeless_until > now,
        })
    }
}

/// The time a path's rules go by. It is read when a request ended with a
/// frame that may still draw a refusal, for a refusal while the path
/// remembers such a frame, to make room in a full table, and for the frames
/// [`super::other_frames`] notes: never for a request answered on its first
/// frame, and not in segments, which a test holds it to by counting.
pub(super) fn now() -> TokioInstant {
    #[cfg(test)]
    CLOCK_READS.set(CLOCK_READS.get() + 1);
    TokioInstant::now()
}

#[cfg(test)]
thread_local! {
    static CLOCK_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How often this thread has read [`now`].
#[cfg(test)]
pub(in crate::client) fn clock_reads() -> u64 {
    CLOCK_READS.get()
}

#[cfg(test)]
#[path = "routed_path_frames_tests.rs"]
mod tests;
