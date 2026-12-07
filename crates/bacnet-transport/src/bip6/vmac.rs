//! BACnet/IPv6 VMACs: deriving and generating this node's (H.7.2), and
//! reading and writing one as text. The table that maps the peers' VMACs to
//! their B/IPv6 addresses is `bacnet_bip_core::bip6`'s.

use bacnet_bip_core::bip6::random_vmac;
use bacnet_types::bip6_vmac::{VmacHex, device_instance_vmac};
use bacnet_types::error::{Error, Refusal};

use super::Bip6Vmac;

/// The VMAC that device instance `instance` gives a B/IPv6 node, as
/// [`device_instance_vmac`] derives it (H.7.2). Fails for an instance above
/// 4194303.
///
/// ```
/// use bacnet_transport::bip6::{vmac_from_device_instance, Bip6Vmac};
///
/// assert_eq!(vmac_from_device_instance(1234)?, Bip6Vmac::new([0x00, 0x04, 0xD2]));
/// assert!(vmac_from_device_instance(4_194_304).is_err());
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
pub fn vmac_from_device_instance(instance: u32) -> Result<Bip6Vmac, Error> {
    device_instance_vmac(instance)
        .map(Bip6Vmac::new)
        .ok_or(Error::invalid_argument(
            "BACnet Device instance must be in 0..=4194303",
        ))
}

/// What starts a B/IPv6 VMAC written as text: see [`parse_vmac_text`].
pub const VMAC_TEXT_PREFIX: &str = "bip6:";

/// Read a B/IPv6 VMAC written as text, the way the CLI and the Python
/// bindings name a B/IPv6 node: `bip6:` and a device instance in decimal,
/// 0 to 4194303, whose VMAC it is (H.7.2), or `bip6:0x` (or `0X`) and six hex
/// digits for any VMAC, such as a random one. [`format_vmac_text`] writes
/// the hex form, which this reads back.
///
/// Fails with [`Error::InvalidArgument`] for an instance past 4194303 and
/// for any other text it can't read; the message says what to write.
///
/// ```
/// use bacnet_transport::bip6::{format_vmac_text, parse_vmac_text, Bip6Vmac};
///
/// let vmac = parse_vmac_text("bip6:1234")?;
/// assert_eq!(vmac, Bip6Vmac::new([0x00, 0x04, 0xD2]));
/// assert_eq!(parse_vmac_text("bip6:0x0004d2")?, vmac);
/// assert_eq!(format_vmac_text(vmac), "bip6:0x0004D2");
/// assert!(parse_vmac_text("bip6:4194304").is_err());
/// assert!(parse_vmac_text("00:04:d2").is_err());
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
pub fn parse_vmac_text(text: &str) -> Result<Bip6Vmac, Error> {
    let malformed = || {
        Error::InvalidArgument(Refusal::text(format!(
            "'{text}' is not a B/IPv6 VMAC: write bip6:<device instance 0..=4194303> \
             or bip6:0x<6 hex digits>"
        )))
    };
    let body = text.strip_prefix(VMAC_TEXT_PREFIX).ok_or_else(malformed)?;
    if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(malformed());
        }
        let value = u32::from_str_radix(hex, 16).map_err(|_| malformed())?;
        let [_, high, middle, low] = value.to_be_bytes();
        return Ok(Bip6Vmac::new([high, middle, low]));
    }
    if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
        return Err(malformed());
    }
    // More digits than a u32 holds are out of range like any instance past
    // 4194303.
    let instance = body.parse::<u32>().unwrap_or(u32::MAX);
    vmac_from_device_instance(instance).map_err(|_| {
        Error::InvalidArgument(Refusal::text(format!(
            "B/IPv6 device instance must be in 0..=4194303, not {body}"
        )))
    })
}

/// A B/IPv6 VMAC as text, `bip6:0x0004D2`, which [`parse_vmac_text`] reads
/// back.
pub fn format_vmac_text(vmac: Bip6Vmac) -> String {
    format!("{VMAC_TEXT_PREFIX}{}", VmacHex(vmac.octets()))
}

/// Generate a Random Device Instance VMAC for collision resolution (Clause H.7.2).
pub fn generate_random_vmac() -> Result<Bip6Vmac, Error> {
    let mut octets = [0u8; 3];
    getrandom::fill(&mut octets)
        .map_err(|e| crate::io_context::entropy(e, "failed to generate Random Instance VMAC"))?;
    Ok(random_vmac(octets))
}
