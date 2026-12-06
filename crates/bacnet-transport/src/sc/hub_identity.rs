//! How a node checks the identity of the hub it dials (#2855): the host-name
//! check, which can be turned off, and the hub key pins.
//!
//! Plain data with no TLS library type in it, so a build without `sc-tls`
//! can name a setting and the refusal a [`ScCertificateRejection`] carries.
//! The check itself is the `HubIdentity` wrapper in `sc_tls`.
//!
//! [`ScCertificateRejection`]: super::ScCertificateRejection

use std::{fmt, str::FromStr};

use bacnet_types::error::{Error, Refusal};

/// Whether a node's hub dials check that the hub's certificate names the
/// host the hub URL dials (#2855).
///
/// Annex AB.7.4 has each end check the other's certificate (well formed, in
/// date, not revoked where that is known, signed by a configured CA) and
/// leaves name matching to the installation. This stack matches the name on
/// every hub dial by default, as a check in addition to those: a DNS name in
/// the URL must be a DNS subject alternative name of the certificate, and an
/// address an IP one; the subject's common name is never read.
///
/// [`Off`](Self::Off) is for a site whose hub certificate does not carry the
/// host or address its nodes dial, such as one whose only alternative name
/// is its Clause 17.3.1 `bacnet://` identity. Every other check still runs.
/// Off and without a [`ScHubKeyPins`] entry, any device holding a
/// certificate from a configured CA that can take the hub's address (on the
/// path, through DNS, or while the hub is down) can pose as the hub, so each
/// hub connection made with it off logs a warning saying so. A key pin
/// narrows that to the holders of a pinned key.
///
/// The setting covers the primary and failover hub dials and nothing else:
/// direct connections to other nodes always check the name, and the
/// accepting side of any connection checks no name.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScHubNameCheck {
    /// The hub's certificate must name the host the URL dials. The default.
    #[default]
    Required,
    /// A certificate that passes every other check is accepted whatever
    /// names it holds. Each hub connection made this way logs a warning.
    Off,
}

impl ScHubNameCheck {
    /// Both settings, the default first.
    pub const ALL: &'static [Self] = &[Self::Required, Self::Off];

    /// The setting's name: `required` or `off`. [`FromStr`] reads the same
    /// names.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Required => "required",
            Self::Off => "off",
        }
    }
}

impl fmt::Display for ScHubNameCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A hub name check name that is neither `required` nor `off`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScHubNameCheckParseError;

impl fmt::Display for ScHubNameCheckParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unknown hub name check: expected required or off")
    }
}

impl std::error::Error for ScHubNameCheckParseError {}

impl FromStr for ScHubNameCheck {
    type Err = ScHubNameCheckParseError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|check| check.as_str() == name)
            .ok_or(ScHubNameCheckParseError)
    }
}

/// A key pin: the SHA-256 digest of a certificate's DER-encoded
/// SubjectPublicKeyInfo, the input RFC 7469 pins (#2855).
///
/// Written `spki-sha256:` and 64 hex digits, lowercase when printed and in
/// either case when read. A key pin survives a certificate renewed under
/// the same key and breaks when the hub is re-keyed. `bacnet sc-check`
/// prints the pin of every certificate it reads, so a pin can be taken from
/// the hub's certificate file.
///
/// ```
/// use bacnet_transport::sc::ScKeyPin;
/// let text = format!("spki-sha256:{}", "ab".repeat(32));
/// let pin: ScKeyPin = text.parse().unwrap();
/// assert_eq!(pin.to_string(), text);
/// assert_eq!(pin.sha256(), &[0xab; 32]);
/// assert!("sha256:00".parse::<ScKeyPin>().is_err());
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScKeyPin([u8; 32]);

impl ScKeyPin {
    /// The text before the digest.
    pub const PREFIX: &'static str = "spki-sha256:";

    /// The pin of a key whose SubjectPublicKeyInfo has this SHA-256 digest.
    pub const fn from_sha256(digest: [u8; 32]) -> Self {
        Self(digest)
    }

    /// The SHA-256 digest of the key's SubjectPublicKeyInfo.
    pub const fn sha256(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for ScKeyPin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(Self::PREFIX)?;
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for ScKeyPin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ScKeyPin({self})")
    }
}

/// Text that is not `spki-sha256:` and 64 hex digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScKeyPinParseError;

impl fmt::Display for ScKeyPinParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a BACnet/SC key pin is spki-sha256: followed by 64 hex digits")
    }
}

impl std::error::Error for ScKeyPinParseError {}

impl FromStr for ScKeyPin {
    type Err = ScKeyPinParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let hex = text
            .strip_prefix(Self::PREFIX)
            .filter(|hex| hex.len() == 64)
            .ok_or(ScKeyPinParseError)?;
        let mut digest = [0u8; 32];
        // 64 digits: 32 pairs, nothing left over.
        let (pairs, _) = hex.as_bytes().as_chunks::<2>();
        for (byte, pair) in digest.iter_mut().zip(pairs) {
            let pair = std::str::from_utf8(pair).map_err(|_| ScKeyPinParseError)?;
            // `from_str_radix` takes a leading sign, which a pin never has.
            if !pair.bytes().all(|digit| digit.is_ascii_hexdigit()) {
                return Err(ScKeyPinParseError);
            }
            *byte = u8::from_str_radix(pair, 16).map_err(|_| ScKeyPinParseError)?;
        }
        Ok(Self(digest))
    }
}

/// The key pins of a node's hub dials (#2855): none by default, at most
/// [`MAX`](Self::MAX), all different.
///
/// With pins set, a hub's certificate must also carry the key of one of
/// them: one set serves the primary and the failover hub, so the current
/// and next keys of both fit. A pin is checked after the TLS library's
/// verifier has accepted the certificate, so it can only refuse a hub,
/// never accept one the chain checks refused; a refusal is
/// [`ScCertificateRejection::KeyNotPinned`](super::ScCertificateRejection::KeyNotPinned).
/// Pins apply whether the [`ScHubNameCheck`] is on or off, and never to a
/// direct connection. A hub re-keyed before its nodes' pins change is
/// refused by every one of them.
///
/// ```
/// use bacnet_transport::sc::{ScHubKeyPins, ScKeyPin};
/// let pin = ScKeyPin::from_sha256([7; 32]);
/// let pins = ScHubKeyPins::new([pin]).unwrap();
/// assert_eq!(pins.as_slice(), [pin]);
/// // The same pin twice is refused, and so is a ninth.
/// assert!(ScHubKeyPins::new([pin, pin]).is_err());
/// assert!(ScHubKeyPins::new((0..9).map(|n| ScKeyPin::from_sha256([n; 32]))).is_err());
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScHubKeyPins(Vec<ScKeyPin>);

impl ScHubKeyPins {
    /// The most pins a node takes.
    pub const MAX: usize = 8;

    /// These pins, in the order given. More than [`MAX`](Self::MAX), or a
    /// pin given twice, is [`Error::InvalidConfig`]; none is the default,
    /// no pin.
    pub fn new(pins: impl IntoIterator<Item = ScKeyPin>) -> Result<Self, Error> {
        let mut kept: Vec<ScKeyPin> = Vec::new();
        for pin in pins {
            if kept.len() == Self::MAX {
                return Err(Error::InvalidConfig(Refusal::new(
                    "a BACnet/SC node takes at most 8 hub key pins; more were given",
                )));
            }
            if kept.contains(&pin) {
                return Err(Error::InvalidConfig(Refusal::text(format!(
                    "the BACnet/SC hub key pin {pin} is given twice"
                ))));
            }
            kept.push(pin);
        }
        Ok(Self(kept))
    }

    /// The pins, in the order given.
    pub fn as_slice(&self) -> &[ScKeyPin] {
        &self.0
    }

    /// Whether no pin is set.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many pins are set.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether `pin` is one of them.
    pub fn contains(&self, pin: &ScKeyPin) -> bool {
        self.0.contains(pin)
    }
}

/// How a node checks the hub it dials, as a PICS declares it (#2855): the
/// host-name check, and how many key pins are set (never their values).
/// The count comes from an [`ScHubKeyPins`], so a declaration never claims
/// more than [`ScHubKeyPins::MAX`].
///
/// ```
/// use bacnet_transport::sc::{ScHubCheck, ScHubKeyPins, ScHubNameCheck, ScKeyPin};
/// let pins = ScHubKeyPins::new([ScKeyPin::from_sha256([0xab; 32])]).unwrap();
/// let check = ScHubCheck::new(ScHubNameCheck::Off, &pins);
/// assert_eq!((check.name_check(), check.key_pins()), (ScHubNameCheck::Off, 1));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScHubCheck {
    name_check: ScHubNameCheck,
    key_pins: usize,
}

impl ScHubCheck {
    /// A declaration of this check and as many pins as `pins` holds.
    pub fn new(name_check: ScHubNameCheck, pins: &ScHubKeyPins) -> Self {
        Self {
            name_check,
            key_pins: pins.len(),
        }
    }

    /// The host-name check.
    pub const fn name_check(&self) -> ScHubNameCheck {
        self.name_check
    }

    /// How many hub key pins are set, 0 to [`ScHubKeyPins::MAX`].
    pub const fn key_pins(&self) -> usize {
        self.key_pins
    }
}

#[cfg(test)]
#[path = "hub_identity_tests.rs"]
mod tests;
