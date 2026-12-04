//! Fixtures for the key-exchange tests (#2871): one site CA, this stack's
//! node and hub configurations, and plain rustls peers whose groups are
//! restricted with the library's own provider list.
#![allow(dead_code)] // shared by several test binaries; each uses a part

use std::{future::Future, net::SocketAddr, sync::Arc, time::Duration};

use bacnet_transport::sc::WebSocketPort;
use bacnet_transport::sc_hub::{ScHub, ScHubHandshakeTimeouts, ScHubTlsConfig};
use bacnet_transport::sc_tls::{
    ScKeyExchangeGroup, ScKeyExchangePolicy, ScNodeTlsConfig, TlsWebSocket,
};
use rcgen::{CertificateParams, Issuer, KeyPair};
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::crypto::{CryptoProvider, SupportedKxGroup};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::{HandshakeKind, NamedGroup, RootCertStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tokio_tungstenite::WebSocketStream;

pub use rustls::crypto::aws_lc_rs::kx_group as kx;

pub type Groups = Vec<&'static dyn SupportedKxGroup>;
pub type ClientTls = tokio_rustls::client::TlsStream<TcpStream>;
pub type Peer = WebSocketStream<ClientTls>;
/// What a [`tampering_relay`] does to the first record it carries.
pub type Rewrite = fn(&[u8]) -> Vec<u8>;

pub const HUB_VMAC: [u8; 6] = [0x10; 6];
pub const HUB_UUID: [u8; 16] = [0x10; 16];
pub const HUB_SUBPROTOCOL: &str = "hub.bsc.bacnet.org";
pub const DIRECT_SUBPROTOCOL: &str = "dc.bsc.bacnet.org";

/// The library's provider with only `groups`, in that order.
pub fn provider(groups: Groups) -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        kx_groups: groups,
        ..default_provider()
    })
}

/// The key type of a site's CA and of every identity it issues (#2873).
/// P-256 is the default: the key of the required profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SiteKeys {
    /// ECDSA P-256; the CA signs with SHA-256.
    #[default]
    P256,
    /// ECDSA P-384; the CA signs with SHA-384.
    P384,
    /// RSA with a 3072-bit modulus; the CA signs with PKCS #1 and SHA-256.
    Rsa3072,
}

impl SiteKeys {
    /// A new key of this type, from the certificate library's generator.
    pub fn generate(self) -> KeyPair {
        match self {
            Self::P256 => KeyPair::generate(),
            Self::P384 => KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384),
            Self::Rsa3072 => {
                KeyPair::generate_rsa_for(&rcgen::PKCS_RSA_SHA256, rcgen::RsaKeySize::_3072)
            }
        }
        .unwrap()
    }
}

/// One site: a CA and identities it issues. Every identity names
/// `localhost` and 127.0.0.1, so any of them can serve.
pub struct Site {
    params: CertificateParams,
    key: KeyPair,
    keys: SiteKeys,
    pub ca: CertificateDer<'static>,
}

impl Site {
    pub fn new() -> Self {
        Self::with_keys(SiteKeys::default())
    }

    /// A site whose CA and identities all have keys of `keys`.
    pub fn with_keys(keys: SiteKeys) -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let key = keys.generate();
        let ca = params.self_signed(&key).unwrap().der().clone();
        Self {
            params,
            key,
            keys,
            ca,
        }
    }

    pub fn identity(&self) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let key = self.keys.generate();
        let cert = CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into()])
            .unwrap()
            .signed_by(&key, &Issuer::from_params(&self.params, &self.key))
            .unwrap();
        (
            cert.der().clone(),
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
    }

    pub fn node(&self) -> ScNodeTlsConfig {
        let (cert, key) = self.identity();
        ScNodeTlsConfig::from_der(vec![self.ca.clone()], vec![cert], key).unwrap()
    }

    pub fn node_under(&self, policy: ScKeyExchangePolicy) -> ScNodeTlsConfig {
        self.node().with_key_exchange_policy(policy).unwrap()
    }

    pub fn hub(&self) -> ScHubTlsConfig {
        let (cert, key) = self.identity();
        ScHubTlsConfig::from_der(vec![self.ca.clone()], vec![cert], key).unwrap()
    }

    pub fn hub_under(&self, policy: ScKeyExchangePolicy) -> ScHubTlsConfig {
        self.hub().with_key_exchange_policy(policy).unwrap()
    }

    pub fn roots(&self) -> Arc<RootCertStore> {
        let mut roots = RootCertStore::empty();
        roots.add(self.ca.clone()).unwrap();
        Arc::new(roots)
    }

    /// A plain rustls server with mutual TLS that accepts only `groups`.
    pub fn raw_server(&self, groups: Groups) -> Arc<rustls::ServerConfig> {
        let provider = provider(groups);
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            self.roots(),
            provider.clone(),
        )
        .build()
        .unwrap();
        let (cert, key) = self.identity();
        Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_client_cert_verifier(verifier)
                .with_single_cert(vec![cert], key)
                .unwrap(),
        )
    }

    /// A plain rustls client with a site certificate that offers only
    /// `groups`, in that order, with a key share for the first.
    pub fn raw_client(&self, groups: Groups) -> Arc<rustls::ClientConfig> {
        self.raw_clients(vec![groups]).remove(0)
    }

    /// Clients that differ only in their groups: one verifier, one identity
    /// and one session store, so a session one of them made is offered for
    /// resumption by the others.
    pub fn raw_clients(&self, offers: Vec<Groups>) -> Vec<Arc<rustls::ClientConfig>> {
        self.raw_clients_as(self.identity(), offers)
    }

    /// [`Self::raw_clients`] presenting `identity`, which another site may
    /// have issued: clients that trust this site and are not trusted by it.
    pub fn raw_clients_as(
        &self,
        (cert, key): (CertificateDer<'static>, PrivateKeyDer<'static>),
        offers: Vec<Groups>,
    ) -> Vec<Arc<rustls::ClientConfig>> {
        let default = Arc::new(default_provider());
        let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
            self.roots(),
            default.clone(),
        )
        .build()
        .unwrap();
        let identity = Arc::new(rustls::sign::SingleCertAndKey::from(
            rustls::sign::CertifiedKey::from_der(vec![cert], key, &default).unwrap(),
        ));
        let sessions = rustls::client::Resumption::in_memory_sessions(16);
        offers
            .into_iter()
            .map(|groups| {
                let mut config = rustls::ClientConfig::builder_with_provider(provider(groups))
                    .with_protocol_versions(&[&rustls::version::TLS13])
                    .unwrap()
                    .dangerous()
                    .with_custom_certificate_verifier(verifier.clone())
                    .with_client_cert_resolver(identity.clone());
                config.resumption = sessions.clone();
                Arc::new(config)
            })
            .collect()
    }
}

pub async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("a loopback step took more than 10 seconds")
}

/// Wait until `check` holds, polling: the hub counts and unregisters on its
/// own tasks, after the peer's side of an exchange is over.
pub async fn until<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    for _ in 0..1000 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never happened: {what}");
}

pub async fn start_hub(config: ScHubTlsConfig) -> ScHub {
    bounded(ScHub::start("127.0.0.1:0", config, HUB_VMAC, HUB_UUID))
        .await
        .unwrap()
}

pub async fn start_hub_with_tls_timeout(config: ScHubTlsConfig, tls: Duration) -> ScHub {
    let timeouts =
        ScHubHandshakeTimeouts::new(tls, Duration::from_secs(5), Duration::from_secs(5)).unwrap();
    bounded(ScHub::start_with_tls_config(
        "127.0.0.1:0",
        config,
        HUB_VMAC,
        HUB_UUID,
        timeouts,
    ))
    .await
    .unwrap()
}

pub fn url(addr: SocketAddr) -> String {
    format!("wss://127.0.0.1:{}", addr.port())
}

/// This stack's node dial: TLS and the WebSocket upgrade as a hub client.
pub async fn dial(
    addr: SocketAddr,
    tls: ScNodeTlsConfig,
) -> Result<TlsWebSocket, bacnet_types::error::Error> {
    bounded(TlsWebSocket::connect(&url(addr), tls)).await
}

/// The group a node's connection settled on.
pub fn group(ws: &TlsWebSocket) -> ScKeyExchangeGroup {
    ws.link_tls()
        .and_then(|tls| tls.key_exchange())
        .expect("a TLS connection names its group")
}

/// A plain rustls client's TLS handshake to `addr`.
pub async fn raw_dial(
    addr: SocketAddr,
    config: Arc<rustls::ClientConfig>,
) -> std::io::Result<ClientTls> {
    let tcp = bounded(TcpStream::connect(addr)).await.unwrap();
    tcp.set_nodelay(true).unwrap();
    let name = ServerName::try_from("127.0.0.1").unwrap();
    bounded(TlsConnector::from(config).connect(name, tcp)).await
}

/// What a plain rustls client's finished handshake settled on.
pub fn raw_outcome(tls: &ClientTls) -> (NamedGroup, HandshakeKind) {
    let session = tls.get_ref().1;
    (
        session.negotiated_key_exchange_group().unwrap().name(),
        session.handshake_kind().unwrap(),
    )
}

/// The hub-client WebSocket upgrade on a plain rustls client's stream. In
/// TLS 1.3 a client's handshake is over before the server has judged it, so
/// only an answered upgrade shows the server went on with the connection.
pub async fn upgrade(
    tls: ClientTls,
    addr: SocketAddr,
) -> Result<Peer, tokio_tungstenite::tungstenite::Error> {
    let request = tokio_tungstenite::tungstenite::client::ClientRequestBuilder::new(
        url(addr).parse().unwrap(),
    )
    .with_sub_protocol(HUB_SUBPROTOCOL);
    bounded(tokio_tungstenite::client_async(request, tls))
        .await
        .map(|(peer, _)| peer)
}

/// What a [`RawServer`] saw on one accepted connection.
#[derive(Debug)]
pub enum Seen {
    /// The TLS handshake finished on this group, with this kind.
    Tls(NamedGroup, HandshakeKind),
    /// The TLS handshake failed.
    TlsFailed(String),
    /// The WebSocket upgrade was answered.
    Upgraded,
}

/// A plain rustls server that answers the WebSocket upgrade with whichever
/// SC subprotocol was asked for and then holds the connection open.
pub struct RawServer {
    pub addr: SocketAddr,
    pub seen: mpsc::UnboundedReceiver<Seen>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for RawServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl RawServer {
    pub async fn next(&mut self) -> Seen {
        bounded(self.seen.recv()).await.expect("the server ended")
    }
}

pub async fn serve_raw(config: Arc<rustls::ServerConfig>) -> RawServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, seen) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        let mut held = tokio::task::JoinSet::new();
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            let (acceptor, tx) = (TlsAcceptor::from(config.clone()), tx.clone());
            held.spawn(async move {
                let tls = match acceptor.accept(tcp).await {
                    Ok(tls) => tls,
                    Err(error) => {
                        let _ = tx.send(Seen::TlsFailed(error.to_string()));
                        return;
                    }
                };
                let session = tls.get_ref().1;
                let _ = tx.send(Seen::Tls(
                    session.negotiated_key_exchange_group().unwrap().name(),
                    session.handshake_kind().unwrap(),
                ));
                use tokio_tungstenite::tungstenite::handshake::server::{
                    ErrorResponse, Request, Response,
                };
                #[allow(clippy::result_large_err)]
                let echo = |request: &Request,
                            mut response: Response|
                 -> Result<Response, ErrorResponse> {
                    if let Some(asked) = request.headers().get("Sec-WebSocket-Protocol") {
                        response
                            .headers_mut()
                            .insert("Sec-WebSocket-Protocol", asked.clone());
                    }
                    Ok(response)
                };
                let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(tls, echo).await else {
                    return;
                };
                let _ = tx.send(Seen::Upgraded);
                use futures_util::StreamExt;
                while let Some(Ok(_)) = ws.next().await {}
            });
        }
    });
    RawServer { addr, seen, task }
}

/// A TCP relay in front of `upstream` that passes the client's first TLS
/// record through `rewrite` and everything else through unchanged, in both
/// directions: a station on the network path. Returns its address and, per
/// connection, whether `rewrite` changed the record.
pub async fn tampering_relay(
    upstream: SocketAddr,
    rewrite: Rewrite,
) -> (SocketAddr, mpsc::UnboundedReceiver<bool>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, changed) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = listener.accept().await else {
                return;
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut server = TcpStream::connect(upstream).await.unwrap();
                let mut header = [0u8; 5];
                if client.read_exact(&mut header).await.is_err() {
                    return;
                }
                let mut record = header.to_vec();
                record.resize(
                    5 + usize::from(u16::from_be_bytes([header[3], header[4]])),
                    0,
                );
                if client.read_exact(&mut record[5..]).await.is_err() {
                    return;
                }
                let rewritten = rewrite(&record);
                let _ = tx.send(rewritten != record);
                if server.write_all(&rewritten).await.is_err() {
                    return;
                }
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            });
        }
    });
    (addr, changed)
}

/// Rebuild a ClientHello record without `groups` in its `supported_groups`
/// extension and without the key shares of `shares`. Byte surgery on the
/// cleartext first flight, with every length fixed up; no cryptography. With
/// both lists empty the record comes back byte for byte.
pub fn strip_client_hello(record: &[u8], groups: &[u16], shares: &[u16]) -> Vec<u8> {
    let u16_at =
        |bytes: &[u8], at: usize| usize::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]));
    assert_eq!(record[0], 22, "a handshake record");
    assert_eq!(record[5], 1, "a ClientHello");
    let body = &record[9..];
    // legacy_version, random, session id, cipher suites, compression.
    let mut at = 2 + 32;
    at += 1 + usize::from(body[at]);
    at += 2 + u16_at(body, at);
    at += 1 + usize::from(body[at]);
    let extensions_at = at;
    let end = at + 2 + u16_at(body, at);
    assert_eq!(
        end,
        body.len(),
        "extensions run to the end of the ClientHello"
    );
    at += 2;
    let mut extensions = Vec::new();
    while at < end {
        let (kind, len) = (u16_at(body, at), u16_at(body, at + 2));
        let data = &body[at + 4..at + 4 + len];
        at += 4 + len;
        let data = match kind {
            // supported_groups: a list of 2-byte groups.
            10 => {
                let kept: Vec<u8> = data[2..]
                    .chunks(2)
                    .filter(|group| !groups.contains(&u16::from_be_bytes([group[0], group[1]])))
                    .flatten()
                    .copied()
                    .collect();
                [&(kept.len() as u16).to_be_bytes()[..], &kept].concat()
            }
            // key_share: a list of (group, length, key).
            51 => {
                let (mut kept, mut entry) = (Vec::new(), 2);
                while entry < data.len() {
                    let size = 4 + u16_at(data, entry + 2);
                    if !shares.contains(&(u16_at(data, entry) as u16)) {
                        kept.extend_from_slice(&data[entry..entry + size]);
                    }
                    entry += size;
                }
                [&(kept.len() as u16).to_be_bytes()[..], &kept].concat()
            }
            _ => data.to_vec(),
        };
        extensions.extend_from_slice(&(kind as u16).to_be_bytes());
        extensions.extend_from_slice(&(data.len() as u16).to_be_bytes());
        extensions.extend_from_slice(&data);
    }
    let mut hello = body[..extensions_at].to_vec();
    hello.extend_from_slice(&(extensions.len() as u16).to_be_bytes());
    hello.extend_from_slice(&extensions);
    let mut out = vec![22, record[1], record[2]];
    out.extend_from_slice(&((hello.len() + 4) as u16).to_be_bytes());
    out.push(1);
    out.extend_from_slice(&(hello.len() as u32).to_be_bytes()[1..]);
    out.extend_from_slice(&hello);
    out
}
