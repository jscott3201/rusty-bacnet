//! A failed or ended hub connection, sorted for the doctor: the typed
//! cause, its BACnet error code, the error's text and the certificates a
//! refused hub presented. The TUI's SC screen and `sc-check --connect` both
//! read these (#2889).

use bacnet_transport::sc::{
    ScCertificateRejection, ScConnectError, ScDialStage, ScDisconnectCause, ScTlsFailure,
    ScWebSocketErrorKind,
};
use bacnet_transport::sc_frame::ScFunction;
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::Error;

use super::names::CertNames;

/// Why a connection failed or ended, sorted for the doctor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fault {
    /// A URL, lookup, TCP, TLS or WebSocket failure of this kind.
    WebSocket(ScWebSocketErrorKind),
    /// A TLS failure with the TLS library's reason.
    Tls(ScTlsFailure),
    /// The hub answered the Connect-Request with a NAK.
    Nak {
        /// Error class.
        class: ErrorClass,
        /// Error code.
        code: ErrorCode,
        /// The transport drew a new random VMAC for the next attempt.
        reseeded: bool,
    },
    /// The dial (TCP, TLS, WebSocket upgrade) ran past the connect
    /// timeout, in this step when the transport says.
    DialTimeout(Option<ScDialStage>),
    /// The WebSocket opened but no Connect-Accept came within the connect
    /// timeout.
    ConnectAcceptTimeout,
    /// The WebSocket upgrade was answered with this HTTP status.
    UpgradeRefused(u16),
    /// The hub went silent past the heartbeat timeout.
    HeartbeatTimeout,
    /// The hub closed the connection with a Disconnect-Request.
    PeerClose,
    /// The hub closed the WebSocket with this close status.
    WebSocketClosed(u16),
    /// This node closed it.
    LocalClose,
    /// A reply to the Connect-Request that was malformed or not an accept.
    BadReply,
    /// Anything else, with its text.
    Other(String),
}

impl Fault {
    /// Sort a connect error.
    pub(crate) fn from_error(error: &Error) -> Self {
        let reseeded = matches!(
            ScConnectError::from_error(error),
            Some(ScConnectError::HandshakeNak {
                duplicate_vmac_reseeded: true,
                ..
            })
        );
        match Self::from(ScDisconnectCause::from_error(error)) {
            Self::Nak { class, code, .. } => Self::Nak {
                class,
                code,
                reseeded,
            },
            other => other,
        }
    }

    /// A duplicate-VMAC NAK (Annex AB.6.2.2).
    pub(crate) fn is_duplicate_vmac(&self) -> bool {
        matches!(self, Self::Nak { code, .. } if *code == ErrorCode::NODE_DUPLICATE_VMAC)
    }
}

impl From<ScDisconnectCause> for Fault {
    fn from(cause: ScDisconnectCause) -> Self {
        match cause {
            ScDisconnectCause::LocalClose => Self::LocalClose,
            ScDisconnectCause::PeerClose => Self::PeerClose,
            ScDisconnectCause::HeartbeatTimeout | ScDisconnectCause::RejectionExpired => {
                Self::HeartbeatTimeout
            }
            ScDisconnectCause::WebSocket(kind) => Self::WebSocket(kind),
            ScDisconnectCause::Tls(failure) => Self::Tls(failure),
            ScDisconnectCause::Nak {
                result_for,
                error_class,
                error_code,
                ..
            } => Self::Nak {
                class: error_class,
                code: error_code,
                // The transport draws a new VMAC on a duplicate-VMAC NAK to
                // its Connect-Request (Annex AB.6.2.2), and only then.
                reseeded: error_code == ErrorCode::NODE_DUPLICATE_VMAC
                    && result_for == ScFunction::ConnectRequest,
            },
            ScDisconnectCause::DialTimeout { stage, .. } => Self::DialTimeout(stage),
            ScDisconnectCause::ConnectAcceptTimeout => Self::ConnectAcceptTimeout,
            ScDisconnectCause::UpgradeRefused { http_status, .. } => {
                Self::UpgradeRefused(http_status)
            }
            ScDisconnectCause::WebSocketClosed { close_status, .. } => {
                Self::WebSocketClosed(close_status)
            }
            ScDisconnectCause::MalformedResult | ScDisconnectCause::UnexpectedConnectReply => {
                Self::BadReply
            }
            ScDisconnectCause::Other(text) => Self::Other(text),
            other => Self::Other(format!("{other:?}")),
        }
    }
}

/// One certificate of a chain, for display only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CertSummary {
    /// Subject distinguished name, escaped.
    pub(crate) subject: String,
    /// Issuer distinguished name, escaped.
    pub(crate) issuer: String,
    /// Not-after, in Unix seconds.
    pub(crate) not_after_unix: i64,
    /// Not-after as a UTC date.
    pub(crate) not_after: String,
    /// The signature algorithm, by the transport's name for it.
    pub(crate) signature_algorithm: String,
    /// The DNS names and IP addresses it carries, bounded and escaped
    /// (#2909); `None` when the certificate could not be read.
    pub(crate) names: Option<CertNames>,
}

/// A failed client build, for the doctor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScFailure {
    /// Why.
    pub(crate) fault: Fault,
    /// The BACnet error code that names it (Annex AB.7.5), when one does.
    pub(crate) code: Option<ErrorCode>,
    /// The error's text, shown as is.
    pub(crate) detail: String,
    /// The certificates a refused hub presented, leaf first; untrusted.
    pub(crate) presented: Vec<CertSummary>,
}

impl ScFailure {
    /// Sort a failed build's error.
    pub(crate) fn from_error(error: &Error) -> Self {
        Self {
            fault: Fault::from_error(error),
            code: ScDisconnectCause::from_error(error).error_code(),
            detail: error.to_string(),
            presented: presented(error),
        }
    }

    /// The names the hub's certificate carries, to show beside the hint
    /// when the dial was refused because it names another host (#2909).
    /// `None` for any other failure, or when the certificate the hub sent
    /// first could not be read.
    pub(crate) fn mismatched_names(&self) -> Option<&CertNames> {
        let mismatch = matches!(
            self.fault,
            Fault::Tls(ScTlsFailure::PeerCertificate(
                ScCertificateRejection::NameMismatch
            ))
        );
        self.presented
            .first()
            .filter(|_| mismatch)
            .and_then(|leaf| leaf.names.as_ref())
    }
}

#[cfg(feature = "sc-tls")]
fn presented(error: &Error) -> Vec<CertSummary> {
    ScConnectError::from_error(error)
        .and_then(ScConnectError::untrusted_peer_info)
        .map(|info| summarize(info.certificates()))
        .unwrap_or_default()
}

#[cfg(not(feature = "sc-tls"))]
fn presented(_: &Error) -> Vec<CertSummary> {
    Vec::new()
}

/// Display summaries of a chain; a certificate the parser could not read
/// shows as such.
#[cfg(feature = "sc-tls")]
pub(crate) fn summarize(
    certificates: &[bacnet_transport::sc_tls::ScPeerCertificate],
) -> Vec<CertSummary> {
    certificates
        .iter()
        .map(|certificate| match certificate.metadata() {
            Some(meta) => CertSummary {
                subject: meta.subject().to_string(),
                issuer: meta.issuer().to_string(),
                not_after_unix: meta.not_after_unix(),
                not_after: crate::sc_check::date(meta.not_after_unix()),
                signature_algorithm: meta.signature_algorithm().to_string(),
                names: Some(CertNames::of(meta.subject_alt_names())),
            },
            None => CertSummary {
                subject: "(unparsed certificate)".into(),
                issuer: String::new(),
                not_after_unix: 0,
                not_after: String::new(),
                signature_algorithm: String::new(),
                names: None,
            },
        })
        .collect()
}
