//! BACnet/SC profile settings. A profile names its TLS files by path only:
//! certificates and keys stay where the site keeps them, and no PEM text,
//! key bytes or password is ever written to a profile.

use crate::transport::{
    DEFAULT_SC_CONNECT_TIMEOUT_MS, check_sc_connect_timeout, parse_sc_device_uuid_arg,
    parse_sc_vmac_arg, same_hub_url,
};
use bacnet_ops::octets::{hex, hex_sep};
use bacnet_transport::sc::{
    ScAuthenticationPolicy, ScHubKeyPins, ScHubNameCheck, ScKeyExchangePolicy, ScKeyPin,
    ScPeerChainLimit, ScReconnectConfig,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::path::PathBuf;

/// SC network settings. `vmac` and `device_uuid` are filled in when the
/// profile is first saved (or first connected, for a hand-written file) and
/// kept from then on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sc {
    /// The primary hub, a `wss://` URI.
    pub(crate) hub_url: String,
    /// The failover hub, used after reconnects to the primary run out. It
    /// needs `reconnect`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) failover_hub_url: Option<String>,
    /// Trusted site CA certificates (PEM file).
    pub(crate) ca: PathBuf,
    /// This node's operational certificate (PEM file).
    pub(crate) cert: PathBuf,
    /// This node's private key (PEM file). Only the path is stored.
    pub(crate) key: PathBuf,
    /// The node's VMAC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) vmac: Option<Vmac>,
    /// The device UUID, generated once and then stable (Annex AB.1.5.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) device_uuid: Option<DeviceUuid>,
    /// APDU timeout.
    #[serde(default = "default_timeout_ms")]
    pub(crate) timeout_ms: u64,
    /// Minimum spacing between confirmed requests (0: none).
    #[serde(default)]
    pub(crate) min_interval_ms: u64,
    /// The bound on each hub dial and Connect-Request handshake.
    #[serde(default = "default_connect_timeout_ms")]
    pub(crate) connect_timeout_ms: u64,
    /// The TLS key-exchange policy (#2871): `prefer-hybrid` (the default,
    /// left out of a saved profile), `classical-only` or
    /// `hybrid-required`. A profile that sets it changes what MCP consent
    /// covers, so it is authorized again.
    #[serde(default, skip_serializing_if = "KeyExchange::is_default")]
    pub(crate) key_exchange: KeyExchange,
    /// The TLS authentication policy (#2872): `any-supported` (the
    /// default, left out of a saved profile) or `ml-dsa-required`, which
    /// needs `key_exchange = "hybrid-required"`. A profile that sets it
    /// changes what MCP consent covers, so it is authorized again.
    #[serde(default, skip_serializing_if = "Authentication::is_default")]
    pub(crate) authentication: Authentication,
    /// The most certificates the hub may present, its own included
    /// (#2889): 1 to 16, and 4 by default (left out of a saved profile).
    /// A profile that sets it changes what MCP consent covers, so it is
    /// authorized again.
    #[serde(default, skip_serializing_if = "PeerChainLimit::is_default")]
    pub(crate) peer_chain_limit: PeerChainLimit,
    /// Whether each hub dial checks that the hub's certificate names the
    /// URL's host (#2855): `required` (the default, left out of a saved
    /// profile) or `off`. A profile that sets it changes what MCP consent
    /// covers, so it is authorized again.
    #[serde(default, skip_serializing_if = "HubNameCheck::is_default")]
    pub(crate) hub_name_check: HubNameCheck,
    /// Keys the hub's certificate must carry one of (#2855), each
    /// `spki-sha256:` and 64 hex digits, up to 8; none by default (left out
    /// of a saved profile). A change is authorized again for MCP.
    #[serde(default, skip_serializing_if = "HubKeyPins::is_empty")]
    pub(crate) hub_key_pins: HubKeyPins,
    /// Redial a lost hub with backoff (#1831). On by default, so a long
    /// session survives a hub restart; `false` leaves a lost connection
    /// down, and is refused with a failover hub.
    #[serde(default = "default_reconnect")]
    pub(crate) reconnect: bool,
    /// The first reconnect delay, doubled after each failed attempt.
    #[serde(default = "default_initial_delay_ms")]
    pub(crate) reconnect_initial_delay_ms: u64,
    /// The longest reconnect delay.
    #[serde(default = "default_max_delay_ms")]
    pub(crate) reconnect_max_delay_ms: u64,
    /// Reconnect rounds after a lost connection. Each round tries the primary
    /// hub, then the failover hub if any; zero turns recovery off, and
    /// `"unlimited"` keeps going while a hub can be dialled.
    #[serde(default = "default_max_retries")]
    pub(crate) reconnect_max_retries: Rounds,
}

fn default_timeout_ms() -> u64 {
    6000
}

fn default_reconnect() -> bool {
    true
}

fn default_initial_delay_ms() -> u64 {
    ScReconnectConfig::default().initial_delay_ms
}

fn default_max_delay_ms() -> u64 {
    ScReconnectConfig::default().max_delay_ms
}

fn default_max_retries() -> Rounds {
    Rounds(ScReconnectConfig::default().max_retries)
}

/// The profile's word for unlimited reconnect rounds.
const UNLIMITED: &str = "unlimited";

/// `reconnect_max_retries` (#2708): a number of reconnect rounds, `0` for
/// no recovery, or the word `"unlimited"` for the transport's `None`,
/// which keeps going while a hub can be dialled. An absent key is the
/// default of 10, so unlimited recovery is written out, never implied, and
/// a number reads as it always did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rounds(pub(crate) Option<u32>);

impl fmt::Display for Rounds {
    /// What the rounds mean, for the connection view.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(0) => f.write_str("no recovery"),
            Some(1) => f.write_str("1 round"),
            Some(rounds) => write!(f, "{rounds} rounds"),
            None => f.write_str("unlimited rounds"),
        }
    }
}

impl Serialize for Rounds {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Some(rounds) => serializer.serialize_u32(rounds),
            None => serializer.serialize_str(UNLIMITED),
        }
    }
}

impl<'de> Deserialize<'de> for Rounds {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(RoundsVisitor)
    }
}

/// Reads [`Rounds`]: a whole number that fits a `u32`, or `"unlimited"`.
struct RoundsVisitor;

impl serde::de::Visitor<'_> for RoundsVisitor {
    type Value = Rounds;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "reconnect rounds: 0 (no recovery) to {}, or \"{UNLIMITED}\"",
            u32::MAX
        )
    }

    fn visit_i64<E: serde::de::Error>(self, rounds: i64) -> Result<Rounds, E> {
        u32::try_from(rounds)
            .map(|rounds| Rounds(Some(rounds)))
            .map_err(|_| E::invalid_value(serde::de::Unexpected::Signed(rounds), &self))
    }

    fn visit_u64<E: serde::de::Error>(self, rounds: u64) -> Result<Rounds, E> {
        u32::try_from(rounds)
            .map(|rounds| Rounds(Some(rounds)))
            .map_err(|_| E::invalid_value(serde::de::Unexpected::Unsigned(rounds), &self))
    }

    fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<Rounds, E> {
        match word {
            UNLIMITED => Ok(Rounds(None)),
            _ => Err(E::invalid_value(serde::de::Unexpected::Str(word), &self)),
        }
    }
}

/// `key_exchange`: the transport's policy, written and read by the names
/// its own `Display` and `FromStr` use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct KeyExchange(pub(crate) ScKeyExchangePolicy);

impl KeyExchange {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl fmt::Display for KeyExchange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Serialize for KeyExchange {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.as_str())
    }
}

impl<'de> Deserialize<'de> for KeyExchange {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        crate::transport::parse_sc_key_exchange_arg(&name)
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

/// `authentication`: the transport's policy, written and read by the names
/// its own `Display` and `FromStr` use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Authentication(pub(crate) ScAuthenticationPolicy);

impl Authentication {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl fmt::Display for Authentication {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Serialize for Authentication {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.as_str())
    }
}

impl<'de> Deserialize<'de> for Authentication {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        crate::transport::parse_sc_authentication_arg(&name)
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

/// `peer_chain_limit`: a whole number of certificates, in the range the
/// transport's own constructor takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PeerChainLimit(pub(crate) ScPeerChainLimit);

impl PeerChainLimit {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Serialize for PeerChainLimit {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.get().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PeerChainLimit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let count = u64::deserialize(deserializer)?;
        // A count past `usize` is out of range all the same.
        ScPeerChainLimit::new(usize::try_from(count).unwrap_or(usize::MAX))
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

/// `hub_name_check`: the transport's setting, by its own names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct HubNameCheck(pub(crate) ScHubNameCheck);

impl HubNameCheck {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Serialize for HubNameCheck {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.as_str())
    }
}

impl<'de> Deserialize<'de> for HubNameCheck {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        crate::transport::parse_sc_hub_name_check_arg(&name)
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

/// `hub_key_pins`: a list of pins, by the transport's own parser and its
/// own rules for the set (at most 8, none twice).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HubKeyPins(pub(crate) ScHubKeyPins);

impl HubKeyPins {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Pins from their texts, as a profile's `hub_key_pins` is read: each
    /// by the `--sc-hub-key-pin` parser, then the set by the transport's
    /// rules (at most 8, none twice). The TUI's profile editor reads its
    /// field through here too (#2903), so the two accept the same lists.
    pub(crate) fn parse<'a>(
        pins: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, KeyPinsRefusal> {
        let pins = pins
            .into_iter()
            .enumerate()
            .map(|(index, pin)| {
                crate::transport::parse_sc_key_pin_arg(pin)
                    .map_err(|why| KeyPinsRefusal::Pin { index, why })
            })
            .collect::<Result<Vec<ScKeyPin>, KeyPinsRefusal>>()?;
        ScHubKeyPins::new(pins)
            .map(Self)
            .map_err(|refusal| KeyPinsRefusal::Set(refusal.to_string()))
    }
}

/// Why [`HubKeyPins::parse`] refused a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeyPinsRefusal {
    /// The pin at `index`, counting from 0, is not one: the parser's words.
    Pin { index: usize, why: String },
    /// The pins together break the transport's rules for the set.
    Set(String),
}

impl fmt::Display for KeyPinsRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pin { why, .. } | Self::Set(why) => f.write_str(why),
        }
    }
}

impl Serialize for HubKeyPins {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.as_slice().iter().map(ToString::to_string))
    }
}

impl<'de> Deserialize<'de> for HubKeyPins {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let pins = Vec::<String>::deserialize(deserializer)?;
        Self::parse(pins.iter().map(String::as_str)).map_err(serde::de::Error::custom)
    }
}

/// The SC client's default connect timeout.
fn default_connect_timeout_ms() -> u64 {
    DEFAULT_SC_CONNECT_TIMEOUT_MS
}

impl Default for Sc {
    fn default() -> Self {
        Self {
            hub_url: String::new(),
            failover_hub_url: None,
            reconnect: default_reconnect(),
            reconnect_initial_delay_ms: default_initial_delay_ms(),
            reconnect_max_delay_ms: default_max_delay_ms(),
            reconnect_max_retries: default_max_retries(),
            connect_timeout_ms: default_connect_timeout_ms(),
            key_exchange: KeyExchange::default(),
            authentication: Authentication::default(),
            peer_chain_limit: PeerChainLimit::default(),
            hub_name_check: HubNameCheck::default(),
            hub_key_pins: HubKeyPins::default(),
            ca: PathBuf::new(),
            cert: PathBuf::new(),
            key: PathBuf::new(),
            vmac: None,
            device_uuid: None,
            timeout_ms: default_timeout_ms(),
            min_interval_ms: 0,
        }
    }
}

impl Sc {
    /// File-free checks: URIs, nonempty paths and request pacing.
    pub(crate) fn validate(&self) -> Result<(), String> {
        check_hub_url("Hub URL", &self.hub_url)?;
        if let Some(failover) = &self.failover_hub_url {
            check_hub_url("Failover URL", failover)?;
            if same_hub_url(failover, &self.hub_url) {
                return Err("Failover URL must differ from the primary hub URL".into());
            }
            if !self.reconnect {
                return Err(
                    "Failover URL needs reconnect on: failover happens by reconnecting".into(),
                );
            }
        }
        check_sc_connect_timeout(self.connect_timeout_ms)
            .map_err(|e| format!("connect_timeout_ms {e}"))?;
        // The transport's own pairing rule (#2872), refused here by the
        // profile's key names and the flags that set them; the TLS
        // configuration refuses the pairing again when it is built.
        if let Some(needed) =
            bacnet_ops::sc_report::authentication_needs(self.authentication.0, self.key_exchange.0)
        {
            return Err(format!(
                "authentication = \"{}\" needs key_exchange = \"{needed}\" \
                 (--sc-authentication {} needs --sc-key-exchange {needed}), got \
                 key_exchange = \"{}\"",
                self.authentication, self.authentication, self.key_exchange
            ));
        }
        self.check_reconnect()?;
        for (label, path) in [
            ("CA file", &self.ca),
            ("Certificate file", &self.cert),
            ("Key file", &self.key),
        ] {
            if path.as_os_str().is_empty() {
                return Err(format!("{label} path is required"));
            }
        }
        if self.min_interval_ms > crate::args::MAX_MIN_INTERVAL_MS {
            return Err("min_interval_ms must be at most 3600000".into());
        }
        crate::args::check_timeout_ms(self.timeout_ms)?;
        Ok(())
    }

    /// The backoff settings, refused by the profile's own key names so a
    /// file is fixed where it is wrong (#2708): the transport's rules
    /// (`ScReconnectConfig::validate`), in its order. The transport's check
    /// runs last as a backstop; a test sweeps both over their edges, so a
    /// rule the transport gains and this lacks fails there.
    fn check_reconnect(&self) -> Result<(), String> {
        let (initial, max) = (self.reconnect_initial_delay_ms, self.reconnect_max_delay_ms);
        if initial == 0 {
            return Err("reconnect_initial_delay_ms must be greater than zero".into());
        }
        if max == 0 {
            return Err("reconnect_max_delay_ms must be greater than zero".into());
        }
        if initial > max {
            return Err(format!(
                "reconnect_initial_delay_ms must not exceed reconnect_max_delay_ms, \
                 got {initial} and {max}"
            ));
        }
        let cap = ScReconnectConfig::MAX_DELAY_MS;
        if max > cap {
            return Err(format!(
                "reconnect_max_delay_ms must be at most {cap} (10 minutes), got {max}"
            ));
        }
        let floor = ScReconnectConfig::UNLIMITED_MIN_INITIAL_DELAY_MS;
        if self.reconnect_max_retries.0.is_none() && initial < floor {
            return Err(format!(
                "reconnect_initial_delay_ms must be at least {floor} with \
                 reconnect_max_retries = \"{UNLIMITED}\", got {initial}"
            ));
        }
        self.reconnect_policy()
            .validate()
            .map_err(|e| format!("reconnect settings: {e}"))
    }

    /// The backoff settings, whether or not `reconnect` is on.
    pub(crate) fn reconnect_policy(&self) -> ScReconnectConfig {
        ScReconnectConfig {
            initial_delay_ms: self.reconnect_initial_delay_ms,
            max_delay_ms: self.reconnect_max_delay_ms,
            max_retries: self.reconnect_max_retries.0,
        }
    }

    /// The reconnect policy the client gets: none when `reconnect` is off.
    pub(crate) fn reconnect(&self) -> Option<ScReconnectConfig> {
        self.reconnect.then(|| self.reconnect_policy())
    }

    /// Fill in a missing VMAC and device UUID. Returns whether anything
    /// changed, so the caller knows to persist it.
    pub(crate) fn assign_identity(&mut self) -> Result<bool, String> {
        let mut changed = false;
        if self.vmac.is_none() {
            let vmac = bacnet_transport::sc::generate_random48_vmac()
                .map_err(|e| format!("cannot generate a VMAC: {e}"))?;
            self.vmac = Some(Vmac(vmac));
            changed = true;
        }
        if self.device_uuid.is_none() {
            self.device_uuid = Some(DeviceUuid::generate()?);
            changed = true;
        }
        Ok(changed)
    }
}

/// A hub URI check with no I/O: `wss` scheme, a host, and a nonzero port
/// when one is given, with labelled messages; with `sc-tls`, also the
/// transport's own URL check. Catches a bad URI before anything is sent.
pub(crate) fn check_hub_url(label: &str, url: &str) -> Result<(), String> {
    let rest = url
        .get(..6)
        .filter(|scheme| scheme.eq_ignore_ascii_case("wss://"))
        .map(|_| &url[6..])
        .ok_or_else(|| format!("{label} must start with wss://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return Err(format!("{label} must not carry a user name or password"));
    }
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (host, tail) = v6
            .split_once(']')
            .ok_or_else(|| format!("{label} has an unclosed IPv6 literal"))?;
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(format!("{label} has an invalid IPv6 literal"));
        }
        match tail.strip_prefix(':') {
            Some(port) => (host, Some(port)),
            None if tail.is_empty() => (host, None),
            None => return Err(format!("{label} has text after the IPv6 literal")),
        }
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("{label} must name a hub host"));
    }
    if let Some(port) = port {
        match port.parse::<u16>() {
            Ok(1..) => {}
            _ => return Err(format!("{label} port must be 1-65535")),
        }
    }
    // Then the dialer's own parse (scheme, host, TLS server name), so a URL
    // that passes here is one the transport accepts.
    #[cfg(feature = "sc-tls")]
    bacnet_transport::sc_tls::TlsWebSocket::validate_url(url)
        .map_err(|e| format!("{label} is not usable: {e}"))?;
    Ok(())
}

/// A VMAC, stored as colon-separated hex.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Vmac(pub(crate) [u8; 6]);

/// A device UUID, stored in RFC 4122 hyphenated form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeviceUuid(pub(crate) [u8; 16]);

impl DeviceUuid {
    /// A random (version 4) UUID from the OS generator.
    pub(crate) fn generate() -> Result<Self, String> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| format!("cannot generate a device UUID: {e}"))?;
        bytes[6] = (bytes[6] & 0x0F) | 0x40;
        bytes[8] = (bytes[8] & 0x3F) | 0x80;
        Ok(Self(bytes))
    }
}

impl fmt::Display for Vmac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex_sep(&self.0, ":"))
    }
}

impl fmt::Display for DeviceUuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = &self.0;
        write!(
            f,
            "{}-{}-{}-{}-{}",
            hex(&b[..4]),
            hex(&b[4..6]),
            hex(&b[6..8]),
            hex(&b[8..10]),
            hex(&b[10..])
        )
    }
}

impl std::str::FromStr for Vmac {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        parse_sc_vmac_arg(text).map(Self)
    }
}

impl std::str::FromStr for DeviceUuid {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        parse_sc_device_uuid_arg(text).map(Self)
    }
}

macro_rules! text_serde {
    ($ty:ty) => {
        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                String::deserialize(deserializer)?
                    .parse()
                    .map_err(serde::de::Error::custom)
            }
        }
    };
}
text_serde!(Vmac);
text_serde!(DeviceUuid);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_urls_need_wss_a_host_and_a_nonzero_port() {
        for good in [
            "wss://hub.example.com",
            "WSS://hub.example.com:47808/.bacnet/sc?x=1",
            "wss://192.0.2.10:443",
            "wss://[2001:db8::1]:8443/hub",
            "wss://[::1]",
        ] {
            assert_eq!(check_hub_url("Hub URL", good), Ok(()), "{good}");
        }
        for (bad, why) in [
            ("ws://hub.example.com", "wss://"),
            ("https://hub.example.com", "wss://"),
            ("wss://", "host"),
            ("wss://:443", "host"),
            ("wss://hub:0", "1-65535"),
            ("wss://hub:65536", "1-65535"),
            ("wss://hub:http", "1-65535"),
            ("wss://user:pw@hub", "password"),
            ("wss://[::1", "unclosed"),
            ("wss://[zz]:1", "IPv6"),
            ("wss://hub name", "host"),
        ] {
            let error = check_hub_url("Hub URL", bad).unwrap_err();
            assert!(error.contains(why), "{bad}: {error}");
        }
    }

    #[test]
    fn generated_uuids_are_version_4_and_text_round_trips() {
        let a = DeviceUuid::generate().unwrap();
        let b = DeviceUuid::generate().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.0[6] >> 4, 4);
        assert_eq!(a.0[8] >> 6, 0b10);
        let text = a.to_string();
        assert_eq!(text.len(), 36);
        assert_eq!(text.parse::<DeviceUuid>().unwrap(), a);
        let vmac = Vmac([0x22, 1, 2, 3, 4, 0xab]);
        assert_eq!(vmac.to_string(), "22:01:02:03:04:ab");
        assert_eq!("22:01:02:03:04:ab".parse::<Vmac>().unwrap(), vmac);
        assert!("ff:ff:ff:ff:ff:ff".parse::<Vmac>().is_err());
        assert!(
            "00000000-0000-0000-0000-000000000000"
                .parse::<DeviceUuid>()
                .is_err()
        );
    }

    #[test]
    fn identity_is_assigned_once() {
        let mut sc = Sc::default();
        assert!(sc.assign_identity().unwrap());
        let first = (sc.vmac, sc.device_uuid);
        assert!(!sc.assign_identity().unwrap());
        assert_eq!((sc.vmac, sc.device_uuid), first);
    }
}
