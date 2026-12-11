//! Actual NORMAL-B/IP client wire proof on isolated Linux loopback.
#![cfg(target_os = "linux")]
use bacnet_client::client::{BACnetClient, ClientConfig, ClientOptions};
use bacnet_test_support::bounded_for;
use bacnet_transport::bip::BipTransport;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use tokio::{net::UdpSocket, time::Duration};

// The closing rebinds can lose the freed port to another process (#1419).
#[path = "../../bacnet-endpoint/tests/support/port_retry.rs"]
mod port_retry;

const BROADCAST: Ipv4Addr = Ipv4Addr::new(127, 255, 255, 255);
/// The window the client's question opens here (#2826).
const WINDOW_MS: u64 = 500;
/// The client's APDU timeout here: the router check after a window waits
/// one (#2826).
fn config() -> ClientConfig {
    ClientConfig {
        requests: bacnet_types::request_settings::RequestSettings::new()
            .with_apdu_timeout(std::time::Duration::from_millis(500)),
        ..ClientConfig::default()
    }
}
/// Past the window and the router check after it.
const PAST_THE_WINDOW: Duration = Duration::from_millis(WINDOW_MS + 500 + 200);
/// The B/IP MAC of `socket`, its address and port.
fn sink_mac(socket: &UdpSocket) -> Vec<u8> {
    let SocketAddr::V4(address) = socket.local_addr().unwrap() else {
        panic!("IPv4 socket")
    };
    let mut mac = address.ip().octets().to_vec();
    mac.extend_from_slice(&address.port().to_be_bytes());
    mac
}
fn frame(function: u8, npdu: &[u8]) -> Vec<u8> {
    let mut wire = vec![0x81, function];
    wire.extend_from_slice(&((4 + npdu.len()) as u16).to_be_bytes());
    wire.extend_from_slice(npdu);
    wire
}
/// How long the client's answer may take: this test's bound before the
/// shared helpers (#2917), short of the up to 10 s the client may hold its
/// answer to a broadcast question (Clause 6.4.19), so a held answer to an
/// earlier question cannot stand in for the one to a unicast question.
const UNDER_THE_ANSWER_HOLD: Duration = Duration::from_secs(3);
async fn expect(observer: &UdpSocket, source: SocketAddrV4, number: u8) {
    bounded_for(UNDER_THE_ANSWER_HOLD, async {
        let mut wire = [0; 256];
        loop {
            let (n, from) = observer.recv_from(&mut wire).await.unwrap();
            // The router check the client makes before it takes a number
            // (Who-Is-Router-To-Network, #2826) is no reply.
            if from != SocketAddr::V4(source) || wire[4..n].starts_with(&[1, 0x80, 0x00]) {
                continue;
            }
            // Independent BVLC and NPDU bytes, not the production decoder.
            assert_eq!(&wire[..n], frame(11, &[1, 0x80, 0x13, 0, number, 0]));
            break;
        }
    })
    .await;
}
#[tokio::test]
async fn client_number_normal_bip_actual_broadcast_wire_and_release() {
    port_retry::rerun_on_lost_port(async || {
        // This exact SO_REUSEADDR wildcard/broadcast-specific pattern was separately
        // qualified with actual Linux UDP in the preceding B/IP full-server slice.
        // The observer binds first: only an explicitly requested client port
        // shared on request sets SO_REUSEADDR (#892, #2366), and both sockets
        // need it to share the port.
        let raw = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        )
        .unwrap();
        raw.set_reuse_address(true).unwrap();
        raw.set_nonblocking(true).unwrap();
        raw.bind(&SocketAddrV4::new(BROADCAST, 0).into()).unwrap();
        let observer = UdpSocket::from_std(raw.into()).unwrap();
        let port = observer.local_addr().unwrap().port();
        let mut transport = BipTransport::new(Ipv4Addr::LOCALHOST, port, BROADCAST);
        transport.set_share_wildcard_port(true);
        // The client takes a number only from the answers to its own
        // question, within a window after it (#2826): a short one, through
        // the test hook, set on this thread before the start, keeps this
        // wall-clock test quick.
        bacnet_network::network_number::waits_for_tests(Some(
            bacnet_network::network_number::NumberWaits::for_tests(
                std::time::Duration::from_millis(WINDOW_MS),
                std::time::Duration::from_millis(WINDOW_MS),
                bacnet_network::network_number::CUE_HOLD_MIN,
                bacnet_network::network_number::CUE_HOLD_MAX,
            ),
        ));
        let options = ClientOptions::default();
        let client = BACnetClient::start_with_options(config(), transport, options)
            .await
            .unwrap();
        let mac = client.local_mac();
        assert_eq!(&mac[..4], &[127, 0, 0, 1]);
        assert_eq!(u16::from_be_bytes([mac[4], mac[5]]), port);
        let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        let group = SocketAddrV4::new(BROADCAST, port);
        let peer = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        peer.set_broadcast(true).unwrap();
        peer.send_to(&frame(10, &[1, 0x80, 0x12]), local)
            .await
            .unwrap();
        peer.send_to(&frame(11, &[1, 0x80, 0x12]), group)
            .await
            .unwrap();
        // The client's question goes to a sink alone, so the observer sees
        // no broadcast of it; the peer's announcement answers it.
        let sink = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let sink = sink_mac(&sink);
        client.what_is_network_number(Some(&sink)).await.unwrap();
        peer.send_to(&frame(11, &[1, 0x80, 0x13, 0, 77, 1]), group)
            .await
            .unwrap();
        tokio::time::sleep(PAST_THE_WINDOW).await;
        peer.send_to(&frame(10, &[1, 0x80, 0x12]), local)
            .await
            .unwrap();
        expect(&observer, local, 77).await;
        // No broadcast question once the number is known: its answer
        // waits up to ten seconds (Clause 6.4.19, #2597), which is tested
        // on paused time, not on this wall clock.
        // Unicast NNI cannot replace the learned number, even inside a
        // question's window; the next reply is its fence.
        client.what_is_network_number(Some(&sink)).await.unwrap();
        peer.send_to(&frame(10, &[1, 0x80, 0x13, 0, 99, 1]), local)
            .await
            .unwrap();
        tokio::time::sleep(PAST_THE_WINDOW).await;
        peer.send_to(&frame(10, &[1, 0x80, 0x12]), local)
            .await
            .unwrap();
        expect(&observer, local, 77).await;
        client.stop().await.unwrap();
        drop(observer);
        // Stop releases the B/IP socket before the client's Drop.
        std::net::UdpSocket::bind(local).map(drop)
    })
    .await;
}
