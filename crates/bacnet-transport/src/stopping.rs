//! Stopping a transport through a shared reference (#2617).
//!
//! [`TransportPort::stop`](crate::port::TransportPort::stop) takes `&self`,
//! so two owners can stop the same link at once. A transport keeps a
//! [`StopGate`]: the first stop runs, one that comes while it runs waits
//! for it, and one after it returns at once. An abort, which doesn't wait,
//! marks the gate, so the transport reads as stopped, even when it comes
//! during a stop that is then cancelled. It aborts the tasks in place,
//! where a later stop, which still runs, joins them; until then a start is
//! refused. The transport's background tasks go in a [`Tasks`], which a
//! stop aborts and joins. Neither holds a lock across an
//! await: each lock is taken only to read or change what it guards, never on
//! a send path, and `start`, which has `&mut self`, reaches the tasks
//! through `get_mut`.

use bacnet_types::error::{Error, Lifecycle};
use bacnet_types::sync::MutexExt;
use std::sync::{Mutex, MutexGuard};

use tokio::sync::watch;
use tokio::task::JoinHandle;

/// A start refused while the transport still holds the tasks of its last
/// run (#1833): [`Lifecycle::Stopping`] with `aborted` after an abort,
/// which leaves them for a stop to join first, and
/// [`Lifecycle::AlreadyStarted`] with `running` while it runs.
#[cold]
#[inline(never)]
pub(crate) fn start_refused(
    gate: &StopGate,
    running: &'static str,
    aborted: &'static str,
) -> Error {
    if gate.is_stopped() {
        return Error::state(Lifecycle::Stopping, aborted);
    }
    Error::state(Lifecycle::AlreadyStarted, running)
}

/// One stop at a time, and every stop returns once the transport has
/// stopped (see the module docs).
///
/// It also records whether the link was closed on purpose (#3160): set
/// where a stop closes the link ([`Self::mark_closed`]) or as an abort
/// comes, and kept until a start opens the gate again, through a stop
/// cancelled after it closed the link too, unless the link then comes back
/// by itself ([`Self::reopened`], #3173), which it can until the stop's last
/// mark ([`Self::mark_last`]). A stop cancelled before it closed the link
/// leaves it clear: the link still runs. The record lives in the gate's
/// states, so the gate is no larger than before it (every transport holds
/// one, and a node holds its transport by value until it starts).
#[derive(Debug, Default)]
pub(crate) struct StopGate {
    gate: Mutex<Gate>,
}

#[derive(Debug)]
enum Gate {
    /// No stop has finished, and no abort come, since the transport was
    /// made or last started. `closed` once a stop closed the link and was
    /// cancelled after.
    Open { closed: bool },
    /// Aborted, through `&self` (#2617): the transport reads as stopped,
    /// but a stop still runs, to join what the abort didn't wait for. The
    /// link reads as closed on purpose.
    Aborted,
    /// A stop is running; it sends `true` as it ends. `aborted` records an
    /// abort, before the stop or during it, which a cancelled stop keeps;
    /// `closed`, that the stop or an abort closed the link; `last`, that the
    /// stop made its last mark, right before it ends the transport's tasks.
    Stopping {
        running: watch::Receiver<bool>,
        aborted: bool,
        closed: bool,
        last: bool,
    },
    /// A stop finished, which closed the link; the next start opens the
    /// gate again.
    Stopped,
}

// The record of a link closed on purpose costs the gate no room (#3160): a
// larger gate grows every transport, and the futures that hold a node by
// value until it starts. Checked when the crate's tests are built, without
// running one, and not in a user's build: Rust promises no layout for these
// types, and a size saving is not worth a build that stops (#3163).
#[cfg(test)]
const _: () = {
    #[allow(dead_code)]
    enum Before {
        Open,
        Aborted,
        Stopping {
            running: watch::Receiver<bool>,
            aborted: bool,
        },
        Stopped,
    }
    assert!(
        size_of::<StopGate>() == size_of::<Mutex<Before>>(),
        "the closed-on-purpose record must not grow the stop gate"
    );
};

impl Default for Gate {
    fn default() -> Self {
        Self::Open { closed: false }
    }
}

/// The right to run a stop, from [`StopGate::enter`]. Call [`Self::finish`]
/// once the stop is done. Dropped unfinished (the stop was cancelled), it
/// opens the gate again, or leaves it aborted when an abort came before or
/// during the stop, so a waiting or later stop runs what is left. Once the
/// stop has closed the link ([`StopGate::mark_closed`]), the link reads as
/// closed on purpose all the same, until it comes back by itself
/// ([`StopGate::reopened`], #3173).
#[derive(Debug)]
pub(crate) struct Stopping<'a> {
    gate: &'a StopGate,
    done: watch::Sender<bool>,
    finished: bool,
}

impl StopGate {
    fn lock(&self) -> MutexGuard<'_, Gate> {
        self.gate.locked()
    }

    /// The right to stop the transport, or `None` once a stop has finished,
    /// after waiting for one that is running. The waiting holds no lock: it
    /// watches the running stop end, then looks again.
    pub(crate) async fn enter(&self) -> Option<Stopping<'_>> {
        loop {
            let mut running = {
                let mut gate = self.lock();
                match &*gate {
                    Gate::Open { .. } | Gate::Aborted => {
                        let aborted = matches!(*gate, Gate::Aborted);
                        let closed = matches!(*gate, Gate::Aborted | Gate::Open { closed: true });
                        let (done, running) = watch::channel(false);
                        *gate = Gate::Stopping {
                            running,
                            aborted,
                            closed,
                            last: false,
                        };
                        return Some(Stopping {
                            gate: self,
                            done,
                            finished: false,
                        });
                    }
                    Gate::Stopping { running, .. } => running.clone(),
                    Gate::Stopped => return None,
                }
            };
            // Finished, or cancelled (the sender went): either way, look again.
            let _ = running.wait_for(|done| *done).await;
        }
    }

    /// Open the gate for the stop after a new start. A start holds its
    /// transport exclusively, so no stop runs; the gate is reached through
    /// `&self` as BACnet/SC's receive task shares it (#3173).
    pub(crate) fn open(&self) {
        *self.lock() = Gate::default();
    }

    /// Mark the link closed by its owner's stop: called where the stop
    /// closes the receive side, before the receive queue closes (#3160).
    pub(crate) fn mark_closed(&self) {
        let mut gate = self.lock();
        match &mut *gate {
            Gate::Open { closed } | Gate::Stopping { closed, .. } => *closed = true,
            Gate::Aborted | Gate::Stopped => {}
        }
    }

    /// The stop's last mark, right before it ends the transport's tasks,
    /// with nothing awaited between (#3173): from here the link coming back
    /// no longer clears the mark ([`Self::reopened`]).
    pub(crate) fn mark_last(&self) {
        let mut gate = self.lock();
        match &mut *gate {
            Gate::Open { closed } => *closed = true,
            Gate::Stopping { closed, last, .. } => (*closed, *last) = (true, true),
            Gate::Aborted | Gate::Stopped => {}
        }
    }

    /// The link came back by itself, as a BACnet/SC hub link does when a
    /// reconnect succeeds (#3173): forget the marks made before it, as the
    /// link runs again; a stop still under way marks again before it ends
    /// the link's tasks. Checked and cleared under one hold of the lock,
    /// while the gate is open or a stop runs that has not made its last
    /// mark: after that mark, a finished stop's, or an abort's, the mark
    /// stays, so a link that comes back between a stop's last mark and the
    /// end of its tasks still reads as closed on purpose.
    pub(crate) fn reopened(&self) {
        let mut gate = self.lock();
        match &mut *gate {
            Gate::Open { closed }
            | Gate::Stopping {
                closed,
                aborted: false,
                last: false,
                ..
            } => *closed = false,
            _ => {}
        }
    }

    /// Mark an abort (#2617): from now on [`Self::is_stopped`] is true,
    /// and a stop still runs. A stop running goes on, and if it is
    /// cancelled the gate stays aborted; a finished stop stays finished.
    pub(crate) fn abort(&self) {
        let mut gate = self.lock();
        match &mut *gate {
            Gate::Open { .. } => *gate = Gate::Aborted,
            Gate::Stopping {
                aborted, closed, ..
            } => {
                *aborted = true;
                *closed = true;
            }
            Gate::Aborted | Gate::Stopped => {}
        }
    }

    /// Whether an abort came since the last start and no stop has finished
    /// since: a start waits for that stop. Only the test transport asks;
    /// the real ones refuse a start while the aborted tasks are kept.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn is_aborted(&self) -> bool {
        matches!(
            *self.lock(),
            Gate::Aborted | Gate::Stopping { aborted: true, .. }
        )
    }

    /// Whether a stop has closed the link, or an abort come, since the last
    /// start: the link was closed on purpose
    /// ([`TransportPort::closed_on_purpose`](crate::port::TransportPort::closed_on_purpose),
    /// #3160). A stop cancelled after it closed the link counts too, though
    /// the gate is open again for the next stop, until the link comes back
    /// by itself; one cancelled before does not.
    pub(crate) fn closed_on_purpose(&self) -> bool {
        matches!(
            *self.lock(),
            Gate::Open { closed: true }
                | Gate::Stopping { closed: true, .. }
                | Gate::Aborted
                | Gate::Stopped
        )
    }

    /// Whether a stop has finished, or an abort come, since the last start.
    pub(crate) fn is_stopped(&self) -> bool {
        matches!(
            *self.lock(),
            Gate::Stopped | Gate::Aborted | Gate::Stopping { aborted: true, .. }
        )
    }
}

impl Stopping<'_> {
    /// The stop is done: later stops return at once.
    pub(crate) fn finish(mut self) {
        self.finished = true;
    }
}

impl Drop for Stopping<'_> {
    fn drop(&mut self) {
        let mut gate = self.gate.lock();
        let (aborted, closed) = match *gate {
            Gate::Stopping {
                aborted, closed, ..
            } => (aborted, closed),
            // Not reached: only `open` moves the gate out of `Stopping` while
            // this is alive. `open` takes `&self`, so this holds by its
            // callers alone: each is a transport's `start(&mut self)`, which
            // can't run while a stop borrows the transport.
            _ => (false, false),
        };
        *gate = if self.finished {
            Gate::Stopped
        } else if aborted {
            Gate::Aborted
        } else {
            Gate::Open { closed }
        };
        drop(gate);
        // Wakes the stops that wait, which then look at the gate again.
        let _ = self.done.send(true);
    }
}

/// A transport's background tasks, which a stop through `&self` ends.
#[derive(Debug, Default)]
pub(crate) struct Tasks(Mutex<Vec<JoinHandle<()>>>);

impl Tasks {
    fn lock(&self) -> MutexGuard<'_, Vec<JoinHandle<()>>> {
        self.0.locked()
    }

    /// Keep `task`, which a start spawned.
    pub(crate) fn push(&mut self, task: JoinHandle<()>) {
        self.0.get_mut_locked().push(task);
    }

    /// Whether any task is kept: started and not yet stopped.
    pub(crate) fn is_running(&self) -> bool {
        !self.lock().is_empty()
    }

    /// Abort every task, in the order they were kept, without waiting.
    pub(crate) fn abort(&self) {
        for task in self.lock().iter() {
            task.abort();
        }
    }

    /// Abort every task and wait for each to end, in the order they were
    /// kept. A join cancelled part way leaves the task it waited for, and
    /// those after it, kept, for the next stop to join.
    pub(crate) async fn stop(&self) {
        self.abort();
        loop {
            let Some(task) = ({
                let mut tasks = self.lock();
                (!tasks.is_empty()).then(|| tasks.remove(0))
            }) else {
                return;
            };
            let mut waiting = Joining {
                tasks: self,
                task: Some(task),
            };
            if let Some(task) = waiting.task.as_mut() {
                let _ = task.await;
            }
            waiting.task = None;
        }
    }

    /// How many tasks are kept.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().len()
    }

    /// The last task kept, to abort from a test.
    #[cfg(test)]
    pub(crate) fn last_abort_handle(&self) -> tokio::task::AbortHandle {
        self.lock().last().expect("a task is kept").abort_handle()
    }

    /// Every task, taken out for a test to join.
    #[cfg(test)]
    pub(crate) fn take_all(&self) -> Vec<JoinHandle<()>> {
        std::mem::take(&mut *self.lock())
    }
}

/// A task a stop waits for, which goes back first in line if that wait is
/// cancelled.
struct Joining<'a> {
    tasks: &'a Tasks,
    task: Option<JoinHandle<()>>,
}

impl Drop for Joining<'_> {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            self.tasks.lock().insert(0, task);
        }
    }
}

#[cfg(test)]
#[path = "stopping_tests.rs"]
mod tests;
