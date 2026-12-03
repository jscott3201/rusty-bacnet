//! Real loopback UDP; only the optional producer/stop gates replace scheduling.
use bacnet_objects::{
    analog::AnalogInputObject,
    database::ObjectDatabase,
    network_port::{BipPortConfig, NetworkPortObject},
};
use bacnet_server::server::{BACnetServer, ServerConfig};
use bacnet_transport::{
    any::AnyTransport,
    bip::BipTransport,
    bvll::decode_bip_mac,
    port::TransportPort,
    test_transport::{SendMode, TestTransport},
};
use bacnet_types::enums::EngineeringUnits;
use std::{
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};
use tokio::{net::UdpSocket, sync::Semaphore};

pub const BROADCAST: Ipv4Addr = Ipv4Addr::new(127, 255, 255, 255);
pub const QUERY: &[u8] = &[1, 0x80, 0x12];
pub async fn bounded<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), f)
        .await
        .expect("B/IP Number fixture made no progress")
}
pub async fn udp() -> UdpSocket {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    socket.set_broadcast(true).unwrap();
    socket
}
pub fn frame(function: u8, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x81, function];
    bytes.extend_from_slice(&((4 + payload.len()) as u16).to_be_bytes());
    bytes.extend_from_slice(payload);
    bytes
}
pub fn number(value: u16, flag: u8) -> Vec<u8> {
    vec![1, 0x80, 0x13, (value >> 8) as u8, value as u8, flag]
}
pub fn forwarded(origin: SocketAddrV4, npdu: &[u8]) -> Vec<u8> {
    let mut payload = origin.ip().octets().to_vec();
    payload.extend_from_slice(&origin.port().to_be_bytes());
    payload.extend_from_slice(npdu);
    frame(4, &payload)
}
pub fn address(socket: &UdpSocket) -> SocketAddrV4 {
    let SocketAddr::V4(a) = socket.local_addr().unwrap() else {
        panic!("IPv4 socket")
    };
    a
}
pub async fn send(socket: &UdpSocket, target: SocketAddrV4, bytes: &[u8]) {
    assert!(target.ip().is_loopback());
    assert_eq!(
        bounded(socket.send_to(bytes, target)).await.unwrap(),
        bytes.len()
    );
}
pub async fn receive(socket: &UdpSocket) -> (Vec<u8>, SocketAddrV4) {
    let mut bytes = [0; 2048];
    let (n, source) = bounded(socket.recv_from(&mut bytes)).await.unwrap();
    let SocketAddr::V4(source) = source else {
        panic!("IPv4 source")
    };
    assert!(source.ip().is_loopback());
    let bytes = bytes[..n].to_vec();
    assert!(bytes.len() >= 4);
    assert_eq!(bytes[0], 0x81);
    assert_eq!(
        u16::from_be_bytes([bytes[2], bytes[3]]) as usize,
        bytes.len()
    );
    (bytes, source)
}
pub async fn expect_number(socket: &UdpSocket, source: SocketAddrV4, function: u8, value: u16) {
    bounded(async {
        loop {
            let (bytes, from) = receive(socket).await;
            // BBMD input broadcasts and ordinary fanout are not its own reply,
            // nor is the router check a client makes before it takes a
            // number (Who-Is-Router-To-Network, #2826).
            if from != source || bytes[1] == 4 || bytes[4..].starts_with(&[1, 0x80, 0x00]) {
                continue;
            }
            assert_eq!(
                bytes,
                frame(function, &number(value, 0)),
                "exact local learned Number frame"
            );
            break;
        }
    })
    .await;
}
/// The next frame of the node's own that `socket` sees is `npdu` under BVLC
/// `function`.
pub async fn expect_control(socket: &UdpSocket, source: SocketAddrV4, function: u8, npdu: &[u8]) {
    bounded(async {
        loop {
            let (bytes, from) = receive(socket).await;
            // BBMD input broadcasts and ordinary fanout are not its own.
            if from != source || bytes[1] == 4 {
                continue;
            }
            assert_eq!(bytes, frame(function, npdu), "exact local Number control");
            break;
        }
    })
    .await;
}
/// Teach the server the number `value` the way a router does (#2839).
/// `announce` sends its Network-Number-Is to the server. The first, which
/// nobody asked for, only has the server ask; the second answers that
/// question in its window; and when the window has closed the server asks
/// which router routes to `value`. None answers, so the server offers the
/// number to its store once that check is over, and a question sent to it
/// now waits behind the check. `observer` sees the server's own
/// broadcasts, which go out under BVLC `function`.
pub async fn teach(
    observer: &UdpSocket,
    node: SocketAddrV4,
    function: u8,
    value: u16,
    announce: impl AsyncFn(),
) {
    announce().await;
    expect_control(observer, node, function, QUERY).await;
    announce().await;
    let router_query = [1, 0x80, 0x00, (value >> 8) as u8, value as u8];
    expect_control(observer, node, function, &router_query).await;
}
pub async fn fence(socket: &UdpSocket, target: SocketAddrV4) {
    // A management response observes the same UDP receive loop after prior
    // datagrams on this local path. It is not Number-worker completion; a later
    // exact Number response remains the state and control-FIFO oracle.
    send(socket, target, &frame(2, &[])).await;
    bounded(async {
        loop {
            let (bytes, source) = receive(socket).await;
            assert_eq!(source, target);
            if bytes[1] == 4 {
                continue;
            } // BBMD fanout to this BDT/FDT peer
            assert!(
                bytes[1] == 3 || bytes == frame(0, &[0, 0x20]),
                "Read-BDT response"
            );
            break;
        }
    })
    .await;
}

pub struct Gates {
    pub entered: Semaphore,
    pub dropped: Semaphore,
    pub stop_entered: Semaphore,
    pub stop_release: Semaphore,
}
impl Gates {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            entered: Semaphore::new(0),
            dropped: Semaphore::new(0),
            stop_entered: Semaphore::new(0),
            stop_release: Semaphore::new(0),
        })
    }
}
struct Signal<'a>(&'a Semaphore);
impl Drop for Signal<'_> {
    fn drop(&mut self) {
        self.0.add_permits(1);
    }
}
/// `inner` behind a test transport whose stop and local Number control
/// broadcast `gates` can hold: a held stop tells `stop_entered` and waits for
/// `stop_release`; a Number broadcast tells `entered` and never finishes,
/// signalling `dropped` when it is dropped.
pub fn observed_bip(inner: AnyTransport, gates: Option<Arc<Gates>>) -> TestTransport {
    let stop_gates = gates.clone();
    TestTransport::builder()
        .inner(inner)
        .unicast(SendMode::Forward)
        .broadcast(SendMode::Forward)
        .before_stop(move || {
            let gates = stop_gates.clone();
            async move {
                if let Some(gates) = &gates {
                    gates.stop_entered.add_permits(1);
                    gates.stop_release.acquire().await.unwrap().forget();
                }
                Ok(())
            }
        })
        .on_send(move |frame| {
            let gates = gates.clone();
            async move {
                if let Some(gates) = &gates
                    && frame.broadcast
                    && frame.npdu.starts_with(&[1, 0x80, 0x13])
                {
                    let _drop = Signal(&gates.dropped);
                    gates.entered.add_permits(1);
                    std::future::pending::<()>().await;
                }
                Ok(())
            }
        })
        .build()
}
pub type Server = BACnetServer<TestTransport>;
/// Starts the server and returns its start error as the I/O error
/// `rerun_on_lost_port` judges: a start on an [`observer`] port can lose it to
/// another process after the observer's bind (#2425). A start on port 0
/// cannot, so its callers unwrap.
pub async fn start(
    transport: BipTransport,
    gates: Option<Arc<Gates>>,
) -> std::io::Result<(Server, SocketAddrV4)> {
    let inner = AnyTransport::Bip(Box::new(transport));
    // A BBMD or foreign device, and the server registers no Network Port.
    assert_ne!(
        inner.bip_port().unwrap().mode.ip_mode(),
        bacnet_types::enums::IPMode::NORMAL
    );
    let mut db = ObjectDatabase::new();
    db.add(Box::new(
        NetworkPortObject::new_bip(
            9,
            "unrelated configured BIP",
            BipPortConfig {
                network_number: 999,
                ..Default::default()
            },
        )
        .unwrap(),
    ))
    .unwrap();
    let mut analog =
        AnalogInputObject::new(1, "Number progress", EngineeringUnits::SQUARE_METERS).unwrap();
    analog.set_present_value(42.0);
    db.add(Box::new(analog)).unwrap();
    // On the wall clock: the server's Number worker, which takes its waits
    // as the server starts on this thread, listens briefly and holds off
    // next to nothing between the questions that announcements call for.
    bacnet_network::network_number::waits_for_tests(Some(
        bacnet_network::network_number::NumberWaits {
            window: Duration::from_millis(400),
            check: Duration::from_millis(100),
            hold_min: Duration::from_millis(1),
            hold_max: Duration::from_millis(1),
        },
    ));
    let server = bounded(BACnetServer::start(
        ServerConfig::default(),
        db,
        observed_bip(inner, gates),
    ))
    .await
    .map_err(crate::port_retry::bind_error)?;
    let (ip, port) = decode_bip_mac(server.local_mac()).unwrap();
    Ok((server, SocketAddrV4::new(Ipv4Addr::from(ip), port)))
}
/// A broadcast observer bound before the node under test, which then starts on
/// the returned port, sharing it (`share_wildcard_port`, #2366): only a
/// requested B/IP port shared on request sets SO_REUSEADDR (#892), and both
/// sockets need it to share the port.
#[cfg(target_os = "linux")]
pub fn observer() -> (UdpSocket, u16) {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )
    .unwrap();
    socket.set_reuse_address(true).unwrap();
    socket.set_nonblocking(true).unwrap();
    socket
        .bind(&SocketAddrV4::new(BROADCAST, 0).into())
        .unwrap();
    let socket = UdpSocket::from_std(socket.into()).unwrap();
    let port = socket.local_addr().unwrap().port();
    (socket, port)
}
/// Stops `server`, and rebinds its port to show it released its wildcard
/// socket. Run under `rerun_on_lost_port`: another process can take the
/// freed port first (#1419).
pub async fn stopped(mut server: Server, local: SocketAddrV4) -> std::io::Result<()> {
    bounded(server.stop()).await.unwrap();
    drop(server);
    std::net::UdpSocket::bind(local).map(drop)
}
