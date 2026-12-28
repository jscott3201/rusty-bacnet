//! The turn on the path to a network behind a router (#3188).
//!
//! The client sends one confirmed request at a time to such a network, so
//! one that is out holds up those to every other device there. Requests
//! wait for each other here, before they take a place at any rate
//! ([`pace`](super::pace)): waiting in the client, each would have its place
//! already, and all of them would leave at once as the path gets free. A
//! network's requests share one [`Path`]; the local network has none.
//!
//! **No request waits for a device's gate while it has a path's turn.** A
//! request takes its device's gate, then the turn, then its places, and
//! gives the turn back before it goes back to the gate's queue. The holder
//! of a gate may wait for a turn, so the other way round two requests could
//! wait for each other. A request of a unit's to another device keeps to
//! that too: the unit holds its gate between its requests, and no turn.
//!
//! **Only a request that is polled takes the turn**, in its own poll, as at
//! the client's gate for the path (#2759): one left in a `select!` or a
//! stream while its caller awaits something else would else have it and hold
//! up the whole network. As the turn comes free every waiter is woken, and
//! the first in the order of their [`Ticket`]s takes it. Another that is
//! polled before leaves it that one for [`GRACE`], as it may only be slow to
//! be polled, and takes it then. One that didn't come in that time is passed
//! over from then on, until it is polled again: so each that nobody polls
//! costs the others that time once.
//!
//! **A request that hasn't gone yet**, as it waits for its place, loses the
//! turn to one that ranks before it, a unit's, and gives that place back, so
//! a unit doesn't wait at the rate behind a request that only waits itself.
//! Whether it goes or loses the turn is settled in one step
//! ([`PathTurn::goes`]). One that has gone keeps the turn until it is
//! dropped, polled or not.

use std::collections::BTreeMap;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use bacnet_types::sync::MutexExt;
use tokio::time::{Instant, Sleep};

use super::schedule::Ticket;

/// How long the turn, come free, is left to the first of those that wait.
const GRACE: Duration = Duration::from_millis(1);

/// The path to one network. Its lock is held for a few steps and never
/// across an await; wakers are woken and dropped once it is let go.
#[derive(Default)]
pub(super) struct Path {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    holder: Option<Holder>,
    /// Until when the turn that is free is left to the first in order.
    left_until: Option<Instant>,
    /// The requests that wait, by rank.
    waiting: BTreeMap<Ticket, Waiter>,
}

/// The request that has the turn.
struct Holder {
    ticket: Ticket,
    /// It went, or is about to.
    gone: bool,
    /// Wakes it as it loses the turn.
    waker: Option<Waker>,
}

#[derive(Default)]
struct Waiter {
    /// Wakes it as the turn comes free; taken then.
    waker: Option<Waker>,
    /// It was woken and didn't come: nobody polls it.
    absent: bool,
}

impl State {
    /// Whose the turn is for a request with `ticket` that is polled `now`.
    fn whose(&mut self, ticket: Ticket, now: Instant) -> Whose {
        match &self.holder {
            Some(holder) if holder.gone || holder.ticket <= ticket => return Whose::Held,
            Some(_) => return Whose::Mine,
            None => {}
        }
        let mut before = self.waiting.range_mut(..ticket).filter(|(_, w)| !w.absent);
        match self.left_until.filter(|until| *until > now) {
            Some(until) if before.next().is_some() => Whose::Another(until),
            _ => {
                before.for_each(|(_, waiter)| waiter.absent = true);
                Whose::Mine
            }
        }
    }

    /// Those who sleep, to be woken.
    fn asleep(&mut self) -> Vec<Waker> {
        let waiting = self.waiting.values_mut();
        waiting.filter_map(|waiter| waiter.waker.take()).collect()
    }
}

/// Whose the turn is, for one of those that wait.
enum Whose {
    /// Its own.
    Mine,
    /// Free, and until then that of one that ranks before it.
    Another(Instant),
    /// Another request's, which doesn't lose it.
    Held,
}

impl Path {
    /// Wait for the turn, for the request with `ticket`.
    pub(super) async fn turn(self: &Arc<Self>, ticket: Ticket) -> PathTurn {
        self.wait(ticket, true).await;
        PathTurn {
            path: Arc::clone(self),
            ticket,
        }
    }

    /// Wait until a request with `ticket` could take the turn, and leave it.
    pub(super) async fn could_take(&self, ticket: Ticket) {
        self.wait(ticket, false).await;
    }

    async fn wait(&self, ticket: Ticket, take: bool) {
        let leaves = Leaves { path: self, ticket };
        let mut timer = None;
        poll_fn(|cx| self.poll_turn(cx, (ticket, take), &mut timer)).await;
        // No waiter any more, and maybe the holder.
        std::mem::forget(leaves);
    }

    fn poll_turn(
        &self,
        cx: &mut Context<'_>,
        (ticket, take): (Ticket, bool),
        timer: &mut Option<Pin<Box<Sleep>>>,
    ) -> Poll<()> {
        loop {
            let mut state = self.state.locked();
            let until = match state.whose(ticket, Instant::now()) {
                Whose::Mine => {
                    let waited = state.waiting.remove(&ticket);
                    let woken = match take {
                        // Who loses the turn to this one, if anybody does.
                        true => {
                            let holder = Holder {
                                ticket,
                                gone: false,
                                waker: None,
                            };
                            let lost = state.holder.replace(holder);
                            lost.and_then(|holder| holder.waker).into_iter().collect()
                        }
                        // They may have left the turn to this one.
                        false => state.asleep(),
                    };
                    drop(state);
                    drop(waited);
                    woken.into_iter().for_each(Waker::wake);
                    return Poll::Ready(());
                }
                Whose::Another(until) => Some(until),
                Whose::Held => None,
            };
            let waiter = state.waiting.entry(ticket).or_default();
            waiter.absent = false;
            let waited = waiter.waker.replace(cx.waker().clone());
            drop(state);
            drop(waited);
            let Some(until) = until else {
                return Poll::Pending;
            };
            let timer = timer.get_or_insert_with(|| Box::pin(tokio::time::sleep_until(until)));
            if timer.deadline() != until {
                timer.as_mut().reset(until);
            }
            if timer.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
        }
    }

    /// The request with `ticket` gives up what it has here: its wait, or
    /// the turn, unless it is `kept` by one that has gone. Everyone who
    /// waits is woken if the turn is free.
    fn give_up(&self, ticket: Ticket, kept: bool) {
        let mut state = self.state.locked();
        let waited = state.waiting.remove(&ticket);
        let held = state
            .holder
            .take_if(|holder| holder.ticket == ticket && !(kept && holder.gone));
        if held.is_some() {
            state.left_until = Some(Instant::now() + GRACE);
        }
        let woken = match state.holder.is_none() && (held.is_some() || waited.is_some()) {
            true => state.asleep(),
            false => Vec::new(),
        };
        drop(state);
        drop(waited);
        let lost = held.and_then(|holder| holder.waker);
        woken.into_iter().chain(lost).for_each(Waker::wake);
    }

    /// Take the wait or the turn of the request with `ticket` from it,
    /// polled or not, unless it has gone.
    pub(super) fn withdraw(&self, ticket: Ticket) {
        self.give_up(ticket, true);
    }
}

/// A waiter, until its wait ends: dropped before, it leaves.
struct Leaves<'a> {
    path: &'a Path,
    ticket: Ticket,
}

impl Drop for Leaves<'_> {
    fn drop(&mut self) {
        self.path.give_up(self.ticket, true);
    }
}

/// A request's turn on its path, given back as this is dropped.
pub(super) struct PathTurn {
    path: Arc<Path>,
    ticket: Ticket,
}

impl PathTurn {
    /// The request goes now, and keeps the turn from here on; false when it
    /// lost it.
    pub(super) fn goes(&self) -> bool {
        let mut state = self.path.state.locked();
        let held = state.holder.as_mut().filter(|h| h.ticket == self.ticket);
        held.map(|holder| holder.gone = true).is_some()
    }

    /// Ready once the turn is lost.
    pub(super) fn lost(&self) -> impl Future<Output = ()> {
        poll_fn(|cx| {
            let mut state = self.path.state.locked();
            let held = state.holder.as_mut().filter(|h| h.ticket == self.ticket);
            let Some(holder) = held else {
                return Poll::Ready(());
            };
            let before = holder.waker.replace(cx.waker().clone());
            drop(state);
            drop(before);
            Poll::Pending
        })
    }
}

impl Drop for PathTurn {
    fn drop(&mut self) {
        self.path.give_up(self.ticket, false);
    }
}

#[cfg(test)]
impl Path {
    /// Whether nobody has the turn or waits for it.
    pub(super) fn is_idle(&self) -> bool {
        let state = self.state.locked();
        state.holder.is_none() && state.waiting.is_empty()
    }
}

#[cfg(test)]
#[path = "path_tests.rs"]
mod tests;
