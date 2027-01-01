//! The BVLC message codec of BACnet/SC (Secure Connect), ASHRAE 135-2020
//! Annex AB.2: the wire format of the messages a node and a hub exchange
//! over a WebSocket, and nothing above it. Sockets, TLS, connection state and
//! timers belong to the layer that uses it, such as `bacnet-transport`.
//!
//! BACnet/SC uses WebSocket binary messages. Each message contains a BVLC-SC
//! header followed by optional payload data.
//!
//! Wire format:
//! ```text
//! [bvlc_function] [control] [msg_id(2)] [orig_vmac(6)?] [dest_vmac(6)?] [dest_opts?]
//! [data_opts?] [payload...]
//! ```
//!
//! - [`decode_sc_message`] reads any octets into an [`ScMessage`], or an
//!   error that names the offset; it never panics. The message's payload is
//!   a slice of the octets it was read from, not a copy.
//!   [`encode_sc_message`] writes one into a `BytesMut` and cannot fail: a
//!   header option that the wire cannot carry is refused when it is built,
//!   by [`ScOption::new`].
//! - [`decode_sc_bvlc_result`] reads a BVLC-Result's payload.
//!
//! The checks `bacnet-transport` runs on a decoded message before it acts on
//! it live here too, in a hidden `admission` module. It is not a stable API:
//! its shape is settled with the BACnet/SC node core (#2995).
//!
//! # `no_std` and allocation
//!
//! The crate is `#![no_std]` and needs a global allocator; it has no
//! features to choose between. Decoding allocates only for header options:
//! each option's data is copied into a `Vec`, at most 64 options a list.
//! The payload shares the input's allocation, so it keeps the whole input
//! alive for as long as it lives: copy it
//! (`Bytes::copy_from_slice(&message.payload)`) before keeping it beyond the
//! input's own lifetime, when the input may be much larger than the payload
//! or belongs to a buffer that is reused. [`decode_sc_bvlc_result`] copies a
//! NAK's error details into a `String`. Encoding grows the caller's
//! `BytesMut`. The hidden
//! admission checks allocate only to build a refusal. `bytes` needs atomic
//! compare-and-swap, which on ARMv6-M the final program supplies through
//! `portable-atomic`; this crate chooses no backend.
//!
//! # Example
//!
//! ```
//! use bacnet_sc_codec::{ScFunction, ScMessage, decode_sc_message, encode_sc_message};
//! use bytes::{Bytes, BytesMut};
//!
//! let message = ScMessage {
//!     function: ScFunction::EncapsulatedNpdu,
//!     message_id: 0x1234,
//!     originating_vmac: None,
//!     destination_vmac: Some([0x02, 0, 0, 0, 0, 0x07]),
//!     dest_options: Vec::new(),
//!     data_options: Vec::new(),
//!     payload: Bytes::from_static(&[0x01, 0x00]),
//! };
//! let mut wire = BytesMut::new();
//! encode_sc_message(&mut wire, &message);
//! assert_eq!(wire[..4], [0x01, 0x04, 0x12, 0x34]);
//! assert_eq!(decode_sc_message(&wire.freeze())?, message);
//! # Ok::<(), bacnet_types::error::Error>(())
//! ```

// Tests build with std, for its prelude; every other build is no_std.
#![cfg_attr(not(test), no_std)]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]
// The crate reads frames off the wire, so nothing it reads may make it
// panic (#2916): no unchecked index or slice, no unwrap, expect or panic!,
// and no arithmetic that can overflow. A site that can't panic says why in
// an allow. Tests may do all of these.
#![deny(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects
)]
#![cfg_attr(
    test,
    allow(
        clippy::indexing_slicing,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::arithmetic_side_effects
    )
)]

extern crate alloc;

use alloc::vec::Vec;

use bacnet_types::error::Error;
use bytes::{BufMut, Bytes, BytesMut};

mod address_resolution;
mod advertisement;
mod connect;
mod control;
mod npdu;
mod proprietary;
mod result;

/// Wire fixtures for the receive paths' tests: malformed heartbeat and
/// Disconnect messages with the refusal each draws. Not a stable API; only
/// the `test-support` feature makes it reachable from outside the crate.
#[cfg(any(test, feature = "test-support"))]
pub mod heartbeat_test_support;

/// Wire fixtures for the receive paths' tests: Connect messages, valid and
/// malformed, with the refusal each draws. Not a stable API; only the
/// `test-support` feature makes it reachable from outside the crate.
#[cfg(any(test, feature = "test-support"))]
pub mod connect_test_support;

pub use result::{ScBvlcResult, decode_sc_bvlc_result};

/// Not a stable API: the receive-admission checks `bacnet-transport`'s node
/// and hub run on a decoded message before acting on it (Annex AB.2 and
/// AB.3.1.5). The module exists for that crate and its fuzz target, and is
/// reshaped with the BACnet/SC node core (step S2 of #2995; the planned
/// shape is in `docs/design/sans-io-cores.md`, section 2).
///
/// Each `*_message_error` check looks at the functions it names and passes
/// every other; it gives the error code a malformed message draws, or `None`.
/// [`validate_control`](admission::validate_control) and
/// [`validate_connect_request`](admission::validate_connect_request) go one
/// step further and build the BVLC-Result NAK to send back, when one may be sent.
// Hidden because its shape is not settled: the BACnet/SC node core will design
// it (#2995, #3189), and until then only `bacnet-transport` uses it.
#[doc(hidden)]
pub mod admission {
    pub use super::address_resolution::{address_resolution_message_error, is_valid_wss_uri};
    pub use super::advertisement::advertisement_message_error;
    pub use super::connect::{connect_message_error, validate_connect_request};
    pub use super::control::{ControlRecipient, control_envelope_error, validate_control};
    pub use super::npdu::missing_npdu_payload;
    pub use super::proprietary::proprietary_message_error;

    /// The marker of the first Must-Understand destination option in the
    /// wire octets `data`, which the decoded options don't keep, or `None`
    /// when there is none or the octets end first.
    pub fn first_must_understand_destination_option_marker(data: &[u8]) -> Option<u8> {
        super::first_must_understand_destination_option_marker(data)
    }
}

/// BACnet/SC hub WebSocket subprotocol (Annex AB.7.1).
pub const BACNET_SC_HUB_SUBPROTOCOL: &str = "hub.bsc.bacnet.org";

/// BACnet/SC direct-connection WebSocket subprotocol (Annex AB.7.1).
pub const BACNET_SC_DIRECT_SUBPROTOCOL: &str = "dc.bsc.bacnet.org";

/// BACnet/SC BVLC function codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ScFunction {
    /// BVLC-Result
    Result = 0x00,
    /// Encapsulated-NPDU — carries BACnet NPDU data.
    EncapsulatedNpdu = 0x01,
    /// Address-Resolution — asks a node for its direct-connect WebSocket URIs.
    AddressResolution = 0x02,
    /// Address-Resolution-ACK — reply listing those direct-connect URIs.
    AddressResolutionAck = 0x03,
    /// Advertisement — reports hub status, direct-connect support and size limits.
    Advertisement = 0x04,
    /// Advertisement-Solicitation — prompts a node to send an Advertisement.
    AdvertisementSolicitation = 0x05,
    /// Connect-Request — initiator's bid to open a hub or direct connection.
    ConnectRequest = 0x06,
    /// Connect-Accept — the accepting peer's yes to a Connect-Request.
    ConnectAccept = 0x07,
    /// Disconnect-Request — asks the peer to close the connection cleanly.
    DisconnectRequest = 0x08,
    /// Disconnect-ACK — confirms a Disconnect-Request.
    DisconnectAck = 0x09,
    /// Heartbeat-Request — liveness probe for an otherwise idle connection.
    HeartbeatRequest = 0x0A,
    /// Heartbeat-ACK — answers a Heartbeat-Request to show the link is up.
    HeartbeatAck = 0x0B,
    /// Proprietary-Message
    ProprietaryMessage = 0x0C,
    /// Unknown function code.
    Unknown(u8),
}

impl ScFunction {
    /// Map a wire function-code octet to an `ScFunction`; unassigned values become `Unknown`.
    pub fn from_raw(val: u8) -> Self {
        match val {
            0x00 => Self::Result,
            0x01 => Self::EncapsulatedNpdu,
            0x02 => Self::AddressResolution,
            0x03 => Self::AddressResolutionAck,
            0x04 => Self::Advertisement,
            0x05 => Self::AdvertisementSolicitation,
            0x06 => Self::ConnectRequest,
            0x07 => Self::ConnectAccept,
            0x08 => Self::DisconnectRequest,
            0x09 => Self::DisconnectAck,
            0x0A => Self::HeartbeatRequest,
            0x0B => Self::HeartbeatAck,
            0x0C => Self::ProprietaryMessage,
            v => Self::Unknown(v),
        }
    }

    /// Wire function-code octet for this function (the original value for `Unknown`).
    pub fn to_raw(self) -> u8 {
        match self {
            Self::Result => 0x00,
            Self::EncapsulatedNpdu => 0x01,
            Self::AddressResolution => 0x02,
            Self::AddressResolutionAck => 0x03,
            Self::Advertisement => 0x04,
            Self::AdvertisementSolicitation => 0x05,
            Self::ConnectRequest => 0x06,
            Self::ConnectAccept => 0x07,
            Self::DisconnectRequest => 0x08,
            Self::DisconnectAck => 0x09,
            Self::HeartbeatRequest => 0x0A,
            Self::HeartbeatAck => 0x0B,
            Self::ProprietaryMessage => 0x0C,
            Self::Unknown(v) => v,
        }
    }
}

/// BVLC-SC control flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScControl {
    /// Originating Virtual Address present.
    pub has_originating_vmac: bool,
    /// Destination Virtual Address present.
    pub has_destination_vmac: bool,
    /// Destination options present.
    pub has_dest_options: bool,
    /// Data options present.
    pub has_data_options: bool,
}

impl ScControl {
    /// Reserved bits in the control byte. Annex AB.2.2 requires them to be zero.
    const RESERVED_MASK: u8 = 0xF0;

    /// Encode control flags to a byte. Bits 7-4 are reserved (zero); bits 3-0 carry the flags.
    pub fn to_byte(self) -> u8 {
        let mut b = 0u8;
        if self.has_originating_vmac {
            b |= 0x08; // bit 3
        }
        if self.has_destination_vmac {
            b |= 0x04; // bit 2
        }
        if self.has_dest_options {
            b |= 0x02; // bit 1
        }
        if self.has_data_options {
            b |= 0x01; // bit 0
        }
        b
    }

    /// Return true when reserved control bits are clear.
    pub fn has_valid_reserved_bits(b: u8) -> bool {
        b & Self::RESERVED_MASK == 0
    }

    /// Decode control flags from a byte.
    pub fn from_byte(b: u8) -> Self {
        Self {
            has_originating_vmac: b & 0x08 != 0, // bit 3
            has_destination_vmac: b & 0x04 != 0, // bit 2
            has_dest_options: b & 0x02 != 0,     // bit 1
            has_data_options: b & 0x01 != 0,     // bit 0
        }
    }
}

/// Virtual MAC address (6 bytes).
pub type Vmac = [u8; 6];

/// Broadcast VMAC (all 0xFF).
pub const BROADCAST_VMAC: Vmac = [0xFF; 6];

/// Unknown/uninitialized VMAC (all 0x00).
pub const UNKNOWN_VMAC: Vmac = [0x00; 6];

/// Check if a VMAC is the broadcast address (all 0xFF).
pub fn is_broadcast_vmac(vmac: &Vmac) -> bool {
    *vmac == BROADCAST_VMAC
}

/// Check if a VMAC has the Clause H.7.3 Random-48 shape.
///
/// The only fixed part of a Random-48 VMAC is the low nibble of its first
/// octet, which is always X'2' (B'0010'). The other 44 bits are random, so
/// that nibble is all this check can test.
pub fn is_valid_random48_vmac(vmac: &Vmac) -> bool {
    vmac[0] & 0x0F == 0x02
}

/// A single BACnet/SC header option.
///
/// Every `ScOption` fits the wire: [`ScOption::new`] refuses a type or a
/// data length the option's header cannot state, and the fields are private,
/// so [`encode_sc_message`] never has one to clamp or mask.
///
/// ```
/// use bacnet_sc_codec::ScOption;
///
/// let option = ScOption::new(31, false, vec![0x12, 0x34])?;
/// assert_eq!((option.option_type(), option.must_understand()), (31, false));
/// assert_eq!(option.data(), [0x12, 0x34]);
/// assert!(ScOption::new(0, false, Vec::new()).is_err());
/// assert!(ScOption::new(32, false, Vec::new()).is_err());
/// assert!(ScOption::new(1, false, vec![0; 65_536]).is_err());
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScOption {
    option_type: u8,
    must_understand: bool,
    data: Vec<u8>,
}

impl ScOption {
    /// The most data octets one option carries: what its two-octet length
    /// field can state.
    pub const MAX_DATA_LEN: usize = 65_535;

    /// An option of `option_type` carrying `data`, which may be empty.
    ///
    /// # Errors
    ///
    /// [`Error::Range`] when `option_type` is outside 1 to 31, the values
    /// the five-bit type field carries besides the reserved zero, or when
    /// `data` is longer than [`MAX_DATA_LEN`](Self::MAX_DATA_LEN) octets.
    /// Nothing is clamped or masked to fit.
    pub fn new(option_type: u8, must_understand: bool, data: Vec<u8>) -> Result<Self, Error> {
        if !is_valid_sc_option_type(option_type) {
            return Err(Error::range("SC option type outside 1..=31"));
        }
        if data.len() > Self::MAX_DATA_LEN {
            return Err(Error::range("SC option data over 65,535 octets"));
        }
        Ok(Self {
            option_type,
            must_understand,
            data,
        })
    }

    /// Option type, 1 to 31.
    pub fn option_type(&self) -> u8 {
        self.option_type
    }

    /// Whether the recipient must understand this option or reject the message.
    pub fn must_understand(&self) -> bool {
        self.must_understand
    }

    /// Option data; empty for an option with none.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The option's data, taken out of it.
    pub fn into_data(self) -> Vec<u8> {
        self.data
    }
}

fn is_valid_sc_option_type(option_type: u8) -> bool {
    (1..=31).contains(&option_type)
}

/// A decoded BACnet/SC BVLC message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScMessage {
    /// BVLC function this message carries.
    pub function: ScFunction,
    /// Message identifier, echoed by the peer in its reply.
    pub message_id: u16,
    /// Originating VMAC, or `None` when the header omits it.
    pub originating_vmac: Option<Vmac>,
    /// Destination VMAC, or `None` when the header omits it.
    pub destination_vmac: Option<Vmac>,
    /// Destination options (TLV-encoded).
    pub dest_options: Vec<ScOption>,
    /// Data options (TLV-encoded).
    pub data_options: Vec<ScOption>,
    /// Payload data (NPDU for EncapsulatedNpdu, function-specific otherwise).
    pub payload: Bytes,
}

/// Minimum BVLC-SC header: function(1) + control(1) + message_id(2) = 4.
const SC_MIN_HEADER: usize = 4;

/// Encode a BACnet/SC BVLC message into the buffer.
///
/// It cannot fail: [`ScOption::new`] has already refused any option whose
/// type or data length the wire cannot state, and the payload is written as
/// it is. Whether the whole message fits a peer's limits is the sender's to
/// check.
pub fn encode_sc_message(buf: &mut BytesMut, msg: &ScMessage) {
    let control = ScControl {
        has_originating_vmac: msg.originating_vmac.is_some(),
        has_destination_vmac: msg.destination_vmac.is_some(),
        has_dest_options: !msg.dest_options.is_empty(),
        has_data_options: !msg.data_options.is_empty(),
    };

    // Header
    buf.put_u8(msg.function.to_raw());
    buf.put_u8(control.to_byte());
    buf.put_u16(msg.message_id);

    // Optional VMACs
    if let Some(ref vmac) = msg.originating_vmac {
        buf.put_slice(vmac);
    }
    if let Some(ref vmac) = msg.destination_vmac {
        buf.put_slice(vmac);
    }

    // Destination options
    if !msg.dest_options.is_empty() {
        encode_sc_options(buf, &msg.dest_options);
    }

    // Data options
    if !msg.data_options.is_empty() {
        encode_sc_options(buf, &msg.data_options);
    }

    // Payload
    buf.put_slice(&msg.payload);
}

/// Encode SC header options.
fn encode_sc_options(buf: &mut BytesMut, options: &[ScOption]) {
    let mut options = options.iter().peekable();
    while let Some(opt) = options.next() {
        let more_follows = options.peek().is_some();
        let has_data = !opt.data.is_empty();
        let mut marker = opt.option_type & 0x1F; // bits 4..0
        if more_follows {
            marker |= 0x80; // bit 7
        }
        if opt.must_understand {
            marker |= 0x40; // bit 6
        }
        if has_data {
            marker |= 0x20; // bit 5 (Header Data Flag)
        }
        buf.put_u8(marker);
        if has_data {
            // `ScOption::new` is the only way to build one, and it refuses
            // longer data, so this is the length itself.
            debug_assert!(
                opt.data.len() <= ScOption::MAX_DATA_LEN,
                "ScOption::new admits no data longer than the length field states"
            );
            let data_len = u16::try_from(opt.data.len()).unwrap_or(u16::MAX);
            buf.put_u16(data_len);
            buf.put_slice(&opt.data);
        }
    }
}

/// Decode a BACnet/SC BVLC message from the octets of one WebSocket binary
/// message.
///
/// The payload of the result is a slice of `wire`, sharing its allocation,
/// not a copy: decoding a relayed NPDU costs a reference count, whatever
/// its length. It therefore keeps all of `wire`'s allocation alive while it
/// lives; see the crate's note on allocation for when to copy it. A caller
/// with borrowed octets passes `&Bytes::copy_from_slice(octets)`.
pub fn decode_sc_message(wire: &Bytes) -> Result<ScMessage, Error> {
    let data: &[u8] = wire;
    let Some(&[function, control, id_high, id_low]) = data.first_chunk::<SC_MIN_HEADER>() else {
        return Err(Error::decoding(0, "BACnet/SC message too short"));
    };

    let function = ScFunction::from_raw(function);
    if !ScControl::has_valid_reserved_bits(control) {
        return Err(Error::decoding(1, "reserved BACnet/SC control bits set"));
    }
    let control = ScControl::from_byte(control);
    let message_id = u16::from_be_bytes([id_high, id_low]);

    let mut offset = SC_MIN_HEADER;

    // Originating VMAC
    let originating_vmac = if control.has_originating_vmac {
        Some(decode_vmac(
            data,
            &mut offset,
            "truncated originating VMAC",
        )?)
    } else {
        None
    };

    // Destination VMAC
    let destination_vmac = if control.has_destination_vmac {
        Some(decode_vmac(
            data,
            &mut offset,
            "truncated destination VMAC",
        )?)
    } else {
        None
    };

    // Decode destination options and data options (TLV-encoded, variable length)
    let dest_options = if control.has_dest_options {
        decode_sc_options(data, &mut offset)?
    } else {
        Vec::new()
    };
    let data_options = if control.has_data_options {
        decode_sc_options(data, &mut offset)?
    } else {
        Vec::new()
    };

    // Remaining data is payload. Every field before it was read from
    // `data`, so the offset is within it; the check keeps `slice`, which
    // panics on a range outside the buffer, from ever seeing one. An empty
    // payload shares nothing.
    let payload = if offset < wire.len() {
        wire.slice(offset..)
    } else {
        Bytes::new()
    };

    Ok(ScMessage {
        function,
        message_id,
        originating_vmac,
        destination_vmac,
        dest_options,
        data_options,
        payload,
    })
}

/// The six-octet VMAC at `offset`, which moves past it, or `truncated` at
/// `offset` when `data` ends first.
fn decode_vmac(data: &[u8], offset: &mut usize, truncated: &'static str) -> Result<[u8; 6], Error> {
    let vmac = data
        .get(*offset..)
        .and_then(<[u8]>::first_chunk::<6>)
        .ok_or_else(|| Error::decoding(*offset, truncated))?;
    // Within `data`, as the six octets were there.
    *offset = offset.saturating_add(6);
    Ok(*vmac)
}

/// Decode SC header options.
fn decode_sc_options(data: &[u8], offset: &mut usize) -> Result<Vec<ScOption>, Error> {
    const MAX_SC_OPTIONS: usize = 64;
    let mut options = Vec::new();
    loop {
        let marker_offset = *offset;
        let Some(&marker) = data.get(marker_offset) else {
            return Err(Error::decoding(marker_offset, "SC option truncated"));
        };
        let option_type = marker & 0x1F; // bits 4..0
        let must_understand = marker & 0x40 != 0; // bit 6
        let has_data = marker & 0x20 != 0; // bit 5
        let more_follows = marker & 0x80 != 0; // bit 7
        // Each step stays within `data`, as the octets it passes were there.
        *offset = marker_offset.saturating_add(1);

        if !is_valid_sc_option_type(option_type) {
            return Err(Error::decoding(marker_offset, "invalid SC option type 0"));
        }

        let option_data = if has_data {
            let Some(&[high, low]) = data.get(*offset..).and_then(<[u8]>::first_chunk::<2>) else {
                return Err(Error::decoding(*offset, "SC option length truncated"));
            };
            let length = usize::from(u16::from_be_bytes([high, low]));
            *offset = offset.saturating_add(2);
            let Some(d) = data.get(*offset..).and_then(|rest| rest.get(..length)) else {
                return Err(Error::decoding(*offset, "SC option data truncated"));
            };
            *offset = offset.saturating_add(length);
            d.to_vec()
        } else {
            Vec::new()
        };

        if options.len() >= MAX_SC_OPTIONS {
            return Err(Error::decoding(*offset, "too many SC options"));
        }
        options.push(ScOption {
            option_type,
            must_understand,
            data: option_data,
        });
        if !more_follows {
            break;
        }
    }
    Ok(options)
}

/// Reads the wire marker because [`ScOption`] does not retain chain position or
/// an empty Header Data field after decoding.
fn first_must_understand_destination_option_marker(data: &[u8]) -> Option<u8> {
    let &[_, control, _, _] = data.first_chunk::<SC_MIN_HEADER>()?;
    if !ScControl::has_valid_reserved_bits(control) {
        return None;
    }

    let control = ScControl::from_byte(control);
    if !control.has_dest_options {
        return None;
    }

    let mut offset = SC_MIN_HEADER;
    if control.has_originating_vmac {
        offset = offset.checked_add(6)?;
    }
    if control.has_destination_vmac {
        offset = offset.checked_add(6)?;
    }

    loop {
        let marker = *data.get(offset)?;
        if !is_valid_sc_option_type(marker & 0x1F) {
            return None;
        }
        offset = offset.checked_add(1)?;

        if marker & 0x20 != 0 {
            let &[high, low] = data.get(offset..)?.first_chunk::<2>()?;
            let length = usize::from(u16::from_be_bytes([high, low]));
            offset = offset.checked_add(2)?.checked_add(length)?;
            if offset > data.len() {
                return None;
            }
        }

        if marker & 0x40 != 0 {
            return Some(marker);
        }
        if marker & 0x80 == 0 {
            return None;
        }
    }
}

#[cfg(test)]
mod option_tests;
#[cfg(test)]
mod tests;
