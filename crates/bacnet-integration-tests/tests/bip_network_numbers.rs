//! Full-server local Number ownership on existing BBMD/foreign B/IP modes.
//! Actual loopback UDP only. BBMD broadcast observation requires Linux sharing.
#[path = "bip_network_numbers/support.rs"]
mod support;
// The closing rebinds can lose the freed port to another process (#1419).
#[path = "../../bacnet-endpoint/tests/support/port_retry.rs"]
mod port_retry;
use bacnet_encoding::{
    apdu::{Apdu, decode_apdu},
    npdu::decode_npdu,
};
use bacnet_test_support::bounded;
use bacnet_transport::bip::{BipTransport, ForeignDeviceConfig};
use bytes::Bytes;
use port_retry::{bind_eventually, rerun_on_lost_port};
use std::net::{Ipv4Addr, SocketAddrV4};
use support::*;
use tokio::net::UdpSocket;

async fn foreign(gates: Option<std::sync::Arc<Gates>>) -> (Server, SocketAddrV4, UdpSocket) {
    let bbmd = udp().await;
    let mut transport = BipTransport::new(Ipv4Addr::LOCALHOST, 0, BROADCAST);
    transport.register_as_foreign_device(ForeignDeviceConfig {
        bbmd: (Ipv4Addr::LOCALHOST, address(&bbmd).port()).into(),
        renewal_interval: None,
        ttl: 60,
    });
    let (server, local) = start(transport, gates).await.unwrap(); // port 0: nothing to lose
    let (registration, source) = receive(&bbmd).await;
    assert_eq!(source, local);
    assert_eq!(registration, frame(5, &60u16.to_be_bytes()));
    (server, local, bbmd)
}
async fn forward(socket: &UdpSocket, target: SocketAddrV4, npdu: &[u8]) {
    let origin = SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 9), address(socket).port());
    send(socket, target, &forwarded(origin, npdu)).await;
}
/// Ask `target` for its number by unicast, which it answers at once. The
/// answer to a broadcast question waits up to ten seconds (Clause 6.4.19,
/// #2597), on paused time in the server's own tests, so the exact replies
/// here are all asked for this way: a broadcast question on the wall
/// clock would leave an answer due at a time the test can't place.
async fn ask(socket: &UdpSocket, target: SocketAddrV4) {
    send(socket, target, &frame(0x0a, QUERY)).await;
}
async fn invalid_controls(
    peer: &UdpSocket,
    observer: &UdpSocket,
    local: SocketAddrV4,
    function: u8,
    group_function: u8,
) {
    let send_group = |npdu: Vec<u8>| async move {
        let bytes = if group_function == 4 {
            forwarded(address(peer), &npdu)
        } else {
            frame(group_function, &npdu)
        };
        let target = if group_function == 0x0b {
            SocketAddrV4::new(BROADCAST, local.port())
        } else {
            local
        };
        send(peer, target, &bytes).await;
    };
    send(peer, local, &frame(0x0a, &number(200, 1))).await;
    fence(peer, local).await;
    for npdu in [
        number(0, 1),
        number(65535, 1),
        number(200, 2),
        vec![1, 0x80, 0x13, 0, 200],
        vec![1, 0x88, 0, 4, 1, 9, 0x13, 0, 200, 1],
        vec![1, 0xa0, 255, 255, 0, 255, 0x13, 0, 200, 1],
    ] {
        send_group(npdu).await;
        ask(peer, local).await;
        expect_number(observer, local, function, 81).await;
    }
    for (i, npdu) in [
        vec![1, 0x80, 0x12, 0],
        vec![1, 0x88, 0, 4, 1, 9, 0x12],
        vec![1, 0xa0, 255, 255, 0, 255, 0x12],
    ]
    .into_iter()
    .enumerate()
    {
        send_group(npdu).await;
        let next = 82 + i as u16;
        teach(observer, local, function, next, async || {
            send_group(number(next, 1)).await
        })
        .await;
        ask(peer, local).await;
        expect_number(observer, local, function, 82 + i as u16).await;
    }
}

#[tokio::test]
async fn bip_number_foreign_full_server_wire_and_alternate_sender() {
    rerun_on_lost_port(async || {
        let (server, local, bbmd) = foreign(None).await;
        let alternate = udp().await;
        send(&bbmd, local, &frame(0, &[0, 0])).await;
        // No configured authority from unrelated Network Port999. An unknown query
        // and unicast announcement must not cause a response before the valid fence.
        ask(&alternate, local).await;
        send(&alternate, local, &frame(0x0a, &number(999, 1))).await;
        ask(&alternate, local).await;
        forward(&alternate, local, QUERY).await;
        fence(&alternate, local).await;
        // The BBMD's forwards teach, as a router's do (#2839): the first has
        // the server ask, and the answer to its question is what counts.
        let forwards = async |npdu: Vec<u8>| forward(&bbmd, local, &npdu).await;
        teach(&bbmd, local, 9, 77, async || forwards(number(77, 0)).await).await;
        ask(&alternate, local).await;
        expect_number(&bbmd, local, 9, 77).await;
        // A foreign device takes a Forwarded-NPDU only from its BBMD by unicast
        // (#1622): the alternate sender's announcement teaches nothing, and its
        // query draws no reply, so the next query is answered with 77.
        forward(&alternate, local, &number(78, 1)).await;
        forward(&alternate, local, QUERY).await;
        ask(&bbmd, local).await;
        expect_number(&bbmd, local, 9, 77).await;
        for (value, flag, expected) in [(78, 0, 78), (79, 1, 79), (80, 0, 79), (81, 1, 81)] {
            // The BBMD's forwards teach. Their logical group bit is not trust.
            teach(&bbmd, local, 9, value, async || {
                forwards(number(value, flag)).await
            })
            .await;
            ask(&bbmd, local).await;
            expect_number(&bbmd, local, 9, expected).await;
        }
        // Too-short forwarded BVLC and a length larger than the datagram are invalid.
        send(&bbmd, local, &[0x81, 4, 0, 9, 127, 0, 0, 1, 0]).await;
        send(&bbmd, local, &[0x81, 4, 0, 30, 127, 0, 0, 1, 0, 1]).await;
        ask(&bbmd, local).await;
        expect_number(&bbmd, local, 9, 81).await;
        invalid_controls(&bbmd, &bbmd, local, 9, 4).await;
        stopped(server, local).await
    })
    .await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn bip_number_bbmd_full_server_wire_admission() {
    rerun_on_lost_port(async || {
        use bacnet_transport::bbmd::{BdtEntry, ForeignDevicePolicy};
        let bdt = udp().await;
        let foreign = udp().await;
        let peer = udp().await;
        let impostor = udp().await;
        let (observer, port) = observer();
        let mut transport = BipTransport::new(Ipv4Addr::LOCALHOST, port, BROADCAST);
        transport.set_share_wildcard_port(true);
        transport.enable_bbmd(vec![BdtEntry {
            ip: Ipv4Addr::LOCALHOST.octets(),
            port: address(&bdt).port(),
            broadcast_mask: [255; 4],
        }]);
        transport.enable_foreign_device_registration(ForeignDevicePolicy::default());
        let (server, local) = start(transport, None).await?;
        let group = SocketAddrV4::new(BROADCAST, local.port());
        // Before relying on shared capture, prove the real production wildcard
        // receives this broadcast (BDT fanout) and the independent observer sees it.
        send(&peer, group, &frame(0x0b, QUERY)).await;
        let (seen, source) = receive(&observer).await;
        assert_eq!(source, address(&peer));
        assert_eq!(seen, frame(0x0b, QUERY));
        let (fanout, source) = receive(&bdt).await;
        assert_eq!(source, local);
        assert_eq!(fanout, forwarded(address(&peer), QUERY));
        send(&peer, local, &frame(0x0a, &number(999, 1))).await;
        ask(&peer, local).await;
        fence(&peer, local).await;
        // Each number is taught as a router teaches it (#2839): the first
        // announcement has the server ask, and the answer to its question
        // is what counts.
        teach(&observer, local, 0x0b, 77, async || {
            send(&peer, group, &frame(0x0b, &number(77, 0))).await
        })
        .await;
        ask(&peer, local).await;
        expect_number(&observer, local, 0x0b, 77).await;
        forward(&impostor, local, &number(200, 1)).await;
        fence(&impostor, local).await;
        ask(&peer, local).await;
        expect_number(&observer, local, 0x0b, 77).await;
        teach(&observer, local, 0x0b, 78, async || {
            forward(&bdt, local, &number(78, 0)).await
        })
        .await;
        ask(&peer, local).await;
        expect_number(&observer, local, 0x0b, 78).await;
        // Unregistered DBTN is NAKed and cannot teach.
        send(&foreign, local, &frame(9, &number(200, 1))).await;
        let (nak, source) = receive(&foreign).await;
        assert_eq!(source, local);
        assert_eq!(nak, frame(0, &[0, 0x60]));
        ask(&peer, local).await;
        expect_number(&observer, local, 0x0b, 78).await;
        send(&foreign, local, &frame(5, &60u16.to_be_bytes())).await;
        let (registered, source) = receive(&foreign).await;
        assert_eq!(source, local);
        assert_eq!(registered, frame(0, &[0, 0]));
        for (value, flag, expected) in [(79, 1, 79), (80, 0, 79), (81, 1, 81)] {
            teach(&observer, local, 0x0b, value, async || {
                send(&foreign, local, &frame(9, &number(value, flag))).await
            })
            .await;
            ask(&peer, local).await;
            expect_number(&observer, local, 0x0b, expected).await;
        }
        invalid_controls(&peer, &observer, local, 0x0b, 0x0b).await;
        drop(observer); // release the independently shared bind before reuse proof
        stopped(server, local).await
    })
    .await;
}

#[tokio::test]
async fn bip_number_foreign_registration_loss_and_retry_wire() {
    rerun_on_lost_port(async || {
        let (server, local, bbmd) = foreign(None).await;
        // Model peer registration responses, without inventing a transport status bit.
        send(&bbmd, local, &frame(0, &[0, 0])).await;
        let forwards = async |npdu: Vec<u8>| forward(&bbmd, local, &npdu).await;
        teach(&bbmd, local, 9, 77, async || forwards(number(77, 1)).await).await;
        ask(&bbmd, local).await;
        expect_number(&bbmd, local, 9, 77).await;
        send(&bbmd, local, &frame(0, &[0, 0x30])).await; // registration now refused
        send(&bbmd, local, &frame(0, &[0, 0x60])).await; // distribution refused after loss

        // The distribution NAK brings the next registration forward (#1622). Let
        // it fall due and read it here, so it can't arrive among the replies
        // below, however slow the runner. Advance only the local test runtime;
        // resume before awaiting real UDP.
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(31)).await;
        tokio::time::resume();
        let (retry, source) = receive(&bbmd).await;
        assert_eq!(source, local);
        assert_eq!(retry, frame(5, &60u16.to_be_bytes()));
        ask(&bbmd, local).await;
        // DBTN is still attempted after both NAKs, with the retry unanswered.
        expect_number(&bbmd, local, 9, 77).await;
        send(&bbmd, local, &frame(0, &[0, 0])).await;
        teach(&bbmd, local, 9, 78, async || forwards(number(78, 1)).await).await;
        ask(&bbmd, local).await;
        expect_number(&bbmd, local, 9, 78).await;
        stopped(server, local).await
    })
    .await;
}

async fn gated_progress_and_stop(bbmd_mode: bool, bare_drop: bool) -> std::io::Result<()> {
    let gates = Gates::new();
    let peer = udp().await;
    #[cfg(target_os = "linux")]
    let observed = bbmd_mode.then(observer);
    #[cfg(target_os = "linux")]
    let port = observed.as_ref().map_or(0, |(_, port)| *port);
    #[cfg(not(target_os = "linux"))]
    let port = 0;
    let (mut server, local, bbmd) = if bbmd_mode {
        let mut transport = BipTransport::new(Ipv4Addr::LOCALHOST, port, BROADCAST);
        // Beside the observer on Linux; a port the OS picks is never shared.
        transport.set_share_wildcard_port(true);
        transport.enable_bbmd(vec![]);
        let (server, local) = start(transport, Some(gates.clone())).await?;
        (server, local, None)
    } else {
        let (server, local, bbmd) = foreign(Some(gates.clone())).await;
        (server, local, Some(bbmd))
    };
    #[cfg(target_os = "linux")]
    let captured = observed.map(|(socket, _)| socket);
    // The number is taught as a router teaches it (#2839); the server's
    // question and router query are not held, only its answer is.
    if let Some(bbmd) = &bbmd {
        // The BBMD takes the registration, so the server's question goes.
        send(bbmd, local, &frame(0, &[0, 0])).await;
        teach(bbmd, local, 9, 77, async || {
            forward(bbmd, local, &number(77, 1)).await
        })
        .await;
        ask(bbmd, local).await;
    } else {
        #[cfg(target_os = "linux")]
        {
            let group = SocketAddrV4::new(BROADCAST, local.port());
            let observer = captured.as_ref().expect("the BBMD's observer");
            teach(observer, local, 0x0b, 77, async || {
                send(&peer, group, &frame(0x0b, &number(77, 1))).await
            })
            .await;
        }
        ask(&peer, local).await;
    }
    bounded(gates.entered.acquire()).await.unwrap().forget();
    let request = [1, 4, 0, 3, 42, 12, 0x0c, 0, 0, 0, 1, 0x19, 85];
    send(&peer, local, &frame(0x0a, &request)).await;
    let (wire, source) = receive(&peer).await;
    assert_eq!(source, local);
    assert_eq!(wire[1], 0x0a);
    let npdu = decode_npdu(Bytes::copy_from_slice(&wire[4..])).unwrap();
    let Apdu::ComplexAck(ack) = decode_apdu(npdu.payload).unwrap() else {
        panic!("ReadProperty ACK")
    };
    assert_eq!(ack.invoke_id, 42);
    assert_eq!(ack.service_choice.to_raw(), 12);
    assert_eq!(
        gates.dropped.available_permits(),
        0,
        "Number producer remains held"
    );
    if bare_drop {
        drop(server);
    } else {
        {
            let stop = server.stop();
            tokio::pin!(stop);
            bounded(async {
                tokio::select! {
                    _ = &mut stop => panic!("held transport stop"),
                    permit = gates.stop_entered.acquire() => { permit.unwrap().forget(); }
                }
            })
            .await;
        }
        bounded(gates.dropped.acquire()).await.unwrap().forget();
        gates.stop_release.add_permits(1);
        bounded(server.stop()).await.unwrap();
        drop(server);
    }
    if bare_drop {
        bounded(gates.dropped.acquire()).await.unwrap().forget();
    }
    #[cfg(target_os = "linux")]
    if let Some(captured) = captured {
        let mut bytes = [0; 2048];
        while let Ok((n, source)) = captured.try_recv_from(&mut bytes) {
            assert!(
                source != local.into() || bytes[..n] != frame(0x0b, &number(77, 0)),
                "held Number send never reached broadcast observer"
            );
        }
        drop(captured);
    }
    // Drop cleanup may finish asynchronously; successful exclusive bind is the
    // positive release event, with a watchdog rather than a fixed sleep.
    let rebound = bind_eventually(std::time::Duration::from_secs(5), || {
        std::net::UdpSocket::bind(local)
    })
    .await?;
    drop(rebound);
    if let Some(bbmd) = bbmd {
        let mut bytes = [0; 2048];
        assert!(
            bbmd.try_recv_from(&mut bytes).is_err(),
            "held Number send never reached BBMD"
        );
    }
    Ok(())
}
#[tokio::test]
async fn bip_number_foreign_held_producer_progress_stop_and_drop() {
    for drop in [false, true] {
        rerun_on_lost_port(async || gated_progress_and_stop(false, drop).await).await;
    }
}
#[cfg(target_os = "linux")]
#[tokio::test]
async fn bip_number_bbmd_held_producer_progress_stop_and_drop() {
    for drop in [false, true] {
        rerun_on_lost_port(async || gated_progress_and_stop(true, drop).await).await;
    }
}
