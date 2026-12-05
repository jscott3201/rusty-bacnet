//! The peer chain limit (#2891): a wrapper around the certificate verifier
//! every SC TLS configuration installs, in both roles, that counts the
//! certificates the peer presented and refuses a chain over the limit
//! before the wrapped verifier runs.
//!
//! The wrapper decides on the count and nothing else. A chain within the
//! limit goes to the wrapped verifier unchanged, and every other method
//! passes straight through, so what is checked and how is the TLS
//! library's own verifier's, as before. On the accepting side, where it is
//! the only wrapper, it also notes the scheme of a client's handshake
//! signature once the wrapped verifier has accepted it, for the session
//! report (#2904); the verdict it returns is that verifier's, unchanged.
//!
//! The refusal travels inside the TLS library's error as a certificate
//! error of its "other" kind: the library answers it with the alert it
//! sends for a certificate it can't accept (certificate_unknown), and the
//! end that reads the failure gets the count and the limit back typed.
//!
//! rustls (0.23.47) calls a verifier only in a full handshake, on the
//! peer's Certificate message and before its Finished, and stores a
//! session only after that Finished: a server when it issues tickets, a
//! client when it receives them. So no session is stored for a refused
//! chain, and a resumed session holds a chain this check passed.

use std::{fmt, io, sync::Arc};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    CertificateError, DigitallySignedStruct, DistinguishedName, Error, OtherError, SignatureScheme,
};

use crate::sc::ScPeerChainLimit;

/// A verifier that counts the presented chain first. One per configuration,
/// built with it, so its identity is as stable as the verifier it wraps.
pub(crate) struct ChainLimited<V: ?Sized> {
    limit: ScPeerChainLimit,
    inner: Arc<V>,
}

impl<V: ?Sized> ChainLimited<V> {
    pub(crate) fn new(limit: ScPeerChainLimit, inner: Arc<V>) -> Self {
        Self { limit, inner }
    }
}

impl<V: ?Sized> fmt::Debug for ChainLimited<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChainLimited")
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

/// A chain refused for its length: how many certificates the peer presented
/// and the limit it went over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TooManyCertificates {
    pub(crate) presented: usize,
    pub(crate) limit: ScPeerChainLimit,
}

impl fmt::Display for TooManyCertificates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the peer presented {} certificates, more than this end's limit of {}; \
             refused on the count, before any was checked",
            self.presented, self.limit
        )
    }
}

impl std::error::Error for TooManyCertificates {}

/// Refuse a chain of the leaf and `intermediates`, the certificates the
/// peer sent after it, when it holds more than `limit` certificates.
fn count(limit: ScPeerChainLimit, intermediates: &[CertificateDer<'_>]) -> Result<(), Error> {
    // The leaf, and every certificate the peer sent after it.
    let presented = intermediates.len().saturating_add(1);
    if presented <= limit.get() {
        return Ok(());
    }
    let refusal = TooManyCertificates { presented, limit };
    Err(Error::InvalidCertificate(CertificateError::Other(
        OtherError(Arc::new(refusal)),
    )))
}

/// The refusal a certificate error carries, when this wrapper made it.
pub(crate) fn of_certificate_error(problem: &CertificateError) -> Option<TooManyCertificates> {
    match problem {
        CertificateError::Other(OtherError(other)) => {
            other.downcast_ref::<TooManyCertificates>().copied()
        }
        _ => None,
    }
}

/// The refusal a failed handshake's I/O error carries, when this wrapper
/// made it: the accepting side's reading of its own failure, and the text
/// of the dialling side's. The hub key pins' refusal (#2855) travels the
/// same way and reads back as `None` here.
pub(crate) fn refusal(error: &io::Error) -> Option<TooManyCertificates> {
    super::tls_failure::certificate_error(error).and_then(of_certificate_error)
}

impl ServerCertVerifier for ChainLimited<dyn ServerCertVerifier> {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        count(self.limit, intermediates)?;
        self.inner
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }

    fn requires_raw_public_keys(&self) -> bool {
        self.inner.requires_raw_public_keys()
    }

    fn root_hint_subjects(&self) -> Option<&[DistinguishedName]> {
        self.inner.root_hint_subjects()
    }
}

impl ClientCertVerifier for ChainLimited<dyn ClientCertVerifier> {
    fn offer_client_auth(&self) -> bool {
        self.inner.offer_client_auth()
    }

    fn client_auth_mandatory(&self) -> bool {
        self.inner.client_auth_mandatory()
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        self.inner.root_hint_subjects()
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        count(self.limit, intermediates)?;
        self.inner
            .verify_client_cert(end_entity, intermediates, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    /// The wrapped verifier's answer, unchanged; the client's scheme is
    /// noted only once it accepted (#2904).
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let verdict = self.inner.verify_tls13_signature(message, cert, dss);
        super::attempt_capture::signature_checked(verdict, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }

    fn requires_raw_public_keys(&self) -> bool {
        self.inner.requires_raw_public_keys()
    }
}

#[cfg(test)]
#[path = "chain_limit_tests.rs"]
mod tests;
