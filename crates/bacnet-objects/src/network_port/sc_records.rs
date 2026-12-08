//! The connection records a BACnet/SC port serves (#2852):
//! SC_Primary_Hub_Connection_Status, SC_Failover_Hub_Connection_Status and
//! SC_Direct_Connect_Connection_Status (Addendum 135-2020cc, Clauses
//! 12.56.Y12, Y13 and Y22), each read as one copy of what the link keeps.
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
//! are up than the list serves. A port with no view lent serves hubs
//! never connected and an empty list.

use bacnet_encoding::constructed::sc_port::{
    encode_sc_direct_connection, encode_sc_hub_connection,
};
use bacnet_types::constructed::{
    BACnetHostAddress, BACnetHostNPort, BACnetSCDirectConnection, BACnetSCHubConnection,
};
use bacnet_types::enums::ScConnectionState;
use bacnet_types::error::Error;
use bacnet_types::primitives::PropertyValue;
use bacnet_types::sc_port::{
    MAX_DIRECT_CONNECTIONS_SERVED, MAX_ERROR_DETAILS, ScActiveHub, uri_fits_row,
};
use bytes::BytesMut;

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
        *text = text
            .chars()
            .filter(|c| c.is_ascii_graphic() || *c == ' ')
            .take(MAX_ERROR_DETAILS)
            .collect();
    }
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

/// The direct connection records, one list element each.
///
/// A view of ours gives a peer's address as an IP address. Another view's
/// host name is a string like any other: one longer than a host name can
/// be, or not printable ASCII, is left out of its record. With every
/// string bounded no record can fail to encode; were one to, it is left
/// out rather than fail the read of the others.
///
/// A list longer than the port serves is cut, in its own order:
/// connections that are up are served before any other record, and of the
/// others the last in the list, which a link keeps in the order of their
/// latest event. With more up than the port serves, the first of them in
/// that order are served, the longest-standing, and the newest are not
/// shown.
pub(super) fn direct_connections(sc: &ScPort) -> Result<PropertyValue, Error> {
    let records = (sc.status.as_ref()).map_or_else(Vec::new, |status| status.direct_connections());
    let up =
        |record: &BACnetSCDirectConnection| record.connection_state == ScConnectionState::CONNECTED;
    let live = records.iter().filter(|record| up(record)).count();
    let mut live_room = MAX_DIRECT_CONNECTIONS_SERVED;
    // How many of the other records, counted from the front, are cut.
    let mut others_cut =
        (records.len() - live).saturating_sub(MAX_DIRECT_CONNECTIONS_SERVED.saturating_sub(live));
    let elements = records
        .into_iter()
        .filter(|record| {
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
        .filter_map(|mut record| {
            if !uri_fits_row(&record.uri) {
                record.uri.clear();
            }
            if let Some(BACnetHostNPort {
                host: BACnetHostAddress::Name(name),
                ..
            }) = &record.peer_address
                && (name.len() > MAX_HOST_NAME_OCTETS
                    || !name.bytes().all(|b| b.is_ascii_graphic()))
            {
                record.peer_address = None;
            }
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
