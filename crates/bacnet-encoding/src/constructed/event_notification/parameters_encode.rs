use super::*;
use crate::constructed::log_fields::{check_bit_string, encode_opaque};
use bacnet_types::error::EncodeError;

/// Encode a context-tagged `BACnetStatusFlags`: four defined bits, so four unused bits, with
/// `IN_ALARM` in the content octet's top bit.
fn encode_status_flags(buf: &mut BytesMut, tag: u8, flags: StatusFlags) {
    primitives::encode_ctx_bit_string(buf, tag, 4, &[flags.bits() << 4]);
}

/// Every form of [`NotificationParameters`], as a mask for
/// [`encode_notification_parameters_of`]: what
/// [`encode_notification_parameters`] encodes, [`NotificationParameters::Opaque`]
/// included.
pub const ALL_NOTIFICATION_FORMS: u32 = u32::MAX;

/// The mask for [`encode_notification_parameters_of`] that takes the forms
/// of `event_types`: one bit per form, at the form's context tag, which is
/// its event type's number. A number above 31 adds nothing: no form has
/// its own variant there. [`NotificationParameters::Opaque`] is only in
/// [`ALL_NOTIFICATION_FORMS`].
pub const fn notification_forms(event_types: &[EventType]) -> u32 {
    let mut forms = 0;
    let mut rest = event_types;
    while let [event_type, after @ ..] = rest {
        let number = event_type.to_raw();
        if number < u32::BITS {
            forms |= 1 << number;
        }
        rest = after;
    }
    forms
}

/// Whether the mask `forms` takes the form under context tag `tag`.
const fn takes(forms: u32, tag: u32) -> bool {
    forms & (1 << tag) != 0
}

/// The refusal of a form the mask leaves out. Each arm of [`encode_into`]
/// checks its own form first, against a constant, so the match stays
/// exhaustive and an arm the mask drops is dead code in that instantiation.
fn refused() -> Error {
    Error::encode("NotificationParameters form this sender doesn't encode")
}

/// Encode notification parameters into the buffer.
///
/// Each variant is wrapped in its own opening/closing tag pair
/// matching the variant's context tag number.
pub fn encode_notification_parameters(
    params: &NotificationParameters,
    buf: &mut BytesMut,
) -> Result<(), Error> {
    encode_notification_parameters_of::<ALL_NOTIFICATION_FORMS>(params, buf)
}

/// [`encode_notification_parameters`] for a sender that builds only the
/// forms the mask `FORMS` takes ([`notification_forms`]): any other form is
/// refused, with `buf` unchanged, and an image links none of their
/// encoders. The forms it takes encode as that function encodes them.
pub fn encode_notification_parameters_of<const FORMS: u32>(
    params: &NotificationParameters,
    buf: &mut BytesMut,
) -> Result<(), Error> {
    let mut encoded = BytesMut::new();
    encode_into::<FORMS>(params, &mut encoded)?;
    let complex = matches!(params, NotificationParameters::ComplexEventType { .. });
    if const { takes(FORMS, 6) } && complex {
        let (opening, content_start) =
            tags::decode_tag(&encoded, 0).map_err(Error::into_encode_refusal)?;
        if !opening.is_opening_tag(6) {
            return Err(Error::encode("ComplexEventType missing opening tag [6]"));
        }
        let (_, next) = tags::extract_context_value(&encoded, content_start, 6)
            .map_err(Error::into_encode_refusal)?;
        if next != encoded.len() {
            return Err(Error::encode(
                "ComplexEventType has trailing encoded fields",
            ));
        }
    } else {
        validate_tlv_sequence(&encoded, "NotificationParameters")
            .map_err(Error::into_encode_refusal)?;
    }
    buf.extend_from_slice(&encoded);
    Ok(())
}

fn encode_into<const FORMS: u32>(
    params: &NotificationParameters,
    buf: &mut BytesMut,
) -> Result<(), Error> {
    match params {
        NotificationParameters::ChangeOfBitstring {
            referenced_bitstring,
            status_flags,
        } => {
            if !const { takes(FORMS, 0) } {
                return Err(refused());
            }
            let (unused_bits, data) = referenced_bitstring;
            check_bit_string(
                *unused_bits,
                data,
                "ChangeOfBitstring referenced-bitstring has {} unused bits over {} octets",
            )?;
            tags::encode_opening_tag(buf, 0);
            primitives::encode_ctx_bit_string(buf, 0, *unused_bits, data);
            encode_status_flags(buf, 1, *status_flags);
            tags::encode_closing_tag(buf, 0);
        }
        NotificationParameters::ChangeOfState {
            new_state,
            status_flags,
        } => {
            if !const { takes(FORMS, 1) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 1);
            // [0] new-state: BACnetPropertyStates — wrapped in opening/closing [0]
            tags::encode_opening_tag(buf, 0);
            encode_property_states(buf, new_state)?;
            tags::encode_closing_tag(buf, 0);
            // [1] status-flags
            encode_status_flags(buf, 1, *status_flags);
            tags::encode_closing_tag(buf, 1);
        }
        NotificationParameters::ChangeOfValue {
            new_value,
            status_flags,
        } => {
            if !const { takes(FORMS, 2) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 2);
            // [0] new-value: CHOICE — wrapped in opening/closing [0]
            tags::encode_opening_tag(buf, 0);
            match new_value {
                ChangeOfValueChoice::ChangedBits { unused_bits, data } => {
                    check_bit_string(
                        *unused_bits,
                        data,
                        "ChangeOfValue changed-bits has {} unused bits over {} octets",
                    )?;
                    primitives::encode_ctx_bit_string(buf, 0, *unused_bits, data);
                }
                ChangeOfValueChoice::ChangedValue(v) => {
                    primitives::encode_ctx_real(buf, 1, *v);
                }
            }
            tags::encode_closing_tag(buf, 0);
            // [1] status-flags
            encode_status_flags(buf, 1, *status_flags);
            tags::encode_closing_tag(buf, 2);
        }
        NotificationParameters::CommandFailure {
            command_value,
            status_flags,
            feedback_value,
        } => {
            if !const { takes(FORMS, 3) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 3);
            // [0] command-value — abstract syntax, encoded as raw octet string
            tags::encode_opening_tag(buf, 0);
            buf.extend_from_slice(command_value);
            tags::encode_closing_tag(buf, 0);
            // [1] status-flags
            encode_status_flags(buf, 1, *status_flags);
            // [2] feedback-value — abstract syntax, encoded as raw
            tags::encode_opening_tag(buf, 2);
            buf.extend_from_slice(feedback_value);
            tags::encode_closing_tag(buf, 2);
            tags::encode_closing_tag(buf, 3);
        }
        NotificationParameters::FloatingLimit {
            reference_value,
            status_flags,
            setpoint_value,
            error_limit,
        } => {
            if !const { takes(FORMS, 4) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 4);
            primitives::encode_ctx_real(buf, 0, *reference_value);
            encode_status_flags(buf, 1, *status_flags);
            primitives::encode_ctx_real(buf, 2, *setpoint_value);
            primitives::encode_ctx_real(buf, 3, *error_limit);
            tags::encode_closing_tag(buf, 4);
        }
        NotificationParameters::OutOfRange {
            exceeding_value,
            status_flags,
            deadband,
            exceeded_limit,
        } => {
            if !const { takes(FORMS, 5) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 5);
            primitives::encode_ctx_real(buf, 0, *exceeding_value);
            encode_status_flags(buf, 1, *status_flags);
            primitives::encode_ctx_real(buf, 2, *deadband);
            primitives::encode_ctx_real(buf, 3, *exceeded_limit);
            tags::encode_closing_tag(buf, 5);
        }
        NotificationParameters::ComplexEventType { property_values } => {
            if !const { takes(FORMS, 6) } {
                return Err(refused());
            }
            if property_values.len() > MAX_FRAMED_ITEMS {
                return Err(
                    EncodeError::new("ComplexEventType exceeds {} property values")
                        .with_value(MAX_FRAMED_ITEMS as u32)
                        .into(),
                );
            }
            tags::encode_opening_tag(buf, 6);
            for property_value in property_values {
                if property_value
                    .priority
                    .is_some_and(|priority| !(1..=16).contains(&priority))
                {
                    return Err(Error::encode(
                        "ComplexEventType property priority must be in 1..=16",
                    ));
                }
                validate_tlv_sequence(&property_value.value, "ComplexEventType property value")
                    .map_err(Error::into_encode_refusal)?;
                encode_bacnet_property_value(property_value, buf)?;
            }
            tags::encode_closing_tag(buf, 6);
        }
        NotificationParameters::ChangeOfLifeSafety {
            new_state,
            new_mode,
            status_flags,
            operation_expected,
        } => {
            if !const { takes(FORMS, 8) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 8);
            primitives::encode_ctx_enumerated(buf, 0, new_state.to_raw());
            primitives::encode_ctx_enumerated(buf, 1, new_mode.to_raw());
            encode_status_flags(buf, 2, *status_flags);
            primitives::encode_ctx_enumerated(buf, 3, operation_expected.to_raw());
            tags::encode_closing_tag(buf, 8);
        }
        NotificationParameters::Extended {
            vendor_id,
            extended_event_type,
            parameters,
        } => {
            if !const { takes(FORMS, 9) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 9);
            primitives::encode_ctx_unsigned(buf, 0, *vendor_id as u64);
            primitives::encode_ctx_unsigned(buf, 1, *extended_event_type as u64);
            // [2] parameters — raw
            tags::encode_opening_tag(buf, 2);
            buf.extend_from_slice(parameters);
            tags::encode_closing_tag(buf, 2);
            tags::encode_closing_tag(buf, 9);
        }
        NotificationParameters::BufferReady {
            buffer_property,
            previous_notification,
            current_notification,
        } => {
            if !const { takes(FORMS, 10) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 10);
            // [0] buffer-property: BACnetDeviceObjectPropertyReference
            tags::encode_opening_tag(buf, 0);
            primitives::encode_ctx_object_id(buf, 0, &buffer_property.object_identifier);
            primitives::encode_ctx_unsigned(buf, 1, buffer_property.property_identifier as u64);
            if let Some(idx) = buffer_property.property_array_index {
                primitives::encode_ctx_unsigned(buf, 2, idx as u64);
            }
            if let Some(ref dev) = buffer_property.device_identifier {
                primitives::encode_ctx_object_id(buf, 3, dev);
            }
            tags::encode_closing_tag(buf, 0);
            // [1] previous-notification
            primitives::encode_ctx_unsigned(buf, 1, *previous_notification as u64);
            // [2] current-notification
            primitives::encode_ctx_unsigned(buf, 2, *current_notification as u64);
            tags::encode_closing_tag(buf, 10);
        }
        NotificationParameters::UnsignedRange {
            exceeding_value,
            status_flags,
            exceeded_limit,
        } => {
            if !const { takes(FORMS, 11) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 11);
            primitives::encode_ctx_unsigned(buf, 0, *exceeding_value);
            encode_status_flags(buf, 1, *status_flags);
            primitives::encode_ctx_unsigned(buf, 2, *exceeded_limit);
            tags::encode_closing_tag(buf, 11);
        }
        NotificationParameters::AccessEvent {
            access_event,
            status_flags,
            access_event_tag,
            access_event_time,
            access_credential,
            authentication_factor,
        } => {
            if !const { takes(FORMS, 13) } {
                return Err(refused());
            }
            if let Some(authentication_factor) = authentication_factor {
                structured::validate_authentication_factor(authentication_factor)
                    .map_err(Error::into_encode_refusal)?;
            }
            tags::encode_opening_tag(buf, 13);
            primitives::encode_ctx_enumerated(buf, 0, access_event.to_raw());
            encode_status_flags(buf, 1, *status_flags);
            primitives::encode_ctx_unsigned(buf, 2, *access_event_tag as u64);
            // [3] access-event-time: BACnetTimeStamp (DateTime)
            primitives::encode_timestamp(
                buf,
                3,
                &BACnetTimeStamp::DateTime {
                    date: access_event_time.0,
                    time: access_event_time.1,
                },
            )?;
            // [4] access-credential: BACnetDeviceObjectReference
            tags::encode_opening_tag(buf, 4);
            if let Some(ref dev) = access_credential.device_identifier {
                primitives::encode_ctx_object_id(buf, 0, dev);
            }
            primitives::encode_ctx_object_id(buf, 1, &access_credential.object_identifier);
            tags::encode_closing_tag(buf, 4);
            if let Some(authentication_factor) = authentication_factor {
                // [5] authentication-factor — raw, optional
                tags::encode_opening_tag(buf, 5);
                buf.extend_from_slice(authentication_factor);
                tags::encode_closing_tag(buf, 5);
            }
            tags::encode_closing_tag(buf, 13);
        }
        NotificationParameters::DoubleOutOfRange {
            exceeding_value,
            status_flags,
            deadband,
            exceeded_limit,
        } => {
            if !const { takes(FORMS, 14) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 14);
            primitives::encode_ctx_double(buf, 0, *exceeding_value);
            encode_status_flags(buf, 1, *status_flags);
            primitives::encode_ctx_double(buf, 2, *deadband);
            primitives::encode_ctx_double(buf, 3, *exceeded_limit);
            tags::encode_closing_tag(buf, 14);
        }
        NotificationParameters::SignedOutOfRange {
            exceeding_value,
            status_flags,
            deadband,
            exceeded_limit,
        } => {
            if !const { takes(FORMS, 15) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 15);
            primitives::encode_ctx_signed(buf, 0, *exceeding_value);
            encode_status_flags(buf, 1, *status_flags);
            primitives::encode_ctx_unsigned(buf, 2, *deadband);
            primitives::encode_ctx_signed(buf, 3, *exceeded_limit);
            tags::encode_closing_tag(buf, 15);
        }
        NotificationParameters::UnsignedOutOfRange {
            exceeding_value,
            status_flags,
            deadband,
            exceeded_limit,
        } => {
            if !const { takes(FORMS, 16) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 16);
            primitives::encode_ctx_unsigned(buf, 0, *exceeding_value);
            encode_status_flags(buf, 1, *status_flags);
            primitives::encode_ctx_unsigned(buf, 2, *deadband);
            primitives::encode_ctx_unsigned(buf, 3, *exceeded_limit);
            tags::encode_closing_tag(buf, 16);
        }
        NotificationParameters::ChangeOfCharacterstring {
            changed_value,
            status_flags,
            alarm_value,
        } => {
            if !const { takes(FORMS, 17) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 17);
            primitives::encode_ctx_character_string(buf, 0, changed_value)?;
            encode_status_flags(buf, 1, *status_flags);
            primitives::encode_ctx_character_string(buf, 2, alarm_value)?;
            tags::encode_closing_tag(buf, 17);
        }
        NotificationParameters::ChangeOfStatusFlags {
            present_value,
            referenced_flags,
        } => {
            if !const { takes(FORMS, 18) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 18);
            if let Some(present_value) = present_value {
                // [0] present-value — abstract syntax, raw, optional
                tags::encode_opening_tag(buf, 0);
                buf.extend_from_slice(present_value);
                tags::encode_closing_tag(buf, 0);
            }
            // [1] referenced-flags
            encode_status_flags(buf, 1, *referenced_flags);
            tags::encode_closing_tag(buf, 18);
        }
        NotificationParameters::ChangeOfReliability {
            reliability,
            status_flags,
            property_values,
        } => {
            if !const { takes(FORMS, 19) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 19);
            primitives::encode_ctx_enumerated(buf, 0, reliability.to_raw());
            encode_status_flags(buf, 1, *status_flags);
            // [2] property-values — abstract syntax, raw
            tags::encode_opening_tag(buf, 2);
            buf.extend_from_slice(property_values);
            tags::encode_closing_tag(buf, 2);
            tags::encode_closing_tag(buf, 19);
        }
        NotificationParameters::ChangeOfDiscreteValue {
            new_value,
            status_flags,
        } => {
            if !const { takes(FORMS, 21) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 21);
            // [0] new-value — abstract syntax, raw
            tags::encode_opening_tag(buf, 0);
            buf.extend_from_slice(new_value);
            tags::encode_closing_tag(buf, 0);
            // [1] status-flags
            encode_status_flags(buf, 1, *status_flags);
            tags::encode_closing_tag(buf, 21);
        }
        NotificationParameters::ChangeOfTimer {
            new_state,
            status_flags,
            update_time,
            last_state_change,
            initial_timeout,
            expiration_time,
        } => {
            if !const { takes(FORMS, 22) } {
                return Err(refused());
            }
            tags::encode_opening_tag(buf, 22);
            primitives::encode_ctx_enumerated(buf, 0, new_state.to_raw());
            encode_status_flags(buf, 1, *status_flags);
            // [2] update-time: BACnetDateTime
            tags::encode_opening_tag(buf, 2);
            primitives::encode_app_date(buf, &update_time.0);
            primitives::encode_app_time(buf, &update_time.1);
            tags::encode_closing_tag(buf, 2);
            if let Some(last_state_change) = last_state_change {
                primitives::encode_ctx_enumerated(buf, 3, last_state_change.to_raw());
            }
            if let Some(initial_timeout) = initial_timeout {
                primitives::encode_ctx_unsigned(buf, 4, *initial_timeout as u64);
            }
            if let Some(expiration_time) = expiration_time {
                tags::encode_opening_tag(buf, 5);
                primitives::encode_app_date(buf, &expiration_time.0);
                primitives::encode_app_time(buf, &expiration_time.1);
                tags::encode_closing_tag(buf, 5);
            }
            tags::encode_closing_tag(buf, 22);
        }
        // Only under a tag the decoder keeps opaque: any other would decode
        // as its own variant, or not at all, so it couldn't round-trip.
        NotificationParameters::Opaque(opaque) => {
            if const { FORMS != ALL_NOTIFICATION_FORMS } {
                return Err(refused());
            }
            encode_opaque(buf, opaque, is_opaque_tag, "NotificationParameters")?;
        }
    }
    Ok(())
}
