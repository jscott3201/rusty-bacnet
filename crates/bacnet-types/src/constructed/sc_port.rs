//! Clause 21 value types for the Network Port object's BACnet/SC status
//! rows, from Addendum 135-2020cc (Clauses 12.56.Y12 to Y23, Y27 and Y28):
//! the record of a hub connection, of a connection a hub function accepted,
//! of a direct connection and of a refused connection request, and a port's
//! health.
//!
//! Every date and time is the device's local one, and a moment that never
//! came is [`UNSPECIFIED_DATE_TIME`]. The `bacnet-encoding` crate owns the
//! codecs for the types here.

#[cfg(not(feature = "std"))]
use alloc::string::String;

use super::BACnetHostNPort;
use crate::enums::{ErrorClass, ErrorCode, PropertyIdentifier, ScConnectionState};
use crate::primitives::{Date, Time};

/// A BACnetDateTime with every field unspecified: a moment that never came,
/// or one a device with no clock can't name.
pub const UNSPECIFIED_DATE_TIME: (Date, Time) = (
    Date {
        year: Date::UNSPECIFIED,
        month: Date::UNSPECIFIED,
        day: Date::UNSPECIFIED,
        day_of_week: Date::UNSPECIFIED,
    },
    Time {
        hour: Time::UNSPECIFIED,
        minute: Time::UNSPECIFIED,
        second: Time::UNSPECIFIED,
        hundredths: Time::UNSPECIFIED,
    },
);

/// `BACnetSCHubConnection` (Addendum 135-2020cc, Clause 21): the hub
/// connector's connection to one of its two hubs, as
/// SC_Primary_Hub_Connection_Status and SC_Failover_Hub_Connection_Status
/// serve it (Clauses 12.56.Y12 and Y13).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BACnetSCHubConnection {
    /// Context tag 0: the connection's state.
    pub connection_state: ScConnectionState,
    /// Context tag 1: when the connection came up, or when the latest
    /// attempt at it failed; unspecified before either.
    pub connect_timestamp: (Date, Time),
    /// Context tag 2: when the connection last ended; unspecified while it
    /// never has.
    pub disconnect_timestamp: (Date, Time),
    /// Context tag 3: the latest error. Clause 12.56.Y12 leaves it out
    /// while the state is NOT_CONNECTED or CONNECTED.
    pub error: Option<(ErrorClass, ErrorCode)>,
    /// Context tag 4: a few words on that error, left out as it is.
    pub error_details: Option<String>,
}

impl BACnetSCHubConnection {
    /// A connection never attempted: NOT_CONNECTED, both times unspecified
    /// and no error.
    pub const NEVER: Self = Self {
        connection_state: ScConnectionState::NOT_CONNECTED,
        connect_timestamp: UNSPECIFIED_DATE_TIME,
        disconnect_timestamp: UNSPECIFIED_DATE_TIME,
        error: None,
        error_details: None,
    };
}

/// `BACnetSCHubFunctionConnection` (Addendum 135-2020cc, Clause 21): one
/// connection a hub function accepted, an element of
/// SC_Hub_Function_Connection_Status (Clause 12.56.Y17).
///
/// The peer's VMAC and device UUID are what it claimed in its
/// Connect-Request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BACnetSCHubFunctionConnection {
    /// Context tag 0: the connection's state. An accepted connection is
    /// never FAILED_TO_CONNECT.
    pub connection_state: ScConnectionState,
    /// Context tag 1: when the connection came up.
    pub connect_timestamp: (Date, Time),
    /// Context tag 2: when it ended; unspecified while it hasn't.
    pub disconnect_timestamp: (Date, Time),
    /// Context tag 3: the peer's address.
    pub peer_address: BACnetHostNPort,
    /// Context tag 4: the peer's VMAC.
    pub peer_vmac: [u8; 6],
    /// Context tag 5: the peer's device UUID.
    pub peer_uuid: [u8; 16],
    /// Context tag 6: the latest error, left out as a hub connection's is.
    pub error: Option<(ErrorClass, ErrorCode)>,
    /// Context tag 7: a few words on that error.
    pub error_details: Option<String>,
}

/// `BACnetSCDirectConnection` (Addendum 135-2020cc, Clause 21): one direct
/// connection the port initiated or accepted, an element of
/// SC_Direct_Connect_Connection_Status (Clause 12.56.Y22).
///
/// The peer's VMAC and device UUID are what it claimed in the Connect
/// exchange.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BACnetSCDirectConnection {
    /// Context tag 0: the WebSocket URI the port dialled; empty for a
    /// connection it accepted.
    pub uri: String,
    /// Context tag 1: the connection's state. FAILED_TO_CONNECT is only for
    /// a connection the port initiated.
    pub connection_state: ScConnectionState,
    /// Context tag 2: when the connection came up, or when the latest
    /// attempt at it failed.
    pub connect_timestamp: (Date, Time),
    /// Context tag 3: when it ended; unspecified while it hasn't.
    pub disconnect_timestamp: (Date, Time),
    /// Context tag 4: the peer's address, when known.
    pub peer_address: Option<BACnetHostNPort>,
    /// Context tag 5: the peer's VMAC, when known.
    pub peer_vmac: Option<[u8; 6]>,
    /// Context tag 6: the peer's device UUID, when known.
    pub peer_uuid: Option<[u8; 16]>,
    /// Context tag 7: the latest error, left out as a hub connection's is.
    pub error: Option<(ErrorClass, ErrorCode)>,
    /// Context tag 8: a few words on that error.
    pub error_details: Option<String>,
}

/// `BACnetSCFailedConnectionRequest` (Addendum 135-2020cc, Clause 21): one
/// connection request a hub function or a direct listener refused, an
/// element of SC_Failed_Connection_Requests (Clause 12.56.Y23).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BACnetSCFailedConnectionRequest {
    /// Context tag 0: when the request came.
    pub timestamp: (Date, Time),
    /// Context tag 1: the peer's address.
    pub peer_address: BACnetHostNPort,
    /// Context tag 2: the VMAC the peer claimed, when it got that far.
    pub peer_vmac: Option<[u8; 6]>,
    /// Context tag 3: the device UUID the peer claimed, when it got that
    /// far.
    pub peer_uuid: Option<[u8; 16]>,
    /// Context tag 4: why the request failed.
    pub error: (ErrorClass, ErrorCode),
    /// Context tag 5: a few words on that error.
    pub error_details: Option<String>,
}

/// `BACnetHealth` (Addendum 135-2020cc, Clause 21): a port's health, as
/// Current_Health and Command_Validation_Result serve it (Clauses
/// 12.56.Y27 and Y28).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BACnetHealth {
    /// Context tag 0: when the value was last brought up to date;
    /// unspecified on a device with no clock.
    pub timestamp: (Date, Time),
    /// Context tag 1: the latest error. A port with none reports class
    /// OBJECT with code SUCCESS (Clause 12.56.Y27).
    pub result: (ErrorClass, ErrorCode),
    /// Context tag 2: the property at fault; left out with no error.
    pub property: Option<PropertyIdentifier>,
    /// Context tag 3: a few words on the error; left out with none.
    pub details: Option<String>,
}
