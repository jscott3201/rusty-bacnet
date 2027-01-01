use super::deadline_test_support::*;
use super::heartbeat_test_support::clients;
use super::*;
use crate::port_ownership::connect_loopback;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn hub_admission_abort_before_first_poll_reclaims_slot() {
    let tls = TestTls::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let _peer = connect_loopback(listener.local_addr().unwrap()).await;
    let (tcp, address) = listener.accept().await.unwrap();
    let active = Arc::new(AtomicUsize::new(0));
    let admission = super::connection::Admission::new(active.clone(), Duration::from_secs(10));
    assert_eq!(active.load(Ordering::Acquire), 1);
    let task = tokio::spawn(super::connection::serve_connection(
        tcp,
        address,
        tls.acceptor.into(),
        super::context::HubConnectionContext {
            hub: ([0x10; 6], [0x10; 16]),
            clients: clients(),
            admission: Arc::new(super::admission::AdmissionRuntime::default()),
            graceful: super::tasks::Tasks::new().graceful_ctx(),
            timing: super::timing::HubTiming::new(super::ScHubProbePolicy::default()),
        },
        ScHubHandshakeTimeouts::default(),
        admission,
    ));
    // Current-thread runtime: no await occurs between spawn and abort.
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(
        active.load(Ordering::Acquire),
        0,
        "unpolled task stranded its admitted slot"
    );
}

#[tokio::test]
async fn hub_admission_abort_during_tls_reclaims_slot() {
    let tls = TestTls::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let _peer = connect_loopback(listener.local_addr().unwrap()).await;
    let (tcp, address) = listener.accept().await.unwrap();
    let active = Arc::new(AtomicUsize::new(0));
    let admission = super::connection::Admission::new(active.clone(), Duration::from_secs(10));
    let mut operation = Box::pin(super::connection::serve_connection(
        tcp,
        address,
        tls.acceptor.into(),
        super::context::HubConnectionContext {
            hub: ([0x10; 6], [0x10; 16]),
            clients: clients(),
            admission: Arc::new(super::admission::AdmissionRuntime::default()),
            graceful: super::tasks::Tasks::new().graceful_ctx(),
            timing: super::timing::HubTiming::new(super::ScHubProbePolicy::default()),
        },
        ScHubHandshakeTimeouts::default(),
        admission,
    ));
    assert!(futures_util::poll!(&mut operation).is_pending()); // actual TLS wait has started
    assert_eq!(active.load(Ordering::Acquire), 1);
    let task = tokio::spawn(operation);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(active.load(Ordering::Acquire), 0);
}

pub(super) struct CountedHub {
    pub address: SocketAddr,
    pub active: Arc<AtomicUsize>,
    pub clients: Clients,
    pub admission: Arc<super::admission::AdmissionRuntime>,
    pub hub: ScHub,
}

impl CountedHub {
    pub async fn start(tls: &TestTls, timeouts: ScHubHandshakeTimeouts) -> Self {
        Self::start_with_limits(tls, timeouts, ScHubAdmissionLimits::default()).await
    }

    pub async fn start_with_limits(
        tls: &TestTls,
        timeouts: ScHubHandshakeTimeouts,
        limits: ScHubAdmissionLimits,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let active = Arc::new(AtomicUsize::new(0));
        let clients = clients();
        let admission = Arc::new(super::admission::AdmissionRuntime::new(limits, None));
        let mut tasks = super::tasks::Tasks::new();
        tasks.timing = super::heartbeat_test_support::probe_runtime();
        let task = tokio::spawn(super::connection::accept_loop_with_counter(
            super::context::HubListener {
                listener,
                tls_acceptor: tls.acceptor.clone().into(),
                timeouts,
            },
            ([0x10; 6], [0x10; 16]),
            clients.clone(),
            active.clone(),
            tasks.clone(),
            admission.clone(),
        ));
        Self {
            address,
            active: active.clone(),
            clients: clients.clone(),
            admission: admission.clone(),
            hub: ScHub {
                hub_vmac: [0x10; 6],
                hub_uuid: [0x10; 16],
                listener_task: Some(task),
                tasks,
                local_addr: Some(address),
                admission,
                clients,
                active,
                key_exchange: tls.hub_config.key_exchange(),
                authentication: tls.hub_config.authentication_policy(),
            },
        }
    }
}

#[tokio::test]
async fn hub_actual_512_stalled_slots_expire_and_legitimate_mtls_recovers() {
    // Both ends of every stalled connection are open in this process, which
    // exceeds the common 1024 soft limit.
    reserve_descriptors(2 * 512 + 64);
    let tls = TestTls::new();
    let timeouts = ScHubHandshakeTimeouts::new(
        Duration::from_secs(300),
        Duration::from_secs(10),
        Duration::from_secs(5),
    )
    .unwrap();
    let hub = CountedHub::start_with_limits(
        &tls,
        timeouts,
        // Split-capacity accounting: 512 stalled handshakes stay under the
        // 512-handshake bound and the 256 + 512 = 768 total. They all come
        // from loopback, so the per-source cap is lifted to the hub-wide one.
        ScHubAdmissionLimits {
            max_clients: 256,
            max_handshakes: 512,
            max_handshakes_per_source: 512,
        },
    )
    .await;
    let mut stalled = Vec::new();
    for admitted in 1..=512 {
        let mut tcp = connect_loopback(hub.address).await;
        // TCP connect completion is not admission. Observe the production counter.
        until!(|| hub.active.load(Ordering::Acquire) == admitted).await;
        if admitted % 2 == 0 {
            tcp.write_all(&[0x16, 0x03, 0x03, 0, 16, 1]).await.unwrap();
        }
        stalled.push(tcp);
    }
    let mut rejected = connect_loopback(hub.address).await;
    let mut byte = [0; 1];
    assert!(matches!(
        poll_io(rejected.read(&mut byte)).await,
        Ok(0) | Err(_)
    ));
    assert_eq!(hub.active.load(Ordering::Acquire), 512);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(301)).await;
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;
    tokio::time::resume();
    drop(stalled);

    let mut ws = tls.websocket(hub.address).await;
    ws.send(request([0x42; 6], [0x42; 16])).await.unwrap();
    assert!(
        matches!(poll_io(ws.next()).await, Some(Ok(Message::Binary(data))) if data[0..4] == [7, 0, 0x22, 0x33])
    );
    assert!(hub.clients.lock().await.contains_key(&[0x42; 6]));
    assert_eq!(
        hub.active.load(Ordering::Acquire),
        1,
        "established clients must retain their active slot"
    );
    ws.close(None).await.unwrap();
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;
    assert!(hub.clients.lock().await.is_empty());
}

#[tokio::test]
async fn hub_phase_error_upgrade_timeout_and_connect_timeout_release_slots() {
    let tls = TestTls::new();
    let timeouts = ScHubHandshakeTimeouts::new(
        Duration::from_secs(2),
        Duration::from_millis(100),
        Duration::from_secs(5),
    )
    .unwrap();
    let hub = CountedHub::start(&tls, timeouts).await;
    let mut bad_tls = connect_loopback(hub.address).await;
    until!(|| hub.active.load(Ordering::Acquire) == 1).await;
    bad_tls.write_all(b"not a TLS record").await.unwrap();
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;

    let mut bad_http = tls.connect_tls(connect_loopback(hub.address).await).await;
    until!(|| hub.active.load(Ordering::Acquire) == 1).await;
    bad_http.write_all(b"invalid HTTP\r\n\r\n").await.unwrap();
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;

    let _idle_http = tls.connect_tls(connect_loopback(hub.address).await).await;
    until!(|| hub.active.load(Ordering::Acquire) == 1).await;
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;

    let mut ws = tls.websocket(hub.address).await;
    until!(|| hub.active.load(Ordering::Acquire) == 1).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_millis(5002)).await;
    assert!(matches!(
        poll_io(ws.next()).await,
        Some(Ok(Message::Close(_)))
    ));
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;
    assert!(hub.clients.lock().await.is_empty());
    assert_eq!(
        hub.hub.status().await.outcomes,
        ScHubOutcomeCounts {
            // The bad HTTP request is refused (#2888); the bad TLS record
            // and the idle upgrade are not refusals.
            websocket_upgrade_refusals: 1,
            websocket_timeouts: 1,
            connect_timeouts: 1,
            ..ScHubOutcomeCounts::default()
        }
    );
}

/// A peer that sends a bad record and then streams junk is dropped, and its
/// admission slot comes back (#950). Whether the byte cap or the linger ends
/// the drain isn't observable here; tls_reject's unit tests prove the cap.
#[tokio::test]
async fn hub_tls_rejection_of_a_writing_peer_drops_it_and_releases_the_slot() {
    let tls = TestTls::new();
    let hub = CountedHub::start(&tls, ScHubHandshakeTimeouts::default()).await;
    let mut peer = connect_loopback(hub.address).await;
    until!(|| hub.active.load(Ordering::Acquire) == 1).await;
    let writer = tokio::spawn(async move {
        peer.write_all(b"not a TLS record").await.unwrap();
        let junk = [0x17u8; 4096];
        while peer.write_all(&junk).await.is_ok() {}
    });
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;
    // The hub dropped the socket, so the writer's sends start failing.
    tokio::time::timeout(Duration::from_secs(5), writer)
        .await
        .unwrap()
        .unwrap();
    assert!(hub.clients.lock().await.is_empty());
}
