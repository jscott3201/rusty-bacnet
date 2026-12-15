//! The direct listener's TLS accept stage, with the checks its key-exchange
//! policy adds (#2871). It accepts as a hub does (#2887): under
//! `prefer-hybrid` the listener reads the ClientHello first and ends on a
//! hybrid whenever the dialling node offers one, wherever it lists it (see
//! [`server_accept`](super::server_accept)). The connect deadline and the
//! caller's accept slot cover the whole stage, the ClientHello read
//! included.

use std::net::SocketAddr;
use std::sync::Arc;

use tokio::net::TcpStream;
use tokio::time::Instant;
use tracing::{debug, warn};

use super::{ScNodeTlsConfig, key_exchange, tls_failure};
use crate::sc::ScKeyExchangeFailure;
use crate::sc::direct_membership::DirectSession;
use crate::sc::failed_requests::RequestFailure;
use crate::warn_throttle::WarnThrottle;

/// Run the TLS handshake on `tcp` before `deadline`: the stream and the
/// report of its session. `None` means the connection is over and the
/// reason is logged: the handshake failed or ran out of time, or it settled
/// on a group outside the listener's policy, or the peer left no verified
/// leaf certificate to name it by.
pub(super) async fn accept(
    tls: &ScNodeTlsConfig,
    tcp: TcpStream,
    (peer_addr, deadline): (SocketAddr, Instant),
    warning: &WarnThrottle,
    failed: &(dyn Fn(RequestFailure) + Sync),
) -> Option<(tokio_rustls::server::TlsStream<TcpStream>, DirectSession)> {
    let policy = tls.key_exchange().policy;
    let authentication = tls.authentication_policy();
    let server = tls.server();
    let accepted = super::boxed(|| tokio::time::timeout_at(deadline, server.accept(tcp))).await;
    let (stream, signature_scheme) = match accepted {
        Ok(Ok(accepted)) => accepted,
        Ok(Err((e, tcp))) => {
            if tls_failure::no_common_group(&e) {
                let failure = ScKeyExchangeFailure::NoCommonGroup { policy };
                crate::warn_throttled!(
                    warning,
                    "direct listener refused the TLS handshake from {peer_addr}: {failure}"
                );
                failed(RequestFailure::TLS_KEY_EXCHANGE);
            } else if let Some(failure) = super::authentication::refusal_of(
                &e,
                authentication,
                crate::sc::ScTlsSide::Accepted,
            ) {
                // A refusal the authentication policy made (#2872), or a
                // client that offered no scheme this node's key signs with.
                crate::warn_throttled!(
                    warning,
                    "direct listener refused the TLS handshake from {peer_addr}: {failure}"
                );
                failed(RequestFailure::TLS_AUTHENTICATION);
            } else if let Some(refusal) = super::chain_limit::refusal(&e) {
                // Over the peer chain limit (#2891), before any check.
                crate::warn_throttled!(
                    warning,
                    "direct listener refused the TLS handshake from {peer_addr}: {refusal}"
                );
                failed(RequestFailure::TLS_PEER_CHAIN);
            } else {
                // The library's text can hold the client's certificate names (#2909).
                crate::warn_throttled!(
                    warning,
                    "direct TLS handshake failed for {peer_addr}: {}",
                    crate::peer_text::bounded(&e, tls_failure::LIBRARY_CHARS)
                );
                failed(RequestFailure::tls(tls_failure::accepted_code(&e)));
            }
            // The socket comes back after every failure (see
            // `ServerAcceptor::accept`), so each refusal closes here.
            if let Some(tcp) = tcp {
                crate::tls_reject::close_after_alert(tcp, deadline).await;
            }
            return None;
        }
        Err(_) => {
            debug!("direct TLS handshake timed out for {peer_addr}");
            failed(RequestFailure::TLS_TIMEOUT);
            return None;
        }
    };
    // The check behind the library's negotiation.
    let negotiated = key_exchange::negotiated(stream.get_ref().1);
    if let Err(failure) = key_exchange::enforce(policy, negotiated) {
        crate::warn_throttled!(
            warning,
            "direct listener closed the connection from {peer_addr}: {failure}"
        );
        failed(RequestFailure::TLS_KEY_EXCHANGE);
        return None;
    }
    // The same for the authentication policy (#2872), resumed sessions
    // included.
    let peer_chain = stream.get_ref().1.peer_certificates();
    if let Err(failure) = super::authentication::enforce(authentication, peer_chain) {
        crate::warn_throttled!(
            warning,
            "direct listener closed the connection from {peer_addr}: {failure}"
        );
        failed(RequestFailure::TLS_AUTHENTICATION);
        return None;
    }
    let Some(leaf_sha256) = super::direct_accept::verified_leaf_sha256(peer_chain) else {
        warn!("direct TLS peer has no verified leaf certificate");
        failed(RequestFailure::TLS_NO_CERTIFICATE);
        return None;
    };
    // The report of this session: decoded and bounded, no certificate kept.
    let side = crate::sc::ScTlsSide::Accepted;
    let session = super::session::capture(stream.get_ref().1, side, tls.local(), signature_scheme);
    debug!("direct TLS session from {peer_addr}: {session:?}");
    let session = DirectSession {
        peer_address: peer_addr,
        principal: crate::port::ScPrincipal::from_leaf_sha256(leaf_sha256),
        tls: Arc::new(session),
        trust: None,
    };
    Some((stream, session))
}

#[cfg(test)]
#[path = "direct_tls_accept_tests.rs"]
mod tests;
