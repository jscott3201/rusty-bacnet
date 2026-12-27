//! The frames this client sends to networks behind routers beside the
//! confirmed requests that take a path (#3244).
//!
//! A router's refusal names a network and a reason but no frame, so one for
//! any of these frames is taken for the request active on the path to that
//! network through that router. It ends that request at once all the same,
//! by the rules [`super::rejects`] keeps. Only what the error says changes:
//! while one of these frames may still draw a refusal, a refused request
//! never says that the device did not get it
//! ([`NetworkReject::single_frame`](bacnet_types::error::NetworkReject::single_frame)
//! is `false`), so nobody repeats a write that may have been carried out.
//!
//! A frame counts from before its send begins until *the window* of
//! [`super::frames`] (the APDU timeout times the attempts) after the send
//! ended. A send its caller dropped counts the same way, from the drop: the
//! frame may have gone.
//!
//! A send can end while its frame still waits in the transport. The frame's
//! note can then run out before it leaves, and a refusal of it finds nothing
//! in doubt; so can the note of a refused request's own frame, the last row
//! below. Two transports keep frames that long:
//!
//! - A B/IP foreign device holds its broadcasts until its first registration
//!   attempt is over, by the BBMD's answer or after 3 s at most without one.
//!   It makes no attempt, and holds them, for as long as its BBMD's host name
//!   can't be resolved.
//! - An MS/TP port queues a frame for up to 5 s until it holds the token,
//!   which matters only when the timeout times the attempts is shorter.
//!
//! What is noted, and for which router:
//!
//! | The frame | Noted for |
//! | --- | --- |
//! | the answer to a confirmed request, most often a notification: a SimpleACK, a Reject or an Abort | the router it goes through |
//! | a SegmentACK, for a segmented answer or for a segmented request the client reassembles | the router it goes through |
//! | an Abort of one of this client's own transactions | the router it goes through |
//! | an unconfirmed request through a named router, to one station or to a network's broadcast | that router, or every one when the address named is a group's |
//! | a Who-Is that checks a path of the discovery table ([`route_checks`](super::super::route_checks)) | the router it goes through |
//! | a routing-table query to a router on another network | the router it goes through |
//! | an unconfirmed request to one network, or to one station there, by a broadcast on this link | every router |
//! | a confirmed request by a broadcast on this link, each frame of it | every router |
//! | the one frame of a request on the path, refused while one of the others was in doubt: it may yet draw its own refusal | the path's router |
//!
//! A frame broadcast on this link names no router: each one that hears it
//! may refuse it, so it puts the refusals of all of them for that network in
//! doubt. A frame through one router puts no other router's in doubt.
//!
//! Not noted, as no refusal of them ends a request:
//!
//! - A frame with no DNET, to one station on this link or to all: nothing
//!   routes it. That includes the client's network messages
//!   (Who-Is-Router-To-Network, What-Is-Network-Number,
//!   Network-Number-Is): a router that doesn't know one refuses it for
//!   reason 3, which is never taken for a request's.
//! - A global broadcast: a router sends it on to each network it has, and
//!   refuses it for none (Clause 6.3.2).
//!
//! Not noted either:
//!
//! - The replies and notifications of a node's server, which go through the
//!   same link: the client can't see them. A client beside a server therefore
//!   never says that the device did not get its request, whatever is noted.
//! - What a caller sends itself, through
//!   [`BACnetClient::transport`](crate::client::BACnetClient::transport). A
//!   refusal of it can end the client's request to that network and say that
//!   the device never got it.
//!
//! The notes are apart from the paths' entries: other traffic makes no entry
//! and keeps none from being reclaimed, and nothing here changes what a path
//! remembers of its own requests or how it judges a refusal. There is one
//! note for each router and network, and at most as many as there may be
//! entries, [`super::MAX_ROUTED_PATH_ENTRIES`]. A frame that needs one more
//! takes the place of the oldest, whose frames then count for every path
//! until their window is over: forgetting them would let a request claim too
//! much. The clock is read when a noted frame's send ends, and for a refusal
//! that a note may matter to. A request answered on its first frame, and not
//! in segments, reads none for them and takes no lock here.

use std::sync::{Mutex as StdMutex, MutexGuard as StdMutexGuard};
use std::time::Duration;

use bacnet_types::MacAddr;
use bacnet_types::sync::MutexExt;
use tokio::time::Instant as TokioInstant;

use super::frames;

/// Frames that may still draw a refusal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sent {
    /// How many are being sent now.
    sending: u32,
    /// When the last send ended; `None` before the first has.
    last: Option<TokioInstant>,
}

/// The frames sent to `dnet` through one router.
struct Note {
    /// The router's MAC on this link, or `None` for the frames broadcast on
    /// it.
    router: Option<MacAddr>,
    dnet: u16,
    sent: Sent,
}

impl Note {
    fn is_for(&self, router: Option<&[u8]>, dnet: u16) -> bool {
        self.dnet == dnet && self.router.as_deref() == router
    }
}

/// See the [module](self).
#[derive(Default)]
struct Notes {
    /// One for each router and network. None is taken out, only replaced
    /// while no send of it is under way, so a [`Sending`] finds its own by
    /// index.
    paths: Vec<Note>,
    /// The frames with no note of their own, which count for every path:
    /// those of the notes that were replaced, and those sent while every
    /// note had a send under way.
    rest: Sent,
}

impl Notes {
    /// The frames noted at `slot`, or the [`rest`](Self::rest).
    fn sent(&mut self, slot: Option<u16>) -> &mut Sent {
        match slot {
            Some(slot) => &mut self.paths[usize::from(slot)].sent,
            None => &mut self.rest,
        }
    }

    /// Where the frames to `dnet` through `router` are noted. With no note
    /// of theirs and `capacity` reached, they replace the note whose last
    /// send ended first, or join the rest when each has a send under way.
    fn slot(&mut self, router: Option<&[u8]>, dnet: u16, capacity: usize) -> Option<u16> {
        let found = (self.paths.iter()).position(|note| note.is_for(router, dnet));
        let slot = match found {
            Some(found) => found,
            None => {
                let note = Note {
                    router: router.map(MacAddr::from_slice),
                    dnet,
                    sent: Sent::default(),
                };
                if self.paths.len() < capacity {
                    self.paths.push(note);
                    self.paths.len() - 1
                } else {
                    let (oldest, replaced) = (self.paths.iter_mut().enumerate())
                        .filter(|(_, note)| note.sent.sending == 0)
                        .min_by_key(|(_, note)| note.sent.last)?;
                    let replaced = std::mem::replace(replaced, note);
                    self.rest.last = self.rest.last.max(replaced.sent.last);
                    oldest
                }
            }
        };
        // Within the table's capacity, so it always fits.
        u16::try_from(slot).ok()
    }
}

/// The [module's](self) notes, under a lock of their own. No other lock is
/// taken while it is held.
pub(super) struct OtherFrames {
    notes: StdMutex<Notes>,
    capacity: usize,
    window: Duration,
}

impl OtherFrames {
    /// `window` is how long a frame may draw a refusal once its send ended.
    pub(super) fn new(capacity: usize, window: Duration) -> Self {
        Self {
            notes: StdMutex::new(Notes::default()),
            capacity,
            window,
        }
    }

    fn notes(&self) -> StdMutexGuard<'_, Notes> {
        self.notes.locked()
    }

    /// Note a frame about to be sent to `dnet` through `router`, or by a
    /// broadcast on this link with `None`. Its send ends as the guard drops.
    /// Out of line, as its drop is: it is called inside the send futures.
    #[inline(never)]
    pub(super) fn sending(&self, router: Option<&[u8]>, dnet: u16) -> Sending<'_> {
        let mut notes = self.notes();
        let slot = notes.slot(router, dnet, self.capacity);
        let sent = notes.sent(slot);
        sent.sending = sent.sending.saturating_add(1);
        Sending { others: self, slot }
    }

    /// Whether the refusal from `router` for `dnet` that ended a request
    /// after its one frame may have been for one of these. That request's
    /// frame may then still draw its own, which the next request there would
    /// be ended by, so it is noted with them.
    pub(super) fn may_have_drawn_it(&self, router: &[u8], dnet: u16) -> bool {
        let in_doubt = self.in_doubt(router, dnet);
        if in_doubt {
            drop(self.sending(Some(router), dnet));
        }
        in_doubt
    }

    /// Whether one of these frames may still draw a refusal from `router`
    /// for `dnet`.
    fn in_doubt(&self, router: &[u8], dnet: u16) -> bool {
        let notes = self.notes();
        let theirs = (notes.paths.iter())
            .filter(|note| note.is_for(Some(router), dnet) || note.is_for(None, dnet))
            .map(|note| note.sent);
        let (sending, last) = theirs.fold(
            (notes.rest.sending > 0, notes.rest.last),
            |(sending, last), sent| (sending || sent.sending > 0, last.max(sent.last)),
        );
        drop(notes);
        sending
            || last.is_some_and(|last| frames::now().saturating_duration_since(last) < self.window)
    }

    /// How many notes there are.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.notes().paths.len()
    }
}

/// One noted frame while it is being sent ([`OtherFrames::sending`]).
#[must_use = "the frame's send ends when this drops"]
pub(in crate::client) struct Sending<'a> {
    others: &'a OtherFrames,
    slot: Option<u16>,
}

impl Drop for Sending<'_> {
    #[inline(never)]
    fn drop(&mut self) {
        let mut notes = self.others.notes();
        let sent = notes.sent(self.slot);
        sent.sending = sent.sending.saturating_sub(1);
        sent.last = sent.last.max(Some(frames::now()));
    }
}

#[cfg(test)]
impl super::RoutedPathLimits {
    /// How many of the client's other frames have a note.
    pub(in crate::client) fn other_frames_noted(&self) -> usize {
        self.others.len()
    }

    /// Whether another frame may still draw a refusal from `router` for
    /// `dnet`.
    pub(in crate::client) fn other_frame_in_doubt(&self, router: &[u8], dnet: u16) -> bool {
        self.others.in_doubt(router, dnet)
    }
}

#[cfg(test)]
#[path = "routed_path_claim_tests.rs"]
mod claim_tests;
#[cfg(test)]
#[path = "routed_path_other_frames_tests.rs"]
mod tests;
