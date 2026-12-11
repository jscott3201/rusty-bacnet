// `#[tokio::test]` polls on the test thread, whose stack is 2 MiB. Each
// fixture step boxes the futures it awaits, so a test body's debug-build poll
// frame holds pointers rather than every step's whole future: unboxed, these
// tests needed 1 to 1.2 MiB of stack in a macOS debug build (#953).
use crate::server::heap_futures::boxed;
use crate::server::*;
use bacnet_encoding::apdu::decode_apdu;
use bacnet_encoding::npdu::{Npdu, decode_npdu, encode_npdu};
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_services::device_mgmt::DeviceCommunicationControlRequest;
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_test_pki::{Ca, Leaf, Spec, Usage};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::sc::ScTransport;
use bacnet_transport::sc_hub::{ScHub, ScHubHandshakeTimeouts, ScHubTlsConfig};
use bacnet_transport::sc_tls::{ScNodeTlsConfig, TlsWebSocket};
use bacnet_types::enums::EnableDisable;
use futures_util::FutureExt;
use std::panic::AssertUnwindSafe;
use tokio_rustls::rustls;

pub(super) const SERVER: [u8; 6] = [2, 0, 0, 0, 0, 1];
pub(super) const PEERS: [[u8; 6]; 2] = [[2, 0, 0, 0, 0, 2], [2, 0, 0, 0, 0, 3]];
pub(super) const PASSWORD: &str = "test-only-dcc";
/// How long a step may take in these tests: their bound before the shared
/// helpers (#2917). It is under the hub's default 10 s handshake budgets, so
/// a refused socket has to be refused rather than let go at its budget, and
/// it is the short whole-case bound the DCC rate test relies on.
const STEP: Duration = Duration::from_secs(5);

/// [`bacnet_test_support::bounded_for`] at [`STEP`].
#[track_caller]
pub(super) fn bounded<F: IntoFuture>(future: F) -> impl Future<Output = F::Output> {
    bacnet_test_support::bounded_for(STEP, future)
}

type Transport = ScTransport<TlsWebSocket>;
type Server = BACnetServer<Transport>;

// All keys stay in memory. Each endpoint has its own key/certificate, including
// the BACnet server (a TLS client of the hub). No permissive verifier is used.
pub(super) struct Certificates {
    pub hub: ScHubTlsConfig,
    pub clients: Vec<ScNodeTlsConfig>,
    /// Trusts the hub, and offers no client certificate.
    pub missing: Arc<rustls::ClientConfig>,
    /// Offers a client leaf of an impostor of the hub's CA: the CA's name on
    /// a key of its own.
    pub namesake: Arc<rustls::ClientConfig>,
    /// Offers a client leaf of a CA the hub does not trust.
    pub stranger: Arc<rustls::ClientConfig>,
    /// Offers a client leaf of the hub's CA, and trusts no hub certificate.
    pub wrong_server_trust: Arc<rustls::ClientConfig>,
}

impl Certificates {
    pub fn new() -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let ca = Ca::new();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca.der()).unwrap();
        let peer = |ca: &Ca, name: &str| ca.leaf(Spec::names([name]).usage(Usage::ClientAuth));
        let client = |leaf: Leaf, roots: rustls::RootCertStore| {
            let config =
                rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                    .with_root_certificates(roots)
                    .with_client_auth_cert(leaf.chain(), leaf.key().der())
                    .unwrap();
            Arc::new(config)
        };
        let hub = ca.leaf(Spec::names(["127.0.0.1"]).usage(Usage::ServerAuth));
        let mut certs = vec![hub.der()];
        let hub = ScHubTlsConfig::from_der(vec![ca.der()], hub.chain(), hub.key().der()).unwrap();
        let clients = (0..3)
            .map(|index| {
                let leaf = peer(&ca, &format!("peer-{index}"));
                assert!(
                    !certs.contains(&leaf.der()),
                    "endpoint certificates must differ"
                );
                certs.push(leaf.der());
                ScNodeTlsConfig::from_der(vec![ca.der()], leaf.chain(), leaf.key().der()).unwrap()
            })
            .collect();
        let missing =
            rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                .with_root_certificates(roots.clone())
                .with_no_client_auth();
        Self {
            hub,
            clients,
            missing: Arc::new(missing),
            namesake: client(peer(&ca.impostor(), "namesake-peer"), roots.clone()),
            stranger: client(peer(&Ca::new(), "stranger-peer"), roots),
            wrong_server_trust: client(
                peer(&ca, "wrong-server-trust"),
                rustls::RootCertStore::empty(),
            ),
        }
    }
}

pub(super) struct Peer {
    transport: Transport,
    receiver: Option<mpsc::Receiver<ReceivedNpdu>>,
    next_invoke: u8,
}

#[derive(Default)]
pub(super) struct Fixture {
    hub: Option<ScHub>,
    pub server: Option<Server>,
    peers: Vec<Peer>,
    pub url: String,
}

impl Fixture {
    pub fn server(&self) -> &Server {
        self.server.as_ref().unwrap()
    }

    pub async fn hub(&mut self, certs: &Certificates) {
        let hub = bounded(boxed(|| {
            ScHub::start_with_tls_config(
                "127.0.0.1:0",
                certs.hub.clone(),
                [2, 0, 0, 0, 0, 9],
                [9; 16], // Fixed test-only hosting device identity.
                ScHubHandshakeTimeouts::default(),
            )
        }))
        .await
        .unwrap();
        self.url = format!("wss://127.0.0.1:{}", hub.local_addr().unwrap().port());
        self.hub = Some(hub);
    }

    pub async fn start(&mut self, certs: &Certificates, builder: sc_builder::ScServerBuilder) {
        let mut db = ObjectDatabase::new();
        db.add(Box::new(
            DeviceObject::new(DeviceConfig {
                identity: bacnet_objects::DeviceIdentity::new(123, 0)
                    .expect("valid Device identity"),
                ..Default::default()
            })
            .unwrap(),
        ))
        .unwrap();
        let builder = builder
            .device(bacnet_objects::DeviceIdentity::new(123, 0).unwrap())
            .hub_url(&self.url)
            .tls_config(certs.clients[0].clone())
            .vmac(SERVER)
            .device_uuid(sc_builder::TEST_DEVICE_UUID)
            .database(db);
        self.server = Some(bounded(boxed(|| builder.build())).await.unwrap());
        for (index, vmac) in PEERS.into_iter().enumerate() {
            let tls = certs.clients[index + 1].clone();
            let ws = bounded(boxed(|| TlsWebSocket::connect(&self.url, tls)))
                .await
                .unwrap();
            // Register ownership before the cancellable SC handshake.
            self.peers.push(Peer {
                transport: ScTransport::new(ws, vmac).with_device_uuid([index as u8 + 1; 16]),
                receiver: None,
                next_invoke: 1,
            });
            let peer = self.peers.last_mut().unwrap();
            peer.receiver = Some(bounded(boxed(|| peer.transport.start())).await.unwrap());
            // start() awaits ConnectAccept; ReadProperty proves end-to-end service
            // dispatch, not merely TLS admission or a timeout interpreted as denial.
            boxed(|| self.read_property(index)).await;
        }
    }

    pub async fn exchange(
        &mut self,
        peer: usize,
        service: ConfirmedServiceChoice,
        data: Bytes,
        source: Option<NpduAddress>,
    ) -> (u8, Apdu) {
        let peer = &mut self.peers[peer];
        let invoke = peer.next_invoke;
        peer.next_invoke = invoke.checked_add(1).unwrap();
        let mut payload = BytesMut::new();
        encode_apdu(
            &mut payload,
            &Apdu::ConfirmedRequest(ConfirmedRequestPdu {
                segmented: false,
                more_follows: false,
                segmented_response_accepted: false,
                max_segments: None,
                max_apdu_length: 480,
                invoke_id: invoke,
                sequence_number: None,
                proposed_window_size: None,
                service_choice: service,
                service_request: data,
            }),
        )
        .unwrap();
        let mut wire = BytesMut::new();
        encode_npdu(
            &mut wire,
            &Npdu {
                expecting_reply: true,
                source: source.clone(),
                payload: payload.freeze(),
                ..Default::default()
            },
        )
        .unwrap();
        bounded(boxed(|| peer.transport.send_unicast(&wire, &SERVER)))
            .await
            .unwrap();
        let response = bounded(boxed(|| async {
            loop {
                let incoming = peer
                    .receiver
                    .as_mut()
                    .unwrap()
                    .recv()
                    .await
                    .expect("SC receive closed");
                let npdu = decode_npdu(incoming.npdu).unwrap();
                let apdu = decode_apdu(npdu.payload).unwrap();
                if matches!(apdu, Apdu::UnconfirmedRequest(_)) {
                    continue;
                }
                assert_eq!(incoming.source_mac.as_slice(), SERVER);
                assert!(!incoming.link_layer_group);
                assert_eq!(
                    npdu.destination, source,
                    "routed reply must retain final destination"
                );
                return apdu;
            }
        }))
        .await;
        (invoke, response)
    }

    pub async fn read_property(&mut self, peer: usize) {
        let object_identifier = ObjectIdentifier::new(ObjectType::DEVICE, 123).unwrap();
        let mut data = BytesMut::new();
        ReadPropertyRequest {
            object_identifier,
            property_identifier: PropertyIdentifier::OBJECT_IDENTIFIER,
            property_array_index: None,
        }
        .encode(&mut data);
        let (id, response) = boxed(|| {
            self.exchange(
                peer,
                ConfirmedServiceChoice::READ_PROPERTY,
                data.freeze(),
                None,
            )
        })
        .await;
        let Apdu::ComplexAck(ack) = response else {
            panic!("expected ReadProperty ACK, got {response:?}")
        };
        assert_eq!(ack.invoke_id, id);
        assert_eq!(ack.service_choice, ConfirmedServiceChoice::READ_PROPERTY);
        let value = ReadPropertyACK::decode(&ack.service_ack).unwrap();
        assert_eq!(value.object_identifier, object_identifier);
        assert_eq!(
            value.property_identifier,
            PropertyIdentifier::OBJECT_IDENTIFIER
        );
        assert_eq!(value.property_array_index, None);
        // Independent application ObjectIdentifier tag + device(8), instance123.
        assert_eq!(value.property_value, [0xc4, 0x02, 0x00, 0x00, 0x7b]);
    }

    pub async fn dcc(
        &mut self,
        peer: usize,
        mode: EnableDisable,
        duration: Option<u16>,
        password: Option<&str>,
        source: Option<NpduAddress>,
        expected: Outcome,
    ) {
        let mut data = BytesMut::new();
        DeviceCommunicationControlRequest {
            time_duration: duration,
            enable_disable: mode,
            password: password.map(str::to_owned),
        }
        .encode(&mut data)
        .unwrap();
        let before = self.server().dcc_outcome_counters();
        let (id, response) = boxed(|| {
            self.exchange(
                peer,
                ConfirmedServiceChoice::DEVICE_COMMUNICATION_CONTROL,
                data.freeze(),
                source,
            )
        })
        .await;
        let mut after = before;
        let error = match expected {
            Outcome::Accepted => {
                after.accepted_total += 1;
                None
            }
            Outcome::Policy => {
                after.policy_denied_total += 1;
                Some((ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED))
            }
            Outcome::Password => {
                after.password_failure_total += 1;
                Some((ErrorClass::SECURITY, ErrorCode::PASSWORD_FAILURE))
            }
            Outcome::Deprecated => {
                after.deprecated_denied_total += 1;
                Some((ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED))
            }
        };
        if let Some((class, code)) = error {
            let Apdu::Error(pdu) = response else {
                panic!("expected DCC Error, got {response:?}")
            };
            assert_eq!(pdu.invoke_id, id);
            assert_eq!(
                pdu.service_choice,
                ConfirmedServiceChoice::DEVICE_COMMUNICATION_CONTROL
            );
            assert_eq!((pdu.error_class, pdu.error_code), (class, code));
        } else {
            let Apdu::SimpleAck(pdu) = response else {
                panic!("expected DCC SimpleACK, got {response:?}")
            };
            assert_eq!(pdu.invoke_id, id);
            assert_eq!(
                pdu.service_choice,
                ConfirmedServiceChoice::DEVICE_COMMUNICATION_CONTROL
            );
        }
        assert_eq!(self.server().dcc_outcome_counters(), after);
    }

    /// Stops every owner, and says whether each stop finished, and what
    /// rebinding the hub's freed port gave.
    async fn stop(&mut self) -> (bool, std::io::Result<()>) {
        // Attempt every owner's joined stop even when another cleanup fails.
        let mut clean = true;
        for peer in &mut self.peers {
            clean &= matches!(
                tokio::time::timeout(Duration::from_secs(5), boxed(|| peer.transport.stop())).await,
                Ok(Ok(()))
            );
        }
        if let Some(server) = &mut self.server {
            clean &= matches!(
                tokio::time::timeout(Duration::from_secs(5), boxed(|| server.stop())).await,
                Ok(Ok(()))
            );
        }
        let mut released = Ok(());
        if let Some(hub) = &mut self.hub {
            let address = hub.local_addr().unwrap();
            clean &= tokio::time::timeout(Duration::from_secs(5), boxed(|| hub.stop()))
                .await
                .is_ok();
            // A successful stop releases the listener before returning.
            released = tokio::net::TcpListener::bind(address).await.map(drop);
        }
        (clean, released)
    }
}

pub(super) enum Outcome {
    Accepted,
    Policy,
    Password,
    Deprecated,
}

/// Runs `test` on a fresh fixture, then stops it and rebinds the hub's
/// freed port. Another process can take that port first, so a lost port runs
/// the test again, and one the hub kept fails on the last run (#1419).
pub(super) async fn run(test: impl AsyncFn(&mut Fixture)) {
    let test = &test;
    crate::server::port_retry::rerun_on_lost_port(async || {
        let mut fixture = Fixture::default();
        let body = &mut fixture;
        let result = AssertUnwindSafe(boxed(move || test(body)))
            .catch_unwind()
            .await;
        let (clean, released) = boxed(|| fixture.stop()).await;
        assert!(clean, "SC fixture failed joined cleanup");
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
        released
    })
    .await;
}
