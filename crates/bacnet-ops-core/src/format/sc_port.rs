//! A BACnet/SC Network Port's status rows (#2852): the record of its
//! connection to each hub, of each connection its hub function accepted,
//! of each direct connection and of each connection request it refused,
//! and a port's health (Addendum 135-2020cc's Clause 21 additions, served
//! by Clauses 12.56.Y12, Y13, Y17, Y22, Y23, Y27 and Y28).
//!
//! A connection record is written as its state and then its fields, each
//! by a label, in wire order: `connected: connect 2026-12-11 Fri 10:00,
//! disconnect unspecified`. A refused request and a health value have no
//! state and are their fields alone: `at 2026-12-11 Fri 10:02, peer
//! 192.0.2.9:51000, error communication:tls-error`. The typed data has
//! each field by its name ([`fields`](Fields)).
//!
//! What these rows hold came from peers: a hub, a direct peer, or anyone
//! who could open a connection to the port, and the device that serves
//! them may be hostile too. A URI, a host name and an error's details are
//! cut to [`MAX_PEER_TEXT_CHARS`] characters and quoted, escapes and all
//! ([`quote`]); a list writes out at most [`MAX_RECORDS_SHOWN`] records
//! and counts the rest. A VMAC and a UUID are shown as hex the formatter
//! writes, whatever they hold. A value that doesn't decode to its last
//! octet is left to the generic view, as every constructed value is.

// The octets come from a remote device, possibly a hostile one: nothing
// they hold may make this module panic (#3060's rules for the frame
// decode). Tests may.
#![deny(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable,
    clippy::arithmetic_side_effects
)]
#![cfg_attr(
    test,
    allow(
        clippy::indexing_slicing,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable,
        clippy::arithmetic_side_effects
    )
)]

use std::net::SocketAddr;

use bacnet_encoding::constructed::{
    ConstructedElement, decode_health, decode_sc_direct_connection,
    decode_sc_failed_connection_request, decode_sc_hub_connection,
    decode_sc_hub_function_connection,
};
use bacnet_types::constructed::{
    BACnetHealth, BACnetHostAddress, BACnetHostNPort, BACnetSCDirectConnection,
    BACnetSCFailedConnectionRequest, BACnetSCHubConnection, BACnetSCHubFunctionConnection,
};
use bacnet_types::enums::{ErrorClass, ErrorCode, ScConnectionState};
use bacnet_types::error::Error;
use bacnet_types::primitives::{Date, Time};

use super::fields::{FieldList, named};
use super::primitive::date_time;
use super::{Datum, Fields, ValueFormat};
use crate::label::kebab;
use crate::quoted::quote;
use bacnet_types::data_link::DataLink;
use bacnet_types::hex::{self, Hex};
use bacnet_types::mac_text::MacText;

/// The most characters of a string a peer wrote (a URI, a host name, an
/// error's details) that are shown. A longer one is cut there and ends in
/// `…`, outside its quotes in the text and as its last character in the
/// typed data. Our own port keeps URIs to 256 octets and details to 64
/// characters (`bacnet_types::sc_port`); another device may send more.
pub const MAX_PEER_TEXT_CHARS: usize = 256;

/// The most records of one status list that are written out; the rest are
/// decoded, to check the value, and counted. As many as our own port
/// serves of its longest lists (`MAX_DIRECT_CONNECTIONS_SERVED` and
/// `MAX_HUB_FUNCTION_CONNECTIONS_SERVED` in `bacnet_types::sc_port`), so a
/// read of one of our devices is never cut.
pub const MAX_RECORDS_SHOWN: usize = 1024;

/// The element kinds here, as the CLI's JSON names them.
pub(super) fn element_name(element: ConstructedElement) -> Option<&'static str> {
    use ConstructedElement as E;
    Some(match element {
        E::ScHubConnection => "sc-hub-connection",
        E::ScHubFunctionConnection => "sc-hub-function-connection",
        E::ScDirectConnection => "sc-direct-connection",
        E::ScFailedConnectionRequest => "sc-failed-connection-request",
        E::Health => "health",
        _ => return None,
    })
}

/// How many of `element`'s records a value writes out:
/// [`MAX_RECORDS_SHOWN`] for every kind here, a single value that a device
/// sends as many records included, and no bound for any other element.
pub(super) fn records_shown(element: ConstructedElement) -> usize {
    if element_name(element).is_some() {
        MAX_RECORDS_SHOWN
    } else {
        usize::MAX
    }
}

/// One record or value of `element` at `offset`, as text and fields, and
/// the offset past it; `None` for an element that isn't one of these.
pub(super) fn record(
    format: &ValueFormat<'_>,
    element: ConstructedElement,
    octets: &[u8],
    offset: usize,
) -> Option<Result<(String, Fields, usize), Error>> {
    use ConstructedElement as E;
    let with = |(text, fields): (String, Fields), end| (text, fields, end);
    Some(match element {
        E::ScHubConnection => decode_sc_hub_connection(octets, offset)
            .map(|(value, end)| with(hub_connection(format, &value), end)),
        E::ScHubFunctionConnection => decode_sc_hub_function_connection(octets, offset)
            .map(|(value, end)| with(hub_function_connection(format, &value), end)),
        E::ScDirectConnection => decode_sc_direct_connection(octets, offset)
            .map(|(value, end)| with(direct_connection(format, &value), end)),
        E::ScFailedConnectionRequest => decode_sc_failed_connection_request(octets, offset)
            .map(|(value, end)| with(failed_request(format, &value), end)),
        E::Health => {
            decode_health(octets, offset).map(|(value, end)| with(health(format, &value), end))
        }
        _ => return None,
    })
}

/// The offset past the record of `element` at `offset`, decoded but not
/// written out: a status list's records past [`MAX_RECORDS_SHOWN`].
pub(super) fn record_end(
    element: ConstructedElement,
    octets: &[u8],
    offset: usize,
) -> Result<usize, Error> {
    use ConstructedElement as E;
    match element {
        E::ScHubConnection => decode_sc_hub_connection(octets, offset).map(|(_, end)| end),
        E::ScHubFunctionConnection => {
            decode_sc_hub_function_connection(octets, offset).map(|(_, end)| end)
        }
        E::ScDirectConnection => decode_sc_direct_connection(octets, offset).map(|(_, end)| end),
        E::ScFailedConnectionRequest => {
            decode_sc_failed_connection_request(octets, offset).map(|(_, end)| end)
        }
        E::Health => decode_health(octets, offset).map(|(_, end)| end),
        _ => Err(Error::decoding(offset, "not a BACnet/SC status element")),
    }
}

/// The text of the record of `element` at `offset`, and the offset past
/// it: the element table's renderer for these elements.
pub(super) fn text(
    element: ConstructedElement,
    format: &ValueFormat<'_>,
    octets: &[u8],
    offset: usize,
) -> Result<(String, usize), Error> {
    match record(format, element, octets, offset) {
        Some(Ok((text, _, end))) => Ok((text, end)),
        Some(Err(error)) => Err(error),
        None => Err(Error::decoding(offset, "not a BACnet/SC status element")),
    }
}

/// `text` as it is shown: quoted, cut to [`MAX_PEER_TEXT_CHARS`]
/// characters with a `…` after the quotes when longer; and the text the
/// typed data keeps, cut the same way with the `…` as its last character.
pub fn peer_text(text: &str) -> (String, String) {
    match text.char_indices().nth(MAX_PEER_TEXT_CHARS) {
        None => (quote(text), text.to_string()),
        Some((at, _)) => {
            let kept = text.get(..at).unwrap_or_default();
            (format!("{}…", quote(kept)), format!("{kept}…"))
        }
    }
}

/// A peer's address: `192.0.2.7:47808`, `[2001:db8::7]:47808`, or a host
/// name, quoted and cut ([`peer_text`]), and its port; `none` for the
/// choice that names no host.
pub fn peer_address_text(address: &BACnetHostNPort) -> String {
    match &address.host {
        BACnetHostAddress::Ip(ip) => SocketAddr::new(*ip, address.port).to_string(),
        BACnetHostAddress::Name(name) => format!("{}:{}", peer_text(name).0, address.port),
        BACnetHostAddress::None => "none".into(),
    }
}

/// A VMAC as six colon-separated hex octets: `02:00:00:00:00:1a`, as
/// [`MacText`] writes a BACnet/SC MAC.
pub fn vmac_text(vmac: &[u8; 6]) -> String {
    MacText::new(Some(DataLink::Sc), vmac).to_string()
}

/// A device UUID in its 8-4-4-4-12 hex form.
pub fn uuid_text(uuid: &[u8; 16]) -> String {
    let [
        a0,
        a1,
        a2,
        a3,
        b0,
        b1,
        c0,
        c1,
        d0,
        d1,
        e0,
        e1,
        e2,
        e3,
        e4,
        e5,
    ] = *uuid;
    format!(
        "{}-{}-{}-{}-{}",
        Hex::lower(&[a0, a1, a2, a3]),
        Hex::lower(&[b0, b1]),
        Hex::lower(&[c0, c1]),
        Hex::lower(&[d0, d1]),
        Hex::lower(&[e0, e1, e2, e3, e4, e5])
    )
}

/// A connection's state by name: `connected`, `failed-to-connect`; a
/// number the enumeration doesn't name as `state 7`.
pub fn state_text(state: ScConnectionState) -> String {
    let name = kebab(state);
    if name.parse::<u32>().is_ok() {
        format!("state {name}")
    } else {
        name
    }
}

/// An error class and code: `communication:timeout`.
pub fn error_text((class, code): (ErrorClass, ErrorCode)) -> String {
    format!("{}:{}", kebab(class), kebab(code))
}

/// The fields of one record, built in wire order.
struct Record<'a>(FieldList<'a>);

impl<'a> Record<'a> {
    fn new(format: &ValueFormat<'a>) -> Self {
        Self(FieldList::new(format))
    }

    /// The connection's state, which the text names before its fields.
    fn state(&mut self, state: ScConnectionState) -> String {
        self.0
            .quiet("connection_state", named(state.to_raw(), kebab(state)));
        state_text(state)
    }

    fn when(&mut self, name: &str, label: &str, (date, time): &(Date, Time)) {
        let text = date_time(date, time);
        let datum = Datum::Constructed {
            element: "date-time".into(),
            text: text.clone(),
            fields: None,
        };
        self.0.labelled(name, label, (text, datum));
    }

    /// An error as `class:code`, its two halves as the fields `<prefix>_class`
    /// and `<prefix>_code`.
    fn error(&mut self, prefix: &str, label: &str, (class, code): (ErrorClass, ErrorCode)) {
        self.0.field(
            &format!("{prefix}_class"),
            format!("{label} {}", error_text((class, code))),
            named(class.to_raw().into(), kebab(class)),
        );
        self.0.quiet(
            &format!("{prefix}_code"),
            named(code.to_raw().into(), kebab(code)),
        );
    }

    /// A peer's string, cut and quoted ([`peer_text`]).
    fn text(&mut self, name: &str, label: &str, text: &str) {
        let (shown, kept) = peer_text(text);
        self.0.labelled(name, label, (shown, Datum::Text(kept)));
    }

    fn address(&mut self, address: &BACnetHostNPort) {
        let text = peer_address_text(address);
        let datum = match &address.host {
            BACnetHostAddress::Name(name) => {
                Datum::Text(format!("{}:{}", peer_text(name).1, address.port))
            }
            BACnetHostAddress::None => Datum::Null,
            BACnetHostAddress::Ip(_) => Datum::Text(text.clone()),
        };
        self.0.labelled("peer_address", "peer", (text, datum));
    }

    fn vmac(&mut self, vmac: &[u8; 6]) {
        let datum = Datum::Octets {
            octets: hex::encode(vmac),
        };
        self.0
            .labelled("peer_vmac", "vmac", (vmac_text(vmac), datum));
    }

    fn uuid(&mut self, uuid: &[u8; 16]) {
        let datum = Datum::Octets {
            octets: hex::encode(uuid),
        };
        self.0
            .labelled("peer_uuid", "uuid", (uuid_text(uuid), datum));
    }

    /// The error and details that may end a connection record.
    fn error_tail(&mut self, error: Option<(ErrorClass, ErrorCode)>, details: Option<&str>) {
        if let Some(error) = error {
            self.error("error", "error", error);
        }
        if let Some(details) = details {
            self.text("error_details", "details", details);
        }
    }

    fn finish(self) -> (String, Fields) {
        self.0.finish()
    }
}

/// `heading: fields`, or the heading alone when there are none.
fn headed(heading: String, (details, fields): (String, Fields)) -> (String, Fields) {
    if details.is_empty() {
        (heading, fields)
    } else {
        (format!("{heading}: {details}"), fields)
    }
}

/// A hub connection record as the rows show it, for a front end that holds
/// the record itself rather than its octets (the TUI's own hub connector):
/// `connected: connect 2026-12-11 Fri 10:00, disconnect unspecified`.
///
/// ```
/// use bacnet_ops_core::format::sc_port::hub_connection_text;
/// use bacnet_types::constructed::BACnetSCHubConnection;
///
/// assert_eq!(
///     hub_connection_text(&BACnetSCHubConnection::NEVER),
///     "not-connected: connect unspecified, disconnect unspecified"
/// );
/// ```
pub fn hub_connection_text(value: &BACnetSCHubConnection) -> String {
    let texts = super::StateTexts::default();
    let format = ValueFormat::new(
        bacnet_types::enums::ObjectType::NETWORK_PORT,
        &texts,
        super::Floats::Exact,
    );
    hub_connection(&format, value).0
}

/// SC_Primary_Hub_Connection_Status or SC_Failover_Hub_Connection_Status.
fn hub_connection(format: &ValueFormat<'_>, value: &BACnetSCHubConnection) -> (String, Fields) {
    let mut record = Record::new(format);
    let state = record.state(value.connection_state);
    record.when("connect_timestamp", "connect", &value.connect_timestamp);
    record.when(
        "disconnect_timestamp",
        "disconnect",
        &value.disconnect_timestamp,
    );
    record.error_tail(value.error, value.error_details.as_deref());
    headed(state, record.finish())
}

/// One element of SC_Hub_Function_Connection_Status.
fn hub_function_connection(
    format: &ValueFormat<'_>,
    value: &BACnetSCHubFunctionConnection,
) -> (String, Fields) {
    let mut record = Record::new(format);
    let state = record.state(value.connection_state);
    record.when("connect_timestamp", "connect", &value.connect_timestamp);
    record.when(
        "disconnect_timestamp",
        "disconnect",
        &value.disconnect_timestamp,
    );
    record.address(&value.peer_address);
    record.vmac(&value.peer_vmac);
    record.uuid(&value.peer_uuid);
    record.error_tail(value.error, value.error_details.as_deref());
    headed(state, record.finish())
}

/// One element of SC_Direct_Connect_Connection_Status. An empty URI is a
/// connection the port accepted, which the text says.
fn direct_connection(
    format: &ValueFormat<'_>,
    value: &BACnetSCDirectConnection,
) -> (String, Fields) {
    let mut record = Record::new(format);
    if value.uri.is_empty() {
        record
            .0
            .field("uri", "accepted".into(), Datum::Text(String::new()));
    } else {
        record.text("uri", "uri", &value.uri);
    }
    let state = record.state(value.connection_state);
    record.when("connect_timestamp", "connect", &value.connect_timestamp);
    record.when(
        "disconnect_timestamp",
        "disconnect",
        &value.disconnect_timestamp,
    );
    if let Some(address) = &value.peer_address {
        record.address(address);
    }
    if let Some(vmac) = &value.peer_vmac {
        record.vmac(vmac);
    }
    if let Some(uuid) = &value.peer_uuid {
        record.uuid(uuid);
    }
    record.error_tail(value.error, value.error_details.as_deref());
    headed(state, record.finish())
}

/// One element of SC_Failed_Connection_Requests.
fn failed_request(
    format: &ValueFormat<'_>,
    value: &BACnetSCFailedConnectionRequest,
) -> (String, Fields) {
    let mut record = Record::new(format);
    record.when("timestamp", "at", &value.timestamp);
    record.address(&value.peer_address);
    if let Some(vmac) = &value.peer_vmac {
        record.vmac(vmac);
    }
    if let Some(uuid) = &value.peer_uuid {
        record.uuid(uuid);
    }
    record.error_tail(Some(value.error), value.error_details.as_deref());
    record.finish()
}

/// Current_Health or Command_Validation_Result.
fn health(format: &ValueFormat<'_>, value: &BACnetHealth) -> (String, Fields) {
    let mut record = Record::new(format);
    record.when("timestamp", "at", &value.timestamp);
    record.error("result", "result", value.result);
    if let Some(property) = value.property {
        record.0.labelled(
            "property",
            "property",
            (kebab(property), named(property.to_raw(), kebab(property))),
        );
    }
    if let Some(details) = &value.details {
        record.text("details", "details", details);
    }
    record.finish()
}

/// Each record of `data`, `element`'s, as typed data with its fields, the
/// first [`records_shown`] of them, and how many there are; `None` when
/// `element` isn't one of these, `data` is empty, or a record doesn't
/// decode.
pub(super) fn data(
    format: &ValueFormat<'_>,
    element: ConstructedElement,
    data: &[u8],
) -> Option<(Vec<Datum>, usize)> {
    let kind = element_name(element)?;
    if data.is_empty() {
        return None;
    }
    let shown = records_shown(element);
    let mut items = Vec::new();
    let ends = bacnet_encoding::constructed::split_elements(data, |octets, offset| {
        if items.len() >= shown {
            return record_end(element, octets, offset);
        }
        let Some(decoded) = record(format, element, octets, offset) else {
            return Err(Error::decoding(offset, "not a BACnet/SC status element"));
        };
        let (text, fields, end) = decoded?;
        items.push(Datum::Constructed {
            element: kind.into(),
            text,
            fields: Some(fields),
        });
        Ok(end)
    })?;
    Some((items, ends.len()))
}

/// What a BACnet/SC port's Command_Validation_Result says of the last
/// VALIDATE_CHANGES written to its Command (#2852): whether the changes
/// waiting on the port passed, and why not. [`Verdict::of`] reads it from
/// the value's octets; a value that isn't one BACnetHealth keeps them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The changes passed: the result is OBJECT and SUCCESS.
    Passed(BACnetHealth),
    /// They didn't: the result's class and code say why, and its property
    /// and details, when the device gives them, where.
    Failed(BACnetHealth),
    /// The value isn't one BACnetHealth: its octets, as read.
    Undecoded(Vec<u8>),
}

impl Verdict {
    /// The verdict `octets`, a Command_Validation_Result as read, hold.
    pub fn of(octets: &[u8]) -> Self {
        match decode_health(octets, 0) {
            Ok((health, end)) if end == octets.len() => {
                match health.result == (ErrorClass::OBJECT, ErrorCode::SUCCESS) {
                    true => Self::Passed(health),
                    false => Self::Failed(health),
                }
            }
            _ => Self::Undecoded(octets.to_vec()),
        }
    }

    /// Whether the changes passed.
    pub fn passed(&self) -> bool {
        matches!(self, Self::Passed(_))
    }

    /// The value, when it decoded.
    pub fn health(&self) -> Option<&BACnetHealth> {
        match self {
            Self::Passed(health) | Self::Failed(health) => Some(health),
            Self::Undecoded(_) => None,
        }
    }
}

impl core::fmt::Display for Verdict {
    /// `passed`, or `failed`, then the value as a read shows it; or
    /// `undecoded` and the octets in hex. A device's details are cut and
    /// quoted as in a read.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let texts = super::StateTexts::default();
        let format = ValueFormat::new(
            bacnet_types::enums::ObjectType::NETWORK_PORT,
            &texts,
            super::Floats::Display,
        );
        match self {
            Self::Passed(value) => write!(f, "passed: {}", health(&format, value).0),
            Self::Failed(value) => write!(f, "failed: {}", health(&format, value).0),
            Self::Undecoded(octets) => write!(f, "undecoded: {}", Hex::lower(octets)),
        }
    }
}

#[cfg(test)]
#[path = "sc_port_tests.rs"]
mod tests;
