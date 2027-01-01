//! The local network number on a node with a full client: one owner. The
//! client asks for the number at its first need, the node's owner asks
//! when an announcement calls for it, learns the number from the answers
//! (#2839) and answers for it, and neither does the other's part,
//! whichever started first.
use super::*;
use bacnet_client::client::outcome::{Service, channel};
use bacnet_client::client::{ClientOptions, NetworkNumberSource};
use bacnet_encoding::apdu::UnconfirmedRequest;
use bacnet_encoding::npdu::NpduAddress;
use bacnet_npdu::NetworkMessageType;
use bacnet_services::who_is::IAmRequest;
use bacnet_types::enums::UnconfirmedServiceChoice;
use bacnet_types::error::Error;
use std::sync::Arc;

/// A router on the link, which announces network 5 and relays for it.
const ROUTER: u8 = 9;
const NETWORK: u16 = 5;
/// A device the router relays an I-Am for, and its MAC on network 5.
const RELAYED_DEVICE: u32 = 777;
const RELAYED_MAC: [u8; 1] = [0x09];

/// How many of `message` the node has sent.
fn sent(lab: &Lab, message: NetworkMessageType) -> usize {
    network_messages(&lab.node_sent)
        .into_iter()
        .filter(|sent| *sent == message)
        .count()
}

/// The router's Network-Number-Is for network 5, as a local broadcast.
fn announce_the_number(lab: &Lab) {
    let [high, low] = NETWORK.to_be_bytes();
    let npdu = Bytes::from(vec![0x01, 0x80, 0x13, high, low, 0x01]);
    lab.wire.broadcast(&Wire::mac(ROUTER), npdu);
}

/// The router teaches the node its number: its announcement, which nobody
/// asked for, only has the node's owner ask; its answer to that question
/// is what the owner goes by, once the window has closed and no router
/// has answered that it routes to network 5 (#2839).
async fn teach_the_number(lab: &Lab) {
    announce_the_number(lab);
    tokio::time::sleep(Duration::from_secs(1)).await;
    announce_the_number(lab);
    // The window, 12 s, and the router check, the 1 s APDU timeout.
    tokio::time::sleep(Duration::from_secs(20)).await;
}

/// A What-Is-Network-Number from node [`OTHER`], as a local broadcast.
fn ask_the_number(lab: &Lab) {
    let npdu = Bytes::from_static(&[0x01, 0x80, 0x12]);
    lab.wire.broadcast(&Wire::mac(OTHER), npdu);
}

/// An I-Am from the relayed device, which the router passes on with network
/// 5 and the device's MAC there as its source.
fn relay_an_i_am(lab: &Lab) {
    let mut parameters = BytesMut::new();
    IAmRequest {
        object_identifier: oid(ObjectType::DEVICE, RELAYED_DEVICE),
        max_apdu_length: 480,
        segmentation_supported: Segmentation::NO_SEGMENTATION,
        vendor_id: 42,
    }
    .encode(&mut parameters);
    let mut payload = BytesMut::new();
    encode_apdu(
        &mut payload,
        &Apdu::UnconfirmedRequest(UnconfirmedRequest {
            service_choice: UnconfirmedServiceChoice::I_AM,
            service_request: parameters.freeze(),
        }),
    )
    .unwrap();
    let mut npdu = BytesMut::new();
    encode_npdu(
        &mut npdu,
        &Npdu {
            source: Some(NpduAddress {
                network: NETWORK,
                mac_address: MacAddr::from_slice(&RELAYED_MAC),
            }),
            payload: payload.freeze(),
            ..Npdu::default()
        },
    )
    .unwrap();
    lab.wire.broadcast(&Wire::mac(ROUTER), npdu.freeze());
}

/// The relayed device's row in `client`'s table, once it has one.
async fn relayed_row(
    client: &BACnetClient<TestTransport>,
) -> bacnet_client::discovery::DiscoveredDevice {
    wait_until_for(WAIT, "the relayed device's row", async || {
        client.get_device(RELAYED_DEVICE).await.unwrap().is_some()
    })
    .await;
    client.get_device(RELAYED_DEVICE).await.unwrap().unwrap()
}

/// A What-Is-Network-Number broadcast gets one Network-Number-Is from the
/// node, from its one owner, however long the link is watched.
async fn assert_one_answer(lab: &Lab) {
    let before = sent(lab, NetworkMessageType::NETWORK_NUMBER_IS);
    ask_the_number(lab);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(sent(lab, NetworkMessageType::NETWORK_NUMBER_IS), before + 1);
}

#[tokio::test(start_paused = true)]
async fn a_client_started_before_the_number_is_known_asks_once_and_takes_the_owners_number() {
    for _ in 0..20 {
        let lab = lab_with(Kind::Device, true).await;
        let client = lab.node.client().unwrap();
        assert_eq!(client.network_number(), None);
        // Nothing asks before the first need. The first Who-Is asks once.
        assert_eq!(sent(&lab, NetworkMessageType::WHAT_IS_NETWORK_NUMBER), 0);
        client.who_is(Broadcast::Global, None).await.unwrap();
        assert_eq!(sent(&lab, NetworkMessageType::WHAT_IS_NETWORK_NUMBER), 1);
        // Nothing on this link answers the question, as on a site with no
        // router that knows its number. The Who-Is went anyway, and later
        // ones neither wait nor ask again.
        tokio::time::sleep(Duration::from_secs(60)).await;
        client.who_is(Broadcast::Global, None).await.unwrap();
        client
            .who_is_directed(&Wire::mac(PEER), None)
            .await
            .unwrap();
        assert_eq!(sent(&lab, NetworkMessageType::WHAT_IS_NETWORK_NUMBER), 1);
        assert_eq!(sent(&lab, NetworkMessageType::NETWORK_NUMBER_IS), 0);
        assert!(client.get_device(PEER_DEVICE).await.unwrap().is_some());

        // A device the router relays is a routed row while the number is
        // unknown.
        relay_an_i_am(&lab);
        let routed = relayed_row(&client).await;
        assert_eq!(routed.source_network, Some(NETWORK));

        // One announcement nobody asked for teaches nothing: the node's
        // owner asks, the one question more, and the row stays routed.
        announce_the_number(&lab);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(sent(&lab, NetworkMessageType::WHAT_IS_NETWORK_NUMBER), 2);
        assert_eq!(client.network_number(), None);
        assert_eq!(relayed_row(&client).await.source_network, Some(NETWORK));
        // The router's answer in that question's window does: the node's
        // owner learns the number, and the client's table follows it. The
        // relayed device is on this network, at its own MAC.
        announce_the_number(&lab);
        tokio::time::sleep(Duration::from_secs(20)).await;
        wait_until_for(WAIT, "the relayed device made local", async || {
            let row = client.get_device(RELAYED_DEVICE).await.unwrap();
            row.is_some_and(|row| row.source_network.is_none())
        })
        .await;
        assert_eq!(client.network_number(), Some(NETWORK));
        assert_eq!(
            relayed_row(&client).await.mac_address.as_slice(),
            RELAYED_MAC
        );

        assert_one_answer(&lab).await;
        assert_eq!(sent(&lab, NetworkMessageType::WHAT_IS_NETWORK_NUMBER), 2);
        drop(client);
        stop(lab).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_client_started_after_the_number_is_known_asks_nothing() {
    for _ in 0..20 {
        let lab = lab_with(Kind::Device, true).await;
        // The node alone answers the question once it has the number.
        teach_the_number(&lab).await;
        assert_one_answer(&lab).await;

        let client = lab.node.client().unwrap();
        assert_eq!(client.network_number(), Some(NETWORK));
        client.who_is(Broadcast::Global, None).await.unwrap();
        // A relayed device from this network is local from its first I-Am.
        relay_an_i_am(&lab);
        assert_eq!(relayed_row(&client).await.source_network, None);
        // Still one answer per question with the client there, and the
        // client, which knows the number, never asked for it: the one
        // question is the owner's, which the router's announcement drew.
        assert_one_answer(&lab).await;
        assert_eq!(sent(&lab, NetworkMessageType::WHAT_IS_NETWORK_NUMBER), 1);

        drop(client);
        stop(lab).await;
    }
}

#[tokio::test(start_paused = true)]
async fn on_a_link_with_no_number_controls_nothing_is_asked_or_answered() {
    let lab = lab_with(Kind::Device, false).await;
    let client = lab.node.client().unwrap();
    client.who_is(Broadcast::Global, None).await.unwrap();
    ask_the_number(&lab);
    announce_the_number(&lab);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(network_messages(&lab.node_sent), []);
    assert_eq!(client.network_number(), None);
    // The router's announcement still reached the client, as a report.
    let mut reports = client.network_reports();
    announce_the_number(&lab);
    bounded_for(WAIT, reports.recv()).await.unwrap();

    drop(client);
    stop(lab).await;
}

/// A seated client whose application does the asking (#3157) sends no
/// question of its own; the node still asks when an announcement names a
/// number it does not hold, for the node's one owner of the number serves
/// the server too. The application's question goes through the client, once,
/// and only that one is in the client's records.
#[tokio::test(start_paused = true)]
async fn on_a_seat_ask_on_call_stops_the_clients_questions_not_the_nodes() {
    const ASK: NetworkMessageType = NetworkMessageType::WHAT_IS_NETWORK_NUMBER;
    let lab = lab_with(Kind::Device, true).await;
    let (sink, mut records) = channel(16);
    let options = ClientOptions::default()
        .with_network_number(NetworkNumberSource::AskOnCall)
        .with_request_records(Arc::new(sink));
    let client = lab.node.client_with(options).unwrap();
    client.who_is(Broadcast::Global, None).await.unwrap();
    relay_an_i_am(&lab);
    let routed = relayed_row(&client).await;
    assert_eq!(routed.source_network, Some(NETWORK));
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(sent(&lab, ASK), 0, "neither need asks");

    announce_the_number(&lab);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(sent(&lab, ASK), 1, "the node's own question");
    assert_eq!(client.network_number(), None, "which nobody answered");

    client.what_is_network_number(None).await.unwrap();
    assert_eq!(sent(&lab, ASK), 2, "the application's");
    announce_the_number(&lab);
    // The window, 12 s, and the router check, the 1 s APDU timeout.
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(client.network_number(), Some(NETWORK));
    assert_eq!(relayed_row(&client).await.source_network, None);

    let made: Vec<_> = std::iter::from_fn(|| records.try_recv().ok())
        .map(|record| record.service)
        .collect();
    let who_is = Service::Unconfirmed(UnconfirmedServiceChoice::WHO_IS);
    assert_eq!(made, [who_is, Service::WhatIsNetworkNumber]);
    drop(client);
    stop(lab).await;
}

/// A node's number is its registered Network Port's, so a client on its
/// seat is refused one of its own (#3157), and the node still gives the
/// next client its seat.
#[tokio::test(start_paused = true)]
async fn a_given_number_is_refused_on_a_seat() {
    let lab = lab_with(Kind::Device, true).await;
    let given = NetworkNumberSource::Given(NETWORK);
    let options = ClientOptions::default().with_network_number(given);
    let Err(Error::InvalidConfig(refusal)) = lab.node.client_with(options) else {
        panic!("a given number is refused as a setting");
    };
    let refusal = refusal.to_string();
    assert!(refusal.contains("registered Network Port"), "{refusal}");

    let client = lab.node.client().unwrap();
    assert_eq!(client.network_number(), None, "nothing was published");
    client.who_is(Broadcast::Global, None).await.unwrap();
    assert_eq!(sent(&lab, NetworkMessageType::WHAT_IS_NETWORK_NUMBER), 1);
    drop(client);
    stop(lab).await;
}
