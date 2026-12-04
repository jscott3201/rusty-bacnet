//! The direct listener's TLS accept stage, with the checks its key-exchange
//! policy adds (#2871). The listener keeps one server configuration under
//! every policy: the TLS library picks the first group in the client's order
//! that the policy lists.

use std::net::SocketAddr;

use tokio::net::TcpStream;
use tokio::time::Instant;
use tracing::debug;

use super::{ScNodeTlsConfig, key_exchange, tls_failure};
use crate::sc::ScKeyExchangeFailure;
use crate::warn_throttle::WarnThrottle;

/// Run the TLS handshake on `tcp` before `deadline`. `None` means the
/// connection is over and the reason is logged: the handshake failed or ran
/// out of time, or it settled on a group outside the listener's policy.
pub(super) async fn accept(
    tls: &ScNodeTlsConfig,
    tcp: TcpStream,
    peer_addr: SocketAddr,
    deadline: Instant,
    warning: &WarnThrottle,
) -> Option<tokio_rustls::server::TlsStream<TcpStream>> {
    let policy = tls.key_exchange().policy;
    let stream = match super::boxed(|| {
        let accept = tls.acceptor().accept(tcp).into_fallible();
        tokio::time::timeout_at(deadline, accept)
    })
    .await
    {
        Ok(Ok(stream)) => stream,
        Ok(Err((e, tcp))) => {
            if tls_failure::no_common_group(&e) {
                let failure = ScKeyExchangeFailure::NoCommonGroup { policy };
                crate::warn_throttled!(
                    warning,
                    "direct listener refused the TLS handshake from {peer_addr}: {failure}"
                );
            } else if let Some(refusal) = super::chain_limit::refusal(&e) {
                // Over the peer chain limit (#2891), before any check.
                crate::warn_throttled!(
                    warning,
                    "direct listener refused the TLS handshake from {peer_addr}: {refusal}"
                );
            } else {
                crate::warn_throttled!(warning, "direct TLS handshake failed for {peer_addr}: {e}");
            }
            crate::tls_reject::close_after_alert(tcp, deadline).await;
            return None;
        }
        Err(_) => {
            debug!("direct TLS handshake timed out for {peer_addr}");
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
        return None;
    }
    // The report of a direct accept is only logged, so it is only read
    // when the line would print.
    if tracing::enabled!(tracing::Level::DEBUG) {
        let side = crate::sc::ScTlsSide::Accepted;
        let session = super::session::capture(stream.get_ref().1, side, tls.key_exchange());
        debug!("direct TLS session from {peer_addr}: {session:?}");
    }
    Some(stream)
}
