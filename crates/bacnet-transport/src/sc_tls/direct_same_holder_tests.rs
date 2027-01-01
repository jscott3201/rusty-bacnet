//! The direct listener's same-holder rule over real TLS (#2954): a claim on
//! an established member's Device UUID is honoured only for the certificate
//! that member presented. Any other certificate reads the duplicate-VMAC
//! refusal and the incumbent stays in place.
use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const OTHER_VMAC: [u8; 6] = [0x23; 6];
const OTHER_UUID: [u8; 16] = [8; 16];

/// What a refused newcomer reads: the duplicate-VMAC NAK, then the close.
async fn assert_refused(ws: &TlsWebSocket, reply: &ScMessage) {
    assert_nak(
        reply,
        ErrorClass::COMMUNICATION,
        ErrorCode::NODE_DUPLICATE_VMAC,
    );
    let closed = tokio::time::timeout(Duration::from_secs(3), ws.recv()).await;
    assert!(closed.unwrap().is_err(), "a refused peer is closed");
}

/// `ws` is still the listener's one member, under `vmac`, with the
/// `generation` it was admitted with: its NPDUs are admitted, and what the
/// listener sends to `vmac` is the next frame it reads, so it was sent no
/// Disconnect-Request either.
async fn assert_still_member(
    listener: &DirectListener,
    ws: &TlsWebSocket,
    rx: &mut tokio::sync::mpsc::Receiver<crate::port::ReceivedNpdu>,
    vmac: [u8; 6],
    generation: &[u64],
) {
    assert_eq!(listener.membership.current_generations(), generation);
    assert_eq!(listener.membership.counts(), (1, 0));
    assert_routable(ws, rx, vmac).await;
    let route = listener
        .membership
        .route(&vmac)
        .expect("the member's route");
    route.send_npdu(&[1, 0, 0x51], &[]).await.unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(3), ws.recv())
        .await
        .unwrap()
        .unwrap();
    let frame = decode_sc_message(&frame).unwrap();
    assert_eq!(frame.function, ScFunction::EncapsulatedNpdu);
    assert_eq!(frame.payload.as_ref(), &[1, 0, 0x51]);
}

async fn assert_disconnect_request(ws: &TlsWebSocket) {
    let frame = tokio::time::timeout(Duration::from_secs(3), ws.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        decode_sc_message(&frame).unwrap().function,
        ScFunction::DisconnectRequest
    );
}

#[tokio::test]
async fn a_second_certificate_with_a_known_uuid_is_refused_and_the_incumbent_stays() {
    let ca = TestCa::generate();
    let (mut listener, mut rx) = start_listener(&ca, |c| c.with_max_established_peers(4)).await;
    let (incumbent, accepted) = connect_claim(&listener, &ca, DIAL_VMAC, DIAL_UUID).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    let generation = listener.membership.current_generations();
    // The same CA signed the intruder's certificate, so TLS admits it.
    let intruder = ca.node_config(vec!["intruder".into()]);
    for vmac in [DIAL_VMAC, OTHER_VMAC] {
        let (refused, reply) = connect_claim_as(&listener, intruder.clone(), vmac, DIAL_UUID).await;
        assert_refused(&refused, &reply).await;
        assert_still_member(&listener, &incumbent, &mut rx, DIAL_VMAC, &generation).await;
        assert!(listener.membership.route(&OTHER_VMAC).is_none());
    }
    assert_eq!(listener.sessions().len(), 1);
    listener.stop().await;
}

#[tokio::test]
async fn the_same_certificate_takes_its_place_back_with_either_vmac() {
    let ca = TestCa::generate();
    let (mut listener, mut rx) = start_listener(&ca, |c| c.with_max_established_peers(1)).await;
    let (first, accepted) = connect_claim(&listener, &ca, DIAL_VMAC, DIAL_UUID).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    // An unchanged VMAC, then a changed one, as after a restart.
    let (second, accepted) = connect_claim(&listener, &ca, DIAL_VMAC, DIAL_UUID).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    assert_disconnect_request(&first).await;
    assert_routable(&second, &mut rx, DIAL_VMAC).await;
    let (third, accepted) = connect_claim(&listener, &ca, OTHER_VMAC, DIAL_UUID).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    assert_disconnect_request(&second).await;
    assert_routable(&third, &mut rx, OTHER_VMAC).await;
    assert!(listener.membership.route(&DIAL_VMAC).is_none());
    assert_eq!(listener.membership.counts(), (1, 0));
    listener.stop().await;
}

#[tokio::test]
async fn a_second_certificate_claiming_an_established_vmac_under_a_new_uuid_is_refused() {
    let ca = TestCa::generate();
    let (mut listener, mut rx) = start_listener(&ca, |c| c.with_max_established_peers(4)).await;
    let (incumbent, accepted) = connect_claim(&listener, &ca, DIAL_VMAC, DIAL_UUID).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    let generation = listener.membership.current_generations();
    let intruder = ca.node_config(vec!["intruder".into()]);
    let (refused, reply) = connect_claim_as(&listener, intruder, DIAL_VMAC, OTHER_UUID).await;
    assert_refused(&refused, &reply).await;
    assert_still_member(&listener, &incumbent, &mut rx, DIAL_VMAC, &generation).await;
    listener.stop().await;
}

/// The accepted wait: a node whose renewed certificate reconnects while the
/// listener still holds its old connection is refused, and gets in once the
/// listener's idle bound has dropped that connection.
#[tokio::test]
async fn a_renewed_certificate_gets_in_once_the_old_connection_is_dropped() {
    let ca = TestCa::generate();
    let (mut listener, mut rx) = start_listener(&ca, |c| {
        c.with_max_established_peers(1)
            .with_idle_timeout(Duration::from_millis(400))
    })
    .await;
    // The old connection: held open by the peer, and silent from here on.
    let (old, accepted) = connect_claim(&listener, &ca, DIAL_VMAC, DIAL_UUID).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    let renewed = ca.node_config(vec!["node".into()]);
    let mut refusals = 0;
    let admitted = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let (ws, reply) =
                connect_claim_as(&listener, renewed.clone(), DIAL_VMAC, DIAL_UUID).await;
            if reply.function == ScFunction::ConnectAccept {
                break ws;
            }
            assert_refused(&ws, &reply).await;
            refusals += 1;
        }
    })
    .await
    .unwrap();
    assert!(refusals > 0, "refused while the old connection was held");
    assert_routable(&admitted, &mut rx, DIAL_VMAC).await;
    drop(old);
    listener.stop().await;
}

/// The #2954 liveness bound over real TLS: the old connection is dead to
/// the listener (open, never read, never answering) while the listener
/// keeps sending to its VMAC. Those writes succeed into the socket's
/// buffers; they must not hold the member, or the renewed certificate
/// would wait for TCP to give up.
#[tokio::test]
async fn a_renewed_certificate_gets_in_while_the_listener_writes_to_the_dead_connection() {
    let ca = TestCa::generate();
    let (mut listener, mut rx) = start_listener(&ca, |c| {
        c.with_max_established_peers(1)
            .with_idle_timeout(Duration::from_millis(600))
    })
    .await;
    let (old, accepted) = connect_claim(&listener, &ca, DIAL_VMAC, DIAL_UUID).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    let old_generation = listener.membership.current_generations();
    let membership = listener.membership.clone();
    let writes = Arc::new(AtomicUsize::new(0));
    let written = writes.clone();
    let writer = tokio::spawn(async move {
        // Only to the old member: the writer stops once it is gone.
        while membership.current_generations() == old_generation {
            if let Some(route) = membership.route(&DIAL_VMAC)
                && route.send_npdu(&[1, 0, 0x52], &[]).await.is_ok()
            {
                written.fetch_add(1, Ordering::Relaxed);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    let renewed = ca.node_config(vec!["node".into()]);
    let mut refusals = 0;
    let admitted = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let (ws, reply) =
                connect_claim_as(&listener, renewed.clone(), DIAL_VMAC, DIAL_UUID).await;
            if reply.function == ScFunction::ConnectAccept {
                break ws;
            }
            assert_refused(&ws, &reply).await;
            refusals += 1;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the listener's own writes held the dead connection");
    writer.await.unwrap();
    assert!(refusals > 0, "refused while the old connection was held");
    assert!(
        writes.load(Ordering::Relaxed) >= 10,
        "the listener kept writing to the old connection"
    );
    assert_routable(&admitted, &mut rx, DIAL_VMAC).await;
    drop(old);
    listener.stop().await;
}

/// That a real Pong gets through real TLS: the peer reads what the
/// listener sends, never sends a BVLC frame and answers no
/// Heartbeat-Request, which Annex AB lets an initiating peer do. Its
/// WebSocket layer answers the listener's Ping. The third probe pair can
/// only go out if the Pongs to the first two restarted the bound. The
/// timing itself is pinned on the paused clock (`idle_tests`); the bound
/// here is long so a slow runner cannot drop the peer.
#[tokio::test]
async fn a_peer_that_only_receives_is_kept_by_its_pongs() {
    let ca = TestCa::generate();
    let (mut listener, _rx) = start_listener(&ca, |c| {
        c.with_max_established_peers(1)
            .with_idle_timeout(Duration::from_secs(4))
    })
    .await;
    let (ws, accepted) = connect_claim(&listener, &ca, DIAL_VMAC, DIAL_UUID).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    let generation = listener.membership.current_generations();
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();
    let reader = tokio::spawn(async move {
        while let Ok(frame) = ws.recv().await {
            if decode_sc_message(&frame).unwrap().function == ScFunction::HeartbeatRequest {
                seen.fetch_add(1, Ordering::Relaxed);
            }
        }
    });
    tokio::time::timeout(Duration::from_secs(60), async {
        while requests.load(Ordering::Relaxed) < 3 {
            let route = listener
                .membership
                .route(&DIAL_VMAC)
                .expect("dropped although its WebSocket layer answers every Ping");
            route.send_npdu(&[1, 0, 0x53], &[]).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("three probe pairs");
    assert_eq!(listener.membership.current_generations(), generation);
    reader.abort();
    listener.stop().await;
}

/// Two certificates race for one Device UUID nobody holds yet: one is
/// accepted, and the other is refused then and on every later try, by the
/// reservation first (RESOURCES / OTHER) or by the established winner.
#[tokio::test]
async fn two_certificates_racing_for_a_free_uuid_have_one_winner_in_both_orders() {
    for reverse in [false, true] {
        let ca = TestCa::generate();
        let (mut listener, mut rx) = start_listener(&ca, |c| c.with_max_established_peers(2)).await;
        let (a_tls, b_tls) = (ca.node(), ca.node_config(vec!["b".into()]));
        let url = direct_url(&listener.local_addr());
        let a = TlsWebSocket::connect_direct(&url, a_tls.clone())
            .await
            .unwrap();
        let b = TlsWebSocket::connect_direct(&url, b_tls.clone())
            .await
            .unwrap();
        wait_counts(&listener, 2, 2).await;
        let barrier = tokio::sync::Barrier::new(2);
        let attempt = |ws: TlsWebSocket| {
            let barrier = &barrier;
            async move {
                let mut conn = ScConnection::new(DIAL_VMAC, DIAL_UUID);
                let mut bytes = BytesMut::new();
                encode_sc_message(&mut bytes, &conn.build_connect_request());
                barrier.wait().await;
                ws.send(bytes.freeze()).await.unwrap();
                let reply = tokio::time::timeout(Duration::from_secs(3), ws.recv())
                    .await
                    .unwrap()
                    .unwrap();
                (ws, decode_sc_message(&reply).unwrap())
            }
        };
        let ((a, a_reply), (b, b_reply)) = if reverse {
            let (b, a) = tokio::join!(attempt(b), attempt(a));
            (a, b)
        } else {
            tokio::join!(attempt(a), attempt(b))
        };
        let a_won = a_reply.function == ScFunction::ConnectAccept;
        let (winner, loser_reply, loser_tls) = if a_won {
            (a, b_reply, b_tls)
        } else {
            assert_eq!(b_reply.function, ScFunction::ConnectAccept);
            (b, a_reply, a_tls)
        };
        // The loser met the winner's reservation or its established entry.
        assert_eq!(loser_reply.function, ScFunction::Result);
        let code = u16::from_be_bytes([loser_reply.payload[5], loser_reply.payload[6]]);
        assert!(
            [ErrorCode::OTHER, ErrorCode::NODE_DUPLICATE_VMAC]
                .map(ErrorCode::to_raw)
                .contains(&code),
            "unexpected refusal {code}"
        );
        let generation = listener.membership.current_generations();
        assert_eq!(generation.len(), 1);
        let (retry, reply) = connect_claim_as(&listener, loser_tls, DIAL_VMAC, DIAL_UUID).await;
        assert_refused(&retry, &reply).await;
        assert_still_member(&listener, &winner, &mut rx, DIAL_VMAC, &generation).await;
        listener.stop().await;
    }
}

/// An incumbent's own reconnection races another certificate's claim on its
/// UUID: the reconnection is accepted and the other is refused, whichever
/// Connect-Request the listener reads first.
#[tokio::test]
async fn a_reconnecting_holder_wins_against_another_certificate_in_both_orders() {
    for reverse in [false, true] {
        let ca = TestCa::generate();
        let (mut listener, mut rx) = start_listener(&ca, |c| c.with_max_established_peers(2)).await;
        let (old, accepted) = connect_claim(&listener, &ca, DIAL_VMAC, DIAL_UUID).await;
        assert_eq!(accepted.function, ScFunction::ConnectAccept);
        let intruder = ca.node_config(vec!["intruder".into()]);
        let holder = connect_claim(&listener, &ca, OTHER_VMAC, DIAL_UUID);
        let other = connect_claim_as(&listener, intruder, OTHER_VMAC, DIAL_UUID);
        let ((new, accepted), (refused, reply)) = if reverse {
            let (other, holder) = tokio::join!(other, holder);
            (holder, other)
        } else {
            tokio::join!(holder, other)
        };
        assert_eq!(accepted.function, ScFunction::ConnectAccept);
        assert_refused(&refused, &reply).await;
        assert_disconnect_request(&old).await;
        let generation = listener.membership.current_generations();
        assert_still_member(&listener, &new, &mut rx, OTHER_VMAC, &generation).await;
        listener.stop().await;
    }
}
