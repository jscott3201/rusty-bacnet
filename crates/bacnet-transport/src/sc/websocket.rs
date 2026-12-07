//! Socket I/O contract shared by hub and direct connection owners.
use std::time::Duration;

use bacnet_types::error::Error;
use bytes::Bytes;

/// The close status for a connection this node ends on purpose: an RFC 6455
/// normal closure, which the peer maps to `WEBSOCKET_CLOSED_BY_PEER` (Annex
/// AB.7.5.5).
pub(crate) const CLOSE_NORMAL: u16 = 1000;

/// The close status for a peer that sent a data frame that is not binary
/// (Annex AB.7.5.3): `WEBSOCKET_DATA_NOT_ACCEPTED` at the other end.
#[cfg(feature = "sc-tls")]
pub(crate) const CLOSE_DATA_NOT_ACCEPTED: u16 = 1003;

/// The most time one close frame gets before the socket is dropped anyway,
/// so a peer that never reads cannot hold up a stop, a failover or a
/// reconnect. The hub's own closes use it too (#2520).
pub(crate) const CLOSE_GRACE: Duration = Duration::from_secs(1);

/// Abstraction over a WebSocket connection for BACnet/SC.
///
/// Implementations wrap the platform WebSocket driver (e.g. `tokio-tungstenite`).
/// A loopback implementation is provided for testing.
pub trait WebSocketPort: Send + Sync + 'static {
    /// Send a binary WebSocket message. The port takes the buffer the
    /// transport encoded the message into, so handing it to a driver that
    /// takes `Bytes`, as `tokio-tungstenite` does, needs no copy of its own
    /// (#2919). The driver may still copy: tungstenite writes each frame's
    /// payload into its write buffer once per send.
    fn send(&self, data: Bytes) -> impl std::future::Future<Output = Result<(), Error>> + Send;
    /// Receive a binary WebSocket message. Blocks until a message is available.
    ///
    /// The transport reads the message out of the returned buffer and keeps
    /// no slice of it afterwards: an NPDU it hands on is copied to its own
    /// allocation. A port may therefore return a slice of a larger receive
    /// buffer without that buffer being held any longer than the message
    /// takes to handle.
    fn recv(&self) -> impl std::future::Future<Output = Result<Bytes, Error>> + Send;
    /// Send a WebSocket close frame carrying `status`, or one with no status
    /// for `None`, and return once it is written. The transport calls this
    /// when it ends a connection (#2520): 1000 when it means to, such as on
    /// [`stop`](crate::port::TransportPort::stop), and no status when the
    /// peer stopped answering. It bounds the call and drops the socket
    /// next without waiting for the peer's answering close, so an
    /// implementation need not wait for it either.
    ///
    /// The default sends nothing and succeeds, for a port with no close
    /// frame of its own, such as [`LoopbackWebSocket`](super::LoopbackWebSocket).
    /// A port that implements it usually returns `true` from
    /// [`awaits_disconnect_ack`](Self::awaits_disconnect_ack) too.
    fn close(
        &self,
        status: Option<u16>,
    ) -> impl std::future::Future<Output = Result<(), Error>> + Send {
        let _ = status;
        async { Ok(()) }
    }

    /// Whether the transport, having sent a Disconnect-Request on this
    /// port, waits up to the close grace for its answer before it closes, as
    /// Annex AB.6.2.2 has the requester wait (#2520). The default, `false`,
    /// keeps a port's behaviour from before that wait: no wait, and, unless
    /// the port implements [`close`](Self::close), no close frame either.
    fn awaits_disconnect_ack(&self) -> bool {
        false
    }

    /// What is known of the TLS session under this connection (the
    /// key-exchange policy and group, #2871), for
    /// [`ScLinkStatus`](super::ScLinkStatus). The default, `None`, is for a
    /// port that does not report it.
    fn link_tls(&self) -> Option<super::ScLinkTls> {
        None
    }
}

/// Send `ws` a close frame with `status`, giving it at most [`CLOSE_GRACE`].
/// The caller drops the socket next, whether or not the frame went out.
pub(crate) async fn close_within_grace<W: WebSocketPort>(ws: &W, status: Option<u16>) {
    let _ = tokio::time::timeout(CLOSE_GRACE, ws.close(status)).await;
}
