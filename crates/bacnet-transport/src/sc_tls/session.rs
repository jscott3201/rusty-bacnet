//! Capturing [`ScTlsSession`] from a finished handshake (#2871): the TLS
//! library's own connection state, and the peer's certificates read for
//! their algorithms alone.
//!
//! The certificate reader parses bytes a peer chose, so it is bounded and
//! cannot fail: one leaf and at most [`MAX_PRESENTED`] further entries are
//! parsed, each to a few fixed values, and an entry that does not parse as
//! exactly one certificate is `Unknown`. It runs after the handshake, so
//! the peer already holds a certificate the site's CA issued.

use std::fmt::Write;

use rustls::pki_types::CertificateDer;
use x509_parser::asn1_rs::Oid;
use x509_parser::nom::Parser;
use x509_parser::prelude::*;
use x509_parser::public_key::RSAPublicKey;

use crate::sc::{
    MAX_OID_TEXT, MAX_PRESENTED, ScCertificateAlgorithms, ScCipherSuite, ScHandshakeKind,
    ScKeyExchangePolicy, ScPublicKeyAlgorithm, ScSignatureAlgorithm, ScTlsSession, ScTlsSide,
    ScTlsVersion,
};

/// What `tls` negotiated, read once after the handshake.
pub(crate) fn capture(
    tls: &rustls::CommonState,
    side: ScTlsSide,
    policy: ScKeyExchangePolicy,
) -> ScTlsSession {
    let (handshake, hello_retry) = match tls.handshake_kind() {
        Some(rustls::HandshakeKind::Full) => (ScHandshakeKind::Full, Some(false)),
        Some(rustls::HandshakeKind::FullWithHelloRetryRequest) => {
            (ScHandshakeKind::Full, Some(true))
        }
        // The library forgets a retry once the handshake resumes.
        Some(rustls::HandshakeKind::Resumed) => (ScHandshakeKind::Resumed, None),
        None => (ScHandshakeKind::Unknown, None),
    };
    let (leaf, presented, presented_omitted) =
        summarize(tls.peer_certificates().unwrap_or_default());
    ScTlsSession {
        side,
        policy,
        handshake,
        hello_retry,
        version: tls
            .protocol_version()
            .map(|version| ScTlsVersion::from_code_point(u16::from(version))),
        cipher_suite: tls
            .negotiated_cipher_suite()
            .map(|suite| ScCipherSuite::from_code_point(u16::from(suite.suite()))),
        key_exchange: super::key_exchange::negotiated(tls),
        leaf,
        presented,
        presented_omitted,
    }
}

/// The leaf's algorithms, those of at most [`MAX_PRESENTED`] entries after
/// it, and how many more entries there were. No entry past the cap is read.
pub(crate) fn summarize(
    chain: &[CertificateDer<'_>],
) -> (ScCertificateAlgorithms, Vec<ScCertificateAlgorithms>, u16) {
    let Some((leaf, rest)) = chain.split_first() else {
        return (ScCertificateAlgorithms::UNKNOWN, Vec::new(), 0);
    };
    let presented = rest
        .iter()
        .take(MAX_PRESENTED)
        .map(|der| algorithms(der.as_ref()))
        .collect();
    let omitted = rest.len().saturating_sub(MAX_PRESENTED);
    (
        algorithms(leaf.as_ref()),
        presented,
        u16::try_from(omitted).unwrap_or(u16::MAX),
    )
}

/// The two algorithms of one certificate, or `Unknown` for both unless
/// `der` is exactly one certificate.
pub(crate) fn algorithms(der: &[u8]) -> ScCertificateAlgorithms {
    let parsed = X509CertificateParser::new()
        .with_deep_parse_extensions(false)
        .parse(der);
    match parsed {
        Ok(([], certificate)) => of_certificate(&certificate),
        _ => ScCertificateAlgorithms::UNKNOWN,
    }
}

/// The two algorithms of a parsed certificate.
pub(crate) fn of_certificate(certificate: &X509Certificate<'_>) -> ScCertificateAlgorithms {
    let key = certificate.public_key();
    let curve = key
        .algorithm
        .parameters
        .as_ref()
        .and_then(|parameters| Oid::try_from(parameters).ok())
        .map(|curve| oid_text(&curve));
    // The library's own reader of the key gives the modulus size. It sorts
    // by the plain RSA identifier, so a PSS-only key is read directly.
    let rsa_bits = RSAPublicKey::from_der(&key.subject_public_key.data)
        .ok()
        .map_or(0, |(_, rsa)| u16::try_from(rsa.key_size()).unwrap_or(0));
    ScCertificateAlgorithms {
        public_key: ScPublicKeyAlgorithm::from_oid(
            &oid_text(&key.algorithm.algorithm),
            curve.as_deref(),
            rsa_bits,
        ),
        signature: ScSignatureAlgorithm::from_oid(&oid_text(
            &certificate.signature_algorithm.algorithm,
        )),
    }
}

/// The dotted text of `oid`, written arc by arc and stopped one character
/// past [`MAX_OID_TEXT`], so the caller's bound sees that it was cut. An
/// identifier with an arc beyond 64 bits gives no text.
fn oid_text(oid: &Oid<'_>) -> String {
    let mut text = String::new();
    let Some(arcs) = oid.iter() else {
        return String::new();
    };
    for (index, arc) in arcs.enumerate() {
        if text.len() > MAX_OID_TEXT {
            break;
        }
        let dot = if index == 0 { "" } else { "." };
        let _ = write!(text, "{dot}{arc}");
    }
    text
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
