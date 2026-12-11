//! Real TLS cross-role membership, outbound publication and teardown.
use super::*;
use crate::port::ReceivedNpdu;
use crate::sc_frame::{ScBvlcResult, decode_sc_message};
use crate::sc_tls::direct_accept::direct_accept_tests::TestCa;
use crate::sc_tls::{DirectAcceptConfig, DirectListener, TlsWebSocket};
use bacnet_types::enums::{ErrorClass, ErrorCode};
use tokio::sync::mpsc;

const LOCAL: Vmac = [0x11; 6];
const REMOTE: Vmac = [0x22; 6];
const THIRD: Vmac = [0x33; 6];
const NPDU: &[u8] = &[1, 0, 0x30];
const WAIT: Duration = Duration::from_secs(3);

struct Fixture {
    ca: TestCa,
    direct: DirectShared<TlsWebSocket>,
    conn: Arc<Mutex<ScConnection>>,
    local: DirectListener,
    local_rx: mpsc::Receiver<ReceivedNpdu>,
    remote: DirectListener,
    remote_rx: mpsc::Receiver<ReceivedNpdu>,
    /// The dialled peer's certificate: the holder of the outbound entry.
    remote_tls: crate::sc_tls::ScNodeTlsConfig,
    uri: String,
    /// The connection records the registry feeds (#2852).
    records: Arc<crate::sc::port_records::ScPortRecorder>,
}
fn url(listener: &DirectListener) -> String {
    format!(
        "wss://localhost:{}/.bacnet/sc",
        listener.local_addr().port()
    )
}
impl Fixture {
    async fn new(limit: usize) -> Self {
        let ca = TestCa::generate();
        let records = Arc::new(crate::sc::port_records::ScPortRecorder::new());
        let membership = Arc::new(DirectMembership::recording(records.clone()));
        let tls = ca.node_config(vec!["localhost".into()]);
        let config = |vmac, uuid| {
            DirectAcceptConfig::new("127.0.0.1:0".parse().unwrap(), vmac, uuid, tls.clone())
        };
        let (local, local_rx) = DirectListener::start_shared(
            config(LOCAL, [1; 16]).with_max_established_peers(limit),
            membership.clone(),
        )
        .await
        .unwrap();
        let (remote, remote_rx) = DirectListener::start(config(REMOTE, [2; 16]))
            .await
            .unwrap();
        let uri = url(&remote);
        let direct = DirectShared::new(membership);
        // The built-in verified dial: only its entries have a holder an
        // accepted peer can match (#2954).
        let client_tls = ca.node_config(vec!["node".into()]);
        *direct.dialer.lock().await = Some(DirectDialer::Tls(client_tls));
        let mut conn = ScConnection::new(LOCAL, [1; 16]);
        conn.state = ScConnectionState::Connected;
        Self {
            ca,
            direct,
            conn: Arc::new(Mutex::new(conn)),
            local,
            local_rx,
            remote,
            remote_rx,
            remote_tls: tls,
            uri,
            records,
        }
    }
    async fn send(&self) -> Result<(), ()> {
        self.send_to(&self.uri).await
    }
    /// Send to the remote node at `uri`, as an Address-Resolution-ACK
    /// might have given it.
    async fn send_to(&self, uri: &String) -> Result<(), ()> {
        self.direct
            .try_direct_uris(
                std::slice::from_ref(uri),
                REMOTE,
                NPDU,
                &[],
                &self.conn,
                DirectTiming {
                    connect_timeout_ms: 1000,
                    heartbeat_ms: (30_000, 60_000),
                    disconnect_wait: crate::sc::CLOSE_GRACE,
                },
            )
            .await
            .map_err(|_| ())
    }
    async fn stop(&mut self) {
        self.direct.disable();
        self.local.stop().await;
        self.remote.stop().await;
        tokio::time::timeout(WAIT, async {
            while self.direct.physical.available_permits() != DIRECT_POOL_MAX_ENTRIES * 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
}
/// Connect to `listener` with the certificate in `tls`, claiming `vmac` and
/// `uuid`.
async fn claim(
    listener: &DirectListener,
    tls: crate::sc_tls::ScNodeTlsConfig,
    vmac: Vmac,
    uuid: [u8; 16],
) -> (TlsWebSocket, ScMessage) {
    let ws = TlsWebSocket::connect_direct(&url(listener), tls)
        .await
        .unwrap();
    let mut connection = ScConnection::new(vmac, uuid);
    let mut bytes = BytesMut::new();
    encode_sc_message(&mut bytes, &connection.build_connect_request());
    ws.send(bytes.freeze()).await.unwrap();
    let reply = tokio::time::timeout(WAIT, ws.recv())
        .await
        .unwrap()
        .unwrap();
    (ws, decode_sc_message(&reply).unwrap())
}
async fn receive(rx: &mut mpsc::Receiver<ReceivedNpdu>, vmac: Vmac) {
    let received = tokio::time::timeout(WAIT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(received.source_mac.as_ref(), vmac);
    assert_eq!(received.npdu.as_ref(), NPDU);
}
async fn send_accepted(ws: &TlsWebSocket, vmac: Vmac) {
    let mut conn = ScConnection::new(vmac, [3; 16]);
    let mut bytes = BytesMut::new();
    encode_sc_message(
        &mut bytes,
        &conn.build_direct_encapsulated_npdu(NPDU, &[]).unwrap(),
    );
    ws.send(bytes.freeze()).await.unwrap();
}
fn nak(msg: &ScMessage, class: ErrorClass, code: ErrorCode) {
    assert_eq!(msg.message_id, 1);
    assert_eq!(msg.originating_vmac, None);
    assert_eq!(msg.destination_vmac, None);
    assert!(msg.dest_options.is_empty() && msg.data_options.is_empty());
    let mut expected = vec![ScFunction::ConnectRequest.to_raw(), 1, 0];
    expected.extend_from_slice(&class.to_raw().to_be_bytes());
    expected.extend_from_slice(&code.to_raw().to_be_bytes());
    assert_eq!(msg.payload.as_ref(), expected);
    assert!(matches!(
        decode_sc_bvlc_result(msg).unwrap(),
        ScBvlcResult::Nak { .. }
    ));
}

#[tokio::test]
async fn accepted_replaces_outbound_and_old_pool_cleanup_cannot_erase_successor() {
    let mut f = Fixture::new(1).await;
    f.send().await.unwrap();
    receive(&mut f.remote_rx, LOCAL).await;
    let old = f.direct.pooled_get(&REMOTE, Instant::now()).unwrap();
    let (incoming, accept) = claim(&f.local, f.remote_tls.clone(), REMOTE, [2; 16]).await;
    assert_eq!(accept.function, ScFunction::ConnectAccept);
    assert!(!old.member.is_current());
    assert!(old.send(NPDU).await.is_err());
    old.member.retire(); // Actual generation-specific worker/drop cleanup.
    f.direct.pool.lock().unwrap().prune(Instant::now());
    assert_eq!(f.direct.membership.counts(), (1, 0));
    send_accepted(&incoming, REMOTE).await;
    receive(&mut f.local_rx, REMOTE).await;
    f.direct.disable();
    // Disabling dial-out does not clear accepted ownership or intake.
    send_accepted(&incoming, REMOTE).await;
    receive(&mut f.local_rx, REMOTE).await;
    f.stop().await;
}

#[tokio::test]
async fn accepted_full_and_third_peer_conflict_preserve_outbound() {
    let mut f = Fixture::new(1).await;
    f.send().await.unwrap();
    receive(&mut f.remote_rx, LOCAL).await;
    let other = f.ca.node_config(vec!["client".into()]);
    let (third, _) = claim(&f.local, other.clone(), THIRD, [3; 16]).await;
    let (_incoming, refusal) = claim(&f.local, f.remote_tls.clone(), REMOTE, [2; 16]).await;
    nak(&refusal, ErrorClass::RESOURCES, ErrorCode::OTHER);
    let (_incoming, refusal) = claim(&f.local, other.clone(), REMOTE, [3; 16]).await;
    nak(
        &refusal,
        ErrorClass::COMMUNICATION,
        ErrorCode::NODE_DUPLICATE_VMAC,
    );
    let (_incoming, refusal) = claim(&f.local, other, REMOTE, [4; 16]).await;
    nak(
        &refusal,
        ErrorClass::COMMUNICATION,
        ErrorCode::NODE_DUPLICATE_VMAC,
    );
    f.send().await.unwrap();
    receive(&mut f.remote_rx, LOCAL).await;
    send_accepted(&third, THIRD).await;
    receive(&mut f.local_rx, THIRD).await;
    f.stop().await;
}

#[tokio::test]
async fn accepted_publication_while_outbound_dial_waits_then_outbound_replaces() {
    let mut f = Fixture::new(1).await;
    let (entered, mut entered_rx) = mpsc::channel(1);
    let release = Arc::new(tokio::sync::Notify::new());
    let tls = f.ca.node_config(vec!["node".into()]);
    let gate = release.clone();
    let waits = Arc::new(move || {
        let entered = entered.clone();
        let gate = gate.clone();
        Box::pin(async move {
            entered.send(()).await.unwrap();
            gate.notified().await;
        }) as Pin<Box<dyn Future<Output = ()> + Send>>
    });
    *f.direct.dialer.lock().await = Some(DirectDialer::GatedTls(tls, waits));
    let incoming = {
        let send = f.send();
        tokio::pin!(send);
        tokio::select! { _ = entered_rx.recv() => {}, _ = &mut send => panic!("dial must wait") }
        let (incoming, accept) = claim(&f.local, f.remote_tls.clone(), REMOTE, [2; 16]).await;
        assert_eq!(accept.function, ScFunction::ConnectAccept);
        release.notify_one();
        send.await.unwrap();
        incoming
    };
    receive(&mut f.remote_rx, LOCAL).await;
    let disconnect = tokio::time::timeout(WAIT, incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        decode_sc_message(&disconnect).unwrap().function,
        ScFunction::DisconnectRequest
    );
    assert_eq!(f.direct.membership.counts(), (0, 0));
    assert!(f.direct.pooled_get(&REMOTE, Instant::now()).is_some());
    f.stop().await;
}

/// A dialled peer whose Connect-Accept names the Device UUID of an accepted
/// member that another certificate holds does not replace that member
/// (#2954): the dial is given up in order, and the member keeps its place.
#[tokio::test]
async fn a_dialled_peer_cannot_replace_an_accepted_member_of_another_holder() {
    let mut f = Fixture::new(1).await;
    // The accepted member holds the remote listener's UUID under its own
    // VMAC and certificate, so no route to REMOTE exists and the send dials.
    let member_tls = f.ca.node_config(vec!["member".into()]);
    let (member, accept) = claim(&f.local, member_tls, THIRD, [2; 16]).await;
    assert_eq!(accept.function, ScFunction::ConnectAccept);
    let generation = f.direct.membership.current_generations();
    let before = Instant::now();
    assert!(
        f.send().await.is_err(),
        "the dialled peer is another holder"
    );
    assert_eq!(f.direct.membership.current_generations(), generation);
    // The refusal backs the URI off as a failed handshake does, so the next
    // sends go to the hub without another TLS and Connect exchange.
    let uris = std::slice::from_ref(&f.uri);
    assert!(
        f.direct.eligible_uris(uris, before).await.is_empty(),
        "a refused dial would be redone on the next send"
    );
    let later = before + DIRECT_REDIAL_MAX_BACKOFF + WAIT;
    assert_eq!(f.direct.eligible_uris(uris, later).await, uris);
    let failures = async || f.direct.backoff.lock().await.entries[&f.uri].consecutive_failures;
    assert_eq!(failures().await, 1);
    // The backoff clock is real, so the entry is held open here: the next
    // send is then within the backoff however slow the runner is. A dial
    // would be refused and counted again.
    let hold = Instant::now() + Duration::from_secs(3600);
    f.direct
        .backoff
        .lock()
        .await
        .entries
        .get_mut(&f.uri)
        .unwrap()
        .not_before = hold;
    assert!(f.send().await.is_err());
    assert_eq!(failures().await, 1, "dialled again within the backoff");
    assert!(f.direct.membership.route(&REMOTE).is_none());
    assert!(f.direct.pooled_get(&REMOTE, Instant::now()).is_none());
    send_accepted(&member, THIRD).await;
    receive(&mut f.local_rx, THIRD).await;
    // The remote listener was told goodbye and holds no connection.
    tokio::time::timeout(WAIT, async {
        while f.remote.active_connections() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(f.remote_rx.try_recv().is_err());
    f.stop().await;
}

#[tokio::test]
async fn expiry_eviction_disable_release_membership_and_close_workers() {
    let mut f = Fixture::new(1).await;
    f.send().await.unwrap();
    receive(&mut f.remote_rx, LOCAL).await;
    let old = f.direct.pooled_get(&REMOTE, Instant::now()).unwrap();
    assert!(
        f.direct
            .pooled_get(&REMOTE, Instant::now() + DIRECT_POOL_IDLE_TTL + WAIT)
            .is_none()
    );
    assert!(!old.member.is_current());
    f.send().await.unwrap();
    receive(&mut f.remote_rx, LOCAL).await;
    let current = f.direct.pooled_get(&REMOTE, Instant::now()).unwrap();
    old.member.retire(); // Actual generation-specific worker/drop cleanup.
    f.direct.pool.lock().unwrap().prune(Instant::now());
    assert!(current.member.is_current());
    f.direct.pool.lock().unwrap().evict_oldest();
    assert!(!current.member.is_current());
    f.stop().await;
}

#[tokio::test]
async fn idle_outbound_remote_eof_releases_identity_and_physical_slot() {
    let mut f = Fixture::new(1).await;
    f.send().await.unwrap();
    receive(&mut f.remote_rx, LOCAL).await;
    let old = f.direct.pooled_get(&REMOTE, Instant::now()).unwrap();
    f.remote.stop().await;
    // No pooled_get, expiry, outgoing NPDU or local disable drives cleanup.
    tokio::time::timeout(WAIT, async {
        while old.member.is_current()
            || f.direct.physical.available_permits() != DIRECT_POOL_MAX_ENTRIES * 2
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("remote EOF must autonomously retire idle outbound membership");
    let other = f.ca.node_config(vec!["client".into()]);
    let (replacement, accept) = claim(&f.local, other, REMOTE, [4; 16]).await;
    assert_eq!(accept.function, ScFunction::ConnectAccept);
    old.member.retire(); // Late old owner cleanup still cannot erase the new UUID.
    send_accepted(&replacement, REMOTE).await;
    receive(&mut f.local_rx, REMOTE).await;
    f.stop().await;
}

#[path = "direct_remote_control_tests.rs"]
mod direct_remote_control_tests;

#[path = "direct_records_tls_tests.rs"]
mod direct_records_tls_tests;

#[path = "direct_failed_requests_tls_tests.rs"]
mod direct_failed_requests_tls_tests;

#[path = "direct_outbound_race_tests.rs"]
mod direct_outbound_race_tests;
