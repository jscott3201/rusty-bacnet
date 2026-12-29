use super::*;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::sync::MutexExt;
use std::sync::{Mutex as StdMutex, OnceLock};
use tokio::sync::oneshot;
use tokio::time::{Instant as TokioInstant, sleep_until};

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
    /// Capacity of the renewal event broadcast channel.
    ///
    /// Accepted range is `1..=MAX_COV_CHANNEL_CAPACITY`.
    pub event_channel_capacity: usize,
    /// A semaphore each renewal takes one permit of before it is sent and
    /// holds until its answer, its failure or [`ManagedCovSubscription::stop`]
    /// (#1791). An application that limits its own requests to a device
    /// (one outstanding at a time, say) passes that limit here, so renewals
    /// keep to it too. `None` (the default) sends renewals ungated.
    ///
    /// The first request is not gated: it is sent from the caller's
    /// context, which may already hold a permit for it. A closed semaphore
    /// stops gating.
    ///
    /// A gated renewal goes only once the permit comes, so whatever holds
    /// the gate delays it, by up to that request's whole time with retries
    /// on a device that stops answering. Size
    /// [`renewal_margin`](Self::renewal_margin) to cover that wait as well as
    /// the renewal's own request, or the subscription can lapse first.
    pub renewal_gate: Option<Arc<tokio::sync::Semaphore>>,
    /// The router to a station named by its address while the discovery
    /// table has no row for it ([`crate::host::with_known_router`]).
    pub(crate) known_router: Option<MacAddr>,
}

impl Default for ManagedCovSubscriptionOptions {
    fn default() -> Self {
        Self {
            renewal_margin: DEFAULT_COV_RENEWAL_MARGIN,
            event_channel_capacity: DEFAULT_COV_RENEWAL_EVENT_CAPACITY,
            renewal_gate: None,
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

    /// Set the renewal event broadcast channel capacity.
    pub fn with_event_channel_capacity(mut self, capacity: usize) -> Self {
        self.event_channel_capacity = capacity;
        self
    }

    /// Gate every renewal on a permit of `gate` (see
    /// [`renewal_gate`](Self::renewal_gate)).
    pub fn with_renewal_gate(mut self, gate: Arc<tokio::sync::Semaphore>) -> Self {
        self.renewal_gate = Some(gate);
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

/// Where a managed subscription's events go.
struct Events {
    tx: broadcast::Sender<ManagedCovSubscriptionEvent>,
    last: Arc<StdMutex<Option<ManagedCovSubscriptionEvent>>>,
}

impl Events {
    fn publish(&self, event: ManagedCovSubscriptionEvent) {
        *self.last.locked() = Some(event.clone());
        let _ = self.tx.send(event);
    }

    /// A notification named `time_remaining`, of which the renewal goes
    /// `renew_after`.
    fn observed(&self, time_remaining: u32, renew_after: Duration) {
        self.publish(ManagedCovSubscriptionEvent::NotificationObserved {
            time_remaining,
            renew_after,
        });
        if renew_after.is_zero() {
            self.publish(ManagedCovSubscriptionEvent::ImpendingExpiry { time_remaining });
        }
    }
}

/// When a subscription is renewed, and when it ends at its device, as far as
/// its answers and notifications tell.
struct Times {
    renew_at: TokioInstant,
    ends: TokioInstant,
}

impl Times {
    /// Of one that was answered now.
    fn answered(lifetime: u32, options: &ManagedCovSubscriptionOptions) -> Self {
        let now = TokioInstant::now();
        Self {
            renew_at: now + options.renewal_delay(lifetime),
            ends: now + Duration::from_secs(u64::from(lifetime)),
        }
    }

    /// Whether a notification that names `time_remaining` now tells of the
    /// subscription as it was renewed since: more is left than these times
    /// have, by over a second, as a device may round its seconds up.
    fn were_renewed(&self, time_remaining: u32) -> bool {
        let left = self.ends.saturating_duration_since(TokioInstant::now());
        Duration::from_secs(u64::from(time_remaining)) > left + Duration::from_secs(1)
    }

    /// A notification of the subscription as it is now names
    /// `time_remaining`: it ends no later. How soon the renewal goes by that.
    fn hears(&mut self, time_remaining: u32, options: &ManagedCovSubscriptionOptions) -> Duration {
        let now = TokioInstant::now();
        let renew_after = options.renewal_delay(time_remaining);
        let ends = now + Duration::from_secs(u64::from(time_remaining));
        self.ends = self.ends.min(ends);
        self.renew_at = self.renew_at.min(now + renew_after);
        renew_after
    }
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
        let (subscriber_process_identifier, monitored_object_identifier) = request.identity();

        let way = Arc::new(Way::new(&self, to, options.known_router.take())?);
        let way_for_task = Arc::clone(&way);
        let mut notifications = self.cov_notifications();

        request.send(&self, &way.last()).await?;

        let (events_tx, _) = broadcast::channel(options.event_channel_capacity);
        let last_event = Arc::new(StdMutex::new(None));
        let events = Events {
            tx: events_tx.clone(),
            last: Arc::clone(&last_event),
        };
        let failure = Arc::new(OnceLock::new());
        let failed = Arc::clone(&failure);
        let (stop_tx, mut stop_rx) = oneshot::channel();
        let client = Arc::clone(&self);
        let mut times = Times::answered(lifetime, &options);

        // Nothing can be heard once the receive side has ended: the helper
        // stops then, rather than renewing against it (#3160).
        let ended = self.receive_ended();
        let task = tokio::spawn(async move {
            let way = way_for_task;
            // The time that a notification of this subscription names.
            let of_ours = |received: Result<CovEvent, broadcast::error::RecvError>| {
                let received = received.ok()?;
                matches_managed_cov_notification(
                    &received,
                    &way.last.locked(),
                    client.network.local_network_number().get(),
                    subscriber_process_identifier,
                    monitored_object_identifier,
                    request.property(),
                )
                .then(|| received.time_remaining())
            };
            tokio::pin!(ended);
            loop {
                let renew_sleep = sleep_until(times.renew_at);
                tokio::pin!(renew_sleep);
                tokio::select! {
                    _ = &mut stop_rx => break,
                    end = &mut ended => {
                        events.publish(ManagedCovSubscriptionEvent::ReceiveEnded { end });
                        break;
                    }
                    _ = &mut renew_sleep => {
                        // The permit lives as long as this future: until the
                        // answer, or until a stop drops it mid-wait or
                        // mid-request.
                        let renewal = async {
                            let _permit = match &options.renewal_gate {
                                Some(gate) => gate.acquire().await.ok(),
                                None => None,
                            };
                            request.send(&client, &way.next(&client)).await
                        };
                        // The client's own request, in this task (#3149).
                        let renewal = outcome::own(outcome::Origin::CovRenewal, renewal);
                        tokio::pin!(renewal);
                        // What comes before the answer tells of the time that
                        // was left before this renewal: listeners hear of it,
                        // and it moves nothing (#3241).
                        let result = loop {
                            tokio::select! {
                                biased;
                                _ = &mut stop_rx => return,
                                result = &mut renewal => break result,
                                Some(received) = heard(&mut notifications) => {
                                    if let Some(time_remaining) = of_ours(received) {
                                        let renew_after = options.renewal_delay(time_remaining);
                                        events.observed(time_remaining, renew_after);
                                    }
                                }
                            }
                        };
                        if let Err(error) = result {
                            let event = ManagedCovSubscriptionEvent::RenewalFailed {
                                error: error.to_string(),
                            };
                            let _ = failed.set(error);
                            events.publish(event);
                            break;
                        }
                        // What is there already came before the answer or with
                        // it. A device that keeps the subscription for less
                        // than it was asked for says so just after that.
                        let mut with_it = Vec::new();
                        while let Some(received) = there(&mut notifications) {
                            match of_ours(received) {
                                Some(left) if times.were_renewed(left) => with_it.push(left),
                                Some(left) => events.observed(left, options.renewal_delay(left)),
                                None => {}
                            }
                        }
                        times = Times::answered(lifetime, &options);
                        events.publish(ManagedCovSubscriptionEvent::Renewed {
                            requested_lifetime: lifetime,
                            renew_after: options.renewal_delay(lifetime),
                        });
                        for time_remaining in with_it {
                            let renew_after = times.hears(time_remaining, &options);
                            events.observed(time_remaining, renew_after);
                        }
                    }
                    received = heard(&mut notifications) => {
                        let Some(received) = received else { break };
                        if let Some(time_remaining) = of_ours(received) {
                            let renew_after = times.hears(time_remaining, &options);
                            events.observed(time_remaining, renew_after);
                        }
                    }
                }
            }
        });

        Ok(ManagedCovSubscription {
            way,
            events_tx,
            last_event,
            failure,
            stop_tx: Some(stop_tx),
            task: Some(task),
        })
    }
}

/// The next of the `notifications` that came already, or that some were
/// missed.
fn there(
    notifications: &mut broadcast::Receiver<CovEvent>,
) -> Option<Result<CovEvent, broadcast::error::RecvError>> {
    use broadcast::error::{RecvError, TryRecvError};
    match notifications.try_recv() {
        Ok(received) => Some(Ok(received)),
        Err(TryRecvError::Lagged(missed)) => Some(Err(RecvError::Lagged(missed))),
        Err(TryRecvError::Empty | TryRecvError::Closed) => None,
    }
}

/// The next of `notifications`, or that some were missed; `None` once no more
/// can come.
async fn heard(
    notifications: &mut broadcast::Receiver<CovEvent>,
) -> Option<Result<CovEvent, broadcast::error::RecvError>> {
    let received = notifications.recv().await;
    (received != Err(broadcast::error::RecvError::Closed)).then_some(received)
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
