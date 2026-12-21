//! The end of a client's receive side, told to the host (#3160).
//!
//! A client hears every answer, I-Am and notification through one dispatch
//! task. That task ends when the client stops, when the node it is seated
//! on stops, when its link is closed on purpose under it, and also when
//! nobody asked: the link's receive queue closes (the transport's receive
//! task ended after an error or a panic) or the task itself panics. Sending
//! may still work then, so without a sign a host sees every device stop
//! answering at once, each request at its timeout.
//!
//! A client with its own link keeps a [`ReceiveEnding`] in its dispatch
//! loop ([`LoopEnding`]): the loop records the link's end as it ends, and
//! one dropped unfinished, by an abort or a panic, records a task's end. A
//! seated client's seat ([`Seated`](super::seat::Seated)) keeps it instead
//! and records the end as it is dropped, which it is however the task ends.
//! The first end recorded stands, so a stop, which records itself before it
//! aborts the task, reads as asked for. The end is
//! recorded under the TSM's lock, with the TSM closed for it in the same
//! hold, so a host woken by it can't register a request that goes out. An
//! end asked for ends requests as a stop does: the open ones cut off, later
//! ones refused as closed ([`Error::State`]). An end nobody asked for fails
//! the requests still open, at once, with [`Error::ReceiveEnded`] and
//! refuses every later one with it before it is sent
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
use crate::tsm::HeldLeases;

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
    /// The client's link, or on a node the node's link, was closed on
    /// purpose under it: the transport was stopped or aborted past the
    /// client and its node, or what it is a share of was stopped or dropped
    /// by its owner, as a router is under its application port
    /// ([`TransportPort::closed_on_purpose`]). A link that fails and is
    /// stopped a moment later can read so too: the link is asked only once
    /// the receive queue has closed.
    LinkStopped,
    /// The link's receive queue closed while nobody asked: the transport's
    /// receive task ended, after an error or a panic; on a node, the node's
    /// link did so and the node closed the client's seat.
    LinkClosed,
    /// A dispatch task ended while nobody asked: the client's own panicked,
    /// or its runtime shut down; on a node, the node's own dispatch ended.
    TaskEnded,
}

impl ReceiveEnd {
    /// Whether an owner asked for this end: a stop or drop of the client,
    /// of its node, or of its link. Requests then end as a stop ends them:
    /// an open one cut off ([`Error::RequestCutOff`]), a later one refused
    /// as closed ([`Error::State`] with
    /// [`Lifecycle::Closed`]). Any
    /// other end fails them with [`Error::ReceiveEnded`], and the link is
    /// to be opened again with a new client.
    pub const fn requested(self) -> bool {
        matches!(self, Self::Stopped | Self::NodeStopped | Self::LinkStopped)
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
/// dispatch task's inbound work: a seat calls [`Self::end_then`] as it is
/// dropped, and a client with its own link hands it to its dispatch loop
/// ([`LoopEnding`]).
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
    /// [`Self::end_then`], with nothing more to close.
    pub(super) fn end(self, end: ReceiveEnd) {
        self.end_then(end, |_| HeldLeases::none());
    }

    /// Record `end`, unless an end is recorded already, and close the TSM
    /// for it ([`Tsm::end_receive`]), then run `then`, all under one hold
    /// of the TSM's lock: a host the record wakes registers only after the
    /// TSM refuses. A stop of the client or of its node isn't closed here:
    /// the stop closes the TSM as it records itself, and a closing seat
    /// passes [`Tsm::close_coordinated`] as `then`. The purge ends either
    /// way, and the routing end goes last, so a waiter it wakes reads the
    /// end recorded.
    ///
    /// Called from a drop, so it takes the TSM's lock blocking, as a closing
    /// seat does: no TSM guard is held across an await, and a task's future
    /// is dropped by the runtime, never inside a caller holding the guard.
    /// The record's wakeups only schedule their tasks.
    pub(super) fn end_then(self, end: ReceiveEnd, then: impl FnOnce(&mut Tsm) -> HeldLeases) {
        self.purge.abort();
        let (ended, closed) = {
            let mut tsm = self.tsm.lock();
            let closes = !matches!(end, ReceiveEnd::Stopped | ReceiveEnd::NodeStopped);
            let ended = (self.cell.set(end) && closes).then(|| tsm.end_receive(end));
            (ended, then(&mut tsm))
        };
        if let Some(held) = ended {
            debug!(?end, "the client's receive side ended without a stop");
            held.release_after(self.lease_hold);
        }
        closed.release_after(self.lease_hold);
        drop(self.routing_end);
    }
}

/// A [`ReceiveEnding`] kept by the dispatch loop of a client with its own
/// link (#3160), in place of the routing end the loop held before: one
/// pointer, so the loop's future keeps its size and shape, and the record
/// runs out of line, off the loop's path. The loop calls
/// [`Self::loop_ended`] as it ends; dropped without that, as the runtime
/// drops a task it aborted or caught a panic in, it records a task's end.
/// A seated client's loop keeps none.
pub(super) struct LoopEnding(Option<Box<ReceiveEnding>>);

impl LoopEnding {
    /// For a dispatch loop whose seat records the end.
    pub(super) const fn none() -> Self {
        Self(None)
    }

    pub(super) fn new(ending: ReceiveEnding) -> Self {
        Self(Some(Box::new(ending)))
    }

    /// The dispatch loop ended: its receive queue closed, or its client is
    /// gone, whose drop recorded itself first. The link's end, then, asked
    /// for when the link says it was closed on purpose, which is read once,
    /// here, before the ending is taken: a transport that panics there
    /// leaves it for the drop, which records the task's end.
    #[inline(never)]
    pub(super) fn loop_ended<T: TransportPort>(&mut self, transport: &T) {
        if self.0.is_none() {
            return;
        }
        let end = if transport.closed_on_purpose() {
            ReceiveEnd::LinkStopped
        } else {
            ReceiveEnd::LinkClosed
        };
        if let Some(ending) = self.0.take() {
            ending.end(end);
        }
    }

    #[inline(never)]
    fn task_ended(&mut self) {
        if let Some(ending) = self.0.take() {
            ending.end(ReceiveEnd::TaskEnded);
        }
    }
}

/// The loop's future was dropped before it ended: the runtime drops a
/// panicked task's future after catching the panic, and an aborted one's.
impl Drop for LoopEnding {
    fn drop(&mut self) {
        if self.0.is_some() {
            self.task_ended();
        }
    }
}

/// What a confirmed request still waiting for its pacing turn ends with
/// as the client's tasks end, with nothing of it sent: on the client's own
/// request path, and at its destination on a node that audits it. An end
/// nobody asked for names itself, as a request made after it does (#3173);
/// a stop cuts the request off (#2720). The end is read from the TSM, as a
/// registration refused at that moment reads it, not from the end's cell,
/// where the first end stands: a stop that lands after the link's end, and
/// before the woken request looks, reads as the stop. The TSM records the
/// end before the end wakes the wait.
#[cold]
#[inline(never)]
pub(super) fn turn_cut_off(tsm: &SyncMutex<Tsm>) -> Error {
    match tsm.lock().unasked_end() {
        Some(_) => crate::tsm::receive_ended(false),
        None => super::requests::cut_off(false),
    }
}

impl<T: TransportPort> BACnetClient<T> {
    /// How the client's receive side ended, or `None` while it runs (#3160).
    ///
    /// The client hears every answer, I-Am and notification through its
    /// receive side. [`ReceiveEnd::requested`] is `true` for a stop an
    /// owner made, of the client, of the node it is seated on, or of its
    /// own link: requests then end as after the client's stop. Otherwise
    /// the link's receive queue closed, as when the transport's receive
    /// task ends after an error or a panic, or a dispatch task ended: no
    /// answer can arrive again although sends may still go out, so the
    /// requests open at that moment have failed with
    /// [`Error::ReceiveEnded`] (`sent: true`, a segmented one whatever of
    /// it had left) and every later one fails with it (`sent: false`)
    /// before anything is sent. Unconfirmed requests are still sent on a
    /// client with its own link. The client does not recover: open the
    /// link again with a new client.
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

#[cfg(test)]
#[path = "receive_end_link_tests.rs"]
mod link_tests;
