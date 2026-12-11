//! Routed source Audit bindings (#2371): the routed rule and the builders'
//! refusals, and a session whose recipient Device sits behind a
//! `BACnetRouter`, every link an in-memory loopback on paused time.
use super::*;
use crate::source_audit::routers::SourceRoute;
use crate::{Node, read_only_server};
use bacnet_endpoint_core::endpoint_ingress::EndpointApduDestination;
use bacnet_network::router::{BACnetRouter, RouterOptions, RouterPort, StartedRouter};
use bacnet_transport::link::{BipLink, MstpLink, Prebuilt, ScSocketLink};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_types::network_number::NetworkNumber;

/// The recipient Device's network, behind the router.
const REMOTE: u16 = 2;
/// The session's MAC on network 1.
const SESSION: [u8; 1] = [1];
/// The router's MAC on network 1.
const ROUTER_NEAR: [u8; 1] = [0xFE];
/// The router's MAC on network 2.
const ROUTER_FAR: [u8; 1] = [0xFD];
/// The recipient Device 999's MAC on network 2.
const STATION: [u8; 1] = [5];

fn denied<T>(result: Result<T, Error>) -> bool {
    matches!(
        result,
        Err(Error::Remote(bacnet_types::error::RemoteError::Error {
            class: ErrorClass::SERVICES,
            code: ErrorCode::SERVICE_REQUEST_DENIED,
        }))
    )
}

fn routed(network: u16, mac: &[u8]) -> Result<SourceRoutes, Error> {
    SourceRoutes::for_link(&[], other(&SESSION)).and_then(|routes| {
        routes.bind_routed(&[(
            oid(ObjectType::DEVICE, 999),
            network,
            MacAddr::from_slice(mac),
            false,
        )])
    })
}

/// Network 0 (an address's name for this network), the global network and
/// an empty or over-long DADR are refused; any other network and a DADR of
/// any length up to 18 octets, of whatever link, are taken.
#[test]
fn a_routed_binding_names_one_station_on_another_network() {
    for (network, mac) in [
        (0, &[5][..]),
        (0xFFFF, &[5]),
        (REMOTE, &[]),
        (REMOTE, &[5; 19]),
    ] {
        assert!(denied(routed(network, mac)), "{network} {mac:?}");
    }
    for (network, mac) in [(1, &[5][..]), (REMOTE, &[5; 18]), (0xFFFE, &[0xFF; 6])] {
        assert!(routed(network, mac).is_ok(), "{network} {mac:?}");
    }
    // One Device, one route: a routed binding can't repeat a direct one.
    let device = oid(ObjectType::DEVICE, 999);
    assert!(
        SourceRoutes::for_link(&[(device, MacAddr::from_slice(&[4]))], other(&SESSION))
            .unwrap()
            .bind_routed(&[(device, REMOTE, MacAddr::from_slice(&STATION), false)])
            .is_err()
    );
}

/// A routed binding resolves to its network and MAC. Once the session's own
/// number is that network, it is a station on this link, by the link's
/// unicast rule: a MAC of another length there has no route.
#[test]
fn a_routed_binding_on_this_network_goes_direct() {
    let recipient = BACnetRecipient::Device(oid(ObjectType::DEVICE, 999));
    for (mac, local) in [(&STATION[..], Some(&STATION[..])), (&[5, 5][..], None)] {
        let mut routes = routed(REMOTE, mac).unwrap();
        assert_eq!(
            routes.resolve(&recipient),
            Some(SourceRoute::Routed {
                network: REMOTE,
                mac: MacAddr::from_slice(mac),
                one_station: false,
            })
        );
        let number = bacnet_network::network_number::LocalNetworkNumber::default();
        number.publish(NetworkNumber::configured(REMOTE).unwrap());
        routes.finalize(other(&SESSION), number);
        assert_eq!(
            routes.resolve(&recipient),
            local.map(|mac| SourceRoute::Direct(MacAddr::from_slice(mac)))
        );
    }
}

/// Every builder refuses a routed binding to the global network before
/// its link is opened.
#[test]
fn the_builders_check_routed_bindings() {
    let device = oid(ObjectType::DEVICE, 999);
    for network in [REMOTE, 0xFFFF] {
        let mac = MacAddr::from_slice(&STATION);
        let (socket, _hub) = bacnet_transport::sc::LoopbackWebSocket::pair();
        let sc = reporting(ScSocketLink::new(socket, [2; 6], [0x11; 16]))
            .source_audit_routed_device_binding(device, network, mac.clone())
            .prepare()
            .map(drop)
            .map_err(Error::from);
        let (line, _peer) = LoopbackSerial::pair();
        let mstp = reporting(MstpLink::new(line, 3))
            .source_audit_routed_device_binding(device, network, mac.clone())
            .prepare()
            .map(drop)
            .map_err(Error::from);
        let bip = reporting(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST))
            .source_audit_routed_device_binding(device, network, mac)
            .prepare()
            .map(drop)
            .map_err(Error::from);
        let expected = network == REMOTE;
        for (link, result) in [("SC", sc), ("MS/TP", mstp), ("B/IP", bip)] {
            assert_eq!(result.is_ok(), expected, "{link} {network}");
        }
    }
}

/// A node refuses a routed binding to the global network on a prebuilt
/// link too, whose own address the build learns only once it is opened.
/// (Before #2617 PR 5b the session's start refused it; the build checks
/// the bindings against the opened link now.)
#[tokio::test(start_paused = true)]
async fn a_session_refuses_a_routed_binding_to_the_global_network() {
    let (transport, _peer) = LoopbackTransport::pair(SESSION.to_vec(), ROUTER_NEAR.to_vec());
    let built = reporting(Prebuilt::new(transport))
        .source_audit_routed_device_binding(
            oid(ObjectType::DEVICE, 999),
            0xFFFF,
            MacAddr::from_slice(&STATION),
        )
        .build()
        .await
        .map(drop);
    assert!(denied(built.map_err(Error::from)));
}

/// The session on network 1, a `BACnetRouter` between networks 1 and 2,
/// and Device 999 as station 5 on network 2.
struct Site {
    session: Node<LoopbackTransport>,
    router: BACnetRouter,
    peer: NetworkLayer<LoopbackTransport>,
    rx: bacnet_network::layer::ApduReceiver,
    /// The MAC of each unicast the session sends; a broadcast adds none.
    unicasts: tokio::sync::mpsc::UnboundedReceiver<MacAddr>,
    /// The Who-Is probes the station received ([`Site::receive`]).
    probes: usize,
}

impl Site {
    /// The session's Reporter records `operations`, confirmed or not, to
    /// Device 999, bound behind the router.
    async fn start(confirmed: bool, operations: &[AuditOperation]) -> Self {
        let requests = RequestSettings::new()
            .with_apdu_timeout(std::time::Duration::from_secs(1))
            .with_apdu_retries(0);
        Self::start_with(confirmed, operations, requests).await
    }

    /// [`Site::start`], with the node's `requests`. The node runs a full
    /// server that lets any peer write and carries out ReinitializeDevice.
    async fn start_with(
        confirmed: bool,
        operations: &[AuditOperation],
        requests: RequestSettings,
    ) -> Self {
        let (mut near, router_near) =
            LoopbackTransport::pair(SESSION.to_vec(), ROUTER_NEAR.to_vec());
        let unicasts = near.record_unicast_destinations();
        let (router_far, station) = LoopbackTransport::pair(ROUTER_FAR.to_vec(), STATION.to_vec());
        let ports = vec![
            RouterPort::new(router_near, 1),
            RouterPort::new(router_far, REMOTE),
        ];
        let StartedRouter { router, .. } = BACnetRouter::start(ports, RouterOptions::new())
            .await
            .unwrap();
        let mut flags = AuditOperationFlags::empty();
        for operation in operations {
            flags.insert(*operation);
        }
        let mut db = provisioned();
        db.get_mut(&selected())
            .unwrap()
            .audit_reporter_mut()
            .unwrap()
            .configure(
                AuditLevel::AUDIT_ALL,
                flags,
                confirmed,
                None,
                BACnetPriorityFilter::empty(),
                None,
            )
            .unwrap();
        let mut session = Node::builder(Prebuilt::new(near))
            .device(crate::DeviceIdentity::new(123, 42).unwrap())
            .requests(requests)
            .database(db)
            .server(
                allowing()
                    .on_reinitialize(|_, _| Ok(()))
                    .dcc_policy(bacnet_server::server::DccPolicy::LegacyPermissive),
            )
            .source_audit_reporter(selected())
            .source_audit_routed_device_binding(
                oid(ObjectType::DEVICE, 999),
                REMOTE,
                MacAddr::from_slice(&STATION),
            )
            .build()
            .await
            .unwrap();
        session.start().await.unwrap();
        let mut peer = NetworkLayer::new(station);
        let rx = peer.start().await.unwrap();
        Self {
            session,
            router,
            peer,
            rx,
            unicasts,
            probes: 0,
        }
    }

    /// The router the session has learned for network 2.
    fn learned(&self) -> Option<MacAddr> {
        self.session
            .source_recipient
            .as_ref()
            .unwrap()
            .routes
            .routers()
            .router(REMOTE)
    }

    /// The next APDU the peer receives: through the router, from the
    /// session. A Who-Is, which a check of the router sends the station
    /// through it (#2831), is passed over and counted.
    async fn receive(&mut self) -> ReceivedApdu {
        loop {
            let received = bounded_for(WAIT, self.rx.recv()).await.unwrap();
            let source = received.source_network.clone().unwrap();
            assert_eq!(source.mac_address.as_slice(), SESSION);
            assert_eq!(received.source_mac.as_slice(), ROUTER_FAR);
            if received.apdu.as_ref() == [0x10, 0x08] {
                self.probes += 1;
                continue;
            }
            return received;
        }
    }

    /// Wait until the session's router queries have learned the router: the
    /// router alone answers two of them a minute apart, each waiting the
    /// three seconds a step waits at least.
    async fn learns_the_router(&self) {
        let two_queries = Duration::from_secs(70);
        wait_until_for(
            two_queries,
            "the router queries learn the router",
            async || self.learned().is_some(),
        )
        .await;
        assert_eq!(self.learned().as_deref(), Some(&ROUTER_NEAR[..]));
    }

    /// Send `pdu` from the peer to the session, through the router.
    async fn send(&self, pdu: Apdu, expecting_reply: bool) {
        let mut bytes = BytesMut::new();
        encode_apdu(&mut bytes, &pdu).unwrap();
        self.peer
            .send_apdu_routed(
                &bytes,
                1,
                &SESSION,
                &ROUTER_FAR,
                expecting_reply,
                NetworkPriority::Normal,
            )
            .await
            .unwrap();
    }

    /// The station restricts the session's initiation (`true`) or enables
    /// it again with a DeviceCommunicationControl under `invoke_id`, which
    /// the session's server takes without a password, and the answer
    /// comes back.
    async fn dcc(&mut self, restricted: bool, invoke_id: u8) {
        let enable_disable = if restricted {
            bacnet_types::enums::EnableDisable::DISABLE_INITIATION
        } else {
            bacnet_types::enums::EnableDisable::ENABLE
        };
        let mut service = BytesMut::new();
        bacnet_services::device_mgmt::DeviceCommunicationControlRequest {
            time_duration: None,
            enable_disable,
            password: None,
        }
        .encode(&mut service)
        .unwrap();
        let request = Apdu::ConfirmedRequest(ConfirmedRequest {
            segmented: false,
            more_follows: false,
            segmented_response_accepted: false,
            max_segments: None,
            max_apdu_length: 480,
            invoke_id,
            sequence_number: None,
            proposed_window_size: None,
            service_choice: ConfirmedServiceChoice::DEVICE_COMMUNICATION_CONTROL,
            service_request: service.freeze(),
        });
        self.send(request, true).await;
        let answer = decode_apdu(self.receive().await.apdu).unwrap();
        assert!(
            matches!(&answer, Apdu::SimpleAck(ack) if ack.invoke_id == invoke_id),
            "{answer:?}"
        );
    }

    async fn acknowledge(&self, invoke_id: u8) {
        let ack = Apdu::SimpleAck(SimpleAck {
            invoke_id,
            service_choice: ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
        });
        self.send(ack, false).await;
    }

    /// The unicasts the session has sent so far.
    fn sent_unicasts(&mut self) -> Vec<MacAddr> {
        std::iter::from_fn(|| self.unicasts.try_recv().ok()).collect()
    }

    async fn stop(mut self) {
        self.session.stop().await.unwrap();
        self.peer.stop().await.unwrap();
        self.router.stop().await.unwrap();
    }
}

/// The Reporter's records reach Device 999 behind the router: the first
/// with the link's broadcast MAC, since no router is known yet, which has
/// the session ask its router query; the router's answer teaches it the
/// router (#2831). The record of the peer's routed ReinitializeDevice, the
/// SimpleAck and the next local report then all go to the router as
/// unicasts. Each record names its requester, or this device for a local
/// reset.
#[tokio::test(start_paused = true)]
async fn a_reporter_records_resets_to_a_device_behind_a_router() {
    let mut site = Site::start(false, &[AuditOperation::DEVICE_RESET]).await;
    let this_device = BACnetRecipient::Device(oid(ObjectType::DEVICE, 123));
    site.session.report_device_reset_local().await.unwrap();
    let (first, _) = notification(&site.receive().await, false);
    assert_eq!(first.operation, AuditOperation::DEVICE_RESET);
    assert_eq!(first.source_device, this_device);
    assert!(site.sent_unicasts().is_empty(), "no router was known yet");
    site.learns_the_router().await;

    let mut service = BytesMut::new();
    bacnet_services::device_mgmt::ReinitializeDeviceRequest {
        reinitialized_state: ReinitializedState::WARMSTART,
        password: None,
    }
    .encode(&mut service)
    .unwrap();
    let request = Apdu::ConfirmedRequest(ConfirmedRequest {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 480,
        invoke_id: 3,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: ConfirmedServiceChoice::REINITIALIZE_DEVICE,
        service_request: service.freeze(),
    });
    site.send(request, true).await;
    let (mut record, mut acked) = (None, false);
    while record.is_none() || !acked {
        let received = site.receive().await;
        match decode_apdu(received.apdu.clone()).unwrap() {
            Apdu::SimpleAck(ack) if ack.invoke_id == 3 => acked = true,
            Apdu::UnconfirmedRequest(_) => record = Some(notification(&received, false).0),
            other => panic!("unexpected {other:?}"),
        }
    }
    let peers = record.unwrap();
    assert_eq!(peers.operation, AuditOperation::DEVICE_RESET);
    assert_eq!(
        peers.source_device,
        BACnetRecipient::Address(BACnetAddress {
            network_number: REMOTE,
            mac_address: MacAddr::from_slice(&STATION),
        })
    );
    assert_eq!(peers.invoke_id, Some(3));
    assert_eq!(site.learned().as_deref(), Some(&ROUTER_NEAR[..]));

    site.session.report_device_reset_local().await.unwrap();
    let (local, _) = notification(&site.receive().await, false);
    assert_eq!(local.source_device, this_device);
    assert_eq!(local.invoke_id, None);
    assert_eq!(local.target_device, this_device);
    let sent = site.sent_unicasts();
    assert_eq!(sent.len(), 3, "the record, the SimpleAck, the local record");
    assert!(sent.iter().all(|mac| mac.as_slice() == ROUTER_NEAR));
    site.stop().await;
}

/// A confirmed record's answer comes back through the router naming Device
/// 999's network and MAC and completes the record; it teaches nothing, the
/// session's router query does (#2831). A record through that router that
/// gets no answer fails as a direct one does, setting COMMUNICATION_FAILURE,
/// and the router is kept: silence starts a check of it, which finds it
/// still answering the query, so the next record goes through it and its
/// answer clears the failure.
#[tokio::test(start_paused = true)]
async fn a_confirmed_routed_record_keeps_its_router_and_fails_like_a_direct_one() {
    let mut site = Site::start(true, &[AuditOperation::DEVICE_RESET]).await;
    for (round, answer) in [(0, true), (1, false), (2, true)] {
        site.session.report_device_reset_local().await.unwrap();
        let (record, invoke) = notification(&site.receive().await, true);
        assert_eq!(record.operation, AuditOperation::DEVICE_RESET);
        let unicasts = site.sent_unicasts();
        // Round 2 may carry the check's Who-Is through the router too.
        if round == 0 {
            assert!(unicasts.is_empty(), "no router was known yet");
        } else {
            assert!(!unicasts.is_empty(), "round {round}");
            assert!(unicasts.iter().all(|mac| mac.as_slice() == ROUTER_NEAR));
        }
        let site = &site;
        if answer {
            site.acknowledge(invoke.unwrap()).await;
            wait_until_for(WAIT, "the answer completes the record", async || {
                reliability(&site.session).await == Reliability::NO_FAULT_DETECTED.to_raw()
            })
            .await;
        } else {
            let failed = Reliability::COMMUNICATION_FAILURE.to_raw();
            wait_until_for(Duration::from_secs(10), "no answer fails it", async || {
                reliability(&site.session).await == failed
            })
            .await;
        }
        site.learns_the_router().await;
    }
    // The silent round started a check: a Who-Is to the station through the
    // router, which found the router still answering the router query.
    tokio::time::sleep(WAIT).await;
    while let Ok(received) = site.rx.try_recv() {
        if received.apdu.as_ref() == [0x10, 0x08] {
            site.probes += 1;
        }
    }
    assert_eq!(site.probes, 1);
    site.stop().await;
}

/// Records lost for want of resources count toward one AUDITING_FAILURE
/// summary, as for a direct recipient, and set COMMUNICATION_FAILURE. The
/// summary goes to Device 999 behind the router.
#[tokio::test(start_paused = true)]
async fn lost_routed_records_are_counted_and_summarized_there() {
    let operations = [
        AuditOperation::DEVICE_RESET,
        AuditOperation::AUDITING_FAILURE,
    ];
    let mut site = Site::start(false, &operations).await;
    let owner = Arc::clone(site.session.server().unwrap().notification_pool());
    let permits: Vec<_> = (0..64).map(|_| owner.try_admit_audit().unwrap()).collect();
    for _ in 0..2 {
        site.session.report_device_reset_local().await.unwrap();
    }
    assert_eq!(
        reliability(&site.session).await,
        Reliability::COMMUNICATION_FAILURE.to_raw()
    );
    assert!(site.rx.try_recv().is_err());
    drop(permits);
    let (summary, _) = notification(&site.receive().await, false);
    assert_eq!(summary.operation, AuditOperation::AUDITING_FAILURE);
    let mut count = BytesMut::new();
    bacnet_encoding::primitives::encode_app_unsigned(&mut count, 2);
    assert_eq!(summary.current_value, Some(count.to_vec()));
    let session = &site.session;
    wait_until_for(WAIT, "the summary clears the failure", async || {
        reliability(session).await == Reliability::NO_FAULT_DETECTED.to_raw()
    })
    .await;
    site.stop().await;
}

/// An audited read of a station behind a router is recorded: the request
/// goes routed, as every routed confirmed request must name one station
/// (#1278), and its record names the station by its network and MAC.
#[tokio::test(start_paused = true)]
async fn an_audited_read_of_a_routed_station_names_its_network() {
    let mut site = Site::start(false, &[AuditOperation::READ]).await;
    let client = site.session.client().unwrap();
    let read = tokio::spawn(async move {
        client
            .read_property(
                &bacnet_client::client::Station::routed(&ROUTER_NEAR, REMOTE, &STATION),
                target(),
                PropertyIdentifier::PRESENT_VALUE,
                None,
            )
            .await
    });
    let request = site.receive().await;
    let (invoke, rp) = read_request(&request);
    site.send(ack(invoke, &rp), false).await;
    assert!(read.await.unwrap().is_ok());
    let (record, _) = notification(&site.receive().await, false);
    assert_eq!(record.operation, AuditOperation::READ);
    assert_eq!(record.invoke_id, Some(invoke));
    assert_eq!(
        record.target_device,
        BACnetRecipient::Address(BACnetAddress {
            network_number: REMOTE,
            mac_address: MacAddr::from_slice(&STATION),
        })
    );
    site.stop().await;
}

/// A peer's Reject or Error came back through the known router: the record
/// fails, setting COMMUNICATION_FAILURE, but the router stays, so the next
/// record goes to it as a unicast. Nothing but two checks of the session's
/// own replaces it (#2831).
#[tokio::test(start_paused = true)]
async fn a_refused_record_keeps_its_router() {
    let mut site = Site::start(true, &[AuditOperation::DEVICE_RESET]).await;
    site.session.report_device_reset_local().await.unwrap();
    let (_, invoke) = notification(&site.receive().await, true);
    site.acknowledge(invoke.unwrap()).await;
    site.learns_the_router().await;
    for refusal in ["Reject", "Error", "none"] {
        site.session.report_device_reset_local().await.unwrap();
        let (_, invoke) = notification(&site.receive().await, true);
        let invoke_id = invoke.unwrap();
        assert_eq!(site.sent_unicasts(), [MacAddr::from_slice(&ROUTER_NEAR)]);
        let (answer, expected) = match refusal {
            "Reject" => (
                Apdu::Reject(RejectPdu {
                    invoke_id,
                    reject_reason: RejectReason::OTHER,
                }),
                Reliability::COMMUNICATION_FAILURE,
            ),
            "Error" => (
                Apdu::Error(ErrorPdu {
                    invoke_id,
                    service_choice: ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
                    error_class: ErrorClass::SERVICES,
                    error_code: ErrorCode::OTHER,
                    error_data: Bytes::new(),
                }),
                Reliability::COMMUNICATION_FAILURE,
            ),
            _ => (
                Apdu::SimpleAck(SimpleAck {
                    invoke_id,
                    service_choice: ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
                }),
                Reliability::NO_FAULT_DETECTED,
            ),
        };
        site.send(answer, false).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(
            reliability(&site.session).await,
            expected.to_raw(),
            "{refusal}"
        );
        assert_eq!(
            site.learned().as_deref(),
            Some(&ROUTER_NEAR[..]),
            "{refusal}"
        );
    }
    site.stop().await;
}

/// Nothing that arrives from a network teaches its router (#2831): not an
/// answer from there that no lease of the session's holds, nor a request
/// from there, which the server takes and answers through the station it
/// came from. With no record to send, the session asks no router query.
#[tokio::test(start_paused = true)]
async fn no_request_or_answer_teaches_the_router() {
    let mut site = Site::start(false, &[AuditOperation::READ]).await;
    let stray = Apdu::SimpleAck(SimpleAck {
        invoke_id: 99,
        service_choice: ConfirmedServiceChoice::WRITE_PROPERTY,
    });
    site.send(stray, false).await;
    let mut service = BytesMut::new();
    bacnet_services::read_property::ReadPropertyRequest {
        object_identifier: oid(ObjectType::DEVICE, 123),
        property_identifier: PropertyIdentifier::OBJECT_NAME,
        property_array_index: None,
    }
    .encode(&mut service);
    let request = Apdu::ConfirmedRequest(ConfirmedRequest {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 480,
        invoke_id: 4,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: ConfirmedServiceChoice::READ_PROPERTY,
        service_request: service.freeze(),
    });
    site.send(request, true).await;
    let answer = decode_apdu(site.receive().await.apdu).unwrap();
    assert!(matches!(answer, Apdu::ComplexAck(ack) if ack.invoke_id == 4));
    // The answer went back to the station the request came through.
    assert_eq!(site.sent_unicasts(), [MacAddr::from_slice(&ROUTER_NEAR)]);
    tokio::time::sleep(WAIT).await;
    assert_eq!(
        site.learned(),
        None,
        "a request or a stray answer taught it"
    );
    site.stop().await;
}

/// A site whose session reads the station behind the router: the site, the
/// read, its invoke ID and its request. (Before #2617 PR 5b this session
/// was client-only; a node that reports source Audit serves its Device.)
async fn client_only_read() -> (
    Site,
    tokio::task::JoinHandle<Result<(), Error>>,
    u8,
    ReadPropertyRequest,
) {
    let requests = RequestSettings::new()
        .with_apdu_timeout(std::time::Duration::from_secs(1))
        .with_apdu_retries(0);
    let operations = [AuditOperation::READ];
    let mut site = Site::start_with(false, &operations, requests).await;
    assert_eq!(site.learned(), None);
    let client = site.session.client().unwrap();
    let read = tokio::spawn(async move {
        client
            .read_property(
                &bacnet_client::client::Station::routed(&ROUTER_NEAR, REMOTE, &STATION),
                target(),
                PropertyIdentifier::PRESENT_VALUE,
                None,
            )
            .await
            .map(|_| ())
    });
    let request = site.receive().await;
    let (invoke, rp) = read_request(&request);
    (site, read, invoke, rp)
}

/// A session's read of the station there is answered through the router
/// and teaches nothing; the record of that read goes by broadcast, and the
/// session's router query learns the router (#2831). (Before #2617 PR 5b
/// this ran on a client-only session, whose own dispatch took the answers.)
#[tokio::test(start_paused = true)]
async fn a_client_only_session_learns_the_router_only_by_its_query() {
    let (mut site, read, invoke, rp) = Box::pin(client_only_read()).await;
    site.send(ack(invoke, &rp), false).await;
    assert!(read.await.unwrap().is_ok());
    let (record, _) = notification(&site.receive().await, false);
    assert_eq!(record.operation, AuditOperation::READ);
    assert_eq!(
        site.sent_unicasts(),
        [MacAddr::from_slice(&ROUTER_NEAR)],
        "only the read itself: the record went by broadcast"
    );
    site.learns_the_router().await;
    site.stop().await;
}

#[path = "source_routed_change_tests.rs"]
mod change;

#[path = "source_routed_segmented_tests.rs"]
mod segmented;

#[path = "source_routed_broadcast_tests.rs"]
mod broadcast_forms;

#[path = "source_routed_reject_tests.rs"]
mod reject;
