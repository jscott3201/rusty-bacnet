//! Which certificate signatures a BACnet/SC connection may be authenticated
//! with (#2872).
//!
//! Plain data with no TLS library type in it, so a build without `sc-tls`
//! can still name the policy and the refusal a [`ScTlsFailure`] carries.
//! The parts that touch the TLS library (the provider built from a policy,
//! the checks at start-up) are in `sc_tls`.
//!
//! [`ScTlsFailure`]: super::ScTlsFailure

use std::{fmt, str::FromStr};

use super::{ScKeyExchangePolicy, ScTlsAlert};

/// Which signature algorithms authenticate an SC connection: the ones this
/// end verifies in a peer's certificate chain and handshake, and so the
/// ones it offers.
///
/// One policy belongs to one TLS configuration value, as an
/// [`ScKeyExchangePolicy`] does: every dial and every listener built from
/// an `ScNodeTlsConfig` follows that value's policy, and a hub follows the
/// policy of its `ScHubTlsConfig`. A node's hub dialer (which makes its
/// failover dials too), its direct dials and its direct listener each take
/// a configuration from the caller, so a node is under one policy when the
/// caller passes the same value to each. Nothing in this stack changes the
/// policy after a failed handshake.
///
/// [`MlDsaRequired`](Self::MlDsaRequired) is for a site whose every SC
/// device is known to verify ML-DSA (FIPS 204) certificates. It is never a
/// default, and it does not interoperate with a device that implements only
/// the required TLS profile of Annex AB.7.4 (as amended by addendum cd),
/// whose one signature is ECDSA on P-256.
///
/// # What `MlDsaRequired` needs
///
/// - **Hybrid key exchange.** The configuration's key-exchange policy must
///   be [`ScKeyExchangePolicy::HybridRequired`], set first. An attacker who
///   can break classical signatures while a connection is made can break a
///   classical key exchange too, so the pairing with any other policy would
///   protect nothing, and it is refused.
/// - **ML-DSA-65 or ML-DSA-87 throughout.** Every trusted CA certificate,
///   every certificate of this end's own chain and its key must be of one of
///   the two. ML-DSA-44 is refused, as every classical algorithm is.
/// - **A TLS library outside FIPS mode.** A build on the library's FIPS
///   module refuses the policy.
///
/// Each of these is checked when the policy is set, and refused with a
/// typed error; none falls back to [`AnySupported`](Self::AnySupported).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScAuthenticationPolicy {
    /// Verify every signature algorithm the TLS library supports, classical
    /// and ML-DSA alike. The default, and the only policy inside the
    /// required profile.
    #[default]
    AnySupported,
    /// Verify ML-DSA-65 and ML-DSA-87 only, in certificate chains and in
    /// the handshake's own signature; a peer whose certificate or key is of
    /// any other algorithm is refused. This is outside the required TLS
    /// profile, so it is opt-in, warned about at start-up and shown in
    /// status.
    MlDsaRequired,
}

impl ScAuthenticationPolicy {
    /// Every policy, the default first.
    pub const ALL: &'static [Self] = &[Self::AnySupported, Self::MlDsaRequired];

    /// The policy's name in settings: `any-supported` or `ml-dsa-required`.
    /// [`FromStr`] reads the same names.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AnySupported => "any-supported",
            Self::MlDsaRequired => "ml-dsa-required",
        }
    }

    /// The key-exchange policy a configuration must already run for this
    /// policy to be set on it, or `None` when any will do. The
    /// configuration's own check reads this, and a front end reads it to
    /// refuse the pairing where its settings are given, in its own words.
    pub const fn required_key_exchange(self) -> Option<ScKeyExchangePolicy> {
        match self {
            Self::AnySupported => None,
            Self::MlDsaRequired => Some(ScKeyExchangePolicy::HybridRequired),
        }
    }
}

impl fmt::Display for ScAuthenticationPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An authentication policy name that is neither of the two.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScAuthenticationPolicyParseError;

impl fmt::Display for ScAuthenticationPolicyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unknown authentication policy: expected any-supported or ml-dsa-required")
    }
}

impl std::error::Error for ScAuthenticationPolicyParseError {}

impl FromStr for ScAuthenticationPolicy {
    type Err = ScAuthenticationPolicyParseError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|policy| policy.as_str() == name)
            .ok_or(ScAuthenticationPolicyParseError)
    }
}

/// What in a peer's certificates this end's authentication policy refused.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScAuthenticationCertificateFault {
    /// A certificate of the peer's chain is signed with an algorithm the
    /// policy does not verify.
    SignatureAlgorithm,
    /// A signature names an algorithm of the policy, but the key it should
    /// verify with is not of that algorithm: a certificate whose issuer has
    /// another kind of key, or a handshake signature under a leaf that has.
    IssuerKeyAlgorithm,
    /// No trusted CA issued the peer's certificate. Under
    /// `ml-dsa-required` every trusted CA has an ML-DSA key, so a
    /// certificate that a classical CA issued ends here.
    UnknownIssuer,
}

/// How this end's authentication policy decided a TLS handshake's outcome.
///
/// None of these is a reason to lower the policy, and none is answered by
/// issuing a classical certificate: under `ml-dsa-required` the remedy is
/// an ML-DSA certificate for the peer, from a CA this end trusts.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScAuthenticationFailure {
    /// Dialling side: this end offered only its policy's signature schemes
    /// and, as that policy requires, only hybrid key-exchange groups, and
    /// the handshake ended with `alert` before any server certificate
    /// arrived. A peer that has no certificate key for those schemes sends
    /// such an alert, and so does a peer without a hybrid group: the alert
    /// does not say which, so both policies are named.
    ///
    /// Inferred, and forgeable: the alert arrives before any key is agreed,
    /// so it is not authenticated, and a station on the network path can
    /// send it in the peer's place.
    #[non_exhaustive]
    RefusedOffer {
        /// This end's authentication policy.
        policy: ScAuthenticationPolicy,
        /// This end's key-exchange policy.
        key_exchange_policy: ScKeyExchangePolicy,
        /// The alert that ended the handshake.
        alert: ScTlsAlert,
    },
    /// Either side: this end's policy refused the peer's certificates.
    #[non_exhaustive]
    PeerCertificate {
        /// This end's policy.
        policy: ScAuthenticationPolicy,
        /// What was refused.
        fault: ScAuthenticationCertificateFault,
    },
    /// Either side: the peer signed its handshake with a scheme this end
    /// did not offer.
    #[non_exhaustive]
    HandshakeSignature {
        /// This end's policy.
        policy: ScAuthenticationPolicy,
    },
    /// Accepting side: the client presented no certificate after this end
    /// asked for one signed with its policy's schemes. A client whose key
    /// signs with none of them answers that way, as one with no certificate
    /// does.
    #[non_exhaustive]
    NoClientCertificate {
        /// This end's policy.
        policy: ScAuthenticationPolicy,
    },
    /// Accepting side: the ClientHello this end received offered no
    /// signature scheme that this end's own key signs with, whatever the
    /// policy. A client under `ml-dsa-required` does this to a server with
    /// a classical key, and a client that verifies no ML-DSA does it to a
    /// server with an ML-DSA key. That message is not authenticated when it
    /// is read.
    #[non_exhaustive]
    NoCommonScheme {
        /// This end's policy.
        policy: ScAuthenticationPolicy,
    },
    /// Either side: the handshake finished with a peer whose leaf key is
    /// outside the policy, and this end closed the connection. The TLS
    /// library refuses such a handshake itself; this is the check behind it.
    #[non_exhaustive]
    OutsidePolicy {
        /// This end's policy.
        policy: ScAuthenticationPolicy,
    },
}

/// The failures, for a front end's tests: outside this crate the variants
/// cannot be built, and a real one comes only from a handshake.
#[cfg(any(test, feature = "test-support"))]
impl ScAuthenticationFailure {
    /// [`RefusedOffer`](Self::RefusedOffer) under the two policies, ended
    /// by `alert`.
    pub const fn refused_offer(
        policy: ScAuthenticationPolicy,
        key_exchange_policy: ScKeyExchangePolicy,
        alert: ScTlsAlert,
    ) -> Self {
        Self::RefusedOffer {
            policy,
            key_exchange_policy,
            alert,
        }
    }

    /// [`PeerCertificate`](Self::PeerCertificate) under `policy`.
    pub const fn peer_certificate(
        policy: ScAuthenticationPolicy,
        fault: ScAuthenticationCertificateFault,
    ) -> Self {
        Self::PeerCertificate { policy, fault }
    }

    /// [`HandshakeSignature`](Self::HandshakeSignature) under `policy`.
    pub const fn handshake_signature(policy: ScAuthenticationPolicy) -> Self {
        Self::HandshakeSignature { policy }
    }

    /// [`NoClientCertificate`](Self::NoClientCertificate) under `policy`.
    pub const fn no_client_certificate(policy: ScAuthenticationPolicy) -> Self {
        Self::NoClientCertificate { policy }
    }

    /// [`NoCommonScheme`](Self::NoCommonScheme) under `policy`.
    pub const fn no_common_scheme(policy: ScAuthenticationPolicy) -> Self {
        Self::NoCommonScheme { policy }
    }

    /// [`OutsidePolicy`](Self::OutsidePolicy) under `policy`.
    pub const fn outside_policy(policy: ScAuthenticationPolicy) -> Self {
        Self::OutsidePolicy { policy }
    }
}

impl ScAuthenticationFailure {
    /// The authentication policy that decided the outcome.
    pub const fn policy(self) -> ScAuthenticationPolicy {
        match self {
            Self::RefusedOffer { policy, .. }
            | Self::PeerCertificate { policy, .. }
            | Self::HandshakeSignature { policy }
            | Self::NoClientCertificate { policy }
            | Self::NoCommonScheme { policy }
            | Self::OutsidePolicy { policy } => policy,
        }
    }

    /// The key-exchange policy too, where the refusal does not say which of
    /// the two policies the peer could not meet.
    pub const fn key_exchange_policy(self) -> Option<ScKeyExchangePolicy> {
        match self {
            Self::RefusedOffer {
                key_exchange_policy,
                ..
            } => Some(key_exchange_policy),
            _ => None,
        }
    }
}

impl fmt::Display for ScAuthenticationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use ScAuthenticationCertificateFault as Fault;
        match self {
            Self::RefusedOffer {
                policy,
                key_exchange_policy,
                alert,
            } => write!(
                f,
                "the handshake ended with {} before any server certificate, after this end \
                 offered only the signature schemes of its {policy} authentication policy and \
                 the groups of its {key_exchange_policy} key-exchange policy; a peer without \
                 a certificate key for those schemes does this, so does a peer without those \
                 groups, and so can any station on the network path",
                super::key_exchange::AlertName(*alert)
            ),
            Self::PeerCertificate {
                policy,
                fault: Fault::SignatureAlgorithm,
            } => write!(
                f,
                "a certificate the peer presented is signed with an algorithm that this end's \
                 {policy} authentication policy does not verify"
            ),
            Self::PeerCertificate {
                policy,
                fault: Fault::IssuerKeyAlgorithm,
            } => write!(
                f,
                "a signature from the peer (on a certificate it presented, or on the \
                 handshake) names an algorithm that the key it should verify with cannot \
                 have made, under this end's {policy} authentication policy"
            ),
            Self::PeerCertificate {
                policy,
                fault: Fault::UnknownIssuer,
            } => write!(
                f,
                "no CA this end trusts issued the peer's certificate; under this end's \
                 {policy} authentication policy every trusted CA signs with an algorithm of \
                 that policy"
            ),
            Self::HandshakeSignature { policy } => write!(
                f,
                "the peer signed the handshake with a scheme outside this end's {policy} \
                 authentication policy"
            ),
            Self::NoClientCertificate { policy } => write!(
                f,
                "the client presented no certificate: it has none, or its key signs with no \
                 scheme of this end's {policy} authentication policy"
            ),
            Self::NoCommonScheme { policy } => write!(
                f,
                "the ClientHello this end received offered no signature scheme that this \
                 end's certificate key signs with (this end's authentication policy is {policy})"
            ),
            Self::OutsidePolicy { policy } => write!(
                f,
                "the handshake finished with a peer whose certificate key is outside this \
                 end's {policy} authentication policy"
            ),
        }
    }
}

#[cfg(test)]
#[path = "authentication_tests.rs"]
mod tests;
