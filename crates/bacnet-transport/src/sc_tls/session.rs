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

use x509_parser::asn1_rs::Oid;
use x509_parser::nom::Parser;
use x509_parser::prelude::*;
use x509_parser::public_key::RSAPublicKey;

use crate::sc::{
    MAX_OID_TEXT, MAX_PRESENTED, ScAuthenticationPolicy, ScCertificateAlgorithms, ScCipherSuite,
    ScHandshakeKind, ScKeyPinOutcome, ScPeerChainLimit, ScPeerNameOutcome, ScPublicKeyAlgorithm,
    ScSignatureAlgorithm, ScSignatureScheme, ScTlsSession, ScTlsSide, ScTlsVersion,
};

use super::key_exchange::KeyExchange;

/// The leaf's algorithms, those of the entries after it that were decoded,
/// and how many more entries there were.
pub(crate) type Summary = (ScCertificateAlgorithms, Vec<ScCertificateAlgorithms>, u16);

/// This end's settings that every rustls configuration of one SC
/// configuration is built from, and that a session records (#2902): one
/// value, so the client, the server and the hybrid-only server
/// configurations cannot be built from different policies (#2872), and
/// copied from the configuration whose TLS objects ran the handshake, so a
/// configuration built later changes nothing a session reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Local {
    pub(crate) key_exchange: KeyExchange,
    pub(crate) authentication: ScAuthenticationPolicy,
    pub(crate) peer_chain_limit: ScPeerChainLimit,
}

/// What a connection learned of the peer: whether its certificate named
/// the dialled host and whether its key matched a hub key pin (#2855), and
/// the scheme of its CertificateVerify, as a verifier wrapper noted it
/// (#2904), `None` when none was seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Identity {
    pub(crate) peer_name: ScPeerNameOutcome,
    pub(crate) key_pin: ScKeyPinOutcome,
    pub(crate) signature_scheme: Option<ScSignatureScheme>,
}

/// What `tls`, a connection this end accepted, negotiated, read once after
/// the handshake, with the scheme the client verifier's wrapper noted. The
/// accepting side checks no name and no pin.
pub(crate) fn capture(
    tls: &rustls::CommonState,
    side: ScTlsSide,
    local: Local,
    signature_scheme: Option<ScSignatureScheme>,
) -> ScTlsSession {
    let chain = tls.peer_certificates().unwrap_or_default();
    let identity = Identity {
        peer_name: ScPeerNameOutcome::NotChecked,
        key_pin: ScKeyPinOutcome::NoneSet,
        signature_scheme,
    };
    capture_with(
        tls,
        side,
        local,
        summarize(chain, |der| algorithms(der.as_ref())),
        identity,
    )
}

/// Full, resumed or unknown, as the TLS library says.
pub(crate) fn handshake_kind(tls: &rustls::CommonState) -> ScHandshakeKind {
    match tls.handshake_kind() {
        Some(rustls::HandshakeKind::Full | rustls::HandshakeKind::FullWithHelloRetryRequest) => {
            ScHandshakeKind::Full
        }
        Some(rustls::HandshakeKind::Resumed) => ScHandshakeKind::Resumed,
        None => ScHandshakeKind::Unknown,
    }
}

/// As [`capture`], for a caller that has already decoded the peer's
/// certificates: `certificates` is their summary, so none is parsed again;
/// `identity` is what the connection learned of the peer.
pub(crate) fn capture_with(
    tls: &rustls::CommonState,
    side: ScTlsSide,
    local: Local,
    certificates: Summary,
    identity: Identity,
) -> ScTlsSession {
    let handshake = handshake_kind(tls);
    let hello_retry = match tls.handshake_kind() {
        Some(rustls::HandshakeKind::Full) => Some(false),
        Some(rustls::HandshakeKind::FullWithHelloRetryRequest) => Some(true),
        // The library forgets a retry once the handshake resumes.
        Some(rustls::HandshakeKind::Resumed) | None => None,
    };
    let (leaf, presented, presented_omitted) = certificates;
    ScTlsSession {
        side,
        policy: local.key_exchange.policy,
        authentication: local.authentication,
        fips_fallback: local.key_exchange.fips_fallback,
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
        peer_name: identity.peer_name,
        key_pin: identity.key_pin,
        peer_chain_limit: local.peer_chain_limit,
        peer_signature_scheme: identity.signature_scheme,
    }
}

/// The leaf's algorithms, those of at most [`MAX_PRESENTED`] entries after
/// it, and how many more entries there were. `decode` is called for the
/// leaf and for each entry kept, and for no entry past the cap.
pub(crate) fn summarize<T>(
    chain: &[T],
    mut decode: impl FnMut(&T) -> ScCertificateAlgorithms,
) -> Summary {
    let Some((leaf, rest)) = chain.split_first() else {
        return (ScCertificateAlgorithms::UNKNOWN, Vec::new(), 0);
    };
    let leaf = decode(leaf);
    let presented = rest.iter().take(MAX_PRESENTED).map(decode).collect();
    let omitted = rest.len().saturating_sub(MAX_PRESENTED);
    (leaf, presented, u16::try_from(omitted).unwrap_or(u16::MAX))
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
    ScCertificateAlgorithms::new(
        of_public_key(certificate.public_key()),
        ScSignatureAlgorithm::from_oid(&oid_text(&certificate.signature_algorithm.algorithm)),
    )
}

/// The algorithm of a parsed public key.
pub(crate) fn of_public_key(key: &SubjectPublicKeyInfo<'_>) -> ScPublicKeyAlgorithm {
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
    ScPublicKeyAlgorithm::from_oid(
        &oid_text(&key.algorithm.algorithm),
        curve.as_deref(),
        rsa_bits,
    )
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
