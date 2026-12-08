//! ConfirmedEventNotification / UnconfirmedEventNotification request
//! parameters (Clauses 13.8 and 13.9) and their event values, the
//! NotificationParameters choice of Clause 21.
//!
//! An Event Log record carries the same request parameters as its
//! notification datum (Clause 12.27.13), so the record codec reuses these
//! functions.

use bacnet_types::constructed::{
    BACnetDeviceObjectPropertyReference, BACnetDeviceObjectReference, BACnetPropertyStates,
    ChangeOfValueChoice, EventNotificationRequest, NotificationParameters, OpaqueChoice,
};
use bacnet_types::enums::{
    AccessEvent, EventState, EventType, LifeSafetyMode, LifeSafetyOperation, LifeSafetyState,
    NotifyType, Reliability, TimerState, TimerTransition,
};
use bacnet_types::error::{DecodeError, DecodingKind, Error};
use bacnet_types::primitives::{BACnetTimeStamp, Date, ObjectIdentifier, StatusFlags, Time};
use bytes::BytesMut;

use super::tagged::{misplaced, misplaced_tag, unclosed_kind};
use super::{
    MAX_FRAMED_ITEMS, decode_bacnet_property_value_in_list, encode_bacnet_property_value,
    validate_tlv_sequence,
};
use crate::{primitives, tags};
use decode_helpers::{
    decode_context, decode_context_bool, decode_context_enum, decode_context_u32,
};
use property_states::{
    decode_device_obj_prop_ref, decode_property_states, encode_property_states, extract_raw_context,
};

mod decode_changes;
mod decode_helpers;
mod decode_ranges;
mod decode_timer;
mod parameters_decode;
#[cfg(test)]
mod parameters_decode_base;
#[cfg(test)]
mod parameters_decode_differential;
mod parameters_encode;
mod property_states;
#[cfg(test)]
mod raw_context_tests;
mod structured;
mod tolerant;

/// Whether a NotificationParameters alternative under `tag` is kept as
/// [`NotificationParameters::Opaque`], primitive or constructed: a tag the
/// 2020 production gives no alternative, 7 (deprecated), 12 (reserved for a
/// later addendum) or 23 and up (a later revision's), short of 255, which no
/// tag may use. Tag 20 isn't one: it pairs with the event type that reports
/// no values, so a choice under it is refused. Every other tag has its own
/// variant.
fn is_opaque_tag(tag: u8) -> bool {
    matches!(tag, 7 | 12 | 23..=254)
}

pub use parameters_decode::decode_notification_parameters;
pub use parameters_encode::{
    ALL_NOTIFICATION_FORMS, encode_notification_parameters, encode_notification_parameters_of,
    notification_forms,
};
pub use tolerant::decode_event_notification_tolerant;

/// Append the encoded request parameters to `buf`; `buf` is unchanged if validation fails.
pub fn encode_event_notification(
    request: &EventNotificationRequest,
    buf: &mut BytesMut,
) -> Result<(), Error> {
    encode_event_notification_of::<ALL_NOTIFICATION_FORMS>(request, buf)
}

/// [`encode_event_notification`] for a sender whose event values take
/// only the forms the mask `FORMS` takes
/// ([`encode_notification_parameters_of`]): a request carrying another form
/// is refused, with `buf` unchanged.
pub fn encode_event_notification_of<const FORMS: u32>(
    request: &EventNotificationRequest,
    buf: &mut BytesMut,
) -> Result<(), Error> {
    let mut encoded = BytesMut::new();
    encode_into::<FORMS>(request, &mut encoded)?;
    validate_tlv_sequence(&encoded, "EventNotification").map_err(Error::into_encode_refusal)?;
    buf.extend_from_slice(&encoded);
    Ok(())
}

fn encode_into<const FORMS: u32>(
    request: &EventNotificationRequest,
    buf: &mut BytesMut,
) -> Result<(), Error> {
    // [0] processIdentifier
    primitives::encode_ctx_unsigned(buf, 0, request.process_identifier as u64);
    // [1] initiatingDeviceIdentifier
    primitives::encode_ctx_object_id(buf, 1, &request.initiating_device_identifier);
    // [2] eventObjectIdentifier
    primitives::encode_ctx_object_id(buf, 2, &request.event_object_identifier);
    // [3] timeStamp
    primitives::encode_timestamp(buf, 3, &request.timestamp)?;
    // [4] notificationClass
    primitives::encode_ctx_unsigned(buf, 4, request.notification_class as u64);
    // [5] priority
    primitives::encode_ctx_unsigned(buf, 5, request.priority as u64);
    // [6] eventType
    primitives::encode_ctx_enumerated(buf, 6, request.event_type.to_raw());
    // [7] messageText (optional)
    if let Some(ref text) = request.message_text {
        primitives::encode_ctx_character_string(buf, 7, text)?;
    }
    // [8] notifyType
    primitives::encode_ctx_enumerated(buf, 8, request.notify_type.to_raw());
    // [9] ackRequired (only for ALARM/EVENT)
    if request.notify_type != NotifyType::ACK_NOTIFICATION {
        primitives::encode_ctx_boolean(buf, 9, request.ack_required);
    }
    // [10] fromState (only for ALARM/EVENT)
    if request.notify_type != NotifyType::ACK_NOTIFICATION {
        primitives::encode_ctx_enumerated(buf, 10, request.from_state.to_raw());
    }
    // [11] toState
    primitives::encode_ctx_enumerated(buf, 11, request.to_state.to_raw());
    // [12] eventValues — optional
    if request.notify_type != NotifyType::ACK_NOTIFICATION
        && let Some(ref params) = request.event_values
    {
        tags::encode_opening_tag(buf, 12);
        encode_notification_parameters_of::<FORMS>(params, buf)?;
        tags::encode_closing_tag(buf, 12);
    }
    Ok(())
}

/// Decode request parameters from `data`; errors on missing, malformed or truncated fields.
pub fn decode_event_notification(data: &[u8]) -> Result<EventNotificationRequest, Error> {
    validate_tlv_sequence(data, "EventNotification")?;
    // [0] processIdentifier
    let (process_identifier, mut offset) =
        decode_context_u32(data, 0, 0, "EventNotification processIdentifier")?;

    // [1] initiatingDeviceIdentifier
    let (content, new_offset) = decode_context(
        data,
        offset,
        1,
        "EventNotification initiatingDeviceIdentifier",
    )?;
    let initiating_device_identifier = ObjectIdentifier::decode(content)?;
    offset = new_offset;

    // [2] eventObjectIdentifier
    let (content, new_offset) =
        decode_context(data, offset, 2, "EventNotification eventObjectIdentifier")?;
    let event_object_identifier = ObjectIdentifier::decode(content)?;
    offset = new_offset;

    // [3] timeStamp
    let (timestamp, new_offset) = primitives::decode_timestamp(data, offset, 3)?;
    offset = new_offset;

    // [4] notificationClass
    let (notification_class, new_offset) =
        decode_context_u32(data, offset, 4, "EventNotification notificationClass")?;
    offset = new_offset;

    // [5] priority
    let priority_offset = offset;
    let (content, new_offset) = decode_context(data, offset, 5, "EventNotification priority")?;
    let priority = primitives::decode_unsigned(content)?;
    let priority = u8::try_from(priority).map_err(|_| {
        Error::out_of_range(priority_offset, "EventNotification priority exceeds u8")
    })?;
    offset = new_offset;

    // [6] eventType
    let (event_type, new_offset) = decode_context_enum(
        data,
        offset,
        6,
        "EventNotification eventType",
        EventType::from_raw,
    )?;
    offset = new_offset;

    // [7] messageText (optional)
    let mut message_text = None;
    if offset < data.len() {
        let (peek, _) = tags::decode_tag(data, offset)?;
        if peek.is_context(7) {
            let (content, new_offset) =
                decode_context(data, offset, 7, "EventNotification messageText")?;
            message_text = Some(primitives::decode_character_string(content)?);
            offset = new_offset;
        }
    }

    // [8] notifyType
    let (notify_type, new_offset) = decode_context_enum(
        data,
        offset,
        8,
        "EventNotification notifyType",
        NotifyType::from_raw,
    )?;
    offset = new_offset;

    // [9] ackRequired, [10] fromState and [12] eventValues describe an
    // ALARM or EVENT transition, and an ACK_NOTIFICATION leaves all three
    // out (Clauses 13.8.1.1.10, .11 and .13; Clause 13.9 has the same
    // parameters). The encoder drops them for one, so a decoder that read
    // them there would hand back values that can't survive a re-encode
    // (#2247): such a request is refused, with the stray tag where To State
    // [11] is due or with eventValues as octets past the request's end.
    let transition = notify_type != NotifyType::ACK_NOTIFICATION;

    // [9] ackRequired (ALARM/EVENT only; read as false when left out)
    let mut ack_required = false;
    if transition && offset < data.len() {
        let (peek, _) = tags::decode_tag(data, offset)?;
        if peek.is_context(9) {
            (ack_required, offset) =
                decode_context_bool(data, offset, 9, "EventNotification ackRequired")?;
        }
    }

    // [10] fromState (required for ALARM/EVENT)
    let mut from_state = EventState::NORMAL;
    if transition {
        if offset >= data.len() {
            return Err(Error::missing(
                offset,
                "EventNotification missing fromState",
            ));
        }
        let (peek, _) = tags::decode_tag(data, offset)?;
        if !peek.is_context(10) {
            return Err(misplaced_tag(
                data,
                &peek,
                Some(10),
                offset,
                "EventNotification expected fromState",
            ));
        }
        (from_state, offset) = decode_context_enum(
            data,
            offset,
            10,
            "EventNotification fromState",
            EventState::from_raw,
        )?;
    }

    // [11] toState
    let (to_state, new_offset) = decode_context_enum(
        data,
        offset,
        11,
        "EventNotification toState",
        EventState::from_raw,
    )?;
    offset = new_offset;

    // An ACK_NOTIFICATION ends at To State.
    if !transition && offset < data.len() {
        return Err(Error::trailing(
            offset,
            "EventNotification ACK_NOTIFICATION has octets after toState",
        ));
    }

    // [12] eventValues — optional
    let mut event_values = None;
    if offset < data.len() {
        let (opening, inner_start) = tags::decode_tag(data, offset)?;
        if !opening.is_opening_tag(12) {
            return Err(misplaced_tag(
                data,
                &opening,
                Some(12),
                offset,
                "EventNotification expected opening tag 12 for eventValues",
            ));
        }
        let closing_offset = data
            .len()
            .checked_sub(1)
            .ok_or_else(|| Error::missing(offset, "EventNotification missing closing tag 12"))?;
        if closing_offset < inner_start {
            // The data ends right after the opening tag.
            return Err(Error::missing(
                inner_start,
                "EventNotification eventValues are never closed",
            ));
        }
        let (closing, next) = tags::decode_tag(data, closing_offset)?;
        if !closing.is_closing_tag(12) || next != data.len() {
            // Where the frame really ends: past the data (no closing tag) or
            // before its end (octets after the request).
            return Err(match tags::extract_context_value(data, inner_start, 12) {
                Err(error) => error,
                Ok((_, end)) if end < data.len() => {
                    Error::trailing(end, "EventNotification has octets after eventValues")
                }
                Ok(_) => Error::invalid_tag(
                    closing_offset,
                    "EventNotification expected closing tag 12 after eventValues",
                ),
            });
        }
        event_values = Some(parameters_decode::decode_bounded(
            data,
            inner_start,
            closing_offset,
        )?);
        offset = next;
    }
    let _ = offset;

    Ok(EventNotificationRequest {
        process_identifier,
        initiating_device_identifier,
        event_object_identifier,
        timestamp,
        notification_class,
        priority,
        event_type,
        message_text,
        notify_type,
        ack_required,
        from_state,
        to_state,
        event_values,
    })
}
