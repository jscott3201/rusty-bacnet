//! Shared endpoint Number ownership over actual BBMD/foreign loopback UDP.
//! Actual loopback UDP only. BBMD broadcast observation requires Linux sharing.
#[cfg(target_os = "linux")]
#[path = "bip_network_numbers/composed.rs"]
mod composed;
#[path = "support/port_retry.rs"]
mod port_retry;
#[path = "bip_network_numbers/support.rs"]
mod support;
use bacnet_endpoint::session::SessionRole;
use bacnet_transport::bip::{BipMode, ForeignDeviceConfig};
use port_retry::rerun_on_lost_port;
use std::net::{Ipv4Addr, SocketAddrV4};
use support::*;
use tokio::net::UdpSocket;

async fn foreign() -> (Endpoint, SocketAddrV4, UdpSocket) {
    let bbmd = udp().await;
    let (endpoint, local) = start(
        builder()
            .role(SessionRole::ClientOnly)
            .mode(BipMode::Foreign(ForeignDeviceConfig {
                bbmd: (Ipv4Addr::LOCALHOST, address(&bbmd).port()).into(),
                renewal_interval: None,
                ttl: 60,
            })),
    )
    .await
    .unwrap(); // port 0: nothing to lose
    assert!(endpoint.server().is_none());
    let (registration, source) = receive(&bbmd).await;
    assert_eq!(source, local);
    assert_eq!(registration, frame(5, &60u16.to_be_bytes()));
    (endpoint, local, bbmd)
}
async fn forward(socket: &UdpSocket, target: SocketAddrV4, npdu: &[u8]) {
    let origin = SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 9), address(socket).port());
    send(socket, target, &forwarded(origin, npdu)).await;
}
/// Ask `target` for its number by unicast, which it answers at once. The
/// answer to a broadcast question waits up to ten seconds (Clause 6.4.19,
/// #2597), on paused time in the owners' own tests, so the exact replies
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
        vec![1, 0x80, 0x13, 0, 200, 1, 0],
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
async fn endpoint_number_foreign_client_wire_and_alternate_sender() {
    // The closing release probe can lose the port to another process (#1070).
    rerun_on_lost_port(async || {
        let (server, local, bbmd) = foreign().await;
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
        // the session ask, and the answer to its question is what counts.
        let forwards = async |npdu: Vec<u8>| forward(&bbmd, local, &npdu).await;
        teach(&bbmd, local, 9, 77, async || forwards(number(77, 0)).await).await;
        ask(&alternate, local).await;
        expect_number(&bbmd, local, 9, 77).await;
        // A foreign device takes a Forwarded-NPDU only from its BBMD by unicast
        // (#1622): the alternate sender's announcement teaches nothing, and
        // its query draws no reply, so the next query is answered with 77.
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
        // Model peer registration responses, without inventing a transport status bit.
        send(&bbmd, local, &frame(0, &[0, 0])).await;
        teach(&bbmd, local, 9, 77, async || forwards(number(77, 1)).await).await;
        ask(&bbmd, local).await;
        expect_number(&bbmd, local, 9, 77).await;
        send(&bbmd, local, &frame(0, &[0, 0x30])).await; // registration now refused
        send(&bbmd, local, &frame(0, &[0, 0x60])).await; // distribution refused after loss

        // The distribution NAK brings the next registration forward (#1622).
        // Let it fall due and read it here, so it can't arrive among the
        // replies below, however slow the runner. Advance only the local
        // test runtime; resume before awaiting real UDP.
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

/// A session stopped, or only dropped, while its client lives lets go of
/// its port (#2617): the client then sends nothing, through its seat or
/// through its link.
#[tokio::test]
async fn a_session_stopped_or_dropped_under_a_live_client_releases_its_port() {
    use bacnet_client::client::Broadcast;
    use bacnet_transport::port::TransportPort;
    for bare_drop in [false, true] {
        // The release probe can lose the port to another process (#1070).
        rerun_on_lost_port(async || {
            // Port 0: nothing to lose at the start.
            let (mut endpoint, local) = start(builder().role(SessionRole::Both)).await.unwrap();
            let client = endpoint.client().unwrap();
            if !bare_drop {
                bounded(endpoint.stop()).await.unwrap();
            }
            drop(endpoint);
            // A drop's aborted tasks let go of the socket in the background.
            let probe = || std::net::UdpSocket::bind(local);
            port_retry::bind_eventually(std::time::Duration::from_secs(5), probe)
                .await
                .map(drop)?;
            assert!(
                bounded(client.who_is(Broadcast::Global, None))
                    .await
                    .is_err()
            );
            let sent = bounded(client.transport().send_broadcast(&[1, 0])).await;
            // The B/IP link's stopped state: it starts again (#1833).
            assert!(
                matches!(
                    &sent,
                    Err(bacnet_types::error::Error::State(
                        bacnet_types::error::Lifecycle::NotRunning,
                        _
                    ))
                ),
                "bare drop {bare_drop}: {sent:?}"
            );
            Ok(())
        })
        .await;
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn endpoint_number_bbmd_server_wire_admission() {
    // The closing release probe can lose the port to another process (#1070).
    rerun_on_lost_port(async || {
        use bacnet_transport::bbmd::{BdtEntry, ForeignDevicePolicy};
        use bacnet_transport::bip::BbmdOptions;
        let bdt = udp().await;
        let foreign = udp().await;
        let peer = udp().await;
        let impostor = udp().await;
        let (observer, port) = observer();
        let configured = builder_on(port)
            .share_wildcard_port(true)
            .role(SessionRole::ServerOnly)
            .mode(BipMode::Bbmd(BbmdOptions {
                bdt: vec![BdtEntry {
                    ip: Ipv4Addr::LOCALHOST.octets(),
                    port: address(&bdt).port(),
                    broadcast_mask: [255; 4],
                }],
                foreign_device_policy: Some(ForeignDevicePolicy::default()),
                ..BbmdOptions::default()
            }));
        let (server, local) = start(configured).await?;
        assert!(server.server().is_some());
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
        // announcement has the node ask, and the answer to its question is
        // what counts.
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

/// A port taken between the observer's bind and the node's start reruns the
/// test, and a start error that is not a lost port fails the first run
/// (#2425).
#[cfg(target_os = "linux")]
mod start_loses_observer_port {
    use super::*;
    use std::cell::Cell;

    #[tokio::test]
    async fn taken_port_reruns_the_test() {
        let attempts = Cell::new(0);
        rerun_on_lost_port(async || {
            attempts.set(attempts.get() + 1);
            let (_observer, port) = observer();
            // A plain bind of another address: the observer's socket doesn't
            // conflict with it, but the node's wildcard bind does.
            let held = (attempts.get() == 1)
                .then(|| std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).unwrap());
            let result = start(
                builder_on(port)
                    .share_wildcard_port(true)
                    .mode(BipMode::Bbmd(bacnet_transport::bip::BbmdOptions::default())),
            )
            .await;
            if held.is_some() {
                assert!(
                    result
                        .as_ref()
                        .is_err_and(port_retry::lost_to_another_socket)
                );
            }
            drop(held);
            let (endpoint, local) = result?;
            stopped(endpoint, local).await
        })
        .await;
        assert_eq!(attempts.get(), 2, "the lost port reruns exactly once");
    }

    #[test]
    fn other_start_errors_fail_the_first_run() {
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = attempts.clone();
        // A thread of its own, so the panic is the run's outcome, not the test's.
        let outcome = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(rerun_on_lost_port(async || {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Err(port_retry::bind_error(
                        bacnet_types::error::Error::invalid_config("not a bind"),
                    ))
                }));
        })
        .join();
        assert!(outcome.is_err());
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
