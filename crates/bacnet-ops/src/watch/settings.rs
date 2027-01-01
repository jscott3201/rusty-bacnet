//! What an application sets of its watches ([`WatchSettings`]: the COV
//! lifetime, the poll interval, subscribe or poll only), the [`Lifetime`]
//! they take, and the pool of hubs a client's watches run on, one a set
//! of settings (#2603).
//!
//! A [`Client`](crate::Client) keeps default settings, which its connect
//! builder sets ([`BipConnect::watch_settings`](crate::client::BipConnect::watch_settings)),
//! and [`Client::watch`](crate::Client::watch) uses them;
//! [`Client::watch_with`](crate::Client::watch_with) takes others for one
//! watch. Watches with equal settings share one hub, so a point two of
//! them hold is one subscription; watches with other settings run on
//! another hub, in a range of subscriber process identifiers of its own,
//! so no hub ever mixes two lifetimes. A pooled hub lives while a watch on
//! it lives or one of its tasks runs (a cancel included), then gives its
//! range back to the client.

use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use bacnet_types::error::Refusal;
use bacnet_types::sync::MutexExt;

use super::WatchError;
use super::hub::{
    Backoff, Hub, Inner, MIN_POLL, MissingDevice, POLL_FLOOR, Reads, Tasks, WatchOptions,
    renewal_margin,
};
use super::stream::MAX_WATCHED;

/// A COV subscription's lifetime in seconds: never zero, so never the
/// subscription that doesn't lapse, and at most [`MAX`](Self::MAX), eight
/// hours, the longest every device is obliged to take (Clauses 13.14.1.1.4
/// and 13.15.1.1.4). A device that takes no longer may refuse a longer
/// one, and its point would then be polled for good
/// ([`Why::Refused`](super::Why::Refused)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Lifetime(pub(in crate::watch) NonZeroU32);

impl Lifetime {
    /// Five minutes, a watch's default.
    pub const DEFAULT: Self = Self(NonZeroU32::new(300).expect("300 is not zero"));

    /// Eight hours (28,800 s), the longest lifetime taken.
    pub const MAX: Self = Self(NonZeroU32::new(28_800).expect("28,800 is not zero"));

    /// A lifetime of `secs`, 1 to 28,800.
    ///
    /// # Errors
    ///
    /// [`WatchError::Settings`] for 0, which would ask for a subscription
    /// that never lapses, and for more than [`MAX`](Self::MAX).
    pub fn new(secs: u32) -> Result<Self, WatchError> {
        NonZeroU32::new(secs)
            .filter(|secs| *secs <= Self::MAX.0)
            .map(Self)
            .ok_or_else(|| {
                WatchError::Settings(
                    Refusal::new("a COV lifetime is 1 to {} seconds, not {}")
                        .with_values(u64::from(Self::MAX.secs()), u64::from(secs)),
                )
            })
    }

    /// The lifetime in seconds, 1 to 28,800.
    pub fn secs(self) -> u32 {
        self.0.get()
    }

    pub(in crate::watch) fn duration(self) -> Duration {
        Duration::from_secs(u64::from(self.secs()))
    }
}

/// What a watch sets: each subscription's lifetime, the time between
/// two polls of a device, and whether points are subscribed at all.
///
/// The default is a client's own unless its builder set others
/// ([`BipConnect::watch_settings`](crate::client::BipConnect::watch_settings)):
/// five-minute subscriptions, polls every 10 s, COV where the
/// device takes it. Equal settings share one hub
/// ([`Client::watch_with`](crate::Client::watch_with));
/// [`validate`](Self::validate) says whether a hub takes them.
///
/// ```
/// use std::time::Duration;
/// use bacnet_ops::watch::WatchSettings;
/// use bacnet_ops::watch::hub::Lifetime;
///
/// # fn main() -> Result<(), bacnet_ops::watch::WatchError> {
/// let settings = WatchSettings::default()
///     .with_lifetime(Lifetime::new(3600)?)
///     .with_poll_every(Duration::from_secs(30));
/// settings.validate()?;
/// let polled = WatchSettings::default().with_subscribe(false);
/// assert!(!polled.subscribe);
/// # Ok(()) }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct WatchSettings {
    /// Each COV subscription's lifetime, renewed before it ends.
    pub lifetime: Lifetime,
    /// The time from the start of one poll of a device to the start of the
    /// next, all its polled points read together: 1 s to an hour. A poll
    /// still running when the next is due skips it. One held up by the
    /// device's other work goes as soon as it can, and the next is due this
    /// long after it starts. While the subscriptions of many devices start, a
    /// poll waits longer for its place at a request rate, so watch them a few
    /// devices at a time where that matters: see
    /// [`WatchOptions::poll_every`](super::hub::WatchOptions::poll_every).
    pub poll_every: Duration,
    /// How many probes in a row a device must leave unanswered before its
    /// points are [`State::Unreachable`](super::State::Unreachable) for its
    /// silence (#3188): 1, the default, to 5. A probe is one small read of
    /// one of its points, or of which instance the device is, sent once as
    /// soon as another request went unanswered, each of something else than
    /// the one before. Any answer shows that the device is there, and only the point
    /// it doesn't answer for is unreachable
    /// ([`Why::Unanswered`](super::Why::Unanswered)). More than 1 suits a link
    /// that loses answers; each takes one APDU timeout more until a device
    /// that is gone is reported. For a device that takes longer than one
    /// timeout to answer, see
    /// [`WatchOptions::silent_after`](super::hub::WatchOptions::silent_after).
    pub silent_after: u8,
    /// Subscribe each point for COV where its device takes it; `false`
    /// polls every point and sends no subscription
    /// ([`Why::PollOnly`](super::Why::PollOnly)).
    pub subscribe: bool,
    /// The most points of one device the hub subscribes at once, every
    /// watch on it together (#3138); `None`, the default, for no cap of its
    /// own. A client that shares a device's subscription table with
    /// another sets it below the table's size, so it leaves the other
    /// client room. The points beyond it are polled
    /// ([`Why::Capped`](super::Why::Capped)); which points hold the
    /// subscriptions goes by [`PointOptions::priority`](super::PointOptions::priority),
    /// then by which was watched first, and a slot let go passes to the next
    /// point in that order. At least 1.
    ///
    /// The number counts for each instance that points name with an address
    /// ([`Binding::Exactly`](super::Binding::Exactly)), and apart for the
    /// points that name the address alone. So one address may hold more than
    /// that: if it is watched both with and without an instance; if several
    /// instances are named there, as of a gateway that answers for each; and
    /// for one lifetime after a device was exchanged for another, as the first
    /// one's subscriptions may still be held there. A host that names several
    /// at one address divides the number itself.
    pub max_subscriptions: Option<usize>,
    /// How often to read each subscribed point again, beside its
    /// notifications, to see that its subscription still notifies (#3137);
    /// `None`, the default, for no check reads. A check read rides in the
    /// device's next poll, batched with its polled points under the same
    /// limits (the device's gate and the client's rate), so a point has at
    /// most one in a poll. It is the poll interval to an hour.
    ///
    /// Without it, a subscribed point that goes quiet is current only as
    /// far as its device keeps notifying: silence means no change past the
    /// device's increment, or a device that stopped notifying, which the
    /// hub finds only when a renewal fails. With it, each check read's
    /// update moves [`updated`](super::Update::updated) on
    /// ([`Via::Check`](super::Via::Check)), so a point's age tells how long
    /// since its value was last known. Each read is judged against the
    /// value the device last reported, by the first read or a notification:
    /// a value further from it than the subscription's increment (the
    /// point's own, else the object's COV_Increment, else any change; any
    /// change for a value without an increment, such as a binary or
    /// multi-state one) disagrees, and the point is read again in the
    /// device's first poll from a poll interval after that read came back,
    /// so a notification under way has that long to arrive. That read
    /// disagreeing too, with no notification in
    /// between, marks the subscription silent
    /// ([`Why::Silent`](super::Why::Silent)): the point is polled and
    /// subscribed again after a backoff. A silence is seen within one check
    /// interval, rounded up to whole poll intervals, and two poll intervals
    /// more, beside the time the reads take. A check read that gets no value
    /// is counted
    /// ([`check_failures`](super::Update::check_failures)) and changes
    /// nothing else, unless the whole device turns out to be silent
    /// ([`State::Unreachable`](super::State::Unreachable)): none goes then.
    pub check_every: Option<Duration>,
}

impl Default for WatchSettings {
    fn default() -> Self {
        Self {
            lifetime: Lifetime::DEFAULT,
            poll_every: MIN_POLL,
            silent_after: 1,
            subscribe: true,
            max_subscriptions: None,
            check_every: None,
        }
    }
}

impl WatchSettings {
    /// These settings with subscriptions of `lifetime`.
    #[must_use]
    pub fn with_lifetime(mut self, lifetime: Lifetime) -> Self {
        self.lifetime = lifetime;
        self
    }

    /// These settings with polls every `every`.
    #[must_use]
    pub fn with_poll_every(mut self, every: Duration) -> Self {
        self.poll_every = every;
        self
    }

    /// These settings taking a device as silent after `probes` unanswered in
    /// a row.
    #[must_use]
    pub fn with_silent_after(mut self, probes: u8) -> Self {
        self.silent_after = probes;
        self
    }

    /// These settings subscribing points (`true`) or polling every one.
    #[must_use]
    pub fn with_subscribe(mut self, subscribe: bool) -> Self {
        self.subscribe = subscribe;
        self
    }

    /// These settings subscribing at most `max` points of a device at once.
    #[must_use]
    pub fn with_max_subscriptions(mut self, max: usize) -> Self {
        self.max_subscriptions = Some(max);
        self
    }

    /// These settings reading each subscribed point again `every` so long.
    #[must_use]
    pub fn with_check_every(mut self, every: Duration) -> Self {
        self.check_every = Some(every);
        self
    }

    /// Whether a hub takes these settings: what
    /// [`WatchOptions::validate`] says of the hub's settings they make.
    ///
    /// # Errors
    ///
    /// [`WatchError::Settings`]: a poll interval below 1 s or above an
    /// hour, no probe or more than 5 before a device is silent, a cap of no
    /// subscriptions, or a check interval below the poll interval or above an
    /// hour.
    pub fn validate(&self) -> Result<(), WatchError> {
        // The request budget moves only the renewal margin, which stays
        // inside the lifetime whatever it is.
        self.options(Duration::ZERO).validate()
    }

    /// The hub's settings these make for a client whose requests take up
    /// to `request_budget` with their retries: subscriptions of the
    /// lifetime, renewed early enough to cover that budget twice
    /// ([`renewal_margin`]); a device's polled points read together every
    /// `poll_every`, backing off to a minute (or `poll_every`, if longer)
    /// when it stops answering; a point whose subscription went unanswered,
    /// met a full table, or whose renewal failed polled for 5 minutes before
    /// it is subscribed again; each point read for its value with its
    /// Status_Flags, Units, name and state texts; every change signalled;
    /// at most [`MAX_WATCHED`] points, the cap on a device's
    /// subscriptions, and the check reads.
    pub(crate) fn options(&self, request_budget: Duration) -> WatchOptions {
        let poll_every = self.poll_every;
        WatchOptions {
            lifetime: self.lifetime,
            renewal_margin: renewal_margin(self.lifetime.secs(), request_budget),
            poll_every,
            poll_floor: POLL_FLOOR,
            poll_backoff: Backoff {
                first: poll_every,
                longest: poll_every.max(Duration::from_secs(60)),
            },
            retry_cov: Backoff::fixed(Duration::from_secs(300)),
            missing: MissingDevice::Poll,
            reads: Reads::value(),
            coalesce: Duration::ZERO,
            max_points: MAX_WATCHED,
            silent_after: self.silent_after,
            subscribe: self.subscribe,
            max_subscriptions: self.max_subscriptions,
            check_every: self.check_every,
            ..WatchOptions::default()
        }
    }
}

/// The hubs a client's watches run on, one for each set of settings in
/// use: weak, since each hub holds the client, each with its hub's
/// [`Tasks`], which outlive a hub that ends with its last watch (#3007).
/// A hub gone is pruned as the pool is next used for a watch, once its
/// tasks have ended too. Only the client's pool lock guards it; that lock
/// is taken before the client's ranges and a hub's tasks, never the other
/// way, and held across no await.
pub(crate) struct Pool<T: TransportPort + 'static> {
    hubs: Vec<Pooled<T>>,
}

struct Pooled<T: TransportPort + 'static> {
    settings: WatchSettings,
    hub: Weak<Inner<T>>,
    tasks: Arc<Mutex<Tasks>>,
}

impl<T: TransportPort + 'static> Pool<T> {
    pub(crate) fn new() -> Self {
        Self { hubs: Vec::new() }
    }

    /// The live hub of `settings`, or the one `make` makes,
    /// kept for the next watch of the same.
    pub(crate) fn hub(
        &mut self,
        settings: &WatchSettings,
        make: impl FnOnce() -> Result<Hub<T>, WatchError>,
    ) -> Result<Hub<T>, WatchError> {
        self.hubs
            .retain(|pooled| pooled.hub.strong_count() > 0 || !pooled.tasks.locked().finished());
        let live = self
            .hubs
            .iter()
            .filter(|pooled| pooled.settings == *settings)
            .find_map(|pooled| pooled.hub.upgrade());
        if let Some(inner) = live {
            return Ok(Hub { inner });
        }
        let hub = make()?;
        self.hubs.push(Pooled {
            settings: settings.clone(),
            hub: Arc::downgrade(&hub.inner),
            tasks: Arc::clone(&hub.inner.tasks),
        });
        Ok(hub)
    }

    /// Every hub taken out of the pool, so the next watch makes a new one:
    /// the live hubs, and the tasks of every hub, those gone included.
    pub(crate) fn drain(&mut self) -> (Vec<Hub<T>>, Vec<Arc<Mutex<Tasks>>>) {
        let mut hubs = Vec::new();
        let tasks = self
            .hubs
            .drain(..)
            .map(|pooled| {
                hubs.extend(pooled.hub.upgrade().map(|inner| Hub { inner }));
                pooled.tasks
            })
            .collect();
        (hubs, tasks)
    }

    /// How many hubs are alive.
    #[cfg(test)]
    pub(crate) fn live(&self) -> usize {
        self.hubs
            .iter()
            .filter(|pooled| pooled.hub.strong_count() > 0)
            .count()
    }

    /// How many hubs the pool holds, those gone but not yet pruned
    /// included.
    #[cfg(test)]
    pub(crate) fn held(&self) -> usize {
        self.hubs.len()
    }
}
