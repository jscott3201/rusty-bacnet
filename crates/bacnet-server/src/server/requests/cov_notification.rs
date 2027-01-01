//! A ConfirmedCOVNotification or ConfirmedCOVNotificationMultiple that
//! reached the server (#3029).
//!
//! On a node, ingress hands a confirmed COV notification of either form to
//! the client's seat, whose client answers it. With no client attached it
//! comes here, as any request does. A server whose Device lists the
//! client's services ([`DeviceExecution::Node`](crate::device_view::DeviceExecution::Node))
//! answers it as a client with its default policy would: a notification
//! that decodes is acknowledged, counted and dropped, and one that doesn't
//! draws the Reject a client gives it. Any other server doesn't execute the
//! service, and rejects it as one it doesn't recognize.
use super::other_services::ServiceCall;
use super::*;
use bacnet_types::enums::RejectReason;

/// Answer `call`'s confirmed COV notification, of either form.
///
/// Out of line: the arm is rare, and its code stays out of the general
/// handler that every other service but ReadProperty runs through.
#[inline(never)]
pub(super) fn response<T: TransportPort + 'static>(call: &ServiceCall<'_, T>) -> Apdu {
    let ServiceCall {
        services,
        req,
        invoke_id,
        service_choice,
        ..
    } = *call;
    if !services.execution.lists_client_services() {
        debug!(
            service = service_choice.to_raw(),
            "Unsupported confirmed service"
        );
        return bacnet_device_core::reply::unrecognized_service(invoke_id);
    }
    let multiple = service_choice == ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION_MULTIPLE;
    match decode_fault(multiple, &req.service_request) {
        None => {
            if let Some(seats) = &services.client_copies {
                seats.unclaimed_cov_notification();
            }
            debug!(
                invoke_id,
                multiple, "Acknowledged a confirmed COV notification no client took"
            );
            simple_ack(invoke_id, service_choice)
        }
        Some((error, reject_reason)) => {
            warn_throttled!(
                services.warnings.decode,
                %error,
                multiple,
                "Failed to decode a confirmed COV notification"
            );
            Apdu::Reject(RejectPdu {
                invoke_id,
                reject_reason,
            })
        }
    }
}

/// Why `data` doesn't decode as a COV notification's parameters, one
/// object's or (`multiple`) several's, and the Reject reason a client
/// answers it with: the reason the one-object decoder names, and for the
/// several-object form the error's own, or INVALID_DATA_ENCODING when it
/// names none.
fn decode_fault(multiple: bool, data: &[u8]) -> Option<(Error, RejectReason)> {
    if multiple {
        let error = CovNotificationMultipleRequest::decode(data).err()?;
        let reason = error
            .reject_reason()
            .unwrap_or(RejectReason::INVALID_DATA_ENCODING);
        Some((error, reason))
    } else {
        let error = bacnet_services::cov::CovNotificationRequest::decode_detailed(data).err()?;
        let reason = error.reject_reason();
        Some((error.into_error(), reason))
    }
}
