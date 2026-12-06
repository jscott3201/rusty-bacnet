//! What a BACnet/SC TLS configuration can negotiate, as plain data (#2871):
//! the input to a PICS, which lists what a device supports beyond the TLS
//! profile every BACnet/SC implementation must have (Annex AB.7.4 as
//! addendum cd to 135-2020 rewrites it).
//!
//! The values are read from a built configuration by `sc_tls::algorithms`;
//! nothing here is a second list of what the stack offers.

use super::{
    ScAuthenticationPolicy, ScCipherSuite, ScHubCheck, ScKeyExchangeGroup, ScKeyExchangePolicy,
    ScSignatureScheme, ScTlsVersion,
};

/// The TLS profile every BACnet/SC implementation supports: TLS 1.3 with
/// this suite, this signature scheme and this key-exchange group.
pub const REQUIRED_VERSION: ScTlsVersion = ScTlsVersion::Tls13;
/// The cipher suite of the required profile.
pub const REQUIRED_CIPHER_SUITE: ScCipherSuite = ScCipherSuite::Aes128GcmSha256;
/// The signature scheme of the required profile.
pub const REQUIRED_SIGNATURE: ScSignatureScheme = ScSignatureScheme::EcdsaSecp256r1Sha256;
/// The key-exchange group of the required profile.
pub const REQUIRED_KEY_EXCHANGE: ScKeyExchangeGroup = ScKeyExchangeGroup::Secp256r1;

/// The versions, suites, groups and signature schemes one configuration can
/// negotiate, in the configuration's own order of preference.
///
/// What this end can **verify** and what it **signs with** are separate:
/// the first is the TLS library's verification table, the second follows
/// from this end's own key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScTlsAlgorithms {
    pub(crate) policy: ScKeyExchangePolicy,
    pub(crate) authentication: ScAuthenticationPolicy,
    pub(crate) versions: Vec<ScTlsVersion>,
    pub(crate) cipher_suites: Vec<ScCipherSuite>,
    pub(crate) key_exchanges: Vec<ScKeyExchangeGroup>,
    pub(crate) verifies: Vec<ScSignatureScheme>,
    pub(crate) signs_with: Option<ScSignatureScheme>,
    pub(crate) hub_check: Option<ScHubCheck>,
}

/// One part of an [`ScTlsAlgorithms`], as
/// [`differing_parts`](ScTlsAlgorithms::differing_parts) names it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScTlsAlgorithmsPart {
    /// The key-exchange policy.
    KeyExchangePolicy,
    /// The authentication policy (#2872).
    AuthenticationPolicy,
    /// The protocol versions.
    Versions,
    /// The cipher suites.
    CipherSuites,
    /// The key-exchange groups.
    KeyExchanges,
    /// The signature schemes this end verifies.
    Verifies,
    /// The scheme this end signs with.
    SignsWith,
    /// How a node's hub dials check the hub (#2855).
    HubCheck,
}

/// The part of an [`ScTlsAlgorithms`] outside the required profile.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScTlsBeyondProfile {
    /// Versions other than TLS 1.3.
    pub versions: Vec<ScTlsVersion>,
    /// Suites other than the profile's.
    pub cipher_suites: Vec<ScCipherSuite>,
    /// Groups other than the profile's.
    pub key_exchanges: Vec<ScKeyExchangeGroup>,
    /// Schemes other than the profile's that this end verifies in a
    /// handshake signature and in certificates.
    pub signatures: Vec<ScSignatureScheme>,
    /// Schemes this end verifies in certificates only.
    pub certificate_signatures: Vec<ScSignatureScheme>,
}

impl ScTlsAlgorithms {
    /// The key-exchange policy the configuration runs under.
    pub fn key_exchange_policy(&self) -> ScKeyExchangePolicy {
        self.policy
    }

    /// The authentication policy the configuration runs under (#2872).
    /// Under `ml-dsa-required`, [`verifies`](Self::verifies) holds the
    /// policy's schemes alone.
    pub fn authentication_policy(&self) -> ScAuthenticationPolicy {
        self.authentication
    }

    /// The protocol versions.
    pub fn versions(&self) -> &[ScTlsVersion] {
        &self.versions
    }

    /// The cipher suites.
    pub fn cipher_suites(&self) -> &[ScCipherSuite] {
        &self.cipher_suites
    }

    /// The key-exchange groups.
    pub fn key_exchanges(&self) -> &[ScKeyExchangeGroup] {
        &self.key_exchanges
    }

    /// The signature schemes this end can verify, from a peer's handshake
    /// signature and in the peer's certificates.
    pub fn verifies(&self) -> &[ScSignatureScheme] {
        &self.verifies
    }

    /// The scheme this end's own key signs a handshake with, towards a peer
    /// that accepts every scheme this stack does. `None` when the value was
    /// read without a key (`ScTlsAlgorithms::for_policy`, with `sc-tls`).
    pub fn signs_with(&self) -> Option<ScSignatureScheme> {
        self.signs_with
    }

    /// How the configuration's hub dials check the hub (#2855): its host
    /// name check and how many key pins are set. `None` for a hub's own
    /// configuration, which dials no hub, and for a value read without a
    /// node configuration, unless [`with_hub_check`](Self::with_hub_check)
    /// declared one.
    pub fn hub_check(&self) -> Option<ScHubCheck> {
        self.hub_check
    }

    /// The same value with `check` declared as its hub check: for a node
    /// declaration made without a node configuration. A node configuration's
    /// own value already carries its check.
    #[must_use]
    pub fn with_hub_check(mut self, check: ScHubCheck) -> Self {
        self.hub_check = Some(check);
        self
    }

    /// Whether the configuration offers the required profile's version,
    /// suite and group and verifies its signature scheme: what it takes to
    /// accept a peer that has the required profile and nothing else.
    /// `HybridRequired` does not: it leaves the profile's group out.
    ///
    /// This says nothing about this end's own signature; see
    /// [`signs_with_required_scheme`](Self::signs_with_required_scheme).
    pub fn offers_and_verifies_required_profile(&self) -> bool {
        self.versions.contains(&REQUIRED_VERSION)
            && self.cipher_suites.contains(&REQUIRED_CIPHER_SUITE)
            && self.key_exchanges.contains(&REQUIRED_KEY_EXCHANGE)
            && self.verifies.contains(&REQUIRED_SIGNATURE)
    }

    /// Whether this end's own key signs a handshake with the required
    /// profile's scheme, which is the only one a peer with that profile
    /// alone can verify. `None` when the value was read without a key.
    pub fn signs_with_required_scheme(&self) -> Option<bool> {
        self.signs_with.map(|scheme| scheme == REQUIRED_SIGNATURE)
    }

    /// The parts in which `self` and `other` differ, in the order of
    /// [`ScTlsAlgorithmsPart`]. Every field of the value is compared here,
    /// so the list is empty only for equal values.
    pub fn differing_parts(&self, other: &Self) -> Vec<ScTlsAlgorithmsPart> {
        use ScTlsAlgorithmsPart as Part;
        // Destructured, so a new field cannot be left out of the comparison.
        let Self {
            policy,
            authentication,
            versions,
            cipher_suites,
            key_exchanges,
            verifies,
            signs_with,
            hub_check,
        } = self;
        [
            (Part::KeyExchangePolicy, *policy != other.policy),
            (
                Part::AuthenticationPolicy,
                *authentication != other.authentication,
            ),
            (Part::Versions, *versions != other.versions),
            (Part::CipherSuites, *cipher_suites != other.cipher_suites),
            (Part::KeyExchanges, *key_exchanges != other.key_exchanges),
            (Part::Verifies, *verifies != other.verifies),
            (Part::SignsWith, *signs_with != other.signs_with),
            (Part::HubCheck, *hub_check != other.hub_check),
        ]
        .into_iter()
        .filter_map(|(part, differs)| differs.then_some(part))
        .collect()
    }

    /// What the configuration supports beyond the required profile.
    pub fn beyond_required_profile(&self) -> ScTlsBeyondProfile {
        fn others<T: Copy + PartialEq>(all: &[T], keep: impl Fn(&T) -> bool) -> Vec<T> {
            all.iter().copied().filter(keep).collect()
        }
        ScTlsBeyondProfile {
            versions: others(&self.versions, |version| *version != REQUIRED_VERSION),
            cipher_suites: others(&self.cipher_suites, |suite| *suite != REQUIRED_CIPHER_SUITE),
            key_exchanges: others(&self.key_exchanges, |group| *group != REQUIRED_KEY_EXCHANGE),
            signatures: others(&self.verifies, |scheme| {
                *scheme != REQUIRED_SIGNATURE && !scheme.certificates_only()
            }),
            certificate_signatures: others(&self.verifies, |scheme| scheme.certificates_only()),
        }
    }
}
