//! Source Audit records follow the same rule (#1403). Once the session knows
//! its network's number, an Audit_Notification_Recipient address naming that
//! number is a station on this link: records go to its MAC with no DNET, and
//! an audited read routed to that network is audited as the direct read it
//! is. An address on another network, or one naming this network while the
//! number is unknown, still has no route.
use super::*;
use bacnet_objects::audit::AuditReporterObject;
use bacnet_server::server::__endpoint_NotificationTransactions as NotificationTransactions;
use bacnet_services::audit::AuditNotificationRequest;
use bacnet_types::bitstring::{AuditOperationFlags, BACnetPriorityFilter};
use bacnet_types::constructed::{BACnetAddress, BACnetAuditNotification, BACnetRecipient};
use bacnet_types::enums::{AuditLevel, AuditOperation, UnconfirmedServiceChoice};

/// Where the bound Device recipient the session starts with is, and where
/// the tests move the recipient to.
const SINK: u8 = 5;
const NEW_SINK: u8 = 6;

fn address(network: u16, station: u8) -> BACnetRecipient {
    BACnetRecipient::Address(BACnetAddress {
        network_number: network,
        mac_address: mac(station),
    })
}

/// A started source session that reports READ operations, unconfirmed, to
/// Device 999 bound at `SINK`, and has learned `THIS_NETWORK` or no number
/// at all. It serves Device 123 with the read-only server: before #2617 PR
/// 5b these cases ran on a client-only session and on one of both roles
/// alike, and a node that reports now always serves its Device.
async fn source(learned: bool) -> Endpoint {
    source_reporting_to(
        learned,
        BACnetRecipient::Device(oid(ObjectType::DEVICE, 999)),
    )
    .await
}

/// [`source`], with `recipient` provisioned as the one it starts with.
async fn source_reporting_to(learned: bool, recipient: BACnetRecipient) -> Endpoint {
    let mut endpoint = unstarted_source(recipient, None).await;
    endpoint.start(learned).await;
    endpoint
}

/// The source session [`source_reporting_to`] starts. With `port_number`,
/// it registers a B/IP Network Port configured with that network number,
/// which is the session's number from startup.
async fn unstarted_source(recipient: BACnetRecipient, port_number: Option<u16>) -> Endpoint {
    let device = oid(ObjectType::DEVICE, 123);
    let mut identity = crate::DeviceIdentity::new(123, 42).unwrap();
    if let Some(number) = port_number {
        identity = identity
            .with_bip_port(2, number.into(), *host(SELF).ip(), PORT)
            .unwrap();
    }
    let mut db = identity.build_database().unwrap();
    db.get_mut(&device)
        .unwrap()
        .device_authority_internal()
        .unwrap()
        .provision_audit_recipient(recipient)
        .unwrap();
    let mut reporter = AuditReporterObject::new(1, "Source").unwrap();
    reporter
        .audit_reporter_mut()
        .expect("an Audit Reporter")
        .configure(
            AuditLevel::AUDIT_ALL,
            AuditOperationFlags::from_bits(1).unwrap(),
            false,
            None,
            BACnetPriorityFilter::empty(),
            None,
        )
        .unwrap();
    db.add(Box::new(reporter)).unwrap();
    let mut endpoint = Endpoint::built(false, |node| {
        let node = node
            .device(identity)
            .database(db)
            .server(crate::read_only_server())
            .source_audit_reporter(oid(ObjectType::AUDIT_REPORTER, 1));
        match port_number {
            Some(_) => node.registered_network_port(oid(ObjectType::NETWORK_PORT, 2)),
            None => node,
        }
    })
    .await;
    endpoint
        .session
        .source_audit_bindings
        .push((oid(ObjectType::DEVICE, 999), host(SINK)));
    endpoint
}

/// The pool the node's source Audit sends its records through: its
/// server's, as a node that reports serves. (Before #2617 PR 5b a
/// client-only session had a pool of its own.)
fn pool<T: TransportPort + 'static>(session: &Node<T>) -> &Arc<NotificationTransactions> {
    session
        .server()
        .expect("a serving node")
        .notification_pool()
}

impl Endpoint {
    /// Take the clock from the node's database once it has started, so
    /// its records carry sequence numbers, as on a Device without a wall
    /// clock. (Before #2617 PR 5b these cases ran on a client-only session,
    /// which had no server to give its database a clock.)
    async fn unclocked(&self) {
        let db = self.session.database.as_ref().unwrap();
        db.write().await.set_clock_reader(None);
    }
}

/// The unconfirmed Audit record in `sent`, checked to have gone straight to
/// `station` with no DNET.
fn record(sent: Sent, station: u8) -> BACnetAuditNotification {
    assert_eq!(sent.link, mac(station), "sent to the recipient itself");
    let npdu = decode_npdu(sent.npdu).unwrap();
    assert_eq!(npdu.destination, None, "sent with no DNET");
    let Apdu::UnconfirmedRequest(pdu) = decode_apdu(npdu.payload).unwrap() else {
        panic!("an unconfirmed notification")
    };
    assert_eq!(
        pdu.service_choice,
        UnconfirmedServiceChoice::UNCONFIRMED_AUDIT_NOTIFICATION
    );
    let mut request = AuditNotificationRequest::decode(&pdu.service_request).unwrap();
    assert_eq!(request.notifications.len(), 1);
    request.notifications.remove(0)
}

/// Complete the audited read the session sends next, sent straight to the
/// peer, and return the record it gave `station`.
async fn audited_read(
    endpoint: &mut Endpoint,
    destination: Station,
    station: u8,
) -> BACnetAuditNotification {
    let read = endpoint.read(destination);
    let (route, request) = endpoint.request().await;
    assert_eq!(route, local(PEER));
    endpoint
        .deliver_apdu(ack(&request, 5), mac(PEER), None)
        .await;
    let answer = bounded_for(STEP, read).await.unwrap().unwrap();
    assert_eq!(answer.property_value, [0x21, 5]);
    let audit = record(endpoint.next().await, station);
    assert_eq!(audit.operation, AuditOperation::READ);
    assert_eq!(audit.invoke_id, Some(request.invoke_id));
    assert_eq!(audit.target_device, address(0, PEER));
    audit
}

#[tokio::test(start_paused = true)]
async fn source_records_for_an_address_on_this_network_go_without_a_dnet() {
    let mut endpoint = source(true).await;
    let next = address(THIS_NETWORK, NEW_SINK);
    bounded_for(STEP, endpoint.session.write_audit_recipient(Some(next)))
        .await
        .unwrap();
    // The change is reported to the old recipient and to the new one.
    let mut pair = [endpoint.next().await, endpoint.next().await];
    pair.sort_by_key(|sent| sent.link.to_vec());
    let [old, new] = pair;
    assert_eq!(record(old, SINK), record(new, NEW_SINK));
    // A read routed to this network goes to the peer itself and is
    // audited to the new recipient like any direct read.
    audited_read(&mut endpoint, routed_read(THIS_NETWORK), NEW_SINK).await;
    endpoint.stop().await;
}

#[tokio::test(start_paused = true)]
async fn source_routes_refuse_an_address_on_another_network_but_audit_a_routed_read() {
    for learned in [true, false] {
        let mut endpoint = source(learned).await;
        let network = if learned {
            REMOTE_NETWORK
        } else {
            THIS_NETWORK
        };
        // Such an address has no route, so the change is refused unsent.
        let change = endpoint
            .session
            .write_audit_recipient(Some(address(network, NEW_SINK)));
        assert!(
            bounded_for(STEP, change).await.is_err(),
            "learned {learned}"
        );
        // An audited read routed there goes through the router (#2371),
        // and its record names the station by that network.
        let read = endpoint.read(routed_read(network));
        let (route, request) = endpoint.request().await;
        assert_eq!(route, routed(mac(ROUTER), network));
        endpoint
            .deliver_apdu(ack(&request, 5), mac(ROUTER), peer_on(network))
            .await;
        assert!(bounded_for(STEP, read).await.unwrap().is_ok());
        let audit = record(endpoint.next().await, SINK);
        assert_eq!(audit.target_device, address(network, PEER));
        // The change sent nothing: the next frame is a direct read's
        // request, and its record still goes to the bound Device.
        audited_read(&mut endpoint, direct_read(), SINK).await;
        endpoint.stop().await;
    }
}

/// A source-audited read made with data attributes, which the node runs in
/// a task of its own, sends its request with them (#2723); its record, the
/// node's own notification, carries none.
#[tokio::test(start_paused = true)]
async fn an_audited_read_takes_its_data_attributes_along() {
    let mut endpoint = source(true).await;
    let attribute = bacnet_transport::port::DataAttribute {
        option_type: 31,
        must_understand: false,
        data: vec![0x01, 0x02, 0x07],
    };
    let client = Arc::new(endpoint.session.client().unwrap());
    let attributes = vec![attribute.clone()];
    let read = tokio::spawn(async move {
        client
            .with_data_attributes(attributes)
            .read_property(
                &direct_read(),
                analog(),
                PropertyIdentifier::PRESENT_VALUE,
                None,
            )
            .await
    });
    let sent = endpoint.next().await;
    assert_eq!(sent.attributes, std::slice::from_ref(&attribute));
    let npdu = decode_npdu(sent.npdu).unwrap();
    let Apdu::ConfirmedRequest(request) = decode_apdu(npdu.payload).unwrap() else {
        panic!("a confirmed request")
    };
    endpoint
        .deliver_apdu(ack(&request, 5), mac(PEER), None)
        .await;
    assert!(bounded_for(STEP, read).await.unwrap().is_ok());
    let audit = endpoint.next().await;
    assert!(audit.attributes.is_empty());
    assert_eq!(record(audit, SINK).invoke_id, Some(request.invoke_id));
    endpoint.stop().await;
}

#[path = "local_network_recipient_tests.rs"]
mod recipient;

#[path = "durable_drop_tests.rs"]
mod durable_drop;

#[path = "source_pacing_tests.rs"]
mod pacing;

#[path = "source_audit_share_tests.rs"]
mod share;

#[path = "source_audit_guard_tests.rs"]
mod guard;
