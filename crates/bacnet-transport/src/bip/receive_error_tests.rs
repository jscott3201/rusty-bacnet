//! Failed reads in a receive loop with several sockets (#3161): each has its
//! own run of errors, a broadcast listener closes alone, and one socket's
//! errors hold back no other's datagrams. A transport with one socket is in
//! udp_receive_errors_link_tests.rs.

use std::io;

use bacnet_test_support::spin_until;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::ingress::Listeners;
use super::multicast::GroupSwap;
use super::receive_counters::ReceiveDrops;
use super::socket::BoundSockets;
use super::*;
use crate::log_capture::LogCapture;
use crate::udp_metadata::read_script::{ReadScript, numbers};
use crate::udp_receive_errors::{LONGEST_RUN, PAUSE};

/// Reads that fail with `number` without end. A receive loop that lets no
/// other task run meanwhile panics (`MOST_READS`).
fn endless(number: i32) -> impl Iterator<Item = Option<i32>> + Send + 'static {
    std::iter::repeat(Some(number))
}

/// A socket on loopback, and its address.
fn bound_socket() -> (socket2::Socket, SocketAddrV4) {
    let socket = socket::udp_socket(socket::SocketRole::ClaimedWildcard).unwrap();
    let any = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
    socket.bind(&any.into()).unwrap();
    let at = socket.local_addr().unwrap().as_socket_ipv4().unwrap();
    (socket, at)
}

/// A running receive loop.
struct Running {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    primary: Arc<socket::BipSocket>,
    drops: Arc<ReceiveDrops>,
    rx: mpsc::Receiver<ReceivedNpdu>,
    task: JoinHandle<()>,
}

/// Run the receive loop over `bound`, whose primary is at `own`.
fn run_loop(bound: BoundSockets, own: SocketAddrV4, swap: Option<Arc<GroupSwap>>) -> Running {
    let listeners = Listeners::open(bound, None, &crate::tap::FrameTap::new()).unwrap();
    let primary = Arc::clone(listeners.primary());
    let (npdu_tx, rx) = mpsc::channel(64);
    let broadcast = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 255), own.port());
    let ctx = RecvContext::for_test(Arc::clone(&primary), npdu_tx, own, broadcast, None);
    let local = IngressAddresses {
        unicast_ips: vec![*own.ip()],
        wildcard_bind: false,
        listener_interface: None,
        interface_mismatch_seen: Default::default(),
    };
    Running {
        primary,
        drops: Arc::clone(&ctx.drops),
        rx,
        task: tokio::spawn(receive_loop(listeners, local, ctx, swap)),
    }
}

/// The primary alone.
fn alone(primary: socket2::Socket) -> BoundSockets {
    BoundSockets {
        primary,
        listeners: Vec::new(),
        group: None,
    }
}

/// One socket of the loop: where it receives, and its script.
struct Socket {
    at: SocketAddrV4,
    script: Arc<ReadScript>,
}

/// A running receive loop over a primary, one broadcast listener and a group
/// listener, all on loopback. What the listeners get is no broadcast, so the
/// node counts it under `listener_mismatch` and hands nothing up.
struct Node {
    primary: Socket,
    listener: Socket,
    group: Socket,
    drops: Arc<ReceiveDrops>,
    rx: mpsc::Receiver<ReceivedNpdu>,
    task: JoinHandle<()>,
    peer: std::net::UdpSocket,
}

impl Node {
    async fn new() -> Self {
        let ((primary, primary_at), (listener, listener_at), (group, group_at)) =
            (bound_socket(), bound_socket(), bound_socket());
        let bound = BoundSockets {
            primary,
            listeners: vec![listener],
            group: Some(group),
        };
        let running = run_loop(bound, primary_at, None);
        let [listener, group, primary] = &ReadScript::opened()[..] else {
            panic!("three sockets, in the order Listeners::open opens them");
        };
        let of = |at, script: &Arc<ReadScript>| Socket {
            at,
            script: Arc::clone(script),
        };
        Self {
            primary: of(primary_at, primary),
            listener: of(listener_at, listener),
            group: of(group_at, group),
            drops: running.drops,
            rx: running.rx,
            task: running.task,
            peer: peer(),
        }
    }

    /// Send `to` an Original-Unicast-NPDU whose NPDU ends in `number`.
    fn send(&self, to: &Socket, number: u8) {
        let frame = raw_frame(BvlcFunction::ORIGINAL_UNICAST_NPDU, &npdu(number));
        self.peer.send_to(&frame, to.at).unwrap();
    }

    /// The primary hands up the NPDU numbered `number` with the clock held.
    async fn receives(&mut self, number: u8) {
        let received = bacnet_test_support::poll_io(self.rx.recv()).await;
        assert_eq!(received.unwrap().npdu.as_ref(), npdu(number));
    }

    /// The listeners have taken `count` datagrams, with the clock held.
    async fn listeners_took(&self, count: u64) {
        spin_until("the listeners' datagrams", async || {
            self.drops.snapshot().listener_mismatch == count
        })
        .await;
    }

    /// End the loop, which must not have ended by itself.
    async fn stop(self) {
        self.task.abort();
        assert!(self.task.await.unwrap_err().is_cancelled());
    }
}

fn peer() -> std::net::UdpSocket {
    std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap()
}

fn npdu(number: u8) -> [u8; 6] {
    [0x01, 0x00, 0x10, 0x08, 0x19, number]
}

/// A listener follows the rule the primary does: an error about one datagram
/// is read past at once, a passing one after a pause.
#[tokio::test(start_paused = true)]
async fn a_listener_reads_on_after_each_survivable_error() {
    let node = Node::new().await;
    let mut taken = 0;
    for socket in [&node.listener, &node.group] {
        for (numbers, pause) in [
            (numbers::ONE_DATAGRAM_ALL, Duration::ZERO),
            (numbers::PASSING_ALL, PAUSE),
        ] {
            for number in numbers {
                socket.script.set([Some(*number)]);
                node.send(socket, 0);
                taken += 1;
                bacnet_test_support::wait_until("the datagram", async || {
                    node.drops.snapshot().listener_mismatch == taken
                })
                .await;
                let reads = socket.script.reads();
                assert_eq!(reads[1] - reads[0], pause, "{number}");
            }
        }
    }
    assert_eq!(node.drops.snapshot().receive_errors, taken);
    node.stop().await;
}

/// A listener whose errors never pass closes alone after ten seconds, and
/// one whose socket is unusable at once. Until then and after, the other
/// sockets are read as they were, with no pause of their own.
#[tokio::test(start_paused = true)]
async fn a_listener_that_fails_for_good_closes_alone() {
    for (number, lasts, reads) in [
        (numbers::PASSING, LONGEST_RUN, 101),
        (numbers::UNUSABLE, Duration::ZERO, 1),
    ] {
        let (log, _guard) = LogCapture::start();
        let mut node = Node::new().await;
        node.listener.script.set(endless(number));
        node.send(&node.listener, 0);
        spin_until("the first error", async || {
            node.drops.snapshot().receive_errors > 0
        })
        .await;
        let failed_at = Instant::now();
        for turn in 0..12 {
            node.send(&node.primary, turn);
            node.receives(turn).await;
            node.send(&node.group, turn);
            node.listeners_took(u64::from(turn) + 1).await;
            assert_eq!(failed_at.elapsed(), Duration::from_secs(1) * turn.into());
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let closed = log.matching("B/IP broadcast listener failed; closing it");
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].at - failed_at, lasts);
        let error = io::Error::from_raw_os_error(number).to_string();
        assert_eq!(closed[0].fields["error"], error);
        // No datagram of another socket had it read during a pause.
        assert_eq!(node.listener.script.reads().len(), reads);
        assert_eq!(node.drops.snapshot().receive_errors, reads as u64);
        node.stop().await;
    }
}

/// A passing error before every datagram of a listener, for longer than a
/// run may last, never closes it: each datagram ends the run.
#[tokio::test(start_paused = true)]
async fn a_listener_with_datagrams_between_its_errors_stays_open() {
    let node = Node::new().await;
    let failing = [Some(numbers::PASSING), None];
    node.listener.script.set(failing.into_iter().cycle());
    let before = Instant::now();
    let mut taken = 0;
    while before.elapsed() < LONGEST_RUN * 2 {
        node.send(&node.listener, 0);
        taken += 1;
        bacnet_test_support::wait_until("the datagram", async || {
            node.drops.snapshot().listener_mismatch == taken
        })
        .await;
    }
    node.stop().await;
}

/// The primary and each listener have warnings of their own.
#[tokio::test(start_paused = true)]
async fn a_listeners_warning_holds_back_no_other_sockets() {
    let (log, _guard) = LogCapture::start();
    let drops = ReceiveDrops::default();
    let error = io::Error::from_raw_os_error(numbers::PASSING);
    for source in [Some(0), Some(1), Some(2), None] {
        for _ in 0..2 {
            super::ingress::receive_failed(source, &error, &mut Default::default(), &drops);
        }
    }
    let warned = log.matching("UDP receive error; reading on");
    let warned = warned.iter().filter(|e| e.level == tracing::Level::WARN);
    let sockets: Vec<_> = warned.map(|e| e.fields["socket"].as_str()).collect();
    let listener = "B/IP broadcast listener";
    assert_eq!(sockets, [listener, listener, listener, "B/IP"]);
}

/// The primary's pause holds up no listener, and its end is the whole
/// receive side's, whatever the listeners still get.
#[tokio::test(start_paused = true)]
async fn the_primary_ends_the_receive_side_whatever_the_listeners_get() {
    let mut node = Node::new().await;
    node.primary.script.set(endless(numbers::PASSING));
    node.send(&node.primary, 0);
    spin_until("the first error", async || {
        node.drops.snapshot().receive_errors > 0
    })
    .await;
    let failed_at = Instant::now();
    for turn in 0..10u8 {
        node.send(&node.listener, turn);
        node.listeners_took(u64::from(turn) + 1).await;
        assert_eq!(failed_at.elapsed(), Duration::from_secs(1) * turn.into());
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert!(node.rx.recv().await.is_none(), "the queue closes");
    assert_eq!(failed_at.elapsed(), LONGEST_RUN);
    node.task.await.unwrap();
}

/// Errors about one datagram without end on one socket hold back no datagram
/// another socket got, whichever was read first, and the loop still lets the
/// runtime's other tasks run.
#[tokio::test(start_paused = true)]
async fn a_flood_on_one_socket_holds_back_no_other_sockets_datagram() {
    let mut node = Node::new().await;
    node.listener.script.set(endless(numbers::ONE_DATAGRAM));
    node.send(&node.listener, 0);
    for number in 0..100 {
        node.send(&node.primary, number);
        node.receives(number).await;
    }
    node.listener.script.set([]);
    node.listeners_took(1).await;

    node.primary.script.set(endless(numbers::ONE_DATAGRAM));
    node.send(&node.primary, 0);
    for turn in 0..100 {
        node.send(&node.listener, turn);
        node.listeners_took(u64::from(turn) + 2).await;
    }
    node.stop().await;
}

/// Every socket always has something: after the first datagram, each round
/// begins with another socket's error held, so no round waits. The loop lets
/// the runtime's other tasks run all the same, and a stop end it.
#[tokio::test(start_paused = true)]
async fn a_flood_on_every_socket_lets_the_runtime_go() {
    let node = Node::new().await;
    for socket in [&node.listener, &node.group, &node.primary] {
        socket
            .script
            .set(std::iter::once(None).chain(endless(numbers::ONE_DATAGRAM)));
        node.send(socket, 0);
    }
    spin_until("the flood to begin", async || {
        node.drops.snapshot().receive_errors > 1_000
    })
    .await;
    node.stop().await;
}

/// A transport that can change its group waits on that hand-over beside its
/// one socket, which follows the rule all the same.
#[tokio::test(start_paused = true)]
async fn a_lone_socket_beside_a_group_hand_over_follows_the_rule() {
    let (primary, at) = bound_socket();
    let mut running = run_loop(alone(primary), at, Some(Arc::default()));
    let [script] = &ReadScript::opened()[..] else {
        panic!("one socket");
    };
    script.set(endless(numbers::PASSING));
    peer().send_to(&[0], at).unwrap();
    assert!(running.rx.recv().await.is_none(), "the queue closes");
    let reads = script.reads();
    assert_eq!(*reads.last().unwrap() - reads[0], LONGEST_RUN);
    assert_eq!(reads.len(), 101);
    running.task.await.unwrap();
}

/// A report the Linux kernel itself makes: with `IP_RECVERR` set, which the
/// transport doesn't do, a send to a closed port comes back as
/// `ECONNREFUSED` from the next read. It costs one read, and the datagram
/// behind it is handed up.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_port_unreachable_from_the_kernel_is_read_past() {
    use nix::sys::socket::{setsockopt, sockopt};
    let (socket, at) = bound_socket();
    setsockopt(&socket, sockopt::Ipv4RecvErr, &true).unwrap();
    let mut running = run_loop(alone(socket), at, None);
    let (gone, closed) = bound_socket();
    drop(gone);
    let peer = peer();
    for number in 1..=5 {
        running.primary.send_to(&[0], closed).await.unwrap();
        let frame = raw_frame(BvlcFunction::ORIGINAL_UNICAST_NPDU, &npdu(number));
        peer.send_to(&frame, at).unwrap();
        let received = bacnet_test_support::bounded(running.rx.recv())
            .await
            .unwrap();
        assert_eq!(received.npdu.as_ref(), npdu(number));
        let errors = running.drops.snapshot().receive_errors;
        assert_eq!(errors, u64::from(number));
    }
    running.task.abort();
}
