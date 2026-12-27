//! The rates a request waits for: its network's, when the limits pace
//! networks, then the global one, each a [`Schedule`] of places behind a
//! lock held only to look at it or change it, never across an await.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;
use std::time::Duration;

use bacnet_types::sync::MutexExt;
use tokio::sync::OwnedSemaphorePermit;
use tokio::sync::futures::Notified;
use tokio::time::Instant;

use super::gate::DeviceGate;
use super::schedule::{Class, Place, Schedule, Ticket};
use super::{METER_WINDOW, RequestLimits, TogetherError};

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
    /// goes ahead of it. One at or past `until` isn't waited for.
    async fn come(&mut self, mut at: Instant, until: Option<Instant>) -> Result<(), TogetherError> {
        loop {
            if until.is_some_and(|until| at >= until) {
                return Err(TogetherError::TimeOver);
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

/// One request's tickets, one a rate. Each is drawn as the request first
/// books under that rate, in the lock of its schedule, so while no unit goes
/// ahead of any, requests go in the order they book. A request that gives
/// its place back for a unit keeps them, and with them its order.
pub(super) struct Tickets {
    class: Class,
    network: Option<u64>,
    global: Option<u64>,
}

impl Tickets {
    /// None drawn yet, for a request that takes its places as `class`.
    pub(super) fn new(class: Class) -> Self {
        Self {
            class,
            network: None,
            global: None,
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
        let networks = layer
            .as_deref()
            .map(|layer| &layer.networks)
            .or(self.networks.as_ref());
        // Kept until the request goes: given back if it doesn't.
        let mut on_network = None;
        if let (Some(networks), Some(network)) = (networks, network)
            && let Some((mut hold, at)) = networks.book(network, || {
                ticket(tickets.class, &mut tickets.network, &self.tickets)
            })
        {
            hold.come(at, until).await?;
            on_network = Some(hold);
        }
        let interval = self.global_spacing(layer.as_deref());
        if interval.is_zero() {
            let mut state = self.state.locked();
            state.schedule.unspaced();
            state.went(Instant::now(), agent);
        } else {
            let (mut hold, at) = self.book(interval, tickets, agent);
            hold.come(at, until).await?;
            hold.go();
        }
        if let Some(hold) = on_network {
            hold.go();
        }
        Ok(())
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

    /// `gate` and a place on `network` for one request that is no unit's
    /// own. While a unit waits at the gate it gives the gate back, and its
    /// place if it had one, and queues again behind the unit, then takes
    /// its place in the order it first came in.
    ///
    /// Inside a unit for another device (`inside`) it doesn't wait for a
    /// unit at the gate, nor for a place at or past `until`: it fails.
    pub(super) async fn single(
        &self,
        (network, gate): (u16, &DeviceGate),
        agent: bool,
        inside: bool,
        until: Option<Instant>,
    ) -> Result<Option<OwnedSemaphorePermit>, TogetherError> {
        if inside && gate.claimed() {
            return Err(TogetherError::GateHeld);
        }
        let mut permit = gate.pass().await;
        let mut tickets = Tickets::new(Class::Other);
        loop {
            let mut arrival = pin!(gate.arrival());
            arrival.as_mut().enable();
            if !gate.claimed() {
                let paced = pin!(self.pace(Some(network), &mut tickets, agent, until));
                if let Some(paced) = unless(paced, arrival).await {
                    return paced.map(|()| permit);
                }
            }
            if inside {
                return Err(TogetherError::GateHeld);
            }
            let Some(held) = permit.take() else {
                // Closed by somebody: no gate, so nothing to give back.
                self.pace(Some(network), &mut tickets, agent, until).await?;
                return Ok(None);
            };
            permit = gate.requeue(held).await;
        }
    }
}

/// `future`'s output, unless `stop` comes first; `future` wins a tie.
pub(super) async fn unless<F: Future>(
    mut future: Pin<&mut F>,
    mut stop: Pin<&mut Notified<'_>>,
) -> Option<F::Output> {
    std::future::poll_fn(|cx| {
        if let Poll::Ready(output) = future.as_mut().poll(cx) {
            return Poll::Ready(Some(output));
        }
        stop.as_mut().poll(cx).map(|()| None)
    })
    .await
}
