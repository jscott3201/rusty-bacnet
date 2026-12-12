//! How a routed station is written as a target. The target grammar itself
//! is `bacnet-ops`' (`bacnet_ops::target`), which re-exports this.

use bacnet_types::mac_text::StationText;

/// A routed station for display, `NET:0xMAC` with the MAC in upper-case
/// hex (`2:0x7F000001C335`, an MS/TP station `2:0x05`): a station is
/// written in the target syntax, so `bacnet-ops`' `parse_target` reads it
/// back. An empty MAC names no station (it is a broadcast on that
/// network), so it has no target form and gives `None`; the capture, which
/// shows routed broadcasts, writes those itself.
///
/// This names the address and nothing about the one-station mark, which
/// only an operator's say-so can give (#2738): a MAC a router passed on in
/// a capture may be a broadcast. `bacnet-ops`' `routed_target` writes the
/// mark.
pub fn routed_station(network: u16, mac: &[u8]) -> Option<String> {
    if mac.is_empty() {
        return None;
    }
    Some(StationText::new(network, mac).to_string())
}
