//! Real TLS admission; only scheduling between listener and network is synthetic.
use bacnet_encoding::{
    apdu::{Apdu, ConfirmedRequest, decode_apdu, encode_apdu},
    npdu::{Npdu, NpduAddress, decode_npdu, encode_npdu},
};
use bacnet_endpoint::{Node, read_only_server};
use bacnet_objects::{database::ObjectDatabase, value_types::CharacterStringValueObject};
use bacnet_services::read_property::ReadPropertyRequest;
use bacnet_test_pki::{Ca, Spec};
use bacnet_test_support::bounded_for;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::{
    port::ReceivedNpdu,
    sc::{ScConnection, WebSocketPort},
    sc_frame::{decode_sc_message, encode_sc_message},
    sc_tls::{DirectAcceptConfig, DirectListener, ScNodeTlsConfig, TlsWebSocket},
    test_transport::TestTransport,
};
use bacnet_types::{
    enums::{ConfirmedServiceChoice, ObjectType, PropertyIdentifier},
    primitives::ObjectIdentifier,
};
use bytes::{Bytes, BytesMut};
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;

pub const PEER_MAC: [u8; 6] = [0x22; 6];
/// How long one step of the fixture may take: the bound these tests had
/// before the shared helpers (#2917), kept rather than widened, so none of
/// the node's own SC timers (its connect timeout and heartbeat, the timeout
/// on what it sends) could stand in for the step awaited.
pub const STEP: Duration = Duration::from_secs(3);
pub struct TestCa(Ca);
impl TestCa {
    pub fn new() -> Self {
        Self(Ca::new())
    }
    pub fn server_tls(&self) -> Arc<rustls::ServerConfig> {
        let leaf = self.0.leaf(Spec::names(["localhost"]));
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.0.der()).unwrap();
        let verifier = rustls::server::WebPkiClientVerifier::builder(Arc::new(roots))
            .build()
            .unwrap();
        Arc::new(
            rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                .with_client_cert_verifier(verifier)
                .with_single_cert(leaf.chain(), leaf.key().der())
                .unwrap(),
        )
    }
    pub fn tls(&self, name: &str) -> ScNodeTlsConfig {
        let leaf = self.0.leaf(Spec::names([name]));
        ScNodeTlsConfig::from_der(vec![self.0.der()], leaf.chain(), leaf.key().der()).unwrap()
    }
}
type Attributes = Arc<std::sync::Mutex<Vec<Vec<bacnet_transport::port::DataAttribute>>>>;

/// A port with MAC `[0xaa; 6]` fed by `incoming`, whose every send (either
/// kind) is decoded into `generic` and whose non-empty data attributes are
/// kept in `attributes`.
fn queued_port(
    incoming: mpsc::Receiver<ReceivedNpdu>,
    generic: mpsc::UnboundedSender<Npdu>,
    attributes: Attributes,
) -> TestTransport {
    TestTransport::builder()
        .local_mac(&[0xaa; 6])
        .inbound(incoming)
        .on_send(move |frame| {
            if !frame.attributes.is_empty() {
                attributes.lock().unwrap().push(frame.attributes);
            }
            generic.send(decode_npdu(frame.npdu).unwrap()).unwrap();
            async { Ok(()) }
        })
        .build()
}
pub struct Fixture {
    pub listener: DirectListener,
    admitted: mpsc::Receiver<ReceivedNpdu>,
    pub incoming: mpsc::Sender<ReceivedNpdu>,
    pub generic: mpsc::UnboundedReceiver<Npdu>,
    /// The data attributes of every ordinary send that carried some.
    pub attributes: Attributes,
    /// The socket of the peer connected last, for [`Self::peer`] to end.
    current: std::sync::Mutex<Option<Arc<TlsWebSocket>>>,
}
impl Fixture {
    pub async fn new(ca: &TestCa) -> (Self, TestTransport) {
        let (listener, admitted) = DirectListener::start(
            DirectAcceptConfig::new(
                "127.0.0.1:0".parse().unwrap(),
                [0xaa; 6],
                [9; 16],
                ca.tls("localhost"),
            )
            .with_max_established_peers(1),
        )
        .await
        .unwrap();
        let (incoming, rx) = mpsc::channel(32);
        let (generic, observed) = mpsc::unbounded_channel();
        let attributes = Attributes::default();
        (
            Self {
                listener,
                admitted,
                incoming,
                generic: observed,
                attributes: attributes.clone(),
                current: Default::default(),
            },
            queued_port(rx, generic, attributes),
        )
    }
    /// Connect with the certificate in `tls` under the usual VMAC and UUID.
    ///
    /// Only the certificate that holds a connection can replace it (#2954).
    /// A peer the listener refuses for that reason takes the claims the way
    /// another certificate can: the fixture closes the last peer's
    /// connection and dials again once the listener has let it go. Work
    /// the earlier peer had admitted stays queued in the fixture meanwhile.
    pub async fn peer(&self, tls: ScNodeTlsConfig, limits: Option<(u16, u16)>) -> Peer {
        let url = format!(
            "wss://localhost:{}/.bacnet/sc",
            self.listener.local_addr().port()
        );
        let mut connection = ScConnection::new(PEER_MAC, [7; 16]);
        if let Some((npdu, bvlc)) = limits {
            connection.max_apdu_length = npdu;
            connection.max_bvlc_length = bvlc;
        }
        // Real sockets: a wall-clock bound, so a slow runner cannot fail it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let ws = loop {
            let ws = bounded_for(STEP, TlsWebSocket::connect_direct(&url, tls.clone()))
                .await
                .unwrap();
            let mut wire = BytesMut::new();
            encode_sc_message(&mut wire, &connection.build_connect_request());
            ws.send(wire.freeze()).await.unwrap();
            let accept = decode_sc_message(&bounded_for(STEP, ws.recv()).await.unwrap()).unwrap();
            if connection.handle_connect_accept(&accept) {
                break Arc::new(ws);
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the listener never let the claims go"
            );
            let holder = self.current.lock().unwrap().take();
            if let Some(holder) = holder {
                let _ = bounded_for(STEP, holder.close(Some(1000))).await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        };
        *self.current.lock().unwrap() = Some(ws.clone());
        Peer { ws, connection }
    }
    pub async fn capture(
        &mut self,
        peer: &mut Peer,
        apdu: &Apdu,
        source: Option<NpduAddress>,
    ) -> ReceivedNpdu {
        let mut payload = BytesMut::new();
        encode_apdu(&mut payload, apdu).unwrap();
        let mut npdu = BytesMut::new();
        encode_npdu(
            &mut npdu,
            &Npdu {
                source,
                payload: payload.freeze(),
                ..Npdu::default()
            },
        )
        .unwrap();
        let mut wire = BytesMut::new();
        encode_sc_message(
            &mut wire,
            &peer
                .connection
                .build_direct_encapsulated_npdu(&npdu, &[])
                .unwrap(),
        );
        peer.ws.send(wire.freeze()).await.unwrap();
        let admitted = bounded_for(STEP, self.admitted.recv()).await.unwrap();
        assert!(admitted.provenance.direct_sc_identity().is_some());
        assert!(admitted.direct_response.is_some());
        admitted
    }
    pub async fn feed(&self, admitted: ReceivedNpdu) {
        self.incoming.send(admitted).await.unwrap();
    }
    pub async fn response(&mut self, peer: &Peer) -> (Npdu, Apdu) {
        let wire = bounded_for(STEP, async { tokio::select! {
            wire = peer.ws.recv() => wire.unwrap(),
            generic = self.generic.recv() => panic!("direct reply used ordinary egress: {generic:?}"),
        }}).await;
        let frame = decode_sc_message(&wire).unwrap();
        assert_eq!(
            frame.function,
            bacnet_transport::sc_frame::ScFunction::EncapsulatedNpdu
        );
        assert_eq!(frame.originating_vmac, None);
        assert_eq!(frame.destination_vmac, None);
        assert!(frame.data_options.is_empty());
        let npdu = decode_npdu(frame.payload).unwrap();
        let apdu = decode_apdu(npdu.payload.clone()).unwrap();
        (npdu, apdu)
    }
}
pub struct Peer {
    pub ws: Arc<TlsWebSocket>,
    connection: ScConnection,
}
pub fn confirmed(service: ConfirmedServiceChoice, invoke_id: u8, data: Bytes) -> Apdu {
    Apdu::ConfirmedRequest(ConfirmedRequest {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: true,
        max_segments: Some(2),
        max_apdu_length: 480,
        invoke_id,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: service,
        service_request: data,
    })
}
pub fn unsupported(invoke: u8) -> Apdu {
    confirmed(ConfirmedServiceChoice::from_raw(254), invoke, Bytes::new())
}
/// The endpoint's Device: a session with a server role runs a full server,
/// which serves the node's identity (#2617). It doesn't segment, so an
/// answer too long for the requester draws the Abort these tests send back
/// over each kind of reply path.
pub fn node() -> bacnet_endpoint::DeviceIdentity {
    bacnet_endpoint::DeviceIdentity::new(1001, 42)
        .unwrap()
        .with_segmentation(bacnet_types::enums::Segmentation::NO_SEGMENTATION)
}
pub fn csv_oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::CHARACTERSTRING_VALUE, 1).unwrap()
}
pub fn database(name: &str) -> ObjectDatabase {
    let mut db = ObjectDatabase::new();
    db.add(Box::new(CharacterStringValueObject::new(1, name).unwrap()))
        .unwrap();
    db
}
pub fn read_name(invoke: u8) -> Apdu {
    let mut payload = BytesMut::new();
    ReadPropertyRequest {
        object_identifier: csv_oid(),
        property_identifier: PropertyIdentifier::OBJECT_NAME,
        property_array_index: None,
    }
    .encode(&mut payload);
    confirmed(
        ConfirmedServiceChoice::READ_PROPERTY,
        invoke,
        payload.freeze(),
    )
}

impl Fixture {
    /// Both dispatchers finish prior inbound work before this response. Any stale
    /// reply on B or generic egress is observed before the barrier can succeed.
    pub async fn barrier(&mut self, peer: &mut Peer, invoke: u8) {
        let envelope = self.capture(peer, &unsupported(invoke), None).await;
        self.feed(envelope).await;
        let reply = self.response(peer).await.1;
        assert!(
            matches!(&reply, Apdu::Reject(r) if r.invoke_id == invoke),
            "unexpected reply before barrier {invoke}: {reply:?}"
        );
        assert!(self.generic.try_recv().is_err());
    }
}
pub enum Consumer {
    Client(Box<bacnet_client::client::BACnetClient<TestTransport>>),
    Endpoint(Box<Node<TestTransport>>),
}
impl Consumer {
    pub async fn start(client: bool, port: TestTransport) -> Self {
        if client {
            Self::Client(Box::new(
                bacnet_client::client::BACnetClient::start(Default::default(), port)
                    .await
                    .unwrap(),
            ))
        } else {
            let mut session = Node::builder(Prebuilt::new(port))
                .device(node())
                .database(database("original"))
                .server(read_only_server())
                .build()
                .await
                .unwrap();
            session.start().await.unwrap();
            Self::Endpoint(Box::new(session))
        }
    }
    pub async fn stop(&mut self) {
        match self {
            Self::Client(client) => client.stop().await.unwrap(),
            Self::Endpoint(session) => {
                session.stop().await.unwrap();
            }
        }
    }
}
pub fn routed() -> Option<NpduAddress> {
    Some(NpduAddress {
        network: 123,
        mac_address: bacnet_types::MacAddr::from_slice(&[3, 4, 5, 6, 7, 8]),
    })
}
