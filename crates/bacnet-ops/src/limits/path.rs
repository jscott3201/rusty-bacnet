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
//! the first in order takes it. Another that is polled before leaves it that
//! one for [`GRACE`], as its task may only wait for a thread, and takes it
//! then. One that didn't come in that time is passed over from then on,
//! until it is polled again: so each that nobody polls costs the others that
//! time once.
//!
//! **The order** ([`Rank`]): what a unit that has begun still sends goes
//! first. After that, new units, the application's own requests and those a
//! watch hub sends for its watches go in turn: of the kinds that wait, the
//! one whose last request is longest ago, and in a kind the one that came
//! first. Where nothing went yet a unit is before an own one, and that
//! before a watch's: a person or a routine may wait for it, and a watch can
//! do with an older value. An own one stays before a watch's that came
//! after the last own one had ended, as nothing was owed to that.
//!
//! **A unit waits for one unanswered request at the most.** Once an own
//! request or a watch's was out for [`UNANSWERED`], units are next. The kind
//! that was put off for that goes after one of them, so also before a new
//! request of the kind that went. A unit that goes unanswered puts nobody
//! off, or units to a silent device would stop the others.
//!
//! So neither a scan, nor a routine whose units follow each other without a
//! pause, stops the others. **An own request waits for the one that is out,
//! for the units that have begun, and then, for itself and for each own one
//! that came before it, for one more unit and one of a watch's at the
//! most,** or for two units where such requests go unanswered: one goes
//! after each of those. The same holds for a watch's, with one own request.
//! A unit's first waits so for one own request and one of a watch's, one of
//! them unanswered at the most; but while units that have begun leave
//! pauses, such ones go in each of those. Only this turn has that order. At
//! the rates an own request and a watch's are alike, first come, first
//! served.
//!
//! **A request that hasn't gone yet**, as it waits for its place, loses the
//! turn to one that goes before it, and gives that place back, so none waits
//! at the rate behind a request that only waits itself. It loses it to any
//! other that waits, too, if its place comes and it doesn't go within
//! [`LATE`]: as far as anyone can tell, nobody polls it. Whether it goes or
//! loses the turn is settled in one step ([`PathTurn::goes`]). One that has
//! gone keeps the turn until it is dropped, polled or not. The one that took
//! the turn lets the other's task run before it asks for a place, so it can
//! have that very one ([`Path::turn`]); a place of a request nobody polls
//! stays empty.
//!
//! **What waits at the rate with the turn holds its network up.** Units to
//! other devices that follow each other without a pause can fill the global
//! rate, and leave an own request or a watch's no place (#3270). So while a
//! unit waits for the turn, the one that has it takes its places as that
//! unit's request would, and the unit goes on. With no unit there, the
//! others behind it wait as long as it does.

use std::collections::BTreeMap;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use bacnet_types::sync::MutexExt;
use tokio::time::{Instant, Sleep};

use super::schedule::Class;

/// How long the turn, come free, is left to the first of those that wait
/// before one that comes after it takes it. On more than one thread its
/// task can wait for one while another's runs at once: with tasks that
/// block for 3 ms each on two threads the first was passed over at 1 to
/// 20 ms, and never at this.
const GRACE: Duration = Duration::from_millis(50);

/// How long one that has the turn may be late for its place, for the same
/// reason. It is longer, as that place is lost with the turn.
const LATE: Duration = Duration::from_millis(250);

/// A request out for so long counts as unanswered. Only its caller sees
/// whether it was; a slow answer held the others up as long.
const UNANSWERED: Duration = Duration::from_secs(1);

tokio::task_local! {
    /// When the first request of a watch's job went.
    static WATCH: OnceLock<Instant>;
}

/// Run `future`, whose requests are a watch's: behind a router they let the
/// application's own go first. With its output, when the first of them went,
/// as it may have waited for long before; `None` if none did.
pub(crate) async fn for_a_watch<F: Future>(future: F) -> (F::Output, Option<Instant>) {
    let run = async {
        let output = future.await;
        let went = WATCH.with(|went| went.get().copied());
        (output, went)
    };
    WATCH.scope(OnceLock::new(), run).await
}

/// A request of the running code goes now, wherever to.
pub(super) fn goes_now() {
    // Of a watch's, the first counts.
    let _ = WATCH.try_with(|went| went.set(Instant::now()));
}

/// What a request takes the turn as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    /// A later request of a unit that has begun: before all the others.
    Later,
    /// The first request of a unit.
    First,
    /// Another of the application's own.
    Own,
    /// A watch's ([`for_a_watch`]).
    Watch,
}

impl Rank {
    /// That of a request the running code makes, which takes its places at
    /// the rates as `class`.
    pub(super) fn of(class: Class) -> Self {
        match class {
            Class::Later => Self::Later,
            Class::First => Self::First,
            Class::Other if WATCH.try_with(|_| ()).is_ok() => Self::Watch,
            Class::Other => Self::Own,
        }
    }
}

/// A request that asks for the turn: its rank, and among equals its number,
/// the order they came in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Ask {
    pub(super) rank: Rank,
    /// Unique among the limits' tickets.
    pub(super) number: u64,
}

/// The kinds of requests that go in turn, the next one first.
type Turns = [Rank; 3];

impl Ask {
    /// Where it stands among the others by `turns`, the lowest first.
    fn order(self, turns: &Turns) -> (usize, u64) {
        let turn = turns.iter().position(|rank| *rank == self.rank);
        (turn.map_or(0, |i| i + 1), self.number)
    }
}

/// The path to one network. Its lock is held for a few steps and never
/// across an await; wakers are woken and dropped once it is let go.
#[derive(Default)]
pub(super) struct Path {
    state: Mutex<State>,
}

struct State {
    holder: Option<Holder>,
    /// Until when the turn that is free is left to the first in order.
    left_until: Option<Instant>,
    /// The requests that wait.
    waiting: BTreeMap<Ask, Waiter>,
    turns: Turns,
}

impl Default for State {
    fn default() -> Self {
        Self {
            holder: None,
            left_until: None,
            waiting: BTreeMap::new(),
            turns: [Rank::First, Rank::Own, Rank::Watch],
        }
    }
}

/// The request that has the turn.
struct Holder {
    ask: Ask,
    /// When it went, or is about to; of two that have the turn one after
    /// the other, when the last one did.
    gone: Option<Instant>,
    /// When it is to be polled next: as its place comes, once it has one.
    due: Instant,
    /// Wakes it as it loses the turn, or as a unit begins to wait for that.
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
    /// Whose the turn is for `ask`, which is polled `now`.
    fn whose(&mut self, ask: Ask, now: Instant) -> Whose {
        let turns = self.turns;
        let goes_before = |other: &Ask| other.order(&turns) < ask.order(&turns);
        let left_until = match &self.holder {
            None => self.left_until,
            Some(holder) if holder.gone.is_some() || holder.ask == ask => return Whose::Held,
            Some(holder) if !goes_before(&holder.ask) => return Whose::Mine,
            Some(holder) => match holder.due + LATE {
                until if until > now => return Whose::Another(until),
                // It didn't come.
                until => Some(until + GRACE),
            },
        };
        let waiting = self.waiting.iter_mut();
        let mut before = waiting.filter(|(other, w)| !w.absent && goes_before(other));
        match left_until.filter(|until| *until > now) {
            Some(until) if before.next().is_some() => Whose::Another(until),
            _ => {
                before.for_each(|(_, waiter)| waiter.absent = true);
                Whose::Mine
            }
        }
    }

    /// The request `ask`, which went and was out for `time`, has ended: its
    /// kind is the last to go now. A unit goes next if it wasn't one and
    /// went unanswered, and the other kind keeps its turn after that.
    fn ended(&mut self, ask: Ask, time: Duration) {
        // Each request of a unit is one of the units' turn.
        let went = ask.rank.max(Rank::First);
        self.goes_last(went);
        // With none of a watch's waiting, an own one went ahead of none.
        if went == Rank::Own && !self.waiting.keys().any(|other| other.rank == Rank::Watch) {
            self.goes_last(Rank::Watch);
        }
        if went != Rank::First && time >= UNANSWERED {
            self.turns.sort_by_key(|rank| *rank != Rank::First);
        }
    }

    fn goes_last(&mut self, kind: Rank) {
        // Stable, so the others keep their order.
        self.turns.sort_by_key(|rank| *rank == kind);
    }

    /// Whether a unit that hasn't begun waits while `ask`, which is no
    /// unit's, has the turn.
    fn unit_waits(&self, ask: Ask) -> bool {
        let first = |(other, waiter): (&Ask, &Waiter)| other.rank == Rank::First && !waiter.absent;
        ask.rank > Rank::First && self.waiting.iter().any(first)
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
    /// Until then that of one that goes before it: free, or in the hands
    /// of one that hasn't gone.
    Another(Instant),
    /// Another request's, which has gone.
    Held,
}

impl Path {
    /// Wait for the turn, for `ask`. Taken from another request, that has
    /// had the time to give its place back.
    pub(super) async fn turn(self: &Arc<Self>, ask: Ask) -> PathTurn {
        let taken = self.wait(ask, true).await;
        let turn = PathTurn {
            path: Arc::clone(self),
            ask,
        };
        if taken {
            tokio::task::yield_now().await;
        }
        turn
    }

    /// Wait until `ask` could take the turn, and leave it.
    pub(super) async fn could_take(&self, ask: Ask) {
        self.wait(ask, false).await;
    }

    /// Wait until the turn is that of `ask`, and `take` it if so. Whether
    /// another lost it.
    async fn wait(&self, ask: Ask, take: bool) -> bool {
        let leaves = Leaves { path: self, ask };
        let mut timer = None;
        let taken = poll_fn(|cx| self.poll_turn(cx, (ask, take), &mut timer)).await;
        // No waiter any more, and maybe the holder.
        std::mem::forget(leaves);
        taken
    }

    fn poll_turn(
        &self,
        cx: &mut Context<'_>,
        (ask, take): (Ask, bool),
        timer: &mut Option<Pin<Box<Sleep>>>,
    ) -> Poll<bool> {
        loop {
            let mut state = self.state.locked();
            let now = Instant::now();
            let until = match state.whose(ask, now) {
                Whose::Mine => {
                    let waited = state.waiting.remove(&ask);
                    let (lost, woken) = match take {
                        true => {
                            let holder = Holder {
                                ask,
                                gone: None,
                                due: now,
                                waker: None,
                            };
                            (state.holder.replace(holder), Vec::new())
                        }
                        // They may have left the turn to this one.
                        false => (None, state.asleep()),
                    };
                    drop(state);
                    drop(waited);
                    let taken = lost.is_some();
                    let lost = lost.and_then(|holder| holder.waker);
                    woken.into_iter().chain(lost).for_each(Waker::wake);
                    return Poll::Ready(taken);
                }
                Whose::Another(until) => Some(until),
                Whose::Held => None,
            };
            let waiter = state.waiting.entry(ask).or_default();
            waiter.absent = false;
            let waited = waiter.waker.replace(cx.waker().clone());
            let holder = state.holder.as_mut().filter(|h| h.gone.is_none());
            let hurried = match ask.rank {
                Rank::First => holder.and_then(|holder| holder.waker.take()),
                _ => None,
            };
            drop(state);
            drop(waited);
            hurried.into_iter().for_each(Waker::wake);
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

    /// `ask` gives up what it has here: its wait, or the turn, unless it is
    /// `kept` by one that has gone. Everyone who waits is woken if the turn
    /// is free.
    fn give_up(&self, ask: Ask, kept: bool) {
        let mut state = self.state.locked();
        let waited = state.waiting.remove(&ask);
        let held = state
            .holder
            .take_if(|holder| holder.ask == ask && !(kept && holder.gone.is_some()));
        if let Some(holder) = &held {
            let now = Instant::now();
            state.left_until = Some(now + GRACE);
            if let Some(gone) = holder.gone {
                state.ended(ask, now.saturating_duration_since(gone));
            }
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
}

/// A waiter, until its wait ends: dropped before, it leaves.
struct Leaves<'a> {
    path: &'a Path,
    ask: Ask,
}

impl Drop for Leaves<'_> {
    fn drop(&mut self) {
        self.path.give_up(self.ask, true);
    }
}

/// A request's turn on its path, given back as this is dropped.
pub(super) struct PathTurn {
    path: Arc<Path>,
    ask: Ask,
}

impl PathTurn {
    /// What the request took it as.
    pub(super) fn ask(&self) -> Ask {
        self.ask
    }

    /// The request, which hasn't gone, waits for a place that comes `at`
    /// then. Those who sleep until the one it said before came learn of one
    /// that is earlier.
    pub(super) fn comes(&self, at: Instant) {
        let mut state = self.path.state.locked();
        let held = state.holder.as_mut().filter(|h| h.ask == self.ask);
        let before = held.map(|holder| std::mem::replace(&mut holder.due, at));
        let woken = match before.is_some_and(|before| at < before) {
            true => state.asleep(),
            false => Vec::new(),
        };
        drop(state);
        woken.into_iter().for_each(Waker::wake);
    }

    /// Whether a unit waits for the turn that this one, which is no unit's,
    /// has.
    pub(super) fn unit_waits(&self) -> bool {
        self.path.state.locked().unit_waits(self.ask)
    }

    /// Whether another took the turn.
    pub(super) fn is_lost(&self) -> bool {
        !self.held(|_| {})
    }

    /// The request goes now, or another one that the turn was kept for. It
    /// keeps the turn from here on; false when it lost it.
    pub(super) fn goes(&self) -> bool {
        self.held(|holder| holder.gone = Some(Instant::now()))
    }

    /// Do `f` to what holds the turn, if this still does; whether it does.
    fn held(&self, f: impl FnOnce(&mut Holder)) -> bool {
        let mut state = self.path.state.locked();
        let held = state.holder.as_mut().filter(|h| h.ask == self.ask);
        held.map(f).is_some()
    }

    /// Ready once the turn is lost, or a unit waits for it and the place
    /// that was booked for `none` of them hasn't come.
    pub(super) fn interrupted(&self, none: bool) -> impl Future<Output = ()> {
        poll_fn(move |cx| {
            let mut state = self.path.state.locked();
            let hurried = none && state.unit_waits(self.ask);
            let held = state.holder.as_mut().filter(|h| h.ask == self.ask);
            let Some(holder) = held.filter(|h| !hurried || h.due <= Instant::now()) else {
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
        self.path.give_up(self.ask, false);
    }
}

#[cfg(test)]
impl Path {
    /// As if a unit's request had just ended.
    pub(super) fn unit_went(&self) {
        self.state.locked().goes_last(Rank::First);
    }

    /// Whether nobody has the turn or waits for it.
    pub(super) fn is_idle(&self) -> bool {
        let state = self.state.locked();
        state.holder.is_none() && state.waiting.is_empty()
    }
}

#[cfg(test)]
#[path = "path_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "path_kinds_tests.rs"]
mod kinds_tests;

#[cfg(test)]
#[path = "path_places_tests.rs"]
mod places_tests;

#[cfg(test)]
#[path = "path_unanswered_tests.rs"]
mod unanswered_tests;
