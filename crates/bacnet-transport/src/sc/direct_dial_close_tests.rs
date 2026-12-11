//! The close an outbound direct dial gives a socket it gives up (#2520), on
//! tokio's paused clock with sockets that record each close: no status for
//! a peer that never answers the Connect-Request, 1000 after its refusal,
//! and a Disconnect-Request then 1000 for a peer that turns out to be
//! another node.
use super::*;
use crate::sc::close_test_support::{Probe, Recorder, recorder};
use crate::sc_frame::{ScMessage, decode_sc_message, encode_sc_message};
use bacnet_test_support::wait_until;
use bytes::Bytes;

const LOCAL: Vmac = [0x11; 6];
const REMOTE: Vmac = [0x22; 6];

/// How the dialled peer answers the Connect-Request.
#[derive(Debug, Clone, Copy)]
enum Answer {
    Silence,
    Nak,
    /// A Connect-Accept from a node other than the one dialled.
    WrongPeer,
}

fn reply(function: ScFunction, message_id: u16, payload: Vec<u8>) -> Vec<u8> {
    let message = ScMessage {
        function,
        message_id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from(payload),
    };
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &message);
    buf.to_vec()
}

#[tokio::test(start_paused = true)]
async fn a_direct_dial_closes_the_socket_it_gives_up() {
    for (answer, expected) in [
        (Answer::Silence, None),
        (Answer::Nak, Some(1000)),
        (Answer::WrongPeer, Some(1000)),
    ] {
        let (dialled_tx, mut dialled) = tokio::sync::mpsc::unbounded_channel::<Probe>();
        let direct = DirectShared::<Recorder>::new(Arc::new(DirectMembership::default()));
        *direct.dialer.lock().await = Some(DirectDialer::Custom(Arc::new(move |_uri| {
            let (socket, probe) = recorder();
            let _ = dialled_tx.send(probe);
            Box::pin(async move { Ok(socket) })
        })));
        let peer = tokio::spawn(async move {
            let probe = dialled.recv().await.unwrap();
            let request = decode_sc_message(&probe.hub.recv().await.unwrap()).unwrap();
            assert_eq!(request.function, ScFunction::ConnectRequest);
            let id = request.message_id;
            match answer {
                Answer::Silence => {}
                Answer::Nak => {
                    let nak = vec![0x06, 0x01, 0x00, 0x00, 0x03, 0x00, 0x00];
                    probe
                        .hub
                        .send(Bytes::copy_from_slice(&reply(ScFunction::Result, id, nak)))
                        .await
                        .unwrap();
                }
                Answer::WrongPeer => {
                    let mut accept = vec![0x33; 6];
                    accept.extend_from_slice(&[0x44; 16]);
                    accept.extend_from_slice(&[0x05, 0xc4, 0x05, 0xc4]);
                    let wire = reply(ScFunction::ConnectAccept, id, accept);
                    probe.hub.send(Bytes::copy_from_slice(&wire)).await.unwrap();
                    let goodbye = decode_sc_message(&probe.hub.recv().await.unwrap()).unwrap();
                    assert_eq!(goodbye.function, ScFunction::DisconnectRequest);
                }
            }
            probe
        });
        let mut conn = ScConnection::new(LOCAL, [1; 16]);
        conn.state = ScConnectionState::Connected;
        let sent = direct
            .try_direct_uris(
                &["wss://peer.example/sc".to_owned()],
                REMOTE,
                &[1, 0, 0x30],
                &[],
                &Arc::new(Mutex::new(conn)),
                DirectTiming {
                    connect_timeout_ms: 100,
                    heartbeat_ms: (30_000, 60_000),
                    disconnect_wait: crate::sc::CLOSE_GRACE,
                },
            )
            .await;
        assert!(sent.is_err(), "{answer:?}: no route was made");
        let probe = peer.await.unwrap();
        wait_until("the dial's close", async || !probe.closes().is_empty()).await;
        assert_eq!(probe.closes(), [expected], "{answer:?}");
        direct.disable();
    }
}

/// A send that dials a URI whose server accepts as another node and never
/// answers the Disconnect-Request waits at most the close grace for it, not
/// a 300 s disconnect wait. The URI backs off before that goodbye, so a send
/// during it, or after, goes by the hub without dialling it again (#2852).
#[tokio::test(start_paused = true)]
async fn a_dial_to_another_node_gives_up_within_the_close_grace() {
    const URI: &str = "wss://peer.example/sc";
    let (dialled_tx, mut dialled) = tokio::sync::mpsc::unbounded_channel::<Probe>();
    let direct = DirectShared::<Recorder>::new(Arc::new(DirectMembership::default()));
    *direct.dialer.lock().await = Some(DirectDialer::Custom(Arc::new(move |_uri| {
        let (socket, probe) = recorder();
        let _ = dialled_tx.send(probe);
        Box::pin(async move { Ok(socket) })
    })));
    let (asked_tx, asked) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let probe = dialled.recv().await.unwrap();
        let request = decode_sc_message(&probe.hub.recv().await.unwrap()).unwrap();
        let mut accept = vec![0x33; 6];
        accept.extend_from_slice(&[0x44; 16]);
        accept.extend_from_slice(&[0x05, 0xc4, 0x05, 0xc4]);
        let wire = reply(ScFunction::ConnectAccept, request.message_id, accept);
        probe.hub.send(Bytes::from(wire)).await.unwrap();
        let goodbye = decode_sc_message(&probe.hub.recv().await.unwrap()).unwrap();
        assert_eq!(goodbye.function, ScFunction::DisconnectRequest);
        let _ = asked_tx.send(());
        // Never answered; the socket stays open while the probe lives.
        probe
    });
    let mut conn = ScConnection::new(LOCAL, [1; 16]);
    conn.state = ScConnectionState::Connected;
    let conn = Arc::new(Mutex::new(conn));
    let timing = DirectTiming {
        connect_timeout_ms: 5_000,
        heartbeat_ms: (30_000, 60_000),
        disconnect_wait: Duration::from_secs(300),
    };
    let uris = [URI.to_owned()];
    let began = tokio::time::Instant::now();
    let (sent, backed_off_in_goodbye) = tokio::join!(
        async {
            let sent = direct
                .try_direct_uris(&uris, REMOTE, &[1, 0, 0x30], &[], &conn, timing)
                .await;
            (sent, began.elapsed())
        },
        async {
            asked.await.expect("the dial asked to disconnect");
            direct.test_is_backed_off(URI).await
        }
    );
    let (sent, took) = sent;
    assert!(sent.is_err(), "no route to another node");
    assert!(took <= crate::sc::CLOSE_GRACE * 2, "{took:?}");
    assert!(backed_off_in_goodbye, "backed off before the goodbye");
    assert!(direct.test_is_backed_off(URI).await, "the URI backs off");
    let _probe = peer.await.unwrap();
    // The next send finds no URI to dial: it fails at once, for the hub.
    let again = tokio::time::Instant::now();
    let sent = direct
        .try_direct_uris(&uris, REMOTE, &[1, 0, 0x30], &[], &conn, timing)
        .await;
    assert!(sent.is_err());
    assert_eq!(again.elapsed(), Duration::ZERO);
    direct.disable();
}

/// An Address-Resolution-ACK that names one URI three times makes a send
/// dial it once (#2852).
#[tokio::test(start_paused = true)]
async fn a_uri_named_twice_is_dialled_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    const URI: &str = "wss://peer.example/sc";
    let dials = Arc::new(AtomicUsize::new(0));
    let counted = dials.clone();
    let direct = DirectShared::<Recorder>::new(Arc::new(DirectMembership::default()));
    *direct.dialer.lock().await = Some(DirectDialer::Custom(Arc::new(move |_uri| {
        counted.fetch_add(1, Ordering::SeqCst);
        let (socket, probe) = recorder();
        // A peer that accepts as another node, then hangs up.
        tokio::spawn(async move {
            let request = decode_sc_message(&probe.hub.recv().await.unwrap()).unwrap();
            let mut accept = vec![0x33; 6];
            accept.extend_from_slice(&[0x44; 16]);
            accept.extend_from_slice(&[0x05, 0xc4, 0x05, 0xc4]);
            let wire = reply(ScFunction::ConnectAccept, request.message_id, accept);
            probe.hub.send(Bytes::from(wire)).await.unwrap();
        });
        Box::pin(async move { Ok(socket) })
    })));
    let mut conn = ScConnection::new(LOCAL, [1; 16]);
    conn.state = ScConnectionState::Connected;
    let uris = [URI.to_owned(), URI.to_owned(), URI.to_owned()];
    let sent = direct
        .try_direct_uris(
            &uris,
            REMOTE,
            &[1, 0, 0x30],
            &[],
            &Arc::new(Mutex::new(conn)),
            DirectTiming {
                connect_timeout_ms: 100,
                heartbeat_ms: (30_000, 60_000),
                disconnect_wait: Duration::from_secs(1),
            },
        )
        .await;
    assert!(sent.is_err());
    assert_eq!(dials.load(Ordering::SeqCst), 1);
    direct.disable();
}

/// A dialled peer refused because another certificate holds its Device UUID
/// backs its URI off before the goodbye, which it never answers, so a send
/// during that wait goes by the hub without dialling it (#2954, #2852).
#[tokio::test(start_paused = true)]
async fn a_contested_dial_backs_off_before_its_goodbye() {
    const URI: &str = "wss://peer.example/sc";
    const PEER_UUID: [u8; 16] = [0x44; 16];
    let membership = Arc::new(DirectMembership::default());
    // An accepted member holds the peer's UUID under a certificate.
    let member = membership
        .reserve(
            Claim {
                uuid: PEER_UUID,
                vmac: [0x33; 6],
                holder: Some(crate::port::ScPrincipal::from_leaf_sha256([1; 32])),
            },
            [1; 16],
            LOCAL,
            DirectRole::Accepted,
            4,
        )
        .unwrap()
        .commit();
    let (dialled_tx, mut dialled) = tokio::sync::mpsc::unbounded_channel::<Probe>();
    let direct = DirectShared::<Recorder>::new(membership);
    *direct.dialer.lock().await = Some(DirectDialer::Custom(Arc::new(move |_uri| {
        let (socket, probe) = recorder();
        let _ = dialled_tx.send(probe);
        Box::pin(async move { Ok(socket) })
    })));
    let (asked_tx, asked) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let probe = dialled.recv().await.unwrap();
        let request = decode_sc_message(&probe.hub.recv().await.unwrap()).unwrap();
        // The node dialled, under the UUID the member holds.
        let mut accept = REMOTE.to_vec();
        accept.extend_from_slice(&PEER_UUID);
        accept.extend_from_slice(&[0x05, 0xc4, 0x05, 0xc4]);
        let wire = reply(ScFunction::ConnectAccept, request.message_id, accept);
        probe.hub.send(Bytes::from(wire)).await.unwrap();
        let goodbye = decode_sc_message(&probe.hub.recv().await.unwrap()).unwrap();
        assert_eq!(goodbye.function, ScFunction::DisconnectRequest);
        let _ = asked_tx.send(());
        probe
    });
    let mut conn = ScConnection::new(LOCAL, [1; 16]);
    conn.state = ScConnectionState::Connected;
    let conn = Arc::new(Mutex::new(conn));
    let timing = DirectTiming {
        connect_timeout_ms: 5_000,
        heartbeat_ms: (30_000, 60_000),
        disconnect_wait: Duration::from_secs(300),
    };
    let uris = [URI.to_owned()];
    let (sent, backed_off_in_goodbye) = tokio::join!(
        direct.try_direct_uris(&uris, REMOTE, &[1, 0, 0x30], &[], &conn, timing),
        async {
            asked.await.expect("the dial asked to disconnect");
            direct.test_is_backed_off(URI).await
        }
    );
    assert!(sent.is_err(), "the dialled peer is another holder");
    assert!(backed_off_in_goodbye, "backed off before the goodbye");
    assert!(member.is_current());
    let _probe = peer.await.unwrap();
    direct.disable();
}

/// A sender that waits for each reply does not redial a URI whose goodbye
/// outlasted its delay: the delay counts again from the goodbye's end
/// (#2852). On the wall clock, which the backoff runs on.
#[tokio::test]
async fn a_slow_goodbye_does_not_cut_the_backoff_short() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    const URI: &str = "wss://peer.example/sc";
    let dials = Arc::new(AtomicUsize::new(0));
    let counted = dials.clone();
    let (dialled_tx, mut dialled) = tokio::sync::mpsc::unbounded_channel::<Probe>();
    let direct = DirectShared::<Recorder>::new(Arc::new(DirectMembership::default()));
    *direct.dialer.lock().await = Some(DirectDialer::Custom(Arc::new(move |_uri| {
        counted.fetch_add(1, Ordering::SeqCst);
        let (socket, probe) = recorder();
        let _ = dialled_tx.send(probe);
        Box::pin(async move { Ok(socket) })
    })));
    // Two failures before, run out: this one's delay is 800 ms, shorter
    // than the 1 s goodbye a peer that never answers holds the send for.
    {
        let mut backoff = direct.backoff.lock().await;
        let now = std::time::Instant::now();
        backoff.record_failure(URI.to_owned(), now);
        backoff.record_failure(URI.to_owned(), now);
        backoff.entries.get_mut(URI).unwrap().not_before = now;
    }
    let peer = tokio::spawn(async move {
        let probe = dialled.recv().await.unwrap();
        let request = decode_sc_message(&probe.hub.recv().await.unwrap()).unwrap();
        let mut accept = vec![0x33; 6];
        accept.extend_from_slice(&[0x44; 16]);
        accept.extend_from_slice(&[0x05, 0xc4, 0x05, 0xc4]);
        let wire = reply(ScFunction::ConnectAccept, request.message_id, accept);
        probe.hub.send(Bytes::from(wire)).await.unwrap();
        let goodbye = decode_sc_message(&probe.hub.recv().await.unwrap()).unwrap();
        assert_eq!(goodbye.function, ScFunction::DisconnectRequest);
        probe
    });
    let mut conn = ScConnection::new(LOCAL, [1; 16]);
    conn.state = ScConnectionState::Connected;
    let conn = Arc::new(Mutex::new(conn));
    let timing = DirectTiming {
        connect_timeout_ms: 1_000,
        heartbeat_ms: (30_000, 60_000),
        disconnect_wait: Duration::from_secs(300),
    };
    let uris = [URI.to_owned()];
    let sent = direct
        .try_direct_uris(&uris, REMOTE, &[1, 0, 0x30], &[], &conn, timing)
        .await;
    assert!(sent.is_err(), "no route to another node");
    let ended = std::time::Instant::now();
    assert!(
        direct.eligible_uris(&uris, ended).await.is_empty(),
        "the delay ran out during the goodbye"
    );
    // The sender's next message goes by the hub, with no dial.
    let sent = direct
        .try_direct_uris(&uris, REMOTE, &[1, 0, 0x30], &[], &conn, timing)
        .await;
    assert!(sent.is_err());
    assert_eq!(dials.load(Ordering::SeqCst), 1);
    let _probe = peer.await.unwrap();
    direct.disable();
}
