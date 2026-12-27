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

mod account;
mod gate;
mod pace;
pub mod records;
mod schedule;
mod together;
mod unit;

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
use self::pace::{Layer, Networks, Slots, Tickets, spacing};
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
/// [`turn`](Self::turn)). The std mutex around the map is held only to look
/// a gate up, never across an await.
pub struct RequestLimits {
    interval: Duration,
    state: Mutex<Slots>,
    /// The number of the next [`Ticket`]; every rate draws from it, as an
    /// overlay replaces the networks' schedules.
    tickets: AtomicU64,
    gates: Arc<Gates>,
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

/// A request's turn at its device: the device's gate, held until this is
/// dropped, on every path out of the request (an answer, an error, or the
/// request's future dropped). Inside a unit
/// ([`RequestLimits::together`]) the unit keeps the gate, and the drop lets
/// its next request go.
#[must_use = "the device's gate is held only while the turn lives"]
pub struct Turn {
    _gate: Option<OwnedSemaphorePermit>,
    _unit: Option<UnitTurn>,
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

    /// Run `future` with the requests it makes to `device` kept together:
    /// no other request to `device` under these limits goes between them.
    /// [`Device::together`](crate::Device::together) is the same for a
    /// handle, and says how the requests go; this is for a front end that
    /// holds no [`Client`](crate::Client), and so names the `longest` time
    /// the device is held itself, counted from when the unit has its gate.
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

    /// Wait for `device`'s gate, then for this request's slot under its
    /// network's rate (when the limits pace networks) and the global one.
    /// The turn holds the gate until it is dropped, so keep it for exactly
    /// the one request: a job that takes a second turn while holding the
    /// first waits on itself.
    ///
    /// The caller's token, when its [`Account`] has a bucket, comes first,
    /// so a caller waiting for its own rate doesn't hold the device's gate.
    /// The gate comes next so a request queued behind another one to the
    /// same device holds no slot meanwhile. The wait is cancel-safe: a
    /// dropped wait leaves the semaphore's queue. While requests kept
    /// [`together`](Self::together) wait for the gate, this one lets them
    /// go first, giving up the gate and its slot if it had them and hasn't
    /// gone.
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
            let turn = paid(account.as_deref(), Some(unit), wait.as_mut()).await?;
            return Ok(Turn {
                _gate: None,
                _unit: Some(turn),
            });
        }
        let permit = if let Some(unit) = &inside {
            let mut wait = unit.elsewhere(self, (network, &gate), agent);
            paid(account.as_deref(), Some(unit), wait.as_mut()).await?
        } else {
            let wait = pin!(self.single((network, &gate), agent, false, None));
            paid(account.as_deref(), None, wait).await?
        };
        Ok(Turn {
            _gate: permit,
            _unit: None,
        })
    }

    /// A slot for one more request while the caller already holds its
    /// device's turn, as a log page's later requests do: the caller's
    /// token, then `network`'s rate and the global rate, charged as a
    /// request of its own.
    ///
    /// # Errors
    ///
    /// Only inside [`together`](Self::together), and with nothing sent or
    /// charged: [`TogetherError::TimeOver`] once its longest time is over.
    pub async fn slot(&self, network: Option<u16>) -> Result<(), TogetherError> {
        let inside = unit::current();
        let account = account::current();
        let agent = account.as_deref().is_some_and(Account::is_agent);
        if let Some(unit) = &inside {
            let (unit, class) = unit.further(network);
            let mut wait = unit.slot(self, network, class, agent);
            return paid(account.as_deref(), Some(unit), wait.as_mut()).await;
        }
        let mut tickets = Tickets::new(Class::Other);
        let wait = pin!(self.pace(network, &mut tickets, agent, None));
        paid(account.as_deref(), None, wait).await
    }

    /// Wait until `device`'s gate is free and a request could go at once,
    /// taking neither; see [`wait_free`](Self::wait_free) for why. Inside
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

    /// Wait for this request's slot under the rate cap alone; a request to
    /// a device takes a [`turn`](Self::turn), which includes one. The call's
    /// [`Account`], if any, is charged as by [`slot`](Self::slot).
    ///
    /// # Errors
    ///
    /// As [`slot`](Self::slot).
    pub async fn acquire(&self) -> Result<(), TogetherError> {
        self.slot(None).await
    }

    /// Wait until a request could go at once, without reserving a slot: a
    /// caller that decides only then what to send (the name reads) spends
    /// no slot on work withdrawn while it waited.
    ///
    /// That holds only while the caller doesn't await between this and its
    /// [`acquire`](Self::acquire): deciding what to send must be
    /// synchronous (the TUI's name reads take their batch under a std
    /// mutex). An await there lets other jobs book the free slot first, and
    /// the caller's request then waits for a later one, for rows that may
    /// have been withdrawn meanwhile.
    ///
    /// Inside [`together`](Self::together) it ends, at the latest, when the
    /// longest time does: [`acquire`](Self::acquire) then says so.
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
    if let Some(token) = token {
        token.keep();
    }
    if let Some(account) = account {
        account.count_request();
        account::waited(account, start.elapsed());
    }
    Ok(granted)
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
