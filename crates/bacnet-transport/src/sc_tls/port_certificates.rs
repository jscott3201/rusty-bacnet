//! Checking the certificates written to a BACnet/SC port, and building the
//! configuration that would run on them (#2852, design note §6.5 and §6.9).
//!
//! From revision 24 a port's operational certificate and its two issuer
//! certificates are the data of File objects a peer can write (Addendum
//! 135-2020cc, Clauses 12.56.Y24 and Y25). Before such certificates go into
//! effect, at the port's VALIDATE_CHANGES command, at an activation and
//! when stored ones are loaded at start, this module answers two
//! questions about them, changing nothing:
//!
//! 1. [`ScNodeTlsConfig::with_port_certificates`]: are they certificates
//!    this node could run on? Each File holds exactly one certificate that
//!    decodes, the operational certificate is for the key the node already
//!    holds, and trust and identity fit the authentication policy. The
//!    answer is a [`ScPortCertificateCandidate`]: the configuration that
//!    would run (the same key and every setting of this one, with TLS
//!    configurations of its own), held back until the second question is
//!    answered.
//! 2. The candidate's verdict: would a peer that trusts the same issuers
//!    take the operational certificate, now? As a client's, which is what
//!    a hub and a peer this node dials check; and, for a port that accepts
//!    direct connections, as a server's too.
//!
//! **No configuration without the verdict.** A candidate gives up its
//! configuration only through [`ScPortCertificateCandidate::verified`] or,
//! for a start that loads stored certificates,
//! [`ScPortCertificateCandidate::verified_or_outside_validity`], so no
//! caller can run on written certificates whose chain, dates and usages
//! were never asked about.
//!
//! **Every verdict is the TLS library's.** The PEM is decoded by
//! rustls-pki-types, each certificate parsed by rustls, the key compared by
//! `CertifiedKey::keys_match`, and the chain, the dates and the extended
//! key usages judged by rustls's own client and server certificate
//! verifiers, the ones the configurations install (see
//! [`acceptance`]). What is added here is the rule that
//! a File holds one PEM block and nothing else
//! ([`bacnet_types::sc_port::is_one_pem_block`], which reads the framing
//! only), and the sorting of the library's answers into
//! [`ScPortCertificateFault`].
//!
//! **The time is the system clock's.** Every check here that judges a
//! certificate's dates reads the system clock itself, and none takes a
//! time from its caller. A BACnet device also keeps a clock its peers may
//! set (TimeSynchronization), which the database lends a link to date its
//! records with: that clock must never judge a certificate's dates, in a
//! validation, an activation or at start, or a peer allowed to set the
//! time could make an expired certificate pass. The forms that take a
//! time are private to this module: one for a start's second ask, at the
//! moment inside the validity period the library's refusal gives
//! ([`ScPortCertificateCandidate::verified_or_outside_validity`]), and
//! the rest for its tests alone.
//!
//! **The key never moves.** The new configuration is built around the
//! signing key the library already holds for this one. Nothing here reads a
//! key, and a fault carries no octet of any certificate or key.
//!
//! On a rustls upgrade (last checked: rustls 0.23.47, rustls-pki-types
//! 1.16.0, rustls-webpki 0.103.17), recheck that `keys_match` still
//! compares the leaf's SubjectPublicKeyInfo with the key's, that a trust
//! store still takes a CA that is not self-signed as an anchor (the test
//! `an_issuing_ca_alone_is_trust_enough`), and that the verifiers still ask
//! for the role's usage only of a leaf that lists usages.

use std::borrow::Cow;
use std::fmt;
use std::time::Duration;

use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier};
use bacnet_types::sc_port::{ScPortChanges, ScPortRefusal, is_one_pem_block};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, UnixTime};

use super::acceptance::{self, ScChainRefusal};
use super::config_error::{ScTlsConfigError, ScTlsInput};
use super::tls_config::ScNodeTlsConfig;
use crate::sc::{ScAuthenticationPolicy, ScCertificateRejection};

/// The label of the one PEM block a certificate File holds.
const CERTIFICATE: &str = "CERTIFICATE";

/// A BACnet/SC port's three certificates, as its File objects hold them:
/// PEM text, one certificate each.
///
/// Its `Debug` output gives each one's length, not its text.
#[derive(Clone, Copy)]
pub struct ScPortCertificates<'a> {
    /// The operational certificate: this node's own, for the key it holds.
    pub operational: &'a [u8],
    /// The two issuer certificates, the only CAs the node then trusts. A
    /// slot with no certificate is empty (no octets at all); at least one
    /// must hold one.
    pub issuers: [&'a [u8]; 2],
}

impl fmt::Debug for ScPortCertificates<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScPortCertificates")
            .field("operational_octets", &self.operational.len())
            .field("issuer_octets", &self.issuers.map(<[u8]>::len))
            .finish()
    }
}

/// One of a BACnet/SC port's certificate Files.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScPortCertificateFile {
    /// The operational certificate File.
    Operational,
    /// An issuer certificate File: slot 1 or 2.
    Issuer(u8),
}

impl fmt::Display for ScPortCertificateFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Operational => f.write_str("operational certificate"),
            Self::Issuer(slot) => write!(f, "issuer certificate {slot}"),
        }
    }
}

/// The role a peer checks the operational certificate in.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScPortCertificateUse {
    /// As a TLS client's: what a hub, and a peer this node dials, checks.
    Client,
    /// As a TLS server's: what a peer that dials this node's direct
    /// listener checks.
    Server,
}

/// Why a BACnet/SC port's certificates cannot go into effect. It carries
/// no octet of a certificate or key, in `Debug` or `Display`.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScPortCertificateFault {
    /// A File does not hold exactly one PEM certificate and nothing else,
    /// or the certificate does not decode.
    #[non_exhaustive]
    Malformed {
        /// The File at fault.
        file: ScPortCertificateFile,
    },
    /// The operational certificate is not for the private key this node
    /// holds.
    KeyMismatch,
    /// Both issuer slots are empty: the node would trust nothing.
    NoIssuer,
    /// A certificate, or the node's key, is outside the authentication
    /// policy the node runs (#2872).
    #[non_exhaustive]
    Policy {
        /// The policy.
        policy: ScAuthenticationPolicy,
        /// The File at fault; `None` for the node's key.
        file: Option<ScPortCertificateFile>,
    },
    /// The TLS library's certificate verifier, over the issuers, refuses
    /// the operational certificate in a role the port needs.
    #[non_exhaustive]
    Refused {
        /// The role it was checked in.
        role: ScPortCertificateUse,
        /// The library's refusal.
        refusal: ScChainRefusal,
    },
    /// The TLS library refused to build a configuration or a verifier from
    /// certificates that passed every check above. None is expected.
    Configuration,
}

impl ScPortCertificateFault {
    /// Whether the only fault is the date: the operational certificate is
    /// past its validity period, or not yet in it. A certificate expires
    /// on its own, so a start that loads stored certificates logs this and
    /// goes on, where it refuses every other fault.
    pub fn is_outside_validity(&self) -> bool {
        matches!(
            self,
            Self::Refused {
                refusal: ScChainRefusal::Certificate(
                    ScCertificateRejection::Expired { .. }
                        | ScCertificateRejection::NotYetValid { .. }
                ),
                ..
            }
        )
    }

    /// The fault as a port's Command_Validation_Result reports it (Clause
    /// 12.56.Y28), with the error codes Addendum 135-2020cc adds to Clause
    /// 18.5 for a certificate File. The details are this stack's own
    /// words, within [`bacnet_types::sc_port::MAX_ERROR_DETAILS`].
    pub fn refusal(&self) -> ScPortRefusal {
        let property = |file: &ScPortCertificateFile| match file {
            ScPortCertificateFile::Operational => PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE,
            ScPortCertificateFile::Issuer(_) => PropertyIdentifier::ISSUER_CERTIFICATE_FILES,
        };
        let operational = PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE;
        let (code, at, details): (_, _, Cow<'static, str>) = match self {
            Self::Malformed { file } => (
                ErrorCode::CERTIFICATE_MALFORMED,
                Some(property(file)),
                format!("{file}: not one PEM certificate").into(),
            ),
            Self::KeyMismatch => (
                ErrorCode::UNKNOWN_CERTIFICATE_KEY,
                Some(operational),
                "the certificate is not for this device's key".into(),
            ),
            Self::NoIssuer => (
                ErrorCode::CERTIFICATE_INVALID,
                Some(PropertyIdentifier::ISSUER_CERTIFICATE_FILES),
                "no issuer certificate".into(),
            ),
            Self::Policy { policy, file } => (
                ErrorCode::CERTIFICATE_INVALID,
                file.as_ref().map(property),
                format!("outside the {policy} authentication policy").into(),
            ),
            Self::Refused { .. } if self.is_outside_validity() => (
                ErrorCode::CERTIFICATE_EXPIRED,
                Some(operational),
                "the certificate is outside its validity period".into(),
            ),
            Self::Refused { role, refusal } => (
                ErrorCode::CERTIFICATE_INVALID,
                Some(operational),
                refused_in_words(*role, *refusal).into(),
            ),
            Self::Configuration => (
                ErrorCode::CERTIFICATE_INVALID,
                None,
                "the TLS library refused the configuration".into(),
            ),
        };
        let refusal = ScPortRefusal::new((ErrorClass::SECURITY, code), details);
        match at {
            Some(property) => refusal.with_property(property),
            None => refusal,
        }
    }
}

/// A few words on the library's refusal of the operational certificate.
fn refused_in_words(role: ScPortCertificateUse, refusal: ScChainRefusal) -> &'static str {
    use ScCertificateRejection as R;
    match (refusal, role) {
        (ScChainRefusal::Certificate(R::UnknownIssuer | R::BadSignature), _) => {
            "no issuer certificate verifies the certificate"
        }
        (ScChainRefusal::Certificate(R::WrongPurpose), ScPortCertificateUse::Client) => {
            "the certificate lacks the client authentication usage"
        }
        (ScChainRefusal::Certificate(R::WrongPurpose), ScPortCertificateUse::Server) => {
            "the certificate lacks the server authentication usage"
        }
        (ScChainRefusal::Certificate(R::UnsupportedSignatureAlgorithm), _) => {
            "signed with an algorithm the policy does not take"
        }
        (ScChainRefusal::NoSignatureScheme, _) => "the key signs with no scheme the policy takes",
        _ => "the TLS library refuses the certificate",
    }
}

impl fmt::Display for ScPortCertificateFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.refusal().details)
    }
}

impl std::error::Error for ScPortCertificateFault {}

/// The one certificate `pem` holds: one PEM block and nothing else, by the
/// framing rule, then decoded by the library's PEM reader.
fn one_certificate(pem: &[u8]) -> Option<CertificateDer<'static>> {
    if !is_one_pem_block(pem, CERTIFICATE) {
        return None;
    }
    CertificateDer::from_pem_slice(pem).ok()
}

/// Whether `pem` is one certificate as a BACnet/SC port's certificate
/// File may hold it: one PEM block labelled as a certificate and nothing
/// else, that the TLS library's PEM reader decodes and its certificate
/// parser takes as an X.509 certificate. A private key, or anything else,
/// put under a certificate label does not parse, so a server asks this
/// before it stores what a peer wrote where peers read it back.
///
/// It says nothing of who signed the certificate, its dates or its use:
/// those are the questions of
/// [`ScNodeTlsConfig::check_port_changes`].
pub fn is_port_certificate(pem: &[u8]) -> bool {
    one_certificate(pem)
        .is_some_and(|der| rustls::server::ParsedCertificate::try_from(&der).is_ok())
}

/// The SHA-256 fingerprint of the one certificate `pem` holds, as a
/// certificate File may hold it: the digest of its DER, as `openssl x509
/// -fingerprint -sha256` prints it. `None` for anything else. For logs
/// that name a certificate without its text.
pub fn certificate_sha256(pem: &[u8]) -> Option<[u8; 32]> {
    let der = one_certificate(pem)?;
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, der.as_ref());
    digest.as_ref().try_into().ok()
}

impl ScNodeTlsConfig {
    /// The configuration this node would run on `certificates`: the key it
    /// already holds, the operational certificate alone as its identity,
    /// the issuers as its only trust, and every other setting of this
    /// configuration (the key-exchange and authentication policies, the
    /// peer chain limit, the hub name check and key pins), as a candidate
    /// that gives it up only through a verdict. This configuration is not
    /// changed.
    ///
    /// The candidate's configuration has TLS configurations of its own, so
    /// it shares no session cache with this one: a session made before a
    /// change of trust is never resumed after it.
    ///
    /// It checks that each File holds exactly one certificate that
    /// decodes, that the operational certificate is for the held key, and
    /// that trust and identity fit the authentication policy; each check
    /// is the TLS library's. It does not ask
    /// whether the issuers verify the operational certificate, or look at
    /// its dates and usages: the candidate's verdict does, and there is no
    /// way to the configuration around it.
    ///
    /// ```
    /// use bacnet_transport::sc_tls::{
    ///     ScNodeTlsConfig, ScPortCertificateFault, ScPortCertificates,
    /// };
    /// fn checked(
    ///     running: &ScNodeTlsConfig,
    ///     written: &ScPortCertificates<'_>,
    ///     accepts_direct_connections: bool,
    /// ) -> Result<ScNodeTlsConfig, ScPortCertificateFault> {
    ///     running
    ///         .with_port_certificates(written)?
    ///         .verified(accepts_direct_connections)
    /// }
    /// ```
    ///
    /// A candidate is not a configuration:
    ///
    /// ```compile_fail,E0308
    /// use bacnet_transport::sc_tls::{
    ///     ScNodeTlsConfig, ScPortCertificateFault, ScPortCertificates,
    /// };
    /// fn unchecked(
    ///     running: &ScNodeTlsConfig,
    ///     written: &ScPortCertificates<'_>,
    /// ) -> Result<ScNodeTlsConfig, ScPortCertificateFault> {
    ///     running.with_port_certificates(written)
    /// }
    /// ```
    pub fn with_port_certificates(
        &self,
        certificates: &ScPortCertificates<'_>,
    ) -> Result<ScPortCertificateCandidate, ScPortCertificateFault> {
        use ScPortCertificateFault as Fault;
        use ScPortCertificateFile as File;
        let malformed = |file| Fault::Malformed { file };
        let operational =
            one_certificate(certificates.operational).ok_or(malformed(File::Operational))?;
        // The slot of each issuer handed on, in the order the trust store
        // takes them.
        let mut slots = Vec::new();
        let mut issuers = Vec::new();
        for (slot, pem) in (1u8..).zip(certificates.issuers) {
            if pem.is_empty() {
                continue;
            }
            issuers.push(one_certificate(pem).ok_or(malformed(File::Issuer(slot)))?);
            slots.push(slot);
        }
        let file = |input, index: usize| match input {
            ScTlsInput::CaBundle => slots.get(index).copied().map(File::Issuer),
            ScTlsInput::CertificateChain => Some(File::Operational),
            _ => None,
        };
        let fault = |error| match error {
            ScTlsConfigError::NoCertificate {
                input: ScTlsInput::CaBundle,
            } => Fault::NoIssuer,
            ScTlsConfigError::UnusableCertificate { input, index, .. } => {
                match file(input, index) {
                    Some(file) => malformed(file),
                    None => Fault::Configuration,
                }
            }
            ScTlsConfigError::KeyMismatch => Fault::KeyMismatch,
            ScTlsConfigError::AuthenticationPolicy {
                policy,
                input,
                index,
                ..
            } => Fault::Policy {
                policy,
                file: file(input, index),
            },
            _ => Fault::Configuration,
        };
        let material = (self.material())
            .recertified(issuers, operational)
            .map_err(fault)?;
        let config = self.rebuilt_over(material).map_err(fault)?;
        Ok(ScPortCertificateCandidate { config })
    }

    /// Whether a peer that trusts this configuration's CAs, and runs its
    /// authentication policy, takes its certificate now, by the system
    /// clock (see the module docs): as a client's and, with
    /// `direct_accept` (a port that accepts direct connections), as a
    /// server's too.
    ///
    /// The verdicts are those of [`Self::own_chain_acceptance`] under this
    /// configuration's own policy: the TLS library's client and server
    /// certificate verifiers, built over the trusted CAs, verify every
    /// signature up to one of them, the validity dates and the role's
    /// extended key usage. A certificate that lists usages without client
    /// authentication therefore fails here, before an activation, not at
    /// the hub afterwards. No host name is assessed, nor revocation.
    ///
    /// The first refusal is the one reported, the client's before the
    /// server's. [`ScPortCertificateFault::is_outside_validity`] says
    /// whether it is the date alone.
    ///
    /// This is the verdict on a configuration that already runs or was
    /// already verified. Written certificates are asked through their
    /// [`ScPortCertificateCandidate`], which is the only way to their
    /// configuration.
    pub fn port_certificate_verdict(
        &self,
        direct_accept: bool,
    ) -> Result<(), ScPortCertificateFault> {
        self.port_certificate_verdict_at(direct_accept, UnixTime::now())
    }

    /// [`port_certificate_verdict`](Self::port_certificate_verdict) at
    /// `at`. Private to this module, as the module docs say: a start's
    /// second ask needs a moment other than now, and the tests ask at
    /// fixed ones. No caller outside chooses the time.
    fn port_certificate_verdict_at(
        &self,
        direct_accept: bool,
        at: UnixTime,
    ) -> Result<(), ScPortCertificateFault> {
        match (self.port_certificate_faults(direct_accept, at)?.into_iter())
            .flatten()
            .next()
        {
            Some(fault) => Err(fault),
            None => Ok(()),
        }
    }

    /// The dry run of a port's waiting values, for a link's
    /// [`ScPortStatus::check`](bacnet_types::sc_port::ScPortStatus::check):
    /// whether this node could run on what waits in `changes` now,
    /// changing nothing. With certificates waiting, both questions are
    /// asked ([`with_port_certificates`](Self::with_port_certificates),
    /// then the candidate's
    /// [`verdict`](ScPortCertificateCandidate::verdict)); the candidate is
    /// dropped, so nothing here hands out a configuration. With none
    /// waiting and direct accept being turned on, the certificate in
    /// effect is asked whether it serves as a server's
    /// ([`port_certificate_verdict`](Self::port_certificate_verdict)).
    /// The first fault is returned as the port reports it
    /// ([`ScPortCertificateFault::refusal`]). `direct_accept` says whether
    /// the port accepts direct connections now; a waiting write of that
    /// setting in `changes` goes before it.
    ///
    /// **The time is the system clock's**, read by the verdict asked, and
    /// not the caller's to choose (see the module docs): the BACnet clock
    /// a link is lent to date its records with must never judge a
    /// certificate's dates.
    pub fn check_port_changes(
        &self,
        changes: &ScPortChanges,
        direct_accept: bool,
    ) -> Result<(), ScPortRefusal> {
        self.prepare_port_changes(changes, direct_accept).map(drop)
    }

    /// What a link's
    /// [`ScPortStatus::prepare`](bacnet_types::sc_port::ScPortStatus::prepare)
    /// builds to put a port's waiting values into effect: the checks of
    /// [`check_port_changes`](Self::check_port_changes), and with
    /// certificates waiting the configuration they pass for, from the
    /// candidate's [`verified`](ScPortCertificateCandidate::verified). It is
    /// built around the key this configuration holds, with every other
    /// setting carried over ([`with_port_certificates`](Self::with_port_certificates)).
    /// `None` when no certificate waits: the configuration in effect stays.
    ///
    /// Call it with no database guard held. The time is the system clock's,
    /// as for the check.
    pub fn prepare_port_changes(
        &self,
        changes: &ScPortChanges,
        direct_accept: bool,
    ) -> Result<Option<ScNodeTlsConfig>, ScPortRefusal> {
        let accepts = changes.direct_accept.unwrap_or(direct_accept);
        let Some(written) = &changes.certificates else {
            // Nothing changes but, perhaps, the role: a port that begins
            // to accept needs the certificate in effect to serve.
            return match changes.direct_accept {
                Some(true) => (self.port_certificate_verdict(true))
                    .map(|()| None)
                    .map_err(|fault| fault.refusal()),
                _ => Ok(None),
            };
        };
        let certificates = ScPortCertificates {
            operational: &written.operational,
            issuers: written.issuers.each_ref().map(Vec::as_slice),
        };
        self.with_port_certificates(&certificates)
            .and_then(|candidate| candidate.verified(accepts))
            .map(Some)
            .map_err(|fault| fault.refusal())
    }

    /// What a link's
    /// [`ScPortStatus::restore`](bacnet_types::sc_port::ScPortStatus::restore)
    /// builds to run, from the start, the set its port's storage holds
    /// (`stored`, its certificates given): the configuration the candidate's
    /// [`verified_or_outside_validity`](ScPortCertificateCandidate::verified_or_outside_validity)
    /// gives, around the key this configuration holds with every other
    /// setting carried over, and the refusal the operational certificate's
    /// date alone makes, which the start reports and does not refuse on.
    /// Every other fault refuses, as the port would report it
    /// ([`ScPortCertificateFault::refusal`]); so do no certificates.
    /// `direct_accept` says whether the link accepts direct connections;
    /// the stored setting goes before it.
    ///
    /// Call it with no database guard held. The time is the system
    /// clock's, read by the candidate.
    pub fn restore_port_certificates(
        &self,
        stored: &ScPortChanges,
        direct_accept: bool,
    ) -> Result<(ScNodeTlsConfig, Option<ScPortRefusal>), ScPortRefusal> {
        let accepts = stored.direct_accept.unwrap_or(direct_accept);
        let malformed = ScPortCertificateFault::Malformed {
            file: ScPortCertificateFile::Operational,
        };
        let stored = (stored.certificates.as_ref()).ok_or_else(|| malformed.refusal())?;
        let certificates = ScPortCertificates {
            operational: &stored.operational,
            issuers: stored.issuers.each_ref().map(Vec::as_slice),
        };
        let (config, dated) = self
            .with_port_certificates(&certificates)
            .and_then(|candidate| candidate.verified_or_outside_validity(accepts))
            .map_err(|fault| fault.refusal())?;
        Ok((config, dated.as_ref().map(ScPortCertificateFault::refusal)))
    }

    /// The library's refusal in each role the port needs, the client's
    /// first; or the fault that kept it from being asked.
    fn port_certificate_faults(
        &self,
        direct_accept: bool,
        at: UnixTime,
    ) -> Result<[Option<ScPortCertificateFault>; 2], ScPortCertificateFault> {
        use ScPortCertificateFault as Fault;
        let verdicts = acceptance::of(
            self.material(),
            self.key_exchange_policy(),
            self.authentication_policy(),
            at,
        )
        .map_err(|_| Fault::Configuration)?;
        let refused = |role| move |refusal| Fault::Refused { role, refusal };
        let client = (verdicts.as_client.err()).map(refused(ScPortCertificateUse::Client));
        let server = (verdicts.as_server.err())
            .filter(|_| direct_accept)
            .map(refused(ScPortCertificateUse::Server));
        Ok([client, server])
    }
}

/// The configuration a node would run on written certificates
/// ([`ScNodeTlsConfig::with_port_certificates`]), before anyone has asked
/// whether a peer would take them.
///
/// It holds the configuration and gives it up only through a verdict of
/// the TLS library's certificate verifiers
/// ([`ScNodeTlsConfig::port_certificate_verdict`]): [`Self::verified`], or
/// [`Self::verified_or_outside_validity`] for a start. It has no other
/// accessor, is not `Clone`, and its `Debug` output names nothing it holds.
pub struct ScPortCertificateCandidate {
    config: ScNodeTlsConfig,
}

impl fmt::Debug for ScPortCertificateCandidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScPortCertificateCandidate")
            .finish_non_exhaustive()
    }
}

impl ScPortCertificateCandidate {
    /// The verdict alone, as a dry run asks it (the port's
    /// VALIDATE_CHANGES command): whether a peer takes the operational
    /// certificate now, by the system clock, as a client's and, with
    /// `direct_accept`, as a server's too. See
    /// [`ScNodeTlsConfig::port_certificate_verdict`].
    pub fn verdict(&self, direct_accept: bool) -> Result<(), ScPortCertificateFault> {
        self.config.port_certificate_verdict(direct_accept)
    }

    /// [`verdict`](Self::verdict) at `at`, for this module's tests.
    #[cfg(test)]
    fn verdict_at(&self, direct_accept: bool, at: UnixTime) -> Result<(), ScPortCertificateFault> {
        self.config.port_certificate_verdict_at(direct_accept, at)
    }

    /// The configuration, if the verdict now, by the system clock, passes
    /// in every role the port needs; else the first fault, the client
    /// role's before the server's. This is the way an activation takes.
    pub fn verified(self, direct_accept: bool) -> Result<ScNodeTlsConfig, ScPortCertificateFault> {
        self.verdict(direct_accept)?;
        Ok(self.config)
    }

    /// [`verified`](Self::verified) at `at`, for this module's tests.
    #[cfg(test)]
    fn verified_at(
        self,
        direct_accept: bool,
        at: UnixTime,
    ) -> Result<ScNodeTlsConfig, ScPortCertificateFault> {
        self.verdict_at(direct_accept, at)?;
        Ok(self.config)
    }

    /// The configuration, if the only thing the verdict now, by the system
    /// clock, holds against the operational certificate is its date
    /// ([`ScPortCertificateFault::is_outside_validity`]); that fault comes
    /// back beside it, for the caller to log and show. Any other fault, in
    /// either role the port needs, refuses.
    ///
    /// This is for a start that loads stored certificates, and for nothing
    /// else: a certificate expires on its own, so a device that restarts
    /// with the certificates it was activated on comes up and says so,
    /// where an activation takes no certificate outside its validity
    /// period ([`Self::verified`]).
    ///
    /// **The date is excused, nothing else is.** The library's verifier
    /// checks a certificate's dates before its usages, its issuer and its
    /// signature, and reports the first refusal only, so a refusal for the
    /// date says nothing about the rest. When the date is the fault, the
    /// verdict is therefore asked once more at a moment inside the
    /// validity period, the nearest one: the library's refusal says how
    /// far outside the clock's time is, and the period includes both its
    /// ends. Every role the port needs must pass there, as for an
    /// activation at that moment; whatever fault it finds refuses the
    /// start. A date refusal from which the library gives no distance (a
    /// period that ends before it begins) refuses too. No date is read
    /// from the certificate here.
    pub fn verified_or_outside_validity(
        self,
        direct_accept: bool,
    ) -> Result<(ScNodeTlsConfig, Option<ScPortCertificateFault>), ScPortCertificateFault> {
        let at = UnixTime::now();
        let faults = self.config.port_certificate_faults(direct_accept, at)?;
        if let Some(other) = (faults.iter().flatten()).find(|fault| !fault.is_outside_validity()) {
            return Err(*other);
        }
        let Some(dated) = faults.into_iter().flatten().next() else {
            return Ok((self.config, None));
        };
        // Only the date so far: everything behind it is still unasked.
        let inside = inside_validity(&dated, at).ok_or(dated)?;
        self.config
            .port_certificate_verdict_at(direct_accept, inside)?;
        Ok((self.config, Some(dated)))
    }
}

/// The moment nearest `at` inside the validity period that `fault`, a
/// refusal at `at` for the date, is outside of: the period's last second
/// for an expired certificate, its first for one not yet valid. `None`
/// when the fault is not for the date, or the library gave no distance.
///
/// rustls-webpki takes a time equal to either end of the period
/// (`check_validity` in its `verify_cert.rs` refuses only a time before
/// `notBefore` or after `notAfter`), and rustls hands both ends on in its
/// `ExpiredContext` and `NotValidYetContext`, which
/// [`ScCertificateRejection`] keeps as the distance.
fn inside_validity(fault: &ScPortCertificateFault, at: UnixTime) -> Option<UnixTime> {
    let ScPortCertificateFault::Refused {
        refusal: ScChainRefusal::Certificate(rejection),
        ..
    } = fault
    else {
        return None;
    };
    let at = at.as_secs();
    let inside = match rejection {
        ScCertificateRejection::Expired { by: Some(by) } => at.checked_sub(by.as_secs())?,
        ScCertificateRejection::NotYetValid { by: Some(by) } => at.checked_add(by.as_secs())?,
        _ => return None,
    };
    Some(UnixTime::since_unix_epoch(Duration::from_secs(inside)))
}

#[cfg(test)]
#[path = "port_certificates_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "port_certificates_candidate_tests.rs"]
mod candidate_tests;
