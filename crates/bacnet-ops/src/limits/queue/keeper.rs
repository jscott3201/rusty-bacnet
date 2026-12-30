//! The task that lives while something waits. It makes the choice anew as a
//! place that waits for one is to go on without it, as a unit whose device
//! is busy claims that, and as a wait ends that nobody else watches; and it
//! waits for the gates that somebody could go with. So one that nobody polls
//! holds up no other. It runs on the runtime of whoever was polled as there
//! was none, and does nothing while that one isn't driven. After the last one
//! that waited has gone it ends with the sleep that it is in.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::task::{Context, Poll, Waker};

use bacnet_types::sync::MutexExt;
use tokio::runtime::Handle;
use tokio::time::{Instant, Sleep};

use super::super::gate::{Acquire, DeviceGate, Queued};
use super::{After, Queue, State, sleeps};

#[derive(Default)]
pub(super) struct Keeper {
    lives: bool,
    /// Until when it sleeps; `None` until it is woken.
    until: Option<Instant>,
    waker: Option<Waker>,
    /// The gates that some could go with now if those were free. One that
    /// waits at a gate in turn may have it, and be polled no more: nothing
    /// says then that it is let go.
    wants: Vec<Arc<DeviceGate>>,
    /// Its places in the semaphores' queues of such gates, one for each: two
    /// would hand each other the permit.
    scouts: Vec<(Arc<DeviceGate>, Acquire)>,
}

impl Keeper {
    /// Some could go now if `gate` were free.
    pub(super) fn wants(&mut self, gate: Arc<DeviceGate>) {
        if !self.wants.iter().any(|wanted| Arc::ptr_eq(wanted, &gate)) {
            self.wants.push(gate);
        }
    }

    /// The choice is made anew, and with it what is wanted.
    pub(super) fn wants_none(&mut self) {
        self.wants.clear();
    }

    /// Its place in the semaphore's queue of `gate`, for a unit that claims
    /// that.
    pub(super) fn scout_of(&mut self, gate: &Arc<DeviceGate>) -> Option<Acquire> {
        let mut scouts = self.scouts.iter();
        let at = scouts.position(|(there, _)| Arc::ptr_eq(there, gate))?;
        Some(self.scouts.swap_remove(at).1)
    }

    fn asks_at(&self, gate: &Arc<DeviceGate>) -> bool {
        self.scouts
            .iter()
            .any(|(there, _)| Arc::ptr_eq(there, gate))
    }
}

impl State {
    /// The keeper asks for no gate that isn't wanted any more. Wake it if it
    /// is to ask for another, or sleeps for too long, or for nothing.
    pub(super) fn wake_keeper(&mut self, after: &mut After) {
        let Keeper { wants, scouts, .. } = &mut self.keeper;
        let wanted = |gate: &Arc<DeviceGate>| wants.iter().any(|there| Arc::ptr_eq(there, gate));
        let left = scouts.extract_if(.., |(gate, _)| !wanted(gate));
        after.acquires.extend(left.map(|(_, acquire)| acquire));
        let until = self.keeper.until;
        let early = |next: Instant| until.is_none_or(|until| next < until);
        let ends = self.entries.is_empty() && until.is_none();
        let keeper = &self.keeper;
        let asks = keeper.wants.iter().any(|gate| !keeper.asks_at(gate));
        if keeper.lives && (ends || asks || self.next.is_some_and(early)) {
            after.wake(&mut self.keeper.waker);
        }
    }

    /// Ask for the gates that are wanted. Whether one is there, for the
    /// choice that is made next.
    fn asks_for_gates(&mut self, cx: &mut Context<'_>) -> bool {
        let Keeper { wants, scouts, .. } = &mut self.keeper;
        for gate in wants.iter() {
            let asked = scouts
                .iter()
                .position(|(there, _)| Arc::ptr_eq(there, gate));
            let queued = match asked {
                Some(at) => Queued::Waits(scouts.swap_remove(at).1),
                None => gate.queued(),
            };
            let permit = match queued {
                Queued::Held(permit) => permit,
                Queued::Waits(mut acquire) => match acquire.as_mut().poll(cx) {
                    Poll::Ready(permit) => permit.ok(),
                    Poll::Pending => {
                        scouts.push((Arc::clone(gate), acquire));
                        None
                    }
                },
            };
            if let Some(permit) = permit {
                self.spare = Some((Arc::clone(gate), permit));
                return true;
            }
        }
        false
    }
}

/// See that the `queue`'s keeper lives. Outside a runtime there is none: only
/// what is polled goes then, and one that has to wait for its place panics as
/// it asks for the time.
pub(super) fn lives(queue: &Arc<Queue>) {
    let state = queue.state.locked();
    if state.keeper.lives || state.entries.is_empty() {
        return;
    }
    drop(state);
    let Ok(runtime) = Handle::try_current() else {
        return;
    };
    // Made here, it panics in the caller's poll where the time isn't enabled,
    // as the caller's own would.
    let timer = Box::pin(tokio::time::sleep_until(Instant::now()));
    // Another may have seen to it since.
    if std::mem::replace(&mut queue.state.locked().keeper.lives, true) {
        return;
    }
    let lives = Lives {
        queue: Arc::downgrade(queue),
    };
    runtime.spawn(keep(lives, Some(timer)));
}

/// While the keeper lives. If its runtime ends before it is done, those that
/// wait are woken, and the next that is polled starts another.
struct Lives {
    queue: Weak<Queue>,
}

impl Drop for Lives {
    fn drop(&mut self) {
        let Some(queue) = self.queue.upgrade() else {
            return;
        };
        let mut state = queue.state.locked();
        let mut after = After::default();
        let Keeper { waker, scouts, .. } = std::mem::take(&mut state.keeper);
        after.wakers.extend(waker);
        after
            .acquires
            .extend(scouts.into_iter().map(|(_, acquire)| acquire));
        for entry in state.entries.values_mut() {
            after.wake(&mut entry.waker);
        }
        queue.finish(state, after);
    }
}

async fn keep(lives: Lives, mut timer: Option<Pin<Box<Sleep>>>) {
    poll_fn(|cx| poll_keep(&lives.queue, &mut timer, cx)).await;
}

fn poll_keep(
    queue: &Weak<Queue>,
    timer: &mut Option<Pin<Box<Sleep>>>,
    cx: &mut Context<'_>,
) -> Poll<()> {
    loop {
        let Some(queue) = queue.upgrade() else {
            return Poll::Ready(());
        };
        let mut state = queue.state.locked();
        if state.entries.is_empty() {
            return Poll::Ready(());
        }
        let mut after = After::default();
        // Whatever this finds, it needn't wake itself.
        let before = state.keeper.waker.take();
        state.look(Instant::now(), None, &mut after);
        while state.asks_for_gates(cx) {
            state.look(Instant::now(), None, &mut after);
        }
        let next = state.next;
        state.keeper.until = next;
        state.keeper.waker = Some(cx.waker().clone());
        queue.finish(state, after);
        drop(before);
        match next {
            Some(next) if sleeps(timer, next, cx).is_ready() => {}
            _ => return Poll::Pending,
        }
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        // The keeper ends, as there is no queue any more.
        let waker = self.state.locked().keeper.waker.take();
        waker.into_iter().for_each(Waker::wake);
    }
}
