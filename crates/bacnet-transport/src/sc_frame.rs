//! BACnet/SC (Secure Connect) frame encode/decode per Addendum bj / ASHRAE 135-2020 Annex AB.
//!
//! BACnet/SC uses WebSocket binary messages. Each message contains a BVLC-SC
//! header followed by optional payload data.
//!
//! Wire format:
//! ```text
//! [bvlc_function] [control] [msg_id(2)] [orig_vmac(6)?] [dest_vmac(6)?] [dest_opts?]
//! [data_opts?] [payload...]
//! ```

use bacnet_types::error::Error;
use bytes::{BufMut, Bytes, BytesMut};

mod address_resolution;
mod advertisement;
mod connect;
mod control;
mod npdu;
mod proprietary;
mod result;

pub(crate) use address_resolution::{address_resolution_message_error, is_valid_wss_uri};
pub(crate) use advertisement::advertisement_message_error;
pub(crate) use proprietary::proprietary_message_error;

pub(crate) use connect::connect_message_error;
#[cfg(feature = "sc-tls")]
pub(crate) use connect::validate_connect_request;
pub(crate) use control::{ControlRecipient, control_envelope_error, validate_control};
pub(crate) use npdu::missing_npdu_payload;

#[cfg(test)]
pub(crate) mod heartbeat_test_support;

#[cfg(test)]
pub(crate) mod connect_test_support;

pub use result::{ScBvlcResult, decode_sc_bvlc_result};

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScOption {
    /// Option type (bits 4..0, values 1..31).
    pub option_type: u8,
    /// If true, recipient must understand this option or reject the message.
    pub must_understand: bool,
    /// Option data (variable length). Empty for options with no data.
    pub data: Vec<u8>,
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
    for (i, opt) in options.iter().enumerate() {
        let more_follows = i + 1 < options.len();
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
            debug_assert!(
                opt.data.len() <= u16::MAX as usize,
                "SC option data too large"
            );
            let data_len = (opt.data.len() as u64).min(u16::MAX as u64) as u16;
            buf.put_u16(data_len);
            buf.put_slice(&opt.data);
        }
    }
}

/// Decode a BACnet/SC BVLC message from raw bytes.
pub fn decode_sc_message(data: &[u8]) -> Result<ScMessage, Error> {
    if data.len() < SC_MIN_HEADER {
        return Err(Error::decoding(0, "BACnet/SC message too short"));
    }

    let function = ScFunction::from_raw(data[0]);
    if !ScControl::has_valid_reserved_bits(data[1]) {
        return Err(Error::decoding(1, "reserved BACnet/SC control bits set"));
    }
    let control = ScControl::from_byte(data[1]);
    let message_id = u16::from_be_bytes([data[2], data[3]]);

    let mut offset = SC_MIN_HEADER;

    // Originating VMAC
    let originating_vmac = if control.has_originating_vmac {
        if data.len() < offset + 6 {
            return Err(Error::decoding(offset, "truncated originating VMAC"));
        }
        let mut vmac = [0u8; 6];
        vmac.copy_from_slice(&data[offset..offset + 6]);
        offset += 6;
        Some(vmac)
    } else {
        None
    };

    // Destination VMAC
    let destination_vmac = if control.has_destination_vmac {
        if data.len() < offset + 6 {
            return Err(Error::decoding(offset, "truncated destination VMAC"));
        }
        let mut vmac = [0u8; 6];
        vmac.copy_from_slice(&data[offset..offset + 6]);
        offset += 6;
        Some(vmac)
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

    // Remaining data is payload
    let payload = Bytes::copy_from_slice(&data[offset..]);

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

/// Decode SC header options.
fn decode_sc_options(data: &[u8], offset: &mut usize) -> Result<Vec<ScOption>, Error> {
    const MAX_SC_OPTIONS: usize = 64;
    let mut options = Vec::new();
    loop {
        if *offset >= data.len() {
            return Err(Error::decoding(*offset, "SC option truncated"));
        }
        let marker = data[*offset];
        let option_type = marker & 0x1F; // bits 4..0
        let must_understand = marker & 0x40 != 0; // bit 6
        let has_data = marker & 0x20 != 0; // bit 5
        let more_follows = marker & 0x80 != 0; // bit 7
        *offset += 1;

        if !is_valid_sc_option_type(option_type) {
            return Err(Error::decoding(*offset - 1, "invalid SC option type 0"));
        }

        let option_data = if has_data {
            if *offset + 2 > data.len() {
                return Err(Error::decoding(*offset, "SC option length truncated"));
            }
            let length = u16::from_be_bytes([data[*offset], data[*offset + 1]]) as usize;
            *offset += 2;
            if *offset + length > data.len() {
                return Err(Error::decoding(*offset, "SC option data truncated"));
            }
            let d = data[*offset..*offset + length].to_vec();
            *offset += length;
            d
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
pub(crate) fn first_must_understand_destination_option_marker(data: &[u8]) -> Option<u8> {
    if data.len() < SC_MIN_HEADER || !ScControl::has_valid_reserved_bits(data[1]) {
        return None;
    }

    let control = ScControl::from_byte(data[1]);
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
            let length_bytes = data.get(offset..offset.checked_add(2)?)?;
            let length = u16::from_be_bytes([length_bytes[0], length_bytes[1]]) as usize;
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
mod tests;
