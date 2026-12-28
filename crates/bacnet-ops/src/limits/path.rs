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
//! **Who goes next** ([`Rank`]), and what each waits for at the most, after
//! the request that is out:
//!
//! 1. What a unit that has begun still sends goes before all others. They
//!    wait for it, but one goes in each pause that it leaves.
//! 2. New units, the application's own requests and those a watch hub sends
//!    for its watches go **in turn**: of the kinds that wait, the one whose
//!    last request is longest ago, and in a kind the one that came first.
//!    So each waits for one request of both other kinds, for itself and for
//!    each of its own kind that came before it. Where nothing went yet a
//!    unit is before an own one, and that before a watch's: a person or a
//!    routine may wait for it, and a watch can do with an older value. An
//!    own one stays before a watch's that came after the last own one had
//!    ended, as nothing was owed to that.
//! 3. After an own request or a watch's that was out for [`UNANSWERED`] a
//!    unit is next, and then the kind that was put off for it. So a unit
//!    waits for one unanswered request at the most, and the others for a
//!    second unit where such requests go unanswered. A unit's own puts nobody
//!    off, or units to a silent device would stop the others.
//! 4. In the watches' turn those to devices that answer ([`Rank::Watch`])
//!    and those for what may not answer, once **due**, go in turn as well.
//!    So a poll of a device that answers waits for one such ask, for itself
//!    and for each poll that came before it. That is one in all as long as no
//!    application uses the path, as one becomes due at a time. Beside own
//!    requests that keep such asks from their devices several can be due.
//! 5. Of those that are due, one to a device in doubt ([`Rank::Doubt`]) and
//!    one for what is known not to answer ([`Rank::Silent`]) go in turn, one
//!    in doubt first where neither went. So one in doubt waits for one
//!    silent ask, for itself and for each in doubt that came before it, and
//!    not for every silent one that did. And a device that keeps losing
//!    answers leaves the silent ones every second turn.
//!
//! So neither a scan, nor a routine whose units follow each other without a
//! pause, nor any number of silent devices stops the others. Only this turn
//! has that order. At the rates an own request and a watch's are alike,
//! first come, first served.
//!
//! **One for what may not answer is due after a wait**, [`QUIET`] times as
//! long as the last such one was out: together they take a quarter of the
//! path's time at the most, however many there are. One in doubt goes before
//! that if nobody else waits. A request to a device that answered until then
//! begins such a wait too, as it goes unanswered, if none is on. It makes
//! none longer, nor does one that waited for none: a device that loses an
//! answer now and then would keep the silent ones from being asked. The
//! application's own requests and units neither begin one nor wait for one.
//!
//! **One wait makes one due.** Such a request waits without its device's
//! gate, and may have to wait for that behind others once it is due
//! ([`pace`](super::pace)). It stays due, as an application that reads the
//! device without a pause would keep it out for good otherwise. But the wait
//! of the others begins again as soon as it is due, and not as it goes: else
//! all whose gates an application has would be due at once, and go in a row
//! later. If it goes in that wait, the others wait [`QUIET`] times as long
//! as it was out, and if it goes in a later one, that is added to what is
//! left. One that nobody polls, or whose gate never comes, holds up the
//! others for one wait: three times as long as the last that went unanswered
//! was out. One that is dropped doesn't.
//!
//! **A unit waits for one timeout of a hub's request at the most** if it was
//! there as that went: the hub sends one that may go more often than its
//! device needs no more often than that while a unit waits
//! ([`Turn::unit_waits`](super::Turn::unit_waits)). An own request may be
//! sent as often as its caller has it.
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
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use bacnet_types::sync::MutexExt;
use tokio::sync::watch;
use tokio::time::{Instant, Sleep};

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

/// How many times as long as a request to a device that may not answer took
/// the next one to such a device waits.
const QUIET: u32 = 3;

/// What a request takes the turn as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    /// A later request of a unit that has begun: before all the others.
    Later,
    /// The first request of a unit.
    First,
    /// Another of the application's own.
    Own,
    /// A watch hub's, to a device that answered its last one.
    Watch,
    /// [`Doubt`](Self::Doubt) once it is due.
    DoubtDue,
    /// [`Silent`](Self::Silent) once it is due.
    SilentDue,
    /// A watch hub's, to a device in doubt: its last one wasn't answered, or
    /// it has answered none yet.
    Doubt,
    /// A watch hub's, for what is known not to answer: a silent device, or a
    /// silent object of one that answers.
    Silent,
}

impl Rank {
    /// The kind it goes in turn as; `None` for one that goes before all.
    fn kind(self) -> Option<Self> {
        match self {
            Self::Later => None,
            Self::First | Self::Own => Some(self),
            _ => Some(Self::Watch),
        }
    }

    /// Whether it is for what may not answer.
    fn is_doubtful(self) -> bool {
        self > Self::Watch
    }

    /// Whether it is for what is known not to.
    fn is_silent(self) -> bool {
        matches!(self, Self::SilentDue | Self::Silent)
    }

    /// Whether it waits for others like it.
    fn waits(self) -> bool {
        self != self.due()
    }

    /// The same once it is due.
    pub(super) fn due(self) -> Self {
        match self {
            Self::Doubt => Self::DoubtDue,
            Self::Silent => Self::SilentDue,
            other => other,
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

/// What the order depends on at one moment.
#[derive(Clone, Copy)]
struct Order {
    turns: Turns,
    among: Among,
    /// Those for what may not answer wait.
    quiet: bool,
}

/// Which of a watch's requests go next.
#[derive(Clone, Copy, Default)]
struct Among {
    /// The last that went was for what may not answer.
    doubtful_went: bool,
    /// Of those, the last that went or was due was one in doubt.
    silent_next: bool,
}

impl Among {
    /// The place of `rank` in the watches' turn.
    fn place(self, rank: Rank) -> usize {
        match rank.is_doubtful() {
            true => 1 + usize::from(rank.is_silent() != self.silent_next),
            false if self.doubtful_went => 0,
            false => 3,
        }
    }
}

impl Order {
    /// Where `ask` stands among the others, the lowest first; `None` for one
    /// that can't go yet, waits it alone or not.
    fn place(&self, ask: Ask) -> Option<(usize, usize, u64)> {
        let rank = ask.rank;
        let turn = match (rank, rank.kind()) {
            (Rank::Silent, _) if self.quiet => return None,
            // After all others.
            (Rank::Doubt, _) if self.quiet => self.turns.len() + 1,
            (_, None) => 0,
            (_, Some(kind)) => 1 + self.turns.iter().position(|rank| *rank == kind)?,
        };
        Some((turn, self.among.place(rank), ask.number))
    }
}

/// The path to one network. Its lock is held for a few steps and never
/// across an await; wakers are woken and dropped once it is let go.
#[derive(Default)]
pub(super) struct Path {
    state: Mutex<State>,
    /// Told each time a silent device there answers again.
    back: watch::Sender<()>,
}

struct State {
    holder: Option<Holder>,
    /// Until when the turn that is free is left to the first in order.
    left_until: Option<Instant>,
    /// The requests that wait.
    waiting: BTreeMap<Ask, Waiter>,
    turns: Turns,
    among: Among,
    /// The end of the wait after the last request for what may not answer.
    quiet_until: Option<Instant>,
    /// The number of the last such one that was due, while it hasn't gone,
    /// and the end of the wait that began with that.
    due: Option<(u64, Instant)>,
    /// How long the last such one that went unanswered was out.
    lost: Duration,
}

impl Default for State {
    fn default() -> Self {
        Self {
            holder: None,
            left_until: None,
            waiting: BTreeMap::new(),
            turns: [Rank::First, Rank::Own, Rank::Watch],
            among: Among::default(),
            quiet_until: None,
            due: None,
            lost: UNANSWERED,
        }
    }
}

/// The request that has the turn.
struct Holder {
    ask: Ask,
    /// When it went, or is about to; of two that have the turn one after
    /// the other, when the last one did.
    gone: Option<Instant>,
    /// The device left the hub's request unanswered.
    unanswered: bool,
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
        let holder = self.holder.as_ref();
        if holder.is_some_and(|holder| holder.gone.is_some() || holder.ask == ask) {
            return Whose::Held;
        }
        let (quiet, over) = match self.quiet() {
            Some(until) if until > now => (Some(until), None),
            until => (None, until),
        };
        let order = Order {
            turns: self.turns,
            among: self.among,
            quiet: quiet.is_some(),
        };
        let Some(own) = order.place(ask) else {
            return Whose::Another(quiet.unwrap_or(now));
        };
        let goes_before = |other: &Ask| order.place(*other).is_some_and(|other| other < own);
        let left_until = match holder {
            // Free, or free since then for those that had to wait.
            None => self.left_until.max(over.map(|over| over + GRACE)),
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

    /// The end of the wait of those for what may not answer.
    fn quiet(&self) -> Option<Instant> {
        self.quiet_until.max(self.due.map(|(_, until)| until))
    }

    /// The end of the wait that is on `now`. With none on `ask` is due, if
    /// it is one that waited for that, and the wait of the others begins.
    fn makes_due(&mut self, ask: Ask, now: Instant) -> Option<Instant> {
        let on = self.quiet().filter(|until| *until > now);
        if on.is_none() && ask.rank.waits() {
            self.due = Some((ask.number, now + QUIET * self.lost));
            self.among.silent_next = !ask.rank.is_silent();
        }
        on
    }

    /// `ask` has the turn from `now`. The one it takes it from, which hadn't
    /// gone.
    fn take(&mut self, ask: Ask, now: Instant) -> Option<Holder> {
        self.holder.replace(Holder {
            ask,
            gone: None,
            unanswered: false,
            due: now,
            waker: None,
        })
    }

    /// The request of `holder`, which went at `gone`, has ended `now`: its
    /// kind is the last to go. A unit goes next if it wasn't one and went
    /// unanswered, and the other kind keeps its turn after that. After one
    /// for what may not answer, the next such waits.
    fn ended(&mut self, holder: &Holder, gone: Instant, now: Instant) {
        let time = now.saturating_duration_since(gone);
        // Each request of a unit is one of the units' turn.
        let went = holder.ask.rank.kind().unwrap_or(Rank::First);
        self.goes_last(went);
        let of_a_watch = |other: &Ask| other.rank.kind() == Some(Rank::Watch);
        // With none of a watch's waiting, an own one went ahead of none.
        if went == Rank::Own && !self.waiting.keys().any(of_a_watch) {
            self.goes_last(Rank::Watch);
        }
        if went != Rank::First && time >= UNANSWERED {
            self.turns.sort_by_key(|rank| *rank != Rank::First);
        }
        let rank = holder.ask.rank;
        if went == Rank::Watch {
            self.among.doubtful_went = rank.is_doubtful();
        }
        if rank.is_doubtful() {
            self.among.silent_next = !rank.is_silent();
        }
        if rank.is_doubtful() || (holder.unanswered && went == Rank::Watch) {
            let wait = (QUIET + 1) * time;
            self.quiet_until = match self.quiet_until.filter(|until| *until > gone) {
                // One that was due before counts as if it had gone at the
                // end of the wait that is on.
                Some(until) if rank.is_doubtful() && !rank.waits() => Some(until + wait),
                // Any other took no turn of theirs.
                Some(until) => Some(until),
                None => Some(gone + wait),
            };
            if holder.unanswered || time >= UNANSWERED {
                self.lost = time;
            }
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
    /// Not its own until then at least: it is that of one that goes before
    /// it, free or in the hands of one that hasn't gone, or `ask` is one that
    /// waits until then in any case.
    Another(Instant),
    /// Another request's, which has gone.
    Held,
}

impl Path {
    /// Wait for the turn, for `ask`. Taken from another request, that has
    /// had the time to give its place back.
    pub(super) async fn turn(self: &Arc<Self>, ask: Ask) -> PathTurn {
        let (taken, _) = self.wait(ask, true).await;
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

    /// [`could_take`](Self::could_take), for one for what may not answer. It
    /// is due then, or it could go only as nobody else waits, and that until
    /// the end of the wait that is on.
    pub(super) async fn due(&self, ask: Ask) -> Result<Due<'_>, Instant> {
        let (_, until) = self.wait(ask, false).await;
        let number = ask.number;
        until.map_or(Ok(Due { path: self, number }), Err)
    }

    /// The turn, for `ask`, if it could take it now. Taken from another
    /// request, that has had the time to give its place back.
    pub(super) async fn turn_now(self: &Arc<Self>, ask: Ask) -> Option<PathTurn> {
        let lost = {
            let mut state = self.state.locked();
            let now = Instant::now();
            match state.whose(ask, now) {
                Whose::Mine => state.take(ask, now),
                Whose::Another(_) | Whose::Held => return None,
            }
        };
        let turn = PathTurn {
            path: Arc::clone(self),
            ask,
        };
        if let Some(lost) = lost {
            lost.waker.into_iter().for_each(Waker::wake);
            tokio::task::yield_now().await;
        }
        Some(turn)
    }

    /// The end of the wait of those for what may not answer, if that is on.
    pub(super) fn quiet_until(&self) -> Option<Instant> {
        let until = self.state.locked().quiet();
        until.filter(|until| *until > Instant::now())
    }

    /// A silent device there answers again.
    pub(super) fn answers_again(&self) {
        self.back.send_replace(());
    }

    /// Told of each silent device there that answers again from now on.
    pub(super) fn back(&self) -> watch::Receiver<()> {
        self.back.subscribe()
    }

    /// Wait until the turn is that of `ask`, and `take` it if so. Whether
    /// another lost it, and what [`State::makes_due`] says if it is left.
    async fn wait(&self, ask: Ask, take: bool) -> (bool, Option<Instant>) {
        let leaves = Leaves { path: self, ask };
        let mut timer = None;
        let waited = poll_fn(|cx| self.poll_turn(cx, (ask, take), &mut timer)).await;
        // No waiter any more, and maybe the holder.
        std::mem::forget(leaves);
        waited
    }

    fn poll_turn(
        &self,
        cx: &mut Context<'_>,
        (ask, take): (Ask, bool),
        timer: &mut Option<Pin<Box<Sleep>>>,
    ) -> Poll<(bool, Option<Instant>)> {
        loop {
            let mut state = self.state.locked();
            let now = Instant::now();
            let until = match state.whose(ask, now) {
                Whose::Mine => {
                    let waited = state.waiting.remove(&ask);
                    let (lost, until, woken) = match take {
                        true => (state.take(ask, now), None, Vec::new()),
                        // They may have left the turn to this one.
                        false => (None, state.makes_due(ask, now), state.asleep()),
                    };
                    drop(state);
                    drop(waited);
                    let taken = lost.is_some();
                    let lost = lost.and_then(|holder| holder.waker);
                    woken.into_iter().chain(lost).for_each(Waker::wake);
                    return Poll::Ready((taken, until));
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
                state.ended(holder, gone, now);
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

/// One for what may not answer that is due, until it has gone or is dropped:
/// the wait that began for the others with that ends then, or by itself.
pub(super) struct Due<'a> {
    path: &'a Path,
    number: u64,
}

impl Drop for Due<'_> {
    fn drop(&mut self) {
        let mut state = self.path.state.locked();
        let due = state.due.take_if(|(number, _)| *number == self.number);
        let gone = state.holder.as_ref().is_some_and(|h| h.gone.is_some());
        // Those who sleep are woken as the one that has gone ends.
        if due.is_none() || gone {
            return;
        }
        state.left_until = Some(Instant::now() + GRACE);
        let woken = state.asleep();
        drop(state);
        woken.into_iter().for_each(Waker::wake);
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

    /// The device left the request, which went, unanswered.
    pub(super) fn unanswered(&self) {
        self.held(|holder| holder.unanswered = true);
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
#[path = "path_doubt_tests.rs"]
mod doubt_tests;

#[cfg(test)]
#[path = "path_among_tests.rs"]
mod among_tests;

#[cfg(test)]
#[path = "path_patient_tests.rs"]
mod patient_tests;

#[cfg(test)]
#[path = "path_places_tests.rs"]
mod places_tests;

#[cfg(test)]
#[path = "path_random_tests.rs"]
mod random_tests;

#[cfg(test)]
#[path = "path_unanswered_tests.rs"]
mod unanswered_tests;
