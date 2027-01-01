//! What became of a request that has its turn (#3270). Behind a router the
//! next ones wait by that: an own request to a device that left the last one
//! unanswered gives way ([`path`](super::path)).

use std::future::Future;

use bacnet_types::error::Error;
use tokio::time::Instant;

use super::Turn;
use super::path::Note;
use super::queue::PathTurn;
use crate::client::contact::too_long;
use crate::raw::{failed_locally, unreachable};

/// What became of a request, by what it gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Became {
    /// Its device answered, maybe with an error, a reject or an abort.
    Answered,
    Unanswered,
    /// It never left: the client or the link refused it.
    Unsent,
}

impl Became {
    pub(super) fn of<T>(answer: Result<T, &Error>) -> Self {
        match answer {
            Err(error) if unreachable(error) => Self::Unanswered,
            Err(error) if failed_locally(error) || too_long(error) => Self::Unsent,
            _ => Self::Answered,
        }
    }

    /// What is known of it now, in a turn of which `before` was said.
    fn note(self, before: Note) -> Note {
        match (self, before) {
            (Self::Answered, _) => Note::Answered,
            (Self::Unanswered, _) => Note::Unanswered(Instant::now()),
            (Self::Unsent, Note::Unsaid) => Note::Nothing,
            (Self::Unsent, before) => before,
        }
    }
}

/// The turn of a request that is out and isn't polled here, as those of
/// [`Turn::send`] are: given up as this is dropped, unless it has ended.
pub(super) struct OutTurn {
    turn: Turn,
    over: bool,
}

impl OutTurn {
    /// The request of `turn` goes now, its first one.
    pub(super) fn now(turn: Turn) -> Self {
        let out = Self { turn, over: false };
        out.says(Note::Out);
        out
    }

    /// It ended so, and the turn with it.
    pub(super) fn ends(mut self, became: Became) {
        self.says(became.note(Note::Unsaid));
        self.over = true;
    }

    fn says(&self, note: Note) {
        if let Some(path) = &self.turn.path {
            path.note(note);
        }
    }
}

impl Drop for OutTurn {
    fn drop(&mut self) {
        // Before the turn itself goes.
        if !self.over {
            self.says(Note::GivenUp(Instant::now()));
        }
    }
}

/// A request that is out until this is dropped: given up then, unless it
/// has ended.
struct Out<'a> {
    path: &'a PathTurn,
    /// What was said of the turn before.
    before: Note,
}

impl<'a> Out<'a> {
    fn now(path: &'a PathTurn) -> Self {
        Self {
            path,
            before: path.note(Note::Out),
        }
    }

    fn ends(self, note: Note) {
        self.path.note(note);
        // It wasn't given up. There is nothing in it to free.
        std::mem::forget(self);
    }
}

impl Drop for Out<'_> {
    fn drop(&mut self) {
        self.path.note(Note::GivenUp(Instant::now()));
    }
}

#[cfg(test)]
impl super::RequestLimits {
    /// Whether `device` left the last own request unanswered.
    pub(crate) fn left_silent(&self, device: &crate::DeviceAddress) -> bool {
        self.device_gate(device).is_silent()
    }
}

impl Turn {
    /// Send `request` in this turn, and let the limits know what became of
    /// it: whether the device answered, left it unanswered, or this was
    /// dropped before. It gives what `request` does, and changes nothing of
    /// it. Keep the turn until it has ended.
    ///
    /// The limits need that for devices behind a router, where requests go one
    /// at a time and one that isn't answered holds up all others. After such a
    /// one the next request of your own to that device waits for as long as it
    /// was out, while requests kept [`together`](super::RequestLimits::together)
    /// or a watch's to devices that answer wait there. An answer ends that.
    /// Without `send` a request that was out for a second or longer counts as
    /// unanswered, and a shorter one as neither.
    ///
    /// So wrap the call of the low-level client that sends, and nothing that
    /// may end without sending: whatever this gives other than an error is an
    /// answer, and so is an error, a reject or an abort of the device's. A
    /// request that never left, as the client or the link refused it, counts
    /// for nothing.
    ///
    /// ```
    /// # use bacnet_ops::DeviceAddress;
    /// # use bacnet_ops::limits::RequestLimits;
    /// # use bacnet_types::error::Error;
    /// # async fn f(limits: &RequestLimits, device: &DeviceAddress) -> Result<(), Error> {
    /// let turn = limits.turn(device).await?;
    /// let answer = turn.send(async {
    ///     // Send one request with the low-level client and wait for its answer.
    ///     Ok(())
    /// });
    /// answer.await
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Those of `request`.
    pub async fn send<T>(
        &self,
        request: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        // One given by value is held twice, as given and as polled here: this
        // library's own callers pin it, and lend it.
        // It leaves with the first poll, which begins here. Nothing waits for
        // that on the local network.
        let out = self.path.as_deref().map(Out::now);
        let answer = request.await;
        if let Some(out) = out {
            let note = Became::of(answer.as_ref()).note(out.before);
            out.ends(note);
        }
        answer
    }
}
