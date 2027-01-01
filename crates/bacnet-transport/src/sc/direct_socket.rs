//! Private dial evidence: arbitrary public factories remain send-only.
use super::WebSocketPort;
use bacnet_types::error::Error;
use bytes::Bytes;
use std::{future::Future, pin::Pin, sync::Arc};

pub(crate) enum DirectFrame {
    Binary(Bytes),
    #[cfg(feature = "sc-tls")]
    Control,
    /// A text (or other non-binary) data frame, which ends the connection
    /// with a 1003 close (Annex AB.7.5.3, #2520).
    #[cfg(feature = "sc-tls")]
    NonBinary,
}
pub(crate) enum DirectSocket<W> {
    Custom(W),
    #[cfg(feature = "sc-tls")]
    Verified(Box<crate::sc_tls::TlsWebSocket>),
}
pub(crate) type CustomDialer<W> =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<W, Error>> + Send>> + Send + Sync>;
pub(crate) enum DirectDialer<W> {
    Custom(CustomDialer<W>),
    #[cfg(feature = "sc-tls")]
    Tls(crate::sc_tls::ScNodeTlsConfig),
    /// Through a port's TLS configuration (#2852): the one in effect when
    /// the dial begins, and none while its initiate setting is off.
    #[cfg(feature = "sc-tls")]
    Port(crate::sc_tls::ScPortTls),
    /// `Tls`, then a wait on the test's gate once the socket is connected,
    /// so a test can order a verified dial against another connection.
    #[cfg(all(test, feature = "sc-tls"))]
    GatedTls(crate::sc_tls::ScNodeTlsConfig, TestGate),
}
/// What a [`DirectDialer::GatedTls`] dial waits on.
#[cfg(all(test, feature = "sc-tls"))]
pub(crate) type TestGate = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;
impl<W> Clone for DirectDialer<W> {
    fn clone(&self) -> Self {
        match self {
            Self::Custom(f) => Self::Custom(f.clone()),
            #[cfg(feature = "sc-tls")]
            Self::Tls(c) => Self::Tls(c.clone()),
            #[cfg(feature = "sc-tls")]
            Self::Port(port) => Self::Port(port.clone()),
            #[cfg(all(test, feature = "sc-tls"))]
            Self::GatedTls(c, gate) => Self::GatedTls(c.clone(), gate.clone()),
        }
    }
}
impl<W: WebSocketPort> DirectDialer<W> {
    pub(crate) async fn dial(&self, uri: String) -> Result<DirectSocket<W>, Error> {
        match self {
            Self::Custom(f) => f(uri).await.map(DirectSocket::Custom),
            #[cfg(feature = "sc-tls")]
            Self::Tls(config) => crate::sc_tls::TlsWebSocket::connect_direct(&uri, config.clone())
                .await
                .map(|ws| DirectSocket::Verified(Box::new(ws))),
            #[cfg(feature = "sc-tls")]
            Self::Port(port) => {
                let role = super::direct_membership::DirectRole::Outbound;
                let (config, trust) = port.for_direct(role).ok_or_else(|| {
                    Error::invalid_config("the port's direct connections are turned off")
                })?;
                let mut ws = crate::sc_tls::TlsWebSocket::connect_direct(&uri, config).await?;
                ws.port_trust = Some(trust);
                Ok(DirectSocket::Verified(Box::new(ws)))
            }
            #[cfg(all(test, feature = "sc-tls"))]
            Self::GatedTls(config, gate) => {
                let ws = crate::sc_tls::TlsWebSocket::connect_direct(&uri, config.clone()).await?;
                gate().await;
                Ok(DirectSocket::Verified(Box::new(ws)))
            }
        }
    }
}
impl<W: WebSocketPort> DirectSocket<W> {
    #[cfg(feature = "sc-tls")]
    pub(crate) fn leaf(&self) -> Option<[u8; 32]> {
        match self {
            Self::Custom(_) => None,
            #[cfg(feature = "sc-tls")]
            Self::Verified(ws) => Some(ws.verified_leaf),
        }
    }
    /// The port configuration a TLS dial was made through, if any.
    #[cfg(feature = "sc-tls")]
    pub(crate) fn port_trust(&self) -> Option<crate::sc_tls::PortTrust> {
        match self {
            Self::Custom(_) => None,
            Self::Verified(ws) => ws.port_trust.clone(),
        }
    }
    /// The verified leaf certificate of a TLS dial, for the provenance of
    /// what the peer sends (#1965); empty for a custom socket.
    #[cfg(feature = "sc-tls")]
    pub(crate) fn leaf_certificate(&self) -> crate::port::LeafCertificate {
        match self {
            Self::Custom(_) => Default::default(),
            Self::Verified(ws) => ws
                .peer_info()
                .certificates()
                .first()
                .map_or_else(Default::default, |leaf| {
                    crate::port::LeafCertificate::verified(Arc::new(leaf.clone()))
                }),
        }
    }
    /// The address a TLS dial reached; `None` for a custom socket.
    pub(crate) fn peer_address(&self) -> Option<std::net::SocketAddr> {
        match self {
            Self::Custom(_) => None,
            #[cfg(feature = "sc-tls")]
            Self::Verified(ws) => Some(ws.peer_address),
        }
    }
    pub(crate) async fn next_frame(&self) -> Result<DirectFrame, Error> {
        match self {
            Self::Custom(ws) => ws.recv().await.map(DirectFrame::Binary),
            #[cfg(feature = "sc-tls")]
            Self::Verified(ws) => ws.direct_frame().await,
        }
    }
}
impl<W: WebSocketPort> WebSocketPort for DirectSocket<W> {
    async fn send(&self, bytes: Bytes) -> Result<(), Error> {
        match self {
            Self::Custom(ws) => ws.send(bytes).await,
            #[cfg(feature = "sc-tls")]
            Self::Verified(ws) => ws.send(bytes).await,
        }
    }
    async fn recv(&self) -> Result<Bytes, Error> {
        #[cfg(not(feature = "sc-tls"))]
        {
            let Self::Custom(ws) = self;
            ws.recv().await
        }
        #[cfg(feature = "sc-tls")]
        loop {
            match self.next_frame().await? {
                DirectFrame::Binary(b) => return Ok(b),
                DirectFrame::Control => tokio::task::yield_now().await,
                // During the Connect exchange, as on an established link.
                DirectFrame::NonBinary => return Err(self.refuse_non_binary().await),
            }
        }
    }
    async fn close(&self, status: Option<u16>) -> Result<(), Error> {
        match self {
            Self::Custom(ws) => ws.close(status).await,
            #[cfg(feature = "sc-tls")]
            Self::Verified(ws) => ws.close(status).await,
        }
    }
    fn awaits_disconnect_ack(&self) -> bool {
        match self {
            Self::Custom(ws) => ws.awaits_disconnect_ack(),
            #[cfg(feature = "sc-tls")]
            Self::Verified(_) => true,
        }
    }
}
#[cfg(feature = "sc-tls")]
impl<W: WebSocketPort> DirectSocket<W> {
    /// Close with 1003 after a data frame that is not binary (Annex
    /// AB.7.5.3), within the close grace, as the hub does (#2520). Returns
    /// the error that ends the connection.
    pub(crate) async fn refuse_non_binary(&self) -> Error {
        super::close_within_grace(self, Some(super::CLOSE_DATA_NOT_ACCEPTED)).await;
        super::ScConnectError::websocket(
            super::ScWebSocketErrorKind::NonBinaryFrame,
            "non-binary WebSocket frame received on a direct connection",
        )
        .into_bacnet_error()
    }
}
