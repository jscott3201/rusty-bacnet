//! The node's DeviceCommunicationControl and the full client's source
//! Audit (#2617). A peer sets the node's state through the node's own
//! server, which takes DeviceCommunicationControl without a password here.
//! (Before #2617 PR 5b these ran on a client-only node and held the
//! node's state through a server seat taken from its ingress by hand; a
//! node with a Device seats its own server, and a node has one.) Beside
//! them, a request whose retry its stopped link refused, recorded by the
//! same rule (#1833).
use super::*;
use bacnet_client::client::{BACnetClient, ClientOptions};
use bacnet_server::server::DccPolicy;
use bacnet_types::enums::EnableDisable;

/// A peer that sets the node's DeviceCommunicationControl through the
/// node's server.
struct Controller {
    client: BACnetClient<TestTransport>,
    node: Vec<u8>,
}

impl Controller {
    /// Restrict the node's initiation (`true`) or enable it again: the
    /// node's client follows before the server answers.
    async fn set(&self, restricted: bool) {
        let mode = if restricted {
            EnableDisable::DISABLE_INITIATION
        } else {
            EnableDisable::ENABLE
        };
        self.client
            .device_communication_control(&self.node[..], mode, None, None)
            .await
            .unwrap();
    }

    async fn stop(self) {
        self.client.stop().await.unwrap();
    }
}

/// An audited node, unstarted, whose server takes DeviceCommunicationControl
/// without a password, and the peer that sets it.
async fn controlled(sink: &NetworkLayer<TestTransport>) -> (Node<TestTransport>, Controller) {
    let link = crate::node::bus_port::bus_port();
    let node_mac = link.local_mac().to_vec();
    let server = allowing().dcc_policy(DccPolicy::LegacyPermissive);
    let node = node_with(link, database(false), sink, server).await;
    let client = BACnetClient::generic_builder()
        .transport(crate::node::bus_port::bus_port())
        .apdu_timeout_ms(1_000)
        .apdu_retries(0)
        .build()
        .await
        .unwrap();
    (
        node,
        Controller {
            client,
            node: node_mac,
        },
    )
}

/// One audited read answered, and its record.
async fn read_and_record(
    client: &Client,
    peer: &NetworkLayer<TestTransport>,
    requests: &mut bacnet_network::layer::ApduReceiver,
    records: &mut bacnet_network::layer::ApduReceiver,
) -> BACnetAuditNotification {
    let read = start_read(
        client,
        peer.local_mac(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    );
    let request = receive(requests).await;
    let (invoke, rp) = read_request(&request);
    send(peer, &request.source_mac, ack(invoke, &rp)).await;
    assert!(bounded_for(WAIT, read).await.unwrap().is_ok());
    notification(&receive(records).await, false).0
}

/// While the node restricts initiation, an audited request is refused as
/// any request is, with nothing sent: before admission, so it takes no
/// slot and no sequence number, and nothing is recorded. A client started
/// outside the node's state keeps initiating, audited.
#[tokio::test(start_paused = true)]
async fn disable_initiation_refuses_an_audited_request_before_admission() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    let (mut node, controller) = controlled(&sink).await;
    node.client_config.requests = node
        .client_config
        .requests
        .with_apdu_timeout(std::time::Duration::from_secs(60));
    node.start().await.unwrap();
    unclocked(&node).await;
    let client = client_of(&node);
    let source = Arc::clone(node.source_audit.as_ref().unwrap());
    let first = read_and_record(&client, &peer, &mut requests, &mut records).await;
    assert_eq!(
        first.source_timestamp,
        Some(BACnetTimeStamp::SequenceNumber(0))
    );

    controller.set(true).await;
    let refused = start_read(
        &client,
        peer.local_mac(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    );
    assert!(matches!(
        bounded_for(WAIT, refused).await.unwrap(),
        Err(Error::InitiationDisabled { sent: false })
    ));
    assert_eq!(source.available_operations(), 64);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(requests.try_recv().is_err());
    assert!(records.try_recv().is_err());

    // A client its operator starts outside the node's state is audited
    // all the same.
    drop(client);
    let exempt = Arc::new(
        node.client_with(ClientOptions::default().with_node_dcc_override(true))
            .unwrap(),
    );
    let record = read_and_record(&exempt, &peer, &mut requests, &mut records).await;
    assert_eq!(
        record.source_timestamp,
        Some(BACnetTimeStamp::SequenceNumber(1))
    );
    assert_eq!(record.result, None);
    drop(exempt);

    controller.set(false).await;
    let client = client_of(&node);
    let after = read_and_record(&client, &peer, &mut requests, &mut records).await;
    assert_eq!(
        after.source_timestamp,
        Some(BACnetTimeStamp::SequenceNumber(2))
    );
    drop(client);
    controller.stop().await;
    node.stop().await.unwrap();
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

/// A request waiting for the database when the node restricts initiation
/// is refused once it has the database, before it takes a sequence number.
#[tokio::test(start_paused = true)]
async fn a_request_waiting_for_the_database_takes_no_sequence_number() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    let (mut node, controller) = controlled(&sink).await;
    node.client_config.requests = node
        .client_config
        .requests
        .with_apdu_timeout(std::time::Duration::from_secs(60));
    node.start().await.unwrap();
    unclocked(&node).await;
    let client = client_of(&node);
    let source = Arc::clone(node.source_audit.as_ref().unwrap());
    let first = read_and_record(&client, &peer, &mut requests, &mut records).await;
    assert_eq!(
        first.source_timestamp,
        Some(BACnetTimeStamp::SequenceNumber(0))
    );
    let db = Arc::clone(node.database.as_ref().unwrap());
    let guard = db.write().await;
    let waiting = start_read(
        &client,
        peer.local_mac(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    );
    wait_until_for(WAIT, "the read holds a slot", async || {
        source.available_operations() != 64
    })
    .await;
    controller.set(true).await;
    drop(guard);
    assert!(matches!(
        bounded_for(WAIT, waiting).await.unwrap(),
        Err(Error::InitiationDisabled { sent: false })
    ));
    controller.set(false).await;
    let next = read_and_record(&client, &peer, &mut requests, &mut records).await;
    assert_eq!(
        next.source_timestamp,
        Some(BACnetTimeStamp::SequenceNumber(1))
    );
    drop(client);
    controller.stop().await;
    node.stop().await.unwrap();
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

/// A request waiting for a slot when the node restricts initiation never
/// goes out: once a slot frees it is refused, with nothing sent and
/// nothing recorded, and takes no sequence number. The one whose answer
/// freed the slot is recorded.
#[tokio::test(start_paused = true)]
async fn a_slot_waiter_does_not_go_out_once_initiation_is_disabled() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    let (mut node, controller) = controlled(&sink).await;
    node.client_config.requests = node
        .client_config
        .requests
        .with_apdu_timeout(std::time::Duration::from_secs(60));
    node.start().await.unwrap();
    unclocked(&node).await;
    let client = client_of(&node);
    // One more than the peer's lane holds (#2652).
    let reads: Vec<_> = (0..=LANE_SHARE)
        .map(|_| {
            start_read(
                &client,
                peer.local_mac(),
                PropertyIdentifier::PRESENT_VALUE,
                None,
            )
        })
        .collect();
    let mut sent = Vec::new();
    for _ in 0..LANE_SHARE {
        sent.push(receive(&mut requests).await);
    }
    controller.set(true).await;
    // A request made now is refused at once, while its lane's slots are
    // held: at its registration, before it would wait for one.
    let late = start_read(
        &client,
        peer.local_mac(),
        PropertyIdentifier::OBJECT_NAME,
        None,
    );
    assert!(matches!(
        timeout(Duration::from_millis(10), late)
            .await
            .expect("refused at once")
            .unwrap(),
        Err(Error::InitiationDisabled { sent: false })
    ));
    // Held while the waiter is admitted: it is refused before it would
    // wait for the database (#2755).
    let db = Arc::clone(node.database.as_ref().unwrap());
    let guard = db.write().await;
    let request = sent.pop().unwrap();
    let (invoke, rp) = read_request(&request);
    send(&peer, &request.source_mac, ack(invoke, &rp)).await;
    let (record, _) = notification(&receive(&mut records).await, false);
    assert_eq!(record.invoke_id, Some(invoke));
    // The freed slot goes to the waiter, which is refused at admission.
    tokio::time::sleep(Duration::from_millis(30)).await;
    let mut waiter = None;
    for read in reads {
        if read.is_finished() {
            let result = read.await.unwrap();
            if let Err(Error::InitiationDisabled { sent }) = &result {
                waiter = Some(*sent);
            }
        } else {
            read.abort();
        }
    }
    drop(guard);
    let waiter = match waiter {
        Some(sent) => sent,
        None => {
            panic!("the waiter's read ended with the typed error")
        }
    };
    assert!(!waiter, "nothing was sent for the waiter");
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(requests.try_recv().is_err(), "the waiter never went out");
    assert!(records.try_recv().is_err());
    // The admitted took sequence numbers 0 up and the waiter none: once
    // the node enables initiation, the next record has the next number.
    controller.set(false).await;
    let next = read_and_record(&client, &peer, &mut requests, &mut records).await;
    assert_eq!(
        next.source_timestamp,
        Some(BACnetTimeStamp::SequenceNumber(LANE_SHARE as u16))
    );
    drop(client);
    controller.stop().await;
    node.stop().await.unwrap();
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

/// An audited request already sent when the node restricts initiation
/// gets no retry: it ends with `InitiationDisabled { sent: true }`, and,
/// since it was sent, it is recorded as failed, as a timeout is, with
/// SERVICES, COMMUNICATION_DISABLED.
#[tokio::test(start_paused = true)]
async fn an_audited_request_whose_retry_is_withheld_is_recorded_as_failed() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    let (mut node, controller) = controlled(&sink).await;
    node.client_config.requests = node
        .client_config
        .requests
        .with_apdu_timeout(std::time::Duration::from_secs(1));
    node.client_config.requests = node.client_config.requests.with_apdu_retries(2);
    node.start().await.unwrap();
    let client = client_of(&node);
    let read = start_read(
        &client,
        peer.local_mac(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    );
    let request = receive(&mut requests).await;
    let (invoke, _) = read_request(&request);
    controller.set(true).await;
    assert!(matches!(
        bounded_for(WAIT, read).await.unwrap(),
        Err(Error::InitiationDisabled { sent: true })
    ));
    assert!(requests.try_recv().is_err(), "no retry went");
    let (record, _) = notification(&receive(&mut records).await, false);
    assert_eq!(record.invoke_id, Some(invoke));
    assert_eq!(
        record.result,
        Some((ErrorClass::SERVICES, ErrorCode::COMMUNICATION_DISABLED))
    );
    wait_until_for(WAIT, "the invoke ID is free", async || {
        node.coordinator.active_count().unwrap() == 0
    })
    .await;
    drop(client);
    controller.stop().await;
    node.stop().await.unwrap();
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

/// A request that went out, whose link then refused its retry for its
/// state, as a link that stopped does (#1833): the request ends cut off as
/// one that went out, and the source Audit records it once, with
/// COMMUNICATION, OTHER, as it records one whose retry
/// DeviceCommunicationControl withheld. The link here refuses only frames
/// to the peer, so the record reaches its recipient. A request whose first
/// send the link refuses afterwards went nowhere, and records nothing.
#[tokio::test(start_paused = true)]
async fn a_request_its_link_stranded_is_recorded_as_cut_off() {
    use bacnet_transport::test_transport::{SendMode, SentFrame};
    use std::sync::atomic::{AtomicBool, Ordering};
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    let refusing = Arc::new(AtomicBool::new(false));
    let to_peer = peer.local_mac().to_vec();
    let link = TestTransport::builder()
        .inner(crate::node::bus_port::bus_port())
        .unicast(SendMode::Forward)
        .broadcast(SendMode::Forward)
        .on_send({
            let refusing = Arc::clone(&refusing);
            move |frame: SentFrame| {
                let refused =
                    refusing.load(Ordering::SeqCst) && frame.mac.as_slice() == to_peer.as_slice();
                async move {
                    match refused {
                        true => Err(bacnet_transport::port::stopped()),
                        false => Ok(()),
                    }
                }
            }
        })
        .build();
    let mut node = node_on(link, database(false), &sink).await;
    node.client_config.requests = node
        .client_config
        .requests
        .with_apdu_timeout(std::time::Duration::from_secs(1));
    node.client_config.requests = node.client_config.requests.with_apdu_retries(1);
    node.start().await.unwrap();
    let client = client_of(&node);
    let present = PropertyIdentifier::PRESENT_VALUE;
    let read = start_read(&client, peer.local_mac(), present, None);
    let (invoke, _) = read_request(&receive(&mut requests).await);
    refusing.store(true, Ordering::SeqCst);
    let ended = bounded_for(WAIT, read).await.unwrap();
    assert!(
        matches!(ended, Err(Error::RequestCutOff { sent: true })),
        "{ended:?}"
    );
    let (record, _) = notification(&receive(&mut records).await, false);
    assert_eq!(record.invoke_id, Some(invoke));
    assert_eq!(
        record.result,
        Some((ErrorClass::COMMUNICATION, ErrorCode::OTHER))
    );
    let quiet = timeout(Duration::from_millis(100), records.recv()).await;
    assert!(quiet.is_err(), "one record");
    // The link refuses the next request's first send: nothing went out.
    let refused = start_read(&client, peer.local_mac(), present, None);
    let refused = bounded_for(WAIT, refused).await.unwrap();
    assert!(matches!(refused, Err(Error::State(..))), "{refused:?}");
    let quiet = timeout(Duration::from_millis(100), records.recv()).await;
    assert!(quiet.is_err(), "no record for a request that went nowhere");
    assert!(requests.try_recv().is_err(), "no retry went");
    drop(client);
    node.stop().await.unwrap();
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

/// A seated client that records its requests (#3149), while the node
/// restricts initiation: the request is refused as any is, with nothing
/// sent, and its one record says not sent, with no invoke ID.
#[tokio::test(start_paused = true)]
async fn disable_initiation_refuses_a_recorded_request_as_not_sent() {
    use bacnet_client::client::outcome::{Outcome, channel};
    let (peer, mut requests) = network().await;
    let (sink, _records) = network().await;
    let (mut node, controller) = controlled(&sink).await;
    node.start().await.unwrap();
    let (made, mut made_records) = channel(4);
    let options = ClientOptions::default().with_request_records(Arc::new(made));
    let client = Arc::new(node.client_with(options).unwrap());

    controller.set(true).await;
    let refused = start_read(
        &client,
        peer.local_mac(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    );
    assert!(matches!(
        bounded_for(WAIT, refused).await.unwrap(),
        Err(Error::InitiationDisabled { sent: false })
    ));
    let record = made_records.try_recv().expect("the read's record");
    assert!(made_records.try_recv().is_err(), "one record");
    assert_eq!((record.outcome, record.invoke_id), (Outcome::NotSent, None));
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(requests.try_recv().is_err(), "the refused read went");

    drop(client);
    controller.stop().await;
    node.stop().await.unwrap();
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}
