use crate::port::DataAttribute;
use crate::sc_frame::{BROADCAST_VMAC, ScFunction, ScMessage, ScOption, encode_sc_message};
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::{Error, Refusal};
use bacnet_types::sync::MutexExt;
use bytes::{Bytes, BytesMut};
use tracing::warn;

use std::sync::{Mutex, OnceLock};

use super::WebSocketPort;
use super::diagnostic_throttle::DiagnosticThrottle;
use super::rejection::{RejectionBudget, RejectionExpired};

const MAX_SC_DATA_ATTRIBUTES: usize = 64;
const SECURE_PATH_OPTION_TYPE: u8 = 1;

/// Owner-local throttle for Must-Understand diagnostics only.
///
/// Process-shared because the rejection gates are `pub(super)` pure-logging
/// call sites without per-transport state; NAK/silence decisions are
/// unchanged. At most one diagnostic per second process-wide for this
/// category; bursts count as suppressed for the next summary.
fn mu_diag() -> &'static Mutex<DiagnosticThrottle> {
    static MU_DIAG: OnceLock<Mutex<DiagnosticThrottle>> = OnceLock::new();
    MU_DIAG.get_or_init(|| Mutex::new(DiagnosticThrottle::new()))
}

/// Emits one throttled diagnostic via `log(suppressed)`, counting the event
/// as suppressed when the window budget is exhausted. Lock failure fails
/// open (still logs) so diagnostics never go fully silent.
fn emit_mu_diagnostic(log: impl FnOnce(u64)) {
    let mut guard = mu_diag().locked();
    if guard.should_emit_now() {
        let suppressed = guard.take_suppressed();
        drop(guard);
        log(suppressed);
    }
}

pub(super) fn from_data_options(msg: &ScMessage) -> Vec<DataAttribute> {
    msg.data_options
        .iter()
        .map(|option| DataAttribute {
            option_type: option.option_type(),
            must_understand: option.must_understand(),
            data: option.data().to_vec(),
        })
        .collect()
}

pub(super) fn unsupported_must_understand_destination_option(msg: &ScMessage) -> Option<&ScOption> {
    if msg.function != ScFunction::EncapsulatedNpdu {
        return None;
    }

    msg.dest_options
        .iter()
        .find(|option| option.must_understand())
}

pub(super) async fn reject_unsupported_must_understand_destination_option<W: WebSocketPort>(
    msg: &ScMessage,
    error_header_marker: Option<u8>,
    ws: &W,
    budget: RejectionBudget,
) -> Result<bool, RejectionExpired> {
    let Some(option) = unsupported_must_understand_destination_option(msg) else {
        return Ok(false);
    };

    let Some(marker) = error_header_marker else {
        let option_type = option.option_type();
        emit_mu_diagnostic(|suppressed| {
            if suppressed > 0 {
                warn!(
                    option_type,
                    "BACnet/SC failed to recover unsupported Destination Option marker (suppressed {suppressed} similar diagnostics)"
                );
            } else {
                warn!(
                    option_type,
                    "BACnet/SC failed to recover unsupported Destination Option marker"
                );
            }
        });
        return Ok(true);
    };
    {
        let option_type = option.option_type();
        emit_mu_diagnostic(|suppressed| {
            if suppressed > 0 {
                warn!(
                    option_type,
                    marker,
                    "BACnet/SC unsupported Must Understand Destination Option (suppressed {suppressed} similar diagnostics)"
                );
            } else {
                warn!(
                    option_type,
                    marker, "BACnet/SC unsupported Must Understand Destination Option"
                );
            }
        });
    }

    if msg.destination_vmac != Some(BROADCAST_VMAC) {
        let nak = build_bvlc_result_nak(
            msg.message_id,
            msg.function,
            marker,
            msg.originating_vmac,
            ErrorClass::COMMUNICATION,
            ErrorCode::HEADER_NOT_UNDERSTOOD,
        );
        let mut nak_buf = BytesMut::new();
        encode_sc_message(&mut nak_buf, &nak);
        if let Err(e) = budget.send(ws, nak_buf.freeze()).await? {
            warn!("BACnet/SC destination option NAK send error: {}", e);
        }
    }

    Ok(true)
}

pub(super) fn build_bvlc_result_nak(
    message_id: u16,
    result_for: ScFunction,
    error_header_marker: u8,
    destination_vmac: Option<crate::sc_frame::Vmac>,
    error_class: ErrorClass,
    error_code: ErrorCode,
) -> ScMessage {
    let error_class = error_class.to_raw().to_be_bytes();
    let error_code = error_code.to_raw().to_be_bytes();
    ScMessage {
        function: ScFunction::Result,
        message_id,
        originating_vmac: None,
        destination_vmac,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from(vec![
            result_for.to_raw(),
            0x01, // NAK
            error_header_marker,
            error_class[0],
            error_class[1],
            error_code[0],
            error_code[1],
        ]),
    }
}

pub(super) fn to_data_options(data_attributes: &[DataAttribute]) -> Result<Vec<ScOption>, Error> {
    if data_attributes.len() > MAX_SC_DATA_ATTRIBUTES {
        return Err(Error::InvalidArgument(
            Refusal::new("BACnet/SC Data Options exceed {} attributes")
                .with_value(MAX_SC_DATA_ATTRIBUTES as u64),
        ));
    }

    for attribute in data_attributes {
        if !(1..=31).contains(&attribute.option_type) {
            return Err(Error::InvalidArgument(
                Refusal::new("BACnet/SC Data Option type must be 1..31, got {}")
                    .with_value(attribute.option_type.into()),
            ));
        }
        if attribute.option_type == SECURE_PATH_OPTION_TYPE && !attribute.must_understand {
            return Err(Error::invalid_argument(
                "BACnet/SC Secure Path Data Option must set Must Understand",
            ));
        }
        if attribute.option_type == SECURE_PATH_OPTION_TYPE && !attribute.data.is_empty() {
            return Err(Error::invalid_argument(
                "BACnet/SC Secure Path Data Option must not contain Header Data",
            ));
        }
        if attribute.data.len() > u16::MAX as usize {
            return Err(Error::InvalidArgument(
                Refusal::new("BACnet/SC Data Option type {} payload length {} exceeds 65535")
                    .with_values(attribute.option_type.into(), attribute.data.len() as u64),
            ));
        }
    }

    // The checks above name the attribute and its numbers; the constructor
    // is what keeps an option the wire cannot carry from existing.
    data_attributes
        .iter()
        .map(|attribute| {
            ScOption::new(
                attribute.option_type,
                attribute.must_understand,
                attribute.data.clone(),
            )
        })
        .collect()
}
