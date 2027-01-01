//! Standalone client Number wire evidence in isolated Linux BBMD/foreign modes.
#![cfg(target_os = "linux")]
#![allow(clippy::print_stderr)] // the evidence helpers log each observed wire frame

// Reuse only the independent UDP/byte helpers; no full server is constructed.
#[allow(dead_code)]
#[path = "bip_network_numbers/support.rs"]
mod support;
// The closing rebinds can lose the freed port to another process (#1419).
#[path = "../../bacnet-endpoint/tests/support/port_retry.rs"]
mod port_retry;
use bacnet_client::client::{BACnetClient, ClientConfig, ClientOptions};
use bacnet_test_support::bounded;
use bacnet_transport::{
    bbmd::{BdtEntry, ForeignDevicePolicy},
    bip::{BipTransport, ForeignDeviceConfig},
    port::TransportPort,
};
use bacnet_types::{
    enums::{ObjectType, PropertyIdentifier},
    primitives::ObjectIdentifier,
};
use port_retry::rerun_on_lost_port;
use std::net::{Ipv4Addr, SocketAddrV4};
use support::*;
use tokio::net::UdpSocket;

type Client = BACnetClient<BipTransport>;
async fn client(transport: BipTransport) -> std::io::Result<(Client, SocketAddrV4)> {
    assert!(transport.supports_local_nonrouter_number_controls());
    // A BBMD or foreign device; no Network Port is registered here.
    assert_ne!(
        transport.bip_port().unwrap().mode.ip_mode(),
        bacnet_types::enums::IPMode::NORMAL
    );
    // The client takes a number only from the answers to its own question,
    // within a window after it (#2826): a short one, through the test hook,
    // set on this thread before the start, keeps these wall-clock tests
    // quick.
    bacnet_network::network_number::waits_for_tests(Some(
        bacnet_network::network_number::NumberWaits::for_tests(
            std::time::Duration::from_millis(WINDOW_MS),
            std::time::Duration::from_millis(WINDOW_MS),
            bacnet_network::network_number::CUE_HOLD_MIN,
            bacnet_network::network_number::CUE_HOLD_MAX,
        ),
    ));
    let options = ClientOptions::default();
    // The router check after a window waits one APDU timeout (#2826).
    let config = ClientConfig {
        requests: bacnet_types::request_settings::RequestSettings::new()
            .with_apdu_timeout(std::time::Duration::from_millis(WINDOW_MS)),
        ..ClientConfig::default()
    };
    let client = bounded(BACnetClient::start_with_options(config, transport, options))
        .await
        .map_err(port_retry::bind_error)?;
    let mac = client.local_mac();
    assert_eq!(&mac[..4], &[127, 0, 0, 1]);
    let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, u16::from_be_bytes([mac[4], mac[5]]));
    Ok((client, local))
}
async fn forward(peer: &UdpSocket, local: SocketAddrV4, npdu: &[u8]) {
    let origin = SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 9), address(peer).port());
    send(peer, local, &forwarded(origin, npdu)).await;
}
async fn own_number(peer: &UdpSocket, local: SocketAddrV4, function: u8, value: u16) {
    // The shared oracle inspects every own non-forwarding output. Function 4
    // is BBMD fanout, not an own Number reply; duplicate own replies are retained.
    expect_number(peer, local, function, value).await;
    eprintln!(
        "client={local} own BVLC={function:#04x} wire={:02x?}",
        frame(function, &number(value, 0))
    );
}
/// Stops `client`, and rebinds its port to show the stop released the UDP
/// socket before the client's Drop.
async fn stop(client: Client, local: SocketAddrV4) -> std::io::Result<()> {
    bounded(client.stop()).await.unwrap();
    std::net::UdpSocket::bind(local).map(drop)
}

/// Ask `target` for its number by unicast, which it answers at once. The
/// answer to a broadcast question waits up to ten seconds (Clause 6.4.19,
/// #2597), on paused time in the client's own tests, so the exact replies
/// here are all asked for this way.
async fn ask(socket: &UdpSocket, target: SocketAddrV4) {
    send(socket, target, &frame(10, QUERY)).await;
}

/// The window the client's question opens here (#2826).
const WINDOW_MS: u64 = 500;

/// Have `client` ask its own question of `sink` alone, so no broadcast of
/// it reaches the observers or the BBMD's peers, and run `announce` inside
/// the window it opens; then wait for the window to close. An announcement
/// the client admits there decides its number; one it refuses decides
/// nothing (#2826).
async fn in_a_window(client: &Client, sink: &UdpSocket, announce: impl Future<Output = ()>) {
    let to = address(sink);
    let mut mac = to.ip().octets().to_vec();
    mac.extend_from_slice(&to.port().to_be_bytes());
    bounded(client.what_is_network_number(Some(&mac)))
        .await
        .unwrap();
    announce.await;
    // The window, and the router check after it when the number changes.
    tokio::time::sleep(std::time::Duration::from_millis(2 * WINDOW_MS + 200)).await;
}

#[tokio::test]
async fn client_number_bbmd_wire_admission_and_release() {
    rerun_on_lost_port(async || {
        let bdt = udp().await;
        let fd = udp().await;
        let peer = udp().await;
        let denied = udp().await;
        let (captured, port) = observer();
        let mut transport = BipTransport::new(Ipv4Addr::LOCALHOST, port, BROADCAST);
        transport.set_share_wildcard_port(true);
        transport.enable_bbmd(vec![BdtEntry {
            ip: Ipv4Addr::LOCALHOST.octets(),
            port: address(&bdt).port(),
            broadcast_mask: [255; 4],
        }]);
        transport.enable_foreign_device_registration(ForeignDevicePolicy::default());
        let (client, local) = client(transport).await?;
        let group = SocketAddrV4::new(BROADCAST, local.port());
        // Prove actual wildcard production intake and broadcast observer coexistence.
        send(&peer, group, &frame(11, QUERY)).await;
        assert_eq!(receive(&captured).await, (frame(11, QUERY), address(&peer)));
        assert_eq!(
            receive(&bdt).await,
            (forwarded(address(&peer), QUERY), local)
        );
        // Each announcement below comes inside the window of a question the
        // client asked a sink alone (#2826), so one it admits decides.
        let sink = udp().await;
        // UNKNOWN and a unicast NNI cannot create an own response before the fence.
        in_a_window(
            &client,
            &sink,
            send(&peer, local, &frame(10, &number(999, 1))),
        )
        .await;
        ask(&peer, local).await;
        in_a_window(
            &client,
            &sink,
            send(&peer, group, &frame(11, &number(77, 0))),
        )
        .await;
        ask(&peer, local).await;
        own_number(&captured, local, 11, 77).await;

        in_a_window(&client, &sink, async {
            forward(&denied, local, &number(200, 1)).await;
            fence(&denied, local).await; // receive loop only, not Number completion
        })
        .await;
        ask(&peer, local).await;
        own_number(&captured, local, 11, 77).await;
        in_a_window(&client, &sink, async {
            send(&fd, local, &frame(9, &number(200, 1))).await;
            assert_eq!(receive(&fd).await, (frame(0, &[0, 0x60]), local));
        })
        .await;
        ask(&peer, local).await;
        own_number(&captured, local, 11, 77).await;

        // Same IP with a different port is an admitted BDT peer, not a self echo.
        in_a_window(&client, &sink, forward(&bdt, local, &number(78, 1))).await;
        ask(&peer, local).await;
        own_number(&captured, local, 11, 78).await;
        send(&fd, local, &frame(5, &60u16.to_be_bytes())).await;
        assert_eq!(receive(&fd).await, (frame(0, &[0, 0]), local));
        in_a_window(&client, &sink, send(&fd, local, &frame(9, &number(79, 1)))).await;
        ask(&peer, local).await;
        own_number(&captured, local, 11, 79).await;

        for invalid in [
            number(80, 0), // cannot replace flag-one learned quality
            number(200, 2),
            vec![1, 0x80, 0x13, 0, 200],
            vec![1, 0x88, 0, 4, 1, 9, 0x13, 0, 200, 1],
        ] {
            in_a_window(&client, &sink, send(&peer, group, &frame(11, &invalid))).await;
            ask(&peer, local).await;
            own_number(&captured, local, 11, 79).await;
        }
        // An incorrectly accepted malformed query would emit old 79 before new 81.
        in_a_window(&client, &sink, async {
            send(&peer, group, &frame(11, &[1, 0x80, 0x12, 0])).await;
            send(&peer, group, &frame(11, &number(81, 1))).await;
        })
        .await;
        ask(&peer, local).await;
        own_number(&captured, local, 11, 81).await;
        drop(captured);
        stop(client, local).await
    })
    .await;
}

#[tokio::test]
async fn client_number_foreign_wire_alternate_sender_retry_and_progress() {
    rerun_on_lost_port(async || {
        let bbmd = udp().await;
        let alternate = udp().await;
        let mut transport = BipTransport::new(Ipv4Addr::LOCALHOST, 0, BROADCAST);
        transport.register_as_foreign_device(ForeignDeviceConfig {
            bbmd: (Ipv4Addr::LOCALHOST, address(&bbmd).port()).into(),
            renewal_interval: None,
            ttl: 60,
        });
        let (client, local) = client(transport).await.unwrap(); // port 0: nothing to lose
        assert_eq!(receive(&bbmd).await, (frame(5, &[0, 60]), local));
        send(&bbmd, local, &frame(0, &[0, 0])).await;
        // Each announcement below comes inside the window of a question the
        // client asked a sink alone (#2826), so one it admits decides.
        let sink = udp().await;
        ask(&alternate, local).await;
        in_a_window(
            &client,
            &sink,
            send(&alternate, local, &frame(10, &number(999, 1))),
        )
        .await;
        ask(&alternate, local).await;
        fence(&alternate, local).await;
        in_a_window(&client, &sink, forward(&bbmd, local, &number(77, 0))).await;
        ask(&bbmd, local).await;
        own_number(&bbmd, local, 9, 77).await;
        // A foreign device takes a Forwarded-NPDU only from its BBMD by unicast
        // (#1622): another sender's announcement teaches nothing, and its query
        // draws no reply, so the next query is answered with 77.
        in_a_window(&client, &sink, async {
            forward(&alternate, local, &number(78, 1)).await;
            forward(&alternate, local, QUERY).await;
        })
        .await;
        ask(&bbmd, local).await;
        own_number(&bbmd, local, 9, 77).await;
        in_a_window(&client, &sink, forward(&bbmd, local, &number(78, 1))).await;
        ask(&bbmd, local).await;
        own_number(&bbmd, local, 9, 78).await;
        for invalid in [
            number(79, 0),
            number(200, 2),
            vec![1, 0x80, 0x13, 0, 200],
            vec![1, 0x88, 0, 4, 1, 9, 0x13, 0, 200, 1],
        ] {
            in_a_window(&client, &sink, forward(&bbmd, local, &invalid)).await;
            ask(&bbmd, local).await;
            own_number(&bbmd, local, 9, 78).await;
        }
        in_a_window(&client, &sink, async {
            forward(&bbmd, local, &[1, 0x80, 0x12, 0]).await;
            forward(&bbmd, local, &number(79, 1)).await;
        })
        .await;
        ask(&bbmd, local).await;
        own_number(&bbmd, local, 9, 79).await;
        send(&bbmd, local, &frame(0, &[0, 0x30])).await;
        send(&bbmd, local, &frame(0, &[0, 0x60])).await;
        // The distribution NAK brings the next registration forward (#1622). Let
        // it fall due and read it here, so it can't arrive among the replies
        // below, however slow the runner.
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(31)).await;
        tokio::time::resume();
        assert_eq!(receive(&bbmd).await, (frame(5, &[0, 60]), local));
        ask(&bbmd, local).await;
        own_number(&bbmd, local, 9, 79).await;
        send(&bbmd, local, &frame(0, &[0, 0])).await;
        in_a_window(&client, &sink, forward(&bbmd, local, &number(80, 1))).await;
        ask(&bbmd, local).await;
        own_number(&bbmd, local, 9, 80).await;

        // Exercise the client's requester while Number replies remain live. There is
        // no inbound full-server responder assumption or held physical writer here.
        let responder = udp().await;
        let mut mac = address(&responder).ip().octets().to_vec();
        mac.extend_from_slice(&address(&responder).port().to_be_bytes());
        {
            let request = client.read_property(
                &mac,
                ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap(),
                PropertyIdentifier::PRESENT_VALUE,
                None,
            );
            tokio::pin!(request);
            let (wire, source) = bounded(async {
                tokio::select! {
                    result = &mut request => panic!("request completed before ACK: {result:?}"),
                    packet = receive(&responder) => packet,
                }
            })
            .await;
            assert_eq!(source, local);
            assert_eq!(wire[1], 10);
            let npdu = &wire[4..];
            assert_eq!(&npdu[..3], &[1, 4, 2]); // segmented-response capability
            assert_eq!(npdu[5], 12);
            assert_eq!(&npdu[6..], &[0x0c, 0, 0, 0, 1, 0x19, 85]);
            ask(&bbmd, local).await;
            own_number(&bbmd, local, 9, 80).await;
            let ack = [
                1, 0, 0x30, npdu[4], 12, 0x0c, 0, 0, 0, 1, 0x19, 85, 0x3e, 0x44, 0x42, 0x28, 0, 0,
                0x3f,
            ];
            send(&responder, local, &frame(10, &ack)).await;
            assert_eq!(
                bounded(&mut request).await.unwrap().property_value,
                [0x44, 0x42, 0x28, 0, 0]
            );
        }
        in_a_window(&client, &sink, forward(&bbmd, local, &number(81, 1))).await;
        ask(&bbmd, local).await;
        own_number(&bbmd, local, 9, 81).await;
        stop(client, local).await
    })
    .await;
}
