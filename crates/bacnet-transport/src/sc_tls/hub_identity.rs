//! The hub identity wrapper (#2855): around the TLS library's own server
//! certificate verifier, in a node's hub dial configuration only, and only
//! when its [`ScHubNameCheck`] is off or [`ScHubKeyPins`] are set. The
//! verifier stack of that configuration is
//!
//! `ObservingVerifier -> ChainLimited -> HubIdentity -> WebPkiServerVerifier`
//!
//! The wrapper is innermost, so it reads the library's verdict unaltered,
//! and the chain count still refuses first. It decides two things and
//! re-implements no check:
//!
//! - With the name check off, the library's name-mismatch verdict (its two
//!   variants, and nothing else) is taken as an acceptance without a match.
//!   Every other verdict returns unchanged.
//! - On an accepted certificate, and only then, the SHA-256 of the leaf's
//!   SubjectPublicKeyInfo (as the library's own certificate parser gives
//!   it, hashed by aws-lc) must be one of the pins when any is set. A miss
//!   is refused with a typed [`NotPinned`], which the dialling end reads
//!   back as
//!   [`ScCertificateRejection::KeyNotPinned`](crate::sc::ScCertificateRejection::KeyNotPinned);
//!   like the chain count's refusal it travels as a certificate error of the library's
//!   "other" kind, answered with certificate_unknown.
//!
//! Every other method, the handshake signature check included, passes
//! straight through.
//!
//! Why taking the name-mismatch verdict skips no other check (rustls
//! 0.23.47, rustls-webpki 0.103.17): `WebPkiServerVerifier` parses the leaf,
//! then validates the chain for server use (path to a configured root,
//! every signature and date, basic constraints, extended key usage, name
//! constraints, the library's distrust list, revocation lists, of which
//! this stack configures none) and returns on the first failure; only then
//! does it match the name. rustls makes its two name-mismatch variants only
//! from webpki's `CertNotValidForName`, which webpki builds only in its DNS
//! and IP subject-name matching, reached only from
//! `verify_is_valid_for_subject_name`. A name-constraint failure is another
//! error, so it is refused. A pin therefore can only refuse a hub, never
//! accept one the chain checks refused. Accepting the verdict also skips
//! nothing on the handshake: the CertificateVerify signature is a separate
//! call, passed through.
//!
//! The test `the_reviewed_tls_library_versions_are_the_ones_locked` holds
//! this repository's lock file to those versions; a downstream build of the
//! published crate may resolve a later rustls 0.23 or rustls-webpki 0.103,
//! which is why the setter's documentation and the changelog name the
//! reviewed versions. On a rustls or rustls-webpki upgrade here, recheck:
//! that `WebPkiServerVerifier::verify_server_cert` still matches the name
//! last, after the chain; that webpki builds `CertNotValidForName` only in
//! `subject_name/dns_name.rs` and `subject_name/ip_address.rs`, reached only
//! from `verify_is_valid_for_subject_name`; that rustls's `pki_error` still
//! maps only that error to `NotValidForName` or `NotValidForNameContext`;
//! and that the tests in `hub_identity_tests` and `hub_identity_live_tests`
//! pass. If revocation lists are ever configured, add a revoked leaf that
//! also misses the name to the order tests.
//!
//! No session is stored for a refused hub: the refusal ends the handshake
//! before its Finished, and a configuration with this wrapper keeps no
//! session cache at all (resumption off), so every hub connection it makes
//! runs the chain and pin checks again. Each accepted hub is recorded in the
//! dial attempt's capture; a dial through the wrapper that finishes without
//! that record is refused ([`dialled`]), so no session reports a check that
//! was not seen to run.

use std::{fmt, sync::Arc};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertificateError, DigitallySignedStruct, DistinguishedName, Error, OtherError, SignatureScheme,
};

use crate::sc::{
    ScHandshakeKind, ScHubKeyPins, ScHubNameCheck, ScKeyPin, ScKeyPinOutcome, ScPeerNameOutcome,
};

/// The hub dial's identity settings: what a node configuration holds and
/// the wrapper applies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HubSettings {
    pub(crate) name_check: ScHubNameCheck,
    pub(crate) pins: ScHubKeyPins,
}

impl HubSettings {
    /// Whether these settings need the wrapper: the name check off, or a
    /// pin set. The defaults install none, and the hub dial runs the same
    /// configuration as a direct dial.
    pub(crate) fn relaxed_or_pinned(&self) -> bool {
        self.name_check == ScHubNameCheck::Off || !self.pins.is_empty()
    }
}

/// How the wrapper accepted a hub, left in the dial attempt's capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Accepted {
    /// Whether the certificate named the dialled host. When it did not,
    /// the wrapper accepted it with the name check off.
    pub(crate) named: bool,
    pub(crate) pin: ScKeyPinOutcome,
}

impl Accepted {
    /// The name outcome a session reports: only these two, since the
    /// wrapper runs on every handshake of its configuration.
    pub(crate) fn name(self) -> ScPeerNameOutcome {
        if self.named {
            ScPeerNameOutcome::Matched
        } else {
            ScPeerNameOutcome::NotMatched
        }
    }
}

/// A dial through the wrapper finished without the wrapper's record of how
/// it accepted the hub (#2855). Each such dial is a full handshake the
/// wrapper records, so this marks a broken invariant: the dial is refused
/// rather than reporting a name or pin check that nobody saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Unrecorded;

impl fmt::Display for Unrecorded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "hub identity record missing: this node's hub name check and key pins were not \
             seen to run on this connection",
        )
    }
}

/// The wrapper. One per hub configuration, built with it, so its identity
/// is as stable as the verifier it wraps.
pub(crate) struct HubIdentity<V: ?Sized> {
    settings: HubSettings,
    inner: Arc<V>,
}

impl<V: ?Sized> HubIdentity<V> {
    pub(crate) fn new(settings: HubSettings, inner: Arc<V>) -> Self {
        Self { settings, inner }
    }
}

impl<V: ?Sized> fmt::Debug for HubIdentity<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubIdentity")
            .field("name_check", &self.settings.name_check)
            .field("key_pins", &self.settings.pins.len())
            .finish_non_exhaustive()
    }
}

/// A hub refused because its key matches no pin: the pin of the key it
/// presented, and how many pins were set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NotPinned {
    pub(crate) presented: ScKeyPin,
    pub(crate) pins: usize,
}

impl fmt::Display for NotPinned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the hub's certificate passed every other check, but its key ({}) matches none of \
             this node's {} hub key pins",
            self.presented, self.pins
        )
    }
}

impl std::error::Error for NotPinned {}

/// The pin refusal a certificate error carries, when this wrapper made it.
pub(crate) fn of_certificate_error(problem: &CertificateError) -> Option<NotPinned> {
    match problem {
        CertificateError::Other(OtherError(other)) => other.downcast_ref::<NotPinned>().copied(),
        _ => None,
    }
}

/// The pin refusal a failed dial's I/O error carries, when this wrapper
/// made it.
pub(crate) fn refusal(error: &std::io::Error) -> Option<NotPinned> {
    super::tls_failure::certificate_error(error).and_then(of_certificate_error)
}

/// The pin of `leaf`'s key: the SHA-256 of its DER SubjectPublicKeyInfo,
/// as the TLS library's own certificate parser gives it. A leaf the parser
/// refuses gives the parser's error.
pub(crate) fn spki_pin(leaf: &CertificateDer<'_>) -> Result<ScKeyPin, Error> {
    let parsed = rustls::server::ParsedCertificate::try_from(leaf)?;
    let spki = parsed.subject_public_key_info();
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, spki.as_ref());
    Ok(ScKeyPin::from_sha256(
        digest.as_ref().try_into().expect("SHA-256 output length"),
    ))
}

impl<V: ?Sized> HubIdentity<V> {
    /// Whether `verdict` is the library's name mismatch, and the name check
    /// is off: the one verdict this wrapper turns into an acceptance.
    fn accepts_without_name(&self, verdict: &Error) -> bool {
        self.settings.name_check == ScHubNameCheck::Off
            && matches!(
                verdict,
                Error::InvalidCertificate(
                    CertificateError::NotValidForName
                        | CertificateError::NotValidForNameContext { .. }
                )
            )
    }

    /// The pins, on a certificate already accepted.
    fn pinned(&self, leaf: &CertificateDer<'_>) -> Result<ScKeyPinOutcome, Error> {
        if self.settings.pins.is_empty() {
            return Ok(ScKeyPinOutcome::NoneSet);
        }
        let presented = spki_pin(leaf)?;
        if self.settings.pins.contains(&presented) {
            return Ok(ScKeyPinOutcome::Matched);
        }
        let refusal = NotPinned {
            presented,
            pins: self.settings.pins.len(),
        };
        Err(Error::InvalidCertificate(CertificateError::Other(
            OtherError(Arc::new(refusal)),
        )))
    }
}

impl ServerCertVerifier for HubIdentity<dyn ServerCertVerifier> {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let verdict = self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        );
        let (verified, named) = match verdict {
            Ok(verified) => (verified, true),
            Err(verdict) if self.accepts_without_name(&verdict) => {
                (ServerCertVerified::assertion(), false)
            }
            Err(verdict) => return Err(verdict),
        };
        let pin = self.pinned(end_entity)?;
        super::attempt_capture::record_identity(Accepted { named, pin });
        Ok(verified)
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

/// The two outcomes a dialled session reports, from the dial's hub
/// settings (`None` on a direct dial), what the wrapper recorded and the
/// handshake kind (#2855). A configuration with the wrapper keeps no session
/// cache, so each of its connections is a full handshake the wrapper
/// records: a dial through it with no record is refused, never reported
/// from its settings. Without the wrapper the TLS library's verifier
/// checked the name: on this connection in a full handshake, or when a
/// resumed session began.
pub(crate) fn dialled(
    hub: Option<&HubSettings>,
    recorded: Option<Accepted>,
    handshake: ScHandshakeKind,
) -> Result<(ScPeerNameOutcome, ScKeyPinOutcome), Unrecorded> {
    if let Some(accepted) = recorded {
        return Ok((accepted.name(), accepted.pin));
    }
    if hub.is_some_and(HubSettings::relaxed_or_pinned) {
        return Err(Unrecorded);
    }
    let name = match handshake {
        ScHandshakeKind::Full => ScPeerNameOutcome::Matched,
        _ => ScPeerNameOutcome::NotObserved,
    };
    Ok((name, ScKeyPinOutcome::NoneSet))
}

/// The warning a hub connection made with the name check off logs, once
/// per connection (#2855): the hub's address, then what this connection's
/// certificate showed, then what a missing pin allows. `host` is the URL's
/// host. Such a connection always went through the wrapper, so its record
/// is all the warning reads.
pub(crate) fn unchecked_warning(addr: &str, host: &str, accepted: Accepted) -> String {
    let named = if accepted.named {
        format!("the certificate names {host}")
    } else {
        format!("the certificate does not name {host}")
    };
    let pinned = match accepted.pin {
        ScKeyPinOutcome::Matched => "the hub's key matched a pin",
        _ => {
            "with no key pin set, any holder of a certificate from a trusted CA who can take \
             the hub's address could pose as the hub"
        }
    };
    format!("BACnet/SC hub {addr}: hub name check off; {named}; {pinned}")
}

#[cfg(test)]
#[path = "hub_identity_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "hub_identity_order_tests.rs"]
mod order_tests;

#[cfg(test)]
#[path = "hub_identity_live_tests.rs"]
mod live_tests;
