//! A MAC address as text, in its data link's own form: the one MAC display
//! the stack's errors, logs and tools share (#2926).
//!
//! The forms are the CLI's target grammar, which the Python binding's and
//! the MCP server's address arguments share, so a message names a station
//! the way an operator would type it:
//!
//! | Data link | MAC | Text |
//! |---|---|---|
//! | BACnet/IP | 6 octets | `10.0.0.1:47808` |
//! | BACnet/IPv6 | 3-octet VMAC | `bip6:0x0004D2` |
//! | MS/TP | 1-octet station | `mstp:5` |
//! | BACnet/SC, Ethernet | 6 octets | `02:00:00:00:00:0b` |
//! | any | another length | `0x0A0001` |
//! | any | empty | nothing |
//!
//! A link that isn't known (`None`, or the in-process loopback) takes the
//! form its MAC's length names: six octets are `ip:port`, three a B/IPv6
//! VMAC, one an MS/TP station. Every form either reads back as the same
//! octets or, for a length the link doesn't have, is one the grammar
//! refuses (`0x` and hex), so a message never names a different station
//! than it means. A station on another network is [`StationText`],
//! `5:0x0A`. Hex after `0x` is upper case and colon-separated hex lower
//! case. Neither type allocates.

use core::fmt;

use crate::data_link::DataLink;
use crate::hex::Hex;

/// A MAC on its data link, written in that link's form (see the [module
/// docs](self)).
///
/// ```
/// use bacnet_types::data_link::DataLink;
/// use bacnet_types::mac_text::MacText;
///
/// let bip = [10, 0, 0, 1, 0xBA, 0xC0];
/// assert_eq!(MacText::new(Some(DataLink::Bip), &bip).to_string(), "10.0.0.1:47808");
/// assert_eq!(MacText::new(Some(DataLink::Sc), &bip).to_string(), "0a:00:00:01:ba:c0");
/// assert_eq!(MacText::new(Some(DataLink::Mstp), &[5]).to_string(), "mstp:5");
/// assert_eq!(MacText::new(None, &[0x00, 0x04, 0xD2]).to_string(), "bip6:0x0004D2");
/// // A length the link doesn't have.
/// assert_eq!(MacText::new(Some(DataLink::Sc), &[5]).to_string(), "0x05");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacText<'a> {
    link: Option<DataLink>,
    mac: &'a [u8],
}

impl<'a> MacText<'a> {
    /// `mac` on `link`; `None` when the link isn't known, so the MAC's
    /// length names its form.
    #[must_use]
    pub const fn new(link: Option<DataLink>, mac: &'a [u8]) -> Self {
        Self { link, mac }
    }
}

impl fmt::Display for MacText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A link that isn't known takes the form the length names.
        let by_length = matches!(self.link, None | Some(DataLink::Loopback));
        let on = |link: DataLink| by_length || self.link == Some(link);
        match self.mac {
            &[a, b, c, d, high, low] if on(DataLink::Bip) => {
                let ip = core::net::Ipv4Addr::new(a, b, c, d);
                write!(f, "{ip}:{}", u16::from_be_bytes([high, low]))
            }
            vmac @ [_, _, _] if on(DataLink::Bip6) => write!(f, "bip6:0x{}", Hex::upper(vmac)),
            &[station] if on(DataLink::Mstp) => write!(f, "mstp:{station}"),
            mac @ [_, _, _, _, _, _]
                if matches!(self.link, Some(DataLink::Sc | DataLink::Ethernet)) =>
            {
                fmt::Display::fmt(&Hex::lower(mac).separated(':'), f)
            }
            [] => Ok(()),
            mac => write!(f, "0x{}", Hex::upper(mac)),
        }
    }
}

/// A station on a network as the target grammar writes it: the network in
/// decimal, then `:0x` and the MAC in upper-case hex, `5:0x0A`.
///
/// An empty MAC writes `5:0x`, which names no station; callers for which a
/// MAC may be empty decide what to write instead.
///
/// ```
/// use bacnet_types::mac_text::StationText;
///
/// assert_eq!(StationText::new(5, &[0x0A]).to_string(), "5:0x0A");
/// assert_eq!(StationText::new(2, &[10, 0, 0, 1, 0xBA, 0xC0]).to_string(), "2:0x0A000001BAC0");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StationText<'a> {
    network: u16,
    mac: &'a [u8],
}

impl<'a> StationText<'a> {
    /// The station at `mac` on `network`.
    #[must_use]
    pub const fn new(network: u16, mac: &'a [u8]) -> Self {
        Self { network, mac }
    }
}

impl fmt::Display for StationText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:0x{}", self.network, Hex::upper(self.mac))
    }
}

#[cfg(test)]
#[path = "mac_text_tests.rs"]
mod tests;
