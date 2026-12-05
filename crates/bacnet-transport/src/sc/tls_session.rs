//! What one BACnet/SC TLS connection negotiated, as plain data (#2871).
//!
//! No TLS library type is in here, so every build can name these values and
//! a surface can print them without `sc-tls`. The capture from a finished
//! handshake and the certificate decoding are in `sc_tls::session`.
//!
//! The names are in one place: [`super::algorithm_names`] holds every table
//! (groups are in [`super::ScKeyExchangeGroup`]), and the `name()` methods
//! here read it.

use std::fmt;

use super::algorithm_names as names;
use super::{
    ScAuthenticationPolicy, ScKeyExchangeGroup, ScKeyExchangeKind, ScKeyExchangePolicy,
    ScPeerChainLimit,
};

/// How TLS authenticated this physical connection.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScHandshakeKind {
    /// A full handshake (including one with a HelloRetryRequest).
    Full,
    /// Authentication was inherited from a resumed session. Certificates need
    /// not have been sent or validated again on this connection.
    Resumed,
    /// The TLS implementation did not supply the handshake kind.
    Unknown,
}

/// Which end of the connection this stack was.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScTlsSide {
    /// This end dialled: it was the TLS client.
    Dialled,
    /// This end accepted: it was the TLS server.
    Accepted,
}

/// What a connection learned about the peer's certificate and the host name
/// this end dialled (#2855).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScPeerNameOutcome {
    /// The certificate names the host the URL dialled.
    Matched,
    /// The certificate does not name the dialled host, and was accepted
    /// because the hub name check is off. Every other check passed.
    NotMatched,
    /// Not seen on this connection, which resumed a session (or whose
    /// handshake kind the TLS library did not report): the library's
    /// verifier checked the name when the session began. Only a dial with
    /// the default hub checks, or a direct one, resumes a session; a dial
    /// with the name check off or a pin set runs every check each time.
    NotObserved,
    /// This end accepted the connection, and the accepting side checks no
    /// name.
    NotChecked,
}

impl ScPeerNameOutcome {
    /// `matched`, `not-matched`, `not-observed` or `not-checked`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::NotMatched => "not-matched",
            Self::NotObserved => "not-observed",
            Self::NotChecked => "not-checked",
        }
    }
}

/// Whether a connection's peer key was checked against the hub key pins
/// (#2855). A connection with pins set either matched one or was refused.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScKeyPinOutcome {
    /// No pin applied: none is set, or the connection is not a hub dial.
    NoneSet,
    /// The peer's key matched one of the hub key pins.
    Matched,
}

impl ScKeyPinOutcome {
    /// `none-set` or `matched`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoneSet => "none-set",
            Self::Matched => "matched",
        }
    }
}

macro_rules! other_code {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        ///
        /// Only `from_code_point` makes one, and never for a code point that
        /// has a named variant, so two equal code points are always equal
        /// values.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub struct $name(u16);

        impl $name {
            /// The code point.
            pub const fn code_point(self) -> u16 {
                self.0
            }
        }
    };
}
other_code!(
    /// The code point of a TLS version this stack has no name for.
    ScOtherTlsVersion
);
other_code!(
    /// The code point of a cipher suite this stack has no name for.
    ScOtherCipherSuite
);
other_code!(
    /// The code point of a signature scheme this stack has no name for.
    ScOtherSignatureScheme
);

/// A TLS protocol version, by its code point.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScTlsVersion {
    /// TLS 1.3 (0x0304), the only version this stack's SC connections use.
    Tls13,
    /// Any other version, by its code point; made by
    /// [`from_code_point`](Self::from_code_point) alone.
    Other(ScOtherTlsVersion),
}

impl ScTlsVersion {
    /// The version with this code point.
    pub const fn from_code_point(code_point: u16) -> Self {
        match code_point {
            0x0304 => Self::Tls13,
            other => Self::Other(ScOtherTlsVersion(other)),
        }
    }

    /// The code point.
    pub const fn code_point(self) -> u16 {
        match self {
            Self::Tls13 => 0x0304,
            Self::Other(other) => other.code_point(),
        }
    }

    /// `TLS 1.3`, or `None` for another version.
    pub const fn name(self) -> Option<&'static str> {
        match self {
            Self::Tls13 => Some("TLS 1.3"),
            Self::Other(_) => None,
        }
    }
}

/// A TLS cipher suite, by its IANA "TLS Cipher Suites" entry.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScCipherSuite {
    /// TLS_AES_256_GCM_SHA384 (0x1302).
    Aes256GcmSha384,
    /// TLS_AES_128_GCM_SHA256 (0x1301), the suite of the required profile.
    Aes128GcmSha256,
    /// TLS_CHACHA20_POLY1305_SHA256 (0x1303).
    Chacha20Poly1305Sha256,
    /// Any other suite, by its code point; made by
    /// [`from_code_point`](Self::from_code_point) alone.
    Other(ScOtherCipherSuite),
}

impl ScCipherSuite {
    /// The suite with this IANA code point.
    pub fn from_code_point(code_point: u16) -> Self {
        names::CIPHER_SUITES
            .iter()
            .find(|(_, code, _)| *code == code_point)
            .map_or(
                Self::Other(ScOtherCipherSuite(code_point)),
                |(suite, ..)| *suite,
            )
    }

    /// The IANA code point.
    pub fn code_point(self) -> u16 {
        match self {
            Self::Other(other) => other.code_point(),
            known => names::CIPHER_SUITES
                .iter()
                .find(|(suite, ..)| *suite == known)
                .map_or(0, |(_, code, _)| *code),
        }
    }

    /// The IANA registry's name, or `None` for [`Other`](Self::Other).
    pub fn name(self) -> Option<&'static str> {
        names::CIPHER_SUITES
            .iter()
            .find(|(suite, ..)| *suite == self)
            .map(|(.., name)| *name)
    }
}

/// A TLS signature scheme, by its IANA "TLS SignatureScheme" entry: what a
/// handshake signature, or a certificate's, may be made with.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)] // each variant is its registry entry, named by `name()`
pub enum ScSignatureScheme {
    EcdsaSecp256r1Sha256,
    EcdsaSecp384r1Sha384,
    EcdsaSecp521r1Sha512,
    Ed25519,
    Ed448,
    RsaPssRsaeSha256,
    RsaPssRsaeSha384,
    RsaPssRsaeSha512,
    RsaPkcs1Sha256,
    RsaPkcs1Sha384,
    RsaPkcs1Sha512,
    MlDsa44,
    MlDsa65,
    MlDsa87,
    /// Any other scheme, by its code point; made by
    /// [`from_code_point`](Self::from_code_point) alone.
    Other(ScOtherSignatureScheme),
}

impl ScSignatureScheme {
    /// The scheme with this IANA code point.
    pub fn from_code_point(code_point: u16) -> Self {
        names::SIGNATURE_SCHEMES
            .iter()
            .find(|(_, code, _)| *code == code_point)
            .map_or(
                Self::Other(ScOtherSignatureScheme(code_point)),
                |(scheme, ..)| *scheme,
            )
    }

    /// The IANA code point.
    pub fn code_point(self) -> u16 {
        match self {
            Self::Other(other) => other.code_point(),
            known => names::SIGNATURE_SCHEMES
                .iter()
                .find(|(scheme, ..)| *scheme == known)
                .map_or(0, |(_, code, _)| *code),
        }
    }

    /// The IANA registry's name (`ecdsa_secp256r1_sha256`), or `None` for
    /// [`Other`](Self::Other).
    pub fn name(self) -> Option<&'static str> {
        names::SIGNATURE_SCHEMES
            .iter()
            .find(|(scheme, ..)| *scheme == self)
            .map(|(.., name)| *name)
    }

    /// Whether TLS 1.3 allows the scheme only in certificates, not for the
    /// handshake's own signature (the RSA PKCS#1 v1.5 schemes).
    pub const fn certificates_only(self) -> bool {
        matches!(
            self,
            Self::RsaPkcs1Sha256 | Self::RsaPkcs1Sha384 | Self::RsaPkcs1Sha512
        )
    }

    /// Whether the scheme is a post-quantum signature (ML-DSA).
    pub const fn post_quantum(self) -> bool {
        matches!(self, Self::MlDsa44 | Self::MlDsa65 | Self::MlDsa87)
    }
}

macro_rules! display_by_name {
    ($($type:ty => $what:literal),+ $(,)?) => {$(
        impl fmt::Display for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self.name() {
                    Some(name) => f.write_str(name),
                    None => write!(f, concat!($what, " {:#06x}"), self.code_point()),
                }
            }
        }
    )+};
}
display_by_name!(ScTlsVersion => "TLS version", ScCipherSuite => "cipher suite", ScSignatureScheme => "signature scheme");

/// The longest object identifier text an [`ScOid`] keeps, in characters.
pub const MAX_OID_TEXT: usize = 64;

/// An object identifier this stack has no name for, as dotted text of at
/// most [`MAX_OID_TEXT`] characters.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScOid {
    text: String,
    truncated: bool,
}

impl ScOid {
    /// Keep the first [`MAX_OID_TEXT`] characters of `text`. Characters
    /// other than digits and dots are dropped: the text comes from a peer.
    pub fn new(text: &str) -> Self {
        let mut kept = String::new();
        let mut truncated = false;
        for c in text.chars().filter(|c| c.is_ascii_digit() || *c == '.') {
            if kept.len() == MAX_OID_TEXT {
                truncated = true;
                break;
            }
            kept.push(c);
        }
        Self {
            text: kept,
            truncated,
        }
    }

    /// The dotted text, possibly cut short.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the identifier was longer than the text kept.
    pub const fn truncated(&self) -> bool {
        self.truncated
    }
}

impl fmt::Display for ScOid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.text.is_empty() {
            return f.write_str("OID (unreadable)");
        }
        let more = if self.truncated { "..." } else { "" };
        write!(f, "OID {}{more}", self.text)
    }
}

/// A certificate's public key algorithm, with the curve or the modulus size.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ScPublicKeyAlgorithm {
    /// An elliptic-curve key on P-256, the key of the required profile.
    EcP256,
    /// An elliptic-curve key on P-384.
    EcP384,
    /// An elliptic-curve key on P-521.
    EcP521,
    /// Ed25519.
    Ed25519,
    /// Ed448.
    Ed448,
    /// RSA, with its modulus size in bits (0 when the key did not decode).
    Rsa {
        /// Modulus size.
        bits: u16,
    },
    /// RSA restricted to RSASSA-PSS, with its modulus size in bits.
    RsaPss {
        /// Modulus size.
        bits: u16,
    },
    /// ML-DSA-44.
    MlDsa44,
    /// ML-DSA-65.
    MlDsa65,
    /// ML-DSA-87.
    MlDsa87,
    /// An algorithm this stack has no name for.
    Other(ScOid),
    /// The certificate did not decode.
    Unknown,
}

impl ScPublicKeyAlgorithm {
    /// The algorithm with this object identifier. `curve` is the named-curve
    /// identifier of an elliptic-curve key's parameters and `rsa_bits` an
    /// RSA key's modulus size; each is ignored for other algorithms.
    pub fn from_oid(oid: &str, curve: Option<&str>, rsa_bits: u16) -> Self {
        match oid {
            names::OID_EC_PUBLIC_KEY => match curve {
                Some(names::OID_CURVE_P256) => Self::EcP256,
                Some(names::OID_CURVE_P384) => Self::EcP384,
                Some(names::OID_CURVE_P521) => Self::EcP521,
                Some(other) => Self::Other(ScOid::new(other)),
                None => Self::Other(ScOid::new(oid)),
            },
            names::OID_RSA => Self::Rsa { bits: rsa_bits },
            names::OID_RSA_PSS => Self::RsaPss { bits: rsa_bits },
            names::OID_ED25519 => Self::Ed25519,
            names::OID_ED448 => Self::Ed448,
            names::OID_ML_DSA_44 => Self::MlDsa44,
            names::OID_ML_DSA_65 => Self::MlDsa65,
            names::OID_ML_DSA_87 => Self::MlDsa87,
            other => Self::Other(ScOid::new(other)),
        }
    }

    /// Whether the key is a post-quantum one (ML-DSA).
    pub const fn post_quantum(&self) -> bool {
        matches!(self, Self::MlDsa44 | Self::MlDsa65 | Self::MlDsa87)
    }
}

impl fmt::Display for ScPublicKeyAlgorithm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EcP256 => f.write_str("ECDSA P-256"),
            Self::EcP384 => f.write_str("ECDSA P-384"),
            Self::EcP521 => f.write_str("ECDSA P-521"),
            Self::Ed25519 => f.write_str("Ed25519"),
            Self::Ed448 => f.write_str("Ed448"),
            Self::Rsa { bits: 0 } => f.write_str("RSA"),
            Self::Rsa { bits } => write!(f, "RSA {bits}"),
            Self::RsaPss { bits: 0 } => f.write_str("RSASSA-PSS"),
            Self::RsaPss { bits } => write!(f, "RSASSA-PSS {bits}"),
            Self::MlDsa44 => f.write_str("ML-DSA-44"),
            Self::MlDsa65 => f.write_str("ML-DSA-65"),
            Self::MlDsa87 => f.write_str("ML-DSA-87"),
            Self::Other(oid) => oid.fmt(f),
            Self::Unknown => f.write_str("unknown"),
        }
    }
}

/// The algorithm a certificate was signed with by its issuer.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)] // each variant is named by its Display text
pub enum ScSignatureAlgorithm {
    EcdsaSha256,
    EcdsaSha384,
    EcdsaSha512,
    RsaPkcs1Sha1,
    RsaPkcs1Sha256,
    RsaPkcs1Sha384,
    RsaPkcs1Sha512,
    RsaPss,
    Ed25519,
    Ed448,
    MlDsa44,
    MlDsa65,
    MlDsa87,
    /// An algorithm this stack has no name for.
    Other(ScOid),
    /// The certificate did not decode.
    Unknown,
}

impl ScSignatureAlgorithm {
    /// The algorithm with this object identifier.
    pub fn from_oid(oid: &str) -> Self {
        names::CERTIFICATE_SIGNATURES
            .iter()
            .find(|(_, known, _)| *known == oid)
            .map_or_else(
                || Self::Other(ScOid::new(oid)),
                |(algorithm, ..)| algorithm.clone(),
            )
    }

    /// Whether the signature is a post-quantum one (ML-DSA).
    pub const fn post_quantum(&self) -> bool {
        matches!(self, Self::MlDsa44 | Self::MlDsa65 | Self::MlDsa87)
    }
}

impl fmt::Display for ScSignatureAlgorithm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Other(oid) => oid.fmt(f),
            Self::Unknown => f.write_str("unknown"),
            known => f.write_str(
                names::CERTIFICATE_SIGNATURES
                    .iter()
                    .find(|(algorithm, ..)| algorithm == known)
                    .map_or("unknown", |(.., name)| *name),
            ),
        }
    }
}

/// The two algorithms read from one certificate. Decoding never fails: a
/// certificate that does not parse gives `Unknown` for both.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScCertificateAlgorithms {
    /// The certificate's own key.
    pub public_key: ScPublicKeyAlgorithm,
    /// The algorithm its issuer signed it with.
    pub signature: ScSignatureAlgorithm,
}

impl ScCertificateAlgorithms {
    /// A certificate that did not decode.
    pub const UNKNOWN: Self =
        Self::new(ScPublicKeyAlgorithm::Unknown, ScSignatureAlgorithm::Unknown);

    /// A certificate with this key, signed by its issuer with `signature`.
    pub const fn new(public_key: ScPublicKeyAlgorithm, signature: ScSignatureAlgorithm) -> Self {
        Self {
            public_key,
            signature,
        }
    }
}

/// The most certificates after the leaf that an [`ScTlsSession`] decodes.
/// A BACnet/SC chain is a leaf, an issuing CA and at most a root.
pub const MAX_PRESENTED: usize = 4;

/// What the peer's leaf certificate alone says about its authentication:
/// the leaf's own key and the signature its issuer put on it.
///
/// **The path above the leaf is not judged.** The issuer's own key and
/// every certificate up to the trust anchor may be classical under a leaf
/// that reads [`LeafPostQuantum`](Self::LeafPostQuantum), and a forged
/// classical link anywhere in that path defeats the leaf. This value is
/// therefore never a statement that a connection's authentication is
/// post-quantum; it says which kind of leaf a peer presented.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScLeafAuthenticationKind {
    /// The leaf's key and the signature on the leaf are both post-quantum
    /// (ML-DSA). Nothing is said about the issuer's key or the path above.
    LeafPostQuantum,
    /// The leaf's key or the signature on the leaf is a classical algorithm
    /// this stack has a name for.
    LeafClassical,
    /// The leaf did not decode, or its key or the signature on it is an
    /// algorithm this stack has no name for: nothing is claimed.
    Unknown,
}

/// What one TLS connection negotiated: owned, decoded and bounded, with no
/// secret and no peer identity in it.
///
/// Only [`leaf`](Self::leaf) describes authentication: it is the
/// certificate the TLS library's verifier accepted. The TLS library hands
/// over the other certificates in the order the peer sent them, not the path
/// it validated, so [`presented`](Self::presented) may hold certificates the
/// verifier never used. They are reported as presented and feed no summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScTlsSession {
    pub(crate) side: ScTlsSide,
    pub(crate) policy: ScKeyExchangePolicy,
    pub(crate) authentication: ScAuthenticationPolicy,
    pub(crate) fips_fallback: bool,
    pub(crate) handshake: ScHandshakeKind,
    pub(crate) hello_retry: Option<bool>,
    pub(crate) version: Option<ScTlsVersion>,
    pub(crate) cipher_suite: Option<ScCipherSuite>,
    pub(crate) key_exchange: Option<ScKeyExchangeGroup>,
    pub(crate) leaf: ScCertificateAlgorithms,
    pub(crate) presented: Vec<ScCertificateAlgorithms>,
    pub(crate) presented_omitted: u16,
    pub(crate) peer_name: ScPeerNameOutcome,
    pub(crate) key_pin: ScKeyPinOutcome,
    pub(crate) peer_chain_limit: ScPeerChainLimit,
    pub(crate) peer_signature_scheme: Option<ScSignatureScheme>,
}

#[cfg(any(test, feature = "test-support"))]
impl ScTlsSession {
    /// A report with these values, for a front end's tests: a full
    /// handshake that dialled under the default peer chain limit, whose
    /// certificate named the host and whose key no pin was checked against,
    /// with no certificate beside the leaf, and whose peer signed the
    /// handshake with `ecdsa_secp256r1_sha256`. A real one comes only from
    /// a finished handshake.
    pub fn for_tests(
        policy: ScKeyExchangePolicy,
        key_exchange: Option<ScKeyExchangeGroup>,
        leaf: ScCertificateAlgorithms,
    ) -> Self {
        Self {
            side: ScTlsSide::Dialled,
            policy,
            authentication: ScAuthenticationPolicy::AnySupported,
            fips_fallback: false,
            handshake: ScHandshakeKind::Full,
            hello_retry: Some(false),
            version: Some(ScTlsVersion::Tls13),
            cipher_suite: Some(ScCipherSuite::Aes256GcmSha384),
            key_exchange,
            leaf,
            presented: Vec::new(),
            presented_omitted: 0,
            peer_name: ScPeerNameOutcome::Matched,
            key_pin: ScKeyPinOutcome::NoneSet,
            peer_chain_limit: ScPeerChainLimit::DEFAULT,
            peer_signature_scheme: Some(ScSignatureScheme::EcdsaSecp256r1Sha256),
        }
    }

    /// The same report with these hub identity outcomes (#2855).
    #[must_use]
    pub fn with_identity(mut self, peer_name: ScPeerNameOutcome, key_pin: ScKeyPinOutcome) -> Self {
        self.peer_name = peer_name;
        self.key_pin = key_pin;
        self
    }

    /// The same report, made under this peer chain limit (#2902).
    #[must_use]
    pub fn with_peer_chain_limit(mut self, limit: ScPeerChainLimit) -> Self {
        self.peer_chain_limit = limit;
        self
    }

    /// The same report, with the peer's handshake signed with `scheme`, or
    /// with no signature seen (`None`) (#2904).
    #[must_use]
    pub fn with_peer_signature_scheme(mut self, scheme: Option<ScSignatureScheme>) -> Self {
        self.peer_signature_scheme = scheme;
        self
    }

    /// The same report, made under this authentication policy (#2872).
    #[must_use]
    pub fn with_authentication_policy(mut self, policy: ScAuthenticationPolicy) -> Self {
        self.authentication = policy;
        self
    }

    /// The same report for a configuration that asked for `prefer-hybrid`
    /// and that the FIPS guard lowered to classical groups.
    #[must_use]
    pub fn after_fips_fallback(mut self) -> Self {
        self.policy = ScKeyExchangePolicy::ClassicalOnly;
        self.fips_fallback = true;
        self
    }

    /// The same report as a resumed handshake that accepted, with these
    /// certificates presented after the leaf and `omitted` more counted,
    /// and no handshake signature seen.
    #[must_use]
    pub fn resumed_with_presented(
        mut self,
        presented: Vec<ScCertificateAlgorithms>,
        omitted: u16,
    ) -> Self {
        self.side = ScTlsSide::Accepted;
        self.handshake = ScHandshakeKind::Resumed;
        self.hello_retry = None;
        self.presented = presented;
        self.presented_omitted = omitted;
        self.peer_name = ScPeerNameOutcome::NotChecked;
        self.key_pin = ScKeyPinOutcome::NoneSet;
        self.peer_signature_scheme = None;
        self
    }
}

impl ScTlsSession {
    /// Which end this stack was.
    pub fn side(&self) -> ScTlsSide {
        self.side
    }

    /// This end's authentication policy when the handshake ran (#2872).
    /// Under `ml-dsa-required` the TLS library verified every signature of
    /// the peer's chain, and the handshake's own, with ML-DSA-65 or
    /// ML-DSA-87.
    pub fn authentication_policy(&self) -> ScAuthenticationPolicy {
        self.authentication
    }

    /// This end's key-exchange policy when the handshake ran.
    pub fn key_exchange_policy(&self) -> ScKeyExchangePolicy {
        self.policy
    }

    /// Whether that policy is `ClassicalOnly` because the configuration
    /// asked for `PreferHybrid` and the TLS library's FIPS module cannot
    /// run ML-KEM on this CPU: a copy, taken at the handshake, of what
    /// `ScNodeTlsConfig::key_exchange_fips_fallback` or
    /// `ScHubTlsConfig::key_exchange_fips_fallback` said, so a report can
    /// show that `ClassicalOnly` was not the configured policy. A session
    /// on a configuration that asked for `ClassicalOnly` reads false.
    pub fn key_exchange_fips_fallback(&self) -> bool {
        self.fips_fallback
    }

    /// Full or resumed. A resumed handshake ran a new key exchange, and
    /// reports the certificates of the session it resumed.
    pub fn handshake(&self) -> ScHandshakeKind {
        self.handshake
    }

    /// Whether a full handshake took a HelloRetryRequest (one more round
    /// trip, because the first key share was not for the group chosen).
    /// `None` for a resumed handshake, where the TLS library does not say.
    pub fn hello_retry(&self) -> Option<bool> {
        self.hello_retry
    }

    /// The protocol version, when the TLS library named one.
    pub fn version(&self) -> Option<ScTlsVersion> {
        self.version
    }

    /// The cipher suite, when the TLS library named one.
    pub fn cipher_suite(&self) -> Option<ScCipherSuite> {
        self.cipher_suite
    }

    /// The key-exchange group, when the TLS library named one.
    pub fn key_exchange(&self) -> Option<ScKeyExchangeGroup> {
        self.key_exchange
    }

    /// The algorithms of the certificate that authenticated the peer.
    pub fn leaf(&self) -> &ScCertificateAlgorithms {
        &self.leaf
    }

    /// The algorithms of the other certificates the peer sent, in the order
    /// sent: at most [`MAX_PRESENTED`], **as presented and not verified**.
    pub fn presented(&self) -> &[ScCertificateAlgorithms] {
        &self.presented
    }

    /// How many more certificates the peer sent than
    /// [`presented`](Self::presented) holds. They were counted, not decoded.
    pub fn presented_omitted(&self) -> u16 {
        self.presented_omitted
    }

    /// Whether the peer's certificate named the host this end dialled
    /// (#2855). A hub dial with the hub name check off can read
    /// [`NotMatched`](ScPeerNameOutcome::NotMatched); every other dial
    /// either matched or was refused.
    pub fn peer_name(&self) -> ScPeerNameOutcome {
        self.peer_name
    }

    /// Whether the peer's key matched one of the hub key pins (#2855).
    pub fn key_pin(&self) -> ScKeyPinOutcome {
        self.key_pin
    }

    /// This end's peer chain limit when the handshake ran (#2902): the most
    /// certificates the peer could present, its leaf included. A copy taken
    /// from the configuration that made the connection, as the
    /// [`key_exchange_policy`](Self::key_exchange_policy) is, so a
    /// configuration built later with another limit changes nothing this
    /// session reports. A resumed session was counted when it began, under
    /// the same limit: each configuration keeps its own session cache.
    pub fn peer_chain_limit(&self) -> ScPeerChainLimit {
        self.peer_chain_limit
    }

    /// The signature scheme of the peer's CertificateVerify, the handshake
    /// signature made with its leaf's key (#2904), noted once the TLS
    /// library's own verifier had accepted that signature. `None` when this
    /// connection carried none: a resumed session, whose peer signed when
    /// the session began, as [`peer_name`](Self::peer_name) reads
    /// [`NotObserved`](ScPeerNameOutcome::NotObserved) on a resumed dial.
    pub fn peer_signature_scheme(&self) -> Option<ScSignatureScheme> {
        self.peer_signature_scheme
    }

    /// Whether the key exchange has a post-quantum part. `Unknown` when the
    /// TLS library named no group, or one this stack does not offer.
    pub fn key_exchange_kind(&self) -> ScKeyExchangeKind {
        self.key_exchange
            .map_or(ScKeyExchangeKind::Unknown, ScKeyExchangeGroup::kind)
    }

    /// Which kind of leaf the peer presented, from the leaf's key and the
    /// signature on it alone: a certificate that was merely presented cannot
    /// change it, and the path above the leaf is not judged (see
    /// [`ScLeafAuthenticationKind`]). An algorithm without a name in either
    /// place gives `Unknown`, never classical.
    pub fn leaf_authentication_kind(&self) -> ScLeafAuthenticationKind {
        use ScPublicKeyAlgorithm as Key;
        use ScSignatureAlgorithm as Signature;
        match (&self.leaf.public_key, &self.leaf.signature) {
            (Key::Unknown | Key::Other(_), _) | (_, Signature::Unknown | Signature::Other(_)) => {
                ScLeafAuthenticationKind::Unknown
            }
            (key, signature) if key.post_quantum() && signature.post_quantum() => {
                ScLeafAuthenticationKind::LeafPostQuantum
            }
            _ => ScLeafAuthenticationKind::LeafClassical,
        }
    }
}

#[cfg(test)]
#[path = "tls_session_tests.rs"]
mod tests;
