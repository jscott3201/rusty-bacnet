//! The session's request limits.
//!
//! [`RequestLimits`] is shared by every worker that asks devices anything:
//! a global cap on how many requests a second leave across every device,
//! and one gate per device, so a device never has more than one of our
//! confirmed requests outstanding, whether the browser, the watch list, a
//! write or a managed COV renewal sent it (#1791). Small devices often
//! handle one transaction at a time. A gate is keyed by the device's
//! [`DeviceAddress`], so a device named by its instance and by its
//! address has one gate, and two devices sharing an instance have two
//! (#2560).
//!
//! The MCP server adds two layers (#2066): a rate per network, since a slow
//! MS/TP trunk behind a router takes far fewer requests than the IP side
//! ([`RequestLimits::with_network_rates`]), and a per-caller [`Account`]
//! with its own [`TokenBucket`] ([`charged`]).
//!
//! Several requests to one device can be kept together (#3231), so no
//! other request to it goes between them, and go ahead of the ones that
//! wait ([`RequestLimits::together`]).
//!
//! The devices behind a router share the path to their network, which the
//! client gives to one confirmed request at a time. So a request to one of
//! them waits for its turn there too, between the device's gate and the
//! rates (#3188): it takes a place at a rate only once it can leave. The
//! application's own requests go ahead of a watch's there, by turns.

mod account;
mod gate;
mod hub;
mod pace;
mod path;
pub mod records;
mod schedule;
mod together;
mod unit;

use self::account::Refund;
pub use self::account::{Account, TokenBucket, charged, refund};
pub use self::together::TogetherOptions;
pub use bacnet_types::error::TogetherError;

use bacnet_types::sync::MutexExt;
use std::collections::HashMap;
use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use self::gate::DeviceGate;
pub(crate) use self::hub::{HubAsk, Went, Whom};
use self::pace::{Layer, Networks, Slots, Tickets, spacing};
use self::path::{Path, PathTurn};
use self::schedule::{Class, Ticket};
pub(crate) use self::unit::kept_together;
use self::unit::{Unit, UnitTurn};
use crate::device::DeviceAddress;

/// How long, in seconds, the request-rate meter ([`RequestLimits::recent`])
/// remembers a request.
pub const METER_WINDOW_SECS: u64 = 10;

/// Spaces requests evenly: at most `per_second` a second across every job,
/// the browser's and the watch list's alike. Each caller takes the next free
/// slot and sleeps until it; the lock is held only to take the slot, never
/// across the sleep. A wait dropped before its slot gives the slot back
/// (#2202). It also remembers when recent requests went, for the
/// request-rate meter.
///
/// It also holds each device's gate: a one-permit semaphore that a request
/// to the device holds from before its slot until its answer (see
/// [`turn`](Self::turn)); and for each network behind a router the turn on
/// the path there, which a request to any of its devices holds as long,
/// but from after the gate. The std mutexes around the maps are held only
/// to look one up, never across an await.
///
/// Everything that shares these limits shares the turns: the
/// [`Device`](crate::Device) handles and the watch hubs of one
/// [`Client`](crate::Client). Those of two clients don't. A renewal of a
/// managed COV subscription, and a request made on the low-level client
/// itself, take no turn: one to the same network may still go first there,
/// and a request that has its turn then waits in the client, its place at
/// the rates taken.
pub struct RequestLimits {
    interval: Duration,
    state: Mutex<Slots>,
    /// The number of the next [`Ticket`]; every rate draws from it, as an
    /// overlay replaces the networks' schedules.
    tickets: AtomicU64,
    gates: Arc<Gates>,
    /// The paths to the networks behind routers, kept once made.
    paths: Mutex<HashMap<u16, Arc<Path>>>,
    networks: Option<Networks>,
    /// Limits that join these for a while ([`set_overlay`](Self::set_overlay)).
    /// The lock is held only to swap or clone the layer, never across an
    /// await.
    overlay: Mutex<Option<Arc<Layer>>>,
}

/// The devices' gates, one an address, kept once made.
type Gates = Mutex<HashMap<DeviceAddress, Arc<DeviceGate>>>;

/// Limits that join a session's own for a while, as an attached agent's
/// do while it is attached (#2185): a global rate, the stricter of it and
/// the session's own counting, and a rate per network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlay {
    /// Requests a second across every network (0 for no cap of its own).
    pub global: u32,
    /// Requests a second to a network without a rate of its own (0 for no
    /// cap).
    pub network: u32,
    /// The networks with rates of their own.
    pub rates: Vec<(u16, u32)>,
}

/// A request's turn at its device: the device's gate, and for one behind a
/// router the turn on the path to its network, held until this is dropped,
/// on every path out of the request (an answer, an error, or the request's
/// future dropped). Inside a unit ([`RequestLimits::together`]) the unit
/// keeps the gate, and the drop lets its next request go. It is one
/// request's; [`RequestLimits::again`] makes it the next one's.
#[must_use = "the device's gate is held only while the turn lives"]
pub struct Turn {
    // Dropped in this order, though any would do.
    path: Option<PathTurn>,
    unit: Option<UnitTurn>,
    _gate: Option<OwnedSemaphorePermit>,
    /// The device's network.
    network: u16,
}

/// How long the meter remembers a request.
const METER_WINDOW: Duration = Duration::from_secs(METER_WINDOW_SECS);

impl RequestLimits {
    /// A cap of `per_second` requests a second; 0 means no cap.
    pub fn new(per_second: u32) -> Self {
        Self {
            interval: spacing(per_second),
            state: Mutex::new(Slots::default()),
            tickets: AtomicU64::new(0),
            gates: Arc::default(),
            paths: Mutex::default(),
            networks: None,
            overlay: Mutex::new(None),
        }
    }

    /// These limits, with a rate per network as well: `default` requests a
    /// second for any network (0 for no cap of its own), and `rates` for
    /// the networks named, network 0 being the local one. The network
    /// number doesn't say what link lies behind a router, so a slow MS/TP
    /// trunk has to be named.
    pub fn with_network_rates(
        mut self,
        default: u32,
        rates: impl IntoIterator<Item = (u16, u32)>,
    ) -> Self {
        self.networks = Some(Networks::new(default, rates));
        self
    }

    /// Let `overlay` join these limits until it is replaced or cleared
    /// (`None`): requests then keep to the stricter of the two global
    /// rates, and per network to the stricter of the two. The switch
    /// takes effect from the next request; no client is rebuilt.
    pub fn set_overlay(&self, overlay: Option<&Overlay>) {
        let layer = overlay.map(|overlay| {
            let networks = Networks::new(overlay.network, overlay.rates.iter().copied());
            Arc::new(Layer {
                interval: spacing(overlay.global),
                networks: match &self.networks {
                    Some(own) => own.join(&networks),
                    None => networks,
                },
            })
        });
        *self.overlay.locked() = layer;
    }

    /// The overlay in force, if any.
    fn layer(&self) -> Option<Arc<Layer>> {
        self.overlay.locked().clone()
    }

    /// True when requests are spaced per network too.
    pub fn paces_networks(&self) -> bool {
        self.networks.is_some() || self.layer().is_some()
    }

    /// `device`'s gate: one permit, held by whichever request to it is
    /// outstanding, and from request to request by the ones kept
    /// [`together`](Self::together). A managed COV subscription takes it
    /// for its renewals.
    pub fn gate(&self, device: &DeviceAddress) -> Arc<Semaphore> {
        self.device_gate(device).permit()
    }

    fn device_gate(&self, device: &DeviceAddress) -> Arc<DeviceGate> {
        let mut gates = self.gates.locked();
        if let Some(gate) = gates.get(device) {
            return Arc::clone(gate);
        }
        let gate = Arc::new(DeviceGate::new());
        gates.insert(device.clone(), Arc::clone(&gate));
        gate
    }

    /// The path to `network`, none to the local one.
    fn path(&self, network: u16) -> Option<Arc<Path>> {
        (network != 0).then(|| Arc::clone(self.paths.locked().entry(network).or_default()))
    }

    /// Run `future` with the requests it makes to `device` kept together:
    /// no other request to `device` under these limits goes between them.
    /// [`Device::together`](crate::Device::together) is the same for a
    /// handle, and says how the requests go; this is for a front end that
    /// holds no [`Client`](crate::Client), and so names the `longest` time
    /// the device is held itself, counted from when the unit has its gate,
    /// and behind a router from when its first request could also have its
    /// turn on the path.
    ///
    /// Units go ahead of all other requests at the rates. So those that
    /// follow one another without a pause can take the whole rate, and leave
    /// none of it to other requests, a watch hub's polls included. A pause
    /// between them makes room for the others.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use bacnet_ops::DeviceAddress;
    /// # use bacnet_ops::limits::{RequestLimits, TogetherError};
    /// # async fn f(limits: &RequestLimits, device: &DeviceAddress) -> Result<(), TogetherError> {
    /// limits
    ///     .together(device, Duration::from_secs(10), async {
    ///         for _ in 0..2 {
    ///             let turn = limits.turn(device).await?;
    ///             // Send one request and wait for its answer here.
    ///             drop(turn);
    ///         }
    ///         Ok(())
    ///     })
    ///     .await
    /// # }
    /// ```
    ///
    /// # Panics
    ///
    /// When `future` makes its first request to `device` outside a Tokio
    /// runtime with its time enabled: a task ends the longest time.
    pub async fn together<F: Future>(
        &self,
        device: &DeviceAddress,
        longest: Duration,
        future: F,
    ) -> F::Output {
        let device = device.clone();
        self.together_at(move || device.clone(), longest, future)
            .await
    }

    /// Wait for `device`'s gate, for one behind a router then for the turn
    /// on the path to its network, and then for this request's slot under
    /// its network's rate (when the limits pace networks) and the global
    /// one. The turn holds the gate and the path until it is dropped, so
    /// keep it for exactly the one request.
    ///
    /// **A job that holds a turn and takes a second one waits for ever**, for
    /// the same device, and for another device on the same network behind a
    /// router. For several requests to one device make the turn the next
    /// one's with [`again`](Self::again). Drop it before asking another
    /// device on that network.
    ///
    /// The caller's token, when its [`Account`] has a bucket, comes first,
    /// so a caller waiting for its own rate doesn't hold the device's gate.
    /// The gate and the path come next so a request queued behind another
    /// one to the same device, or to the same network behind a router, holds
    /// no slot meanwhile. The wait is cancel-safe: a dropped wait leaves the
    /// queues. One that nobody polls is handed the gate all the same, and
    /// waits for the path without holding it up. While requests kept
    /// [`together`](Self::together) wait for the gate or the path, this one
    /// lets them go first, giving up what they wait for and its slot if it
    /// had them and hasn't gone. On the path new units, requests like this
    /// one and those of a watch [`Hub`](crate::watch::hub::Hub) go in turn
    /// where all of them wait, in this order at first; but once a request
    /// like this one or a hub's was out for a second or longer, a unit is
    /// next. So this one waits there for the request that is out, for units
    /// that have begun, and then, for itself and for each like it that came
    /// before, for one more unit, or two where such requests go unanswered,
    /// and one request of a hub's at the most.
    ///
    /// While it waits for its slot with the path in hand, nothing else goes
    /// to that network. Units that follow one another without a pause can
    /// make that long, as [`together`](Self::together) says.
    ///
    /// # Errors
    ///
    /// Only inside [`together`](Self::together), and with nothing sent or
    /// charged: [`TogetherError::TimeOver`] once its longest time is over,
    /// and [`TogetherError::GateHeld`] for another device than its own
    /// while others hold or wait for that one so.
    pub async fn turn(&self, device: &DeviceAddress) -> Result<Turn, TogetherError> {
        let inside = unit::current();
        let account = account::current();
        let agent = account.as_deref().is_some_and(Account::is_agent);
        let gate = self.device_gate(device);
        let network = device.network();
        let own = inside
            .as_ref()
            .and_then(|unit| unit.of(&self.gates, device, &gate));
        if let Some(unit) = own {
            let mut wait = unit.turn(self, (network, &gate), agent);
            return paid(account.as_deref(), Some(unit), wait.as_mut()).await;
        }
        if let Some(unit) = &inside {
            let mut wait = unit.elsewhere(self, (network, &gate), agent);
            return paid(account.as_deref(), Some(unit), wait.as_mut()).await;
        }
        let mut tickets = Tickets::new(Class::Other);
        let wait = pin!(self.single((network, &gate), &mut tickets, agent, false, None));
        paid(account.as_deref(), None, wait).await
    }

    /// Make `turn`, whose request has ended, that of one more to the same
    /// device, as a log page's later requests are: the caller's token, the
    /// turn on the path for a device behind a router, waited for anew as
    /// others may have come, and slots under the rates, charged as a request
    /// of its own. The device's gate is kept throughout.
    ///
    /// ```
    /// # use bacnet_ops::DeviceAddress;
    /// # use bacnet_ops::limits::{RequestLimits, TogetherError};
    /// # async fn f(limits: &RequestLimits, device: &DeviceAddress) -> Result<(), TogetherError> {
    /// let turn = limits.turn(device).await?;
    /// // Send one request and wait for its answer here.
    /// let turn = limits.again(turn).await?;
    /// // And the next one, with no other to the device between them.
    /// drop(turn);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Only inside [`together`](Self::together), and with nothing sent or
    /// charged: [`TogetherError::TimeOver`] once its longest time is over.
    /// The turn is given up then, as it is when the wait is dropped.
    ///
    /// Behind a router the wait can take as long as other devices there
    /// leave requests unanswered. A write that the request before it allows
    /// goes by [`again_keeping_path`](Self::again_keeping_path) instead.
    pub async fn again(&self, mut turn: Turn) -> Result<Turn, TogetherError> {
        // Others go meanwhile.
        turn.path = None;
        let network = turn.network;
        let account = account::current();
        let agent = account.as_deref().is_some_and(Account::is_agent);
        let inside = unit::current();
        turn.path = if let Some(own) = &turn.unit {
            let mut wait = own.again(self, network, agent);
            paid(account.as_deref(), Some(own.unit()), wait.as_mut()).await?
        } else if let Some(unit) = &inside {
            let mut wait = unit.again(self, network, agent);
            paid(account.as_deref(), Some(unit), wait.as_mut()).await?
        } else {
            let mut tickets = Tickets::new(Class::Other);
            let wait = pin!(self.placed(network, &mut tickets, agent, || None));
            paid(account.as_deref(), None, wait).await?
        };
        Ok(turn)
    }

    /// [`again`](Self::again), for a request that none of ours may come
    /// before, as a write whose target was just read: the turn on the path
    /// to a network behind a router is kept too, so nothing under these
    /// limits goes there in between. All others to that network wait
    /// meanwhile, so use it for no more than such a pair. As with a request
    /// that is out, they do so whether or not the wait is polled.
    ///
    /// So it waits for as little as it can: for a slot under the rates,
    /// which it takes as the later requests of a unit do. Only those of
    /// units that have begun go before it there, and only if they came
    /// before the turn's first request. It doesn't wait for the caller's
    /// token. It owes that, and the caller's next request waits for one
    /// more; if it doesn't go, it owes nothing.
    ///
    /// # Errors
    ///
    /// As [`again`](Self::again).
    pub async fn again_keeping_path(&self, turn: Turn) -> Result<Turn, TogetherError> {
        let start = Instant::now();
        let account = account::current();
        let agent = account.as_deref().is_some_and(Account::is_agent);
        // Not waited for, as the network would wait too.
        let bucket = account.as_deref().and_then(Account::bucket);
        let token = bucket.and_then(TokenBucket::book).map(|(token, _)| token);
        let mut tickets = Tickets::keeping(turn.path.as_ref().map(PathTurn::ask));
        let network = Some(turn.network);
        let own = turn.unit.as_ref().map(|own| Arc::clone(own.unit()));
        match own.or_else(unit::current) {
            Some(unit) => unit.paced(self, network, tickets, agent).await?,
            None => self.pace(network, &mut tickets, agent, None).await?,
        }
        if let Some(path) = &turn.path {
            path.goes();
        }
        went(account.as_deref(), token, start);
        Ok(turn)
    }

    /// Wait for the slot of a request that is no one device's, as a Who-Is
    /// is, and so takes no turn: the caller's token, then the rate of the
    /// `network` it goes to, if that is a single one, and the global rate. It
    /// waits for no device and for no path, so a device that doesn't answer
    /// holds up none of these. A request to a device takes a
    /// [`turn`](Self::turn), and a later one in the same turn takes it
    /// [`again`](Self::again).
    ///
    /// # Errors
    ///
    /// Only inside [`together`](Self::together), and with nothing sent or
    /// charged: [`TogetherError::TimeOver`] once its longest time is over.
    pub async fn without_turn(&self, network: Option<u16>) -> Result<(), TogetherError> {
        let inside = unit::current();
        let account = account::current();
        let agent = account.as_deref().is_some_and(Account::is_agent);
        let mut tickets = Tickets::new(Class::Other);
        if let Some(unit) = &inside {
            let mut wait = unit.paced(self, network, tickets, agent);
            return paid(account.as_deref(), Some(unit), wait.as_mut()).await;
        }
        let wait = pin!(self.pace(network, &mut tickets, agent, None));
        paid(account.as_deref(), None, wait).await
    }

    /// Wait until `device`'s gate is free and a request could go at once as
    /// far as the global rate goes, taking neither; whether the path to a
    /// network behind a router is free isn't asked. See
    /// [`wait_free`](Self::wait_free) for why. Inside
    /// [`together`](Self::together) it never waits for requests kept
    /// together: for the device they are kept at it returns at once, as
    /// the next request takes the next place ahead of the others, and it
    /// leaves [`turn`](Self::turn) to say that others hold a device so.
    pub async fn wait_device_free(&self, device: &DeviceAddress) {
        let gate = self.device_gate(device);
        match unit::current() {
            None => drop(gate.pass().await),
            Some(unit) if unit.of(&self.gates, device, &gate).is_some() => return,
            Some(_) if gate.claimed() => {}
            Some(unit) => drop(unit.within(gate.pass()).await),
        }
        self.wait_free().await;
    }

    /// The global spacing in force: the stricter of these limits' own and
    /// `layer`'s.
    fn global_spacing(&self, layer: Option<&Layer>) -> Duration {
        layer.map_or(self.interval, |layer| layer.interval.max(self.interval))
    }

    /// Wait until a request could go at once, without reserving a slot: a
    /// caller that decides only then what to send (the name reads) spends
    /// no slot on work withdrawn while it waited.
    ///
    /// That holds only while the caller doesn't await between this and the
    /// request's [`turn`](Self::turn): deciding what to send must be
    /// synchronous (the TUI's name reads take their batch under a std
    /// mutex). An await there lets other jobs book the free slot first, and
    /// the caller's request then waits for a later one, for rows that may
    /// have been withdrawn meanwhile.
    ///
    /// Inside [`together`](Self::together) it ends, at the latest, when the
    /// longest time does: [`turn`](Self::turn) then says so.
    pub async fn wait_free(&self) {
        match unit::current() {
            Some(unit) => drop(Box::pin(unit.within(self.place_free())).await),
            None => self.place_free().await,
        }
    }

    /// Wait until the global rate has a place free now.
    async fn place_free(&self) {
        // Behind every request that waits.
        let ticket = Ticket {
            class: Class::Other,
            number: u64::MAX,
        };
        loop {
            // Without spacing a request could always go at once.
            let interval = self.global_spacing(self.layer().as_deref());
            if interval.is_zero() {
                return;
            }
            // The place a request booked now would take. On a real clock the
            // wake can land just past a gap's start, too late to fit in it,
            // so a request made on return may still wait a little.
            let now = Instant::now();
            let at = self.state.locked().schedule.earliest(now, interval, ticket);
            if at <= now {
                return;
            }
            tokio::time::sleep_until(at).await;
        }
    }

    /// Requests whose slot fell in the meter's window up to now.
    pub fn recent(&self) -> usize {
        self.metered(|_| true)
    }

    /// Of [`recent`](Self::recent), those charged to an agent's
    /// [`Account`] (#2185): the requests of its tool calls, the re-read
    /// before its writes included, and of a watch hub that serves agents.
    pub fn recent_agents(&self) -> usize {
        self.metered(|agent| agent)
    }

    fn metered(&self, which: impl Fn(bool) -> bool) -> usize {
        self.state.locked().metered(Instant::now(), which)
    }
}

/// `wait`, a request's wait for the limits, after the caller's token when
/// its `account` has a bucket, and the request charged to the account once
/// it may go. A wait that ends before, dropped or refused, gives the token
/// back and charges nothing. `wait` is pinned by the caller: taken by value
/// it would be in this future twice.
async fn paid<R>(
    account: Option<&Account>,
    inside: Option<&Arc<Unit>>,
    wait: Pin<&mut impl Future<Output = Result<R, TogetherError>>>,
) -> Result<R, TogetherError> {
    let start = Instant::now();
    // Held until the request goes.
    let token = match (account.and_then(Account::bucket), inside) {
        (Some(bucket), Some(unit)) => Box::pin(unit.within(bucket.hold())).await?,
        (Some(bucket), None) => bucket.hold().await,
        (None, _) => None,
    };
    let granted = wait.await?;
    went(account, token, start);
    Ok(granted)
}

/// A request that waited since `start` goes now, for its `token`: charge it
/// to its `account`.
fn went(account: Option<&Account>, token: Option<Refund<'_>>, start: Instant) {
    if let Some(token) = token {
        token.keep();
    }
    if let Some(account) = account {
        account.count_request();
        account::waited(account, start.elapsed());
    }
    hub::goes_now();
}

#[cfg(test)]
mod giveback_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod unit_circle_tests;

#[cfg(test)]
mod unit_tests;

#[cfg(test)]
mod unit_unpolled_tests;
