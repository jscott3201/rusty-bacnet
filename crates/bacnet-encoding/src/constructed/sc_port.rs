//! Clause 21 codecs for the Network Port object's BACnet/SC status values,
//! from Addendum 135-2020cc: `BACnetSCHubConnection`,
//! `BACnetSCHubFunctionConnection`, `BACnetSCDirectConnection`,
//! `BACnetSCFailedConnectionRequest` and `BACnetHealth` (Clauses 12.56.Y12
//! to Y23, Y27 and Y28).
//!
//! Each is a SEQUENCE of context-tagged members in tag order. The member
//! shapes they share:
//!
//! - a connection state is an ENUMERATED under a primitive context tag;
//! - a date and time is an opening and closing pair around an application
//!   Date and an application Time;
//! - an error is an opening and closing pair around two application
//!   ENUMERATED values, the class then the code;
//! - a peer address is an opening and closing pair around a
//!   `BACnetHostNPort`;
//! - a VMAC and a device UUID are OCTET STRINGs of exactly 6 and 16 octets
//!   under a primitive context tag;
//! - a URI and an error's details are CharacterStrings under a primitive
//!   context tag.
//!
//! A BACnetLIST of them is the plain concatenation of its elements. The
//! optional members are the trailing error and its details in each
//! connection record, the peer's address, VMAC and UUID in a direct
//! connection, the VMAC and UUID in a failed request, and the property and
//! details of a health value.
//!
//! Decoding is strict: a missing, misplaced, truncated or wrong-sized
//! member, or an error class or code past 16 bits, is an error. Nothing
//! here indexes its input.

#[cfg(not(feature = "std"))]
use alloc::{string::String, vec::Vec};

use bacnet_types::constructed::{
    BACnetHealth, BACnetHostNPort, BACnetSCDirectConnection, BACnetSCFailedConnectionRequest,
    BACnetSCHubConnection, BACnetSCHubFunctionConnection,
};
use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier, ScConnectionState};
use bacnet_types::error::{DecodeError, DecodingKind, Error};
use bacnet_types::primitives::{Date, Time};
use bytes::BytesMut;

use super::network_port::{decode_host_n_port, encode_host_n_port};
use super::tagged::{
    decode_app_enumerated, decode_ctx_character_string, decode_ctx_fixed, decode_ctx_unsigned,
    decode_optional_ctx, expect_closing, expect_opening, next_is_opening, Fixed,
};
use super::MAX_FRAMED_ITEMS;
use crate::primitives;
use crate::tags;

/// A peer's VMAC: six octets.
const VMAC: Fixed = Fixed {
    octets: 6,
    misplaced: "expected context tag [{}] peer-vmac",
    wrong_length: "[{}] peer-vmac has {} contents octets, expected 6",
};

/// A peer's device UUID: sixteen octets.
const UUID: Fixed = Fixed {
    octets: 16,
    misplaced: "expected context tag [{}] peer-uuid",
    wrong_length: "[{}] peer-uuid has {} contents octets, expected 16",
};

fn encode_date_time(buf: &mut BytesMut, tag: u8, (date, time): &(Date, Time)) {
    tags::encode_opening_tag(buf, tag);
    primitives::encode_app_date(buf, date);
    primitives::encode_app_time(buf, time);
    tags::encode_closing_tag(buf, tag);
}

fn decode_date_time(
    data: &[u8],
    offset: usize,
    tag: u8,
    what: &'static str,
) -> Result<((Date, Time), usize), Error> {
    primitives::decode_framed_date_time(data, offset, tag, what)
}

fn encode_error(buf: &mut BytesMut, tag: u8, (class, code): (ErrorClass, ErrorCode)) {
    tags::encode_opening_tag(buf, tag);
    primitives::encode_app_enumerated(buf, class.to_raw().into());
    primitives::encode_app_enumerated(buf, code.to_raw().into());
    tags::encode_closing_tag(buf, tag);
}

fn decode_error(
    data: &[u8],
    offset: usize,
    tag: u8,
    what: &'static str,
) -> Result<((ErrorClass, ErrorCode), usize), Error> {
    let pos = expect_opening(data, offset, tag, what)?;
    let (class, pos) = decode_app_enumerated::<u16>(data, pos, what)?;
    let (code, pos) = decode_app_enumerated::<u16>(data, pos, what)?;
    let pos = expect_closing(data, pos, tag, what)?;
    Ok(((ErrorClass::from_raw(class), ErrorCode::from_raw(code)), pos))
}

/// The optional error under `tag`, when its opening tag comes next.
fn decode_optional_error(
    data: &[u8],
    offset: usize,
    tag: u8,
    what: &'static str,
) -> Result<(Option<(ErrorClass, ErrorCode)>, usize), Error> {
    if !next_is_opening(data, offset, tag)? {
        return Ok((None, offset));
    }
    let (error, pos) = decode_error(data, offset, tag, what)?;
    Ok((Some(error), pos))
}

fn encode_address(buf: &mut BytesMut, tag: u8, address: &BACnetHostNPort) -> Result<(), Error> {
    tags::encode_opening_tag(buf, tag);
    encode_host_n_port(buf, address)?;
    tags::encode_closing_tag(buf, tag);
    Ok(())
}

fn decode_address(
    data: &[u8],
    offset: usize,
    tag: u8,
    what: &'static str,
) -> Result<(BACnetHostNPort, usize), Error> {
    let pos = expect_opening(data, offset, tag, what)?;
    let (address, pos) = decode_host_n_port(data, pos)?;
    let pos = expect_closing(data, pos, tag, what)?;
    Ok((address, pos))
}

/// The octets of a fixed-size member as an array. [`decode_ctx_fixed`]
/// has already held them to `N`, so the refusal here is never met.
fn fixed<const N: usize>(
    (octets, end): (&[u8], usize),
    offset: usize,
    what: &'static str,
) -> Result<([u8; N], usize), Error> {
    let array = <[u8; N]>::try_from(octets).map_err(|_| {
        DecodeError::new(
            DecodingKind::InvalidEncoding,
            offset,
            "octet string of {} octets, expected {}",
        )
        .within(what)
        .with_values(octets.len() as u64, N as u64)
    })?;
    Ok((array, end))
}

fn decode_vmac(
    data: &[u8],
    offset: usize,
    tag: u8,
    what: &'static str,
) -> Result<([u8; 6], usize), Error> {
    fixed(decode_ctx_fixed(data, offset, tag, VMAC, what)?, offset, what)
}

fn decode_uuid(
    data: &[u8],
    offset: usize,
    tag: u8,
    what: &'static str,
) -> Result<([u8; 16], usize), Error> {
    fixed(decode_ctx_fixed(data, offset, tag, UUID, what)?, offset, what)
}

fn decode_state(
    data: &[u8],
    offset: usize,
    tag: u8,
    what: &'static str,
) -> Result<(ScConnectionState, usize), Error> {
    let (state, pos) = decode_ctx_unsigned::<u32>(data, offset, tag, what)?;
    Ok((ScConnectionState::from_raw(state), pos))
}

/// The optional error and details that end a connection record, under
/// `tag` and `tag + 1`.
fn encode_error_tail(
    buf: &mut BytesMut,
    tag: u8,
    error: Option<(ErrorClass, ErrorCode)>,
    details: Option<&str>,
) -> Result<(), Error> {
    if let Some(error) = error {
        encode_error(buf, tag, error);
    }
    if let Some(details) = details {
        primitives::encode_ctx_character_string(buf, tag.saturating_add(1), details)?;
    }
    Ok(())
}

/// What [`encode_error_tail`] wrote.
type ErrorTail = (Option<(ErrorClass, ErrorCode)>, Option<String>);

fn decode_error_tail(
    data: &[u8],
    offset: usize,
    tag: u8,
    what: &'static str,
) -> Result<(ErrorTail, usize), Error> {
    let (error, pos) = decode_optional_error(data, offset, tag, what)?;
    let (details, pos) = decode_optional_ctx(
        data,
        pos,
        tag.saturating_add(1),
        what,
        decode_ctx_character_string,
    )?;
    Ok(((error, details), pos))
}

/// Run `encode` into a staging buffer and append it to `buf` only when it
/// succeeds, so a failure leaves `buf` untouched.
fn staged(
    buf: &mut BytesMut,
    encode: impl FnOnce(&mut BytesMut) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut encoded = BytesMut::new();
    encode(&mut encoded)?;
    buf.extend_from_slice(&encoded);
    Ok(())
}

/// Encode one bare `BACnetSCHubConnection` SEQUENCE.
///
/// Fails, leaving `buf` untouched, only when the error details are too long
/// to encode.
pub fn encode_sc_hub_connection(
    buf: &mut BytesMut,
    value: &BACnetSCHubConnection,
) -> Result<(), Error> {
    staged(buf, |out| {
        primitives::encode_ctx_enumerated(out, 0, value.connection_state.to_raw());
        encode_date_time(out, 1, &value.connect_timestamp);
        encode_date_time(out, 2, &value.disconnect_timestamp);
        encode_error_tail(out, 3, value.error, value.error_details.as_deref())
    })
}

/// Decode one bare `BACnetSCHubConnection` SEQUENCE at `offset`; returns it
/// and the offset past it.
pub fn decode_sc_hub_connection(
    data: &[u8],
    offset: usize,
) -> Result<(BACnetSCHubConnection, usize), Error> {
    let what = "BACnetSCHubConnection";
    let (connection_state, pos) = decode_state(data, offset, 0, what)?;
    let (connect_timestamp, pos) = decode_date_time(data, pos, 1, what)?;
    let (disconnect_timestamp, pos) = decode_date_time(data, pos, 2, what)?;
    let ((error, error_details), pos) = decode_error_tail(data, pos, 3, what)?;
    Ok((
        BACnetSCHubConnection {
            connection_state,
            connect_timestamp,
            disconnect_timestamp,
            error,
            error_details,
        },
        pos,
    ))
}

/// Encode one bare `BACnetSCHubFunctionConnection` SEQUENCE.
///
/// Fails, leaving `buf` untouched, only when a host name or the error
/// details are too long to encode.
pub fn encode_sc_hub_function_connection(
    buf: &mut BytesMut,
    value: &BACnetSCHubFunctionConnection,
) -> Result<(), Error> {
    staged(buf, |out| {
        primitives::encode_ctx_enumerated(out, 0, value.connection_state.to_raw());
        encode_date_time(out, 1, &value.connect_timestamp);
        encode_date_time(out, 2, &value.disconnect_timestamp);
        encode_address(out, 3, &value.peer_address)?;
        primitives::encode_ctx_octet_string(out, 4, &value.peer_vmac);
        primitives::encode_ctx_octet_string(out, 5, &value.peer_uuid);
        encode_error_tail(out, 6, value.error, value.error_details.as_deref())
    })
}

/// Decode one bare `BACnetSCHubFunctionConnection` SEQUENCE at `offset`;
/// returns it and the offset past it.
pub fn decode_sc_hub_function_connection(
    data: &[u8],
    offset: usize,
) -> Result<(BACnetSCHubFunctionConnection, usize), Error> {
    let what = "BACnetSCHubFunctionConnection";
    let (connection_state, pos) = decode_state(data, offset, 0, what)?;
    let (connect_timestamp, pos) = decode_date_time(data, pos, 1, what)?;
    let (disconnect_timestamp, pos) = decode_date_time(data, pos, 2, what)?;
    let (peer_address, pos) = decode_address(data, pos, 3, what)?;
    let (peer_vmac, pos) = decode_vmac(data, pos, 4, what)?;
    let (peer_uuid, pos) = decode_uuid(data, pos, 5, what)?;
    let ((error, error_details), pos) = decode_error_tail(data, pos, 6, what)?;
    Ok((
        BACnetSCHubFunctionConnection {
            connection_state,
            connect_timestamp,
            disconnect_timestamp,
            peer_address,
            peer_vmac,
            peer_uuid,
            error,
            error_details,
        },
        pos,
    ))
}

/// Encode one bare `BACnetSCDirectConnection` SEQUENCE.
///
/// Fails, leaving `buf` untouched, only when the URI, a host name or the
/// error details are too long to encode.
pub fn encode_sc_direct_connection(
    buf: &mut BytesMut,
    value: &BACnetSCDirectConnection,
) -> Result<(), Error> {
    staged(buf, |out| {
        primitives::encode_ctx_character_string(out, 0, &value.uri)?;
        primitives::encode_ctx_enumerated(out, 1, value.connection_state.to_raw());
        encode_date_time(out, 2, &value.connect_timestamp);
        encode_date_time(out, 3, &value.disconnect_timestamp);
        if let Some(address) = &value.peer_address {
            encode_address(out, 4, address)?;
        }
        if let Some(vmac) = &value.peer_vmac {
            primitives::encode_ctx_octet_string(out, 5, vmac);
        }
        if let Some(uuid) = &value.peer_uuid {
            primitives::encode_ctx_octet_string(out, 6, uuid);
        }
        encode_error_tail(out, 7, value.error, value.error_details.as_deref())
    })
}

/// Decode one bare `BACnetSCDirectConnection` SEQUENCE at `offset`; returns
/// it and the offset past it.
pub fn decode_sc_direct_connection(
    data: &[u8],
    offset: usize,
) -> Result<(BACnetSCDirectConnection, usize), Error> {
    let what = "BACnetSCDirectConnection";
    let (uri, pos) = decode_ctx_character_string(data, offset, 0, what)?;
    let (connection_state, pos) = decode_state(data, pos, 1, what)?;
    let (connect_timestamp, pos) = decode_date_time(data, pos, 2, what)?;
    let (disconnect_timestamp, pos) = decode_date_time(data, pos, 3, what)?;
    let (peer_address, pos) = if next_is_opening(data, pos, 4)? {
        let (address, pos) = decode_address(data, pos, 4, what)?;
        (Some(address), pos)
    } else {
        (None, pos)
    };
    let (peer_vmac, pos) = decode_optional_ctx(data, pos, 5, what, decode_vmac)?;
    let (peer_uuid, pos) = decode_optional_ctx(data, pos, 6, what, decode_uuid)?;
    let ((error, error_details), pos) = decode_error_tail(data, pos, 7, what)?;
    Ok((
        BACnetSCDirectConnection {
            uri,
            connection_state,
            connect_timestamp,
            disconnect_timestamp,
            peer_address,
            peer_vmac,
            peer_uuid,
            error,
            error_details,
        },
        pos,
    ))
}

/// Encode one bare `BACnetSCFailedConnectionRequest` SEQUENCE.
///
/// Fails, leaving `buf` untouched, only when a host name or the error
/// details are too long to encode.
pub fn encode_sc_failed_connection_request(
    buf: &mut BytesMut,
    value: &BACnetSCFailedConnectionRequest,
) -> Result<(), Error> {
    staged(buf, |out| {
        encode_date_time(out, 0, &value.timestamp);
        encode_address(out, 1, &value.peer_address)?;
        if let Some(vmac) = &value.peer_vmac {
            primitives::encode_ctx_octet_string(out, 2, vmac);
        }
        if let Some(uuid) = &value.peer_uuid {
            primitives::encode_ctx_octet_string(out, 3, uuid);
        }
        encode_error_tail(out, 4, Some(value.error), value.error_details.as_deref())
    })
}

/// Decode one bare `BACnetSCFailedConnectionRequest` SEQUENCE at `offset`;
/// returns it and the offset past it.
pub fn decode_sc_failed_connection_request(
    data: &[u8],
    offset: usize,
) -> Result<(BACnetSCFailedConnectionRequest, usize), Error> {
    let what = "BACnetSCFailedConnectionRequest";
    let (timestamp, pos) = decode_date_time(data, offset, 0, what)?;
    let (peer_address, pos) = decode_address(data, pos, 1, what)?;
    let (peer_vmac, pos) = decode_optional_ctx(data, pos, 2, what, decode_vmac)?;
    let (peer_uuid, pos) = decode_optional_ctx(data, pos, 3, what, decode_uuid)?;
    let (error, pos) = decode_error(data, pos, 4, what)?;
    let (error_details, pos) =
        decode_optional_ctx(data, pos, 5, what, decode_ctx_character_string)?;
    Ok((
        BACnetSCFailedConnectionRequest {
            timestamp,
            peer_address,
            peer_vmac,
            peer_uuid,
            error,
            error_details,
        },
        pos,
    ))
}

/// Encode one bare `BACnetHealth` SEQUENCE.
///
/// Fails, leaving `buf` untouched, only when the details are too long to
/// encode.
pub fn encode_health(buf: &mut BytesMut, value: &BACnetHealth) -> Result<(), Error> {
    staged(buf, |out| {
        encode_date_time(out, 0, &value.timestamp);
        encode_error(out, 1, value.result);
        if let Some(property) = value.property {
            primitives::encode_ctx_enumerated(out, 2, property.to_raw());
        }
        if let Some(details) = &value.details {
            primitives::encode_ctx_character_string(out, 3, details)?;
        }
        Ok(())
    })
}

/// Decode one bare `BACnetHealth` SEQUENCE at `offset`; returns it and the
/// offset past it.
pub fn decode_health(data: &[u8], offset: usize) -> Result<(BACnetHealth, usize), Error> {
    let what = "BACnetHealth";
    let (timestamp, pos) = decode_date_time(data, offset, 0, what)?;
    let (result, pos) = decode_error(data, pos, 1, what)?;
    let (property, pos) = decode_optional_ctx(data, pos, 2, what, decode_ctx_unsigned::<u32>)?;
    let (details, pos) = decode_optional_ctx(data, pos, 3, what, decode_ctx_character_string)?;
    Ok((
        BACnetHealth {
            timestamp,
            result,
            property: property.map(PropertyIdentifier::from_raw),
            details,
        },
        pos,
    ))
}

/// Encode a BACnetLIST of `BACnetSCDirectConnection` as concatenated
/// elements.
///
/// Fails, leaving `buf` untouched, when any element fails to encode.
pub fn encode_sc_direct_connection_list(
    buf: &mut BytesMut,
    connections: &[BACnetSCDirectConnection],
) -> Result<(), Error> {
    staged(buf, |out| {
        connections
            .iter()
            .try_for_each(|connection| encode_sc_direct_connection(out, connection))
    })
}

/// Decode a complete BACnetLIST of `BACnetSCDirectConnection`. Every byte
/// must belong to an element; an empty input is an empty list.
pub fn decode_sc_direct_connection_list(
    data: &[u8],
) -> Result<Vec<BACnetSCDirectConnection>, Error> {
    decode_list(
        data,
        "BACnetSCDirectConnection list",
        decode_sc_direct_connection,
    )
}

/// Decode a complete BACnetLIST of `BACnetSCHubFunctionConnection`, as
/// [`decode_sc_direct_connection_list`] does its own.
pub fn decode_sc_hub_function_connection_list(
    data: &[u8],
) -> Result<Vec<BACnetSCHubFunctionConnection>, Error> {
    decode_list(
        data,
        "BACnetSCHubFunctionConnection list",
        decode_sc_hub_function_connection,
    )
}

/// Decode a complete BACnetLIST of `BACnetSCFailedConnectionRequest`, as
/// [`decode_sc_direct_connection_list`] does its own.
pub fn decode_sc_failed_connection_request_list(
    data: &[u8],
) -> Result<Vec<BACnetSCFailedConnectionRequest>, Error> {
    decode_list(
        data,
        "BACnetSCFailedConnectionRequest list",
        decode_sc_failed_connection_request,
    )
}

fn decode_list<T>(
    data: &[u8],
    what: &'static str,
    decode: impl Fn(&[u8], usize) -> Result<(T, usize), Error>,
) -> Result<Vec<T>, Error> {
    let mut values = Vec::new();
    let mut offset = 0;
    while offset < data.len() {
        if values.len() == MAX_FRAMED_ITEMS {
            return Err(DecodeError::new(
                DecodingKind::InvalidEncoding,
                offset,
                "more than {} entries",
            )
            .within(what)
            .with_value(MAX_FRAMED_ITEMS as u64)
            .into());
        }
        let (value, end) = decode(data, offset)?;
        values.push(value);
        offset = end;
    }
    Ok(values)
}
