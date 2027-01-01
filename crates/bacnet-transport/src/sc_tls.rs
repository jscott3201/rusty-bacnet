//! TLS WebSocket implementation for BACnet/SC.
//!
//! Provides [`TlsWebSocket`], a [`WebSocketPort`] backed by `tokio-tungstenite`
//! with `rustls` TLS.  This is the production WebSocket driver used by
//! [`crate::sc::ScTransport`] when connecting to a real BACnet/SC hub.

mod config_error;
pub use config_error::{
    ScAuthenticationMismatch, ScAuthenticationUnavailable, ScCertificateForm, ScKeyForm,
    ScPemFault, ScTlsConfigError, ScTlsInput,
};
pub mod inspection;
pub(crate) mod key_exchange;
pub(crate) mod material;
pub use material::MAX_PEM_FILE_BYTES;
pub(crate) mod algorithms;
mod peer_info;
pub(crate) mod session;
pub use peer_info::{ScCertificateMetadata, ScHandshakeKind, ScPeerCertificate, ScTlsPeerInfo};
mod subject_alt_name;
pub use subject_alt_name::ScSubjectAltName;
mod attempt_capture;
pub(crate) mod authentication;
pub(crate) mod chain_limit;
pub(crate) mod hub_identity;
pub(crate) mod tls_failure;
mod untrusted_peer;
mod websocket_failure;
pub use untrusted_peer::ScUntrustedPeerInfo;
use websocket_failure::{
    closed_by_peer, ended_without_close, map_websocket_upgrade_error, tcp_dial_kind,
    verify_direct_subprotocol, verify_hub_subprotocol,
};
mod tls_config;
pub use tls_config::ScNodeTlsConfig;
mod acceptance;
pub use acceptance::{ScChainAcceptance, ScChainRefusal};
mod port_certificates;
mod port_tls;
mod port_to_dial;
mod signing_request;
pub use port_certificates::{
    ScPortCertificateCandidate, ScPortCertificateFault, ScPortCertificateFile,
    ScPortCertificateUse, ScPortCertificates, certificate_sha256, is_port_certificate,
};
pub use port_tls::ScPortTls;
pub(crate) use port_tls::{BuiltWith, PortTrust};
pub use port_to_dial::ScPortToDial;
pub(crate) use port_to_dial::port_request;
pub use signing_request::ScSigningRequestError;
// The policy types live in `sc`, which builds without `sc-tls`.
pub use crate::sc::{
    MAX_OID_TEXT, MAX_PRESENTED, ScAuthenticationCertificateFault, ScAuthenticationFailure,
    ScAuthenticationPolicy, ScAuthenticationPolicyParseError, ScCertificateAlgorithms,
    ScCipherSuite, ScKeyExchangeFailure, ScKeyExchangeGroup, ScKeyExchangeKind,
    ScKeyExchangePolicy, ScKeyExchangePolicyParseError, ScLeafAuthenticationKind, ScOid,
    ScOtherCipherSuite, ScOtherKeyExchangeGroup, ScOtherSignatureScheme, ScOtherTlsVersion,
    ScPublicKeyAlgorithm, ScSignatureAlgorithm, ScSignatureScheme, ScTlsAlgorithms,
    ScTlsBeyondProfile, ScTlsSession, ScTlsSide, ScTlsVersion,
};

pub(crate) mod pending_handshakes;
pub(crate) mod server_accept;

pub(crate) mod direct_accept;
mod direct_sessions;
mod direct_tls_accept;
pub use direct_accept::{
    DIRECT_ACCEPT_IDLE_TIMEOUT, DIRECT_ACCEPT_MAX_ESTABLISHED_PEERS,
    DIRECT_ACCEPT_MAX_HANDSHAKES_PER_SOURCE, DirectAcceptConfig, DirectListener,
};
pub use direct_sessions::DirectListenerSession;

use futures_util::{SinkExt, StreamExt};
use tokio::{net::TcpStream, sync::Mutex};
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_tungstenite::WebSocketStream;
#[cfg(test)]
use tokio_tungstenite::tungstenite::Error as TungsteniteError;
use tokio_tungstenite::tungstenite::Message;

use bacnet_types::error::Error;
use bytes::Bytes;

use crate::sc::{ScConnectError, ScDialStage, ScWebSocketErrorKind, WebSocketPort};
use crate::sc_frame::{BACNET_SC_DIRECT_SUBPROTOCOL, BACNET_SC_HUB_SUBPROTOCOL};

type WsStream = WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>;

/// Turn off Nagle's algorithm on an SC TCP stream before TLS. SC traffic is
/// small WebSocket messages; with Nagle on, a message written before the
/// previous one is acknowledged waits for that ACK, which a peer with nothing
/// to send back can delay by tens to hundreds of milliseconds, depending on the
/// peer's OS (#900). A failure only costs latency, so it is logged and the
/// connection proceeds.
pub(crate) fn disable_nagle(stream: &TcpStream) {
    if let Err(error) = stream.set_nodelay(true) {
        let peer = stream.peer_addr().ok();
        tracing::debug!(%error, ?peer, "SC TCP stream keeps Nagle's algorithm");
    }
}

/// A TLS-secured WebSocket connection implementing [`WebSocketPort`].
///
/// Created via [`TlsWebSocket::connect`], which performs the TLS handshake and
/// WebSocket upgrade in one step.
pub struct TlsWebSocket {
    pub(crate) verified_leaf: [u8; 32],
    peer_info: std::sync::Arc<ScTlsPeerInfo>,
    pub(crate) peer_address: std::net::SocketAddr,
    link_tls: crate::sc::ScLinkTls,
    /// The port configuration a direct dial was made through, which its
    /// registry admits it by (#2852); `None` for every other socket.
    pub(crate) port_trust: Option<PortTrust>,
    write: Mutex<futures_util::stream::SplitSink<WsStream, Message>>,
    read: Mutex<futures_util::stream::SplitStream<WsStream>>,
}

impl TlsWebSocket {
    /// Immutable certificate information from this physical TLS/WebSocket connection.
    /// This alone does not establish BACnet/SC admission. No I/O is performed.
    pub fn peer_info(&self) -> &std::sync::Arc<ScTlsPeerInfo> {
        &self.peer_info
    }

    // One physical WebSocket frame per worker turn, including controls. The
    // worker owns application/control writes; this adapter never takes write.
    pub(crate) async fn direct_frame(
        &self,
    ) -> Result<crate::sc::direct_socket::DirectFrame, Error> {
        direct_frame(&mut *self.read.lock().await).await
    }

    /// Connect to a WebSocket endpoint with TLS.
    ///
    /// `url` must be a `wss://` URL. The validated local policy supplies explicit
    /// trust and operational credentials; see [`ScNodeTlsConfig`] for the
    /// certificate-request and normal resumption limits.
    ///
    /// ```
    /// use bacnet_transport::sc_tls::{ScNodeTlsConfig, TlsWebSocket};
    /// async fn connect(url: &str, tls: ScNodeTlsConfig)
    ///     -> Result<TlsWebSocket, bacnet_types::error::Error> {
    ///     TlsWebSocket::connect(url, tls).await
    /// }
    /// ```
    ///
    /// ```compile_fail,E0308
    /// use bacnet_transport::sc_tls::TlsWebSocket;
    /// async fn raw(config: std::sync::Arc<rustls::ClientConfig>) {
    ///     let _ = TlsWebSocket::connect("wss://localhost", config).await;
    /// }
    /// ```
    pub async fn connect(url: &str, tls_config: ScNodeTlsConfig) -> Result<Self, Error> {
        boxed(|| Self::connect_with_subprotocol(url, tls_config, BACNET_SC_HUB_SUBPROTOCOL)).await
    }

    /// Check a `wss` URL the way [`Self::connect`] parses it (scheme, host,
    /// TLS server name), without any I/O.
    pub fn validate_url(url: &str) -> Result<(), Error> {
        let uri = parse_wss_uri(url)?;
        tcp_addr_from_uri(&uri)?;
        tls_server_name_from_uri(&uri).map(drop)
    }

    /// Dial a direct-connection peer `wss` URI with node operational credentials.
    ///
    /// This is the dial-out half of an optional direct connection: the caller
    /// supplies a peer URI (statically configured or previously discovered),
    /// and this performs the TCP dial, mutual-TLS handshake, and WebSocket
    /// upgrade offering only the direct subprotocol. Peer validation reuses
    /// the [`ScNodeTlsConfig`] policy — explicit CA trust, operational
    /// certificate checks during TLS, TLS 1.3 only, and URI-host server-name
    /// binding — as a hub dial with the default hub settings does: the hub
    /// name check's setting and the hub key pins never apply to a direct
    /// dial, which always checks the name (#2855). No BACnet identity (VMAC/UUID)
    /// binding is performed here; that belongs to the later connection
    /// exchange. Discovery triggering, routing over the connection, inbound
    /// (accept-side) paths, and hub/failover interaction are out of scope.
    pub async fn connect_direct(url: &str, tls_config: ScNodeTlsConfig) -> Result<Self, Error> {
        boxed(|| Self::connect_with_subprotocol(url, tls_config, BACNET_SC_DIRECT_SUBPROTOCOL))
            .await
    }

    // Each stage's future is boxed: the tokio-tungstenite handshake below
    // already takes about 125 KB of stack in a debug build, and unboxed, these
    // futures made this frame and connect's 51 KB rather than 24 KB (#953).
    async fn connect_with_subprotocol(
        url: &str,
        tls_config: ScNodeTlsConfig,
        subprotocol: &'static str,
    ) -> Result<Self, Error> {
        let uri = parse_wss_uri(url)?;
        let addr = tcp_addr_from_uri(&uri)?;
        let server_name = tls_server_name_from_uri(&uri)?;
        let intended_server_name = server_name.to_str().into_owned();
        let request = tokio_tungstenite::tungstenite::ClientRequestBuilder::new(uri)
            .with_sub_protocol(subprotocol);

        crate::sc::enter_dial_stage(ScDialStage::HostLookup);
        let resolved = boxed(|| crate::tcp_connect::resolve(&addr))
            .await
            .map_err(|e| {
                ScConnectError::websocket(
                    ScWebSocketErrorKind::HostLookup,
                    format!("WebSocket host lookup for {addr} failed: {e}"),
                )
                .into_bacnet_error_with_io_kind(e.kind())
            })?;
        crate::sc::enter_dial_stage(ScDialStage::TcpConnect);
        let socket = boxed(|| crate::tcp_connect::connect_resolved(&resolved))
            .await
            .map_err(|e| {
                // A refusal and no route have their own codes (Annex
                // AB.7.5.1). With several addresses, a refusal on any one
                // reports the dial refused, even when another address timed
                // out or had no route.
                ScConnectError::websocket(
                    tcp_dial_kind(e.kind()),
                    format!("WebSocket TCP dial to {addr} failed: {e}"),
                )
                .into_bacnet_error_with_io_kind(e.kind())
            })?;

        disable_nagle(&socket);
        let peer_address = socket.peer_addr().map_err(Error::Transport)?;
        crate::sc::enter_dial_stage(ScDialStage::Tls);
        // What the session records of this end (#2902), from this configuration.
        let local = tls_config.local();
        let policy = local.key_exchange.policy;
        // The hub configuration for a hub dial, the direct one otherwise
        // (#2855): chosen here, once, by the subprotocol.
        let tls_config::Dial { connector, hub } = tls_config.dial(subprotocol);
        drop(tls_config);
        // Both constructing and polling Rustls's handshake future happen in
        // this attempt's observation scope. The shared verifier stays stable.
        let (result, observed) = attempt_capture::capture(async move {
            boxed(|| connector.connect(server_name, socket)).await
        })
        .await;
        let tls_stream = result.map_err(|e| {
            let tls = tls_failure::classify_dial(&e, local, observed.chain.is_some());
            let untrusted_peer = observed.chain.map(|chain| {
                std::sync::Arc::new(ScUntrustedPeerInfo::new(
                    peer_address,
                    intended_server_name.clone(),
                    chain,
                ))
            });
            // The names the refused leaf carries, as already read for the
            // error's evidence; none when it was not seen or not read.
            let leaf_names = untrusted_peer
                .as_deref()
                .and_then(|peer| peer.certificates().first())
                .and_then(ScPeerCertificate::metadata)
                .map(ScCertificateMetadata::subject_alt_names);
            // A refusal one of this end's settings made names the setting.
            let detail = tls_failure::dial_detail(
                tls,
                &e,
                hub.as_ref().map(|hub| hub.name_check),
                leaf_names,
            );
            ScConnectError::WebSocket {
                http_status: None,
                close_status: None,
                tls,
                untrusted_peer,
                kind: ScWebSocketErrorKind::TlsHandshake,
                message: format!("WebSocket TLS handshake with {addr} failed: {detail}"),
            }
            .into_bacnet_error()
        })?;
        // The check behind the library's negotiation, on hub and direct
        // dials alike: nothing is sent over a group outside the policy.
        let negotiated = key_exchange::negotiated(tls_stream.get_ref().1);
        key_exchange::enforce(policy, negotiated)
            .map_err(|failure| tls_failure::outside_policy(&addr, failure))?;
        key_exchange::log_dialled(policy, negotiated, &addr);
        // The same for the authentication policy (#2872), resumed sessions
        // included: nothing is sent to a peer whose key is outside it.
        let peer_chain = tls_stream.get_ref().1.peer_certificates();
        authentication::enforce(local.authentication, peer_chain)
            .map_err(|failure| tls_failure::outside_authentication(&addr, failure))?;

        let verified_leaf =
            direct_accept::verified_leaf_sha256(tls_stream.get_ref().1.peer_certificates())
                .ok_or_else(|| tls_failure::no_peer_certificate(&addr))?;
        // What the hub identity wrapper saw (#2855), or, where the dial ran
        // the library's verifier alone, what that verifier implies. A dial
        // through the wrapper that left no record is refused.
        let handshake = session::handshake_kind(tls_stream.get_ref().1);
        let (name, pin) = hub_identity::dialled(hub.as_ref(), observed.identity, handshake)
            .map_err(|missing| tls_failure::identity_unrecorded(&addr, missing))?;
        let unchecked = hub
            .as_ref()
            .is_some_and(|hub| hub.name_check == crate::sc::ScHubNameCheck::Off);
        if let Some(accepted) = observed.identity.filter(|_| unchecked) {
            // Once per hub connection made with the check off; reconnect
            // backoff bounds the rate.
            tracing::warn!(
                "{}",
                hub_identity::unchecked_warning(&addr, &intended_server_name, accepted)
            );
        }
        let identity = session::Identity {
            peer_name: name,
            key_pin: pin,
            signature_scheme: observed.signature_scheme,
        };
        let peer_info = std::sync::Arc::new(ScTlsPeerInfo::capture(
            tls_stream.get_ref().1,
            local,
            peer_address,
            intended_server_name,
            verified_leaf,
            identity,
        ));
        crate::sc::enter_dial_stage(ScDialStage::WebSocketUpgrade);
        let (ws_stream, response) = boxed(|| {
            tokio_tungstenite::client_async_with_config(
                request,
                tls_stream,
                // Public local capacities remain mutable u16 values. The adapter
                // bounds each received message; protocol layers apply current limits.
                Some(crate::sc_limits::websocket(u16::MAX as usize)),
            )
        })
        .await
        .map_err(|error| map_websocket_upgrade_error(error, subprotocol))?;
        if subprotocol == BACNET_SC_DIRECT_SUBPROTOCOL {
            verify_direct_subprotocol(&response)?;
        } else {
            verify_hub_subprotocol(&response)?;
        }

        let (write, read) = ws_stream.split();
        let link_tls = crate::sc::ScLinkTls::of_session(std::sync::Arc::clone(peer_info.session()));
        Ok(Self {
            verified_leaf,
            peer_info,
            peer_address,
            link_tls,
            port_trust: None,
            write: Mutex::new(write),
            read: Mutex::new(read),
        })
    }
}

/// Create the future `make` returns and move it to the heap, so awaiting it
/// costs the caller's state and debug-build poll frame a pointer rather than
/// the whole future (#953). For connection setup and per-connection tasks,
/// not per-frame paths.
pub(crate) fn boxed<F: std::future::Future>(make: impl FnOnce() -> F) -> std::pin::Pin<Box<F>> {
    Box::pin(make())
}

// A finite unit of receive scheduling, shared with deterministic frame tests.
async fn direct_frame<S, E>(read: &mut S) -> Result<crate::sc::direct_socket::DirectFrame, Error>
where
    S: futures_util::Stream<Item = Result<Message, E>> + Unpin,
    E: std::fmt::Display,
{
    use crate::sc::direct_socket::DirectFrame;
    match read.next().await {
        Some(Ok(Message::Binary(data))) => Ok(DirectFrame::Binary(data)),
        Some(Ok(Message::Ping(_) | Message::Pong(_))) => Ok(DirectFrame::Control),
        // The caller answers it with a 1003 close (Annex AB.7.5.3, #2520).
        Some(Ok(Message::Text(_) | Message::Frame(_))) => Ok(DirectFrame::NonBinary),
        Some(Err(error)) => Err(Error::Transport(std::io::Error::other(error.to_string()))),
        _ => Err(Error::Transport(std::io::Error::new(
            std::io::ErrorKind::ConnectionAborted,
            "direct WebSocket ended",
        ))),
    }
}

fn parse_wss_uri(url: &str) -> Result<tokio_tungstenite::tungstenite::http::Uri, Error> {
    let uri: tokio_tungstenite::tungstenite::http::Uri = url.parse().map_err(|e| {
        ScConnectError::websocket(
            ScWebSocketErrorKind::InvalidUrl,
            format!("Invalid WebSocket URL: {e}"),
        )
        .into_bacnet_error()
    })?;

    if !uri
        .scheme_str()
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("wss"))
    {
        return Err(ScConnectError::websocket(
            ScWebSocketErrorKind::UnsupportedScheme,
            "BACnet/SC WebSocket URI must use wss scheme",
        )
        .into_bacnet_error());
    }

    if uri.host().map(str::is_empty).unwrap_or(true) {
        return Err(ScConnectError::websocket(
            ScWebSocketErrorKind::MissingHubHost,
            "BACnet/SC WebSocket URI must include a hub host",
        )
        .into_bacnet_error());
    }

    Ok(uri)
}

fn tcp_addr_from_uri(uri: &tokio_tungstenite::tungstenite::http::Uri) -> Result<String, Error> {
    let host = uri.host().filter(|host| !host.is_empty()).ok_or_else(|| {
        ScConnectError::websocket(
            ScWebSocketErrorKind::MissingHubHost,
            "BACnet/SC WebSocket URI must include a hub host",
        )
        .into_bacnet_error()
    })?;
    let port = uri.port_u16().unwrap_or(443);
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    Ok(format!("{host}:{port}"))
}

fn tls_server_name_from_uri(
    uri: &tokio_tungstenite::tungstenite::http::Uri,
) -> Result<ServerName<'static>, Error> {
    let host = uri.host().filter(|host| !host.is_empty()).ok_or_else(|| {
        ScConnectError::websocket(
            ScWebSocketErrorKind::MissingHubHost,
            "BACnet/SC WebSocket URI must include a hub host",
        )
        .into_bacnet_error()
    })?;

    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);

    ServerName::try_from(host.to_owned()).map_err(|e| {
        ScConnectError::websocket(
            ScWebSocketErrorKind::InvalidUrl,
            format!("Invalid WebSocket TLS server name: {e}"),
        )
        .into_bacnet_error()
    })
}

impl WebSocketPort for TlsWebSocket {
    async fn send(&self, data: Bytes) -> Result<(), Error> {
        let mut write = self.write.lock().await;
        write.send(Message::Binary(data)).await.map_err(|e| {
            ScConnectError::websocket(
                ScWebSocketErrorKind::Send,
                format!("WebSocket send failed: {e}"),
            )
            .into_bacnet_error()
        })
    }

    async fn recv(&self) -> Result<Bytes, Error> {
        loop {
            // Read one message under the read lock, then drop it before
            // acquiring write (avoids read→write lock ordering deadlock).
            let msg = {
                let mut read = self.read.lock().await;
                read.next().await
            };
            match msg {
                Some(Ok(Message::Binary(data))) => return Ok(data),
                Some(Ok(Message::Close(frame))) => return Err(closed_by_peer(frame)),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {
                    continue;
                }
                Some(Ok(_)) => {
                    // Non-binary data frames: close with 1003, within the
                    // close grace as every close this node sends (#2520).
                    let close = Message::Close(Some(
                        tokio_tungstenite::tungstenite::protocol::CloseFrame {
                            code: crate::sc::CLOSE_DATA_NOT_ACCEPTED.into(),
                            reason: "BACnet/SC requires binary frames".into(),
                        },
                    ));
                    let send = async { self.write.lock().await.send(close).await };
                    let _ = tokio::time::timeout(crate::sc::CLOSE_GRACE, send).await;
                    return Err(ScConnectError::websocket(
                        ScWebSocketErrorKind::NonBinaryFrame,
                        "non-binary WebSocket frame received",
                    )
                    .into_bacnet_error());
                }
                Some(Err(e)) => {
                    let kind = if ended_without_close(&e) {
                        ScWebSocketErrorKind::StreamEnded
                    } else {
                        ScWebSocketErrorKind::Receive
                    };
                    return Err(ScConnectError::websocket(
                        kind,
                        format!("WebSocket recv error: {e}"),
                    )
                    .into_bacnet_error());
                }
                None => {
                    return Err(ScConnectError::websocket(
                        ScWebSocketErrorKind::StreamEnded,
                        "WebSocket stream ended",
                    )
                    .into_bacnet_error());
                }
            }
        }
    }

    fn awaits_disconnect_ack(&self) -> bool {
        true
    }

    fn link_tls(&self) -> Option<crate::sc::ScLinkTls> {
        Some(self.link_tls.clone())
    }

    /// Write the close frame and return; the transport drops the socket next,
    /// so the peer's answering close is never awaited (#2520).
    async fn close(&self, status: Option<u16>) -> Result<(), Error> {
        let frame = status.map(
            |code| tokio_tungstenite::tungstenite::protocol::CloseFrame {
                code: code.into(),
                reason: "".into(),
            },
        );
        let mut write = self.write.lock().await;
        write.send(Message::Close(frame)).await.map_err(|e| {
            ScConnectError::websocket(
                ScWebSocketErrorKind::Send,
                format!("WebSocket close failed: {e}"),
            )
            .into_bacnet_error()
        })
    }
}

#[cfg(test)]
#[path = "sc_tls/node_tls_tests.rs"]
mod node_tls_tests;

#[cfg(test)]
#[path = "sc_tls/direct_dial_tests.rs"]
mod direct_dial_tests;

#[cfg(test)]
#[path = "sc_tls/key_exchange_live_tests.rs"]
mod key_exchange_live_tests;

#[cfg(test)]
#[path = "sc_tls/chain_limit_live_tests.rs"]
mod chain_limit_live_tests;

#[cfg(test)]
#[path = "sc_tls/fips_fallback_live_tests.rs"]
mod fips_fallback_live_tests;

#[cfg(test)]
pub(crate) mod upgrade_key_test_support;

#[cfg(test)]
pub(crate) mod authentication_test_support;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port_ownership::connect_loopback;
    use bacnet_test_pki::{Ca, Spec};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::TlsAcceptor;

    #[tokio::test]
    async fn disable_nagle_sets_tcp_nodelay_on_both_ends() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dialed = connect_loopback(listener.local_addr().unwrap()).await;
        let (accepted, _) = listener.accept().await.unwrap();
        for stream in [&dialed, &accepted] {
            assert!(!stream.nodelay().unwrap(), "Nagle is on by default");
            disable_nagle(stream);
            assert!(stream.nodelay().unwrap());
        }
    }

    #[test]
    fn parse_wss_uri_accepts_secure_websocket_scheme() {
        assert!(parse_wss_uri("wss://hub.example.com:443").is_ok());
    }

    #[test]
    fn parse_wss_uri_preserves_configured_hub_authority_path_and_query() {
        let uri = parse_wss_uri("wss://hub.example.com:47808/.bacnet/sc?profile=primary").unwrap();

        assert_eq!(uri.scheme_str(), Some("wss"));
        assert_eq!(uri.host(), Some("hub.example.com"));
        assert_eq!(uri.port_u16(), Some(47808));
        assert_eq!(
            uri.path_and_query().map(|path| path.as_str()),
            Some("/.bacnet/sc?profile=primary")
        );
    }

    #[test]
    fn parse_wss_uri_rejects_plain_websocket_scheme() {
        let err = parse_wss_uri("ws://hub.example.com:80").unwrap_err();
        assert!(err.to_string().contains("wss"));
        assert_eq!(
            ScConnectError::from_error(&err),
            Some(&ScConnectError::WebSocket {
                http_status: None,
                kind: ScWebSocketErrorKind::UnsupportedScheme,
                message: "BACnet/SC WebSocket URI must use wss scheme".into(),
                untrusted_peer: None,
                tls: None,
                close_status: None,
            })
        );
    }

    #[test]
    fn parse_wss_uri_rejects_non_websocket_scheme() {
        let err = parse_wss_uri("https://hub.example.com").unwrap_err();
        assert!(err.to_string().contains("wss"));
    }

    #[test]
    fn parse_wss_uri_rejects_missing_hub_host() {
        let err = parse_wss_uri("wss://:443").unwrap_err();
        assert!(err.to_string().contains("hub host"));
    }

    #[test]
    fn parse_wss_uri_rejects_malformed_hub_uri() {
        let err = parse_wss_uri("wss://[::1").unwrap_err();
        assert!(err.to_string().contains("Invalid WebSocket URL"));
    }

    #[test]
    fn tls_server_name_from_uri_accepts_ipv6_literal() {
        let uri = parse_wss_uri("wss://[::1]:47808").unwrap();
        assert!(matches!(
            tls_server_name_from_uri(&uri).unwrap(),
            ServerName::IpAddress(_)
        ));
    }

    #[test]
    fn verify_hub_subprotocol_accepts_selected_hub_protocol() {
        let response = tokio_tungstenite::tungstenite::http::Response::builder()
            .header("Sec-WebSocket-Protocol", BACNET_SC_HUB_SUBPROTOCOL)
            .body(None)
            .unwrap();

        assert!(verify_hub_subprotocol(&response).is_ok());
    }

    #[test]
    fn verify_hub_subprotocol_rejects_missing_or_wrong_protocol() {
        let missing = tokio_tungstenite::tungstenite::http::Response::builder()
            .body(None)
            .unwrap();
        let err = verify_hub_subprotocol(&missing).unwrap_err();
        assert!(matches!(
            ScConnectError::from_error(&err),
            Some(ScConnectError::WebSocket {
                kind: ScWebSocketErrorKind::HubSubprotocolMissing,
                ..
            })
        ));

        let wrong = tokio_tungstenite::tungstenite::http::Response::builder()
            .header("Sec-WebSocket-Protocol", "dc.bsc.bacnet.org")
            .body(None)
            .unwrap();
        let err = verify_hub_subprotocol(&wrong).unwrap_err();
        assert!(matches!(
            ScConnectError::from_error(&err),
            Some(ScConnectError::WebSocket {
                kind: ScWebSocketErrorKind::HubSubprotocol,
                ..
            })
        ));
    }

    #[test]
    fn websocket_handshake_error_maps_to_typed_variant() {
        // The connection ended before the answer was whole: no more
        // specific kind applies.
        let err = map_websocket_upgrade_error(
            TungsteniteError::Protocol(
                tokio_tungstenite::tungstenite::error::ProtocolError::HandshakeIncomplete,
            ),
            BACNET_SC_HUB_SUBPROTOCOL,
        );

        assert!(matches!(
            ScConnectError::from_error(&err),
            Some(ScConnectError::WebSocket {
                kind: ScWebSocketErrorKind::WebSocketHandshake,
                ..
            })
        ));
    }

    #[test]
    fn websocket_upgrade_io_error_maps_to_websocket_handshake() {
        let err = map_websocket_upgrade_error(
            TungsteniteError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "closed during upgrade",
            )),
            BACNET_SC_HUB_SUBPROTOCOL,
        );

        assert!(matches!(
            ScConnectError::from_error(&err),
            Some(ScConnectError::WebSocket {
                kind: ScWebSocketErrorKind::WebSocketHandshake,
                ..
            })
        ));
    }

    fn test_tls_config() -> ScNodeTlsConfig {
        test_tls_pair().0
    }

    pub(super) fn test_tls_pair() -> (ScNodeTlsConfig, Arc<tokio_rustls::rustls::ServerConfig>) {
        let _ = tokio_rustls::rustls::crypto::aws_lc_rs::default_provider().install_default();

        let ca = Ca::new();
        let server = ca.leaf(Spec::names(["localhost", "127.0.0.1"]));
        let server_config = tokio_rustls::rustls::ServerConfig::builder_with_protocol_versions(&[
            &tokio_rustls::rustls::version::TLS13,
        ])
        .with_no_client_auth()
        .with_single_cert(server.chain(), server.key().der())
        .unwrap();

        let client = ca.leaf(Spec::names(["node"]));
        let client_config =
            ScNodeTlsConfig::from_der(vec![ca.der()], client.chain(), client.key().der()).unwrap();

        (client_config, Arc::new(server_config))
    }

    /// A loopback address nothing listens on, for a refused dial. A port
    /// only bound refuses nothing on macOS (the SYN goes unanswered), so the
    /// listener is dropped; until it is dialled another process could take
    /// the port, and Windows can fail a loopback connect on a local port
    /// collision. Either way the dial is not refused, so callers try again.
    pub(crate) fn closed_port() -> std::net::SocketAddr {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
    }

    #[tokio::test]
    async fn tls_websocket_connect_dial_failure_is_typed() {
        let mut last = None;
        for _ in 0..5 {
            let url = format!("wss://{}", closed_port());
            // Bounded: a process that took the port could accept and stay
            // silent; that attempt doesn't count.
            let dial = TlsWebSocket::connect(&url, test_tls_config());
            let err = match tokio::time::timeout(std::time::Duration::from_secs(10), dial).await {
                Ok(Err(err)) => err,
                Ok(Ok(_)) | Err(_) => continue,
            };
            // Nothing listens: the peer refused it, which has its own code.
            if matches!(
                ScConnectError::from_error(&err),
                Some(ScConnectError::WebSocket {
                    kind: ScWebSocketErrorKind::TcpRefused,
                    ..
                })
            ) {
                assert_eq!(
                    crate::sc::ScDisconnectCause::from_error(&err).error_code(),
                    Some(bacnet_types::enums::ErrorCode::TCP_CONNECTION_REFUSED)
                );
                return;
            }
            last = Some(err);
        }
        panic!("no dial was refused; the last error: {last:?}");
    }

    /// A name that does not resolve is a host lookup failure, not a TCP one.
    #[tokio::test]
    async fn tls_websocket_connect_lookup_failure_is_typed() {
        // `.invalid` never resolves (RFC 6761).
        let err = match TlsWebSocket::connect("wss://hub.invalid:443", test_tls_config()).await {
            Ok(_) => panic!("expected a host lookup failure"),
            Err(err) => err,
        };
        assert!(matches!(
            ScConnectError::from_error(&err),
            Some(ScConnectError::WebSocket {
                kind: ScWebSocketErrorKind::HostLookup,
                tls: None,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn tls_websocket_connect_tls_failure_is_typed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accept_task = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.unwrap();
        });

        let err = match TlsWebSocket::connect(&format!("wss://{addr}"), test_tls_config()).await {
            Ok(_) => panic!("expected TLS handshake failure"),
            Err(err) => err,
        };

        // The peer closed mid-handshake: the TLS library gave no reason, so
        // none is attached and the cause stays the plain handshake kind.
        assert!(matches!(
            ScConnectError::from_error(&err),
            Some(ScConnectError::WebSocket {
                kind: ScWebSocketErrorKind::TlsHandshake,
                tls: None,
                ..
            })
        ));
        assert_eq!(
            crate::sc::ScDisconnectCause::from_error(&err),
            crate::sc::ScDisconnectCause::WebSocket(ScWebSocketErrorKind::TlsHandshake)
        );
        accept_task.await.unwrap();
    }

    #[tokio::test]
    async fn tls_websocket_connect_upgrade_io_failure_is_websocket_handshake() {
        let (client_config, server_config) = test_tls_pair();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accept_task = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut tls = TlsAcceptor::from(server_config)
                .accept(socket)
                .await
                .unwrap();
            let mut buf = [0u8; 128];
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), tls.read(&mut buf))
                .await
                .unwrap()
                .unwrap();
            tls.shutdown().await.unwrap();
        });

        let err = match TlsWebSocket::connect(&format!("wss://{addr}"), client_config).await {
            Ok(_) => panic!("expected WebSocket upgrade failure"),
            Err(err) => err,
        };

        assert!(matches!(
            ScConnectError::from_error(&err),
            Some(ScConnectError::WebSocket {
                kind: ScWebSocketErrorKind::WebSocketHandshake,
                ..
            })
        ));
        accept_task.await.unwrap();
    }
}
