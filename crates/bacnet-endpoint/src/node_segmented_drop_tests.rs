//! A node dropped while its client is midway through a segmented answer
//! ends the read and gives its invoke ID back (#2729). The integration test
//! `full_server::segmentation_wire` drops a node midway through a transfer
//! in each role and checks the wire; it counted the lease through the
//! node's coordinator until #2617 PR 5b made that crate-private, so the
//! count is made here.
use super::*;
use crate::read_only_server;
use bacnet_encoding::apdu::{Apdu, ComplexAck, encode_apdu};
use bacnet_encoding::npdu::{Npdu, encode_npdu};
use bacnet_encoding::primitives::encode_app_character_string;
use bacnet_services::read_property::ReadPropertyACK;
use bacnet_transport::port::{ReceivedNpdu, TransportProvenance};
use bacnet_transport::test_transport::{SendLog, StartMode, TestTransport};
use bacnet_types::MacAddr;
use bacnet_types::enums::ConfirmedServiceChoice;
use bytes::BytesMut;

/// The peer the node's client reads from. No device answers on it: the
/// test writes the peer's answer itself.
const PEER_MAC: &[u8] = &[0x0B];

/// The peer's AI-1.
fn ai1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap()
}

/// The first of the two segments of the peer's answer, under `invoke_id`,
/// to a read of its AI-1's name.
fn first_segment(invoke_id: u8) -> Apdu {
    let mut value = BytesMut::new();
    encode_app_character_string(&mut value, &"peer-name-".repeat(30)).unwrap();
    let mut ack = BytesMut::new();
    ReadPropertyACK {
        object_identifier: ai1(),
        property_identifier: PropertyIdentifier::OBJECT_NAME,
        property_array_index: None,
        property_value: value.to_vec(),
    }
    .encode(&mut ack)
    .unwrap();
    let ack = ack.freeze();
    Apdu::ComplexAck(ComplexAck {
        segmented: true,
        more_follows: true,
        invoke_id,
        sequence_number: Some(0),
        proposed_window_size: Some(1),
        service_choice: ConfirmedServiceChoice::READ_PROPERTY,
        service_ack: ack.slice(..ack.len() / 2),
    })
}

/// The first APDU the node sent that `want` takes, once it has.
async fn sent(log: &SendLog, what: &str, want: impl Fn(&Apdu) -> bool) -> Apdu {
    let found = || {
        log.unicasts()
            .into_iter()
            .map(|frame| frame.apdu())
            .find(|apdu| want(apdu))
    };
    wait_until_for(WAIT, what, async || found().is_some()).await;
    found().unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_drop_midway_through_a_segmented_answer_gives_its_invoke_id_back() {
    let transport = TestTransport::builder().start(StartMode::Fresh(64)).build();
    let link = transport.handle();
    let log = link.sent();
    let mut node = Node::builder(Prebuilt::new(transport))
        .device(identity())
        .server(read_only_server())
        // Far past every wait here, so the request's own timer cannot be
        // what gives the invoke ID back.
        .requests(RequestSettings::new().with_apdu_timeout(Duration::from_secs(60)))
        .build()
        .await
        .unwrap();
    node.start().await.unwrap();
    let coordinator = node.coordinator();
    let client = node.client().unwrap();
    let read = tokio::spawn(async move {
        client
            .read_property(PEER_MAC, ai1(), PropertyIdentifier::OBJECT_NAME, None)
            .await
    });
    let Apdu::ConfirmedRequest(request) = sent(&log, "the client's request", |apdu| {
        matches!(apdu, Apdu::ConfirmedRequest(_))
    })
    .await
    else {
        unreachable!()
    };
    let id = request.invoke_id;

    let mut apdu = BytesMut::new();
    encode_apdu(&mut apdu, &first_segment(id)).unwrap();
    let mut npdu = BytesMut::new();
    encode_npdu(
        &mut npdu,
        &Npdu {
            payload: apdu.freeze(),
            ..Npdu::default()
        },
    )
    .unwrap();
    link.inbound()
        .unwrap()
        .send(ReceivedNpdu {
            direct_response: None,
            npdu: npdu.freeze(),
            source_mac: MacAddr::from_slice(PEER_MAC),
            link_layer_group: false,
            data_attributes: Vec::new(),
            provenance: TransportProvenance::unverified(),
            reply_tx: None,
        })
        .await
        .unwrap();
    sent(&log, "the client's Segment-ACK", |apdu| {
        matches!(apdu, Apdu::SegmentAck(ack)
            if !ack.sent_by_server && ack.invoke_id == id && ack.sequence_number == 0)
    })
    .await;
    assert_eq!(coordinator.active_count().unwrap(), 1, "midway");

    drop(node);
    assert!(read.await.unwrap().is_err());
    wait_until_for(WAIT, "the client's invoke ID back", async || {
        coordinator.active_count().unwrap() == 0
    })
    .await;
}
