//! Sort a failed TLS exchange by the TLS library's typed error, never by its
//! text: the reason travels on [`ScConnectError`] so a caller can explain a
//! refusal without matching on a message.

use std::io;
use std::time::Duration;

use bacnet_types::enums::ErrorCode;
use bacnet_types::error::Error;
use rustls::{AlertDescription, CertificateError};

use super::ScSubjectAltName;
use super::session::Local;
use crate::peer_text::{bounded, quoted};
use crate::sc::{
    ScAuthenticationFailure, ScAuthenticationPolicy, ScCertificateRejection, ScConnectError,
    ScHubNameCheck, ScKeyExchangeFailure, ScKeyExchangePolicy, ScTlsAlert, ScTlsFailure, ScTlsSide,
    ScWebSocketErrorKind,
};

/// The reason a TLS stream's I/O error carries, or `None` when the error is
/// not a TLS one (a reset or an end of stream, say).
pub(crate) fn classify(error: &io::Error) -> Option<ScTlsFailure> {
    let tls = error.get_ref()?.downcast_ref::<rustls::Error>()?;
    Some(from_rustls(tls))
}

/// The BACnet error code for a TLS handshake this end accepted and that
/// failed (Annex AB.7.5), for the record a hub or a direct listener keeps
/// of it (#2852). This end is the TLS server, so a certificate it refused
/// is the client's: outside its validity, revoked, vouched for by no
/// configured CA, or otherwise unfit. Anything else, a failure that is not
/// a TLS one included, is the layer's catch-all.
pub(crate) fn accepted_code(error: &io::Error) -> ErrorCode {
    use ScCertificateRejection as R;
    match classify(error) {
        Some(ScTlsFailure::PeerCertificate(rejection)) => match rejection {
            R::Expired { .. } | R::NotYetValid { .. } => ErrorCode::TLS_CLIENT_CERTIFICATE_EXPIRED,
            R::Revoked => ErrorCode::TLS_CLIENT_CERTIFICATE_REVOKED,
            R::UnknownIssuer | R::BadSignature | R::KeyNotPinned { .. } => {
                ErrorCode::TLS_CLIENT_AUTHENTICATION_FAILED
            }
            _ => ErrorCode::TLS_CLIENT_CERTIFICATE_ERROR,
        },
        _ => ErrorCode::TLS_ERROR,
    }
}

/// The reason a failed dial carries, under the policies of `local`, this
/// end's settings.
///
/// A policy that narrows the offer can be the reason a peer ends the
/// handshake: a server with none of the offered key-exchange groups
/// (`ClassicalOnly`, `HybridRequired`), or with no certificate key for the
/// offered signature schemes (`ml-dsa-required`, #2872), answers the
/// ClientHello with an alert, before it sends a certificate. So such an
/// alert, with no server certificate seen, is sorted as a refused offer.
/// The two causes send the same alert, and `ml-dsa-required` always runs
/// with `HybridRequired`, so under it the verdict is
/// [`ScAuthenticationFailure::RefusedOffer`], which names both policies;
/// otherwise it is [`ScKeyExchangeFailure::RefusedOffer`]. Either is an
/// inference. Alerts at that point are not authenticated, so a station on
/// the path can send one; the caller must not treat it as a reason to lower
/// a policy.
///
/// A refusal this end's own authentication policy made, of the peer's
/// certificates or its handshake signature, is named by that policy.
pub(crate) fn classify_dial(
    error: &io::Error,
    local: Local,
    certificate_seen: bool,
) -> Option<ScTlsFailure> {
    let policy = local.key_exchange.policy;
    let authentication = local.authentication;
    let side = ScTlsSide::Dialled;
    if let Some(failure) = super::authentication::refusal_of(error, authentication, side) {
        return Some(ScTlsFailure::Authentication(failure));
    }
    let failure = classify(error)?;
    let ScTlsFailure::AlertReceived(alert) = failure else {
        return Some(failure);
    };
    if certificate_seen || !refuses_an_offer(alert) {
        return Some(failure);
    }
    Some(if authentication != ScAuthenticationPolicy::AnySupported {
        ScTlsFailure::Authentication(ScAuthenticationFailure::RefusedOffer {
            policy: authentication,
            key_exchange_policy: policy,
            alert,
        })
    } else if policy != ScKeyExchangePolicy::PreferHybrid {
        ScTlsFailure::KeyExchange(ScKeyExchangeFailure::RefusedOffer { policy, alert })
    } else {
        failure
    })
}

/// The most characters of the TLS library's own text a dial's message
/// keeps, escapes counted.
pub(crate) const LIBRARY_CHARS: usize = 512;

/// The most of a refused certificate's names a refused name lists; the
/// rest are counted.
const LISTED_NAMES: usize = 3;

/// The most characters of one listed name kept, as the CLI's connection
/// doctor keeps.
const NAME_CHARS: usize = 64;

/// The text a failed dial's message gives for `error`, which
/// [`classify_dial`] sorted as `tls`: a refusal that one of this end's own
/// settings made is told in this stack's words. `hub_name_check` is the
/// setting a hub dial ran under, `None` for a direct dial; `leaf_names`
/// are the names the peer's first certificate carries, `None` when it was
/// not seen or not read.
///
/// The library's own text can hold what the peer sent, so it is kept
/// bounded and escaped (#2909). A refused name lists the first of the
/// certificate's names from `leaf_names`, bounded the same way, in place
/// of the library's list of every one; the refused chain
/// ([`ScConnectError::untrusted_peer_info`]) has them all.
pub(crate) fn dial_detail(
    tls: Option<ScTlsFailure>,
    error: &io::Error,
    hub_name_check: Option<ScHubNameCheck>,
    leaf_names: Option<&[ScSubjectAltName]>,
) -> String {
    use ScCertificateRejection as R;
    let library = || bounded(error, LIBRARY_CHARS);
    match tls {
        Some(ScTlsFailure::KeyExchange(failure)) => format!("{failure} ({})", library()),
        Some(ScTlsFailure::Authentication(failure)) => format!("{failure} ({})", library()),
        // The library prints these errors' inner values raw; the sentence
        // says all they hold.
        Some(ScTlsFailure::PeerCertificate(R::TooManyCertificates { .. })) => {
            super::chain_limit::refusal(error).map_or_else(library, |refused| refused.to_string())
        }
        Some(ScTlsFailure::PeerCertificate(R::KeyNotPinned { .. })) => {
            super::hub_identity::refusal(error).map_or_else(library, |refused| refused.to_string())
        }
        Some(ScTlsFailure::PeerCertificate(R::NameMismatch)) => {
            let mut refused = not_named(error, hub_name_check.is_some());
            // The setting that made it (#2855): only a hub dial has one.
            if hub_name_check == Some(ScHubNameCheck::Required) {
                refused.push_str(" (this node's hub name check is required)");
            }
            if let Some(names) = leaf_names {
                refused.push_str("; it names ");
                refused.push_str(&carried(names));
            }
            refused
        }
        _ => library(),
    }
}

/// A refused name, told without the library's list of the names the
/// peer's certificate carries: it gives every one as the peer wrote it.
/// The name dialled, which this end chose, stays.
fn not_named(error: &io::Error, hub: bool) -> String {
    let dialled = match certificate_error(error) {
        // A DNS name is at most 253 characters, so this never cuts one.
        Some(CertificateError::NotValidForNameContext { expected, .. }) => {
            format!(" {}", quoted(&expected.to_str(), 256))
        }
        _ => String::new(),
    };
    let whose = if hub { "the hub's" } else { "the peer's" };
    format!(
        "invalid peer certificate: certificate not valid for name{dialled}; {whose} certificate \
         does not name the host dialled"
    )
}

/// The first [`LISTED_NAMES`] DNS names and IP addresses of `names`, a DNS
/// name cut at [`NAME_CHARS`] characters, quoted and escaped, and a count
/// of the rest: the CLI's connection doctor's rules, so the two agree. The
/// name check reads no URI or email name, so those are left out.
fn carried(names: &[ScSubjectAltName]) -> String {
    use ScSubjectAltName as San;
    let mut checked = names
        .iter()
        .filter(|name| matches!(name, San::Dns(_) | San::Ip(_)));
    let listed: Vec<String> = checked
        .by_ref()
        .take(LISTED_NAMES)
        .filter_map(|name| match name {
            San::Dns(text) => Some(quoted(text, NAME_CHARS)),
            San::Ip(address) => Some(address.to_string()),
            _ => None,
        })
        .collect();
    if listed.is_empty() {
        return "no DNS name or IP address".to_owned();
    }
    let mut text = listed.join(", ");
    match checked.count() {
        0 => {}
        more => text.push_str(&format!(", and {more} more")),
    }
    text
}

/// The certificate error inside a failed handshake's I/O error, when it
/// is one: where both ends read back the typed refusals this stack's own
/// verifier wrappers make (#2891, #2855).
pub(crate) fn certificate_error(error: &io::Error) -> Option<&CertificateError> {
    match error.get_ref()?.downcast_ref::<rustls::Error>()? {
        rustls::Error::InvalidCertificate(problem) => Some(problem),
        _ => None,
    }
}

/// The alerts a TLS 1.3 server answers an offer it cannot use with:
/// handshake_failure (40), illegal_parameter (47), insufficient_security (71).
fn refuses_an_offer(alert: ScTlsAlert) -> bool {
    matches!(alert, ScTlsAlert::Other(40 | 47 | 71))
}

/// Whether a failed accept is the TLS library finding no key-exchange group
/// in common with the client's offer.
pub(crate) fn no_common_group(error: &io::Error) -> bool {
    matches!(
        error
            .get_ref()
            .and_then(|e| e.downcast_ref::<rustls::Error>()),
        Some(rustls::Error::PeerIncompatible(
            rustls::PeerIncompatible::NoKxGroupsInCommon
        ))
    )
}

/// A dial to `addr` whose handshake finished on a group outside this end's
/// policy: the check behind the library's negotiation fired, and the
/// connection is dropped before any WebSocket upgrade.
pub(crate) fn outside_policy(addr: &str, failure: ScKeyExchangeFailure) -> Error {
    ScConnectError::WebSocket {
        http_status: None,
        close_status: None,
        untrusted_peer: None,
        tls: Some(ScTlsFailure::KeyExchange(failure)),
        kind: ScWebSocketErrorKind::TlsHandshake,
        message: format!("WebSocket TLS handshake with {addr} refused: {failure}"),
    }
    .into_bacnet_error()
}

/// A dial to `addr` whose handshake finished with a peer outside this end's
/// authentication policy (#2872): the check behind the library's own
/// fired, and the connection is dropped before any WebSocket upgrade.
pub(crate) fn outside_authentication(addr: &str, failure: ScAuthenticationFailure) -> Error {
    ScConnectError::WebSocket {
        http_status: None,
        close_status: None,
        untrusted_peer: None,
        tls: Some(ScTlsFailure::Authentication(failure)),
        kind: ScWebSocketErrorKind::TlsHandshake,
        message: format!("WebSocket TLS handshake with {addr} refused: {failure}"),
    }
    .into_bacnet_error()
}

/// A dial to `addr` whose TLS session finished verified but holds no peer
/// certificate (#1833). rustls verifies the peer's chain before it finishes
/// a handshake, so this shouldn't happen; if it does, it is a failure of
/// the TLS handshake, reported as the handshake's other failures are: the
/// TLS library's own error for a peer that sent no certificate, wrapped as
/// the TLS stream wraps its errors.
pub(crate) fn no_peer_certificate(addr: &str) -> Error {
    let error = io::Error::new(
        io::ErrorKind::InvalidData,
        rustls::Error::NoCertificatesPresented,
    );
    ScConnectError::WebSocket {
        http_status: None,
        close_status: None,
        untrusted_peer: None,
        tls: classify(&error),
        kind: ScWebSocketErrorKind::TlsHandshake,
        message: format!("WebSocket TLS handshake with {addr} failed: {error}"),
    }
    .into_bacnet_error()
}

/// A dial to `addr` through the hub identity wrapper that finished without
/// the wrapper's record (#2855). It shouldn't happen: the wrapper runs on
/// every handshake of its configuration. If it does, the dial fails as a
/// TLS handshake refusal of the "other" kind, so no session reports a hub
/// name or key pin check nobody saw.
pub(crate) fn identity_unrecorded(addr: &str, missing: super::hub_identity::Unrecorded) -> Error {
    ScConnectError::WebSocket {
        http_status: None,
        close_status: None,
        untrusted_peer: None,
        tls: Some(ScTlsFailure::Other),
        kind: ScWebSocketErrorKind::TlsHandshake,
        message: format!("WebSocket TLS handshake with {addr} refused: {missing}"),
    }
    .into_bacnet_error()
}

fn from_rustls(error: &rustls::Error) -> ScTlsFailure {
    match error {
        rustls::Error::InvalidCertificate(problem) => {
            ScTlsFailure::PeerCertificate(rejection(problem))
        }
        rustls::Error::AlertReceived(alert) => ScTlsFailure::AlertReceived(alert_of(*alert)),
        rustls::Error::PeerIncompatible(_) => ScTlsFailure::PeerIncompatible,
        rustls::Error::InvalidMessage(rustls::InvalidMessage::HandshakePayloadTooLarge) => {
            ScTlsFailure::HandshakeMessageTooLarge
        }
        _ => ScTlsFailure::Other,
    }
}

/// Why the TLS library's certificate verifier refused a chain, sorted as a
/// live handshake's refusal is. An error that is not a verdict on a
/// certificate is [`ScCertificateRejection::Other`].
pub(crate) fn certificate_rejection(error: &rustls::Error) -> ScCertificateRejection {
    match error {
        rustls::Error::InvalidCertificate(problem) => rejection(problem),
        _ => ScCertificateRejection::Other,
    }
}

fn gap(later: u64, earlier: u64) -> Option<Duration> {
    later.checked_sub(earlier).map(Duration::from_secs)
}

fn rejection(problem: &CertificateError) -> ScCertificateRejection {
    use CertificateError as C;
    match problem {
        C::UnknownIssuer => ScCertificateRejection::UnknownIssuer,
        C::Expired => ScCertificateRejection::Expired { by: None },
        C::ExpiredContext { time, not_after } => ScCertificateRejection::Expired {
            by: gap(time.as_secs(), not_after.as_secs()),
        },
        C::NotValidYet => ScCertificateRejection::NotYetValid { by: None },
        C::NotValidYetContext { time, not_before } => ScCertificateRejection::NotYetValid {
            by: gap(not_before.as_secs(), time.as_secs()),
        },
        C::BadSignature => ScCertificateRejection::BadSignature,
        #[allow(deprecated)]
        C::UnsupportedSignatureAlgorithm
        | C::UnsupportedSignatureAlgorithmContext { .. }
        | C::UnsupportedSignatureAlgorithmForPublicKeyContext { .. } => {
            ScCertificateRejection::UnsupportedSignatureAlgorithm
        }
        C::NotValidForName | C::NotValidForNameContext { .. } => {
            ScCertificateRejection::NameMismatch
        }
        C::InvalidPurpose | C::InvalidPurposeContext { .. } => ScCertificateRejection::WrongPurpose,
        C::Revoked => ScCertificateRejection::Revoked,
        // The refusals of this stack's own wrappers, the peer chain limit's
        // (#2891) and the hub key pins' (#2855), are the only "other"
        // errors given names of their own.
        C::Other(_) => {
            if let Some(refused) = super::chain_limit::of_certificate_error(problem) {
                ScCertificateRejection::TooManyCertificates {
                    presented: refused.presented,
                    limit: refused.limit,
                }
            } else if let Some(refused) = super::hub_identity::of_certificate_error(problem) {
                ScCertificateRejection::KeyNotPinned {
                    presented: refused.presented,
                }
            } else {
                ScCertificateRejection::Other
            }
        }
        _ => ScCertificateRejection::Other,
    }
}

fn alert_of(alert: AlertDescription) -> ScTlsAlert {
    use AlertDescription as A;
    match alert {
        A::UnknownCA => ScTlsAlert::UnknownCa,
        A::CertificateExpired => ScTlsAlert::CertificateExpired,
        A::UnsupportedCertificate => ScTlsAlert::UnsupportedCertificate,
        A::DecryptError => ScTlsAlert::DecryptError,
        A::CertificateRequired => ScTlsAlert::CertificateRequired,
        A::CertificateRevoked => ScTlsAlert::CertificateRevoked,
        A::BadCertificate | A::CertificateUnknown => ScTlsAlert::BadCertificate,
        A::ProtocolVersion => ScTlsAlert::ProtocolVersion,
        other => ScTlsAlert::Other(u8::from(other)),
    }
}

#[cfg(test)]
#[path = "dial_detail_tests.rs"]
mod dial_detail_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::UnixTime;

    fn io(error: rustls::Error) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, error)
    }

    #[test]
    #[allow(deprecated)]
    fn certificate_problems_keep_their_reason() {
        let at = |secs| UnixTime::since_unix_epoch(Duration::from_secs(secs));
        let cases = [
            (
                CertificateError::UnknownIssuer,
                ScCertificateRejection::UnknownIssuer,
            ),
            (
                CertificateError::ExpiredContext {
                    time: at(1_000),
                    not_after: at(400),
                },
                ScCertificateRejection::Expired {
                    by: Some(Duration::from_secs(600)),
                },
            ),
            (
                CertificateError::NotValidYetContext {
                    time: at(1_000),
                    not_before: at(1_090),
                },
                ScCertificateRejection::NotYetValid {
                    by: Some(Duration::from_secs(90)),
                },
            ),
            (
                CertificateError::BadSignature,
                ScCertificateRejection::BadSignature,
            ),
            // An algorithm this node can't check is not a key mismatch.
            (
                CertificateError::UnsupportedSignatureAlgorithm,
                ScCertificateRejection::UnsupportedSignatureAlgorithm,
            ),
            (
                CertificateError::NotValidForName,
                ScCertificateRejection::NameMismatch,
            ),
            (
                CertificateError::InvalidPurpose,
                ScCertificateRejection::WrongPurpose,
            ),
            (CertificateError::Revoked, ScCertificateRejection::Revoked),
            (CertificateError::BadEncoding, ScCertificateRejection::Other),
        ];
        for (problem, expected) in cases {
            assert_eq!(
                classify(&io(rustls::Error::InvalidCertificate(problem))),
                Some(ScTlsFailure::PeerCertificate(expected))
            );
        }
    }

    /// A verified session with no peer certificate fails the dial as a TLS
    /// handshake failure: a transport error, the TLS kind of disconnect.
    #[test]
    fn a_session_with_no_peer_certificate_is_a_tls_failure() {
        let error = no_peer_certificate("hub.example:443");
        let Error::Transport(io) = &error else {
            panic!("a session with no peer certificate must be a transport error");
        };
        assert_eq!(io.kind(), io::ErrorKind::InvalidData);
        assert!(matches!(
            ScConnectError::from_error(&error),
            Some(ScConnectError::WebSocket {
                kind: ScWebSocketErrorKind::TlsHandshake,
                tls: Some(ScTlsFailure::Other),
                ..
            })
        ));
        assert_eq!(
            crate::sc::ScDisconnectCause::from_error(&error),
            crate::sc::ScDisconnectCause::Tls(ScTlsFailure::Other)
        );
        assert!(
            error
                .to_string()
                .contains("WebSocket TLS handshake with hub.example:443 failed")
        );
    }

    #[test]
    fn alerts_and_other_errors_sort_apart() {
        for (alert, expected) in [
            (AlertDescription::UnknownCA, ScTlsAlert::UnknownCa),
            (
                AlertDescription::CertificateExpired,
                ScTlsAlert::CertificateExpired,
            ),
            (
                AlertDescription::UnsupportedCertificate,
                ScTlsAlert::UnsupportedCertificate,
            ),
            (AlertDescription::DecryptError, ScTlsAlert::DecryptError),
            (
                AlertDescription::CertificateRequired,
                ScTlsAlert::CertificateRequired,
            ),
            (
                AlertDescription::CertificateUnknown,
                ScTlsAlert::BadCertificate,
            ),
            (AlertDescription::HandshakeFailure, ScTlsAlert::Other(40)),
        ] {
            assert_eq!(
                classify(&io(rustls::Error::AlertReceived(alert))),
                Some(ScTlsFailure::AlertReceived(expected))
            );
        }
        let incompatible =
            rustls::Error::PeerIncompatible(rustls::PeerIncompatible::Tls13RequiredForQuic);
        assert_eq!(
            classify(&io(incompatible)),
            Some(ScTlsFailure::PeerIncompatible)
        );
        assert_eq!(
            classify(&io(rustls::Error::DecryptError)),
            Some(ScTlsFailure::Other)
        );
        // Not a TLS error at all: a reset, or a plain message.
        assert_eq!(
            classify(&io::Error::from(io::ErrorKind::ConnectionReset)),
            None
        );
        assert_eq!(classify(&io::Error::other("closed")), None);
    }
}
