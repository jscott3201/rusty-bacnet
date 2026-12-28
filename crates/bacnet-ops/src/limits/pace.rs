//! The rates a request waits for: its network's, when the limits pace
//! networks, then the global one, each a [`Schedule`] of places behind a
//! lock held only to look at it or change it, never across an await. One to
//! a device behind a router has the turn on its path first ([`path`]), so
//! no place is taken for a request that can't leave.
//!
//! [`path`]: super::path

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use bacnet_types::sync::MutexExt;
use tokio::time::Instant;

use super::gate::DeviceGate;
use super::path::{Ask, Path, PathTurn, Rank};
use super::schedule::{Class, Place, Schedule, Ticket};
use super::{METER_WINDOW, RequestLimits, TogetherError, Turn, hub};

/// An [`Overlay`](super::Overlay) in force.
pub(super) struct Layer {
    pub(super) interval: Duration,
    pub(super) networks: Networks,
}

/// The rate of each network: requests to it are spaced as the global cap
/// spaces all of them.
pub(super) struct Networks {
    /// The spacing of a network without a rate of its own; zero for none.
    default: Duration,
    rates: HashMap<u16, Duration>,
    next: Mutex<HashMap<u16, Schedule>>,
}

impl Networks {
    pub(super) fn new(default: u32, rates: impl IntoIterator<Item = (u16, u32)>) -> Self {
        Self {
            default: spacing(default),
            rates: rates
                .into_iter()
                .map(|(network, per_second)| (network, spacing(per_second)))
                .collect(),
            next: Mutex::new(HashMap::new()),
        }
    }

    /// The spacing of requests to `network`; zero for none.
    fn interval(&self, network: u16) -> Duration {
        self.rates.get(&network).copied().unwrap_or(self.default)
    }

    /// These rates joined with `other`'s: each network at the stricter.
    pub(super) fn join(&self, other: &Self) -> Self {
        let networks = self.rates.keys().chain(other.rates.keys());
        Self {
            default: self.default.max(other.default),
            rates: networks
                .map(|&n| (n, self.interval(n).max(other.interval(n))))
                .collect(),
            next: Mutex::new(HashMap::new()),
        }
    }

    /// Book a request its place under `network`'s rate with the ticket that
    /// `draw` gives, and the instant it goes; `None` when the network has no
    /// rate.
    fn book(&self, network: u16, draw: impl FnOnce() -> Ticket) -> Option<(Hold<'_>, Instant)> {
        let interval = self.interval(network);
        if interval.is_zero() {
            return None;
        }
        let mut next = self.next.locked();
        let ticket = draw();
        let schedule = next.entry(network).or_default();
        // The meter reads the global schedule alone.
        let at = schedule.book(Instant::now(), interval, ticket, false);
        drop(next);
        let owner = Owner::Network(self, network);
        Some((Hold::new(owner, ticket), at))
    }
}

/// The spacing of `per_second` requests a second; zero for 0 (no cap).
pub(super) fn spacing(per_second: u32) -> Duration {
    match per_second {
        0 => Duration::ZERO,
        n => Duration::from_secs(1) / n,
    }
}

/// The global rate's places, and the meter.
#[derive(Default)]
pub(super) struct Slots {
    pub(super) schedule: Schedule,
    /// The places spent within the meter's window, oldest first, each
    /// marked when an agent's account was charged for it.
    recent: VecDeque<(Instant, bool)>,
}

impl Slots {
    /// Put a request that went at `at` on the meter.
    fn went(&mut self, at: Instant, agent: bool) {
        while self
            .recent
            .front()
            .is_some_and(|(recent, _)| at.saturating_duration_since(*recent) >= METER_WINDOW)
        {
            self.recent.pop_front();
        }
        let i = self.recent.partition_point(|(recent, _)| *recent <= at);
        self.recent.insert(i, (at, agent));
    }

    /// The requests that went in the meter's window up to `now` and are
    /// `which`: those spent, and those whose place has come.
    pub(super) fn metered(&self, now: Instant, which: impl Fn(bool) -> bool) -> usize {
        let begun = self
            .schedule
            .begun(now)
            .map(|place| (place.at, place.agent));
        self.recent
            .iter()
            .copied()
            .chain(begun)
            .filter(|&(at, agent)| {
                at <= now && now.saturating_duration_since(at) < METER_WINDOW && which(agent)
            })
            .count()
    }
}

/// A place booked, whose request hasn't gone. Dropped before its instant
/// (its wait abandoned), it gives the place back, so later requests don't
/// queue behind it.
struct Hold<'a> {
    owner: Owner<'a>,
    ticket: Ticket,
    stage: Stage,
}

/// Whose schedule a [`Hold`]'s place is on.
enum Owner<'a> {
    Global(&'a RequestLimits),
    Network(&'a Networks, u16),
}

/// How far a [`Hold`] is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Waiting for its instant. Dropped once that has come, the place is
    /// spent: its request may have gone.
    Waiting,
    /// Its instant has come, and its request waits for another rate, so it
    /// is known not to have gone: dropped, the place goes back.
    Come,
    /// Its request went.
    Gone,
}

impl<'a> Hold<'a> {
    fn new(owner: Owner<'a>, ticket: Ticket) -> Self {
        Self {
            owner,
            ticket,
            stage: Stage::Waiting,
        }
    }

    /// Wait for the place's instant, `at` as booked, or later where a unit
    /// goes ahead of it. One at or past `until` isn't waited for. The `path`
    /// whose turn the request has learns when it is to go.
    async fn come(
        &mut self,
        mut at: Instant,
        until: Option<Instant>,
        path: Option<&PathTurn>,
    ) -> Result<(), TogetherError> {
        loop {
            if until.is_some_and(|until| at >= until) {
                return Err(TogetherError::TimeOver);
            }
            if let Some(path) = path {
                path.comes(at);
            }
            tokio::time::sleep_until(at).await;
            match self.on(|schedule| schedule.due(Instant::now(), self.ticket)) {
                Some(Some(later)) => at = later,
                Some(None) | None => break,
            }
        }
        self.stage = Stage::Come;
        Ok(())
    }

    /// Its request goes now.
    fn go(mut self) {
        self.stage = Stage::Gone;
        let spent = self.on(|schedule| schedule.spend(self.ticket)).flatten();
        self.meter(spent);
    }

    /// What `f` makes of the place's schedule.
    fn on<R>(&self, f: impl FnOnce(&mut Schedule) -> R) -> Option<R> {
        match self.owner {
            Owner::Global(limits) => Some(f(&mut limits.state.locked().schedule)),
            Owner::Network(networks, network) => networks.next.locked().get_mut(&network).map(f),
        }
    }

    /// Put `spent` on the meter, a global place.
    fn meter(&self, spent: Option<Place>) {
        if let (Owner::Global(limits), Some(place)) = (&self.owner, spent) {
            limits.state.locked().went(place.at, place.agent);
        }
    }
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        let spent = match self.stage {
            Stage::Gone => return,
            Stage::Waiting => self.on(|schedule| schedule.release(Instant::now(), self.ticket)),
            Stage::Come => self.on(|schedule| {
                schedule.withdraw(self.ticket);
                None
            }),
        };
        self.meter(spent.flatten());
    }
}

/// One request's tickets, one a rate, by whose numbers requests that rank
/// alike go in order there.
///
/// To the local network a number is drawn as the request first books under
/// that rate, in the lock of its schedule, so there they go in the order
/// they book: one that waited for its network's rate goes behind those
/// booked at the global rate meanwhile.
///
/// One to a device behind a router draws a single number as it first waits
/// for the turn on its path, and has it there and at both rates: it goes in
/// the order it came, though it can't book before it has the turn. Else
/// those that wait for one path would share one seat in the global rate's
/// queue, each going to the end of it as the one before has gone.
///
/// One that gives its place or its turn back to another keeps its numbers,
/// and with them its order.
pub(super) struct Tickets {
    class: Class,
    /// What it waits for the turn on its path as.
    rank: Rank,
    network: Option<u64>,
    global: Option<u64>,
}

impl Tickets {
    /// None drawn yet, for a request that takes its places as `class`.
    pub(super) fn new(class: Class) -> Self {
        let rank = match class {
            Class::Later => Rank::Later,
            Class::First => Rank::First,
            Class::Other => Rank::Own,
        };
        Self {
            class,
            rank,
            network: None,
            global: None,
        }
    }

    /// Those of a watch hub's request, which waits for the turn on its path
    /// as `rank`, with the number it has `kept` since it first did, if it has
    /// one.
    pub(super) fn of_a_hub(rank: Rank, kept: Option<u64>) -> Self {
        Self {
            rank,
            network: kept,
            global: kept,
            ..Self::new(Class::Other)
        }
    }

    /// Those of one more request in the turn that one asked for as `ask`, on
    /// its path if it has any. It goes ahead at the rates as a unit's later
    /// requests do, for the network waits meanwhile, and among those of all
    /// that came after that one.
    pub(super) fn keeping(ask: Option<Ask>) -> Self {
        let number = ask.map(|ask| ask.number);
        Self {
            network: number,
            global: number,
            ..Self::new(Class::Later)
        }
    }

    /// Those it books its places with while a unit `waits` for the turn on
    /// the path that it has: as a unit's first request would, so that one
    /// isn't held up by it for want of a place.
    fn hurried(&self, waits: bool) -> Self {
        let class = if waits { Class::First } else { self.class };
        Self {
            class: class.min(self.class),
            ..*self
        }
    }

    /// Its request for what may not answer is due on the path.
    fn due(&mut self) {
        self.rank = self.rank.due();
    }

    /// What it asks for the turn on its path as, its number drawn from
    /// `next` if there is none yet.
    pub(super) fn on_path(&mut self, next: &AtomicU64) -> Ask {
        let number = ticket(self.class, &mut self.network, next).number;
        self.global = Some(number);
        let rank = self.rank;
        Ask { rank, number }
    }
}

/// The places one request has at the rates, their instants come. It goes in
/// them ([`Places::go`]), or gives them back.
struct Places<'a> {
    limits: &'a RequestLimits,
    /// `None` when its network has no rate.
    network: Option<Hold<'a>>,
    /// `None` when there is no global cap.
    global: Option<Hold<'a>>,
    agent: bool,
}

impl Places<'_> {
    /// The request goes now.
    fn go(self) {
        match self.global {
            Some(hold) => hold.go(),
            None => {
                let mut state = self.limits.state.locked();
                state.schedule.unspaced();
                state.went(Instant::now(), self.agent);
            }
        }
        if let Some(hold) = self.network {
            hold.go();
        }
    }
}

/// The ticket of `class` with the number `kept`, drawn from `next` if there
/// is none yet.
fn ticket(class: Class, kept: &mut Option<u64>, next: &AtomicU64) -> Ticket {
    let number = *kept.get_or_insert_with(|| next.fetch_add(1, Ordering::Relaxed));
    Ticket { class, number }
}

impl RequestLimits {
    /// Wait for `network`'s place, then the global one, under the overlay
    /// too while one is in force, with the request's `tickets`; on the meter
    /// as an agent's when `agent`. A place at or past `until` isn't waited
    /// for: it fails at once, giving back what it booked.
    pub(super) async fn pace(
        &self,
        network: Option<u16>,
        tickets: &mut Tickets,
        agent: bool,
        until: Option<Instant>,
    ) -> Result<(), TogetherError> {
        let layer = self.layer();
        let places = self.places(layer.as_deref(), (network, None), tickets, agent, until);
        places.await?.go();
        Ok(())
    }

    /// [`pace`](Self::pace) up to the instant the request may go, under
    /// `layer`, the overlay in force, to `network` and with the turn on the
    /// `path` there. Dropped, or for a request that doesn't go, the places
    /// go back.
    async fn places<'a>(
        &'a self,
        layer: Option<&'a Layer>,
        (network, path): (Option<u16>, Option<&PathTurn>),
        tickets: &mut Tickets,
        agent: bool,
        until: Option<Instant>,
    ) -> Result<Places<'a>, TogetherError> {
        if until.is_some_and(|until| until <= Instant::now()) {
            return Err(TogetherError::TimeOver);
        }
        let networks = layer
            .map(|layer| &layer.networks)
            .or(self.networks.as_ref());
        let mut places = Places {
            limits: self,
            network: None,
            global: None,
            agent,
        };
        if let (Some(networks), Some(network)) = (networks, network)
            && let Some((mut hold, at)) = networks.book(network, || {
                ticket(tickets.class, &mut tickets.network, &self.tickets)
            })
        {
            hold.come(at, until, path).await?;
            places.network = Some(hold);
        }
        let interval = self.global_spacing(layer);
        if !interval.is_zero() {
            let (mut hold, at) = self.book(interval, tickets, agent);
            hold.come(at, until, path).await?;
            places.global = Some(hold);
        }
        Ok(places)
    }

    /// The turn on the path to `network`, `None` on the local one, and then
    /// the places of one request there, which goes with it. `until` is asked
    /// once the request has the turn, for [`pace`](Self::pace)'s: a unit's
    /// time may begin then.
    pub(super) async fn placed(
        &self,
        network: u16,
        tickets: &mut Tickets,
        agent: bool,
        until: impl Fn() -> Option<Instant>,
    ) -> Result<Option<PathTurn>, TogetherError> {
        let Some(path) = self.path(network) else {
            self.pace(Some(network), tickets, agent, until()).await?;
            return Ok(None);
        };
        // On the heap: a request on the local network doesn't pay for the
        // size of this.
        let routed = Box::pin(self.routed(&path, network, tickets, agent, until));
        routed.await.map(Some)
    }

    /// [`placed`](Self::placed) on `path`. A request that loses the turn to
    /// one that goes before it, as it hasn't gone, gives its place back and
    /// waits for both again.
    async fn routed(
        &self,
        path: &Arc<Path>,
        network: u16,
        tickets: &mut Tickets,
        agent: bool,
        until: impl Fn() -> Option<Instant>,
    ) -> Result<PathTurn, TogetherError> {
        let ask = tickets.on_path(&self.tickets);
        loop {
            let turn = path.turn(ask).await;
            if let Some(turn) = self.goes(turn, network, tickets, agent, until()).await? {
                return Ok(turn);
            }
        }
    }

    /// The places of one request to `network` that has the `turn` there,
    /// which goes with them. As a unit begins to wait for the turn it gives
    /// its place back, for an earlier one. `None` when it lost the turn
    /// first.
    async fn goes(
        &self,
        turn: PathTurn,
        network: u16,
        tickets: &mut Tickets,
        agent: bool,
        until: Option<Instant>,
    ) -> Result<Option<PathTurn>, TogetherError> {
        while !turn.is_lost() {
            let waits = turn.unit_waits();
            let mut tickets = tickets.hurried(waits);
            let layer = self.layer();
            let on = (Some(network), Some(&turn));
            let places = self.places(layer.as_deref(), on, &mut tickets, agent, until);
            let places = unless(pin!(places), pin!(turn.interrupted(!waits))).await;
            if let Some(places) = places.transpose()?
                && turn.goes()
            {
                places.go();
                return Ok(Some(turn));
            }
        }
        Ok(None)
    }

    /// Book a request its place under the global rate, `interval` wide, and
    /// the instant it goes.
    fn book(&self, interval: Duration, tickets: &mut Tickets, agent: bool) -> (Hold<'_>, Instant) {
        let mut state = self.state.locked();
        let ticket = ticket(tickets.class, &mut tickets.global, &self.tickets);
        let at = state.schedule.book(Instant::now(), interval, ticket, agent);
        drop(state);
        (Hold::new(Owner::Global(self), ticket), at)
    }

    /// `gate`, the turn on the path to `network` and a place for one request
    /// that is no unit's own. While a unit waits at the gate it gives the
    /// gate back, and its turn and its place if it had them, and queues
    /// again behind the unit, then takes them in the order it first came in.
    ///
    /// Inside a unit for another device (`inside`) it doesn't wait for a
    /// unit at the gate, nor for a place at or past `until`: it fails.
    pub(super) async fn single(
        &self,
        (network, gate): (u16, &DeviceGate),
        tickets: &mut Tickets,
        agent: bool,
        inside: bool,
        until: Option<Instant>,
    ) -> Result<Turn, TogetherError> {
        if inside && gate.claimed() {
            return Err(TogetherError::GateHeld);
        }
        let turn = |path, gate| Turn {
            path,
            unit: None,
            _gate: gate,
            network,
        };
        let mut permit = gate.pass().await;
        loop {
            let mut arrival = pin!(gate.arrival());
            arrival.as_mut().enable();
            if !gate.claimed() {
                let placed = pin!(self.placed(network, tickets, agent, || until));
                if let Some(placed) = unless(placed, arrival).await {
                    return placed.map(|path| turn(path, permit));
                }
            }
            if inside {
                return Err(TogetherError::GateHeld);
            }
            let Some(held) = permit.take() else {
                // Closed by somebody: no gate, so nothing to give back.
                let placed = self.placed(network, tickets, agent, || until);
                return placed.await.map(|path| turn(path, None));
            };
            // The turn has gone back, with the wait for the places: none is
            // held while this waits for the gate.
            permit = gate.requeue(held).await;
        }
    }

    /// [`single`](Self::single) on `path`, for a watch hub's request that
    /// may have to wait there for long ([`Rank::Doubt`] and
    /// [`Rank::Silent`]). It does so without the device's gate, which the
    /// application's own requests to the device would wait for: they may go
    /// long before.
    ///
    /// Once that wait is over and its turn has come it is due, and as any
    /// other: it waits for the gate, and with that for the path.
    /// Without the gate it would lose the path to others each time, as long
    /// as the application reads that device and another there. So an own
    /// request to the device that came after it waits for it as for any own
    /// one that came before, and then for its answer: one timeout, or as many
    /// as the device needs, and all of the client's for a longer ask that
    /// goes as no unit waits.
    ///
    /// One in doubt goes before its wait is over if nobody else uses the
    /// path. It takes the gate for that only if it can go at once.
    pub(super) async fn patient(
        &self,
        path: &Arc<Path>,
        (network, gate): (u16, &DeviceGate),
        tickets: &mut Tickets,
        agent: bool,
    ) -> Result<Turn, TogetherError> {
        let ask = tickets.on_path(&self.tickets);
        loop {
            let until = match path.due(ask).await {
                Ok(_due) => {
                    tickets.due();
                    hub::is_due();
                    let gate = (network, gate);
                    return self.single(gate, tickets, agent, false, None).await;
                }
                Err(until) => until,
            };
            let turn = self.at_once((path, ask), (network, gate), tickets, agent);
            let turn = tokio::time::timeout_at(until, turn).await;
            if let Some(turn) = turn.unwrap_or(Ok(None))? {
                return Ok(turn);
            }
        }
    }

    /// The gate, and then the turn on `path` for `ask` if it could have that
    /// now, and a place for its request: `None` if another goes before it.
    async fn at_once(
        &self,
        (path, ask): (&Arc<Path>, Ask),
        (network, gate): (u16, &DeviceGate),
        tickets: &mut Tickets,
        agent: bool,
    ) -> Result<Option<Turn>, TogetherError> {
        let permit = gate.pass().await;
        let mut arrival = pin!(gate.arrival());
        arrival.as_mut().enable();
        if gate.claimed() {
            // The permit goes to the unit, which is queued for it.
            return Ok(None);
        }
        let Some(turn) = path.turn_now(ask).await else {
            return Ok(None);
        };
        let goes = pin!(self.goes(turn, network, tickets, agent, None));
        let went = unless(goes, arrival).await.transpose()?.flatten();
        Ok(went.map(|path| Turn {
            path: Some(path),
            unit: None,
            _gate: permit,
            network,
        }))
    }
}

/// `future`'s output, unless `stop` comes first; `future` wins a tie.
pub(super) async fn unless<F: Future>(
    mut future: Pin<&mut F>,
    mut stop: Pin<&mut impl Future<Output = ()>>,
) -> Option<F::Output> {
    std::future::poll_fn(|cx| {
        if let Poll::Ready(output) = future.as_mut().poll(cx) {
            return Poll::Ready(Some(output));
        }
        stop.as_mut().poll(cx).map(|()| None)
    })
    .await
}
