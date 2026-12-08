//! The connection doctor (#967): which phase of a hub dial failed, and what
//! to try, as a pure function of the typed failure.
//!
//! A hub dial goes through six phases in order: the `wss` URL (Annex AB.7.2),
//! the host lookup, the TCP connection, mutual TLS 1.3 (Annex AB.7.4), the
//! WebSocket upgrade with the hub subprotocol (Annex AB.7.1), and the
//! Connect-Request and Connect-Accept exchange (Annex AB.6.2). Annex AB.7.5.1
//! sorts dial errors into the same groups. Every hint comes from a typed
//! error kind, TLS reason or NAK code; nothing here reads an error's text.
//!
//! The TUI's SC screen and `sc-check --connect` both read it, so it builds
//! with either the `tui` or the `sc-tls` feature (#2889).

use std::time::Duration;

use bacnet_transport::sc::{
    ScCertificateRejection, ScDialStage, ScPeerChainLimit, ScTlsAlert, ScTlsFailure,
    ScWebSocketErrorKind,
};
use bacnet_types::enums::ErrorCode;

mod fault;
mod names;

// The TUI shows the chains; `sc-check --connect` reads them off a failure.
#[cfg(feature = "tui")]
pub(crate) use fault::CertSummary;
#[cfg(all(feature = "sc-tls", feature = "tui"))]
pub(crate) use fault::summarize;
pub(crate) use fault::{Fault, ScFailure};
#[cfg(all(test, feature = "tui"))]
pub(crate) use names::CertNames;

/// One phase of a hub dial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Parse the `wss` URL.
    Url,
    /// Resolve the host name.
    Dns,
    /// Open the TCP connection.
    Tcp,
    /// Mutual TLS.
    Tls,
    /// The WebSocket upgrade with the hub subprotocol.
    WebSocket,
    /// Connect-Request and Connect-Accept.
    Connect,
}

/// The phases, in the order a dial goes through them.
pub(crate) const PHASES: [Phase; 6] = [
    Phase::Url,
    Phase::Dns,
    Phase::Tcp,
    Phase::Tls,
    Phase::WebSocket,
    Phase::Connect,
];

impl Phase {
    /// Its name in the timeline.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Url => "URL",
            Self::Dns => "DNS",
            Self::Tcp => "TCP",
            Self::Tls => "TLS",
            Self::WebSocket => "WebSocket",
            Self::Connect => "Connect",
        }
    }

    /// What it checks.
    pub(crate) fn what(self) -> &'static str {
        match self {
            Self::Url => "wss scheme and hub host (AB.7.2)",
            Self::Dns => "host name to addresses",
            Self::Tcp => "TCP connection to the hub port",
            Self::Tls => "mutual TLS 1.3, certificates both ways (AB.7.4)",
            Self::WebSocket => "HTTP upgrade with the hub subprotocol (AB.7.1)",
            Self::Connect => "Connect-Request answered by Connect-Accept (AB.6.2)",
        }
    }
}

/// How far a dial got through one phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    /// Done.
    Passed,
    /// Where it failed.
    Failed,
    /// Never started.
    NotReached,
    /// The failure does not say.
    Unknown,
}

/// A failure, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Diagnosis {
    /// The failing phase, when the failure says which.
    pub(crate) failed: Option<Phase>,
    /// Each phase's mark, in [`PHASES`] order.
    pub(crate) marks: [Mark; 6],
    /// What failed, in a few words.
    pub(crate) summary: String,
    /// What to try.
    pub(crate) hint: String,
}

/// Every phase passed: the marks of a connected link.
pub(crate) const CONNECTED: [Mark; 6] = [Mark::Passed; 6];

/// A peer certificate this close to its validity window more likely means
/// a clock is off than that the certificate is wrong.
pub(crate) const SKEW_WINDOW: Duration = Duration::from_secs(24 * 3_600);

/// Read a failure.
pub(crate) fn diagnose(fault: &Fault) -> Diagnosis {
    let (failed, summary, hint) = read(fault);
    let marks = match failed {
        Some(phase) => {
            let at = PHASES.iter().position(|p| *p == phase).unwrap_or(0);
            std::array::from_fn(|i| match i.cmp(&at) {
                std::cmp::Ordering::Less => Mark::Passed,
                std::cmp::Ordering::Equal => Mark::Failed,
                std::cmp::Ordering::Greater => Mark::NotReached,
            })
        }
        None => [Mark::Unknown; 6],
    };
    Diagnosis {
        failed,
        marks,
        summary,
        hint,
    }
}

fn read(fault: &Fault) -> (Option<Phase>, String, String) {
    use ScWebSocketErrorKind as K;
    let (phase, summary, hint): (Phase, &str, String) = match fault {
        Fault::Tls(failure) => {
            let (summary, hint) = tls(*failure);
            return (Some(Phase::Tls), summary, hint);
        }
        Fault::WebSocket(K::InvalidUrl | K::MissingHubHost) => (
            Phase::Url,
            "the hub URL is not valid",
            "Write it as wss://host[:port][/path], with the hub's host name or address.".into(),
        ),
        Fault::WebSocket(K::UnsupportedScheme) => (
            Phase::Url,
            "the hub URL is not wss",
            "BACnet/SC dials only wss:// URLs; ws:// and https:// are refused before any dial."
                .into(),
        ),
        Fault::WebSocket(K::HostLookup) => (
            Phase::Dns,
            "the hub host name did not resolve",
            "Check the host name's spelling and this computer's DNS; an IP address in the URL \
             skips the lookup."
                .into(),
        ),
        Fault::WebSocket(K::TcpDial) => (
            Phase::Tcp,
            "the TCP dial to the hub failed",
            "Check the port, that the hub is running, and that no firewall blocks it.".into(),
        ),
        Fault::WebSocket(K::TcpRefused) => (
            Phase::Tcp,
            "the hub host refused the TCP connection",
            "The host answered, but nothing listens on that port: check the port in the URL \
             and that the hub is running. A firewall that rejects connections does this too."
                .into(),
        ),
        Fault::WebSocket(K::AddressUnreachable) => (
            Phase::Tcp,
            "no route to the hub's address",
            "This computer found no route to that address: the host or its network is \
             unreachable. Check the address, this computer's network link, and any VPN or \
             gateway the hub sits behind."
                .into(),
        ),
        Fault::WebSocket(K::TlsHandshake) => (
            Phase::Tls,
            "the TLS handshake failed",
            HANDSHAKE_HINT.into(),
        ),
        Fault::WebSocket(K::WebSocketHandshake) => (
            Phase::WebSocket,
            "the WebSocket upgrade failed",
            "TLS worked, but the HTTP upgrade did not. A proxy or load balancer in the path \
             may drop WebSocket upgrades; let it pass them through, or dial the hub directly. \
             Check the URL path too."
                .into(),
        ),
        Fault::WebSocket(K::WebSocketHeader) => (
            Phase::WebSocket,
            "the upgrade answer had a bad WebSocket header",
            "The server answered 101, but its Upgrade, Connection or Sec-WebSocket-Accept \
             header was missing or wrong; the detail names which. A proxy that does not pass \
             WebSocket upgrades through does this: let it pass them, or dial the hub directly."
                .into(),
        ),
        Fault::WebSocket(K::UpgradeResponseSyntax) => (
            Phase::WebSocket,
            "the upgrade answer was not valid HTTP",
            "The answer to the upgrade could not be read as an HTTP response. The port may \
             serve something other than a web server; check the port in the URL."
                .into(),
        ),
        Fault::WebSocket(K::UpgradeResponseValue) => (
            Phase::WebSocket,
            "the upgrade answer's HTTP version or status was unusable",
            "The answer to the upgrade named an HTTP version or a status code this node \
             cannot accept: a version below 1.1, or a status outside 100 to 999. An old \
             proxy in the path, or a server that is not a WebSocket server, does this; check \
             the port in the URL."
                .into(),
        ),
        Fault::UpgradeRefused(status) => {
            return (
                Some(Phase::WebSocket),
                format!("the WebSocket upgrade was refused with HTTP {status}"),
                format!(
                    "TLS worked, but the server answered the upgrade with HTTP {status} \
                     instead of switching protocols. That is usually a proxy or load \
                     balancer in the path: {}",
                    upgrade_status_hint(*status)
                ),
            );
        }
        Fault::DialTimeout(Some(stage)) => {
            let (phase, hint) = stalled(*stage);
            return (
                Some(phase),
                format!("the dial stalled in the {stage}"),
                hint.into(),
            );
        }
        Fault::ConnectAcceptTimeout => (
            Phase::Connect,
            "the hub never answered the Connect-Request",
            "The WebSocket opened, but no Connect-Accept came within the connect timeout. \
             The server may not be a BACnet/SC hub, or the hub is stalled; check its log."
                .into(),
        ),
        Fault::WebSocket(K::HubSubprotocol | K::DirectSubprotocol) => (
            Phase::WebSocket,
            "the hub subprotocol was not accepted",
            "The server upgraded with another subprotocol in its Sec-WebSocket-Protocol \
             header. Is the URL a hub's, not a direct-connect port or another web service?"
                .into(),
        ),
        Fault::WebSocket(K::HubSubprotocolMissing | K::DirectSubprotocolMissing) => (
            Phase::WebSocket,
            "the upgrade named no subprotocol",
            "The server upgraded without a Sec-WebSocket-Protocol header. A proxy that strips \
             that header does this, as does a WebSocket service that is not a BACnet/SC hub."
                .into(),
        ),
        Fault::WebSocket(K::StreamEnded) => (
            Phase::Connect,
            "the connection dropped without a WebSocket close",
            "The connection to the hub was lost with no close frame: the hub stopped, or \
             something on the path (NAT, firewall, proxy) cut it. Check the hub's log and the \
             path's idle timers."
                .into(),
        ),
        Fault::WebSocketClosed(status) => {
            return (
                Some(Phase::Connect),
                format!("the hub closed the WebSocket with status {status}"),
                closed_hint(*status).into(),
            );
        }
        Fault::WebSocket(_) | Fault::PeerClose | Fault::BadReply => (
            Phase::Connect,
            "the hub ended the exchange",
            "The WebSocket opened but the hub closed it or answered the Connect-Request with \
             something other than Connect-Accept. Check the hub's log; it may be refusing \
             this node."
                .into(),
        ),
        Fault::Nak { code, reseeded, .. } if *code == ErrorCode::NODE_DUPLICATE_VMAC => (
            Phase::Connect,
            "duplicate VMAC",
            if *reseeded {
                "Another node on this hub already uses this VMAC. The connector drew a new \
                 random VMAC for its next attempt (AB.6.2.2); if this keeps happening, give \
                 this profile a VMAC no other node uses."
                    .into()
            } else {
                "Another node on this hub already uses this VMAC; give this profile a VMAC \
                 no other node uses."
                    .into()
            },
        ),
        Fault::Nak { class, code, .. } => {
            return (
                Some(Phase::Connect),
                "the hub refused the Connect-Request".into(),
                format!(
                    "The hub answered with a NAK ({class:?}, {code:?}); its log says why. \
                     Check that the URL is a hub's and that this node is admitted."
                ),
            );
        }
        Fault::HeartbeatTimeout => (
            Phase::Connect,
            "the hub went silent",
            "Nothing came from the hub within the heartbeat timeout (AB.6.3). The path may \
             drop idle connections; check NAT and firewall idle timers."
                .into(),
        ),
        Fault::LocalClose => {
            return (
                None,
                "closed by this node".into(),
                "The connection was closed here, by a stop or a disconnect.".into(),
            );
        }
        Fault::DialTimeout(None) => {
            return (
                None,
                "the dial got no answer in time".into(),
                "The TCP, TLS or WebSocket step of the dial did not finish within the \
                 connect timeout; the dialler did not say which. Something on the path may \
                 have accepted the connection and then gone quiet."
                    .into(),
            );
        }
        Fault::Other(text) => {
            return (
                None,
                "failed outside the hub dial".into(),
                format!("This failed before or outside the phases below: {text}"),
            );
        }
    };
    (Some(phase), summary.into(), hint)
}

/// The phase and advice for a dial that ran out of time in `stage`.
fn stalled(stage: ScDialStage) -> (Phase, &'static str) {
    match stage {
        ScDialStage::HostLookup => (
            Phase::Dns,
            "The host name lookup did not finish within the connect timeout. Check this \
             computer's DNS servers. An IP address in the URL skips the lookup, but the \
             hub's certificate must then list that IP as a subject alternative name.",
        ),
        ScDialStage::TcpConnect => (
            Phase::Tcp,
            "Nothing answered the TCP connection: a firewall may be dropping the packets \
             silently, or the address is not reachable from here.",
        ),
        ScDialStage::Tls => (
            Phase::Tls,
            "TCP connected, but the TLS handshake never finished. The port may serve \
             something other than TLS, or a middlebox is holding the connection.",
        ),
        ScDialStage::WebSocketUpgrade => (
            Phase::WebSocket,
            "TLS worked, but the HTTP upgrade got no answer: a proxy or load balancer \
             may be holding it. Let it pass WebSocket upgrades, or dial the hub directly.",
        ),
        _ => (
            Phase::Connect,
            "The dial ran out of time in a step this screen has no hint for.",
        ),
    }
}

/// What a hub's WebSocket close status most likely means.
fn closed_hint(status: u16) -> &'static str {
    match status {
        1001 => "The hub is going away, as when it restarts or shuts down.",
        1008 => "The hub closed it for breaking its policy; its log says which.",
        1009 => "The hub got a message larger than it takes.",
        _ => "The hub closed the WebSocket on purpose; its log says why.",
    }
}

/// What a proxy's answer to the upgrade most likely means.
fn upgrade_status_hint(status: u16) -> &'static str {
    match status {
        401 | 407 => "it wants credentials this node does not send.",
        403 => "it refused this client; check its access rules.",
        404 => "check the URL path; the hub may serve another path.",
        502..=504 => "it could not reach the hub behind it, or the hub did not answer it.",
        _ => "let it pass WebSocket upgrades, or dial the hub directly.",
    }
}

/// Advice for a TLS failure with no narrower reason.
const HANDSHAKE_HINT: &str = "Check that the URL's port serves TLS (not plain HTTP) and that \
     both sides use TLS 1.3.";

/// Days, hours or minutes, for a skew or an expiry.
fn span(by: Duration) -> String {
    let secs = by.as_secs();
    match secs {
        0..=3_599 => format!("{} min", secs / 60),
        3_600..=86_399 => format!("{} h", secs / 3_600),
        _ => format!("{} days", secs / 86_400),
    }
}

/// The summary and hint for a TLS failure.
pub(crate) fn tls(failure: ScTlsFailure) -> (String, String) {
    use ScCertificateRejection as R;
    let (summary, hint): (String, String) = match failure {
        ScTlsFailure::PeerCertificate(R::UnknownIssuer) => (
            "hub certificate from an untrusted CA".into(),
            "The hub's certificate was not signed by a CA in this profile's CA file. Point \
             the profile at this site's CA, or have the hub serve a certificate from it."
                .into(),
        ),
        ScTlsFailure::PeerCertificate(R::Expired { by }) => match by {
            Some(by) if by <= SKEW_WINDOW => (
                format!("hub certificate expired {} ago", span(by)),
                "It expired so recently that a clock may be off: check this computer's clock \
                 and the hub's (NTP) before renewing anything."
                    .into(),
            ),
            _ => (
                by.map_or("hub certificate expired".into(), |by| {
                    format!("hub certificate expired {} ago", span(by))
                }),
                "The hub's certificate is past its not-after date: its owner needs to renew \
                 it, or this computer's clock is far ahead."
                    .into(),
            ),
        },
        ScTlsFailure::PeerCertificate(R::NotYetValid { by }) => match by {
            Some(by) if by <= SKEW_WINDOW => (
                format!("hub certificate valid only in {}", span(by)),
                "The certificate starts within a day: often clock skew. Check this \
                 computer's clock and NTP."
                    .into(),
            ),
            _ => (
                by.map_or("hub certificate not valid yet".into(), |by| {
                    format!("hub certificate valid only in {}", span(by))
                }),
                "The hub's certificate is dated in the future. Check this computer's clock; \
                 if it is right, the certificate was issued with the wrong start date."
                    .into(),
            ),
        },
        ScTlsFailure::PeerCertificate(R::BadSignature) => (
            "hub certificate signature does not verify".into(),
            "Key mismatch: the hub's certificate names this site's CA but was not signed by \
             that CA's key. The CA may have been re-keyed, or the certificate signed by \
             another CA with the same name."
                .into(),
        ),
        ScTlsFailure::PeerCertificate(R::UnsupportedSignatureAlgorithm) => (
            "hub certificate uses an unsupported signature".into(),
            "This node cannot check the signature algorithm of the hub's certificate (the \
             one it sent is below). Have it reissued with a common algorithm such as ECDSA \
             P-256 with SHA-256, RSA with SHA-256, or Ed25519."
                .into(),
        ),
        // The library checks the name last, so every other check passed
        // (#2855): the certificate is trusted, in date and for server use.
        ScTlsFailure::PeerCertificate(R::NameMismatch) => (
            "hub certificate is for another host".into(),
            "The hub's certificate passed every other check (trusted, in date, for server \
             use) but does not name the host in the URL; the names it carries are listed \
             below. Dial a name it carries, or have it reissued for this one. Where site \
             policy allows, turn the check off (--sc-hub-name-check off, or hub_name_check \
             = \"off\" in the profile's [sc] table) and pin the hub's key: take the pin from \
             the hub's certificate file with bacnet sc-check --sc-cert FILE (spki_sha256), \
             never from a refused dial. This check goes past the Annex AB.7.4 default and is \
             on by default (docs/sc-check.md, Hub name verification)."
                .into(),
        ),
        // The hub passed every other check, and its key matched no pin
        // (#2855). With the name check off, its name was not one of them.
        ScTlsFailure::PeerCertificate(R::KeyNotPinned { presented }) => (
            "hub key matches no pin".into(),
            format!(
                "The hub's certificate passed every other check, but its key ({presented}) \
                 matches none of this node's hub key pins. If the hub's certificate was \
                 renewed with a new key, take its pin from the certificate file with bacnet \
                 sc-check --sc-cert FILE (spki_sha256) and add it (--sc-hub-key-pin, or \
                 hub_key_pins in the profile's [sc] table). Do not pin the key shown here \
                 unless the hub's owner confirms it out of band: anyone can present a key."
            ),
        ),
        ScTlsFailure::PeerCertificate(R::WrongPurpose) => (
            "hub certificate not for server use".into(),
            "The hub's certificate lacks the TLS server-authentication extended key usage.".into(),
        ),
        ScTlsFailure::PeerCertificate(R::Revoked) => (
            "hub certificate revoked".into(),
            "The hub's certificate is revoked; its owner needs a new one.".into(),
        ),
        // Refused on the count alone (#2891): nothing was checked yet.
        ScTlsFailure::PeerCertificate(R::TooManyCertificates { presented, limit }) => (
            format!("hub sent {presented} certificates, more than this node's limit of {limit}"),
            format!(
                "The hub presented {presented} certificates, its own included; this node \
                 accepts at most {limit} and refused the chain before checking any of it. \
                 Have the hub send only its certificate and the CAs between it and the site \
                 CA, or raise this node's peer chain limit: --sc-peer-chain-limit, or \
                 peer_chain_limit in the profile's [sc] table, 1 to 16 (default {}).",
                ScPeerChainLimit::DEFAULT
            ),
        ),
        ScTlsFailure::PeerCertificate(_) => (
            "hub certificate refused".into(),
            "The hub's certificate could not be accepted; the chain below shows what it sent."
                .into(),
        ),
        ScTlsFailure::AlertReceived(alert) => return refused_by_hub(alert),
        // This end's key-exchange policy decided it (#2871). The hint is
        // the shared one: what to check, and never a lower policy.
        ScTlsFailure::KeyExchange(failure) => (
            format!("key exchange refused under policy {}", failure.policy()),
            bacnet_ops::sc_report::key_exchange_hint(failure),
        ),
        // This end's authentication policy decided it (#2872). The shared
        // hint names both policies and the one remedy.
        ScTlsFailure::Authentication(failure) => (
            format!("authentication refused under policy {}", failure.policy()),
            bacnet_ops::sc_report::authentication_hint(failure),
        ),
        // The TLS library's own bound on one handshake message (#2872):
        // in practice the hub's Certificate message.
        ScTlsFailure::HandshakeMessageTooLarge => (
            "hub sent a handshake message too large to take".into(),
            "The hub's certificate chain is longer than the TLS library takes in one message \
             (64 KiB less one byte), which large ML-DSA certificates reach: about 7.5 KB \
             each at ML-DSA-87. Have the hub present four certificates or fewer (its own and \
             the CAs between it and the site CA, without the root), or issue ML-DSA-65 \
             certificates, which are smaller. No setting on this node raises the bound."
                .into(),
        ),
        ScTlsFailure::PeerIncompatible => (
            "no TLS version in common".into(),
            "BACnet/SC needs TLS 1.3 (AB.7.4); the hub may offer only TLS 1.2.".into(),
        ),
        // No narrower reason: the same advice as a TLS failure with none.
        _ => ("the TLS handshake failed".into(), HANDSHAKE_HINT.into()),
    };
    (summary, hint)
}

/// The hub's alert, read as its refusal of this node.
fn refused_by_hub(alert: ScTlsAlert) -> (String, String) {
    let (summary, hint) = match alert {
        ScTlsAlert::UnknownCa => (
            "hub does not trust this node's CA",
            "The hub refused this node's certificate: no CA it trusts signed it. Install this \
             node's CA on the hub, or get a certificate from the site CA.",
        ),
        ScTlsAlert::CertificateExpired => (
            "hub refused this node's certificate dates",
            "The hub found this node's certificate expired or not yet valid by its own clock. \
             Check the certificate's dates, then both clocks (NTP) if they look right.",
        ),
        ScTlsAlert::UnsupportedCertificate => (
            "hub refused this node's certificate type",
            "Often: this node's certificate lacks the TLS client-authentication extended \
             key usage. Some hubs also send this for a key type they do not support.",
        ),
        ScTlsAlert::DecryptError => (
            "hub could not verify this node's signature",
            "Often a key mismatch on our side: this node's certificate was not signed by \
             the key of the CA it names, or the private key is not the certificate's.",
        ),
        ScTlsAlert::CertificateRequired => (
            "hub wants a client certificate",
            "The hub requires a client certificate and got none. A node sends none when its \
             key signs with no scheme the hub takes: a hub with only the standard's required \
             profile (ECDSA on P-256) does this to a node with a P-384, RSA or ML-DSA \
             certificate, and a hub that requires ML-DSA certificates (its authentication \
             policy is ml-dsa-required) does it to a node with a classical one. Then the \
             remedy is a certificate for this node of an algorithm the hub verifies, from a \
             CA the hub trusts.",
        ),
        ScTlsAlert::CertificateRevoked => (
            "this node's certificate is revoked",
            "The hub refused this node's certificate as revoked; get a new one.",
        ),
        // A hub's refusal of this node's chain on its count (#2891) arrives
        // as this alert too, with no count and no limit.
        ScTlsAlert::BadCertificate => (
            "hub refused this node's certificate",
            "The hub found this node's certificate unacceptable: it may not trust it, or the \
             chain this node presents (its certificate file) may be longer than the hub's \
             limit, 4 certificates by default. Check it with `bacnet sc-check`, which warns \
             past 4.",
        ),
        ScTlsAlert::ProtocolVersion => (
            "no TLS version in common",
            "BACnet/SC needs TLS 1.3 (AB.7.4); the hub refused the version offered.",
        ),
        _ => (
            "hub ended the TLS handshake",
            "The hub sent a TLS alert this screen has no hint for; see the detail.",
        ),
    };
    (summary.into(), hint.into())
}

#[cfg(test)]
mod tests;
