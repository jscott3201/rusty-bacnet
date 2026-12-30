//! The requests that wait for a place, all in one queue: **who goes is
//! chosen as a place comes** (#3237, #3270), at the global rate, at its
//! network's, and on the path behind a router ([`path`](super::path)) in one
//! step. No place is booked ahead, so one that is dropped, or an overlay
//! that comes or goes, leaves none empty.
//!
//! **In the queue** is a request with its caller's token and its device's
//! gate; only that one could go, and counts as waiting. A new unit is there
//! without the gate: it takes that as its place comes, so that the device's
//! other requests go meanwhile as if no unit waited. A watch hub's request
//! for what may not answer waits without the gate until it is due, and one of
//! an application's own to a silent device while it gives way.
//!
//! **Units have half of the places while others wait.** A place that a unit
//! takes while another could have gone is owed to those, and a new unit goes
//! only when nothing is owed, or while none of them can. Then what the two
//! units took isn't added up, so that no debt grows with the time that units
//! follow one another ([`Rate`]). One that has begun goes on first, but after
//! [`ROW`] places of units in a row another goes between, and after each one
//! while an urgent renewal could go. A renewal pays nothing of what is owed,
//! and its place isn't that other's. Nothing is owed any more once a place
//! comes and no other waits for it, and no place stays empty for a debt. Both
//! rates count for themselves. A unit that a younger one went before has its
//! turn at places that are owed too, or it could wait without an end (#3290).
//! So could a request that takes no turn, on a network that units keep free
//! of others: one that a new unit there went before goes before the next, and
//! after a row of a long unit's places it goes between two of them. It has its
//! turn at places that are owed too, if the network has no rate of its own
//! (#3297). If it has one, that request and the renewals there can wait until
//! all is paid at the global rate ([`renewals`](super::renewals)).
//! [`State::choose`] has the order.
//!
//! **Renewals** of subscriptions have three of four of the others' places
//! while more wait ([`renewals`](super::renewals), #3241).
//!
//! **A unit's device.** As the unit's place comes, it takes the gate if nobody
//! is out on it: it is free, or held by a request that waits here, which then
//! goes back to the gate, ahead of the others there and with its number. That
//! one lets no second unit go before it so. If the gate is busy the place
//! goes to the next in order, and [`CLAIMS`] later the unit claims the gate:
//! all but the one that is out give way to it then.
//!
//! **Only the one that is chosen is woken.** It waits for its place itself
//! and takes it in its own poll, checked under the lock. One left in a
//! `select!` or a stream while its caller awaits something else would else
//! hold up the others. A place that has come waits for it for [`GRACE`], and
//! for twice as long each further time that a place went on without it; one
//! that was passed over five times is woken, but no place waits for it any
//! more: it goes when it is polled while one is free. As the chosen one was
//! late the next [`AT_ONCE`] are asked at the same time, and the place is
//! that of the first that comes: so any number that nobody polls costs the
//! others that time once. One that comes back has its number still.
//!
//! **The locks.** A unit's own, then a gate's semaphore, then this one, held
//! for a few steps and never across an await. Wakers are woken and permits
//! let go once it is let go.

mod choice;
mod keeper;
pub(super) mod renewals;
mod turns;

use std::collections::{BTreeSet, HashMap};
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use bacnet_types::sync::MutexExt;
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::{Instant, Sleep};

use self::choice::Choice;
use self::keeper::Keeper;
use self::renewals::{InLine, Lost};
use super::gate::{Acquire, DeviceGate, Holds};
use super::path::{Note, Path, Rank};
use super::rates::{Layer, Meter, Networks, Rate, Spacings};
use super::renewals::Renewal;
use super::{TogetherError, hub};

/// How long a place that has come waits for the one that it was given to. On
/// more than one thread its task can wait for one: with tasks that block for
/// 3 ms each on two threads it was up to 20 ms late, and never this.
pub(super) const GRACE: Duration = Duration::from_millis(50);

/// How many are asked at the same time, as the one that was given a place was
/// late for it.
const AT_ONCE: usize = 64;

/// After so many places of units in a row one that is no unit's goes, but for
/// [an urgent renewal](renewals::is_full).
const ROW: u32 = 8;

/// How long after its turn came a unit claims its device's gate, if that is
/// busy.
const CLAIMS: Duration = Duration::from_secs(1);

/// Where a request is in line: by its rank, and among equals by its number,
/// the order they came in, but for urgent renewals. Two may have the same
/// number, but not the same `id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    rank: Rank,
    /// The end of its subscription, for an [urgent](Rank::Urgent) renewal:
    /// the one that ends first goes first.
    ends: Option<Instant>,
    number: u64,
    id: u64,
}

/// What a request asks for a place as.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ask {
    /// `None` for one to no single network.
    pub(super) network: Option<u16>,
    pub(super) rank: Rank,
    pub(super) number: u64,
    /// It is an agent's, for the meter.
    pub(super) agent: bool,
}

/// What a waiting request has of its device's gate.
enum Hold {
    /// Nothing that is the queue's: its unit has the gate, or its turn, or
    /// it needs none.
    Nothing,
    /// The gate; `None` only for a semaphore somebody closed.
    Single(Option<OwnedSemaphorePermit>),
    /// Its unit, or it as a renewal, will take the gate as its place comes.
    InLine,
    /// Its unit has claimed the gate, and waits for it in the semaphore's
    /// queue.
    Claiming(Acquire),
    /// Its unit has it; `None` only for a semaphore somebody closed.
    Claimed(Option<OwnedSemaphorePermit>),
}

/// How far a request is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// It waits for its place, or as an ask that isn't due.
    Waits,
    /// A place went on without it: it isn't in line until it is polled. If it
    /// was only asked then, among others, since when.
    Absent(Option<Instant>),
    /// It gives way as its device is silent.
    Held,
    /// Its unit goes on, once it has its new gate.
    AtGate,
    /// It has left the queue and doesn't know yet.
    Left(Left),
}

/// Why a request left the queue without a place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Left {
    /// It is to wait for its device's gate, again or as it is due.
    Back,
    /// The same, as a renewal took that.
    Aside,
    /// Another unit has the gate that it can't wait for.
    Refused,
}

/// Whom a request that waits for its place let go first at its device's gate.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct GaveWay {
    /// A unit: it does so no more before that claims the gate.
    pub(super) to_unit: bool,
    /// What the device's renewals cost it.
    pub(super) lost: Lost,
}

/// A request that waits.
struct Entry {
    key: Key,
    network: Option<u16>,
    gate: Option<Arc<DeviceGate>>,
    hold: Hold,
    stage: Stage,
    agent: bool,
    /// How often a place went on without it.
    times: u32,
    gave: GaveWay,
    /// What it is to renew, as a renewal.
    renewal: Option<Renewal>,
    /// Its wait for others like it is over.
    due: bool,
    /// Its unit is refused rather than to wait for another's.
    nested: bool,
    /// A younger unit began before this one's.
    overtaken: bool,
    /// Its unit took the gate from one that could have gone in its place.
    went_ahead: bool,
    /// Whose device's gate it took, as a renewal: it goes in the place of
    /// that, which wouldn't be there without it.
    instead_of: Option<Key>,
    /// Its unit, for which its network is kept, let a renewal go first there.
    let_go: bool,
    /// When its turn came and its device's gate was busy.
    came: Option<Instant>,
    /// Since when its unit has had the gate and a place there.
    begun: Option<Instant>,
    waker: Option<Waker>,
    /// The task that watches for a unit that nobody may poll.
    watcher: Option<Waker>,
}

impl Entry {
    fn new(asks: Ask, id: u64, gate: Option<&Arc<DeviceGate>>, hold: Hold) -> Self {
        Self {
            key: Key {
                rank: asks.rank,
                ends: None,
                number: asks.number,
                id,
            },
            network: asks.network,
            gate: gate.cloned(),
            hold,
            stage: Stage::Waits,
            agent: asks.agent,
            times: 0,
            gave: GaveWay::default(),
            renewal: None,
            due: false,
            nested: false,
            overtaken: false,
            went_ahead: false,
            instead_of: None,
            let_go: false,
            came: None,
            begun: None,
            waker: None,
            watcher: None,
        }
    }
}

/// The requests to one network, by where they are in line.
#[derive(Default)]
struct Lane {
    rate: Rate,
    /// `None` for the local one, and for requests to no single network.
    path: Option<Box<Path>>,
    /// Those that are in the queue.
    waiting: BTreeSet<Key>,
    /// Those that a place went on without.
    absent: BTreeSet<Key>,
    /// The renewals that are in the queue. Unlike those of `waiting` they may
    /// be unable to go, as their devices are busy, and count only if they are
    /// not ([`State::renewal`]).
    renewals: BTreeSet<Key>,
    /// Those that wait for others like them, without a gate.
    asks: BTreeSet<Key>,
    /// Those that give way as their devices are silent.
    held: BTreeSet<Key>,
    /// Own requests to silent devices give way, and all of `waiting` that
    /// are such did so but these, which came since.
    gives_way: bool,
    fresh: Vec<Key>,
    /// The last number given out as a new unit went here, until one that takes
    /// no turn goes: those of them with a lower one were there then.
    passed: Option<u64>,
}

/// Those of `keys` that wait as `rank`, in order.
fn of(keys: &BTreeSet<Key>, rank: Rank) -> impl Iterator<Item = &Key> {
    let key = |number| Key {
        rank,
        ends: None,
        number,
        id: number,
    };
    keys.range(key(0)..=key(u64::MAX))
}

impl Lane {
    /// The first of those in the queue as `rank`.
    fn head(&self, rank: Rank) -> Option<Key> {
        of(&self.waiting, rank).next().copied()
    }

    /// Whether any waits here as one of `ranks`, however long ago it was
    /// polled last.
    fn any_waits(&self, ranks: &[Rank]) -> bool {
        let any = |keys| ranks.iter().any(|rank| of(keys, *rank).next().is_some());
        any(&self.waiting) || any(&self.absent)
    }

    /// Where one with `key` waits.
    fn home(&mut self, key: Key) -> &mut BTreeSet<Key> {
        match key.rank {
            rank if rank.waits() => &mut self.asks,
            rank if rank.is_renewal() => &mut self.renewals,
            _ => &mut self.waiting,
        }
    }

    /// The one with `key` is in line there from here on.
    fn comes(&mut self, key: Key) {
        self.home(key).insert(key);
        if self.gives_way && key.rank == Rank::Own {
            self.fresh.push(key);
        }
    }
}

/// The one that a place was given to.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Chosen {
    id: u64,
    at: Instant,
    /// Since when the place waits for it.
    since: Option<Instant>,
    /// The unit that it [goes before](Choice::before).
    before: Option<u64>,
    /// The place is another's turn, [given](Choice::given) to it.
    given: bool,
}

/// All that wait, and what they wait for.
pub(super) struct State {
    spacings: Spacings,
    all: Rate,
    /// Kept once made.
    lanes: HashMap<Option<u16>, Lane>,
    entries: HashMap<u64, Entry>,
    /// When which renewal is urgent, of those that aren't yet.
    urgent: BTreeSet<(Instant, u64)>,
    /// The renewals that are out.
    renewals_out: Vec<renewals::Out>,
    /// The renewal that took its device's gate as its place came, last.
    took_gate: Option<u64>,
    /// The last number given out, to a request or as an id.
    last: u64,
    chosen: Option<Chosen>,
    /// Those that were asked at the same time for the place that is there, in
    /// the order they are in line.
    asked: Vec<u64>,
    /// Those that wait until a place is free, and take none.
    lookers: HashMap<u64, Waker>,
    /// The permit of a gate that the keeper just got: for the choice that is
    /// made next.
    spare: Option<(Arc<DeviceGate>, OwnedSemaphorePermit)>,
    keeper: Keeper,
    /// When the choice is to be made anew, if nothing changes.
    next: Option<Instant>,
    meter: Meter,
}

/// What is to be done once the lock is let go.
#[derive(Default)]
struct After {
    wakers: Vec<Waker>,
    permits: Vec<OwnedSemaphorePermit>,
    acquires: Vec<Acquire>,
    /// The gates that a unit came to.
    claimed: Vec<Arc<DeviceGate>>,
}

impl After {
    fn lets_nothing_go(&self) -> bool {
        self.permits.is_empty() && self.acquires.is_empty()
    }

    fn wake(&mut self, waker: &mut Option<Waker>) {
        self.wakers.extend(waker.take());
    }

    fn lets_go(&mut self, hold: Hold) {
        match hold {
            Hold::Nothing | Hold::InLine => {}
            Hold::Single(permit) | Hold::Claimed(permit) => self.permits.extend(permit),
            Hold::Claiming(acquire) => self.acquires.push(acquire),
        }
    }
}

/// The queue of one [`RequestLimits`](super::RequestLimits).
pub(super) struct Queue {
    state: Mutex<State>,
}

/// What a request's wait ended with.
pub(super) enum Came {
    /// It goes now, with what it has of its device's gate.
    Goes(Goes),
    /// It is to wait for its device's gate, again or as it is due.
    Back(Option<Due>),
    /// The same, as a renewal took that.
    Aside(Option<Due>),
}

/// A request that goes, with all that it gives back as it ends.
pub(super) struct Goes {
    /// Its device's gate, if it waited with that or for it.
    pub(super) holds: Option<Holds>,
    /// Its turn on the path to a network behind a router: none for one that
    /// keeps the path it has, or takes none.
    pub(super) path: Option<Box<PathTurn>>,
    /// Since when its unit has had the gate and a place there.
    pub(super) begun: Option<Instant>,
}

impl Goes {
    /// What `entry` has as it goes.
    fn of(queue: &Arc<Queue>, entry: Entry, after: &mut After) -> Self {
        let holds = match (entry.hold, &entry.gate) {
            (Hold::Single(permit), _) if entry.key.rank.is_renewal() => {
                Some(Holds::renewals(entry.key.id, permit, queue))
            }
            (Hold::Single(permit), _) => Some(Holds::new(permit, queue)),
            (Hold::Claimed(permit), Some(gate)) => Some(Holds::units(gate, permit, queue)),
            (hold, _) => {
                after.lets_go(hold);
                None
            }
        };
        let takes = entry.network.is_some_and(|network| network != 0)
            && !matches!(entry.key.rank, Rank::Free | Rank::Keeping);
        Self {
            holds,
            path: takes.then(|| {
                Box::new(PathTurn {
                    queue: Arc::clone(queue),
                    network: entry.network,
                    turn: entry.key.id,
                    number: entry.key.number,
                })
            }),
            begun: entry.begun,
        }
    }
}

impl Queue {
    pub(super) fn new(global: Duration) -> Self {
        Self {
            state: Mutex::new(State {
                spacings: Spacings {
                    global,
                    networks: None,
                    layer: None,
                },
                all: Rate::spaced(global),
                lanes: HashMap::new(),
                entries: HashMap::new(),
                urgent: BTreeSet::new(),
                renewals_out: Vec::new(),
                took_gate: None,
                last: 0,
                chosen: None,
                asked: Vec::new(),
                lookers: HashMap::new(),
                spare: None,
                keeper: Keeper::default(),
                next: None,
                meter: Meter::default(),
            }),
        }
    }

    /// The next number in line.
    pub(super) fn number(&self) -> u64 {
        self.state.locked().number()
    }

    /// Change the spacings with `f`. Those that wait follow at once; what was
    /// owed stays, and when the last request went.
    pub(super) fn space(&self, f: impl FnOnce(&mut Spacings)) {
        let mut state = self.state.locked();
        f(&mut state.spacings);
        let State {
            spacings,
            all,
            lanes,
            ..
        } = &mut *state;
        let rates = lanes
            .iter_mut()
            .map(|(n, lane)| (&mut lane.rate, spacings.of(*n)));
        for (rate, interval) in rates.chain([(all, spacings.all())]) {
            rate.interval = interval;
            if interval.is_zero() {
                rate.settle();
            }
        }
        self.choose_anew(state, After::default());
    }

    /// The limits' own networks' rates.
    pub(super) fn set_networks(&self, networks: Networks) {
        self.space(|spacings| spacings.networks = Some(networks));
    }

    /// The overlay in force, made by `layer` of the limits' own networks'
    /// rates.
    pub(super) fn set_layer(&self, layer: impl FnOnce(Option<&Networks>) -> Option<Layer>) {
        self.space(|spacings| spacings.layer = layer(spacings.networks.as_ref()));
    }

    pub(super) fn paces_networks(&self) -> bool {
        self.state.locked().spacings.paces_networks()
    }

    /// The requests that went in the meter's window and are `which`.
    pub(super) fn metered(&self, which: impl Fn(bool) -> bool) -> usize {
        self.state.locked().meter.count(Instant::now(), which)
    }

    /// Whether no request for what may not answer has to wait on `network`
    /// for the last such one.
    pub(super) fn asks_silent(&self, network: u16) -> bool {
        let state = self.state.locked();
        let lane = state.lanes.get(&Some(network));
        let path = lane.and_then(|lane| lane.path.as_deref());
        path.is_none_or(|path| path.quiet(Instant::now()).is_none())
    }

    /// Something that a request may wait for is free: choose anew.
    pub(super) fn look(&self) {
        let state = self.state.locked();
        if !state.entries.is_empty() || !state.lookers.is_empty() {
            self.choose_anew(state, After::default());
        }
    }

    /// Choose who goes now, let the lock go, and do what is left for `after`.
    fn choose_anew(&self, mut state: MutexGuard<'_, State>, mut after: After) {
        state.look(Instant::now(), None, &mut after);
        self.finish(state, after);
    }

    /// Let the lock go and do what is left for `after`: as that lets a gate
    /// go, others may go now.
    fn finish<'a>(&'a self, mut state: MutexGuard<'a, State>, mut after: After) {
        while !after.lets_nothing_go() {
            drop(state);
            after.permits.clear();
            after.acquires.clear();
            state = self.state.locked();
            state.look(Instant::now(), None, &mut after);
        }
        drop(state);
        for gate in after.claimed {
            gate.unit_came.notify_waiters();
        }
        after.wakers.into_iter().for_each(Waker::wake);
    }

    /// Wait until a request could go at once as far as the global rate goes,
    /// and take nothing.
    pub(super) async fn is_free(&self) {
        let looker = Looker {
            queue: self,
            id: self.number(),
        };
        let mut timer = None;
        poll_fn(|cx| self.poll_free(looker.id, &mut timer, cx)).await;
    }

    fn poll_free(
        &self,
        id: u64,
        timer: &mut Option<Pin<Box<Sleep>>>,
        cx: &mut Context<'_>,
    ) -> Poll<()> {
        loop {
            let now = Instant::now();
            let mut state = self.state.locked();
            if state.all.interval.is_zero() || state.has_free_place(now) {
                return Poll::Ready(());
            }
            let due = state.all.due().filter(|due| *due > now);
            let before = state.lookers.insert(id, cx.waker().clone());
            drop(state);
            drop(before);
            match due {
                Some(due) if sleeps(timer, due, cx).is_ready() => {}
                _ => return Poll::Pending,
            }
        }
    }
}

/// Poll `timer`, which is to end at `until`.
fn sleeps(timer: &mut Option<Pin<Box<Sleep>>>, until: Instant, cx: &mut Context<'_>) -> Poll<()> {
    let timer = timer.get_or_insert_with(|| Box::pin(tokio::time::sleep_until(until)));
    if timer.deadline() != until {
        timer.as_mut().reset(until);
    }
    timer.as_mut().poll(cx)
}

/// One that waits for a free place; dropped, it waits no more.
struct Looker<'a> {
    queue: &'a Queue,
    id: u64,
}

impl Drop for Looker<'_> {
    fn drop(&mut self) {
        let left = self.queue.state.locked().lookers.remove(&self.id);
        drop(left);
    }
}

/// An ask whose wait for others like it is over, until it has gone or is
/// dropped: the wait that began for the others with that ends then, or by
/// itself.
pub(super) struct Due {
    queue: Arc<Queue>,
    network: Option<u16>,
    id: u64,
}

impl Drop for Due {
    fn drop(&mut self) {
        let mut state = self.queue.state.locked();
        state.no_longer_due(self.network, self.id);
        self.queue.choose_anew(state, After::default());
    }
}

/// A request's turn on a path, given back as this is dropped. It is boxed
/// where a turn holds it, as the futures of a change hold several turns.
pub(super) struct PathTurn {
    queue: Arc<Queue>,
    network: Option<u16>,
    /// The number that the path knows it by.
    turn: u64,
    /// Its first request's number in line.
    number: u64,
}

impl PathTurn {
    /// What `f` makes of the path.
    fn on<R>(&self, f: impl FnOnce(&mut Path) -> R) -> Option<R> {
        let mut state = self.queue.state.locked();
        let lane = state.lanes.get_mut(&self.network)?;
        lane.path.as_deref_mut().map(f)
    }

    /// Its first request's number in line.
    pub(super) fn number(&self) -> u64 {
        self.number
    }

    /// Say what is known of its request; what was said before.
    pub(super) fn note(&self, note: Note) -> Note {
        let before = self.on(|path| path.note(self.turn, note));
        before.flatten().unwrap_or(Note::Unsaid)
    }

    /// Whether a unit that hasn't begun waits for the turn that this one,
    /// which is no unit's, has.
    pub(super) fn unit_waits(&self) -> bool {
        let state = self.queue.state.locked();
        state.lanes.get(&self.network).is_some_and(|lane| {
            let has = lane.path.as_deref().is_some_and(|path| path.has(self.turn));
            has && lane.head(Rank::First).is_some()
        })
    }
}

impl Drop for PathTurn {
    fn drop(&mut self) {
        let mut state = self.queue.state.locked();
        state.ended(self.network, self.turn);
        self.queue.choose_anew(state, After::default());
    }
}

/// A request in the queue; dropped, it leaves.
pub(super) struct Waiting {
    queue: Arc<Queue>,
    id: u64,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.queue.leaves(self.id);
    }
}

impl Waiting {
    /// What the queue knows it by.
    pub(super) fn id(&self) -> u64 {
        self.id
    }

    /// Wait for the place of this one, or for what else ends its wait. It
    /// fails once `until` is over, or as no place can come before.
    pub(super) async fn comes(
        self,
        until: impl Fn() -> Option<Instant>,
    ) -> Result<Came, TogetherError> {
        let mut timer = None;
        poll_fn(|cx| {
            loop {
                match self.queue.poll_place(self.id, until(), cx) {
                    Place::Ends(came) => return Poll::Ready(came),
                    Place::Comes(at) if sleeps(&mut timer, at, cx).is_ready() => {}
                    Place::Comes(_) | Place::Unknown => {
                        keeper::lives(&self.queue);
                        return Poll::Pending;
                    }
                }
            }
        })
        .await
    }
}

/// What one look for a request's place says.
enum Place {
    /// Its wait is over.
    Ends(Result<Came, TogetherError>),
    /// It is the next, and its place comes then.
    Comes(Instant),
    /// Another goes before it.
    Unknown,
}

impl Queue {
    /// Put `entry` in the queue. Its first poll, which follows, chooses.
    fn enters(self: &Arc<Self>, mut state: MutexGuard<'_, State>, entry: Entry) -> Waiting {
        let id = entry.key.id;
        state.enters(entry, Instant::now());
        Waiting {
            queue: Arc::clone(self),
            id,
        }
    }

    /// A request that takes no gate, or whose turn or unit has it; or one
    /// for what may not answer, until it is due.
    pub(super) fn enters_as(
        self: &Arc<Self>,
        asks: Ask,
        gate: Option<&Arc<DeviceGate>>,
    ) -> Waiting {
        let mut state = self.state.locked();
        let entry = Entry::new(asks, state.number(), gate, Hold::Nothing);
        self.enters(state, entry)
    }

    /// A request that is no unit's, with its gate's `permit`: that comes back
    /// if another goes first at the gate. One that `gave` way as it waited here
    /// doesn't do so again to any that comes for the gate.
    pub(super) fn enters_single(
        self: &Arc<Self>,
        asks: Ask,
        gate: &Arc<DeviceGate>,
        permit: Option<OwnedSemaphorePermit>,
        gave: GaveWay,
    ) -> Result<Waiting, Option<OwnedSemaphorePermit>> {
        let mut state = self.state.locked();
        // A unit that comes from here on takes the permit from the queue.
        if gate.claimed() || gate.owes_one_before(asks.number) {
            drop(state);
            return Err(permit);
        }
        let id = state.number();
        let mut entry = Entry::new(asks, id, Some(gate), Hold::Single(permit));
        entry.gave = gave;
        gate.waits_as(id);
        Ok(self.enters(state, entry))
    }

    /// The first request of a unit, or a later one after its device has
    /// moved, at a gate that the unit hasn't yet. A later one claims it at
    /// once. One that is `nested` is refused rather than to wait for another
    /// unit.
    pub(super) fn enters_unit(
        self: &Arc<Self>,
        asks: Ask,
        gate: &Arc<DeviceGate>,
        nested: bool,
    ) -> Result<Waiting, TogetherError> {
        let mut state = self.state.locked();
        if nested && gate.claimed() {
            return Err(TogetherError::GateHeld);
        }
        let id = state.number();
        let mut entry = Entry::new(asks, id, Some(gate), Hold::InLine);
        entry.nested = nested;
        if asks.rank == Rank::First {
            return Ok(self.enters(state, entry));
        }
        entry.stage = Stage::AtGate;
        state.enters(entry, Instant::now());
        let mut after = After::default();
        state.claims(id, &mut after);
        self.choose_anew(state, after);
        Ok(Waiting {
            queue: Arc::clone(self),
            id,
        })
    }

    /// A `renewal`, which has nothing of its `gate` as it waits.
    pub(super) fn enters_renewal(
        self: &Arc<Self>,
        asks: Ask,
        gate: &Arc<DeviceGate>,
        renewal: Renewal,
    ) -> Waiting {
        let mut state = self.state.locked();
        let mut entry = Entry::new(asks, state.number(), Some(gate), Hold::InLine);
        entry.renewal = Some(renewal);
        self.enters(state, entry)
    }

    /// The renewal with `id` is out no more, and has its device's gate still.
    pub(super) fn renewal_ends(&self, id: u64) {
        self.state.locked().renewal_ends(id, Instant::now());
    }

    /// The one that `asks` for its place once it has `gate` waits in line for
    /// that, and `gave` way before.
    pub(super) fn stands(&self, gate: &DeviceGate, asks: Ask, gave: GaveWay) -> u64 {
        let id = self.state.locked().number();
        gate.stands(InLine { id, asks, gave });
        id
    }

    /// The one with `id` leaves the queue, if it is there still.
    pub(super) fn leaves(&self, id: u64) {
        let mut state = self.state.locked();
        let mut after = After::default();
        if !state.leaves(id, &mut after) {
            return;
        }
        // Nobody is chosen for want of its gate: that goes first.
        match after.lets_nothing_go() {
            true => self.choose_anew(state, after),
            false => self.finish(state, after),
        }
    }

    /// Whether the place of `id` has come: it goes then. No place at or past
    /// `until` is waited for.
    fn poll_place(
        self: &Arc<Self>,
        id: u64,
        until: Option<Instant>,
        cx: &mut Context<'_>,
    ) -> Place {
        let over = || Place::Ends(Err(TogetherError::TimeOver));
        let mut state = self.state.locked();
        let now = Instant::now();
        // One whose unit's time is over may have left.
        let entry = state.entries.get_mut(&id);
        let Some(entry) = entry.filter(|_| until.is_none_or(|until| until > now)) else {
            drop(state);
            return over();
        };
        let before = match &mut entry.waker {
            Some(waker) if waker.will_wake(cx.waker()) => None,
            waker => waker.replace(cx.waker().clone()),
        };
        let network = entry.network;
        let mut is_due = false;
        let mut after = After::default();
        state.arrives(id, now);
        let place = loop {
            state.look(now, Some(id), &mut after);
            is_due = is_due || state.entries.get(&id).is_some_and(|entry| entry.due);
            if let Some((left, due)) = state.left(id) {
                let due = due.then(|| Due {
                    queue: Arc::clone(self),
                    network,
                    id,
                });
                break Place::Ends(match left {
                    Left::Back => Ok(Came::Back(due)),
                    Left::Aside => Ok(Came::Aside(due)),
                    Left::Refused => Err(TogetherError::GateHeld),
                });
            }
            match state.chosen.filter(|chosen| chosen.id == id) {
                Some(chosen) if chosen.since.is_some() => {
                    if let Some(entry) = state.goes(id, now, &mut after) {
                        let goes = Goes::of(self, entry, &mut after);
                        state.look(now, None, &mut after);
                        break Place::Ends(Ok(Came::Goes(goes)));
                    }
                }
                _ if until.is_some_and(|until| state.none_before(network, until)) => break over(),
                Some(chosen) => break Place::Comes(chosen.at),
                None => break Place::Unknown,
            }
        };
        self.finish(state, after);
        drop(before);
        if is_due {
            hub::is_due();
        }
        place
    }

    /// Watch over the request `id` of a unit whose future nobody may poll:
    /// until the gate it has claimed is its own, and there is a place for it.
    /// Since when that is, if it hasn't gone or left before.
    pub(super) async fn watched(&self, id: u64) -> Option<Instant> {
        poll_fn(|cx| self.poll_watched(id, cx)).await
    }

    fn poll_watched(&self, id: u64, cx: &mut Context<'_>) -> Poll<Option<Instant>> {
        let mut state = self.state.locked();
        let mut after = After::default();
        while state.polls_gate(id, cx, &mut after) {
            self.choose_anew(state, std::mem::take(&mut after));
            state = self.state.locked();
        }
        let Some(entry) = state.entries.get_mut(&id) else {
            return Poll::Ready(None);
        };
        if entry.begun.is_some() {
            return Poll::Ready(entry.begun);
        }
        let before = entry.watcher.replace(cx.waker().clone());
        drop(state);
        drop(before);
        Poll::Pending
    }
}

#[cfg(test)]
impl Queue {
    /// Whether nobody waits, and no path is taken.
    pub(super) fn is_idle(&self) -> bool {
        let state = self.state.locked();
        let free = |lane: &Lane| {
            let sets = [
                &lane.waiting,
                &lane.renewals,
                &lane.absent,
                &lane.asks,
                &lane.held,
            ];
            sets.iter().all(|set| set.is_empty()) && lane.path.as_deref().is_none_or(Path::is_free)
        };
        let none = state.entries.is_empty() && state.lookers.is_empty();
        let none = none && state.urgent.is_empty() && state.renewals_out.is_empty();
        none && state.lanes.values().all(free)
    }

    /// As if a unit's request to `network` had just ended.
    pub(super) fn unit_went(&self, network: u16) {
        let mut state = self.state.locked();
        let path = state.lane(Some(network)).path.as_deref_mut();
        path.expect("a network behind a router").unit_went();
    }
}
