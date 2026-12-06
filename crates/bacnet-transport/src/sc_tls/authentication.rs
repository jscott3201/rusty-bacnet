//! The TLS library's side of the authentication policy (#2872): the
//! signature verification list a configuration under a policy is built
//! with, the checks made when a policy is set, and the names this stack
//! gives the library's refusals.
//!
//! Every cryptographic check is the TLS library's. Under `ml-dsa-required`
//! the provider's verification list is the library's own list cut down to
//! its ML-DSA-65 and ML-DSA-87 entries, selected by the library's own
//! algorithm identifiers and signature schemes; rustls then offers only
//! those schemes and refuses a handshake signature in any other, and webpki
//! refuses a certificate signed with any other. Nothing here verifies a
//! signature or builds an algorithm identifier.
//!
//! What this module adds are start-up checks, which turn a configuration
//! that could never connect under the policy into a typed error, and one
//! comparison after each handshake, the check behind the library's own.
//!
//! On a rustls or aws-lc upgrade (last checked: rustls 0.23.47,
//! rustls-webpki 0.103.17, aws-lc-rs 1.19.0), recheck that the default
//! provider still lists ML-DSA-65 and ML-DSA-87 in both `all` and
//! `mapping`, and that the errors [`refusal`] sorts are still the ones the
//! library raises (the tests of the mixed-site refusals pin each).

use std::io;
use std::sync::LazyLock;

use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{
    AlgorithmIdentifier, CertificateDer, SignatureVerificationAlgorithm, SubjectPublicKeyInfoDer,
    alg_id,
};
use rustls::sign::CertifiedKey;
use rustls::{CertificateError, PeerIncompatible, PeerMisbehaved, SignatureScheme};
use x509_parser::prelude::FromDer;
use x509_parser::x509::SubjectPublicKeyInfo;

use super::config_error::{
    ScAuthenticationMismatch as Mismatch, ScAuthenticationUnavailable as Unavailable,
    ScTlsConfigError, ScTlsInput,
};
use super::key_exchange::{self, KeyExchange};
use crate::sc::{
    ScAuthenticationCertificateFault as Fault, ScAuthenticationFailure as Failure,
    ScAuthenticationPolicy as Policy, ScSignatureAlgorithm, ScTlsSide,
};

type Algorithm = &'static dyn SignatureVerificationAlgorithm;
type Mapping = (SignatureScheme, &'static [Algorithm]);

/// The TLS library's identifiers of the two algorithms `ml-dsa-required`
/// allows (decision 3 on #2872: no ML-DSA-44). An ML-DSA public key and an
/// ML-DSA signature carry the same identifier.
const ML_DSA_IDS: [AlgorithmIdentifier; 2] = [alg_id::ML_DSA_65, alg_id::ML_DSA_87];

/// The TLS library's signature schemes of the same two.
const ML_DSA_SCHEMES: [SignatureScheme; 2] =
    [SignatureScheme::ML_DSA_65, SignatureScheme::ML_DSA_87];

/// Whether `algorithm` verifies an ML-DSA-65 or ML-DSA-87 signature with a
/// key of the same kind.
fn ml_dsa(algorithm: Algorithm) -> bool {
    ML_DSA_IDS.contains(&algorithm.signature_alg_id())
        && ML_DSA_IDS.contains(&algorithm.public_key_alg_id())
}

/// The default provider's chain verification algorithms, cut to ML-DSA-65
/// and ML-DSA-87. The provider takes static lists, so these live for the
/// process.
static ML_DSA_ALL: LazyLock<Vec<Algorithm>> = LazyLock::new(|| {
    key_exchange::base()
        .signature_verification_algorithms
        .all
        .iter()
        .copied()
        .filter(|algorithm| ml_dsa(*algorithm))
        .collect()
});

/// The default provider's handshake schemes, cut to the same two, in the
/// library's order.
static ML_DSA_MAPPING: LazyLock<Vec<Mapping>> = LazyLock::new(|| {
    key_exchange::base()
        .signature_verification_algorithms
        .mapping
        .iter()
        .copied()
        .filter(|(scheme, algorithms)| {
            ML_DSA_SCHEMES.contains(scheme) && algorithms.iter().all(|algorithm| ml_dsa(*algorithm))
        })
        .collect()
});

/// The signature verification list of a provider under `policy`: the
/// library's `default` list, or its ML-DSA-65 and ML-DSA-87 entries alone.
pub(crate) fn verification(
    default: WebPkiSupportedAlgorithms,
    policy: Policy,
) -> WebPkiSupportedAlgorithms {
    match policy {
        Policy::AnySupported => default,
        Policy::MlDsaRequired => WebPkiSupportedAlgorithms {
            all: &ML_DSA_ALL,
            mapping: &ML_DSA_MAPPING,
        },
    }
}

/// Whether `policy` may be used with `key_exchange` in this process
/// (decisions 1 and 2 on #2872). It is asked every time either policy of a
/// configuration changes, so no order of builder calls reaches a
/// configuration that pairs `ml-dsa-required` with another key exchange.
pub(crate) fn check(policy: Policy, key_exchange: KeyExchange) -> Result<(), ScTlsConfigError> {
    // The library's own run-time signal for a FIPS-mode module, the one the
    // key-exchange guard reads. The workspace has no FIPS build of its own
    // yet (#2899): when it gets one, this is where its refusal sits. The
    // signal is AWS-LC's FIPS_mode(), which reports 0 in a FIPS build made
    // with the address or memory sanitizer, so such a build is not refused.
    let fips = key_exchange::base().secure_random.fips();
    let algorithms = ML_DSA_ALL.len().min(ML_DSA_MAPPING.len());
    check_with(policy, key_exchange, fips, algorithms)
}

/// [`check`] as a pure function of its inputs, so every case is tested on
/// any machine. `algorithms` is how many of the policy's algorithms the
/// library verifies.
pub(crate) fn check_with(
    policy: Policy,
    key_exchange: KeyExchange,
    fips: bool,
    algorithms: usize,
) -> Result<(), ScTlsConfigError> {
    let refused = |reason| Err(ScTlsConfigError::AuthenticationUnavailable { policy, reason });
    match policy {
        Policy::AnySupported => Ok(()),
        Policy::MlDsaRequired if fips => refused(Unavailable::FipsModule),
        // The policy in force, so a fall-back to classical groups on the
        // FIPS module is refused here too rather than paired with ML-DSA.
        Policy::MlDsaRequired
            if policy
                .required_key_exchange()
                .is_some_and(|needed| needed != key_exchange.policy) =>
        {
            refused(Unavailable::KeyExchange {
                policy: key_exchange.policy,
            })
        }
        Policy::MlDsaRequired if algorithms == 0 => refused(Unavailable::NoAlgorithms),
        Policy::MlDsaRequired => Ok(()),
    }
}

/// The subject public key of `certificate`, as the TLS library reads it.
pub(crate) fn public_key(
    certificate: &CertificateDer<'_>,
) -> Option<SubjectPublicKeyInfoDer<'static>> {
    rustls::server::ParsedCertificate::try_from(certificate)
        .ok()
        .map(|parsed| parsed.subject_public_key_info())
}

/// Whether `key` is an ML-DSA-65 or ML-DSA-87 public key: whether it is,
/// byte for byte, what the TLS library's own constructor makes of its key
/// bits and one of the library's two identifiers. No identifier is built or
/// parsed here; x509-parser only finds where the key bits are.
pub(crate) fn ml_dsa_key(key: &SubjectPublicKeyInfoDer<'_>) -> bool {
    let Ok(([], info)) = SubjectPublicKeyInfo::from_der(key.as_ref()) else {
        return false;
    };
    ML_DSA_IDS.iter().any(|id| {
        rustls::sign::public_key_to_spki(id, &info.subject_public_key.data).as_ref() == key.as_ref()
    })
}

/// Whether trust and identity fit `policy`: under `ml-dsa-required`, every
/// trusted CA's key (`anchors`, in bundle order), every certificate of this
/// end's chain (its key and the signature on it) and the private key.
///
/// The guarantee does not rest on this. With the cut-down verification
/// list the library refuses, in each handshake, what this refuses once at
/// start-up; a classical CA left in the bundle could verify nothing. This
/// makes the mistake visible where it is made.
pub(crate) fn check_material(
    policy: Policy,
    anchors: &[Option<SubjectPublicKeyInfoDer<'static>>],
    certified: &CertifiedKey,
) -> Result<(), ScTlsConfigError> {
    if policy == Policy::AnySupported {
        return Ok(());
    }
    let outside = |input, index, mismatch| ScTlsConfigError::AuthenticationPolicy {
        policy,
        input,
        index,
        mismatch,
    };
    for (index, anchor) in anchors.iter().enumerate() {
        if !anchor.as_ref().is_some_and(ml_dsa_key) {
            return Err(outside(ScTlsInput::CaBundle, index, Mismatch::PublicKey));
        }
    }
    for (index, certificate) in certified.cert.iter().enumerate() {
        let chain = ScTlsInput::CertificateChain;
        if !public_key(certificate).as_ref().is_some_and(ml_dsa_key) {
            return Err(outside(chain, index, Mismatch::PublicKey));
        }
        // The session report's reader names the signature on a certificate.
        let signed = super::session::algorithms(certificate.as_ref()).signature;
        if !matches!(
            signed,
            ScSignatureAlgorithm::MlDsa65 | ScSignatureAlgorithm::MlDsa87
        ) {
            return Err(outside(chain, index, Mismatch::Signature));
        }
    }
    // The library's own signer says whether the key signs with a scheme of
    // the policy.
    if certified.key.choose_scheme(&ML_DSA_SCHEMES).is_none() {
        return Err(outside(ScTlsInput::PrivateKey, 0, Mismatch::SigningKey));
    }
    Ok(())
}

/// The name of the TLS library's refusal `error`, when this end's `policy`
/// made it, on the `side` this end was. The library's own error decides;
/// nothing is checked again here.
///
/// Under `any-supported` only one refusal is named, on the accepting side:
/// a ClientHello that offers no scheme this end's key signs with, which is
/// how a default server learns that a client is under `ml-dsa-required`.
pub(crate) fn refusal(error: &rustls::Error, policy: Policy, side: ScTlsSide) -> Option<Failure> {
    use rustls::Error as E;
    let accepted = side == ScTlsSide::Accepted;
    if accepted
        && matches!(
            error,
            E::PeerIncompatible(PeerIncompatible::NoSignatureSchemesInCommon)
        )
    {
        return Some(Failure::NoCommonScheme { policy });
    }
    if policy == Policy::AnySupported {
        return None;
    }
    let certificate = |fault| Some(Failure::PeerCertificate { policy, fault });
    match error {
        E::InvalidCertificate(CertificateError::UnknownIssuer) => certificate(Fault::UnknownIssuer),
        #[allow(deprecated)]
        E::InvalidCertificate(
            CertificateError::UnsupportedSignatureAlgorithm
            | CertificateError::UnsupportedSignatureAlgorithmContext { .. },
        ) => certificate(Fault::SignatureAlgorithm),
        E::InvalidCertificate(
            CertificateError::UnsupportedSignatureAlgorithmForPublicKeyContext { .. },
        ) => certificate(Fault::IssuerKeyAlgorithm),
        E::PeerMisbehaved(PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme) => {
            Some(Failure::HandshakeSignature { policy })
        }
        E::NoCertificatesPresented if accepted => Some(Failure::NoClientCertificate { policy }),
        _ => None,
    }
}

/// [`refusal`] for the I/O error a failed TLS accept or dial returns.
pub(crate) fn refusal_of(error: &io::Error, policy: Policy, side: ScTlsSide) -> Option<Failure> {
    let tls = error.get_ref()?.downcast_ref::<rustls::Error>()?;
    refusal(tls, policy, side)
}

/// The check behind the TLS library's own: a finished handshake under
/// `ml-dsa-required` must be with a peer whose leaf key is ML-DSA-65 or
/// ML-DSA-87. The library cannot finish any other (the peer signs the
/// handshake, or signed the one a resumed session came from, with a scheme
/// from the cut-down list), so this keeps the guarantee independent of the
/// library's internals, for one comparison per connection, resumed ones
/// included.
pub(crate) fn enforce(
    policy: Policy,
    peer_certificates: Option<&[CertificateDer<'_>]>,
) -> Result<(), Failure> {
    if policy == Policy::AnySupported {
        return Ok(());
    }
    let leaf = peer_certificates.and_then(|chain| chain.first());
    if leaf.and_then(public_key).as_ref().is_some_and(ml_dsa_key) {
        Ok(())
    } else {
        Err(Failure::OutsidePolicy { policy })
    }
}

/// The start-up warning for a policy that is not the default, logged once
/// by each hub, hub dialer and direct listener that starts under it.
pub(crate) fn warn_at_start(role: &str, policy: Policy) {
    match policy {
        Policy::AnySupported => {}
        Policy::MlDsaRequired => tracing::warn!(
            "BACnet/SC {role}: authentication is ML-DSA only (ml-dsa-required policy); this \
             is outside the required TLS profile, whose signature is ECDSA on P-256, and \
             peers without an ML-DSA-65 or ML-DSA-87 certificate are refused"
        ),
    }
}

#[cfg(test)]
#[path = "authentication_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "authentication_order_tests.rs"]
mod order_tests;

#[cfg(test)]
#[path = "authentication_cost_tests.rs"]
mod cost_tests;

#[cfg(test)]
#[path = "authentication_key_tests.rs"]
mod key_tests;

#[cfg(test)]
#[path = "authentication_live_tests.rs"]
mod live_tests;
