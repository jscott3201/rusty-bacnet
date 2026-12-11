use super::*;
use crate::sc_tls::boxed;
use bacnet_test_pki::{Ca, Spec};
use std::time::Duration;

pub(super) type ClientWs = WebSocketStream<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>;

/// How long the hub tests' waits may take on the wall clock: dev's bound
/// before the shared helpers (#2917), and under the hub's default 10 s
/// handshake budgets, which would otherwise end a stuck connection inside
/// a wait and pass a test whose refusal or close never came. Under a paused
/// clock the waits hold time still, so no budget fires inside them.
pub(super) const UNDER_THE_HUB_BUDGETS: Duration = Duration::from_secs(5);

/// [`bacnet_test_support::poll_io_for`] at [`UNDER_THE_HUB_BUDGETS`]: keeps
/// a paused Tokio clock from auto-advancing while real loopback I/O waits
/// for the reactor.
#[track_caller]
pub(super) fn poll_io<F: IntoFuture>(future: F) -> impl Future<Output = F::Output> {
    bacnet_test_support::poll_io_for(UNDER_THE_HUB_BUDGETS, future)
}

/// Lets the tasks that the last clock advance woke run before a test checks
/// that a deadline has not fired yet. The current-thread runtime polls the
/// test body before tasks woken in the same scheduler pass, so a check made
/// straight after `advance` cannot see an expiry. Each yield lets the queued
/// tasks run once; one is enough for a hub deadline expiry today, and the
/// rest leave room.
pub(super) async fn settle() {
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
}

/// [`bacnet_test_support::spin_until_for`] at [`UNDER_THE_HUB_BUDGETS`] for
/// the hub tests' plain checks, `until!(|| check)`: a failure names the test
/// line that waited and the check, as written there.
macro_rules! until {
    ($predicate:expr) => {{
        let predicate = $predicate;
        bacnet_test_support::spin_until_for(
            $crate::sc_hub::deadline_test_support::UNDER_THE_HUB_BUDGETS,
            concat!("`", stringify!($predicate), "`"),
            async move || predicate(),
        )
    }};
}
pub(super) use until;

/// Binds the address a stopped hub listened on, the tests' proof that the hub
/// closed its listener. The port is free in between, so another process can
/// take it first (#1095). `None` means one did, and the test goes again from
/// its first start, where the hub gets a fresh port; the last run keeps the
/// bind's error, so a hub that really kept its listener fails every run.
///
/// Tokio sets SO_REUSEADDR on this bind on Unix, which bounds what it shows
/// there:
/// - It binds beside connections the hub accepted on the port, established or
///   in TIME_WAIT, so it proves the listener is gone but not that every
///   connection is; the tests check connections from the peer side.
/// - On macOS only an unconnected socket at this exact address refuses it. A
///   socket another process holds on the wildcard address, or a connection
///   using the port, does not: that is the macOS shadowing that
///   `bip::bbmd_start_tests::start_on_free_port` describes, with the roles
///   swapped. Such a holder goes unnoticed and the run passes, which hides no
///   hub fault, since the hub's own listener sat on this exact address and
///   would still refuse the bind.
pub(super) async fn rebind(address: SocketAddr, attempt: usize) -> Option<TcpListener> {
    match TcpListener::bind(address).await {
        Ok(listener) => Some(listener),
        Err(err) if crate::port_ownership::lost_port(attempt, &err) => None,
        Err(err) => panic!("the stopped hub released {address}: {err}"),
    }
}

/// The close frame the hub sends when it ends a connection on purpose,
/// other than by shutting down: status 1000 and no reason (#2463). Built
/// here, not from the hub's own helper, so a test of the hub cannot agree
/// with a broken helper.
pub(super) fn closed_normally() -> Message {
    closed_with(tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Normal)
}

/// The close frame of the hub's graceful shutdown: status 1001, the hub
/// going away, and no reason (#2463).
pub(super) fn closed_going_away() -> Message {
    closed_with(tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Away)
}

fn closed_with(
    code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode,
) -> Message {
    Message::Close(Some(tokio_tungstenite::tungstenite::protocol::CloseFrame {
        code,
        reason: "".into(),
    }))
}

pub(super) fn request(vmac: Vmac, uuid: DeviceUuid) -> Message {
    let mut wire = crate::sc_frame::connect_test_support::valid_connect(6, vmac);
    wire[10..26].copy_from_slice(&uuid);
    Message::Binary(wire.into())
}

pub(super) struct DeadlinePeer {
    // `sink` before `ws`, as in `ControlledPeer`: once the served task has
    // ended, a dropped peer closes the hub's end first, so its TIME_WAIT
    // stays on the port `TestTls::pair` shares (#2055).
    pub sink: Arc<Mutex<WsSink>>,
    pub ws: ClientWs,
    pub deadline: Arc<super::deadlines::ConnectDeadline>,
    pub task: JoinHandle<()>,
    pub active: Arc<std::sync::atomic::AtomicUsize>,
}

impl DeadlinePeer {
    pub async fn new(clients: Clients, duration: Duration) -> Self {
        let (server, ws, address, accepted) = TestTls::new().pair().await;
        let verified_leaf = super::certificate_bindings::VerifiedLeaf::from_verified_chain(
            server.get_ref().get_ref().1.peer_certificates(),
        );
        let (write, read) = server.split();
        let sink = Arc::new(Mutex::new(write));
        let deadline = Arc::new(super::deadlines::ConnectDeadline::new(accepted + duration));
        let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let admission = super::connection::Admission::new(active.clone(), Duration::from_secs(10));
        // Direct-harness pair performs real mutual TLS with a CA-verified
        // client certificate; only the accept-loop path is bypassed.
        let runtime = Arc::new(super::admission::AdmissionRuntime::default());
        let operation = super::deadlines::serve(
            super::context::PeerConnection {
                addr: address,
                read,
                write: sink.clone(),
                verified_leaf,
                tls: None,
            },
            super::context::HubConnectionContext {
                hub: ([0x10; 6], [0x10; 16]),
                clients,
                admission: runtime,
                graceful: super::tasks::Tasks::new().graceful_ctx(),
                timing: super::timing::HubTiming::new(super::ScHubProbePolicy::default()),
            },
            deadline.clone(),
            || {},
        );
        let task = tokio::spawn(async move {
            let _admission = admission;
            operation.await;
        });
        Self {
            sink,
            ws,
            deadline,
            task,
            active,
        }
    }

    pub async fn next(&mut self) -> Message {
        poll_io(self.ws.next()).await.unwrap().unwrap()
    }
}

impl Drop for DeadlinePeer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) struct TestTls {
    pub acceptor: TlsAcceptor,
    pub hub_config: ScHubTlsConfig,
    pub client: Arc<rustls::ClientConfig>,
    pub node: crate::sc_tls::ScNodeTlsConfig,
    /// The loopback listener every [`TestTls::pair`] accepts on, bound by the
    /// first one. One listener rather than one per pair, so a test's
    /// connections share its port, and a hub end that closes first leaves
    /// its TIME_WAIT on that one port instead of on a port per connection.
    /// Windows keeps a TIME_WAIT port out of use for two minutes by default,
    /// and the matrix tests open hundreds of pairs each; a fresh listener per
    /// pair ran the Windows job out of ephemeral ports (WSAENOBUFS, #2055).
    /// The mutex also keeps two pairs from taking each other's connection.
    listener: Mutex<Option<TcpListener>>,
}

impl TestTls {
    pub async fn pair(
        &self,
    ) -> (
        WebSocketStream<TlsStream>,
        ClientWs,
        SocketAddr,
        tokio::time::Instant,
    ) {
        let mut listener = self.listener.lock().await;
        if listener.is_none() {
            *listener = Some(TcpListener::bind("127.0.0.1:0").await.unwrap());
        }
        let listener = listener.as_ref().unwrap();
        let address = listener.local_addr().unwrap();
        // The handshakes are boxed here and in `websocket`: tests poll on a
        // 2 MiB test thread, and unboxed, these futures put about 100 KB more
        // in each caller's frame (#953).
        let server = boxed(|| async {
            let (tcp, peer) = listener.accept().await.unwrap();
            crate::sc_tls::disable_nagle(&tcp); // as the hub's accept does
            let tls = self.acceptor.accept(tcp).await.unwrap();
            #[allow(clippy::result_large_err)]
            let ws = tokio_tungstenite::accept_hdr_async(tls, |_: &_, mut response: tokio_tungstenite::tungstenite::handshake::server::Response| {
                response.headers_mut().insert("Sec-WebSocket-Protocol", crate::sc_frame::BACNET_SC_HUB_SUBPROTOCOL.parse().unwrap());
                Ok(response)
            }).await.unwrap();
            (ws, peer, tokio::time::Instant::now())
        });
        let ((server, peer, accepted), client) =
            tokio::join!(server, boxed(|| self.websocket(address)));
        (server, client, peer, accepted)
    }

    pub async fn websocket(
        &self,
        address: SocketAddr,
    ) -> WebSocketStream<tokio_rustls::client::TlsStream<tokio::net::TcpStream>> {
        let tcp = crate::port_ownership::connect_loopback(address).await;
        let tls = boxed(|| self.connect_tls(tcp)).await;
        let request = tokio_tungstenite::tungstenite::client::ClientRequestBuilder::new(
            format!("wss://localhost:{}", address.port())
                .parse()
                .unwrap(),
        )
        .with_sub_protocol(crate::sc_frame::BACNET_SC_HUB_SUBPROTOCOL);
        boxed(|| tokio_tungstenite::client_async(request, tls))
            .await
            .unwrap()
            .0
    }

    pub async fn connect_tls(
        &self,
        tcp: tokio::net::TcpStream,
    ) -> tokio_rustls::client::TlsStream<tokio::net::TcpStream> {
        // Like production SC sockets (#900): with Nagle on, a test that sends
        // two messages before reading waits on the hub's delayed ACK.
        tcp.set_nodelay(true).unwrap();
        tokio_rustls::TlsConnector::from(self.client.clone())
            .connect(
                rustls::pki_types::ServerName::try_from("localhost").unwrap(),
                tcp,
            )
            .await
            .unwrap()
    }

    pub fn new() -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let ca = Ca::new();
        let server_cert = ca.leaf(Spec::names(["localhost"]));
        let client_cert = ca.leaf(Spec::names(["bacnet-client"]));
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca.der()).unwrap();
        let verifier = rustls::server::WebPkiClientVerifier::builder(Arc::new(roots.clone()))
            .build()
            .unwrap();
        let server = rustls::ServerConfig::builder()
            .with_client_cert_verifier(verifier)
            .with_single_cert(server_cert.chain(), server_cert.key().der())
            .unwrap();
        let client = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_client_auth_cert(client_cert.chain(), client_cert.key().der())
            .unwrap();
        Self {
            acceptor: TlsAcceptor::from(Arc::new(server)),
            hub_config: ScHubTlsConfig::from_der(
                vec![ca.der()],
                server_cert.chain(),
                server_cert.key().der(),
            )
            .unwrap(),
            client: Arc::new(client),
            node: crate::sc_tls::ScNodeTlsConfig::from_der(
                vec![ca.der()],
                client_cert.chain(),
                client_cert.key().der(),
            )
            .unwrap(),
            listener: Mutex::new(None),
        }
    }
}

/// Raises this process's soft descriptor limit so a test can hold `needed`
/// sockets at once. The limit is process-wide and libtest runs sibling tests
/// in the same process, so headroom is reserved for them too. A hard limit
/// that is too low fails here instead of as EMFILE in some later socket call.
#[cfg(unix)]
pub(super) fn reserve_descriptors(needed: nix::sys::resource::rlim_t) {
    use nix::sys::resource::{Resource, getrlimit, rlim_t, setrlimit};

    const SIBLING_HEADROOM: rlim_t = 1024;
    let (soft, hard) = getrlimit(Resource::RLIMIT_NOFILE).expect("getrlimit");
    let wanted = needed.saturating_add(SIBLING_HEADROOM);
    if soft >= wanted {
        return;
    }
    // Raising the soft limit up to the hard limit needs no privilege.
    let raised = wanted.min(hard);
    setrlimit(Resource::RLIMIT_NOFILE, raised, hard).expect("setrlimit");
    assert!(
        raised >= needed,
        "test needs {needed} descriptors but the hard limit is {hard}"
    );
}

#[cfg(not(unix))]
pub(super) fn reserve_descriptors(_needed: u64) {}
