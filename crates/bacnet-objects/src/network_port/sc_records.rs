//! The connection records a BACnet/SC port serves (#2852):
//! SC_Primary_Hub_Connection_Status, SC_Failover_Hub_Connection_Status and
//! SC_Direct_Connect_Connection_Status (Addendum 135-2020cc, Clauses
//! 12.56.Y12, Y13 and Y22), each read as one copy of what the link keeps;
//! and, from a hub lent to the port, SC_Hub_Function_Connection_Status
//! (Y17), and SC_Failed_Connection_Requests (Y23) from the hub and the
//! link's direct listener, the hub's first.
//!
//! A peer decides part of what a record holds (design note §5.7), and the
//! view is a trait any link may implement, so the bounds the link is asked
//! to keep are applied again here: a URI that doesn't fit a row is served
//! empty, a peer's host name that could not be one is left out, the error
//! details are cut to
//! [`MAX_ERROR_DETAILS`] printable characters, and the list to
//! [`MAX_DIRECT_CONNECTIONS_SERVED`] records, a backstop above any link's
//! own configured bound; a cut never hides a connection that is up while
//! another record is served, and hides the newest of them only when more
//! are up than the list serves. The hub function's records are bounded
//! the same way ([`MAX_HUB_FUNCTION_CONNECTIONS_SERVED`]), and the failed
//! requests to the last [`MAX_FAILED_REQUESTS_SERVED`]. A port with no
//! view lent serves hubs never connected and empty lists.

use bacnet_encoding::constructed::sc_port::{
    encode_sc_direct_connection, encode_sc_failed_connection_request, encode_sc_hub_connection,
    encode_sc_hub_function_connection,
};
use bacnet_types::constructed::{
    BACnetHostAddress, BACnetHostNPort, BACnetSCDirectConnection, BACnetSCHubConnection,
};
use bacnet_types::enums::ScConnectionState;
use bacnet_types::error::Error;
use bacnet_types::primitives::PropertyValue;
use bacnet_types::sc_port::{
    MAX_DIRECT_CONNECTIONS_SERVED, MAX_ERROR_DETAILS, MAX_FAILED_REQUESTS_SERVED,
    MAX_HUB_FUNCTION_CONNECTIONS_SERVED, ScActiveHub, uri_fits_row,
};
use bytes::BytesMut;

use super::ScHubFunction;
use super::sc::ScPort;
use crate::prelude::*;

/// The error fields of a record in `state`, as a row serves them: none
/// while the state is CONNECTED or NOT_CONNECTED (Clause 12.56.Y12), the
/// details only with an error, and those bounded.
fn bounded(
    state: ScConnectionState,
    error: &mut Option<(
        bacnet_types::enums::ErrorClass,
        bacnet_types::enums::ErrorCode,
    )>,
    details: &mut Option<String>,
) {
    if matches!(
        state,
        ScConnectionState::CONNECTED | ScConnectionState::NOT_CONNECTED
    ) {
        *error = None;
    }
    if error.is_none() {
        *details = None;
    }
    if let Some(text) = details {
        *text = printable(text);
    }
}

/// `text` as a record's details show it: its printable ASCII, cut to
/// [`MAX_ERROR_DETAILS`] characters.
fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .take(MAX_ERROR_DETAILS)
        .collect()
}

/// One encoded constructed value as the property value.
fn framed(buf: BytesMut) -> PropertyValue {
    PropertyValue::ApplicationData(buf.to_vec())
}

/// The record of the connection to `hub`.
pub(super) fn hub_connection(sc: &ScPort, hub: ScActiveHub) -> Result<PropertyValue, Error> {
    let mut record = (sc.status.as_ref()).map_or(BACnetSCHubConnection::NEVER, |status| {
        status.hub_connection(hub)
    });
    bounded(
        record.connection_state,
        &mut record.error,
        &mut record.error_details,
    );
    let mut buf = BytesMut::new();
    encode_sc_hub_connection(&mut buf, &record)?;
    Ok(framed(buf))
}

/// The longest host name a record's peer address shows, in octets (RFC
/// 1123, section 2.1).
const MAX_HOST_NAME_OCTETS: usize = 255;

/// Cut `records`, in a link's or a hub's order (each record's latest event,
/// the earliest first), to the `most` a row serves: connections that are
/// up are served before any other record, and of the others the last in
/// the list. With more up than `most`, the first of them in that order are
/// served, the longest-standing, and the newest are not shown.
fn cut<R>(records: Vec<R>, most: usize, up: impl Fn(&R) -> bool) -> impl Iterator<Item = R> {
    let live = records.iter().filter(|record| up(record)).count();
    let mut live_room = most;
    // How many of the other records, counted from the front, are cut.
    let mut others_cut = (records.len() - live).saturating_sub(most.saturating_sub(live));
    records.into_iter().filter(move |record| {
        let room = if up(record) {
            &mut live_room
        } else {
            &mut others_cut
        };
        let had = *room != 0;
        *room = room.saturating_sub(1);
        // A live record is served while there is room; another once
        // those cut are past.
        had == up(record)
    })
}

/// A peer's address as a record shows it, or `None` for one no record
/// shows. A view of ours gives an IP address. Another view's host name is
/// a string like any other: one longer than a host name can be, or not
/// printable ASCII, is not shown.
fn shown_address(address: BACnetHostNPort) -> Option<BACnetHostNPort> {
    match &address.host {
        BACnetHostAddress::Name(name)
            if name.len() > MAX_HOST_NAME_OCTETS || !name.bytes().all(|b| b.is_ascii_graphic()) =>
        {
            None
        }
        _ => Some(address),
    }
}

/// The direct connection records, one list element each.
///
/// A peer's address that can't be shown ([`shown_address`]) is left out
/// of its record. With every string bounded no record can fail to encode;
/// were one to, it is left out rather than fail the read of the others. A
/// list longer than the port serves is cut ([`cut`]).
pub(super) fn direct_connections(sc: &ScPort) -> Result<PropertyValue, Error> {
    let records = (sc.status.as_ref()).map_or_else(Vec::new, |status| status.direct_connections());
    let up =
        |record: &BACnetSCDirectConnection| record.connection_state == ScConnectionState::CONNECTED;
    let elements = cut(records, MAX_DIRECT_CONNECTIONS_SERVED, up)
        .filter_map(|mut record| {
            if !uri_fits_row(&record.uri) {
                record.uri.clear();
            }
            record.peer_address = record.peer_address.take().and_then(shown_address);
            bounded(
                record.connection_state,
                &mut record.error,
                &mut record.error_details,
            );
            let mut buf = BytesMut::new();
            encode_sc_direct_connection(&mut buf, &record)
                .ok()
                .map(|()| framed(buf))
        })
        .collect();
    Ok(PropertyValue::List(elements))
}

/// The records of the connections the lent hub accepted, one list element
/// each, bounded as the direct connections are. A record's peer address
/// is required, so a record whose address can't be shown is left out
/// whole. An accepted connection is never FAILED_TO_CONNECT (Clause
/// 12.56.Y17): a record that says so is left out too.
pub(super) fn hub_function_connections(hub: &ScHubFunction) -> Result<PropertyValue, Error> {
    let records = hub.status().connections();
    let elements = cut(records, MAX_HUB_FUNCTION_CONNECTIONS_SERVED, |record| {
        record.connection_state == ScConnectionState::CONNECTED
    })
    .filter_map(|mut record| {
        if record.connection_state == ScConnectionState::FAILED_TO_CONNECT {
            return None;
        }
        record.peer_address = shown_address(record.peer_address)?;
        bounded(
            record.connection_state,
            &mut record.error,
            &mut record.error_details,
        );
        let mut buf = BytesMut::new();
        encode_sc_hub_function_connection(&mut buf, &record)
            .ok()
            .map(|()| framed(buf))
    })
    .collect();
    Ok(PropertyValue::List(elements))
}

/// The refused connection requests, one list element each: the lent hub's,
/// then those of the link's direct listener, if it has one, the last
/// [`MAX_FAILED_REQUESTS_SERVED`] of each when a view hands over more
/// than ours keeps. The details are cut as a connection record's are, and
/// a request whose peer address can't be shown is left out.
pub(super) fn failed_requests(sc: &ScPort) -> Result<PropertyValue, Error> {
    let hub = (sc.profile.hub_function.as_ref())
        .map_or_else(Vec::new, |hub| hub.status().failed_requests());
    // A link with no listener refused nothing, whatever its view says.
    let listener = (sc.status.as_ref())
        .filter(|_| sc.settings.direct_accept_uris.is_some())
        .map_or_else(Vec::new, |status| status.failed_requests());
    let each = MAX_FAILED_REQUESTS_SERVED / 2;
    let last = |list: Vec<_>| {
        let skipped = list.len().saturating_sub(each);
        list.into_iter().skip(skipped)
    };
    let elements = last(hub)
        .chain(last(listener))
        .filter_map(|mut record| {
            record.peer_address = shown_address(record.peer_address)?;
            if let Some(text) = &mut record.error_details {
                *text = printable(text);
            }
            let mut buf = BytesMut::new();
            encode_sc_failed_connection_request(&mut buf, &record)
                .ok()
                .map(|()| framed(buf))
        })
        .collect();
    Ok(PropertyValue::List(elements))
}
