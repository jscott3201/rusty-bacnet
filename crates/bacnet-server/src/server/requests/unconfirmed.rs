//! Unconfirmed-service dispatch (Who-Is, Who-Has, time sync, text, event
//! notifications for the forwarders, Audit notification receipt and
//! WriteGroup) — see `EXECUTED_UNCONFIRMED`.
//!
//! Split out of `requests.rs` to keep every file under the 700-LOC cap.

use super::super::event_forwarding::{ForwardOrigin, Reception};
use super::super::received_event_log::log_received_event_notification;
use super::super::*;
use bacnet_endpoint_core::coordinator::CanonicalPeer;
use bacnet_services::alarm_event::ForwardedEventNotification;
use bacnet_services::device_mgmt::TimeSynchronizationRequest;
use bacnet_services::who_has::{WhoHasObject, WhoHasRequest};
use std::panic::{AssertUnwindSafe, catch_unwind};

#[cfg(test)]
/// Every unconfirmed service choice with an inbound execution arm in
/// `handle_unconfirmed_request` below. Keep in lockstep with the dispatch
/// chain — see `EXECUTED_CONFIRMED` in `requests/mod.rs` for the cross-check
/// contract.
pub(crate) const EXECUTED_UNCONFIRMED: &[UnconfirmedServiceChoice] = &[
    UnconfirmedServiceChoice::WHO_IS,
    UnconfirmedServiceChoice::WHO_HAS,
    UnconfirmedServiceChoice::TIME_SYNCHRONIZATION,
    UnconfirmedServiceChoice::UTC_TIME_SYNCHRONIZATION,
    UnconfirmedServiceChoice::UNCONFIRMED_TEXT_MESSAGE,
    UnconfirmedServiceChoice::UNCONFIRMED_EVENT_NOTIFICATION,
    UnconfirmedServiceChoice::UNCONFIRMED_AUDIT_NOTIFICATION,
    UnconfirmedServiceChoice::WRITE_GROUP,
];

impl<T: TransportPort + 'static> BACnetServer<T> {
    /// Handle an unconfirmed request (e.g., WhoIs).
    pub(in crate::server) async fn handle_unconfirmed_request(
        services: &UnconfirmedServices<T>,
        req: UnconfirmedRequestPdu,
        received: &bacnet_network::layer::ReceivedApdu,
    ) {
        let UnconfirmedServices {
            db,
            network,
            config,
            clock,
            comm_state,
            device_bindings,
            discovery_limiter,
            time_sync_limiter,
            notification_transactions,
            warnings,
            ..
        } = services;
        let clock = clock.as_ref();

        if req.service_choice == UnconfirmedServiceChoice::I_AM {
            let i_am = match IAmRequest::decode(&req.service_request) {
                Ok(request) => request,
                Err(e) => {
                    // A peer whose I-Am carries extra octets never binds, so
                    // say so where it can be seen (#1411).
                    warn_throttled!(
                        warnings.decode,
                        error = %e,
                        source = ?received.source_mac,
                        "Failed to decode IAm"
                    );
                    return;
                }
            };
            // A check's requests are the server's own initiation: none
            // while DCC restricts it. The claimant's answer counts for the
            // APDU timeout.
            let checking = (!comm_state.initiation_restricted())
                .then(|| Duration::from_millis(config.cov_retry_timeout_ms));
            let heard = device_bindings.write().await.hear_i_am_at(
                i_am.object_identifier,
                device_bindings::IAmFrom {
                    mac: &received.source_mac,
                    routed: received.source_network.as_ref(),
                    local_network: network.local_network_number().get(),
                },
                runtime_clock::now(),
                // An I-Am from a group address binds nothing (#1493).
                |mac| network.transport().is_group_destination(mac),
                checking,
            );
            match heard {
                device_bindings::Heard::RejectedInvalid => {
                    debug!("Ignoring unusable I-Am observation");
                }
                device_bindings::Heard::RejectedCapacity => {
                    warn_throttled!(
                        warnings.binding_capacity,
                        "Device binding capacity reached; I-Am observation ignored"
                    );
                }
                // Another address claims a bound device, unasked: check the
                // bound address on a task of its own (#2825).
                device_bindings::Heard::Cue(start) => {
                    debug!(
                        device = %i_am.object_identifier,
                        source = ?received.source_mac,
                        "An I-Am names a bound device from another address; checking it"
                    );
                    let handles = device_bindings::CheckHandles {
                        network: Arc::clone(network),
                        bindings: Arc::clone(device_bindings),
                        comm_state: Arc::clone(comm_state),
                        transactions: Arc::clone(notification_transactions),
                        timeout: Duration::from_millis(config.cov_retry_timeout_ms),
                        retries: config.notification_retries,
                        max_apdu: u32::from(config.device.max_apdu_length()),
                    };
                    device_bindings::start_check(handles, start).await;
                }
                device_bindings::Heard::Inserted
                | device_bindings::Heard::Refreshed
                | device_bindings::Heard::Claimed
                | device_bindings::Heard::ConfiguredPreserved
                | device_bindings::Heard::Ignored => {}
            }
        } else if req.service_choice == UnconfirmedServiceChoice::WHO_IS {
            // Build the I-Am under the guard and drop it before the send, so
            // a slow link never holds the database lock (#2199).
            let i_am = {
                let db = db.read().await;
                bacnet_device_core::discovery::who_is(&config.device, &db, &req.service_request)
            };
            let i_am = match i_am {
                Ok(i_am) => i_am,
                Err(e) => {
                    warn_throttled!(warnings.decode, error = %e, "Failed to decode WhoIs");
                    return;
                }
            };

            if let Some(i_am) = i_am {
                let mut service_buf = BytesMut::new();
                i_am.encode(&mut service_buf);

                let pdu = Apdu::UnconfirmedRequest(UnconfirmedRequestPdu {
                    service_choice: UnconfirmedServiceChoice::I_AM,
                    service_request: service_buf.freeze(),
                });

                let mut buf = BytesMut::new();
                encode_apdu(&mut buf, &pdu).expect("valid APDU encoding");

                let now = runtime_clock::now();
                let is_unicast = !received.is_group && !received.link_layer_group;
                let (res, directed) = if let Some(ref source_net) = received.source_network {
                    (
                        network
                            .send_apdu_routed(
                                &buf,
                                source_net.network,
                                &source_net.mac_address,
                                &received.source_mac,
                                false,
                                NetworkPriority::Normal,
                            )
                            .await,
                        true,
                    )
                } else if config.discovery_policy.prefer_directed_responses || is_unicast {
                    (
                        network
                            .send_apdu(&buf, &received.source_mac, false, NetworkPriority::Normal)
                            .await,
                        true,
                    )
                } else {
                    (
                        network
                            .broadcast_apdu(&buf, false, NetworkPriority::Normal)
                            .await,
                        false,
                    )
                };

                if let Err(e) = res {
                    warn!(error = %e, directed, "Failed to send IAm");
                } else {
                    discovery_limiter.record_i_am_sent(
                        buf.len(),
                        directed,
                        &received.source_mac,
                        received.source_network.as_ref(),
                        now,
                    );
                }
            }
        } else if req.service_choice == UnconfirmedServiceChoice::WHO_HAS {
            let who_has = match WhoHasRequest::decode(&req.service_request) {
                Ok(r) => r,
                Err(e) => {
                    warn_throttled!(warnings.decode, error = %e, "Failed to decode WhoHas");
                    return;
                }
            };

            let target = match &who_has.object {
                WhoHasObject::Identifier(oid) => WhoHasTarget::Id(*oid),
                WhoHasObject::Name(name) => WhoHasTarget::Name(name.clone()),
            };

            let now = runtime_clock::now();
            if discovery_limiter.is_negative_who_has(&target, now) {
                return;
            }

            // As for Who-Is, the guard covers only the lookup (#2199). The
            // I-Have names the Device the I-Am does (#2186). `who_has` alone
            // would answer Ok(None) with that Device gone, which the arm
            // below records in the negative Who-Has cache; this outer
            // `announcement_device` check gives `None` instead, so a missing
            // Device never records a target as absent.
            let found = {
                let db = db.read().await;
                bacnet_device_core::discovery::announcement_device(&db, &config.device).map(|_| {
                    bacnet_device_core::discovery::who_has(
                        &config.device,
                        &db,
                        &req.service_request,
                    )
                })
            };

            if let Some(found) = found {
                match found {
                    Ok(Some(i_have)) => {
                        let mut service_buf = BytesMut::new();
                        if let Err(e) = i_have.encode(&mut service_buf) {
                            warn!(error = %e, "Failed to encode IHave");
                        } else {
                            let pdu = Apdu::UnconfirmedRequest(UnconfirmedRequestPdu {
                                service_choice: UnconfirmedServiceChoice::I_HAVE,
                                service_request: service_buf.freeze(),
                            });

                            let mut buf = BytesMut::new();
                            encode_apdu(&mut buf, &pdu).expect("valid APDU encoding");

                            // This reply matches a received Who-Has. Use the
                            // IC 135-2020-22 allowance during DISABLE_INITIATION,
                            // retaining the ordinary discovery admission below.
                            if !discovery_limiter.try_consume_who_has_response(
                                &target,
                                received,
                                buf.len(),
                                now,
                            ) {
                                return;
                            }

                            let is_unicast = !received.is_group && !received.link_layer_group;
                            let (res, directed) =
                                if let Some(ref source_net) = received.source_network {
                                    (
                                        network
                                            .send_apdu_routed(
                                                &buf,
                                                source_net.network,
                                                &source_net.mac_address,
                                                &received.source_mac,
                                                false,
                                                NetworkPriority::Normal,
                                            )
                                            .await,
                                        true,
                                    )
                                } else if config.discovery_policy.prefer_directed_responses
                                    || is_unicast
                                {
                                    (
                                        network
                                            .send_apdu(
                                                &buf,
                                                &received.source_mac,
                                                false,
                                                NetworkPriority::Normal,
                                            )
                                            .await,
                                        true,
                                    )
                                } else {
                                    (
                                        network
                                            .broadcast_apdu(&buf, false, NetworkPriority::Normal)
                                            .await,
                                        false,
                                    )
                                };

                            if let Err(e) = res {
                                warn!(error = %e, directed, "Failed to send IHave");
                            } else {
                                discovery_limiter.record_i_have_sent(
                                    buf.len(),
                                    directed,
                                    &target,
                                    &received.source_mac,
                                    received.source_network.as_ref(),
                                    now,
                                );
                            }
                        }
                    }
                    Ok(None) => {
                        discovery_limiter.record_negative_who_has(target, now);
                    }
                    Err(e) => {
                        warn_throttled!(warnings.decode, error = %e, "Failed to decode WhoHas");
                    }
                }
            }
        } else if req.service_choice == UnconfirmedServiceChoice::TIME_SYNCHRONIZATION
            || req.service_choice == UnconfirmedServiceChoice::UTC_TIME_SYNCHRONIZATION
        {
            debug!("Received time synchronization request");
            let is_utc = req.service_choice == UnconfirmedServiceChoice::UTC_TIME_SYNCHRONIZATION;
            // The clock is set under a shared database guard, as every other
            // writer of it holds the guard: so a request that writes both
            // halves of the zone, holding it, can't have a synchronization
            // judged between them (#2395). The observer runs after.
            let requests = db.read().await;
            let synced = synchronize_clock(
                clock.map(Arc::as_ref),
                config,
                time_sync_limiter,
                req.service_request.clone(),
                is_utc,
                received,
                network.local_network_number().get(),
            );
            drop(requests);
            match synced {
                Ok(data) => report_time_sync(config, data),
                Err(error) => debug!(%error, is_utc, "Ignoring time synchronization request"),
            }
        } else if req.service_choice == UnconfirmedServiceChoice::UNCONFIRMED_TEXT_MESSAGE {
            match handlers::handle_text_message(&req.service_request) {
                Ok(msg) => {
                    debug!(
                        source = ?msg.source_device,
                        priority = ?msg.message_priority,
                        "UnconfirmedTextMessage: {}",
                        msg.message
                    );
                }
                Err(e) => {
                    debug!(error = %e, "UnconfirmedTextMessage decode failed");
                }
            }
        } else if req.service_choice == UnconfirmedServiceChoice::UNCONFIRMED_EVENT_NOTIFICATION {
            match ForwardedEventNotification::decode(&req.service_request) {
                Ok(notification) => {
                    let source = CanonicalPeer::from_source(
                        &received.source_mac,
                        received.source_network.as_ref(),
                        network.local_network_number().get(),
                    );
                    log_received_event_notification(
                        db,
                        &services.received_event_log,
                        &services.event_suppressions,
                        source,
                        &req.service_request,
                    )
                    .await;
                    Self::forward_event_notification(
                        &services.event_delivery(),
                        vec![notification],
                        ForwardOrigin::Received(Reception::of(
                            received,
                            network.transport().attached_networks(),
                        )),
                    )
                    .await;
                }
                Err(error) => debug!(%error, "Ignoring malformed UnconfirmedEventNotification"),
            }
        } else if req.service_choice == UnconfirmedServiceChoice::UNCONFIRMED_AUDIT_NOTIFICATION {
            match super::audit_notification::receive_unconfirmed_audit_notification(
                db,
                config,
                &received.source_mac,
                received.source_network.as_ref(),
                received.provenance.clone(),
                &req.service_request,
            )
            .await
            {
                Ok(Some(forward)) => forward.start(
                    network,
                    notification_transactions,
                    device_bindings,
                    u32::from(config.device.max_apdu_length()),
                ),
                Ok(None) => {}
                Err(error) => debug!(%error, "Ignoring UnconfirmedAuditNotification request"),
            }
        } else if req.service_choice == UnconfirmedServiceChoice::WRITE_GROUP {
            Self::execute_write_group(services, &req.service_request, received).await;
        } else {
            debug!(
                service = req.service_choice.to_raw(),
                "Ignoring unsupported unconfirmed service"
            );
        }
    }
}

/// [`synchronize_clock`], then the observer, as the dispatcher runs them
/// with no database guard to take: for the tests that drive it alone.
#[cfg(test)]
pub(super) fn apply_time_sync_request(
    clock: Option<&ServerClock>,
    config: &ServerConfig,
    limiter: &TimeSyncLimiter,
    raw_service_data: Bytes,
    is_utc: bool,
    received: &bacnet_network::layer::ReceivedApdu,
    local_network: Option<u16>,
) -> Result<(), Error> {
    let data = synchronize_clock(
        clock,
        config,
        limiter,
        raw_service_data,
        is_utc,
        received,
        local_network,
    )?;
    report_time_sync(config, data);
    Ok(())
}

/// Judge a time synchronization and set the clock from it: what the
/// observer is told of it once it took.
fn synchronize_clock(
    clock: Option<&ServerClock>,
    config: &ServerConfig,
    limiter: &TimeSyncLimiter,
    raw_service_data: Bytes,
    is_utc: bool,
    received: &bacnet_network::layer::ReceivedApdu,
    local_network: Option<u16>,
) -> Result<TimeSyncData, Error> {
    let request = TimeSynchronizationRequest::decode(&raw_service_data)?;
    clock::date_time_to_hundredths(request.date, request.time)?;
    let policy = &config.time_sync_policy;
    if !policy.enabled {
        // The server doesn't execute time synchronization (#1833).
        return Err(Error::unsupported("time sync: disabled"));
    }
    if policy
        .source_restriction
        .as_ref()
        .is_some_and(|restriction| {
            !restriction.allows(
                &received.source_mac,
                received.source_network.as_ref(),
                local_network,
            )
        })
    {
        // A decision about a peer, not a missing feature; it only reaches
        // the debug log below, so its kind is provisional (#1833).
        return Err(Error::unsupported("time sync: source not allowed"));
    }
    let clock = clock.ok_or(Error::unsupported("Device clock is disabled"))?;
    let mut delta_hundredths = None;
    // The step is judged and the clock set under one hold of its lock, so
    // a zone change can't fall between the two (#2395).
    let result = limiter.apply_at(received, local_network, runtime_clock::now(), || {
        clock.synchronize_within(
            request.date,
            request.time,
            is_utc,
            policy.max_step,
            &mut delta_hundredths,
        )
    });
    debug!(
        accepted = result.is_ok(),
        ?delta_hundredths,
        is_utc,
        "Time synchronization decision"
    );
    result?;
    Ok(TimeSyncData {
        raw_service_data,
        is_utc,
        source_mac: received.source_mac.clone(),
        source_network: received.source_network.clone(),
        provenance: received.provenance.clone(),
    })
}

/// Tell the application's observer of a synchronization that took.
fn report_time_sync(config: &ServerConfig, data: TimeSyncData) {
    if let Some(callback) = &config.on_time_sync {
        let is_utc = data.is_utc;
        if catch_unwind(AssertUnwindSafe(|| callback(data))).is_err() {
            debug!(
                is_utc,
                "Time synchronization observer panicked after clock update"
            );
        }
    }
}

#[cfg(test)]
#[path = "unconfirmed_time_sync_tests.rs"]
mod time_sync_tests;
