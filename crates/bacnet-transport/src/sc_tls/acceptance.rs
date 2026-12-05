//! What a peer's certificate check answers to this end's own chain (#2872).
//!
//! The start-up check of an authentication policy looks at the kind of each
//! key. It verifies no signature, so it cannot tell a chain the site CA
//! issued from one a CA of the same algorithm issued, or from one whose
//! signature is damaged. This module asks the TLS library that question,
//! before any connection: its client and server certificate verifiers, the
//! ones the configurations install, are built over this end's trusted CAs
//! and the policy's provider and handed this end's chain.
//!
//! Nothing is verified here. Each verdict is the library's own, sorted by
//! the function that sorts a live handshake's refusal. A chain can verify
//! and still be of no use: its leaf's key must also sign the handshake with
//! a scheme the verifier takes. That too is the library's answer, from the
//! call a handshake makes: the key is asked to choose among the verifier's
//! schemes.
//!
//! The server verifier also matches a host name, which a file check does
//! not have. It is asked with a placeholder name, and a refusal for the
//! name alone counts as passing: the library matches the name only after
//! every other check has passed, which is what the hub name relaxation
//! already rests on (see `ScNodeTlsConfig::with_hub_name_check`, and the
//! test `a_refused_chain_is_not_reported_as_a_name_mismatch`).

use std::sync::Arc;

use rustls::CertificateError;
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{ServerName, UnixTime};

use super::ScTlsConfigError;
use super::material::Material;
use crate::sc::{ScAuthenticationPolicy, ScCertificateRejection, ScKeyExchangePolicy};

// The handshake drops the schemes TLS 1.3 does not allow (SHA-1, RSA
// PKCS#1) from the verifier's list before the key chooses. The library
// keeps that filter to itself (rustls 0.23.47: `supported_in_tls13` is
// crate-private), and it is not rebuilt here. It changes no verdict with
// the keys this stack loads: an RSA key also signs with the PSS schemes,
// and no other key signs with a scheme the filter drops.

/// A name no certificate is issued for (RFC 6761 reserves `.invalid`).
const NO_HOST: &str = "sc-chain-acceptance.invalid";

/// Why a peer would not take a certificate chain, from
/// [`ScChainAcceptance`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScChainRefusal {
    /// The TLS library's certificate verifier refused the chain. Never
    /// [`ScCertificateRejection::NameMismatch`]: no name is assessed.
    Certificate(ScCertificateRejection),
    /// The chain verifies, but the leaf's key signs with no scheme the
    /// verifier takes, so the handshake could not be signed: under
    /// `ml-dsa-required`, a classical leaf that an ML-DSA CA issued. The
    /// verifier's whole list is asked, without the handshake's removal of
    /// the schemes TLS 1.3 does not allow.
    NoSignatureScheme,
}

/// The TLS library's verdicts on a certificate chain in each role, from
/// [`ScNodeTlsConfig::own_chain_acceptance`](super::ScNodeTlsConfig::own_chain_acceptance).
///
/// The two verifiers build and check the same path with the same signature
/// algorithms; they differ in the extended key usage they ask of the leaf
/// (client or server authentication), so one can pass where the other does
/// not.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScChainAcceptance {
    /// As a client certificate: what a hub, or a peer's direct listener,
    /// checks when this end dials it.
    pub as_client: Result<(), ScChainRefusal>,
    /// As a server certificate: what a dialling peer checks of a hub or a
    /// direct listener, apart from the host name, which is not assessed.
    pub as_server: Result<(), ScChainRefusal>,
}

/// The verdicts on the chain of `material` against its own trusted CAs,
/// with the signature algorithms of `policy`, at `at`.
pub(super) fn of(
    material: &Material,
    key_exchange: ScKeyExchangePolicy,
    policy: ScAuthenticationPolicy,
    at: UnixTime,
) -> Result<ScChainAcceptance, ScTlsConfigError> {
    // The provider every configuration under `policy` is built with; the
    // key-exchange groups in it play no part in a certificate check.
    let provider = Arc::new(super::key_exchange::provider(key_exchange, policy));
    let client = material.library_client_verifier(&provider)?;
    let server = material.library_server_verifier(&provider)?;
    let (leaf, intermediates) = material
        .certified
        .cert
        .split_first()
        .expect("checked material has a leaf");
    let name = ServerName::try_from(NO_HOST).expect("a DNS name");
    // What the handshake does with the schemes the verifying end offers.
    let signs = |schemes: Vec<rustls::SignatureScheme>| match material
        .certified
        .key
        .choose_scheme(&schemes)
    {
        Some(_) => Ok(()),
        None => Err(ScChainRefusal::NoSignatureScheme),
    };
    let refused =
        |error| ScChainRefusal::Certificate(super::tls_failure::certificate_rejection(&error));
    let as_client = client
        .verify_client_cert(leaf, intermediates, at)
        .map(drop)
        .map_err(refused)
        .and_then(|()| signs(client.supported_verify_schemes()));
    let as_server = match server.verify_server_cert(leaf, intermediates, &name, &[], at) {
        Ok(_) => Ok(()),
        // Matched last, so the chain passed everything else. The library's
        // two name verdicts are named here, not this crate's sorting of
        // them, so nothing that sorting later takes in widens the pass.
        Err(rustls::Error::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
        )) => Ok(()),
        Err(error) => Err(refused(error)),
    }
    .and_then(|()| signs(server.supported_verify_schemes()));
    Ok(ScChainAcceptance {
        as_client,
        as_server,
    })
}

#[cfg(test)]
#[path = "acceptance_tests.rs"]
mod tests;
