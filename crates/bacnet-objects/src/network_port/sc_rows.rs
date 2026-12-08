//! The rows a BACnet/SC port serves from claim 24 (Addendum 135-2020cc,
//! Table 12-71.8, #2852), and their values.
//!
//! The table gives Network_Number, its quality, APDU_Length and MAC_Address
//! as required of an SC port, where the base table makes each conditional,
//! and adds the rows every SC port has (Clauses 12.56.Y2 to Y11 and Y24 to
//! Y26) and those that depend on what it can do. This port serves the
//! two hub connection records (Y12, Y13), which the table leaves optional,
//! on every SC port, and the direct-connect enable and accept-URI rows
//! (footnotes 4 and 5) and the direct connection records (Y22, footnote 7)
//! for a link that initiates or accepts direct connections. Not yet: the
//! hub function rows (footnotes 2 and 3), the bindings (footnote 6) and the
//! failed requests (footnote 8). Every row is read-only until the writable
//! phase.
//!
//! Each read of a record row is one copy of the link's records
//! (`sc_records`), so a record is consistent with itself; two rows read in
//! one request are two copies and may straddle a change, as the BBMD rows
//! may.

use alloc::borrow::Cow;
use core::time::Duration;

use bacnet_types::enums::{ObjectType, PropertyIdentifier as P, ScHubConnectorState};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::sc_port::{ScActiveHub, ScPortSettings};

use super::sc::ScPort;
use super::sc_records;
use crate::common;
use crate::property_metadata::{
    PropertyConformance::{Optional, RequiredRead},
    PropertyMetadata,
    PropertyPresenceCondition::{ScDirectAccept, ScDirectConnect, ScDirectInitiate},
    PropertyWriteCapability::ReadOnly,
};

/// The rows every SC port carries beyond the common ones (Table 12-71.8).
const EVERY_PORT: &[PropertyMetadata] = &[
    PropertyMetadata::new(P::MAX_BVLC_LENGTH_ACCEPTED, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::MAX_NPDU_LENGTH_ACCEPTED, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::SC_PRIMARY_HUB_URI, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::SC_FAILOVER_HUB_URI, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::SC_MINIMUM_RECONNECT_TIME, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::SC_MAXIMUM_RECONNECT_TIME, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::SC_CONNECT_WAIT_TIMEOUT, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::SC_DISCONNECT_WAIT_TIMEOUT, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::SC_HEARTBEAT_TIMEOUT, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::SC_HUB_CONNECTOR_STATE, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(
        P::SC_PRIMARY_HUB_CONNECTION_STATUS,
        Optional,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        P::SC_FAILOVER_HUB_CONNECTION_STATUS,
        Optional,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        P::OPERATIONAL_CERTIFICATE_FILE,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(P::ISSUER_CERTIFICATE_FILES, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(
        P::CERTIFICATE_SIGNING_REQUEST_FILE,
        RequiredRead,
        None,
        ReadOnly,
    ),
];

/// Footnote 4: a port that initiates direct connections.
const DIRECT_INITIATE: &[PropertyMetadata] = &[PropertyMetadata::new(
    P::SC_DIRECT_CONNECT_INITIATE_ENABLE,
    Optional,
    Some(ScDirectInitiate),
    ReadOnly,
)];

/// Footnote 5: a port that accepts direct connections.
const DIRECT_ACCEPT: &[PropertyMetadata] = &[
    PropertyMetadata::new(
        P::SC_DIRECT_CONNECT_ACCEPT_ENABLE,
        Optional,
        Some(ScDirectAccept),
        ReadOnly,
    ),
    PropertyMetadata::new(
        P::SC_DIRECT_CONNECT_ACCEPT_URIS,
        Optional,
        Some(ScDirectAccept),
        ReadOnly,
    ),
];

/// Footnote 7: a port that initiates or accepts direct connections.
const DIRECT_CONNECT: &[PropertyMetadata] = &[PropertyMetadata::new(
    P::SC_DIRECT_CONNECT_CONNECTION_STATUS,
    Optional,
    Some(ScDirectConnect),
    ReadOnly,
)];

/// Whether the link makes direct connections at all, either way.
fn direct_connect(settings: &ScPortSettings) -> bool {
    settings.direct_initiate || settings.direct_accept_uris.is_some()
}

/// The rows of an SC port at claim 24 and later: `common` with Table
/// 12-71.8's codes, then the SC rows its link supports.
pub(super) fn metadata<'a>(
    common: &'a [PropertyMetadata],
    sc: &ScPort,
) -> Cow<'a, [PropertyMetadata]> {
    let initiate: &[PropertyMetadata] = if sc.settings.direct_initiate {
        DIRECT_INITIATE
    } else {
        &[]
    };
    let accept: &[PropertyMetadata] = if sc.settings.direct_accept_uris.is_some() {
        DIRECT_ACCEPT
    } else {
        &[]
    };
    let direct: &[PropertyMetadata] = if direct_connect(&sc.settings) {
        DIRECT_CONNECT
    } else {
        &[]
    };
    Cow::Owned(
        common
            .iter()
            .copied()
            .map(|mut row| {
                if matches!(
                    row.property_identifier,
                    P::NETWORK_NUMBER | P::NETWORK_NUMBER_QUALITY | P::APDU_LENGTH | P::MAC_ADDRESS
                ) {
                    row.conformance = RequiredRead;
                    row.presence_condition = None;
                }
                row
            })
            .chain(EVERY_PORT.iter().copied())
            .chain(initiate.iter().copied())
            .chain(accept.iter().copied())
            .chain(direct.iter().copied())
            .collect(),
    )
}

/// The MAC_Address of an SC port: the VMAC its link's latest connection
/// used, or `configured` before it has one.
pub(super) fn mac_address(sc: &ScPort, configured: &[u8]) -> PropertyValue {
    let live = sc.status.as_ref().and_then(|status| status.vmac());
    PropertyValue::OctetString(live.map_or_else(|| configured.to_vec(), |vmac| vmac.to_vec()))
}

/// An SC row's value, or `None` for a property outside the port's SC
/// rows.
pub(super) fn read(
    sc: &ScPort,
    property: P,
    array_index: Option<u32>,
) -> Option<Result<PropertyValue, Error>> {
    let settings = &sc.settings;
    let files = sc.profile.certificate_files;
    let file = |instance: u32| {
        ObjectIdentifier::new_addressable(ObjectType::FILE, instance)
            .map(PropertyValue::ObjectIdentifier)
    };
    let value = match property {
        P::MAX_BVLC_LENGTH_ACCEPTED => PropertyValue::Unsigned(settings.max_bvlc_length.into()),
        P::MAX_NPDU_LENGTH_ACCEPTED => PropertyValue::Unsigned(settings.max_npdu_length.into()),
        P::SC_PRIMARY_HUB_URI => PropertyValue::CharacterString(settings.primary_hub_uri.clone()),
        P::SC_FAILOVER_HUB_URI => PropertyValue::CharacterString(settings.failover_hub_uri.clone()),
        P::SC_MINIMUM_RECONNECT_TIME => seconds(settings.minimum_reconnect),
        P::SC_MAXIMUM_RECONNECT_TIME => seconds(settings.maximum_reconnect),
        P::SC_CONNECT_WAIT_TIMEOUT => seconds(settings.connect_wait),
        P::SC_DISCONNECT_WAIT_TIMEOUT => seconds(settings.disconnect_wait),
        P::SC_HEARTBEAT_TIMEOUT => seconds(settings.heartbeat),
        P::SC_HUB_CONNECTOR_STATE => PropertyValue::Enumerated(
            sc.status
                .as_ref()
                .map_or(ScHubConnectorState::NO_HUB_CONNECTION, |status| {
                    status.hub_connector_state()
                })
                .to_raw(),
        ),
        P::SC_PRIMARY_HUB_CONNECTION_STATUS => {
            return Some(sc_records::hub_connection(sc, ScActiveHub::Primary));
        }
        P::SC_FAILOVER_HUB_CONNECTION_STATUS => {
            return Some(sc_records::hub_connection(sc, ScActiveHub::Failover));
        }
        P::SC_DIRECT_CONNECT_CONNECTION_STATUS if direct_connect(settings) => {
            return Some(sc_records::direct_connections(sc));
        }
        P::OPERATIONAL_CERTIFICATE_FILE => return Some(file(files.operational)),
        P::ISSUER_CERTIFICATE_FILES => {
            let issuers = files.issuers.map(file);
            return Some(match issuers {
                [Ok(first), Ok(second)] => common::read_array(vec![first, second], array_index),
                [Err(error), _] | [_, Err(error)] => Err(error),
            });
        }
        P::CERTIFICATE_SIGNING_REQUEST_FILE => return Some(file(files.signing_request)),
        P::SC_DIRECT_CONNECT_INITIATE_ENABLE if settings.direct_initiate => {
            PropertyValue::Boolean(true)
        }
        P::SC_DIRECT_CONNECT_ACCEPT_ENABLE if settings.direct_accept_uris.is_some() => {
            PropertyValue::Boolean(true)
        }
        P::SC_DIRECT_CONNECT_ACCEPT_URIS => {
            let uris = settings.direct_accept_uris.as_ref()?;
            return Some(common::read_array(
                uris.iter()
                    .map(|uri| PropertyValue::CharacterString(uri.clone()))
                    .collect(),
                array_index,
            ));
        }
        _ => return None,
    };
    Some(Ok(value))
}

/// A timer row: whole seconds, a part of one counting as a whole.
fn seconds(time: Duration) -> PropertyValue {
    PropertyValue::Unsigned(time.as_secs() + u64::from(time.subsec_nanos() != 0))
}
