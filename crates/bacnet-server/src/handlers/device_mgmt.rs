use super::*;
use bacnet_services::device_mgmt::MAX_PASSWORD_CHARS;

/// Why a request's password was refused. Both are answered SECURITY /
/// PASSWORD_FAILURE, so a requester can't tell them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PasswordRefusal {
    /// Wrong, or missing where one is configured.
    Wrong,
    /// Refused by the server's password throttle without being compared
    /// (#2915).
    Throttled,
}

/// The password check with no throttle, for tests: `supplied` must be
/// `configured`, compared by [`password_matches`]; no configured password
/// admits any. The server always checks through its throttle.
#[cfg(test)]
pub(crate) fn unthrottled(
    configured: Option<&str>,
    supplied: Option<&str>,
) -> Result<(), PasswordRefusal> {
    match (configured, supplied) {
        (None, _) => Ok(()),
        (Some(expected), Some(supplied)) if password_matches(supplied, expected) => Ok(()),
        _ => Err(PasswordRefusal::Wrong),
    }
}

/// The error any refused password is answered with.
fn password_failure() -> Error {
    Error::protocol(ErrorClass::SECURITY, ErrorCode::PASSWORD_FAILURE)
}

/// Room for the longest password either service carries: at most
/// [`MAX_PASSWORD_CHARS`] characters, each at most four octets of UTF-8.
const PASSWORD_ROOM: usize = MAX_PASSWORD_CHARS * 4;

/// Whether `supplied` is `expected`, compared with `subtle`.
///
/// subtle's slice comparison returns early when the two lengths differ, so
/// comparing the passwords directly would let a requester time the
/// configured password's length. Both are copied into zeroed buffers of the
/// same fixed size instead, the whole buffers are compared, and the length
/// comparison is folded into the result with a constant-time AND. Neither
/// the work done nor its duration depends on where the two first differ.
/// The copies cost time in proportion to each password's length, but the
/// configured one's cost is the same for every guess, so a guess learns
/// nothing from it.
///
/// A password past the room is never equal; neither the decoder nor the
/// server's configuration lets one through.
pub(crate) fn password_matches(supplied: &str, expected: &str) -> bool {
    use subtle::ConstantTimeEq;
    let (Some(supplied_room), Some(expected_room)) = (padded(supplied), padded(expected)) else {
        return false;
    };
    let same_length = (supplied.len() as u64).ct_eq(&(expected.len() as u64));
    bool::from(supplied_room.ct_eq(&expected_room) & same_length)
}

/// `password`'s octets at the start of a zeroed buffer of [`PASSWORD_ROOM`]
/// octets, or `None` when they don't fit.
fn padded(password: &str) -> Option<[u8; PASSWORD_ROOM]> {
    let octets = password.as_bytes();
    let mut room = [0; PASSWORD_ROOM];
    room.get_mut(..octets.len())?.copy_from_slice(octets);
    Some(room)
}

/// Where a decoded DeviceCommunicationControl request's enable-disable
/// member starts: after the optional time-duration `[0]`, header and
/// contents as the request carried them.
fn enable_disable_at(service_data: &[u8]) -> usize {
    match bacnet_encoding::tags::decode_tag(service_data, 0) {
        Ok((tag, contents)) if tag.is_context(0) => contents + tag.length as usize,
        _ => 0,
    }
}

pub(crate) struct DccFailure {
    pub error: Error,
    pub outcome: crate::server::dcc_outcomes::DccOutcome,
    pub metadata: crate::server::dcc_outcomes::DccMetadata,
}

/// Decode a DeviceCommunicationControl request and check its mode, then the
/// local policy that refuses it whatever its password (`DenyAll`, or
/// `source_refused` by the exact-source restriction), then its password with
/// `check_password`, then the deprecated DISABLE (#2938). Returns the state
/// to commit and the duration in minutes. Nothing is stored here:
/// `dcc_timer::replace` commits the result.
pub(crate) fn validate_dcc(
    service_data: &[u8],
    policy: crate::server::DccPolicy,
    source_refused: bool,
    check_password: impl FnOnce(Option<&str>) -> Result<(), PasswordRefusal>,
) -> Result<(crate::server::DccState, Option<u16>), DccFailure> {
    use crate::server::dcc_outcomes::{DccMetadata, DccOutcome};
    let request =
        DeviceCommunicationControlRequest::decode(service_data).map_err(|error| DccFailure {
            error: error.into_request_reject(),
            outcome: DccOutcome::Malformed,
            metadata: DccMetadata::default(),
        })?;
    let metadata = DccMetadata {
        mode: Some(request.enable_disable.to_raw()),
        duration: request.time_duration,
    };
    let failure = |error, outcome| DccFailure {
        error,
        outcome,
        metadata,
    };
    // `None` is the deprecated DISABLE, refused once the password is
    // checked.
    let state = if request.enable_disable == EnableDisable::ENABLE {
        Some(crate::server::DccState::Enable)
    } else if request.enable_disable == EnableDisable::DISABLE {
        None
    } else if request.enable_disable == EnableDisable::DISABLE_INITIATION {
        Some(crate::server::DccState::DisableInitiation)
    } else {
        // A mode the service doesn't define: the peer's data, refused as
        // out of range (#1833). It goes out as the Error PDU any refusal of
        // a running service does, not a Reject.
        return Err(failure(
            bacnet_types::error::DecodeError::new(
                bacnet_types::error::DecodingKind::OutOfRange,
                enable_disable_at(service_data),
                "unknown EnableDisable value",
            )
            .into(),
            DccOutcome::Malformed,
        ));
    };
    // Local policy that refuses the request whatever its password goes
    // first (#2938): the password is never compared, so the throttle is
    // neither consulted nor charged, and a refused host learns nothing
    // about the password from the answer.
    if policy == crate::server::DccPolicy::DenyAll || source_refused {
        return Err(failure(
            Error::protocol(ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED),
            DccOutcome::PolicyDenied,
        ));
    }
    check_password(request.password.as_deref()).map_err(|refusal| {
        let outcome = match refusal {
            PasswordRefusal::Wrong => DccOutcome::PasswordFailure,
            PasswordRefusal::Throttled => DccOutcome::Throttled,
        };
        failure(password_failure(), outcome)
    })?;
    // ASHRAE 135-2020 Clause 16.1: reject deprecated DISABLE after password
    // validation, without changing state or the caller's timer. No
    // DccPolicy admits it, so DccState has no DISABLE.
    let Some(state) = state else {
        return Err(failure(
            Error::protocol(ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED),
            DccOutcome::DeprecatedDenied,
        ));
    };
    Ok((state, request.time_duration))
}

/// Handle a ReinitializeDevice request with an unthrottled password check,
/// for tests: decode it, check the password, and return the requested
/// state. A state Clause 16.4 does not define is refused, after the
/// password check, with SERVICES / SERVICE_REQUEST_DENIED.
#[cfg(test)]
pub(crate) fn handle_reinitialize_device(
    service_data: &[u8],
    reinit_password: &Option<String>,
) -> Result<bacnet_types::enums::ReinitializedState, Error> {
    reinitialize_state(service_data, false, |supplied| {
        unthrottled(reinit_password.as_deref(), supplied)
    })
}

/// Decode a ReinitializeDevice request, check its password with
/// `check_password`, which the server runs through its throttle, and
/// return the requested state. A request the server refuses whatever its
/// password (`refused`: it has no handler) is refused with SERVICES /
/// SERVICE_REQUEST_DENIED before the password is compared (#2938). A state
/// Clause 16.4 does not define is refused the same way, after the password
/// check.
pub(crate) fn reinitialize_state(
    service_data: &[u8],
    refused: bool,
    check_password: impl FnOnce(Option<&str>) -> Result<(), PasswordRefusal>,
) -> Result<bacnet_types::enums::ReinitializedState, Error> {
    use bacnet_types::enums::ReinitializedState;

    let request =
        ReinitializeDeviceRequest::decode(service_data).map_err(Error::into_request_reject)?;
    // Never compared, so nothing is spent from the throttle and the answer
    // says nothing about the password.
    if refused {
        return Err(Error::protocol(
            ErrorClass::SERVICES,
            ErrorCode::SERVICE_REQUEST_DENIED,
        ));
    }
    check_password(request.password.as_deref()).map_err(|_| password_failure())?;
    // ACTIVATE_CHANGES (7) is the highest state Clause 16.4 defines.
    if request.reinitialized_state.to_raw() > ReinitializedState::ACTIVATE_CHANGES.to_raw() {
        return Err(Error::protocol(
            ErrorClass::SERVICES,
            ErrorCode::SERVICE_REQUEST_DENIED,
        ));
    }
    Ok(request.reinitialized_state)
}

#[cfg(test)]
#[path = "device_mgmt_tests.rs"]
mod tests;
