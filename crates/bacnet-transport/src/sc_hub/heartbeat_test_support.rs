use super::heartbeat::HeartbeatIo;
use super::*;
use crate::sc_tls::boxed;
use std::time::Duration;
use tokio_tungstenite::tungstenite::{Error, client::ClientRequestBuilder};

type ClientWs = WebSocketStream<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>;
type AckHook = Arc<std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>>;

pub(super) struct LiveClient {
    pub ws: ClientWs,
    pub clients: Clients,
    pub vmac: Vmac,
    pub ack_observed: Arc<Notify>,
    pub after_ack: AckHook,
    pub reader: JoinHandle<()>,
}

impl Drop for LiveClient {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl LiveClient {
    pub async fn open(clients: Clients, vmac: Vmac) -> Self {
        boxed(|| Self::open_with(clients, vmac, Arc::default())).await
    }

    /// [`Self::open`], served under `admission`, which several connections
    /// may share as a hub's do.
    pub async fn open_with(
        clients: Clients,
        vmac: Vmac,
        admission: Arc<super::admission::AdmissionRuntime>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        boxed(|| Self::open_on(&listener, clients, vmac, admission)).await
    }

    /// [`Self::open_with`], accepting on `listener`, which a test that opens
    /// many clients one after another can share. When the hub's end closes
    /// first, its TIME_WAIT then stays on the shared port rather than taking
    /// one per client; Windows keeps such a port out of use for two minutes
    /// by default (#2055).
    pub async fn open_on(
        listener: &TcpListener,
        clients: Clients,
        vmac: Vmac,
        admission: Arc<super::admission::AdmissionRuntime>,
    ) -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(signing_key.serialize_der());
        let server = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key.into())
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.der().clone()).unwrap();
        let client = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let address = listener.local_addr().unwrap();
        let url = format!("wss://localhost:{}", address.port());
        let request = ClientRequestBuilder::new(url.parse().unwrap())
            .with_sub_protocol(crate::sc_frame::BACNET_SC_HUB_SUBPROTOCOL);
        // Both handshakes are boxed: tests poll on a 2 MiB test thread, and
        // unboxed, these futures put about 200 KB more in this frame and each
        // test's (#953).
        let accept = boxed(|| async {
            let (tcp, addr) = listener.accept().await.unwrap();
            crate::sc_tls::disable_nagle(&tcp); // as the hub's accept does
            let tls = TlsAcceptor::from(Arc::new(server))
                .accept(tcp)
                .await
                .unwrap();
            // Tungstenite requires the concrete (unboxed) handshake error response.
            #[allow(clippy::result_large_err)]
            let ws = tokio_tungstenite::accept_hdr_async(tls, |_: &_, mut response: tokio_tungstenite::tungstenite::handshake::server::Response| {
                response.headers_mut().insert("Sec-WebSocket-Protocol", crate::sc_frame::BACNET_SC_HUB_SUBPROTOCOL.parse().unwrap());
                Ok(response)
            }).await.unwrap();
            (ws, addr)
        });
        // Dialled like production SC sockets: tokio-rustls, then the upgrade.
        let dial = boxed(|| async {
            let tcp = crate::port_ownership::connect_loopback(address).await;
            crate::sc_tls::disable_nagle(&tcp);
            let tls = tokio_rustls::TlsConnector::from(Arc::new(client))
                .connect(
                    rustls::pki_types::ServerName::try_from("localhost").unwrap(),
                    tcp,
                )
                .await
                .unwrap();
            tokio_tungstenite::client_async(request, tls).await
        });
        let ((server, peer_addr), client) =
            tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(accept, dial) })
                .await
                .unwrap();
        let (write, read) = server.split();
        let sink = Arc::new(Mutex::new(write));
        let ack_observed = Arc::new(Notify::new());
        let after_ack: AckHook = Arc::new(std::sync::Mutex::new(None));
        let reader = tokio::spawn({
            let clients = clients.clone();
            let sink = sink.clone();
            let observed = ack_observed.clone();
            let after_ack = after_ack.clone();
            async move {
                handle_client_observed(
                    peer_addr,
                    ([0x10; 6], [0x10; 16]),
                    read,
                    sink,
                    clients,
                    admission,
                    move || {
                        if let Some(hook) = after_ack.lock().unwrap().take() {
                            hook();
                        }
                        observed.notify_one();
                    },
                )
                .await;
            }
        });
        Self {
            ws: client.unwrap().0,
            clients,
            vmac,
            ack_observed,
            after_ack,
            reader,
        }
    }

    pub async fn connect(clients: Clients, vmac: Vmac) -> Self {
        let mut live = boxed(|| Self::open(clients, vmac)).await;
        let mut request = frame(ScFunction::ConnectRequest, 1);
        let mut payload = Vec::from(vmac);
        payload.extend_from_slice(&[vmac[0]; 16]);
        payload.extend_from_slice(&1476u16.to_be_bytes());
        payload.extend_from_slice(&1476u16.to_be_bytes());
        request.payload = Bytes::from(payload);
        live.send(request).await;
        assert_eq!(live.recv().await.function, ScFunction::ConnectAccept);
        live
    }

    pub async fn send(&mut self, message: ScMessage) {
        let mut buf = BytesMut::new();
        encode_sc_message(&mut buf, &message);
        self.ws
            .send(Message::Binary(buf.to_vec().into()))
            .await
            .unwrap();
    }

    pub async fn recv(&mut self) -> ScMessage {
        match tokio::time::timeout(Duration::from_secs(2), self.ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
        {
            Message::Binary(data) => decode_sc_message(&data).unwrap(),
            other => panic!("expected binary frame, got {other:?}"),
        }
    }

    pub async fn ack(&mut self, id: u16) {
        self.send(frame(ScFunction::HeartbeatAck, id)).await;
        tokio::time::timeout(Duration::from_secs(2), self.ack_observed.notified())
            .await
            .unwrap();
    }

    pub async fn idle(&self) {
        self.clients
            .lock()
            .await
            .get(&self.vmac)
            .unwrap()
            .last_activity
            .store(0, Ordering::Release);
    }

    pub async fn sink(&self) -> Arc<Mutex<WsSink>> {
        self.clients
            .lock()
            .await
            .get(&self.vmac)
            .unwrap()
            .sink
            .clone()
    }

    pub async fn expect_closed(&mut self) {
        let result = tokio::time::timeout(Duration::from_secs(2), self.ws.next())
            .await
            .expect("reader must release socket");
        assert!(
            matches!(result, None | Some(Err(_)) | Some(Ok(Message::Close(_)))),
            "{result:?}"
        );
    }
}

pub(super) fn clients() -> Clients {
    Arc::new(super::client::ClientRegistry::default())
}

pub(super) fn frame(function: ScFunction, message_id: u16) -> ScMessage {
    ScMessage {
        function,
        message_id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::new(),
    }
}

pub(super) struct ClockIo(pub AtomicU64);

impl HeartbeatIo for ClockIo {
    fn policy(&self) -> ScHubProbePolicy {
        ack_bound_policy()
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
    async fn send(&self, sink: &mut WsSink, frame: Message) -> Result<(), Error> {
        sink.send(frame).await
    }
}

pub(super) struct GatedIo {
    pub now: AtomicU64,
    pub sent: Notify,
    pub release: Notify,
    pub fail: AtomicBool,
}

impl GatedIo {
    pub fn new(now: u64) -> Arc<Self> {
        Arc::new(Self {
            now: AtomicU64::new(now),
            sent: Notify::new(),
            release: Notify::new(),
            fail: AtomicBool::new(false),
        })
    }
}

impl HeartbeatIo for GatedIo {
    fn policy(&self) -> ScHubProbePolicy {
        ack_bound_policy()
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::Acquire)
    }
    async fn send(&self, sink: &mut WsSink, frame: Message) -> Result<(), Error> {
        sink.send(frame).await?;
        self.sent.notify_one();
        self.release.notified().await;
        if self.fail.load(Ordering::Acquire) {
            Err(Error::ConnectionClosed)
        } else {
            Ok(())
        }
    }
}

// Controlled sweeps in these fixtures use t=100s. Give real handler activity
// the same monotonic epoch, rather than mixing elapsed ticks with Unix time.
pub(super) fn probe_runtime() -> super::timing::HubTiming {
    super::timing::HubTiming {
        origin: tokio::time::Instant::now() - Duration::from_secs(100),
        policy: ack_bound_policy(),
        relay_send_budget: Duration::from_secs(5),
        control_rate: crate::sc::ScControlRateLimit::default(),
    }
}

/// The default probe policy with its liveness bound cut to the ACK age, so
/// the first unanswered probe retires, as before #2141. The sweep fixtures
/// here test ACK matching, generations and retirement races at t=100s/106s,
/// not the liveness bound, which `probe_liveness_tests` covers.
pub(super) fn ack_bound_policy() -> ScHubProbePolicy {
    let policy = ScHubProbePolicy::default();
    policy.with_liveness_bound(policy.ack_age()).unwrap()
}
