//! The end of a client's receive side, told to the host (#3160).
//!
//! A client hears every answer, I-Am and notification through one dispatch
//! task. That task ends when the client stops, when the node it is seated
//! on stops, and also when nobody asked: the link's receive queue closes
//! (the transport's receive task ended after an error or a panic) or the
//! task itself panics. Sending still works then, so without a sign a host
//! sees every device stop answering at once, each request at its timeout.
//!
//! The source of the task's inbound work ([`Own`](super::seat::Own) or
//! [`Seated`](super::seat::Seated)) holds a [`ReceiveEnding`] and records
//! the end as it is dropped, which it is however the task ends: a break, an
//! abort or a panic. The first end recorded stands, so a stop, which records
//! itself before it aborts the task, reads as asked for. An end nobody asked
//! for fails the requests still open, at once, with
//! [`Error::ReceiveEnded`] and refuses every later one before it is sent
//! ([`Tsm::end_receive`]). The device purge, with the routed-path checks
//! beside it, ends in every case.
//!
//! The host reads the end with [`BACnetClient::receive_end`] or waits for
//! it with [`BACnetClient::receive_ended`]. Nothing here is on a request's
//! path: the cell sits behind the client's owned tasks, which no request
//! reads, and a request learns of the end only through its transaction.

use std::future::Future;

use tokio::sync::watch;

use super::*;

/// How a client's receive side ended (#3160); see
/// [`BACnetClient::receive_end`]. [`requested`](Self::requested) tells a
/// stop the host asked for from an end that calls for the link to be
/// opened again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReceiveEnd {
    /// The client was stopped ([`BACnetClient::stop`]) or dropped.
    Stopped,
    /// The node the client is seated on
    /// ([`BACnetClient::start_on_seat`]) was stopped or dropped.
    NodeStopped,
    /// The link's receive queue closed while nobody asked: the transport's
    /// receive task ended, after an error or a panic, or the transport was
    /// stopped directly, past the client; on a node, the node's link did
    /// so and the node closed the client's seat.
    LinkClosed,
    /// A dispatch task ended while nobody asked: the client's own panicked,
    /// or its runtime shut down; on a node, the node's own dispatch ended.
    TaskEnded,
}

impl ReceiveEnd {
    /// Whether the host asked for this end: a stop or drop of the client or
    /// of its node. Requests then end as a stop ends them
    /// ([`Error::RequestCutOff`], [`Error::State`]). Any other end fails
    /// them with [`Error::ReceiveEnded`], and the link is to be opened
    /// again with a new client.
    pub const fn requested(self) -> bool {
        matches!(self, Self::Stopped | Self::NodeStopped)
    }
}

/// Where a client keeps its receive side's end, once recorded. The first
/// end recorded stands.
pub(super) struct ReceiveEndCell(watch::Sender<Option<ReceiveEnd>>);

impl ReceiveEndCell {
    pub(super) fn new() -> Self {
        Self(watch::Sender::new(None))
    }

    /// Record `end` unless an end is recorded already; whether it was.
    pub(super) fn set(&self, end: ReceiveEnd) -> bool {
        self.0.send_if_modified(|slot| {
            if slot.is_some() {
                return false;
            }
            *slot = Some(end);
            true
        })
    }

    fn get(&self) -> Option<ReceiveEnd> {
        *self.0.borrow()
    }

    /// Resolves with the end once one is recorded. It owns its receiver,
    /// so it outlives the client: the cell's sender goes only with the
    /// client, whose drop has recorded [`ReceiveEnd::Stopped`] by then.
    fn ended(&self) -> impl Future<Output = ReceiveEnd> + Send + 'static {
        let mut ends = self.0.subscribe();
        async move {
            match ends.wait_for(Option::is_some).await.map(|end| *end) {
                Ok(Some(end)) => end,
                Ok(None) | Err(_) => ReceiveEnd::Stopped,
            }
        }
    }
}

/// What records a client's receive end, handed to the source of its
/// dispatch task's inbound work, which calls [`Self::end`] as it is dropped.
pub(super) struct ReceiveEnding {
    pub(super) cell: Arc<ReceiveEndCell>,
    pub(super) tsm: Arc<SyncMutex<Tsm>>,
    /// How long the invoke IDs of the requests an end fails stay taken: the
    /// client's APDU timeout, as a send of one may still be under way.
    pub(super) lease_hold: Duration,
    /// The device purge and the routed-path checks, which end with the
    /// receive side, as nothing can be heard from again.
    pub(super) purge: tokio::task::AbortHandle,
    /// The routing-query end (#2612), whose waiters (a routing-table query,
    /// a request waiting for its pacing turn) end as it drops. Dropped last
    /// in [`Self::end`], so a waiter it wakes reads the end recorded.
    pub(super) routing_end: watch::Sender<()>,
}

impl ReceiveEnding {
    /// Record `end`, unless an end is recorded already. One nobody asked
    /// for then fails the open requests and refuses every later one
    /// ([`Tsm::end_receive`]). The purge ends either way.
    ///
    /// Called from a drop, so it takes the TSM's lock blocking, as a closing
    /// seat does: no TSM guard is held across an await, and a task's future
    /// is dropped by the runtime, never inside a caller holding the guard.
    pub(super) fn end(self, end: ReceiveEnd) {
        self.purge.abort();
        if self.cell.set(end) && !end.requested() {
            debug!(?end, "the client's receive side ended without a stop");
            let held = self.tsm.lock().end_receive();
            held.release_after(self.lease_hold);
        }
        drop(self.routing_end);
    }
}

impl<T: TransportPort> BACnetClient<T> {
    /// What a confirmed request still waiting for its pacing turn ends with
    /// as the dispatch task ends: nothing of it was sent. An end nobody
    /// asked for names itself, as a request made after it does; a stop
    /// cuts the request off (#2720).
    #[cold]
    #[inline(never)]
    pub(super) fn turn_cut_off(&self) -> Error {
        match self.receive_end() {
            Some(end) if !end.requested() => crate::tsm::receive_ended(false),
            _ => super::requests::cut_off(false),
        }
    }

    /// How the client's receive side ended, or `None` while it runs (#3160).
    ///
    /// The client hears every answer, I-Am and notification through its
    /// receive side. [`ReceiveEnd::requested`] is `true` for a stop the
    /// host made, of the client or of the node it is seated on. Otherwise
    /// the link's receive queue closed, as when the transport's receive
    /// task ends after an error or a panic, or a dispatch task ended: no
    /// answer can arrive again although sends may still go out, so the
    /// requests open at that moment have failed with
    /// [`Error::ReceiveEnded`] (`sent: true`) and every later one fails with
    /// it (`sent: false`) before anything is sent. Unconfirmed requests are
    /// still sent on a client with its own link. The client does not
    /// recover: open the link again with a new client.
    pub fn receive_end(&self) -> Option<ReceiveEnd> {
        self.tasks
            .as_ref()
            .and_then(|tasks| tasks.receive_end.get())
    }

    /// Resolves when the client's receive side has ended, with how it ended
    /// ([`Self::receive_end`] says the same without waiting; #3160). It
    /// owns what it waits on, so it can be spawned, and it still resolves
    /// after the client is dropped, as [`ReceiveEnd::Stopped`]. A host
    /// watches for an end it did not ask for with it, rather than
    /// inferring one from silence.
    pub fn receive_ended(&self) -> impl Future<Output = ReceiveEnd> + Send + 'static {
        let ended = self.tasks.as_ref().map(|tasks| tasks.receive_end.ended());
        async move {
            match ended {
                Some(ended) => ended.await,
                // The copy that runs one audited request owns no task, and
                // its request ends with its own future (#2617).
                None => std::future::pending().await,
            }
        }
    }
}

#[cfg(test)]
#[path = "receive_end_tests.rs"]
mod tests;
