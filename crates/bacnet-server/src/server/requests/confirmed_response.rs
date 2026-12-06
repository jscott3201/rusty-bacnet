use super::*;
use crate::device_view::{DeviceExecution, DeviceReadContext};
use bacnet_device_core::cov::active::LiveDeviceCov;
use bacnet_device_core::read::{self, LiveLists, ReadFailure, ReadScope};
use bacnet_services::read_property::ReadPropertyRequest;

/// The server tables a read samples the selected Device's server-owned lists
/// from: the COV table for its COV lists, the binding table for its
/// Device_Address_Binding (#1369).
#[derive(Clone, Copy)]
pub(in crate::server) struct LiveTables<'a> {
    pub(in crate::server) cov: &'a RwLock<CovSubscriptionTable>,
    pub(in crate::server) bindings: &'a RwLock<DeviceBindingTable>,
}

/// Request-local live Device `Active_COV_Subscriptions`,
/// `Active_COV_Multiple_Subscriptions` and `Device_Address_Binding` (Clause
/// 12.11), as selected.
///
/// Lock order is database, then COV table, then binding table: the caller
/// holds the database read guard; each table's read guard is held only to
/// copy what is live at one instant, and is released before the next is
/// taken and before any object read or encoding. A request that selects
/// neither COV list doesn't touch the COV table.
pub(in crate::server) async fn active_cov_snapshot(
    db: &ObjectDatabase,
    tables: LiveTables<'_>,
    selection: LiveLists,
) -> LiveDeviceCov {
    let live = if selection.reads_cov() {
        let entries = {
            let table = tables.cov.read().await;
            table.live_cov_entries(selection, runtime_clock::core_now())
        };
        LiveDeviceCov::project(db, selection, entries)
    } else {
        LiveDeviceCov::default()
    };
    let bindings = address_bindings(tables.bindings, selection).await;
    live.with_address_bindings(selection, bindings)
}

/// The selected Device's Device_Address_Binding, when `selection` reads it:
/// the bindings `table` holds now, copied under its read guard (#1369).
pub(in crate::server) async fn address_bindings(
    table: &RwLock<DeviceBindingTable>,
    selection: LiveLists,
) -> Option<PropertyValue> {
    if !selection.address_bindings {
        return None;
    }
    let table = table.read().await;
    Some(table.address_binding_list(runtime_clock::now()))
}

/// Budgeted ReadPropertyMultiple under one database read guard. The request
/// is decoded before the guard is taken, since decoding reads no object
/// (#2918), then planned; when the plan reads one of the Device's
/// server-owned lists, one request-local projection serves every such row,
/// a Group's member rows included (#1171, #1213). A request past its work
/// limit fails in planning, before any table is sampled.
pub(super) async fn read_property_multiple_observed(
    db: &RwLock<ObjectDatabase>,
    tables: LiveTables<'_>,
    service_request: &[u8],
    service_ack: &mut BytesMut,
    config: &ServerConfig,
    execution: DeviceExecution,
    mut completed: impl FnMut(
        &ObjectDatabase,
        ObjectIdentifier,
        PropertyIdentifier,
        Option<u32>,
        Option<(ErrorClass, ErrorCode)>,
    ),
) -> Result<(), ReadFailure> {
    let request = bacnet_services::rpm::ReadPropertyMultipleRequest::decode(service_request)
        .map_err(|error| ReadFailure::Service(error.into_request_reject()))?;
    let db = db.read().await;
    let budget = config.read_property_multiple_budget;
    let view = DeviceReadContext::new(&db, execution).with_identity(Some(&config.device));
    let scope = ReadScope {
        work_limit: budget.max_result_elements,
        registered_port: config.registered_network_port,
        device: view.device_oid(),
    };
    let plan = read::RpmPlan::new(
        &db,
        &scope,
        Some(&view),
        &request,
        budget.max_result_elements,
    )?;
    let live = match plan.live_lists(&db) {
        Some(selection) => Some(active_cov_snapshot(&db, tables, selection).await),
        None => None,
    };
    let view = view.with_live(live.as_ref());
    plan.read(
        &db,
        Some(&view),
        service_ack,
        budget.max_service_ack_bytes,
        |oid, property, index, result| completed(&db, oid, property, index, result),
    )
}

/// Runtime declarations and work limits for one Device property read.
pub(super) struct ReadProfile<'a> {
    pub(super) execution: DeviceExecution,
    pub(super) registered_port: Option<ObjectIdentifier>,
    pub(super) work_limit: usize,
    pub(super) identity: &'a bacnet_objects::DeviceIdentity,
}

/// ReadProperty under one database read guard, planned before any table is
/// sampled (#1213). The guard is taken at once when no writer holds the
/// database or waits for it, and the request is decoded under it. Otherwise
/// the request is decoded first, as ReadPropertyMultiple's is: decoding
/// reads no object, so a request that doesn't decode is rejected without
/// waiting behind the writer (#2943). A Group's Present_Value counts
/// against `work_limit` as a ReadPropertyMultiple naming only it would, and
/// a read past it is aborted as that request would be.
pub(super) async fn read_property_response_observed(
    db: &RwLock<ObjectDatabase>,
    tables: LiveTables<'_>,
    profile: ReadProfile<'_>,
    request: &ConfirmedRequestPdu,
    mut completed: impl FnMut(
        &ObjectDatabase,
        ObjectIdentifier,
        &ReadPropertyRequest,
        &Result<(), Error>,
    ),
) -> Apdu {
    let mut service_ack = BytesMut::with_capacity(512);
    // The common case takes the guard without waiting and decodes under it:
    // a decoded request held across the guard's wait raised every
    // ReadProperty's instruction count (#2943), so only a request that has
    // to wait for a writer is decoded first.
    //
    // `try_read` doesn't pass a queued writer. In tokio 1.54.1's
    // `sync/batch_semaphore.rs`, a writer that has to wait takes every free
    // permit (`poll_acquire`), and permits that readers release go to queued
    // waiters, reaching the free count only once none is left
    // (`add_permits_locked`). So `try_acquire` finds no permit until the
    // writer is done. The `read_guard` parity tests fail if a tokio bump
    // changes this.
    let uncontended = db.try_read().ok();
    let result = match ReadPropertyRequest::decode(&request.service_request)
        .map_err(Error::into_request_reject)
    {
        Ok(decoded) => {
            let db = match uncontended {
                Some(db) => db,
                // A writer holds the database or waits for it: this request
                // decoded, so it waits its turn.
                None => db.read().await,
            };
            let view = DeviceReadContext::new(&db, profile.execution)
                .with_identity(Some(profile.identity));
            let scope = ReadScope {
                work_limit: profile.work_limit,
                registered_port: profile.registered_port,
                device: view.device_oid(),
            };
            let lookup_oid = read::resolve_target(&db, &scope, &decoded.object_identifier);
            match read::plan_property(
                &db,
                &scope,
                Some(&view),
                lookup_oid,
                decoded.property_identifier,
                decoded.property_array_index,
            ) {
                Ok(plan) => {
                    let live = match plan.live_lists(&db) {
                        // Boxed: only a read of the Device's COV subscription
                        // list samples them, and the inline future would
                        // more than double every ReadProperty's (#1713).
                        Some(selection) => {
                            Some(Box::pin(active_cov_snapshot(&db, tables, selection)).await)
                        }
                        None => None,
                    };
                    let view = view.with_live(live.as_ref());
                    read::read_property_ack(
                        &db,
                        Some(&view),
                        &decoded,
                        plan,
                        &mut service_ack,
                        |oid, request, result| completed(&db, oid, request, result),
                    )
                    .map_err(ReadFailure::Service)
                }
                Err(failure) => Err(failure),
            }
        }
        // Answered at once, without waiting for a writer. Dropping the guard
        // here, if one was taken, leaves no drop flag for the path above.
        Err(error) => {
            drop(uncontended);
            Err(ReadFailure::Service(error))
        }
    };
    match result {
        Ok(()) => Apdu::ComplexAck(ComplexAck {
            segmented: false,
            more_follows: false,
            invoke_id: request.invoke_id,
            sequence_number: None,
            proposed_window_size: None,
            service_choice: request.service_choice,
            service_ack: service_ack.freeze(),
        }),
        Err(ReadFailure::Service(error)) => {
            bacnet_device_core::reply::error_apdu(request.invoke_id, request.service_choice, &error)
        }
        // A Group's Present_Value past the work limit draws the abort an RPM
        // over its work budget does; ReadProperty has no byte budget.
        Err(_) => Apdu::Abort(AbortPdu {
            sent_by_server: true,
            invoke_id: request.invoke_id,
            abort_reason: AbortReason::OUT_OF_RESOURCES,
        }),
    }
}

/// Send an encoded unsegmented response APDU, handing it off on an MS/TP
/// reply channel when one waits for it. Returns whether the response was
/// handed off: taken by the reply channel, or accepted by the transport.
///
/// Not an `async fn`, so its future is `send_response`'s, without a second
/// copy of the arguments around it (#1713).
pub(in crate::server) fn send_unsegmented_response<'a, T: TransportPort + 'static>(
    network: &'a NetworkLayer<T>,
    apdu: &'a [u8],
    target: ResponseTarget<'a>,
    reply_tx: Option<tokio::sync::oneshot::Sender<Bytes>>,
    pending: Option<PendingConfirmedRequest>,
) -> impl std::future::Future<Output = bool> + Send + 'a {
    send_response(network, apdu, target, reply_tx, true, pending)
}

/// `response` encoded, in a buffer sized for it.
pub(in crate::server) fn encoded_apdu(response: &Apdu) -> BytesMut {
    // Five octets cover every APDU header; a ComplexAck adds its service ACK.
    let body = match response {
        Apdu::ComplexAck(ack) => ack.service_ack.len(),
        _ => 0,
    };
    let mut buf = BytesMut::with_capacity(8 + body);
    encode_apdu(&mut buf, response).expect("valid APDU encoding");
    buf
}

/// Overload work shares the identical wire path without per-rejection error
/// logging. Admission/fallback telemetry is bounded and does not imply send success.
pub(in crate::server) async fn send_overload_response<T: TransportPort + 'static>(
    network: &NetworkLayer<T>,
    response: &Apdu,
    source_mac: &[u8],
    source_network: Option<&NpduAddress>,
    route: &bacnet_network::response_route::ResponseRoute,
    reply_tx: Option<tokio::sync::oneshot::Sender<Bytes>>,
) {
    let apdu = encoded_apdu(response);
    send_response(
        network,
        &apdu,
        ResponseTarget {
            source_mac,
            source_network,
            route,
        },
        reply_tx,
        false,
        None,
    )
    .await;
}

/// Resend already-encoded LSO response bytes without re-execution.
///
/// Replay path only: no mutation, no authorizer re-invocation, no COV/event
/// re-fire. Bytes are the exact APDU encoding stored at first-execution
/// response time (same invoke echo); the NPDU wrap / transport send mirrors
/// [`send_unsegmented_response`] so the wire image is byte-identical.
pub(in crate::server) async fn send_replay_bytes<T: TransportPort + 'static>(
    network: &NetworkLayer<T>,
    apdu_bytes: &Bytes,
    source_mac: &[u8],
    source_network: Option<&NpduAddress>,
    route: &bacnet_network::response_route::ResponseRoute,
    reply_tx: Option<tokio::sync::oneshot::Sender<Bytes>>,
) {
    send_raw_response(
        network,
        apdu_bytes,
        source_mac,
        source_network,
        route,
        reply_tx,
    )
    .await;
}

async fn send_raw_response<T: TransportPort + 'static>(
    network: &NetworkLayer<T>,
    apdu_bytes: &Bytes,
    source_mac: &[u8],
    source_network: Option<&NpduAddress>,
    route: &bacnet_network::response_route::ResponseRoute,
    reply_tx: Option<tokio::sync::oneshot::Sender<Bytes>>,
) {
    let reply_tx = if route.requires_direct_response() {
        None
    } else {
        reply_tx
    };
    if let Some(tx) = reply_tx {
        match network.encode_response_for_handoff(
            bacnet_network::layer::IssuedApdu {
                apdu: apdu_bytes,
                next_hop: source_mac,
                destination: source_network,
                expecting_reply: false,
                priority: NetworkPriority::Normal,
            },
            route,
        ) {
            Ok(npdu_buf) => {
                let _ = tx.send(npdu_buf.freeze());
            }
            Err(error) => {
                warn!(%error, "Failed to encode NPDU for MS/TP replay");
                if let Err(error) = BACnetServer::<T>::send_confirmed_response_apdu(
                    network,
                    apdu_bytes,
                    source_mac,
                    source_network,
                    route,
                )
                .await
                {
                    warn!(%error, "Failed to send replay");
                }
            }
        }
    } else if let Err(error) = BACnetServer::<T>::send_confirmed_response_apdu(
        network,
        apdu_bytes,
        source_mac,
        source_network,
        route,
    )
    .await
    {
        warn!(%error, "Failed to send replay");
    }
}

/// Where a confirmed-service response goes: the requester's MAC, its network
/// address when routed, and the route the request arrived on.
#[derive(Clone, Copy)]
pub(in crate::server) struct ResponseTarget<'a> {
    pub(in crate::server) source_mac: &'a [u8],
    pub(in crate::server) source_network: Option<&'a NpduAddress>,
    pub(in crate::server) route: &'a bacnet_network::response_route::ResponseRoute,
}

/// Send `apdu`: on the MS/TP reply channel when one waits for it and the
/// route allows, otherwise as a terminal response. Returns whether it was
/// handed off.
///
/// The reply-channel handoff is synchronous, in [`hand_off_reply`]; this
/// future holds only what the transport send needs (#1713). It is not an
/// `async fn`, which would hold each argument twice.
#[allow(
    clippy::manual_async_fn,
    reason = "an async fn would hold its moved arguments twice (#1713)"
)]
fn send_response<'a, T: TransportPort + 'static>(
    network: &'a NetworkLayer<T>,
    apdu: &'a [u8],
    target: ResponseTarget<'a>,
    reply_tx: Option<tokio::sync::oneshot::Sender<Bytes>>,
    log_errors: bool,
    pending: Option<PendingConfirmedRequest>,
) -> impl std::future::Future<Output = bool> + Send + 'a {
    async move {
        let sent = match hand_off_reply(network, apdu, target, reply_tx, log_errors, pending) {
            Ok(handed_off) => return handed_off,
            Err(pending) => BACnetServer::<T>::issue_terminal_response(
                network,
                apdu,
                target.source_mac,
                target.source_network,
                target.route,
                pending,
            ),
        }
        .await;
        if let Err(error) = &sent
            && log_errors
        {
            warn!(%error, "Failed to send response");
        }
        sent.is_ok()
    }
}

/// Hand `apdu` to the MS/TP reply channel `reply_tx`, unless the route needs
/// its direct response. `Ok` says whether the channel took it; `Err` gives
/// `pending` back for a terminal send, when there is no channel or the NPDU
/// failed to encode.
fn hand_off_reply<T: TransportPort + 'static>(
    network: &NetworkLayer<T>,
    apdu: &[u8],
    target: ResponseTarget<'_>,
    reply_tx: Option<tokio::sync::oneshot::Sender<Bytes>>,
    log_errors: bool,
    pending: Option<PendingConfirmedRequest>,
) -> Result<bool, Option<PendingConfirmedRequest>> {
    let ResponseTarget {
        source_mac,
        source_network,
        route,
    } = target;
    let Some(tx) = reply_tx.filter(|_| !route.requires_direct_response()) else {
        return Err(pending);
    };
    match network.encode_response_for_handoff(
        bacnet_network::layer::IssuedApdu {
            apdu,
            next_hop: source_mac,
            destination: source_network,
            expecting_reply: false,
            priority: NetworkPriority::Normal,
        },
        route,
    ) {
        Ok(npdu_buf) => {
            let handed_off = tx.send(npdu_buf.freeze()).is_ok();
            // Synchronous reply-channel handoff, not the serial worker's
            // later turnaround. A failed handoff releases too, but is not
            // reported as a successful reply.
            drop(pending);
            if !handed_off && log_errors {
                warn!("MS/TP reply receiver closed before response handoff");
            }
            Ok(handed_off)
        }
        Err(error) => {
            if log_errors {
                warn!(%error, "Failed to encode NPDU for MS/TP reply");
            }
            Err(pending)
        }
    }
}

#[cfg(test)]
#[path = "../alarm_summary_tests.rs"]
mod alarm_summary_tests;

#[cfg(test)]
#[path = "typed_error_reply_tests.rs"]
mod typed_error_reply_tests;

#[cfg(test)]
mod encoded_apdu_tests {
    use super::*;

    /// The one encoding a response now gets (#1713) is the encoder's own.
    #[test]
    fn encoded_apdu_is_the_encoder_output_for_every_reply_kind() {
        let replies = [
            Apdu::SimpleAck(SimpleAck {
                invoke_id: 7,
                service_choice: ConfirmedServiceChoice::WRITE_PROPERTY,
            }),
            Apdu::ComplexAck(ComplexAck {
                segmented: false,
                more_follows: false,
                invoke_id: 7,
                sequence_number: None,
                proposed_window_size: None,
                service_choice: ConfirmedServiceChoice::READ_PROPERTY,
                service_ack: Bytes::from(vec![0x5a; 1400]),
            }),
            bacnet_device_core::reply::error_apdu(
                7,
                ConfirmedServiceChoice::READ_PROPERTY,
                &Error::protocol(ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT),
            ),
            Apdu::Reject(RejectPdu {
                invoke_id: 7,
                reject_reason: RejectReason::UNRECOGNIZED_SERVICE,
            }),
            Apdu::Abort(AbortPdu {
                sent_by_server: true,
                invoke_id: 7,
                abort_reason: AbortReason::OUT_OF_RESOURCES,
            }),
        ];
        for reply in &replies {
            let mut expected = BytesMut::new();
            encode_apdu(&mut expected, reply).unwrap();
            assert_eq!(encoded_apdu(reply), expected, "{reply:?}");
        }
    }
}
