//! Admission and delivery of one confirmed COV notification, ordinary or
//! Multiple. Its references' baselines advance only on the subscriber's Ack
//! (#896); see `crate::cov::confirmed` for the outstanding-report policy.
use super::super::cov_notify_context::CovFanoutHandles;
use super::*;
use crate::cov::timed_store::{ClaimGuard, LodgedClaim};
use crate::server::event_recipient_route::{BroadcastStation, answers_from};
use crate::server::notification_transactions::NotificationReserveError;
use bacnet_device_core::cov::{BeginRefusal, Delivery, PreparedCovCompletion};
use bacnet_device_core::cov::{CovObservation, CovSubscriptionKey};
use bacnet_endpoint_core::coordinator::ReserveError;

/// A confirmed notification ready for admission.
pub(in crate::server) struct ConfirmedReport {
    pub(in crate::server) service: ConfirmedServiceChoice,
    /// Reference whose recipient and current route receive the notification.
    pub(in crate::server) route: CovSubscriptionSnapshot,
    /// The report's one ticket, under which every carried reference completes.
    pub(in crate::server) completion: PreparedCovCompletion,
    /// Each carried reference with the observation its Ack completes.
    pub(in crate::server) observations: Vec<(CovSubscriptionSnapshot, CovObservation)>,
    /// Timestamped history conveyed; it retires on the Ack and otherwise
    /// returns to its references.
    pub(in crate::server) claim: Option<ClaimGuard>,
    /// Later parts of a report too large for one notification (#986). They
    /// return to their queue, their untimestamped references owed (#1038),
    /// once this report holds its coordinate, so no other report can carry
    /// them first, and the Ack's follow-up sends them.
    pub(in crate::server) deferred: Vec<ClaimGuard>,
}

impl ConfirmedReport {
    fn label(&self) -> &'static str {
        if self.service == ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION {
            "COV notification"
        } else {
            "COVNotificationMultiple"
        }
    }

    fn keys(&self) -> impl Iterator<Item = CovSubscriptionKey> + '_ {
        self.observations.iter().map(|(sub, _)| sub.key().clone())
    }
}

/// What a confirmed report holds once admitted: its peer's in-flight slot
/// and the transaction of its invoke ID.
pub(in crate::server) struct ConfirmedLease {
    guard: crate::cov::CovInFlightGuard,
    operation: crate::server::notification_transactions::NotificationOperation,
    result_rx: tokio::sync::oneshot::Receiver<CovAckResult>,
}

impl ConfirmedLease {
    /// The invoke ID the report goes out under.
    pub(in crate::server) fn invoke_id(&self) -> u8 {
        self.operation.invoke_id()
    }
}

/// A begun confirmed report, ready for its worker.
pub(in crate::server) struct ConfirmedSend {
    pub(in crate::server) lease: ConfirmedLease,
    pub(in crate::server) flight: crate::cov::ConfirmedFlight,
    /// The encoded APDU.
    pub(in crate::server) buf: BytesMut,
    /// Reference whose recipient and current route receive the notification.
    pub(in crate::server) route: CovSubscriptionSnapshot,
    /// Timestamped history conveyed, lodged with the histories until the
    /// report's deadline: the worker commits it on the Ack, and it returns
    /// to its references otherwise.
    pub(in crate::server) claim: Option<LodgedClaim>,
    pub(in crate::server) label: &'static str,
    pub(in crate::server) revisits: Arc<crate::cov::CovRevisits>,
    /// When the table began the report: its deadline, and the worker's
    /// cutoff, run from it.
    pub(in crate::server) begun: tokio::time::Instant,
}

/// Why [`BACnetServer::admit_confirmed`] gave a report nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::server) enum Refusal {
    /// No room: the peer's in-flight limit, the pool of in-flight slots or
    /// the invoke IDs, each counted and the last two logged, throttled. The
    /// report's references are owed a look once there is room (#2661,
    /// #2671); the limits cap what is in flight, and drop no change.
    NoRoom,
    /// A closed or broken pool, logged.
    Other,
    /// The subscriber's address on its network is a broadcast or group
    /// form there (#2732), counted and logged, throttled. Its baseline
    /// stays, so every later fanout that finds the value away from it is
    /// refused and counted again; an unconfirmed subscription at the same
    /// address is still served.
    NotOneStation,
}

impl<T: TransportPort + 'static> BACnetServer<T> {
    /// Admit a confirmed report to `route` against the peer and global
    /// in-flight limits and an invoke ID. A refusal is counted or logged,
    /// and the report isn't sent; the caller owes its references a look
    /// when it was refused for want of room. Synchronous: it takes leaf
    /// mutexes only, so the Single fanout calls it under its database and
    /// table guards.
    ///
    /// A subscriber relayed from another network whose address there is a
    /// broadcast or group form is refused first ([`BroadcastStation`],
    /// #2732). The subscription came from a request's SNET and SADR, which
    /// no router writes as a broadcast, but a crafted or misrelayed
    /// request can; a confirmed notification sent there would reach every
    /// station of that network. One from a group MAC on this link was
    /// ignored on arrival (#1504). The address can't carry the one-station
    /// mark (#2738), so an ARCNET station 255 or a gateway's two-octet
    /// virtual station subscribed for confirmed reports gets none; its
    /// unconfirmed subscription is served.
    pub(in crate::server) fn admit_confirmed(
        handles: &CovFanoutHandles<'_, '_, T>,
        route: &CovSubscriptionSnapshot,
        service: ConfirmedServiceChoice,
        label: &'static str,
    ) -> Result<ConfirmedLease, Refusal> {
        let &CovFanoutHandles {
            ctx,
            in_flight_tracker,
            counters,
            ..
        } = handles;
        if let Some(station) = route
            .subscriber_network
            .as_ref()
            .and_then(|source| BroadcastStation::of(source.network, &source.mac_address, false))
        {
            counters
                .confirmed_broadcast_subscriber
                .fetch_add(1, Ordering::Relaxed);
            warn_throttled!(
                in_flight_tracker.broadcast_warning(),
                object = ?route.monitored_object_identifier,
                subscriber = %station,
                "Confirmed {label} not sent: its subscriber is at a broadcast or group address \
                 on its network, and a confirmed request goes to one device"
            );
            return Err(Refusal::NotOneStation);
        }
        let guard = match in_flight_tracker.try_acquire(
            route.recipient(),
            ctx.config.cov_policy.max_confirmed_in_flight_per_peer,
            ctx.cov_in_flight,
        ) {
            Ok(guard) => guard,
            Err(InFlightAcquireError::PeerLimitExceeded) => {
                counters
                    .notifications_throttled_peer
                    .fetch_add(1, Ordering::Relaxed);
                return Err(Refusal::NoRoom);
            }
            // Routine now that the report waits and loses nothing: counted
            // like the peer's limit, and warned at most once an interval.
            Err(InFlightAcquireError::GlobalPoolExhausted) => {
                counters
                    .notifications_throttled_pool
                    .fetch_add(1, Ordering::Relaxed);
                warn_throttled!(
                    in_flight_tracker.pool_warning(),
                    object = ?route.monitored_object_identifier,
                    "255 confirmed COV notifications in flight; {label} goes once one ends"
                );
                return Err(Refusal::NoRoom);
            }
        };
        let (operation, result_rx) = match ctx
            .notification_transactions
            .reserve(Self::canonical_cov_peer(route), service)
        {
            Ok(reservation) => reservation,
            Err(NotificationReserveError::Coordinator(ReserveError::Exhausted)) => {
                counters
                    .notifications_throttled_invoke_id
                    .fetch_add(1, Ordering::Relaxed);
                warn_throttled!(
                    in_flight_tracker.id_warning(),
                    object = ?route.monitored_object_identifier,
                    "No free invoke ID for confirmed {label}; it goes once one comes back"
                );
                return Err(Refusal::NoRoom);
            }
            Err(error) => {
                warn!(%error, "No invoke ID for confirmed {label}");
                return Err(Refusal::Other);
            }
        };
        Ok(ConfirmedLease {
            guard,
            operation,
            result_rx,
        })
    }

    /// `report`, a COV-multiple context's, found no room: no invoke ID
    /// (#2661), or its peer at its in-flight limit or the pool full
    /// (#2671). Its timestamped history, deferred parts included, goes back
    /// to its references first; then every reference of the context is owed
    /// a look once there is room: a split report's later parts as much as
    /// its first, which alone it carried. No other lock is held here; the
    /// references are read live under the table's, so one cancelled
    /// meanwhile isn't queued.
    async fn owe_context(handles: &CovFanoutHandles<'_, '_, T>, report: ConfirmedReport) {
        let context = report.route.key().multiple_context().cloned();
        let carried: Vec<_> = report.keys().collect();
        drop(report);
        let table = handles.ctx.cov_table.read().await;
        let keys = match &context {
            Some(context) => table.context_keys(context),
            None => carried,
        };
        table.revisits().owe(keys);
    }

    /// Admit `report` against the peer and global in-flight limits, an invoke
    /// ID, the event budget and its coordinate's outstanding-report mark, then
    /// deliver it with the usual retries. `encode` builds the APDU for the
    /// reserved invoke ID.
    pub(in crate::server) async fn send_confirmed_cov(
        handles: &CovFanoutHandles<'_, '_, T>,
        budget: &mut EventBudget,
        mut report: ConfirmedReport,
        encode: impl FnOnce(u8) -> Result<BytesMut, Error>,
    ) {
        let counters = handles.counters;
        let label = report.label();
        let lease = match Self::admit_confirmed(handles, &report.route, report.service, label) {
            Ok(lease) => lease,
            // Boxed, and only on a refusal: inline, the wait for the table
            // would add the whole report to every fanout's future, on the
            // request path.
            Err(Refusal::NoRoom) => {
                return Box::pin(Self::owe_context(handles, report)).await;
            }
            Err(Refusal::Other | Refusal::NotOneStation) => return,
        };
        let buf = match encode(lease.invoke_id()) {
            Ok(buf) => buf,
            Err(error) => {
                warn!(%error, "Failed to encode confirmed {label}");
                return;
            }
        };
        if !budget.try_consume(buf.len()) {
            counters
                .notifications_throttled_fanout
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        // The table begins the report and, in the same step, the histories
        // settle what it holds: once it holds its coordinate, the later
        // parts queue again, their untimestamped references owed (#1038),
        // and its claim is lodged until the report's own deadline, the one
        // instant the table gave it; a live worker settles ahead of that,
        // as it does the report (its cutoff is half a timeout earlier). A
        // refusal puts the drained history back before any follow-up can
        // drain the same references again, so it stays in capture order.
        let (begun, revisits) = {
            let mut table = handles.ctx.cov_table.write().await;
            let begun = table.begin_confirmed_report(
                report.completion,
                &report.observations,
                report.claim.take(),
                std::mem::take(&mut report.deferred),
            );
            // A context that waited for room and found it here waits no
            // more (#2671).
            if begun.is_ok()
                && let Some(context) = report.route.key().multiple_context()
            {
                table.revisits().context_sent(context);
            }
            (begun, Arc::clone(table.revisits()))
        };
        // The instant the table began the report, near enough: its deadline
        // runs from it, and the worker's cutoff too.
        let begun_at = tokio::time::Instant::now();
        let (flight, claim) = match begun {
            Ok(begun) => begun,
            Err(refusal) => {
                budget.refund(buf.len());
                if refusal == BeginRefusal::NotCurrent {
                    // A fence moved a reference since it was captured; look at
                    // its live state again. A busy coordinate needs nothing: its
                    // outstanding report, Ack or hold-off owns the follow-up.
                    revisits.request(report.keys());
                }
                return;
            }
        };
        Self::spawn_confirmed(
            handles,
            ConfirmedSend {
                lease,
                flight,
                buf,
                route: report.route,
                claim,
                label,
                revisits,
                begun: begun_at,
            },
        );
    }

    /// Count a begun confirmed report as sent and deliver it with the usual
    /// retries on a worker of its own, which ends it in the table.
    pub(in crate::server) fn spawn_confirmed(
        handles: &CovFanoutHandles<'_, '_, T>,
        send: ConfirmedSend,
    ) {
        let &CovFanoutHandles { ctx, counters, .. } = handles;
        let ConfirmedSend {
            lease:
                ConfirmedLease {
                    guard,
                    operation,
                    result_rx,
                },
            flight,
            buf,
            route,
            claim,
            label,
            revisits,
            begun,
        } = send;
        counters.notifications_sent.fetch_add(1, Ordering::Relaxed);
        counters
            .notifications_confirmed
            .fetch_add(1, Ordering::Relaxed);
        counters
            .notification_bytes_sent
            .fetch_add(buf.len() as u64, Ordering::Relaxed);

        let id = operation.invoke_id();
        let (counted, buf_len) = (Arc::clone(counters), buf.len() as u64);
        let network = Arc::clone(ctx.network);
        let comm_state = Arc::clone(ctx.comm_state);
        let cov_table = Arc::clone(ctx.cov_table);
        let apdu_timeout = Duration::from_millis(ctx.config.cov_retry_timeout_ms);
        let apdu_retries = ctx.config.notification_retries;
        // After a failure the coordinate waits one full retry cycle, the first
        // attempt and every retry, before it may report again. That bounds a
        // dead or refusing subscriber to half the in-flight time at most.
        let hold_off = apdu_timeout * (u32::from(apdu_retries) + 1);
        // Every attempt to a routed subscriber goes through the router its
        // subscription came through, or by the router's table on a router's
        // application port: `answers_from` says which station's answer
        // counts (#2831, #3191).
        if let Some(subscriber) = &route.subscriber_network {
            operation.route_through(answers_from(
                &network,
                subscriber.network,
                &subscriber.mac_address,
                Some(&route.subscriber_mac),
            ));
        }
        ctx.notification_transactions.spawn(async move {
            // Whether an attempt got past the DCC check, so went to the link.
            let attempted = std::sync::atomic::AtomicBool::new(false);
            let delivery = run_notification_under_dcc(
                operation,
                result_rx,
                apdu_timeout,
                apdu_retries,
                &comm_state,
                |attempt| {
                    attempted.store(true, Ordering::Relaxed);
                    let network = Arc::clone(&network);
                    let buf = buf.clone();
                    let route = route.clone();
                    async move {
                        let result = Self::send_cov_apdu(&network, &buf, &route, true).await;
                        match &result {
                            Ok(()) => debug!(invoke_id = id, attempt, "Confirmed {label} sent"),
                            Err(error) => warn!(%error, attempt, "{label} send failed"),
                        }
                        result
                    }
                },
            );
            // However long a send stalls (a BACnet/SC send can wait on a hub
            // or a direct dial), the report ends half a timeout before the
            // table's deadline, as one whose retries ran out. Slow but working
            // sends still end the usual way, by their retries, with the last
            // answer window whole; the deadline itself is for a worker that
            // can't report. Past it a stale retry could follow the
            // coordinate's next report (#2303). The cutoff takes no lock, and
            // cancels the transaction as a fence does.
            let cutoff = begun + hold_off + apdu_timeout / 2;
            let delivery = tokio::time::timeout_at(cutoff, delivery);
            // A renewal or route change replaced this report's incarnation: its
            // retries would only land after the replacement's own report, and
            // its Ack could complete nothing. Dropping the delivery cancels the
            // transaction; there is no hold-off on the orphaned marker.
            // A fence already ended the report in the table; nothing is
            // owed back.
            let result = tokio::select! {
                // Logged once, below, as a report whose retries ran out.
                result = delivery => result.unwrap_or_else(|_| {
                    debug!(invoke_id = id, "{label} cut off before its deadline");
                    Ok(NotificationWorkerResult::Exhausted)
                }),
                () = flight.fenced() => {
                    debug!(invoke_id = id, "{label} superseded by a new incarnation");
                    drop(claim);
                    drop(guard);
                    return;
                }
            };
            let revisit = match result {
                Ok(NotificationWorkerResult::Ack) => {
                    debug!(invoke_id = id, "{label} acknowledged");
                    let mut table = cov_table.write().await;
                    if let Some(claim) = claim {
                        claim.commit();
                    }
                    // Changes to the references were held while the report was
                    // outstanding: to a context's every reference, not only to
                    // those it carried, and still if every carried one has gone.
                    table.delivered(&flight, Delivery::Acknowledged)
                }
                Ok(NotificationWorkerResult::Error(_) | NotificationWorkerResult::Exhausted) => {
                    if matches!(result, Ok(NotificationWorkerResult::Error(_))) {
                        warn!(invoke_id = id, "{label} rejected by subscriber");
                    } else {
                        warn!(
                            invoke_id = id,
                            "{label} failed after {} retries", apdu_retries
                        );
                    }
                    // Return unacknowledged history before the mark clears, so
                    // the next report conveys it again in capture order.
                    drop(claim);
                    let mut table = cov_table.write().await;
                    table.delivered(&flight, Delivery::Failed);
                    // Its timestamped history goes out once the hold-off
                    // ends. A report whose context was cancelled while it
                    // was out, or which was fenced while this worker waited
                    // for the table, holds nothing off: the table ignored
                    // its failure, and the context's backstop may be a
                    // newer subscription's (#2419).
                    if let Some(context) = route.key().multiple_context() {
                        table.hold_off(&flight, context);
                    }
                    Vec::new()
                }
                Ok(NotificationWorkerResult::Closed) => {
                    drop(claim);
                    cov_table
                        .write()
                        .await
                        .delivered(&flight, Delivery::NotSent);
                    Vec::new()
                }
                // DCC ended the report at an attempt. The subscriber did not
                // fail, so there is no hold-off: the report is owed as one DCC
                // held back before its first send. Its history returns to the
                // queue before the mark clears, the backstop sends it once
                // initiation is enabled again, and the next fanout reports
                // untimestamped values still away from their baselines. A
                // change the report began sending value by value stays in
                // delivery (#1163), as after a report whose sends all failed.
                Err(InitiationRestricted) => {
                    debug!(
                        invoke_id = id,
                        "{label} withdrawn: DCC restricts initiation"
                    );
                    if !attempted.load(Ordering::Relaxed) {
                        // DCC took effect after the fanout counted the report
                        // but before its first attempt: nothing went out.
                        counted.notifications_sent.fetch_sub(1, Ordering::Relaxed);
                        counted
                            .notifications_confirmed
                            .fetch_sub(1, Ordering::Relaxed);
                        counted
                            .notification_bytes_sent
                            .fetch_sub(buf_len, Ordering::Relaxed);
                    }
                    drop(claim);
                    cov_table
                        .write()
                        .await
                        .delivered(&flight, Delivery::NotSent);
                    Vec::new()
                }
            };
            // Free the peer slot before the follow-up needs it.
            drop(guard);
            revisits.request(revisit);
        });
    }
}

#[cfg(test)]
mod tests;
