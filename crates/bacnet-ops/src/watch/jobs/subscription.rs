//! Making a point's subscription, and cancelling it.
//!
//! A device behind a router is named by its address, and the client looks
//! its router up for each request of the subscription: the first, the
//! renewals, and the cancel, which goes the way of the device's last answer
//! to any of the hub's requests, a renewal included. While the client has no
//! row for the device, the way is the one the hub kept ([`contact`], #3188).
//! So a subscription follows its device to another router, and is cancelled
//! where it is held.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bacnet_client::client::{
    CovPropertySubscription, ManagedCovSubscription, ManagedCovSubscriptionEvent,
    ManagedCovSubscriptionOptions, Station,
};
use bacnet_client::host::with_known_router;
use bacnet_transport::port::TransportPort;
use bacnet_types::error::Error;
use tokio::sync::broadcast::{self, error::TryRecvError};
use tokio::time::{sleep, sleep_until};

use super::super::hub::Inner;
use super::super::shared::Shared;
use super::super::{Point, Watched};
use crate::client::contact::{self, in_turns};
use crate::client::tries::{Attempts, Tries};
use crate::client::{failed_locally, unreachable};
use crate::device::{DeviceAddress, path_to};
use crate::limits::Doubt;

/// How long a cancel waits, twice over: this long at most for its device's
/// turn, and then, from when it went, this long at most for its answer,
/// sent again meanwhile. The two are kept apart, up to a minute in all,
/// because they end apart ([`CancelEnd`]): without a turn nothing was sent,
/// and the device isn't silent.
const CANCEL_WAIT: Duration = Duration::from_secs(30);

/// A subscription the client renews, and what it tells of that.
pub(in crate::watch) type Renewing = (
    Box<ManagedCovSubscription>,
    broadcast::Receiver<ManagedCovSubscriptionEvent>,
);

/// How many renewals were answered of which `events` tells only now.
pub(in crate::watch) fn renewals(
    events: &mut broadcast::Receiver<ManagedCovSubscriptionEvent>,
) -> u64 {
    let mut count = 0;
    loop {
        match events.try_recv() {
            Ok(ManagedCovSubscriptionEvent::Renewed { .. }) => count += 1,
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => return count,
        }
    }
}

/// Ask for the managed subscription: SubscribeCOV for an object,
/// SubscribeCOVProperty for one property, or for an object's Present_Value
/// with the point's own increment ([`Shared::sends`]), unconfirmed and
/// finite. Whether it was asked for again, the device having left that
/// unanswered; each time under the same process identifier, so the device
/// holds one at most, and that is the point's.
pub(super) async fn subscribe<T: TransportPort + 'static>(
    inner: &Inner<T>,
    address: &DeviceAddress,
    shared: &Shared,
    (tries, doubt): (&Tries, &Doubt),
) -> (Result<ManagedCovSubscription, Error>, bool) {
    let (process, point) = (shared.process, &shared.point);
    let options = &inner.options;
    let client = inner.client.low_level();
    let limits = inner.client.limits();
    // The first request goes under the turn taken for it; renewals have turns
    // of their own, and the first of them a time of its own (#3241).
    let due = options.lifetime.duration();
    let due = due.saturating_sub(options.renewal_margin);
    let first = limits.first_renewal(client.apdu_timeout() * 2, due);
    let managed = ManagedCovSubscriptionOptions::default()
        .with_renewal_margin(options.renewal_margin)
        .with_first_renewal_after(first)
        .with_renewal_turns(limits.hub_renewals(address, tries, doubt));
    let sends = shared.sends();
    let mut asked = 0;
    let subscribe = in_turns(limits, address, || {
        asked += 1;
        let (client, managed) = (Arc::clone(client), managed.clone());
        let sends = &sends;
        async move {
            // The way there is now that its turn has come.
            let (target, managed) = match path_to(&client, address).await? {
                Station::Routed {
                    router,
                    network,
                    mac,
                    one_station,
                } => {
                    let remote = Station::Remote {
                        network,
                        mac,
                        one_station,
                    };
                    (remote, with_known_router(managed, router))
                }
                local => (local, managed),
            };
            let target = &target;
            match *sends {
                Watched::Object => {
                    let (object, lifetime) = (point.object, options.lifetime.secs());
                    client
                        .manage_cov_subscription(target, process, object, false, lifetime, managed)
                        .await
                }
                Watched::Property { property, index } => {
                    let subscription = CovPropertySubscription {
                        subscriber_process_identifier: process,
                        monitored_object_identifier: point.object,
                        monitored_property_identifier: property,
                        monitored_property_array_index: index,
                        confirmed: false,
                        lifetime: options.lifetime.0,
                        cov_increment: shared.increment,
                    };
                    client
                        .manage_cov_property_subscription(target, subscription, managed)
                        .await
                }
            }
        }
    });
    let managed = tries.send(Attempts::Budget, subscribe).await;
    (managed, asked > 1 || tries.sent_again())
}

/// How a [`cancel`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::watch) enum CancelEnd {
    /// The device answered it, taking it or refusing it: it holds nothing.
    Answered,
    /// It went out and the device left it unanswered: the device may hold
    /// the subscription still, and backs off.
    Unanswered,
    /// Nothing went out, the client or its link failing it here: the
    /// device holds what it held, and said nothing to back off for.
    Unsent,
}

/// Cancel `point`'s subscription, held or possibly made: stop renewing it,
/// then send a subscription of the service it `sends` with neither a
/// lifetime nor the confirmed flag, which the device takes as a
/// cancellation, the way of the device's last answer, and with none
/// `managed` the way there now. It takes the device's turn first, so no
/// renewal is in flight when the renewals stop. It waits [`CANCEL_WAIT`] for
/// that turn, then as long again for the answer. Not charged to the hub's
/// bucket. How it ended.
pub(in crate::watch) async fn cancel<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    process: u32,
    (point, sends, address): (Point, Watched, DeviceAddress),
    mut managed: Option<Renewing>,
) -> CancelEnd {
    let client = inner.client.low_level();
    let target = OnceLock::new();
    let cancel = in_turns(inner.client.limits(), &address, || {
        let managed = managed.take();
        let (target, address, object) = (&target, &address, point.object);
        async move {
            let target = match (target.get(), managed) {
                (Some(target), _) => target,
                (None, Some((managed, mut events))) => {
                    let last = managed.stop().await;
                    let renewed = renewals(&mut events) > 0;
                    target.get_or_init(|| contact::cancels_by(address, last, renewed))
                }
                (None, None) => {
                    let way = path_to(client, address).await?;
                    target.get_or_init(|| way)
                }
            };
            contact::goes_by(address, target);
            match sends {
                Watched::Object => client.unsubscribe_cov(target, process, object).await,
                Watched::Property { property, index } => {
                    client
                        .unsubscribe_cov_property(target, process, object, property, index)
                        .await
                }
            }
        }
    });
    // A turn that doesn't come is no silence of the device's: requests kept
    // together may hold it for longer than this waits (#3231).
    let late = async {
        sleep(CANCEL_WAIT).await;
        match contact::went() {
            Some(went) => sleep_until(went + CANCEL_WAIT).await,
            None => return CancelEnd::Unsent,
        }
        CancelEnd::Unanswered
    };
    let ended = tokio::select! {
        biased;
        ended = cancel => ended,
        late = late => {
            let what = match late {
                CancelEnd::Unsent => "didn't get its turn",
                _ => "took too long",
            };
            tracing::debug!("watch of {point}: the cancel {what}; it ends with its lifetime");
            return late;
        }
    };
    match ended {
        Ok(()) => {
            tracing::debug!("watch of {point}: COV subscription cancelled");
            CancelEnd::Answered
        }
        Err(error) => {
            tracing::debug!(
                "watch of {point}: the cancel failed ({error}); it ends with its lifetime"
            );
            if unreachable(&error) {
                CancelEnd::Unanswered
            } else if failed_locally(&error) {
                CancelEnd::Unsent
            } else {
                CancelEnd::Answered
            }
        }
    }
}
