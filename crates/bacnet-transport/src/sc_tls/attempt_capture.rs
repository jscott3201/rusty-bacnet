//! Observe the actual verifier callback without changing its decision or identity.
//!
//! A dial's attempt is captured around its connect, a server's accept
//! around its handshake (#2904). The node's [`ObservingVerifier`] notes the
//! hub's or direct peer's chain and handshake signature; on the accepting
//! side the peer chain limit's wrapper, the only one there, notes the
//! client's handshake signature through [`signature_checked`].

use std::{cell::RefCell, fmt, future::Future, sync::Arc};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, DistinguishedName, Error, SignatureScheme};

use super::hub_identity::Accepted;
use crate::sc::{ScPeerChainLimit, ScSignatureScheme};

type Chain = Vec<Vec<u8>>;

/// What one attempt's verifiers left: the chain the peer presented; from
/// the hub identity wrapper (#2855), how it accepted the hub; and the
/// scheme of the peer's CertificateVerify once its signature was accepted
/// (#2904).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Attempt {
    pub(super) chain: Option<Chain>,
    pub(super) identity: Option<Accepted>,
    pub(super) signature_scheme: Option<ScSignatureScheme>,
}

tokio::task_local! {
    // Scoped per future poll, not per OS thread or configuration. Concurrent,
    // nested and cancelled attempts cannot borrow another attempt's evidence.
    static OBSERVED: RefCell<Attempt>;
}

pub(super) async fn capture<F: Future>(future: F) -> (F::Output, Attempt) {
    OBSERVED
        .scope(RefCell::new(Attempt::default()), async {
            let result = future.await;
            let attempt = OBSERVED.with(|observed| std::mem::take(&mut *observed.borrow_mut()));
            (result, attempt)
        })
        .await
}

/// Record how the hub identity wrapper accepted the hub, in the attempt
/// being captured. No scope records nothing and changes no decision.
pub(super) fn record_identity(accepted: Accepted) {
    let _ = OBSERVED.try_with(|observed| observed.borrow_mut().identity = Some(accepted));
}

/// `verdict`, a wrapped verifier's own answer on the peer's
/// CertificateVerify signature in `dss`, returned unchanged (#2904). Only
/// an acceptance notes the scheme, in the attempt being captured, and only
/// after the wrapped verifier gave it: a refusal notes nothing. No scope
/// notes nothing; neither case changes the answer.
pub(super) fn signature_checked(
    verdict: Result<HandshakeSignatureValid, Error>,
    dss: &DigitallySignedStruct,
) -> Result<HandshakeSignatureValid, Error> {
    if verdict.is_ok() {
        let scheme = ScSignatureScheme::from_code_point(u16::from(dss.scheme));
        let _ = OBSERVED.try_with(|observed| observed.borrow_mut().signature_scheme = Some(scheme));
    }
    verdict
}

/// One stable wrapper per node configuration, shared with its resumption cache.
/// Creating a verifier per attempt would break Rustls's verifier identity check.
pub(super) struct ObservingVerifier {
    inner: Arc<dyn ServerCertVerifier>,
    /// The most certificates copied: the peer chain limit and one more,
    /// enough to show a chain the count refuses without copying, and later
    /// parsing, the rest of it (#2891).
    keep: usize,
}

impl ObservingVerifier {
    pub(super) fn new(inner: Arc<dyn ServerCertVerifier>, limit: ScPeerChainLimit) -> Self {
        Self {
            inner,
            keep: limit.get() + 1,
        }
    }
}

impl fmt::Debug for ObservingVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObservingVerifier").finish_non_exhaustive()
    }
}

impl ServerCertVerifier for ObservingVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        // Rustls has already bounded the Certificate message before calling us.
        // Copy bytes only, of at most `keep` certificates; parse metadata after
        // failure and outside TLS. Release the local borrow before delegation.
        // No scope means no observation, never a change to the normal verifier
        // decision.
        let _ = OBSERVED.try_with(|observed| {
            observed.borrow_mut().chain = Some(
                std::iter::once(end_entity)
                    .chain(intermediates)
                    .take(self.keep)
                    .map(|cert| cert.as_ref().to_vec())
                    .collect(),
            );
        });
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

    /// The wrapped verifier's answer, unchanged; the scheme is noted only
    /// once it accepted (#2904). A TLS 1.2 signature is never noted: these
    /// configurations offer TLS 1.3 alone.
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        signature_checked(self.inner.verify_tls13_signature(message, cert, dss), dss)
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

#[cfg(test)]
#[path = "attempt_capture_tests.rs"]
mod tests;
