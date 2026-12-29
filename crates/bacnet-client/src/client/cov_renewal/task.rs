//! The task that renews one managed subscription.

use std::future::Future;
use std::num::NonZeroU8;
use std::pin::{Pin, pin};
use std::sync::atomic::AtomicU8;

use super::*;

/// Where a managed subscription's events go.
pub(super) struct Events {
    pub(super) tx: broadcast::Sender<ManagedCovSubscriptionEvent>,
    pub(super) last: Arc<StdMutex<Option<ManagedCovSubscriptionEvent>>>,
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
pub(super) struct Times {
    renew_at: TokioInstant,
    ends: TokioInstant,
}

impl Times {
    /// Of a subscription whose first request was answered now: its first
    /// renewal may have a time of its own, which is no later than the next
    /// ones have.
    pub(super) fn started(lifetime: u32, options: &ManagedCovSubscriptionOptions) -> Self {
        let mut times = Self::answered(lifetime, options);
        if let Some(after) = options.first_renewal_after {
            times.renew_at = times.renew_at.min(TokioInstant::now() + after);
        }
        times
    }

    /// Of one that was renewed now.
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
        self.renew_at = self.renew_at.min(now + renew_after);
        // Zero is what a subscription without an end has (Clause 13.7), so it
        // says nothing of when this one ends.
        if time_remaining > 0 {
            let left = Duration::from_secs(u64::from(time_remaining));
            self.ends = self.ends.min(now + left);
        }
        renew_after
    }
}

/// Why a renewal wasn't answered.
enum Over {
    /// It failed.
    Failed(Error),
    /// The client's receive side ended before it was sent.
    Ended(crate::client::ReceiveEnd),
    /// No more is wanted, and it wasn't out.
    Stopped,
}

/// The renewals of one subscription.
pub(super) struct Renewals<T: TransportPort + 'static> {
    pub(super) client: Arc<BACnetClient<T>>,
    pub(super) request: ManagedRequest,
    pub(super) way: Arc<Way>,
    pub(super) options: ManagedCovSubscriptionOptions,
    pub(super) times: Times,
    pub(super) notifications: broadcast::Receiver<CovEvent>,
    pub(super) events: Events,
    pub(super) failure: Arc<OnceLock<Error>>,
    pub(super) no_more: watch::Receiver<bool>,
}

impl<T: TransportPort + 'static> Renewals<T> {
    /// Renew until one fails, `stop` says so, or nothing can be heard any
    /// more: rather than renewing against that (#3160).
    pub(super) async fn run(mut self, mut stop: oneshot::Receiver<()>) {
        let mut ended = pin!(self.client.receive_ended());
        loop {
            tokio::select! {
                _ = &mut stop => return,
                () = stopped(&mut self.no_more) => return,
                end = &mut ended => {
                    return self.events.publish(ManagedCovSubscriptionEvent::ReceiveEnded { end });
                }
                () = sleep_until(self.times.renew_at) => {}
                received = heard(&mut self.notifications) => {
                    let Some(received) = received else { return };
                    if let Some(time_remaining) = self.of_ours(received) {
                        self.hears(time_remaining);
                    }
                    continue;
                }
            }
            let renewed = tokio::select! {
                // What a renewal has, its turn too, goes with it.
                _ = &mut stop => return,
                renewed = self.renews(ended.as_mut()) => renewed,
            };
            match renewed {
                Ok(()) => self.renewed(),
                Err(Over::Stopped) => return,
                Err(Over::Ended(end)) => {
                    return self
                        .events
                        .publish(ManagedCovSubscriptionEvent::ReceiveEnded { end });
                }
                Err(Over::Failed(error)) => {
                    let event = ManagedCovSubscriptionEvent::RenewalFailed {
                        error: error.to_string(),
                    };
                    let _ = self.failure.set(error);
                    return self.events.publish(event);
                }
            }
        }
    }

    /// The renewal that is due, until it is answered or fails: in the turns
    /// that it is given, if somebody gives those.
    async fn renews(
        &mut self,
        mut ended: Pin<&mut impl Future<Output = crate::client::ReceiveEnd>>,
    ) -> Result<(), Over> {
        let turns = self.options.renewal_turns.clone();
        let mut wait = turns.map(|turns| {
            turns.turn(DueRenewal {
                due: self.times.renew_at,
                ends: self.times.ends,
                margin: self.options.renewal_margin,
                attempts: NonZeroU8::MIN.saturating_add(self.client.apdu_retries()),
            })
        });
        // Why it goes again.
        let mut failed = None;
        loop {
            let turn = match &mut wait {
                None => None,
                Some(wait) => match self.comes(wait, ended.as_mut()).await? {
                    Some(turn) => Some(turn),
                    None => return Err(Over::Failed(failed.unwrap_or_else(too_late))),
                },
            };
            let result = self
                .sends(turn.as_ref().and_then(|turn| turn.attempts()))
                .await;
            let next = turn.and_then(|turn| turn.ended(result.as_ref().copied()));
            match (result, next) {
                (Err(error), Some(next)) => (failed, wait) = (Some(error), Some(next)),
                (result, _) => return result.map_err(Over::Failed),
            }
        }
    }

    /// The turn that `wait` brings; `None` if the subscription ends before.
    async fn comes(
        &mut self,
        wait: &mut RenewalWait,
        mut ended: Pin<&mut impl Future<Output = crate::client::ReceiveEnd>>,
    ) -> Result<Option<Box<dyn RenewalTurn>>, Over> {
        loop {
            tokio::select! {
                biased;
                end = &mut ended => return Err(Over::Ended(end)),
                () = stopped(&mut self.no_more) => return Err(Over::Stopped),
                // Asked first: none is sent once it is too late.
                () = sleep_until(self.times.ends) => return Ok(None),
                turn = &mut *wait => return Ok(Some(turn)),
                Some(received) = heard(&mut self.notifications) => self.hears_before(received),
            }
        }
    }

    /// Send the renewal, `attempts` times at most if it isn't answered.
    async fn sends(&mut self, attempts: Option<NonZeroU8>) -> Result<(), Error> {
        let (client, request) = (Arc::clone(&self.client), self.request);
        let to = self.way.next(&client);
        let resent = Arc::new(AtomicU8::new(0));
        let renewal = attempts::scope(attempts, &resent, request.send(&client, &to));
        // The client's own request, in this task (#3149).
        let mut renewal = pin!(outcome::own(outcome::Origin::CovRenewal, renewal));
        loop {
            tokio::select! {
                biased;
                result = &mut renewal => return result,
                Some(received) = heard(&mut self.notifications) => self.hears_before(received),
            }
        }
    }

    /// The renewal was answered.
    fn renewed(&mut self) {
        // What is there already came before the answer or with it. A device
        // that keeps the subscription for less than it was asked for says so
        // just after that.
        let mut with_it = Vec::new();
        while let Some(received) = there(&mut self.notifications) {
            match self.of_ours(received) {
                Some(left) if self.times.were_renewed(left) => with_it.push(left),
                Some(left) => self.events.observed(left, self.options.renewal_delay(left)),
                None => {}
            }
        }
        let lifetime = self.request.lifetime();
        self.times = Times::answered(lifetime, &self.options);
        self.events.publish(ManagedCovSubscriptionEvent::Renewed {
            requested_lifetime: lifetime,
            renew_after: self.options.renewal_delay(lifetime),
        });
        for time_remaining in with_it {
            self.hears(time_remaining);
        }
    }

    /// A notification of the subscription names `time_remaining`.
    fn hears(&mut self, time_remaining: u32) {
        let renew_after = self.times.hears(time_remaining, &self.options);
        self.events.observed(time_remaining, renew_after);
    }

    /// The same for one that came before the answer to a renewal: it tells of
    /// the time that was left before that. Listeners hear of it, it may move
    /// the end that this renewal has to come before, and never the next
    /// renewal, which counts from the answer.
    fn hears_before(&mut self, received: Result<CovEvent, broadcast::error::RecvError>) {
        if let Some(time_remaining) = self.of_ours(received) {
            self.hears(time_remaining);
        }
    }

    /// The time that a notification names, if it is of this subscription.
    fn of_ours(&self, received: Result<CovEvent, broadcast::error::RecvError>) -> Option<u32> {
        let received = received.ok()?;
        let (process, object) = self.request.identity();
        matches_managed_cov_notification(
            &received,
            &self.way.last.locked(),
            self.client.network.local_network_number().get(),
            process,
            object,
            self.request.property(),
        )
        .then(|| received.time_remaining())
    }
}

/// Of a renewal that wasn't sent, as its turn didn't come in time.
fn too_late() -> Error {
    Error::limit_reached("the renewal's turn didn't come before the subscription's lifetime ended")
}

/// Until no renewal is to begin any more.
async fn stopped(no_more: &mut watch::Receiver<bool>) {
    if no_more.wait_for(|no_more| *no_more).await.is_err() {
        // The handle is gone, and ends the task itself.
        std::future::pending().await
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
