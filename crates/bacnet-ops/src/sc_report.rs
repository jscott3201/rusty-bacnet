//! What a BACnet/SC TLS connection negotiated, as every front end shows it
//! (#2871): the command line, the terminal screen, the MCP server and the
//! Python wheel print and serialize these values, so a group, a suite or a
//! policy is spelled one way and a field has one name everywhere.
//!
//! Nothing here is a second name table. Every name is the transport's own
//! (`bacnet_transport::sc`): a group and a suite by their IANA names, a
//! certificate algorithm by its usual name, and a code point or an object
//! identifier only for a value the transport has no name for.
//!
//! The types build without `sc-tls`; only [`Client::sc_link`], which reads
//! a live connection, needs it to return anything.
//!
//! [`Client::sc_link`]: crate::Client::sc_link

use serde::Serialize;

use bacnet_transport::sc::{
    ScCertificateAlgorithms, ScHandshakeKind, ScKeyExchangeFailure, ScKeyExchangePolicy,
    ScLeafAuthenticationKind, ScTlsSession, ScTlsSide,
};

/// What a front end says beside a policy other than the default, or `None`
/// for `prefer-hybrid`. `classical-only` lowers protection;
/// `hybrid-required` is outside the TLS profile every BACnet/SC device must
/// support (Annex AB.7.4 as addendum cd to 135-2020 amends it).
pub const fn policy_note(policy: ScKeyExchangePolicy) -> Option<&'static str> {
    policy_note_after(policy, false)
}

/// [`policy_note`] for a policy in force, where `fips_fallback` says the
/// configuration asked for `prefer-hybrid` and the FIPS guard lowered it:
/// the note then names the configured policy and why it is not in force,
/// so `classical-only` is not read as somebody's choice.
pub const fn policy_note_after(
    policy: ScKeyExchangePolicy,
    fips_fallback: bool,
) -> Option<&'static str> {
    if fips_fallback {
        return Some(FIPS_FALLBACK_NOTE);
    }
    match policy {
        ScKeyExchangePolicy::ClassicalOnly => Some(
            "not the default: classical key exchange only, so a recorded session is not \
             protected against later decryption",
        ),
        ScKeyExchangePolicy::HybridRequired => Some(
            "not the default, and outside the standard's required profile: a peer without a \
             hybrid group is refused",
        ),
        _ => None,
    }
}

/// The note for a configured `prefer-hybrid` that the FIPS guard lowered.
pub const FIPS_FALLBACK_NOTE: &str = "configured prefer-hybrid, fell back: the TLS library's FIPS module cannot run ML-KEM on \
     this CPU, so key exchange is classical only and a recorded session is not protected \
     against later decryption";

/// What to tell a person after a key-exchange refusal.
///
/// It names the policy and says what to check. It never offers a lower
/// policy as the remedy: the apparent cause of a refusal travels
/// unauthenticated, so a station on the network path can produce it.
pub fn key_exchange_hint(failure: ScKeyExchangeFailure) -> String {
    let policy = failure.policy();
    let what = match failure {
        ScKeyExchangeFailure::NoCommonGroup { .. } => {
            "The peer's offer held no key-exchange group this end's policy allows."
        }
        ScKeyExchangeFailure::RefusedOffer { .. } => {
            "The handshake ended before the peer sent a certificate, which is what a peer \
             without a group of this policy does."
        }
        _ => "The handshake ended on a group outside this end's policy, and this end closed it.",
    };
    format!(
        "Key-exchange policy {policy}: {what} {FORGEABLE} Check which groups the peer supports, \
         in its documentation or its PICS. {NEVER_LOWER}"
    )
}

/// The half of the hint that says the cause may be forged.
const FORGEABLE: &str = "A station on the network path can cause the same failure, because this \
     part of the handshake is not authenticated.";

/// The half of the hint that keeps a failure from lowering the policy.
pub const NEVER_LOWER: &str = "A failed handshake is never by itself a reason to lower the policy.";

/// One certificate's two algorithms, by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScCertificateReport {
    /// The certificate's own key (`ECDSA P-256`).
    pub public_key: String,
    /// The algorithm its issuer signed it with (`ecdsa-with-SHA256`).
    pub signature: String,
}

impl ScCertificateReport {
    fn of(algorithms: &ScCertificateAlgorithms) -> Self {
        Self {
            public_key: algorithms.public_key.to_string(),
            signature: algorithms.signature.to_string(),
        }
    }

    /// `ECDSA P-256, signed with ecdsa-with-SHA256`.
    pub fn text(&self) -> String {
        format!("{}, signed with {}", self.public_key, self.signature)
    }
}

/// What one TLS connection negotiated, decoded. The field names are the
/// JSON names on every surface.
///
/// Only `leaf` describes authentication, and only the leaf: the path above
/// it is not judged. `presented` holds the other certificates the peer
/// sent, in the order sent, which the verifier may never have used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScTlsReport {
    /// `dialled` (this end was the TLS client) or `accepted`.
    pub side: &'static str,
    /// This end's policy at the handshake: `prefer-hybrid`,
    /// `classical-only` or `hybrid-required`.
    pub key_exchange_policy: &'static str,
    /// [`policy_note_after`] for that policy.
    pub key_exchange_policy_note: Option<&'static str>,
    /// Whether the policy is `classical-only` because the configuration
    /// asked for `prefer-hybrid` and the TLS library's FIPS module cannot
    /// run ML-KEM on this CPU ([`ScTlsSession::key_exchange_fips_fallback`]).
    /// When true, `key_exchange_policy_note` is [`FIPS_FALLBACK_NOTE`], so
    /// the policy does not read as a chosen `classical-only`.
    pub key_exchange_fips_fallback: bool,
    /// The group's IANA name (`X25519MLKEM768`); its code point when the
    /// transport has no name; `None` when the TLS library named no group.
    pub key_exchange_group: Option<String>,
    /// `hybrid`, `classical` or `unknown`.
    pub key_exchange_kind: &'static str,
    /// `TLS 1.3`.
    pub tls_version: Option<String>,
    /// The suite's IANA name (`TLS_AES_256_GCM_SHA384`).
    pub cipher_suite: Option<String>,
    /// `full`, `resumed` or `unknown`.
    pub handshake: &'static str,
    /// Whether a full handshake took a HelloRetryRequest; `None` when the
    /// TLS library does not say (a resumed handshake).
    pub hello_retry: Option<bool>,
    /// The certificate that authenticated the peer.
    pub leaf: ScCertificateReport,
    /// `leaf-post-quantum`, `leaf-classical` or `unknown`: the leaf's key
    /// and the signature on it, and nothing above the leaf.
    pub leaf_authentication: &'static str,
    /// The other certificates, as presented and not verified.
    pub presented: Vec<ScCertificateReport>,
    /// Certificates the peer sent beyond `presented`: counted, not decoded.
    pub presented_omitted: u16,
    /// Whether the peer's certificate named the host this end dialled
    /// (#2855): `matched`, `not-matched` (a hub dial with the hub name
    /// check off), `not-observed` (a resumed session, checked when it
    /// began) or `not-checked` (this end accepted the connection).
    pub peer_name: &'static str,
    /// `matched` when the peer's key matched one of the hub key pins, else
    /// `none-set` (#2855). With pins set, a key that matched none was
    /// refused.
    pub key_pin: &'static str,
    /// This end's peer chain limit when the connection was made (#2902):
    /// the most certificates the peer could present, its leaf included.
    /// Recorded with the session, so a configuration changed later does
    /// not change it.
    pub peer_chain_limit: usize,
    /// The signature scheme of the peer's CertificateVerify, the handshake
    /// signature made with its leaf's key (#2904), by its IANA name
    /// (`ecdsa_secp256r1_sha256`, `mldsa65`); its code point when the
    /// transport has no name; [`NOT_OBSERVED`] when the session saw no
    /// CertificateVerify (`ScTlsSession::peer_signature_scheme()` is `None`),
    /// which on the transport's own connections means a resumed session (the
    /// peer signed when the session began).
    pub peer_signature_scheme: String,
}

/// [`ScTlsReport::peer_signature_scheme`] when the session saw no
/// CertificateVerify: on the transport's own connections, a resumed
/// session.
pub const NOT_OBSERVED: &str = "not-observed";

impl ScTlsReport {
    /// Decode `session`.
    pub fn of(session: &ScTlsSession) -> Self {
        let policy = session.key_exchange_policy();
        Self {
            side: match session.side() {
                ScTlsSide::Dialled => "dialled",
                _ => "accepted",
            },
            key_exchange_policy: policy.as_str(),
            key_exchange_policy_note: policy_note_after(
                policy,
                session.key_exchange_fips_fallback(),
            ),
            key_exchange_fips_fallback: session.key_exchange_fips_fallback(),
            key_exchange_group: session.key_exchange().map(|group| group.to_string()),
            key_exchange_kind: session.key_exchange_kind().as_str(),
            tls_version: session.version().map(|version| version.to_string()),
            cipher_suite: session.cipher_suite().map(|suite| suite.to_string()),
            handshake: match session.handshake() {
                ScHandshakeKind::Full => "full",
                ScHandshakeKind::Resumed => "resumed",
                _ => "unknown",
            },
            hello_retry: session.hello_retry(),
            leaf: ScCertificateReport::of(session.leaf()),
            leaf_authentication: match session.leaf_authentication_kind() {
                ScLeafAuthenticationKind::LeafPostQuantum => "leaf-post-quantum",
                ScLeafAuthenticationKind::LeafClassical => "leaf-classical",
                _ => "unknown",
            },
            presented: session
                .presented()
                .iter()
                .map(ScCertificateReport::of)
                .collect(),
            presented_omitted: session.presented_omitted(),
            peer_name: session.peer_name().as_str(),
            key_pin: session.key_pin().as_str(),
            peer_chain_limit: session.peer_chain_limit().get(),
            peer_signature_scheme: session
                .peer_signature_scheme()
                .map_or_else(|| NOT_OBSERVED.to_owned(), |scheme| scheme.to_string()),
        }
    }

    /// `TLS 1.3 · TLS_AES_256_GCM_SHA384 · X25519MLKEM768 (hybrid)`.
    pub fn summary(&self) -> String {
        let or_unknown = |value: &Option<String>| value.clone().unwrap_or("unknown".into());
        format!(
            "{} · {} · {} ({})",
            or_unknown(&self.tls_version),
            or_unknown(&self.cipher_suite),
            self.key_exchange_group
                .as_deref()
                .unwrap_or("no group named"),
            self.key_exchange_kind
        )
    }

    /// `full handshake, after a HelloRetryRequest`, with the retry only
    /// when the TLS library says.
    pub fn handshake_text(&self) -> String {
        let retry = match self.hello_retry {
            Some(true) => ", after a HelloRetryRequest",
            Some(false) => ", no HelloRetryRequest",
            None => "",
        };
        match self.handshake {
            "unknown" => "handshake kind unknown".into(),
            kind => format!("{kind} handshake{retry}"),
        }
    }

    /// The policy, with its note when it is not the default.
    pub fn policy_text(&self) -> String {
        match self.key_exchange_policy_note {
            Some(note) => format!("{} [!] {note}", self.key_exchange_policy),
            None => self.key_exchange_policy.to_string(),
        }
    }

    /// The leaf line, labelled as the leaf alone.
    pub fn leaf_text(&self) -> String {
        format!(
            "{} (leaf only; the path above it is not judged)",
            self.leaf.text()
        )
    }

    /// What the dial learned of the peer's identity (#2855): whether its
    /// certificate named the dialled host, and whether its key matched a
    /// hub key pin. `None` on the accepting side, which checks no name.
    pub fn identity_text(&self) -> Option<String> {
        let name = match self.peer_name {
            "matched" => "the certificate names the dialled host",
            "not-matched" => {
                "[!] the certificate does not name the dialled host: accepted with the hub name \
                 check off"
            }
            "not-observed" => "resumed session, checked when it began",
            _ => return None,
        };
        let pin = match (self.key_pin, self.peer_name) {
            ("matched", _) => "; the key matched a hub key pin",
            (_, "not-matched") => "; no key pin set",
            _ => "",
        };
        Some(format!("{name}{pin}"))
    }

    /// The peer chain limit the connection was made under (#2902):
    /// `4 certificates at most from the peer, the limit at connection time`.
    /// At most 67 characters, so the line fits an 80-column terminal beside
    /// its label.
    pub fn chain_limit_text(&self) -> String {
        let plural = if self.peer_chain_limit == 1 { "" } else { "s" };
        format!(
            "{} certificate{plural} at most from the peer, the limit at connection time",
            self.peer_chain_limit
        )
    }

    /// The scheme the peer signed the handshake with (#2904), or that this
    /// connection carried no CertificateVerify ([`NOT_OBSERVED`]), which on
    /// the transport's own connections means a resumed session.
    pub fn signature_text(&self) -> String {
        match self.peer_signature_scheme.as_str() {
            NOT_OBSERVED => "not observed: resumed session, signed when it began".into(),
            scheme => format!("{scheme}, the peer's handshake signature"),
        }
    }

    /// The report as labelled lines, for a terminal: `(label, text)`.
    pub fn lines(&self) -> Vec<(&'static str, String)> {
        let mut lines = vec![
            ("TLS", self.summary()),
            ("Handshake", self.handshake_text()),
            ("Policy", self.policy_text()),
            ("Chain", self.chain_limit_text()),
        ];
        if let Some(identity) = self.identity_text() {
            lines.push(("Identity", identity));
        }
        lines.push(("Signature", self.signature_text()));
        lines.push(("Leaf", self.leaf_text()));
        for (index, certificate) in self.presented.iter().enumerate() {
            lines.push((
                "Presented",
                format!(
                    "{} {} (as presented, not verified)",
                    index + 1,
                    certificate.text()
                ),
            ));
        }
        if self.presented_omitted > 0 {
            lines.push((
                "Presented",
                format!("{} more, not decoded", self.presented_omitted),
            ));
        }
        lines
    }
}

/// A node's hub connection: its state and what TLS negotiated on it.
///
/// The state and the session are read one after the other, not as one
/// snapshot: across a reconnect a report can say `connected` beside the
/// session of the connection just before or after. `tls` is `None`
/// whenever the state read was not connected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScLinkReport {
    /// Whether the hub connection is up.
    pub connected: bool,
    /// `primary` or `failover`: the hub in use, or being dialled.
    pub hub: Option<&'static str>,
    /// The policy the connection was made under; `None` when not connected.
    pub key_exchange_policy: Option<&'static str>,
    /// [`policy_note_after`] for that policy.
    pub key_exchange_policy_note: Option<&'static str>,
    /// What the connection negotiated; `None` when not connected.
    pub tls: Option<ScTlsReport>,
}

/// One peer's session: a client registered at a hub, or a peer a direct
/// connection listener accepted (#2889).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScPeerSessionReport {
    /// The peer's VMAC, `02:00:00:00:00:1a`.
    pub vmac: String,
    /// The peer's device UUID, as 32 hex digits.
    pub device_uuid: String,
    /// The remote TCP endpoint, which may be a proxy.
    pub peer_address: String,
    /// What the peer's handshake negotiated.
    pub tls: ScTlsReport,
}

/// The sessions of a hub's registered clients or a direct listener's
/// accepted peers, ordered by VMAC. Each keeps one per peer, so the list
/// is bounded by its peer limit.
pub fn peer_sessions<'a>(
    sessions: impl IntoIterator<
        Item = (
            &'a [u8; 6],
            &'a [u8; 16],
            std::net::SocketAddr,
            &'a ScTlsSession,
        ),
    >,
) -> Vec<ScPeerSessionReport> {
    let mut all: Vec<_> = sessions.into_iter().collect();
    all.sort_by_key(|(vmac, ..)| **vmac);
    all.into_iter()
        .map(|(vmac, uuid, peer_address, tls)| ScPeerSessionReport {
            vmac: crate::octets::hex_sep(vmac, ":"),
            device_uuid: crate::octets::hex(uuid),
            peer_address: peer_address.to_string(),
            tls: ScTlsReport::of(tls),
        })
        .collect()
}

/// A key-exchange refusal as data: the typed cause by name, the policy
/// that decided it, the transport's own sentence, and the hint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScKeyExchangeFailureReport {
    /// `no-common-group` (the accepting side found no group it allows in
    /// the offer), `refused-offer` (the dialling side's offer was ended by
    /// an alert before any certificate; inferred, and forgeable) or
    /// `outside-policy` (the handshake ended on a group outside the policy).
    pub kind: &'static str,
    /// This end's policy.
    pub policy: &'static str,
    /// For `outside-policy`: the group the handshake settled on, when named.
    pub negotiated: Option<String>,
    /// The transport's sentence for the cause.
    pub detail: String,
    /// [`key_exchange_hint`]: what to check; never a lower policy.
    pub hint: String,
}

impl ScKeyExchangeFailureReport {
    /// Decode `failure`.
    pub fn of(failure: ScKeyExchangeFailure) -> Self {
        let (kind, negotiated) = match failure {
            ScKeyExchangeFailure::NoCommonGroup { .. } => ("no-common-group", None),
            ScKeyExchangeFailure::RefusedOffer { .. } => ("refused-offer", None),
            ScKeyExchangeFailure::OutsidePolicy { negotiated, .. } => {
                ("outside-policy", negotiated.map(|group| group.to_string()))
            }
            _ => ("other", None),
        };
        Self {
            kind,
            policy: failure.policy().as_str(),
            negotiated,
            detail: failure.to_string(),
            hint: key_exchange_hint(failure),
        }
    }
}

impl<T: bacnet_transport::port::TransportPort + 'static> crate::Client<T> {
    /// This client's BACnet/SC hub connection and what TLS negotiated on
    /// it. `None` when the client is not a BACnet/SC client, and in a build
    /// without `sc-tls`.
    pub fn sc_link(&self) -> Option<ScLinkReport> {
        #[cfg(feature = "sc-tls")]
        {
            use bacnet_transport::any::AnyTransport;
            use bacnet_transport::sc::{ScActiveHub, ScConnectionState, ScTransport};
            use bacnet_transport::sc_tls::TlsWebSocket;
            use std::any::Any;

            let port = self.low_level().transport() as &dyn Any;
            let sc: &ScTransport<TlsWebSocket> = match port.downcast_ref::<AnyTransport>() {
                Some(AnyTransport::Sc(sc)) => sc,
                Some(_) => return None,
                None => port.downcast_ref()?,
            };
            let status = sc.connection_status();
            let connected = status.state == ScConnectionState::Connected;
            let tls = sc
                .tls_session()
                .filter(|_| connected)
                .map(|session| ScTlsReport::of(&session));
            let fallback = tls
                .as_ref()
                .is_some_and(|tls| tls.key_exchange_fips_fallback);
            Some(ScLinkReport {
                connected,
                hub: status.active_hub.map(|hub| match hub {
                    ScActiveHub::Primary => "primary",
                    ScActiveHub::Failover => "failover",
                }),
                key_exchange_policy: status.key_exchange_policy.map(|policy| policy.as_str()),
                key_exchange_policy_note: status
                    .key_exchange_policy
                    .and_then(|policy| policy_note_after(policy, fallback)),
                tls,
            })
        }
        #[cfg(not(feature = "sc-tls"))]
        None
    }
}

#[cfg(test)]
#[path = "sc_report_tests.rs"]
mod tests;
