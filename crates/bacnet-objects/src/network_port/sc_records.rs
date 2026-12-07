//! The connection records a BACnet/SC port serves (#2852):
//! SC_Primary_Hub_Connection_Status, SC_Failover_Hub_Connection_Status and
//! SC_Direct_Connect_Connection_Status (Addendum 135-2020cc, Clauses
//! 12.56.Y12, Y13 and Y22), each read as one copy of what the link keeps.
//!
//! A peer decides part of what a record holds (design note §5.7), and the
//! view is a trait any link may implement, so the bounds the link is asked
//! to keep are applied again here: a URI that doesn't fit a row is served
//! empty, the error details are cut to
//! [`MAX_ERROR_DETAILS`] printable characters, and the list to
//! [`MAX_DIRECT_CONNECTIONS`] records. A port with no view lent serves hubs
//! never connected and an empty list.

use bacnet_encoding::constructed::sc_port::{
    encode_sc_direct_connection, encode_sc_hub_connection,
};
use bacnet_types::constructed::BACnetSCHubConnection;
use bacnet_types::enums::ScConnectionState;
use bacnet_types::error::Error;
use bacnet_types::primitives::PropertyValue;
use bacnet_types::sc_port::{MAX_DIRECT_CONNECTIONS, MAX_ERROR_DETAILS, ScHub, uri_fits_row};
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
pub(super) fn hub_connection(sc: &ScPort, hub: ScHub) -> Result<PropertyValue, Error> {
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

/// The direct connection records, one list element each.
pub(super) fn direct_connections(sc: &ScPort) -> Result<PropertyValue, Error> {
    let records = (sc.status.as_ref()).map_or_else(Vec::new, |status| status.direct_connections());
    records
        .into_iter()
        .take(MAX_DIRECT_CONNECTIONS)
        .map(|mut record| {
            if !uri_fits_row(&record.uri) {
                record.uri.clear();
            }
            bounded(
                record.connection_state,
                &mut record.error,
                &mut record.error_details,
            );
            let mut buf = BytesMut::new();
            encode_sc_direct_connection(&mut buf, &record).map(|()| framed(buf))
        })
        .collect::<Result<_, _>>()
        .map(PropertyValue::List)
}
