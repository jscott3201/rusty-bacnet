//! Which TLS 1.3 key-exchange groups a BACnet/SC connection may use (#2871).
//!
//! Plain data with no TLS library type in it, so a build without `sc-tls`
//! can still name the policy and the group a [`ScTlsFailure`] carries. The
//! parts that touch the TLS library (the provider built from a policy, the
//! group a handshake settled on) are in `sc_tls`.
//!
//! [`ScTlsFailure`]: super::ScTlsFailure

use std::{fmt, str::FromStr};

use super::ScTlsAlert;

/// Which TLS 1.3 key-exchange groups an SC connection may use.
///
/// One policy belongs to one TLS configuration: a node's hub dials, failover
/// dials, direct dials and direct listener all follow the policy of its
/// `ScNodeTlsConfig`, and a hub follows the policy of its `ScHubTlsConfig`.
/// Nothing in this stack changes the policy after a failed handshake: a
/// refusal is never answered by trying again with fewer or weaker groups.
///
/// The hybrid groups protect a recorded session against later decryption by
/// a quantum computer. Authentication (certificates and their signatures) is
/// not changed by any of these policies: it follows an
/// [`ScAuthenticationPolicy`](super::ScAuthenticationPolicy).
///
/// A build on the FIPS module of the TLS library, on an x86-64 CPU that has
/// AVX2 without BMI2, cannot run ML-KEM (the module stops with an illegal
/// instruction). There [`PreferHybrid`](Self::PreferHybrid) falls back to
/// the classical groups with a warning, and
/// [`HybridRequired`](Self::HybridRequired) is refused when the
/// configuration is built.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScKeyExchangePolicy {
    /// Offer and accept the hybrid post-quantum groups first, then the
    /// classical ones. The default.
    #[default]
    PreferHybrid,
    /// Offer and accept classical groups only, for a peer or middlebox that
    /// is known to mishandle the larger first flight of a hybrid offer. It
    /// lowers protection, so it is warned about at start-up and shown in
    /// status. A failed handshake is never a reason to
    /// choose it: the apparent cause of a refusal can be forged by a station
    /// on the network path.
    ClassicalOnly,
    /// Offer and accept hybrid groups only; a peer without one is refused.
    /// This is outside the required TLS profile of Annex AB.7.4 (as amended
    /// by addendum cd), which has every device support plain secp256r1, so
    /// it is opt-in, warned about at start-up and shown in status.
    HybridRequired,
}

impl ScKeyExchangePolicy {
    /// Every policy, the default first.
    pub const ALL: &'static [Self] = &[
        Self::PreferHybrid,
        Self::ClassicalOnly,
        Self::HybridRequired,
    ];

    /// The policy's name in settings: `prefer-hybrid`, `classical-only` or
    /// `hybrid-required`. [`FromStr`] reads the same names.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PreferHybrid => "prefer-hybrid",
            Self::ClassicalOnly => "classical-only",
            Self::HybridRequired => "hybrid-required",
        }
    }

    /// Whether a connection under this policy may use `group`. A group this
    /// stack does not offer ([`ScKeyExchangeGroup::Other`]) is outside every
    /// policy.
    pub const fn permits(self, group: ScKeyExchangeGroup) -> bool {
        match (self, group.kind()) {
            (_, ScKeyExchangeKind::Unknown) => false,
            (Self::PreferHybrid, _) => true,
            (Self::ClassicalOnly, kind) => matches!(kind, ScKeyExchangeKind::Classical),
            (Self::HybridRequired, kind) => matches!(kind, ScKeyExchangeKind::Hybrid),
        }
    }

    /// The groups this policy allows, in the order they are offered.
    pub fn groups(self) -> impl Iterator<Item = ScKeyExchangeGroup> {
        ScKeyExchangeGroup::OFFERED
            .iter()
            .copied()
            .filter(move |group| self.permits(*group))
    }
}

impl fmt::Display for ScKeyExchangePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A key-exchange policy name that is none of the three.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScKeyExchangePolicyParseError;

impl fmt::Display for ScKeyExchangePolicyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "unknown key-exchange policy: expected prefer-hybrid, classical-only or hybrid-required",
        )
    }
}

impl std::error::Error for ScKeyExchangePolicyParseError {}

impl FromStr for ScKeyExchangePolicy {
    type Err = ScKeyExchangePolicyParseError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|policy| policy.as_str() == name)
            .ok_or(ScKeyExchangePolicyParseError)
    }
}

/// Whether a key-exchange group has a post-quantum part.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScKeyExchangeKind {
    /// A classical curve combined with ML-KEM.
    Hybrid,
    /// A classical curve alone.
    Classical,
    /// A group this stack does not offer; nothing is claimed about it.
    Unknown,
}

impl ScKeyExchangeKind {
    /// `hybrid`, `classical` or `unknown`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hybrid => "hybrid",
            Self::Classical => "classical",
            Self::Unknown => "unknown",
        }
    }
}

/// The code point of a key-exchange group this stack does not offer.
///
/// Only [`ScKeyExchangeGroup::from_code_point`] makes one, and never for a
/// code point that has a named variant, so two equal code points are always
/// equal values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScOtherKeyExchangeGroup(u16);

impl ScOtherKeyExchangeGroup {
    /// The code point.
    pub const fn code_point(self) -> u16 {
        self.0
    }
}

/// A TLS key-exchange group, by its IANA "TLS Supported Groups" entry.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScKeyExchangeGroup {
    /// X25519 combined with ML-KEM-768 (code point 4588).
    X25519Mlkem768,
    /// secp256r1 combined with ML-KEM-768 (code point 4587).
    Secp256r1Mlkem768,
    /// X25519 (code point 29).
    X25519,
    /// secp256r1, the group of the required profile (code point 23).
    Secp256r1,
    /// secp384r1 (code point 24).
    Secp384r1,
    /// Any other group, by its code point; made by
    /// [`from_code_point`](Self::from_code_point) alone. This stack never
    /// offers one.
    Other(ScOtherKeyExchangeGroup),
}

impl ScKeyExchangeGroup {
    /// Every group an SC connection of this stack may use, in offer order:
    /// the hybrids, then the classical groups. Policies only filter it.
    pub const OFFERED: &'static [Self] = &[
        Self::X25519Mlkem768,
        Self::Secp256r1Mlkem768,
        Self::X25519,
        Self::Secp256r1,
        Self::Secp384r1,
    ];

    /// The group with this IANA code point.
    pub const fn from_code_point(code_point: u16) -> Self {
        match code_point {
            4588 => Self::X25519Mlkem768,
            4587 => Self::Secp256r1Mlkem768,
            29 => Self::X25519,
            23 => Self::Secp256r1,
            24 => Self::Secp384r1,
            other => Self::Other(ScOtherKeyExchangeGroup(other)),
        }
    }

    /// The IANA code point.
    pub const fn code_point(self) -> u16 {
        match self {
            Self::X25519Mlkem768 => 4588,
            Self::Secp256r1Mlkem768 => 4587,
            Self::X25519 => 29,
            Self::Secp256r1 => 23,
            Self::Secp384r1 => 24,
            Self::Other(other) => other.code_point(),
        }
    }

    /// The IANA registry's name, or `None` for [`Other`](Self::Other).
    /// [`Display`](fmt::Display) prints this name, or the code point.
    pub const fn name(self) -> Option<&'static str> {
        match self {
            Self::X25519Mlkem768 => Some("X25519MLKEM768"),
            Self::Secp256r1Mlkem768 => Some("SecP256r1MLKEM768"),
            Self::X25519 => Some("x25519"),
            Self::Secp256r1 => Some("secp256r1"),
            Self::Secp384r1 => Some("secp384r1"),
            Self::Other(_) => None,
        }
    }

    /// Hybrid, classical, or unknown for a group this stack does not offer.
    pub const fn kind(self) -> ScKeyExchangeKind {
        match self {
            Self::X25519Mlkem768 | Self::Secp256r1Mlkem768 => ScKeyExchangeKind::Hybrid,
            Self::X25519 | Self::Secp256r1 | Self::Secp384r1 => ScKeyExchangeKind::Classical,
            Self::Other(_) => ScKeyExchangeKind::Unknown,
        }
    }

    /// Whether the group has a post-quantum part.
    pub const fn post_quantum(self) -> bool {
        matches!(self.kind(), ScKeyExchangeKind::Hybrid)
    }
}

impl fmt::Display for ScKeyExchangeGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "group {:#06x}", self.code_point()),
        }
    }
}

/// What a connection's port reports about the TLS session under it, for
/// [`ScLinkStatus`](super::ScLinkStatus). Plain data, so a port outside this
/// crate can report its own, with [`ScLinkTls::new`].
///
/// The policy and the group have one source: a value made from a session
/// report reads both from it, so they cannot disagree with the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScLinkTls {
    key_exchange_policy: ScKeyExchangePolicy,
    key_exchange: Option<ScKeyExchangeGroup>,
    session: Option<std::sync::Arc<super::ScTlsSession>>,
}

impl ScLinkTls {
    /// The key-exchange policy the connection was made under.
    pub fn key_exchange_policy(&self) -> ScKeyExchangePolicy {
        self.key_exchange_policy
    }

    /// The group the handshake settled on, when the TLS library named one.
    pub fn key_exchange(&self) -> Option<ScKeyExchangeGroup> {
        self.key_exchange
    }

    /// The whole report of the session, when the port captured one.
    pub fn session(&self) -> Option<&std::sync::Arc<super::ScTlsSession>> {
        self.session.as_ref()
    }

    /// A session made under `key_exchange_policy` that settled on
    /// `key_exchange`.
    pub const fn new(
        key_exchange_policy: ScKeyExchangePolicy,
        key_exchange: Option<ScKeyExchangeGroup>,
    ) -> Self {
        Self {
            key_exchange_policy,
            key_exchange,
            session: None,
        }
    }

    /// What `session` reports: its policy, its group and the report itself.
    pub fn of_session(session: std::sync::Arc<super::ScTlsSession>) -> Self {
        Self {
            key_exchange_policy: session.key_exchange_policy(),
            key_exchange: session.key_exchange(),
            session: Some(session),
        }
    }
}

/// How this end's key-exchange policy decided a TLS handshake's outcome.
///
/// None of these is a reason to lower the policy. In particular
/// [`RefusedOffer`](Self::RefusedOffer) is an inference from a message that
/// is not authenticated.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScKeyExchangeFailure {
    /// Accepting side: the ClientHello this end received offered no group
    /// its policy allows. That message is not authenticated when it is
    /// read, so a station on the path may have rewritten the offer.
    #[non_exhaustive]
    NoCommonGroup {
        /// This end's policy.
        policy: ScKeyExchangePolicy,
    },
    /// Dialling side: this end offered only its policy's groups and the
    /// handshake ended with `alert` before any server certificate arrived,
    /// which is what a peer without those groups sends.
    ///
    /// Inferred, and forgeable: the alert arrives before any key is agreed,
    /// so it is not authenticated, and a station on the network path can
    /// send it in the peer's place.
    #[non_exhaustive]
    RefusedOffer {
        /// This end's policy.
        policy: ScKeyExchangePolicy,
        /// The alert that ended the handshake.
        alert: ScTlsAlert,
    },
    /// Either side: the handshake finished on a group outside the policy,
    /// and this end closed the connection. The TLS library refuses such a
    /// handshake itself; this is the check behind it.
    #[non_exhaustive]
    OutsidePolicy {
        /// This end's policy.
        policy: ScKeyExchangePolicy,
        /// The group the handshake settled on, when the TLS library named one.
        negotiated: Option<ScKeyExchangeGroup>,
    },
}

/// The three failures, for a front end's tests: outside this crate the
/// variants cannot be built, and a real one comes only from a handshake.
#[cfg(any(test, feature = "test-support"))]
impl ScKeyExchangeFailure {
    /// [`NoCommonGroup`](Self::NoCommonGroup) under `policy`.
    pub const fn no_common_group(policy: ScKeyExchangePolicy) -> Self {
        Self::NoCommonGroup { policy }
    }

    /// [`RefusedOffer`](Self::RefusedOffer) under `policy`, ended by `alert`.
    pub const fn refused_offer(policy: ScKeyExchangePolicy, alert: ScTlsAlert) -> Self {
        Self::RefusedOffer { policy, alert }
    }

    /// [`OutsidePolicy`](Self::OutsidePolicy) under `policy`.
    pub const fn outside_policy(
        policy: ScKeyExchangePolicy,
        negotiated: Option<ScKeyExchangeGroup>,
    ) -> Self {
        Self::OutsidePolicy { policy, negotiated }
    }
}

impl ScKeyExchangeFailure {
    /// The policy that decided the outcome.
    pub const fn policy(self) -> ScKeyExchangePolicy {
        match self {
            Self::NoCommonGroup { policy }
            | Self::RefusedOffer { policy, .. }
            | Self::OutsidePolicy { policy, .. } => policy,
        }
    }
}

impl fmt::Display for ScKeyExchangeFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCommonGroup { policy } => write!(
                f,
                "the ClientHello this end received offered no key-exchange group that its \
                 {policy} policy allows"
            ),
            Self::RefusedOffer { policy, alert } => write!(
                f,
                "the handshake ended with {} before any server certificate, after this \
                 end offered only the groups of its {policy} policy; a peer without those \
                 groups does this, and so can any station on the network path",
                AlertName(*alert)
            ),
            Self::OutsidePolicy {
                policy,
                negotiated: Some(group),
            } => write!(
                f,
                "the handshake settled on {group}, outside this end's {policy} policy"
            ),
            Self::OutsidePolicy {
                policy,
                negotiated: None,
            } => write!(
                f,
                "the handshake named no key-exchange group, which this end's {policy} policy \
                 does not allow"
            ),
        }
    }
}

/// An alert as its TLS name and number, for the alerts that refuse an offer.
pub(super) struct AlertName(pub(super) ScTlsAlert);

impl fmt::Display for AlertName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            ScTlsAlert::Other(40) => f.write_str("alert handshake_failure (40)"),
            ScTlsAlert::Other(47) => f.write_str("alert illegal_parameter (47)"),
            ScTlsAlert::Other(71) => f.write_str("alert insufficient_security (71)"),
            ScTlsAlert::Other(number) => write!(f, "alert {number}"),
            named => write!(f, "alert {named:?}"),
        }
    }
}

#[cfg(test)]
#[path = "key_exchange_tests.rs"]
mod tests;
