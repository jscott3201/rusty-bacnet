use super::super::audit_forwarder::ForwardBatch;
use super::*;
use bacnet_types::error::RangeError;

mod durable_receipt;
pub(super) use bacnet_objects::audit::ConfirmedAuditNotificationOutcome::{Duplicate, Stored};

/// Decode, authorize, and durably store one admitted confirmed Audit request.
pub(super) async fn receive_confirmed_audit_notification(
    db: &Arc<RwLock<ObjectDatabase>>,
    config: &ServerConfig,
    source_mac: &[u8],
    source_network: Option<&NpduAddress>,
    provenance: bacnet_transport::port::TransportProvenance,
    confirmed: &bacnet_encoding::apdu::ConfirmedRequest,
) -> Result<
    (
        bacnet_objects::audit::ConfirmedAuditNotificationOutcome,
        Option<ForwardBatch>,
    ),
    Error,
> {
    validate_payload_size(&CONFIRMED, &confirmed.service_request)?;
    let request = decode_request(&CONFIRMED, &confirmed.service_request)?;
    let sink = config.audit_notification_sink.ok_or_else(request_denied)?;
    let precheck_at = current_unix_millis()?;
    let receipt_identity =
        durable_receipt::completed_receipt(source_mac, source_network, confirmed, precheck_at)?;
    {
        let mut db = db.write().await;
        if handlers::has_completed_confirmed_audit_receipt(
            &mut db,
            sink,
            receipt_identity.key(),
            precheck_at,
        )? {
            return Ok((Duplicate, None));
        }
    }

    let context = AuditNotificationAuthorizationContext {
        source_mac: MacAddr::from_slice(source_mac),
        source_network: source_network.cloned(),
        provenance,
        invoke_id: confirmed.invoke_id,
        audit_log_sink: sink,
        request: request.clone(),
    };
    let allowed = match &config.policy {
        Some(policy) => {
            ask_policy(policy, context, |policy, context| {
                policy.authorize_audit_notification(context)
            })
            .await
        }
        None => false,
    };
    if !allowed {
        return Err(request_denied());
    }

    let receipt = bacnet_objects::audit::CompletedAuditReceipt::new(
        receipt_identity.key().to_vec(),
        current_unix_millis()?,
    )?;
    store_staged(
        db,
        crate::local_device::initiating_device(&config.device),
        sink,
        request.notifications.into(),
        Some(receipt),
        &confirmed.service_request,
    )
    .await
}

/// Answer `call`'s ConfirmedAuditNotification once it is stored, starting
/// the forwarding its commit allows; `None` for a retransmission already
/// stored, which draws no answer. Moved out of the general handler's body
/// (#2558).
pub(super) async fn confirmed_response<T: TransportPort + 'static>(
    call: &super::other_services::ServiceCall<'_, T>,
    provenance: bacnet_transport::port::TransportProvenance,
) -> Option<Apdu> {
    let super::other_services::ServiceCall {
        services,
        req,
        source_mac,
        source_network,
        invoke_id,
        service_choice,
        ..
    } = *call;
    let RequestServices {
        db,
        network,
        notification_transactions,
        device_bindings,
        config,
        ..
    } = &**services;
    let response = match receive_confirmed_audit_notification(
        db,
        config,
        source_mac,
        source_network.as_ref(),
        provenance,
        req,
    )
    .await
    {
        Ok((Stored, forward)) => {
            if let Some(forward) = forward {
                forward.start(
                    network,
                    notification_transactions,
                    device_bindings,
                    u32::from(config.device.max_apdu_length()),
                );
            }
            simple_ack(invoke_id, service_choice)
        }
        Ok((Duplicate, _)) => return None,
        Err(error) => bacnet_device_core::reply::error_apdu(invoke_id, service_choice, &error),
    };
    Some(response)
}

/// Store an authorized batch in `sink` with its commit staged, so the commit
/// runs while the database guard is dropped (#1270). The batch reaches
/// memory, and a confirmed one's acknowledgment goes out, only once the
/// commit is durable. Returns the outcome and the post-commit forwarding.
async fn store_staged(
    db: &Arc<RwLock<ObjectDatabase>>,
    device: ObjectIdentifier,
    sink: ObjectIdentifier,
    notifications: Arc<[bacnet_types::constructed::BACnetAuditNotification]>,
    receipt: Option<bacnet_objects::audit::CompletedAuditReceipt>,
    payload: &Bytes,
) -> Result<
    (
        bacnet_objects::audit::ConfirmedAuditNotificationOutcome,
        Option<ForwardBatch>,
    ),
    Error,
> {
    use bacnet_objects::audit::AuditBatchStage;
    let staging_db = db;
    loop {
        let staged = {
            let mut db = db.write().await;
            match handlers::stage_audit_notification(
                &mut db,
                device,
                sink,
                Arc::clone(&notifications),
                receipt.clone(),
            )? {
                AuditBatchStage::Done(outcome, changed) => {
                    let forward = ForwardBatch::after_commit(&db, sink, changed, payload.clone());
                    return Ok((outcome, forward));
                }
                AuditBatchStage::Busy(wait) => {
                    drop(db);
                    super::super::durable_writes::note_busy(staging_db);
                    let _ = tokio::time::timeout(super::super::durable_writes::BUSY_RECHECK, wait)
                        .await;
                    continue;
                }
                AuditBatchStage::Staged(staged) => staged,
                // Storage fails the log, which holds this unconfirmed batch
                // unstored. A server pass or a later batch stores it, and
                // the log owes its parent the forward, which the next
                // forward to start sends first (#3088). A confirmed
                // batch is never held; one a sink held anyway is refused,
                // never acknowledged unstored.
                AuditBatchStage::Held => {
                    if receipt.is_some() {
                        return Err(Error::protocol(
                            bacnet_types::enums::ErrorClass::DEVICE,
                            bacnet_types::enums::ErrorCode::OPERATIONAL_PROBLEM,
                        ));
                    }
                    return Ok((Stored, None));
                }
            }
        };
        super::super::durable_writes::saved(staged.saved()).await;
        let mut db = db.write().await;
        let (outcome, changed) = handlers::finish_audit_notification(&mut db, sink, staged)?;
        let forward = ForwardBatch::after_commit(&db, sink, changed, payload.clone());
        return Ok((outcome, forward));
    }
}

/// Decode, authorize, and durably store one unconfirmed Audit request.
///
/// The caller may start post-commit forwarding, but this unconfirmed service
/// never emits a response APDU, including when storage or forwarding fails.
pub(super) async fn receive_unconfirmed_audit_notification(
    db: &Arc<RwLock<ObjectDatabase>>,
    config: &ServerConfig,
    source_mac: &[u8],
    source_network: Option<&NpduAddress>,
    provenance: bacnet_transport::port::TransportProvenance,
    service_request: &Bytes,
) -> Result<Option<ForwardBatch>, Error> {
    validate_payload_size(&UNCONFIRMED, service_request)?;
    let request = decode_request(&UNCONFIRMED, service_request)?;
    let sink = config.audit_notification_sink.ok_or_else(request_denied)?;
    let context = UnconfirmedAuditNotificationAuthorizationContext {
        source_mac: MacAddr::from_slice(source_mac),
        source_network: source_network.cloned(),
        provenance,
        audit_log_sink: sink,
        request: request.clone(),
    };
    let allowed = match &config.policy {
        Some(policy) => {
            ask_policy(policy, context, |policy, context| {
                policy.authorize_unconfirmed_audit_notification(context)
            })
            .await
        }
        None => false,
    };
    if !allowed {
        return Err(request_denied());
    }
    let device = crate::local_device::initiating_device(&config.device);
    let (_, forward) = store_staged(
        db,
        device,
        sink,
        request.notifications.into(),
        None,
        service_request,
    )
    .await?;
    Ok(forward)
}

/// The labels of one audit notification service's size refusals: static
/// [`Error::Range`] forms, with the old text (#1833).
struct Limits {
    payload: &'static str,
    list: &'static str,
}

const CONFIRMED: Limits = Limits {
    payload: "ConfirmedAuditNotification payload exceeds {} bytes",
    list: "ConfirmedAuditNotification list exceeds {} items",
};

const UNCONFIRMED: Limits = Limits {
    payload: "UnconfirmedAuditNotification payload exceeds {} bytes",
    list: "UnconfirmedAuditNotification list exceeds {} items",
};

fn validate_payload_size(service: &Limits, service_request: &Bytes) -> Result<(), Error> {
    if service_request.len() > MAX_AUDIT_NOTIFICATION_BYTES {
        return Err(RangeError::new(service.payload)
            .with_value(MAX_AUDIT_NOTIFICATION_BYTES as u64)
            .into());
    }
    Ok(())
}

fn decode_request(
    service: &Limits,
    service_request: &Bytes,
) -> Result<bacnet_services::audit::AuditNotificationRequest, Error> {
    let request = bacnet_services::audit::AuditNotificationRequest::decode(service_request)
        .map_err(Error::into_request_reject)?;
    if request.notifications.len() > MAX_AUDIT_NOTIFICATIONS {
        return Err(RangeError::new(service.list)
            .with_value(MAX_AUDIT_NOTIFICATIONS as u64)
            .into());
    }
    Ok(request)
}

fn current_unix_millis() -> Result<u64, Error> {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::range("system time precedes Unix epoch"))?;
    u64::try_from(elapsed.as_millis())
        .map_err(|_| Error::range("system time exceeds Unix millisecond range"))
}

pub(in crate::server) fn fail_closed_authorize(authorize: impl FnOnce() -> bool) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(authorize)).unwrap_or(false)
}

/// Ask `policy` about `context` through `ask` on Tokio's blocking pool, as
/// [`ask_mutation_policy`] does for mutations
/// (#2032): the request task awaits the answer, so a policy that blocks holds
/// no runtime worker and `stop()` can still abort the request. A panic, or a
/// call that never reports back, denies. A policy that
/// [`decides_inline`](crate::ServerPolicy::decides_inline) is asked on the
/// request task instead, with no trip (#2049).
pub(in crate::server) async fn ask_policy<C: Send + 'static>(
    policy: &Arc<dyn crate::ServerPolicy>,
    context: C,
    ask: fn(&dyn crate::ServerPolicy, &C) -> bool,
) -> bool {
    if policy.decides_inline() {
        return fail_closed_authorize(|| ask(&**policy, &context));
    }
    let policy = Arc::clone(policy);
    tokio::task::spawn_blocking(move || fail_closed_authorize(|| ask(&*policy, &context)))
        .await
        .unwrap_or(false)
}

pub(super) fn request_denied() -> Error {
    Error::protocol(ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED)
}
