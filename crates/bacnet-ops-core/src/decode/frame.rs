//! One frame of any link the stack taps, read as far as its list row needs:
//! the link message, the network layer and the APDU's header.
//!
//! The link layers each wrap the NPDU differently, so [`link`] finds the
//! NPDU and what the link says around it; the network and application
//! layers are the same everywhere and go through [`super::decode_npdu_layer`].
//! [`summarize_npdu`] reads an NPDU given without its link.

use std::net::{SocketAddr, SocketAddrV6};
use std::ops::Range;

use crate::format::sc_port::vmac_text as vmac_text_sc;
use crate::target::routed_station;
use bacnet_bip_codec::ipv6::{Bip6Vmac, Bvll6, Bvll6Error};
use bacnet_bip_codec::{
    BvlcFunction, BvlcResultCode, Bvll, BvllError, BvllFrame, MAX_BVLL_LENGTH, address_to_octets,
};
use bacnet_mstp_codec::{
    FrameError, FrameType, MAX_COBS_FRAME_LENGTH, decode_frame, decode_frame_in_place,
};
use bacnet_sc_codec::{
    ScBvlcResult, ScFunction, decode_sc_bvlc_result, decode_sc_message, is_broadcast_vmac,
};
use bacnet_types::MacAddr;
use bacnet_types::data_link::DataLink;
use bacnet_types::enums::ErrorCode;
use bacnet_types::mac_text::MacText;
use bytes::Bytes;

use super::decode_npdu_layer;

/// A routed address as the capture shows it: a station in the target
/// syntax, `2:0x05`, and a broadcast on a network (an empty MAC), which
/// names no station, as `2:*`.
fn routed(network: u16, mac: &[u8]) -> String {
    routed_station(network, mac).unwrap_or_else(|| format!("{network}:*"))
}

/// The link a frame was captured on, which decides how its octets are read.
///
/// Non-exhaustive: more links can join (BACnet Ethernet, Clause 7, is the
/// next one the stack taps), so a `match` outside this crate needs a
/// wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Framing {
    /// A B/IP BVLL message, the UDP payload (Annex J).
    Bip,
    /// A B/IPv6 BVLL message, the UDP payload (Annex U).
    Bip6,
    /// A BVLC-SC message, the WebSocket payload (Annex AB). Only an SC
    /// session (`sc-tls`) captures one.
    Sc,
    /// An MS/TP frame, preamble to CRC (Clause 9.3).
    Mstp,
}

impl Framing {
    /// The short name the capture list shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::Bip => "BIP",
            Self::Bip6 => "BIP6",
            Self::Sc => "SC",
            Self::Mstp => "MSTP",
        }
    }

    /// The most octets one frame of this link can hold, so a caller can
    /// refuse longer input before decoding it.
    ///
    /// B/IP and B/IPv6: the largest message the BVLL's 16-bit Length field
    /// can state. BACnet/SC: the stack has no fixed message limit (each
    /// node advertises its own in the Advertisement's two-octet Maximum
    /// BVLC Length, Annex AB), so the same 16-bit bound. MS/TP: the longest frame whose header passes, a COBS-encoded
    /// one of the largest Length.
    #[must_use]
    pub const fn max_frame_length(self) -> usize {
        match self {
            Self::Bip | Self::Bip6 | Self::Sc => MAX_BVLL_LENGTH,
            Self::Mstp => MAX_COBS_FRAME_LENGTH,
        }
    }
}

/// What the capture list shows of a frame, read from its headers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct FrameSummary {
    /// The link message: a BVLC function or an MS/TP frame type, in kebab
    /// case (`original-unicast-npdu`, `token`), or `malformed`. Not the data
    /// link itself, which the caller names with [`Framing`].
    pub link_message: String,
    /// A link or network broadcast.
    pub broadcast: bool,
    /// The link's own source and destination, where the frame names them
    /// (MS/TP stations, B/IPv6 and BACnet/SC VMACs).
    pub link_source: Option<String>,
    /// See [`link_source`](Self::link_source).
    pub link_destination: Option<String>,
    /// The originating node's IP address and UDP port, as a BBMD wrote them
    /// into a message it forwarded: a B/IP Forwarded-NPDU (Annex J.2.5), or
    /// a B/IPv6 Forwarded-NPDU or Forwarded-Address-Resolution (Annex U.2.9,
    /// U.2.5). The forwarding peer itself is not in the octets.
    pub original_source: Option<String>,
    /// SNET, when a router added one.
    pub snet: Option<u16>,
    /// DNET, for a routed or globally broadcast NPDU.
    pub dnet: Option<u16>,
    /// The network-layer message type, for a network message.
    pub network_message: Option<String>,
    /// The APDU type, such as `Confirmed-Request`.
    pub pdu: Option<String>,
    /// The APDU's invoke ID.
    pub invoke_id: Option<u8>,
    /// The service, without `-ACK` or `-Error`.
    pub service: Option<String>,
    /// What went wrong: an Error, Reject or Abort, a NAK, a frame that
    /// doesn't decode.
    pub problem: Option<String>,
    /// A link, NPDU or APDU header decode failure. Unlike [`Self::problem`],
    /// this is absent for a successfully decoded protocol refusal.
    /// Service payloads are not exhaustively validated by this summary.
    pub parse_error: Option<String>,
    /// The device instance an I-Am announces.
    pub device: Option<u32>,
    /// SNET and SADR as a routed target, `2:0x7F000001C335`.
    pub routed_source: Option<String>,
    /// DNET and DADR the same way; `2:*` for a broadcast on network 2.
    pub routed_destination: Option<String>,
}

/// An enumeration's name as the TUI writes it: `READ_PROPERTY` and
/// `EncapsulatedNpdu` become `read-property` and `encapsulated-npdu`.
pub fn kebab(name: impl std::fmt::Display) -> String {
    let mut out = String::new();
    let mut lower_before = false;
    for ch in name.to_string().chars() {
        if ch.is_ascii_uppercase() && lower_before {
            out.push('-');
        }
        lower_before = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        out.push(match ch {
            '_' => '-',
            ch => ch.to_ascii_lowercase(),
        });
    }
    out
}

/// What the link layer says about a frame, and where its NPDU is.
pub struct Link {
    /// The link message in kebab case: a BVLC function, an MS/TP frame
    /// type, or `malformed`.
    pub name: String,
    /// A link broadcast.
    pub broadcast: bool,
    /// The link's source, where the frame names one.
    pub source: Option<String>,
    /// The link's destination, where the frame names one.
    pub destination: Option<String>,
    /// The originating node's address a forwarded message carries; see
    /// [`FrameSummary::original_source`].
    pub original_source: Option<String>,
    /// [`Self::original_source`] as an address.
    pub origin: Option<SocketAddr>,
    /// The source MAC the frame itself names, as the stack writes a MAC on
    /// the link: a B/IPv6 source VMAC (the original source's, in a message
    /// a BBMD relays), a BACnet/SC originating VMAC, an MS/TP source
    /// station, and on B/IP a Forwarded-NPDU's origin as six octets. `None`
    /// where the frame names none: then the source is whoever sent it.
    pub source_mac: Option<MacAddr>,
    /// A NAK, or why the header doesn't decode.
    pub problem: Option<String>,
    /// Whether the link header refused to decode, so `npdu` is unknown
    /// rather than absent.
    pub malformed: bool,
    /// The NPDU, as a range of the frame's octets, or decoded on its own
    /// for an extended MS/TP frame, whose data is COBS-encoded on the wire.
    pub npdu: Option<Npdu>,
}

/// Where a frame's NPDU is.
pub enum Npdu {
    /// Inside the frame, as sent.
    At(Range<usize>),
    /// Encoded in `wire`; `data` is the decoded NPDU.
    Encoded {
        /// The encoded octets in the frame.
        wire: Range<usize>,
        /// The NPDU.
        data: Vec<u8>,
    },
}

/// Where `part` sits in `frame`, or an error if it isn't a slice of it. The
/// codecs hand back slices of the octets they read, so a part outside the
/// frame would be their fault; it reads as a malformed frame rather than a
/// range that callers slicing the frame with it would panic on.
fn span_in(frame: &[u8], part: &[u8]) -> Result<Range<usize>, String> {
    let (outer, inner) = (frame.as_ptr_range(), part.as_ptr_range());
    if inner.start < outer.start || inner.end > outer.end {
        return Err("the NPDU isn't inside the frame".to_string());
    }
    let start = (inner.start as usize).saturating_sub(outer.start as usize);
    Ok(start..start.saturating_add(part.len()))
}

/// Read the link layer of `frame`.
pub fn link(framing: Framing, frame: &[u8]) -> Link {
    link_details(framing, frame).0
}

/// Where an MS/TP frame ends in its input, and whether its data passed
/// the data CRC (or, on a COBS-encoded frame, the encoded CRC-32K) check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MstpExtent {
    /// The offset just past the frame's last octet.
    pub(super) end: usize,
    /// The data's check passed.
    pub(super) data_valid: bool,
}

/// The link and, for an MS/TP frame whose header is good and whose octets
/// are all there by its Length, the frame's extent in the input.
pub(super) fn link_details(framing: Framing, frame: &[u8]) -> (Link, Option<MstpExtent>) {
    let mut extent = None;
    let mut link = Link {
        name: String::new(),
        broadcast: false,
        source: None,
        destination: None,
        original_source: None,
        origin: None,
        source_mac: None,
        problem: None,
        malformed: false,
        npdu: None,
    };
    let refused = match framing {
        Framing::Bip => bip(frame, &mut link),
        Framing::Bip6 => bip6(frame, &mut link),
        Framing::Sc => sc(frame, &mut link),
        Framing::Mstp => mstp(frame, &mut link, &mut extent),
    };
    if let Err(error) = refused {
        if link.name.is_empty() {
            link.name = "malformed".into();
        }
        link.problem = Some(format!("malformed: {error}"));
        link.malformed = true;
    }
    (link, extent)
}

/// A B/IP codec refusal of received octets, worded as the hosted transport
/// words it (its `bvll_error`, which this crate can't depend on): the
/// codec's text after the offset of the field at fault, 1 for the function,
/// 2 for the Length field, 4 for the payload and 0 for the rest.
///
/// Every variant the codec has today is named. Its enum is
/// `#[non_exhaustive]`, so the last arm has to stay; the guard against a
/// variant added later is `bacnet-ops`' parity test, which holds this
/// wording to the transport's for every refusal the decoder gives.
fn bvll_refusal(error: BvllError) -> String {
    let offset = match error {
        BvllError::UnknownFunction { .. } => 1,
        BvllError::LengthMismatch { .. } => 2,
        BvllError::PayloadLength { .. } => 4,
        BvllError::TooShort { .. }
        | BvllError::NotBip { .. }
        | BvllError::TableLength { .. }
        | BvllError::AddressLength { .. } => 0,
        // The encoder's refusals, which no decode returns.
        BvllError::TooLong { .. }
        | BvllError::UndefinedResultCode { .. }
        | BvllError::BufferExhausted { .. } => 0,
        _ => 0,
    };
    format!("decoding error at offset {offset}: {error}")
}

/// [`bvll_refusal`] for B/IPv6 (the transport's `bvll6_error`).
fn bvll6_refusal(error: Bvll6Error) -> String {
    let offset = match error {
        Bvll6Error::UnknownFunction { .. } => 1,
        Bvll6Error::LengthMismatch { .. } => 2,
        Bvll6Error::PayloadLength { .. } => 4,
        Bvll6Error::TooShort { .. }
        | Bvll6Error::NotBip6 { .. }
        | Bvll6Error::AddressLength { .. } => 0,
        // The encoder's refusals, which no decode returns.
        Bvll6Error::TooLong { .. }
        | Bvll6Error::UndefinedResultCode { .. }
        | Bvll6Error::BufferExhausted { .. } => 0,
        _ => 0,
    };
    format!("decoding error at offset {offset}: {error}")
}

/// A B/IPv6 VMAC as the target grammar writes it, `bip6:0x0004D2`, and as
/// the transport prints one.
fn vmac_text(vmac: Bip6Vmac) -> String {
    MacText::new(Some(DataLink::Bip6), &vmac.octets()).to_string()
}

fn bip(frame: &[u8], link: &mut Link) -> Result<(), String> {
    let message = BvllFrame::decode(frame).map_err(bvll_refusal)?;
    // A function Annex J.2 doesn't assign (0x0C and up) fails to read below
    // and stays unnamed, `malformed`, as on the other two BVLC links.
    if message.function.is_defined() {
        link.name = kebab(message.function);
    }
    link.broadcast = matches!(
        message.function,
        BvlcFunction::ORIGINAL_BROADCAST_NPDU
            | BvlcFunction::FORWARDED_NPDU
            | BvlcFunction::DISTRIBUTE_BROADCAST_TO_NETWORK
    );
    match message.message().map_err(bvll_refusal)? {
        Bvll::BvlcResult(code) if code != BvlcResultCode::SUCCESSFUL_COMPLETION => {
            link.problem = Some(format!("NAK {}", kebab(code)));
        }
        parsed => {
            if let Some(origin) = parsed.origin() {
                link.original_source = Some(origin.to_string());
                link.origin = Some(origin.into());
                let mac = address_to_octets(origin);
                link.source_mac = Some(MacAddr::from_slice(&mac));
            }
            // The payload, and the NPDU in it, are borrowed from `frame`.
            if let Some(npdu) = parsed.npdu() {
                link.npdu = Some(Npdu::At(span_in(frame, npdu)?));
            }
        }
    }
    Ok(())
}

fn bip6(frame: &[u8], link: &mut Link) -> Result<(), String> {
    let message = bacnet_bip_codec::ipv6::decode(frame).map_err(bvll6_refusal)?;
    link.name = kebab(message.function());
    link.source = Some(vmac_text(message.source_vmac()));
    link.source_mac = Some(MacAddr::from_slice(&message.source_vmac().octets()));
    link.destination = message.destination_vmac().map(vmac_text);
    link.original_source = message.origin().map(|address| address.to_string());
    link.origin = message
        .origin()
        .map(|address| SocketAddrV6::new(address.ip, address.port, 0, 0).into());
    link.broadcast = matches!(
        message,
        Bvll6::OriginalBroadcastNpdu { .. }
            | Bvll6::ForwardedNpdu { .. }
            | Bvll6::DistributeBroadcastToNetwork { .. }
    );
    if let Bvll6::BvlcResult { code, .. } = message
        && code.to_raw() != 0
    {
        link.problem = Some(format!("NAK {}", kebab(code)));
    }
    if let Some(npdu) = message.npdu() {
        link.npdu = Some(Npdu::At(span_in(frame, npdu)?));
    }
    Ok(())
}

fn sc(frame: &[u8], link: &mut Link) -> Result<(), String> {
    let message = decode_sc_message(&Bytes::copy_from_slice(frame)).map_err(|e| e.to_string())?;
    // Table AB-1 assigns 0x00 to 0x0C. The codec passes any other function
    // through, so it is refused here, as the B/IP and B/IPv6 codecs refuse
    // theirs: octets of another link read as BACnet/SC land here too.
    if let ScFunction::Unknown(function) = message.function {
        return Err(format!("unknown BVLC-SC function {function:#04X}"));
    }
    link.name = kebab(format!("{:?}", message.function));
    link.source = message.originating_vmac.map(|v| vmac_text_sc(&v));
    link.source_mac = message.originating_vmac.map(|v| MacAddr::from_slice(&v));
    link.destination = message.destination_vmac.map(|v| vmac_text_sc(&v));
    link.broadcast = message
        .destination_vmac
        .is_some_and(|vmac| is_broadcast_vmac(&vmac));
    match message.function {
        ScFunction::EncapsulatedNpdu => {
            // The payload ends the message, so it is the frame's last
            // octets; the codec decoded it from a copy of them.
            let start = frame
                .len()
                .checked_sub(message.payload.len())
                .ok_or("payload longer than the message")?;
            link.npdu = Some(Npdu::At(start..frame.len()));
        }
        ScFunction::Result => {
            if let ScBvlcResult::Nak { error_code, .. } =
                decode_sc_bvlc_result(&message).map_err(|error| error.to_string())?
            {
                // Named in kebab case like the B/IP NAKs; an unnamed code
                // stays a number.
                let code = ErrorCode::from_raw(error_code);
                link.problem = Some(format!("NAK {}", kebab(code)));
            }
        }
        _ => {}
    }
    Ok(())
}

fn mstp(frame: &[u8], link: &mut Link, extent: &mut Option<MstpExtent>) -> Result<(), String> {
    if let Some(&[raw_type, destination, source]) = frame.get(2..5) {
        let frame_type = FrameType::from_raw(raw_type);
        link.name = frame_type
            .name()
            .map_or_else(|| format!("type {}", frame_type.to_raw()), kebab);
        link.destination = Some(format!("mstp:{destination}"));
        link.source = Some(format!("mstp:{source}"));
        link.source_mac = Some(MacAddr::from_slice(&[source]));
        link.broadcast = destination == 255;
    }
    let frame_type = FrameType::from_raw(*frame.get(2).ok_or("shorter than a header")?);
    let carries_npdu = matches!(
        frame_type,
        FrameType::BACNET_DATA_EXPECTING_REPLY
            | FrameType::BACNET_DATA_NOT_EXPECTING_REPLY
            | FrameType::BACNET_EXTENDED_DATA_EXPECTING_REPLY
            | FrameType::BACNET_EXTENDED_DATA_NOT_EXPECTING_REPLY
    );
    // The codec reports a bad data check only once the header has passed
    // and every octet its Length counts is there, so the frame's extent is
    // known then too: Clause 9.3 gives both kinds 8 header octets, then
    // Length plus 2 (the data CRC, or the 2 a COBS Length leaves out). The
    // codec bounds the Length (Clause 9.5.3), so the sum can't overflow.
    let bad_data = |error: FrameError, extent: &mut Option<MstpExtent>| {
        if let FrameError::DataCrcMismatch { length } = error {
            *extent = length.checked_add(8 + 2).map(|end| MstpExtent {
                end,
                data_valid: false,
            });
        }
        error.to_string()
    };
    if frame_type.is_cobs() {
        let mut copy = frame.to_vec();
        let (decoded, consumed) =
            decode_frame_in_place(&mut copy).map_err(|e| bad_data(e, extent))?;
        *extent = Some(MstpExtent {
            end: consumed,
            data_valid: true,
        });
        if carries_npdu {
            // The Encoded Data field runs from the header to the five
            // octets of the Encoded CRC-32K. A COBS Length is at least 5,
            // so the frame is at least 15 octets long.
            let data_end = consumed
                .checked_sub(5)
                .ok_or("shorter than its Encoded CRC-32K")?;
            link.npdu = Some(Npdu::Encoded {
                wire: 8..data_end,
                data: decoded.data.to_vec(),
            });
        }
        return Ok(());
    }
    let (decoded, consumed) = decode_frame(frame).map_err(|e| bad_data(e, extent))?;
    *extent = Some(MstpExtent {
        end: consumed,
        data_valid: true,
    });
    if carries_npdu && !decoded.data.is_empty() {
        link.npdu = Some(Npdu::At(span_in(frame, decoded.data)?));
    }
    Ok(())
}

/// Summarise a frame for the capture list. Decodes the headers only; the
/// service's own parameters are not decoded here.
pub fn summarize_frame(framing: Framing, frame: &[u8]) -> FrameSummary {
    let link = link(framing, frame);
    let parse_error = link.malformed.then(|| link.problem.clone()).flatten();
    let mut summary = FrameSummary {
        link_message: link.name,
        broadcast: link.broadcast,
        link_source: link.source,
        link_destination: link.destination,
        original_source: link.original_source,
        problem: link.problem,
        parse_error,
        ..FrameSummary::default()
    };
    let npdu = match link.npdu {
        // `link` gives only ranges inside the frame.
        Some(Npdu::At(range)) => match frame.get(range) {
            Some(octets) => Bytes::copy_from_slice(octets),
            None => return summary,
        },
        Some(Npdu::Encoded { data, .. }) => Bytes::from(data),
        None => return summary,
    };
    network_layer(&mut summary, npdu);
    summary
}

/// Summarise an NPDU on its own, with no link around it: the network
/// layer and the APDU's header.
pub fn summarize_npdu(npdu: &[u8]) -> FrameSummary {
    let mut summary = FrameSummary::default();
    network_layer(&mut summary, Bytes::copy_from_slice(npdu));
    summary
}

/// What the network layer and the APDU's header add to a summary.
fn network_layer(summary: &mut FrameSummary, npdu: Bytes) {
    // The routing comes from the borrowed view, read once: it holds even
    // when the APDU behind it fails to decode below.
    if let Ok(view) = bacnet_npdu::Npdu::decode(&npdu) {
        summary.snet = view.source.map(|address| address.network);
        summary.dnet = view.destination.map(|address| address.network);
        summary.broadcast |= view
            .destination
            .is_some_and(|address| address.mac.is_empty());
        summary.routed_source = view.source.map(|a| routed(a.network, a.mac));
        summary.routed_destination = view.destination.map(|a| routed(a.network, a.mac));
    }
    match decode_npdu_layer(npdu) {
        Ok(npdu) => {
            summary.network_message = npdu
                .network_message_type
                .map(|kind| kebab(bacnet_npdu::NetworkMessageType::from_raw(kind)));
            if let Some(apdu) = npdu.apdu {
                summary.pdu = Some(apdu.pdu_type);
                summary.invoke_id = apdu.invoke_id;
                summary.service = apdu.service.map(kebab);
                summary.problem = apdu.problem.map(kebab);
                summary.device = apdu
                    .i_am
                    .and_then(Result::ok)
                    .map(|i_am| i_am.object_identifier.instance_number());
            }
        }
        Err(error) => {
            let error = format!("malformed: {error}");
            summary.parse_error = Some(error.clone());
            summary.problem = Some(error);
        }
    }
}

#[cfg(test)]
#[path = "frame_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "provenance_tests.rs"]
mod provenance_tests;
