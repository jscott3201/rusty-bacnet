//! Reading [`ScTlsAlgorithms`] back from a built TLS configuration (#2871).
//!
//! The lists come from the provider the TLS library holds for that
//! configuration, the one its handshakes use, so a PICS made from them
//! cannot say something the configuration does not do. The signing scheme
//! is asked of the configuration's own key through the library's signer.

use rustls::crypto::CryptoProvider;
use rustls::sign::CertifiedKey;

use crate::sc::{
    ScAuthenticationPolicy, ScCipherSuite, ScKeyExchangeGroup, ScKeyExchangePolicy,
    ScSignatureScheme, ScTlsAlgorithms, ScTlsVersion,
};

/// `items` without repeats, in first-seen order.
fn unique<T: PartialEq>(items: impl Iterator<Item = T>) -> Vec<T> {
    let mut kept = Vec::new();
    for item in items {
        if !kept.contains(&item) {
            kept.push(item);
        }
    }
    kept
}

/// What a configuration built on `provider` negotiates, signing with `key`.
pub(crate) fn read(
    policy: ScKeyExchangePolicy,
    authentication: ScAuthenticationPolicy,
    provider: &CryptoProvider,
    key: Option<&CertifiedKey>,
) -> ScTlsAlgorithms {
    let verifies = unique(
        provider
            .signature_verification_algorithms
            .supported_schemes()
            .into_iter()
            .map(|scheme| ScSignatureScheme::from_code_point(u16::from(scheme))),
    );
    // The schemes a peer of this stack offers for the handshake signature:
    // all it verifies but the ones TLS 1.3 keeps to certificates.
    let offered: Vec<rustls::SignatureScheme> = provider
        .signature_verification_algorithms
        .supported_schemes()
        .into_iter()
        .filter(|scheme| {
            !ScSignatureScheme::from_code_point(u16::from(*scheme)).certificates_only()
        })
        .collect();
    let signs_with = key
        .and_then(|key| key.key.choose_scheme(&offered))
        .map(|signer| ScSignatureScheme::from_code_point(u16::from(signer.scheme())));
    ScTlsAlgorithms {
        policy,
        authentication,
        // A version is negotiable only through a suite of that version.
        versions: unique(
            provider
                .cipher_suites
                .iter()
                .map(|suite| ScTlsVersion::from_code_point(u16::from(suite.version().version))),
        ),
        cipher_suites: unique(
            provider
                .cipher_suites
                .iter()
                .map(|suite| ScCipherSuite::from_code_point(u16::from(suite.suite()))),
        ),
        key_exchanges: unique(
            provider
                .kx_groups
                .iter()
                .map(|group| ScKeyExchangeGroup::from_code_point(u16::from(group.name()))),
        ),
        verifies,
        signs_with,
        hub_check: None,
    }
}

impl ScTlsAlgorithms {
    /// What a configuration under `policy`, with the default authentication
    /// policy, negotiates in this build, read from the provider such a
    /// configuration is built with. There is no key, so
    /// [`signs_with`](Self::signs_with) is `None`: for a sample PICS and
    /// for documentation.
    pub fn for_policy(policy: ScKeyExchangePolicy) -> Self {
        let authentication = ScAuthenticationPolicy::AnySupported;
        let provider = super::key_exchange::provider(policy, authentication);
        read(policy, authentication, &provider, None)
    }
}

#[cfg(test)]
#[path = "algorithms_tests.rs"]
mod tests;
