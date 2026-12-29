//! Managed COV subscriptions: the client renews them before they end, each
//! in a task of its own ([`task`]).

use super::*;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::sync::MutexExt;
use std::sync::{Mutex as StdMutex, OnceLock};
use tokio::sync::{oneshot, watch};
use tokio::time::{Instant as TokioInstant, sleep_until};

mod task;
mod turns;

#[cfg(test)]
mod schedule_tests;
#[cfg(test)]
mod turns_tests;

use self::task::{Events, Renewals, Times};
pub use self::turns::{DueRenewal, RenewalTurn, RenewalTurns, RenewalWait};

const DEFAULT_COV_RENEWAL_MARGIN: Duration = Duration::from_secs(30);
const DEFAULT_COV_RENEWAL_EVENT_CAPACITY: usize = 16;

/// Options for a managed finite COV subscription.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ManagedCovSubscriptionOptions {
    /// How long before the known remaining lifetime the helper should renew.
    ///
    /// The helper schedules renewal at `time_remaining - renewal_margin`, using
    /// the requested lifetime until inbound notifications provide a fresher
    /// `time_remaining` value.
    pub renewal_margin: Duration,
    /// How long after the first answer the first renewal goes, if that is
    /// sooner than the margin says (#3241). `None` (the default) leaves it to
    /// the margin.
    ///
    /// Many subscriptions that start together are otherwise renewed together,
    /// in each lifetime. With a time of its own for each they stay apart, as
    /// every later renewal goes a lifetime without the margin after the last.
    /// It costs one renewal more in the first lifetime.
    pub first_renewal_after: Option<Duration>,
    /// Capacity of the renewal event broadcast channel.
    ///
    /// Accepted range is `1..=MAX_COV_CHANNEL_CAPACITY`.
    pub event_channel_capacity: usize,
    /// Who gives each renewal its turn (#1791, #3241), for an application that
    /// limits its own requests: one at a time to a device, say, or so many a
    /// second. `None` (the default) sends a renewal as it falls due.
    ///
    /// The first request takes no turn: it is sent from the caller's
    /// context, which may already have one for it.
    ///
    /// A renewal whose turn hasn't come as the subscription's lifetime ends
    /// isn't sent any more, and fails. So size
    /// [`renewal_margin`](Self::renewal_margin) to cover the wait as well as
    /// the renewal's own request.
    pub renewal_turns: Option<Arc<dyn RenewalTurns>>,
    /// The router to a station named by its address while the discovery
    /// table has no row for it ([`crate::host::with_known_router`]).
    pub(crate) known_router: Option<MacAddr>,
}

impl Default for ManagedCovSubscriptionOptions {
    fn default() -> Self {
        Self {
            renewal_margin: DEFAULT_COV_RENEWAL_MARGIN,
            first_renewal_after: None,
            event_channel_capacity: DEFAULT_COV_RENEWAL_EVENT_CAPACITY,
            renewal_turns: None,
            known_router: None,
        }
    }
}

impl ManagedCovSubscriptionOptions {
    /// Set the renewal margin.
    pub fn with_renewal_margin(mut self, margin: Duration) -> Self {
        self.renewal_margin = margin;
        self
    }

    /// Have the first renewal go no later than `after` the first answer (see
    /// [`first_renewal_after`](Self::first_renewal_after)).
    pub fn with_first_renewal_after(mut self, after: Duration) -> Self {
        self.first_renewal_after = Some(after);
        self
    }

    /// Set the renewal event broadcast channel capacity.
    pub fn with_event_channel_capacity(mut self, capacity: usize) -> Self {
        self.event_channel_capacity = capacity;
        self
    }

    /// Have `turns` say when each renewal goes (see
    /// [`renewal_turns`](Self::renewal_turns)).
    pub fn with_renewal_turns(mut self, turns: Arc<dyn RenewalTurns>) -> Self {
        self.renewal_turns = Some(turns);
        self
    }

    fn validate(&self, lifetime: u32) -> Result<(), Error> {
        if !(1..=MAX_COV_CHANNEL_CAPACITY).contains(&self.event_channel_capacity) {
            return Err(Error::InvalidConfig(
                Refusal::new(
                    "invalid managed COV subscription event channel capacity {}; expected 1..={}",
                )
                .with_values(
                    self.event_channel_capacity as u64,
                    MAX_COV_CHANNEL_CAPACITY as u64,
                ),
            ));
        }
        if self.renewal_margin >= Duration::from_secs(u64::from(lifetime)) {
            return Err(Error::invalid_config(
                "managed COV subscription renewal margin must be shorter than lifetime",
            ));
        }
        Ok(())
    }

    fn renewal_delay(&self, time_remaining: u32) -> Duration {
        Duration::from_secs(u64::from(time_remaining)).saturating_sub(self.renewal_margin)
    }
}

/// Events emitted by a managed finite COV subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ManagedCovSubscriptionEvent {
    /// A matching COV notification supplied a new lifetime observation.
    NotificationObserved {
        /// The `time_remaining` field from the inbound notification.
        time_remaining: u32,
        /// Delay until the next renewal after applying the configured margin.
        renew_after: Duration,
    },
    /// The observed lifetime is inside the configured renewal margin.
    ImpendingExpiry {
        /// The `time_remaining` field from the inbound notification.
        time_remaining: u32,
    },
    /// The helper successfully renewed the subscription.
    Renewed {
        /// Lifetime requested on the renewed SubscribeCOV request.
        requested_lifetime: u32,
        /// Delay until the next scheduled renewal after applying the margin.
        renew_after: Duration,
    },
    /// A renewal SubscribeCOV request failed and the helper stopped.
    RenewalFailed {
        /// Display form of the protocol, reject, abort, transport, or timeout error.
        error: String,
    },
    /// The client's receive side ended ([`BACnetClient::receive_end`]),
    /// so no notification or renewal answer can arrive, and the helper
    /// stopped at once, without a renewal (#3160).
    ReceiveEnded {
        /// How it ended.
        end: super::ReceiveEnd,
    },
}

/// The way the requests of a managed subscription go.
struct Way {
    /// The station, if the caller named its address
    /// ([`Station::Remote`]) and left the way to the client.
    address: Option<Station>,
    /// The way used last.
    last: StdMutex<Station>,
}

impl Way {
    /// The way to `to` now, for the first request: to an address with no
    /// row in the discovery table through `known_router`, if there is one.
    fn new<T: TransportPort + 'static>(
        client: &BACnetClient<T>,
        to: Station,
        known_router: Option<MacAddr>,
    ) -> Result<Self, Error> {
        let address = matches!(to, Station::Remote { .. }).then(|| to.clone());
        let last = match (client.with_fixed_route(to.clone()), to, known_router) {
            (
                Err(Error::UnknownDevice { .. }),
                Station::Remote {
                    network,
                    mac,
                    one_station,
                },
                Some(router),
            ) => Station::Routed {
                router,
                network,
                mac,
                one_station,
            },
            (way, ..) => way?,
        };
        Ok(Self {
            address,
            last: StdMutex::new(last),
        })
    }

    /// The way of the request sent next: to an address the one the client
    /// knows now, and with none the one used last, so the purge taking the
    /// station's row doesn't end the subscription.
    fn next<T: TransportPort + 'static>(&self, client: &BACnetClient<T>) -> Station {
        if let Some(address) = &self.address
            && let Ok(way) = client.with_fixed_route(address.clone())
        {
            *self.last.locked() = way;
        }
        self.last()
    }

    fn last(&self) -> Station {
        self.last.locked().clone()
    }
}

/// Handle for a managed finite COV subscription renewal task.
pub struct ManagedCovSubscription {
    way: Arc<Way>,
    events_tx: broadcast::Sender<ManagedCovSubscriptionEvent>,
    last_event: Arc<StdMutex<Option<ManagedCovSubscriptionEvent>>>,
    /// Why the renewal that failed did, set before its event.
    failure: Arc<OnceLock<Error>>,
    /// Whether no renewal is to begin any more.
    no_more_tx: watch::Sender<bool>,
    stop_tx: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl ManagedCovSubscription {
    /// The station with the way the last request to it went, the first one
    /// or a renewal: [`Station::Routed`] for one behind a router, however
    /// the caller named it. A renewal can still change it, for a station
    /// named by its address ([`Station::Remote`]), so the one to cancel to
    /// is what [`Self::stop`] gives.
    pub fn station(&self) -> Station {
        self.way.last()
    }

    /// Subscribe to lifetime observations and renewal outcomes.
    pub fn events(&self) -> broadcast::Receiver<ManagedCovSubscriptionEvent> {
        self.events_tx.subscribe()
    }

    /// Return the latest observed renewal event, if any.
    pub fn last_event(&self) -> Option<ManagedCovSubscriptionEvent> {
        self.last_event.locked().clone()
    }

    /// The error of [`ManagedCovSubscriptionEvent::RenewalFailed`], whose
    /// text names it, once the renewal has failed.
    pub(crate) fn renewal_error(&self) -> Option<&Error> {
        self.failure.get()
    }

    /// Let no renewal begin any more. One that waits for its turn
    /// ([`RenewalTurns`]) gives that up at once, and one that is out goes on
    /// until its answer; only [`Self::stop`] ends that too.
    ///
    /// A renewal given up finds no new way to a station whose router changed,
    /// so a cancel is best sent the way of the station's last answer to
    /// anything. That goes wrong only if the router changed and the station has
    /// answered nothing since, and then the subscription ends with its
    /// lifetime.
    pub fn stop_renewing(&self) {
        self.no_more_tx.send_replace(true);
    }

    /// Stop renewing, wait for the renewal task to exit, and give the station
    /// with the way the last request to it went ([`Self::station`]), which
    /// no renewal changes any more. Cancel to that one: a cancel to the
    /// station's bare address would look its discovery-table row up again,
    /// which fails once the purge has taken it.
    pub async fn stop(mut self) -> Station {
        if let Some(stop_tx) = self.stop_tx.take() {
            let _ = stop_tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
        self.way.last()
    }

    /// Return whether the renewal task has already finished.
    pub fn is_finished(&self) -> bool {
        match &self.task {
            Some(task) => task.is_finished(),
            None => true,
        }
    }
}

impl Drop for ManagedCovSubscription {
    fn drop(&mut self) {
        if let Some(stop_tx) = self.stop_tx.take() {
            let _ = stop_tx.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// The request a managed subscription sends, first and on every renewal.
#[derive(Clone, Copy)]
enum ManagedRequest {
    /// SubscribeCOV on the whole object.
    Object {
        subscriber_process_identifier: u32,
        monitored_object_identifier: bacnet_types::primitives::ObjectIdentifier,
        confirmed: bool,
        lifetime: u32,
    },
    /// SubscribeCOVProperty on one property.
    Property(CovPropertySubscription),
}

impl ManagedRequest {
    fn lifetime(self) -> u32 {
        match self {
            Self::Object { lifetime, .. } => lifetime,
            Self::Property(subscription) => subscription.lifetime.get(),
        }
    }

    /// The property a single-property subscription monitors.
    fn property(self) -> Option<PropertyIdentifier> {
        match self {
            Self::Object { .. } => None,
            Self::Property(subscription) => Some(subscription.monitored_property_identifier),
        }
    }

    fn identity(self) -> (u32, bacnet_types::primitives::ObjectIdentifier) {
        match self {
            Self::Object {
                subscriber_process_identifier,
                monitored_object_identifier,
                ..
            } => (subscriber_process_identifier, monitored_object_identifier),
            Self::Property(subscription) => (
                subscription.subscriber_process_identifier,
                subscription.monitored_object_identifier,
            ),
        }
    }

    async fn send<T: TransportPort + 'static>(
        self,
        client: &BACnetClient<T>,
        target: &Station,
    ) -> Result<(), Error> {
        match self {
            Self::Object {
                subscriber_process_identifier,
                monitored_object_identifier,
                confirmed,
                lifetime,
            } => {
                let request = BACnetClient::<T>::subscribe_cov_request(
                    subscriber_process_identifier,
                    monitored_object_identifier,
                    Some(confirmed),
                    Some(lifetime),
                );
                client.call(target, request).await
            }
            Self::Property(subscription) => client.call(target, subscription.into_request()).await,
        }
    }
}

impl<T: TransportPort + 'static> BACnetClient<T> {
    /// Start a managed finite SubscribeCOV renewal task for the station
    /// `to`, on this network or behind a router, in any form a typed call
    /// takes.
    ///
    /// The helper sends the initial SubscribeCOV request, then renews the same
    /// subscription before expiry. It also listens to [`Self::cov_notifications`]
    /// and moves the renewal earlier when matching notifications report a lower
    /// `time_remaining` than the requested lifetime-based schedule. A
    /// notification matches when it comes from the station's address, the
    /// one the device keeps the subscription under (its network and MAC,
    /// whatever router it came through), and names this subscription's
    /// process and object.
    ///
    /// A renewal goes through the router the caller named
    /// ([`Station::Routed`]), whatever the discovery table says. For a
    /// station named by its address ([`Station::Remote`]) the client looks
    /// before each renewal: it goes through the router the station's row
    /// names then, so it follows one whose router changed, and with no row
    /// the way the last one went. So the purge taking the row (of a device
    /// silent past its age limit while it only notifies) doesn't end the
    /// subscription. With no row for such a station at the start, this
    /// fails with [`Error::UnknownDevice`] before anything is sent.
    ///
    /// The helper only renews. To end the subscription, call
    /// [`ManagedCovSubscription::stop`], then cancel with
    /// [`Self::unsubscribe_cov`] to the station it gives. The helper stops by
    /// itself once the client's receive side has ended, a stop included
    /// ([`ManagedCovSubscriptionEvent::ReceiveEnded`], #3160).
    ///
    /// This method takes `Arc<Self>` so the renewal task can keep the client alive.
    /// Call it as `Arc::clone(&client).manage_cov_subscription(...)`.
    pub async fn manage_cov_subscription(
        self: Arc<Self>,
        to: &(impl ToStation + ?Sized),
        subscriber_process_identifier: u32,
        monitored_object_identifier: bacnet_types::primitives::ObjectIdentifier,
        confirmed: bool,
        lifetime: u32,
        options: ManagedCovSubscriptionOptions,
    ) -> Result<ManagedCovSubscription, Error> {
        if lifetime == 0 {
            return Err(Error::invalid_argument(
                "managed COV subscriptions require a finite non-zero lifetime",
            ));
        }
        let request = ManagedRequest::Object {
            subscriber_process_identifier,
            monitored_object_identifier,
            confirmed,
            lifetime,
        };
        self.manage(to.station(), request, options).await
    }

    /// Start a managed finite SubscribeCOVProperty renewal task for the
    /// station `to`: [`Self::manage_cov_subscription`] for one property.
    ///
    /// Every renewal repeats `subscription` as given, its lifetime included.
    /// The helper only renews; after [`ManagedCovSubscription::stop`], cancel
    /// with [`Self::unsubscribe_cov_property`] to the station that gives.
    pub async fn manage_cov_property_subscription(
        self: Arc<Self>,
        to: &(impl ToStation + ?Sized),
        subscription: CovPropertySubscription,
        options: ManagedCovSubscriptionOptions,
    ) -> Result<ManagedCovSubscription, Error> {
        self.manage(
            to.station(),
            ManagedRequest::Property(subscription),
            options,
        )
        .await
    }

    async fn manage(
        self: Arc<Self>,
        to: Station,
        request: ManagedRequest,
        mut options: ManagedCovSubscriptionOptions,
    ) -> Result<ManagedCovSubscription, Error> {
        let lifetime = request.lifetime();
        options.validate(lifetime)?;
        let way = Arc::new(Way::new(&self, to, options.known_router.take())?);
        let notifications = self.cov_notifications();

        request.send(&self, &way.last()).await?;

        let (events_tx, _) = broadcast::channel(options.event_channel_capacity);
        let last_event = Arc::new(StdMutex::new(None));
        let events = Events {
            tx: events_tx.clone(),
            last: Arc::clone(&last_event),
        };
        let failure = Arc::new(OnceLock::new());
        let (no_more_tx, no_more) = watch::channel(false);
        let (stop_tx, stop_rx) = oneshot::channel();
        let renewals = Renewals {
            client: Arc::clone(&self),
            request,
            way: Arc::clone(&way),
            times: Times::started(lifetime, &options),
            options,
            notifications,
            events,
            failure: Arc::clone(&failure),
            no_more,
        };
        let task = tokio::spawn(renewals.run(stop_rx));

        Ok(ManagedCovSubscription {
            way,
            events_tx,
            last_event,
            failure,
            no_more_tx,
            stop_tx: Some(stop_tx),
            task: Some(task),
        })
    }
}

/// True when `received` answers this subscription: a single-object
/// notification (a managed subscription is a SubscribeCOV or a
/// SubscribeCOVProperty one, never a SubscribeCOVPropertyMultiple one) that
/// comes from `target` and names the subscription's process and object. A
/// single-property subscription also needs its property among the reported
/// values, so two subscriptions to one object under one process identifier
/// don't move each other's renewals.
fn matches_managed_cov_notification(
    received: &CovEvent,
    target: &Station,
    local_network: Option<u16>,
    subscriber_process_identifier: u32,
    monitored_object_identifier: bacnet_types::primitives::ObjectIdentifier,
    property: Option<PropertyIdentifier>,
) -> bool {
    let Some(object) = received.object() else {
        return false;
    };
    object.notification.subscriber_process_identifier == subscriber_process_identifier
        && object.notification.monitored_object_identifier == monitored_object_identifier
        && target.is_source_of(received, local_network)
        && property.is_none_or(|property| {
            object
                .notification
                .list_of_values
                .iter()
                .any(|value| value.property_identifier == property)
        })
}
