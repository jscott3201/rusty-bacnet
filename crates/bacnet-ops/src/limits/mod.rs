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
//! them waits for its turn there too (#3188). The application's own requests
//! go ahead of a watch's there, by turns.
//!
//! Who goes is chosen as a place at the rates comes, for the device's gate,
//! the path and the place in one step (#3237, #3270): of all that wait, by
//! the order in `limits/queue.rs`.

mod account;
mod gate;
mod hub;
mod pace;
mod path;
mod queue;
mod rates;
pub mod records;
mod renewal_doubt;
mod renewal_turns;
mod renewals;
mod sent;
mod spread;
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
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use self::gate::{DeviceGate, Holds};
pub(crate) use self::hub::{HubAsk, Went, Whom};
use self::pace::never;
use self::path::Rank;
use self::queue::{Ask, PathTurn, Queue};
use self::rates::{Layer, Networks, spacing};
pub(crate) use self::renewal_doubt::Doubt;
use self::spread::Spread;
pub(crate) use self::unit::kept_together;
use self::unit::{Unit, UnitTurn};
use crate::device::DeviceAddress;

/// How long, in seconds, the request-rate meter ([`RequestLimits::recent`])
/// remembers a request.
pub const METER_WINDOW_SECS: u64 = 10;

/// Spaces requests evenly: at most `per_second` a second across every job,
/// the browser's and the watch list's alike, renewals of its subscriptions
/// among them. Whoever waits for a place waits
/// in one line, and who goes is chosen as the place comes: no place is
/// booked ahead, so a wait that is dropped leaves none empty (#2202, #3270).
/// It also remembers when recent requests went, for the request-rate meter.
///
/// The rate is an upper limit. The next place comes a spacing after the last
/// request went, and a request that goes a little late moves it.
///
/// It also holds each device's gate: a one-permit semaphore that a request
/// to the device holds from before its place until its answer (see
/// [`turn`](Self::turn)); and for each network behind a router the turn on
/// the path there, which a request to any of its devices has from its place
/// until its answer. The std mutexes are held only for a few steps, never
/// across an await.
///
/// The renewals of a watch's subscriptions go ahead of the others that wait,
/// since a subscription that isn't renewed in time ends ([`renewals`](Self::renewals),
/// #3241). They need `subscriptions / (lifetime - margin)` places a second, and
/// can have three quarters of the rate beside requests that always wait, three
/// fifths if some of those always wait behind the renewals' own router, three
/// eighths beside one unit ([`together`](Self::together)) that goes on for
/// longer than the margin, and three fifths beside short units that follow
/// each other. A host should stay well below that: what renewals take is
/// missing for units and polls, half each while units follow one another. A
/// network behind a router has few places beside units on the local one that
/// follow each other without a pause: with a rate of ten and answers after
/// 150 ms it had one a second for its own requests, renewals not counted, and
/// 0.6 where the renewals there needed two.
///
/// After a long unit behind a router, requests that wait on that network go
/// before those to other networks until the time that the unit had the path is
/// paid. The longer the unit, the longer the others wait: 56.5 seconds after
/// one of 1,000 requests, at ten requests a second. So keep units short;
/// [`Device::together`](crate::Device::together) has the figures.
///
/// Everything that shares these limits shares the turns: the
/// [`Device`](crate::Device) handles and the watch hubs of one
/// [`Client`](crate::Client). Those of two clients don't. A request made on
/// the low-level client itself takes no turn, nor does a renewal of a managed
/// subscription that was made there without [`renewals`](Self::renewals): one
/// to the same network may still go first there, and a request that has its
/// turn then waits in the client, its place at the rates taken.
///
/// Requests on several Tokio runtimes can share these limits while each
/// runtime runs. If one stops running and still has a wait that began there,
/// neither polled nor dropped, a request elsewhere can wait behind that until
/// another one is made or polled, or that runtime is dropped.
pub struct RequestLimits {
    /// Those that wait, and the rates and paths that they wait for.
    queue: Arc<Queue>,
    gates: Arc<Gates>,
    /// Tells of the silent devices on a network that answer again.
    back: Mutex<HashMap<u16, watch::Sender<()>>>,
    /// Sets the renewals of the hubs' subscriptions apart.
    spread: Spread,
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
    // Dropped in this order, so that the gate is free as the path gets free.
    /// The device's gate; `None` for a unit's turn, whose unit has that.
    _holds: Option<Holds>,
    path: Option<Box<PathTurn>>,
    unit: Option<UnitTurn>,
    /// The device's gate, whoever holds it.
    gate: Arc<DeviceGate>,
}

/// How long the meter remembers a request.
const METER_WINDOW: Duration = Duration::from_secs(METER_WINDOW_SECS);

impl RequestLimits {
    /// A cap of `per_second` requests a second; 0 means no cap.
    pub fn new(per_second: u32) -> Self {
        Self {
            queue: Arc::new(Queue::new(spacing(per_second))),
            gates: Arc::default(),
            back: Mutex::default(),
            spread: Spread::default(),
        }
    }

    /// These limits, with a rate per network as well: `default` requests a
    /// second for any network (0 for no cap of its own), and `rates` for
    /// the networks named, network 0 being the local one. The network
    /// number doesn't say what link lies behind a router, so a slow MS/TP
    /// trunk has to be named.
    ///
    /// As the global rate, each is an upper limit: two requests to a
    /// network leave at least its spacing apart, whatever waits for other
    /// networks meanwhile (#3237).
    pub fn with_network_rates(
        self,
        default: u32,
        rates: impl IntoIterator<Item = (u16, u32)>,
    ) -> Self {
        self.queue.set_networks(Networks::new(default, rates));
        self
    }

    /// Let `overlay` join these limits until it is replaced or cleared
    /// (`None`): requests then keep to the stricter of the two global
    /// rates, and per network to the stricter of the two. The switch
    /// takes effect from the next request, for those that wait already too;
    /// no client is rebuilt.
    pub fn set_overlay(&self, overlay: Option<&Overlay>) {
        self.queue.set_layer(|own| {
            overlay.map(|overlay| {
                let networks = Networks::new(overlay.network, overlay.rates.iter().copied());
                Layer {
                    interval: spacing(overlay.global),
                    networks: match own {
                        Some(own) => own.join(&networks),
                        None => networks,
                    },
                }
            })
        });
    }

    /// True when requests are spaced per network too.
    pub fn paces_networks(&self) -> bool {
        self.queue.paces_networks()
    }

    fn device_gate(&self, device: &DeviceAddress) -> Arc<DeviceGate> {
        let mut gates = self.gates.locked();
        if let Some(gate) = gates.get(device) {
            return Arc::clone(gate);
        }
        let gate = Arc::new(DeviceGate::new(device.network()));
        gates.insert(device.clone(), Arc::clone(&gate));
        gate
    }

    /// Run `future` with the requests it makes to `device` kept together:
    /// no other request to `device` under these limits goes between them.
    /// [`Device::together`](crate::Device::together) is the same for a
    /// handle, and says how the requests go; this is for a front end that
    /// holds no [`Client`](crate::Client), and so names the `longest` time
    /// the device is held itself. That counts from when the unit has its
    /// device and its first place, and not while it waits for these.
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

    /// Wait until one request may go to `device`: until that has no other
    /// under these limits, a place has come at its network's rate and at the
    /// global one, and, behind a router, the path to its network is free.
    /// The turn holds the device and the path until it is dropped, so keep
    /// it for exactly the one request, and send that with
    /// [`Turn::send`], which tells the limits whether it was answered.
    ///
    /// **A job that holds a turn and takes a second one waits for ever**, for
    /// the same device, and for another device on the same network behind a
    /// router. For several requests to one device make the turn the next
    /// one's with [`again`](Self::again). Drop it before asking another
    /// device on that network.
    ///
    /// The caller's token, when its [`Account`] has a bucket, comes first,
    /// so a caller waiting for its own rate doesn't hold the device's gate.
    /// Then the gate, and with that the request waits in line for its place.
    /// Who goes is chosen as a place comes: a request like this one goes in
    /// the order it came, in the places that those kept
    /// [`together`](Self::together) leave, which is every second one or so
    /// while many of them wait. Behind a router it also takes turns with
    /// those and with the requests of a watch [`Hub`](crate::watch::hub::Hub)
    /// for the path.
    ///
    /// **Behind a router a silent device is asked less often.** After an own
    /// request there that wasn't answered, the next one to a device that
    /// left its last one unanswered waits for as long as that was out, if
    /// requests kept together or a watch's to devices that answer want the
    /// path. An answer ends that.
    ///
    /// The wait is cancel-safe: one that is dropped leaves no place empty.
    /// But a place waits for the request it is given to, 50 ms at first and
    /// up to 800 ms as that misses more of them. So **poll the wait at least
    /// twice a second**, and don't leave it in a `select!` or a stream while
    /// awaiting something else: one polled seldom can wait for very long
    /// while others fill the rate, though it holds these up for 1.6 s in all
    /// at the most.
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
        let account = account.as_deref();
        let agent = account::is_agent(account);
        let gate = self.device_gate(device);
        let network = device.network();
        let own = inside
            .as_ref()
            .and_then(|unit| unit.of(&self.gates, device, &gate));
        if let Some(unit) = own {
            let mut wait = unit.turn(self, (network, &gate), agent);
            return paid(account, Some(unit), wait.as_mut()).await;
        }
        let asks = || self.asks(Some(network), Rank::Own, agent);
        if let Some(unit) = &inside {
            let mut wait = unit.elsewhere(self, asks, &gate);
            return paid(account, Some(unit), wait.as_mut()).await;
        }
        let wait = pin!(async { self.single(asks(), &gate, false, never).await });
        paid(account, None, wait).await
    }

    /// Make `turn`, whose request has ended, that of one more to the same
    /// device, as a log page's later requests are: with the caller's token
    /// it waits in line anew, for a place at the rates and for the path to a
    /// device behind a router, and is charged as a request of its own. The
    /// device's gate is kept throughout.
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
        let (network, gate) = (turn.gate.network, &turn.gate);
        let account = account::current();
        let account = account.as_deref();
        let agent = account::is_agent(account);
        let inside = unit::current();
        let asks = || self.asks(Some(network), Rank::Own, agent);
        turn.path = if let Some(own) = &turn.unit {
            let mut wait = own.again(self, (network, gate), agent);
            paid(account, Some(own.unit()), wait.as_mut()).await?
        } else if let Some(unit) = &inside {
            let mut wait = unit.placed(self, asks, Some(gate));
            paid(account, Some(unit), wait.as_mut()).await?
        } else {
            let wait = pin!(async { self.placed(asks(), Some(gate), never).await });
            paid(account, None, wait).await?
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
    /// So it waits for as little as it can: for a place at the rates, which
    /// it takes as the later requests of a unit do. Those of units that came
    /// before the turn's first request go before it there, and one request
    /// that is no unit's after eight places of units in a row. It doesn't wait for the caller's
    /// token. It owes that, and the caller's next request waits for one
    /// more; if it doesn't go, it owes nothing.
    ///
    /// # Errors
    ///
    /// As [`again`](Self::again).
    pub async fn again_keeping_path(&self, turn: Turn) -> Result<Turn, TogetherError> {
        let start = Instant::now();
        let account = account::current();
        let account = account.as_deref();
        // Not waited for, as the network would wait too.
        let bucket = account.and_then(Account::bucket);
        let token = bucket.and_then(TokenBucket::book).map(|(token, _)| token);
        let number = turn.path.as_deref().map(PathTurn::number);
        let asks = Ask {
            network: Some(turn.gate.network),
            rank: Rank::Keeping,
            number: number.unwrap_or_else(|| self.number()),
            agent: account::is_agent(account),
        };
        let own = turn.unit.as_ref().map(|own| Arc::clone(own.unit()));
        // The turn on the path is `turn`'s still.
        match own.or_else(unit::current) {
            Some(unit) => unit.placed(self, move || asks, Some(&turn.gate)).await?,
            None => self.placed(asks, Some(&turn.gate), never).await?,
        };
        went(account, token, start);
        Ok(turn)
    }

    /// Wait for the place of a request that is no one device's, as a Who-Is
    /// is, and so takes no turn: the caller's token, then the rate of the
    /// `network` it goes to, if that is a single one, and the global rate. It
    /// waits for no device and for no path, so a device that doesn't answer
    /// holds up none of these. On a network behind a router or with a rate of
    /// its own, new units go before it, but no second one while it is the
    /// first of these that waits there, and of a long unit eight requests in a
    /// row. Without a rate of the network's own it has its turn at the places
    /// that units owe to others, too. With one it can still wait until a long
    /// unit, there or elsewhere, is through and all that it owes is paid, and
    /// such requests pile up if they come more often than units begin there.
    ///
    /// Beside [`renewals`](Self::renewals) of subscriptions it waits for the
    /// one place in four that is the others', in line with those to any
    /// network (#3321). On a network with a rate of its own it goes
    /// before the renewals there that came after it.
    ///
    /// A request to a device takes a [`turn`](Self::turn), and a later one in
    /// the same turn takes it [`again`](Self::again).
    ///
    /// # Errors
    ///
    /// Only inside [`together`](Self::together), and with nothing sent or
    /// charged: [`TogetherError::TimeOver`] once its longest time is over.
    pub async fn without_turn(&self, network: Option<u16>) -> Result<(), TogetherError> {
        let inside = unit::current();
        let account = account::current();
        let account = account.as_deref();
        let asks = || self.asks(network, Rank::Free, account::is_agent(account));
        if let Some(unit) = &inside {
            let mut wait = unit.placed(self, asks, None);
            paid(account, Some(unit), wait.as_mut()).await?;
            return Ok(());
        }
        let wait = pin!(async { self.placed(asks(), None, never).await });
        paid(account, None, wait).await?;
        Ok(())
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
        let waits = self.at_a_gate();
        match unit::current() {
            None => drop(gate.pass().await),
            Some(unit) if unit.of(&self.gates, device, &gate).is_some() => return,
            Some(unit) => drop(Box::pin(unit.within(gate.unclaimed(gate.pass()))).await),
        }
        // It had the gate, if only for a moment.
        drop(waits);
        self.wait_free().await;
    }

    /// Wait until a request could go at once, without taking a place: a
    /// caller that decides only then what to send (the name reads) spends
    /// none on work withdrawn while it waited.
    ///
    /// That holds only while the caller doesn't await between this and the
    /// request's [`turn`](Self::turn): deciding what to send must be
    /// synchronous (the TUI's name reads take their batch under a std
    /// mutex). An await there lets other jobs take the free place first, and
    /// the caller's request then waits for a later one, for rows that may
    /// have been withdrawn meanwhile.
    ///
    /// Inside [`together`](Self::together) it ends, at the latest, when the
    /// longest time does: [`turn`](Self::turn) then says so.
    pub async fn wait_free(&self) {
        match unit::current() {
            Some(unit) => drop(Box::pin(unit.within(self.queue.is_free())).await),
            None => self.queue.is_free().await,
        }
    }

    /// Requests that went in the meter's window up to now.
    pub fn recent(&self) -> usize {
        self.queue.metered(|_| true)
    }

    /// Of [`recent`](Self::recent), those charged to an agent's
    /// [`Account`] (#2185): the requests of its tool calls, the re-read
    /// before its writes included, and of a watch hub that serves agents.
    pub fn recent_agents(&self) -> usize {
        self.queue.metered(|agent| agent)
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
mod gate_tests;

#[cfg(test)]
mod giveback_tests;

#[cfg(test)]
mod pace_tests;

#[cfg(test)]
mod patience_tests;

#[cfg(test)]
mod queue_random_tests;

#[cfg(test)]
mod renewal_tests;

#[cfg(test)]
mod renewal_row_tests;

#[cfg(test)]
mod renewal_turns_tests;

#[cfg(test)]
mod renewal_doubt_tests;

#[cfg(test)]
mod renewal_gate_tests;

#[cfg(test)]
mod share_tests;

#[cfg(test)]
mod debt_tests;

#[cfg(test)]
mod overtaken_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod turnless_tests;

#[cfg(test)]
mod unit_circle_tests;

#[cfg(test)]
mod unit_tests;

#[cfg(test)]
mod unit_unpolled_tests;
