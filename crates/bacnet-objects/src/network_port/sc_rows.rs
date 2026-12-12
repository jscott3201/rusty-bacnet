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
//! for a link that initiates or accepts direct connections. A port whose
//! declaration lends a hub serves the hub function rows (Y14, Y15 and Y17,
//! footnote 2), and one with a hub or a direct listener the failed
//! connection requests (Y23, footnote 8). The two binding rows (footnotes
//! 3 and 6) are optional and not served. Every row is read-only, but for
//! a port that takes changes (`sc_change`): there the two direct-connect
//! enable rows are writable and wait for activation, and the port serves
//! Command and Command_Validation_Result (Clauses 12.56.14 and 12.56.Y28).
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
    PropertyPresenceCondition::{
        ScDirectAccept, ScDirectConnect, ScDirectInitiate, ScFailedRequests, ScHubFunction,
    },
    PropertyWriteCapability::{Always, ReadOnly},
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

/// Footnote 2: a port whose device runs the hub function on it.
const HUB_FUNCTION: &[PropertyMetadata] = &[
    PropertyMetadata::new(
        P::SC_HUB_FUNCTION_ENABLE,
        Optional,
        Some(ScHubFunction),
        ReadOnly,
    ),
    PropertyMetadata::new(
        P::SC_HUB_FUNCTION_ACCEPT_URIS,
        Optional,
        Some(ScHubFunction),
        ReadOnly,
    ),
    PropertyMetadata::new(
        P::SC_HUB_FUNCTION_CONNECTION_STATUS,
        Optional,
        Some(ScHubFunction),
        ReadOnly,
    ),
];

/// Footnote 8: a port that runs the hub function or accepts direct
/// connections.
const FAILED_REQUESTS: &[PropertyMetadata] = &[PropertyMetadata::new(
    P::SC_FAILED_CONNECTION_REQUESTS,
    Optional,
    Some(ScFailedRequests),
    ReadOnly,
)];

/// A port that takes changes: its Command and the verdict of its last
/// VALIDATE_CHANGES. Table 12-71 has Command present exactly when the
/// port carries out a command, and Clause 12.56.Y28 has the verdict
/// present with VALIDATE_CHANGES, so neither has a condition of its own.
const COMMAND: &[PropertyMetadata] = &[
    PropertyMetadata::new(P::COMMAND, Optional, None, Always),
    PropertyMetadata::new(P::COMMAND_VALIDATION_RESULT, Optional, None, ReadOnly),
];

/// Whether the port keeps refused connection requests: it hosts a hub, or
/// its link accepts direct connections.
fn keeps_failed_requests(sc: &ScPort) -> bool {
    sc.profile.hub_function.is_some() || sc.settings.direct_accept_uris.is_some()
}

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
    let hub: &[PropertyMetadata] = if sc.profile.hub_function.is_some() {
        HUB_FUNCTION
    } else {
        &[]
    };
    let failed: &[PropertyMetadata] = if keeps_failed_requests(sc) {
        FAILED_REQUESTS
    } else {
        &[]
    };
    let changes = sc.takes_changes();
    let command: &[PropertyMetadata] = if changes { COMMAND } else { &[] };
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
            // Writable only where a written value can take effect, as the
            // B/IP rows that wait for activation are.
            .chain(initiate.iter().chain(accept).copied().map(|mut row| {
                if changes && row.property_identifier != P::SC_DIRECT_CONNECT_ACCEPT_URIS {
                    row.write_capability = Always;
                }
                row
            }))
            .chain(direct.iter().copied())
            .chain(hub.iter().copied())
            .chain(failed.iter().copied())
            .chain(command.iter().copied())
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
        P::SC_HUB_FUNCTION_ENABLE => {
            PropertyValue::Boolean(sc.profile.hub_function.as_ref()?.status().enabled())
        }
        P::SC_HUB_FUNCTION_ACCEPT_URIS => {
            let hub = sc.profile.hub_function.as_ref()?;
            return Some(common::read_array(
                (hub.accept_uris().iter())
                    .map(|uri| PropertyValue::CharacterString(uri.clone()))
                    .collect(),
                array_index,
            ));
        }
        P::SC_HUB_FUNCTION_CONNECTION_STATUS => {
            let hub = sc.profile.hub_function.as_ref()?;
            return Some(sc_records::hub_function_connections(hub));
        }
        P::SC_FAILED_CONNECTION_REQUESTS if keeps_failed_requests(sc) => {
            return Some(sc_records::failed_requests(sc));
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
        // The value written and waiting, or the one in effect.
        P::SC_DIRECT_CONNECT_INITIATE_ENABLE if settings.direct_initiate => {
            PropertyValue::Boolean(sc.changes.direct_initiate())
        }
        P::SC_DIRECT_CONNECT_ACCEPT_ENABLE if settings.direct_accept_uris.is_some() => {
            PropertyValue::Boolean(sc.changes.direct_accept())
        }
        // A command is carried out before its write is answered.
        P::COMMAND if sc.takes_changes() => {
            PropertyValue::Enumerated(bacnet_types::enums::NetworkPortCommand::IDLE.to_raw())
        }
        P::COMMAND_VALIDATION_RESULT if sc.takes_changes() => {
            return Some(sc.changes.validation_result());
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
