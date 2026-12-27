//! A running B/IP and a running B/IPv6 transport whose one socket fails
//! (#3161): each test runs the same on both, on loopback, with the failed
//! reads scripted in front of the real socket (udp_read_script.rs) except
//! where it says so. bip/receive_error_tests.rs has the broadcast listeners.
//!
//! On a paused clock, which moves only where the transport waits on a timer.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;

use bacnet_test_support::{bounded, spin_until};
use tokio::sync::mpsc;
use tracing::Level;

use super::*;
use crate::bip::BipTransport;
use crate::log_capture::LogCapture;
use crate::port::{ReceivedNpdu, TransportPort};
use crate::udp_metadata::read_script::{MOST_READS, ReadScript, numbers};

/// A started transport, and a peer on its link.
struct Link<T> {
    transport: T,
    rx: mpsc::Receiver<ReceivedNpdu>,
    script: Arc<ReadScript>,
    /// Where the transport receives.
    at: SocketAddr,
    peer: Peer,
    port: fn(&T) -> u16,
    receive_errors: fn(&T) -> u64,
}

/// A plain socket that speaks for another node.
struct Peer {
    socket: UdpSocket,
    /// What comes before the NPDU in an Original-Unicast-NPDU from this peer,
    /// with a zero Length.
    header: Vec<u8>,
    /// The MAC the transport knows this peer by.
    mac: Vec<u8>,
}

impl Peer {
    /// Send the transport at `at` the NPDU numbered `number`.
    fn send(&self, at: SocketAddr, number: u16) {
        let mut frame = self.header.clone();
        frame.extend(npdu(number));
        let length = u16::try_from(frame.len()).unwrap();
        frame[2..4].copy_from_slice(&length.to_be_bytes());
        self.socket.send_to(&frame, at).unwrap();
    }
}

/// An unconfirmed request whose last octets are `number`.
fn npdu(number: u16) -> Vec<u8> {
    let [high, low] = number.to_be_bytes();
    vec![0x01, 0x00, 0x10, 0x08, 0x1A, high, low]
}

/// The one script of the transport just started.
fn only_script() -> Arc<ReadScript> {
    let mut scripts = ReadScript::opened();
    assert_eq!(scripts.len(), 1, "one socket");
    scripts.remove(0)
}

fn bip_peer() -> Peer {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = socket.local_addr().unwrap().port();
    Peer {
        socket,
        header: vec![0x81, 0x0A, 0, 0],
        mac: crate::bvll::encode_bip_mac([127, 0, 0, 1], port).to_vec(),
    }
}

async fn bip() -> Link<BipTransport> {
    let mut transport = BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST);
    let rx = transport.start().await.unwrap();
    let port = |transport: &BipTransport| {
        let mac = transport.local_mac();
        u16::from_be_bytes([mac[4], mac[5]])
    };
    Link {
        at: (Ipv4Addr::LOCALHOST, port(&transport)).into(),
        transport,
        rx,
        script: only_script(),
        peer: bip_peer(),
        port,
        receive_errors: |transport| transport.receive_counters().receive_errors,
    }
}

#[cfg(feature = "ipv6")]
fn bip6_peer(vmac: [u8; 3]) -> Peer {
    let socket = UdpSocket::bind((std::net::Ipv6Addr::LOCALHOST, 0)).unwrap();
    let mut header = vec![0x82, 0x01, 0, 0];
    header.extend(vmac);
    header.extend([0x00, 0x06, 0x50]);
    Peer {
        socket,
        header,
        mac: vmac.to_vec(),
    }
}

#[cfg(feature = "ipv6")]
async fn bip6() -> Link<crate::bip6::Bip6Transport> {
    use crate::bip6::Bip6Transport;
    use std::net::Ipv6Addr;
    let mut transport = Bip6Transport::new(Ipv6Addr::LOCALHOST, 0, Some(0x0650));
    let rx = transport.start().await.unwrap();
    let port = |transport: &Bip6Transport| transport.local_address().unwrap().port();
    Link {
        at: (Ipv6Addr::LOCALHOST, port(&transport)).into(),
        transport,
        rx,
        script: only_script(),
        peer: bip6_peer([0x00, 0x06, 0x51]),
        port,
        receive_errors: |transport| transport.receive_counters().receive_errors,
    }
}

impl<T: TransportPort> Link<T> {
    fn send(&self, number: u16) {
        self.peer.send(self.at, number);
    }

    /// The next NPDU handed up is the one numbered `number`.
    async fn receives(&mut self, number: u16) {
        let received = self.rx.recv().await.expect("the receive side runs");
        assert_eq!(received.npdu.as_ref(), npdu(number));
    }

    fn receive_errors(&self) -> u64 {
        (self.receive_errors)(&self.transport)
    }

    /// The receive side has ended though nobody stopped the transport, which
    /// a client over it reports as a failed link (#3160).
    async fn has_ended(&mut self) {
        assert!(self.rx.recv().await.is_none(), "an NPDU was handed up");
        assert!(!self.transport.closed_on_purpose());
    }
}

/// Run a test on both transports.
macro_rules! on_both {
    ($($(#[$attribute:meta])* $name:ident;)*) => {
        mod bip_socket {
            $($(#[$attribute])* #[tokio::test(start_paused = true)] async fn $name() {
                super::$name(super::bip().await).await;
            })*
        }
        #[cfg(feature = "ipv6")]
        mod bip6_socket {
            $($(#[$attribute])* #[tokio::test(start_paused = true)] async fn $name() {
                super::$name(super::bip6().await).await;
            })*
        }
    };
}

on_both! {
    each_survivable_error_is_counted_and_the_next_datagram_read;
    an_interrupted_read_is_read_again_and_not_counted;
    errors_about_one_datagram_lose_no_datagram_and_never_pause;
    a_flood_of_errors_about_one_datagram_lets_the_runtime_go;
    a_run_of_passing_errors_ends_the_receive_side_after_ten_seconds;
    passing_errors_with_datagrams_between_never_end_the_receive_side;
    an_unusable_socket_ends_the_receive_side_at_once;
    a_pause_holds_up_neither_a_send_nor_a_stop;
}

/// Each error that reading goes on after, once: it is counted, and the
/// datagram behind it is handed up, at once or after one pause.
async fn each_survivable_error_is_counted_and_the_next_datagram_read<T: TransportPort>(
    mut link: Link<T>,
) {
    let at_once = numbers::ONE_DATAGRAM_ALL
        .iter()
        .map(|n| (*n, Duration::ZERO));
    let paused = numbers::PASSING_ALL.iter().map(|n| (*n, PAUSE));
    for (index, (number, pause)) in (0u16..).zip(at_once.chain(paused)) {
        link.script.set([Some(number)]);
        link.send(index);
        link.receives(index).await;
        assert_eq!(link.receive_errors(), u64::from(index) + 1, "{number}");
        let reads = link.script.reads();
        assert_eq!(reads[1] - reads[0], pause, "{number}");
    }
    link.transport.stop().await.unwrap();
}

/// #3166, on Unix: the number a signal's interruption has.
async fn an_interrupted_read_is_read_again_and_not_counted<T: TransportPort>(mut link: Link<T>) {
    #[cfg(unix)]
    link.script.set([Some(libc::EINTR); 3]);
    link.send(1);
    link.receives(1).await;
    assert_eq!(link.receive_errors(), 0);
    link.transport.stop().await.unwrap();
}

/// An error about one datagram before every datagram, and a few in a row:
/// every datagram is handed up, in order, and the reads never wait.
async fn errors_about_one_datagram_lose_no_datagram_and_never_pause<T: TransportPort>(
    mut link: Link<T>,
) {
    const ROUNDS: u16 = 20;
    const EACH: u16 = 32;
    let reported = Some(numbers::ONE_DATAGRAM);
    link.script.set(
        [reported, None, reported, reported, None]
            .into_iter()
            .cycle(),
    );
    for round in 0..ROUNDS {
        // Few enough at a time for any socket's receive buffer.
        for number in 0..EACH {
            link.send(round * EACH + number);
        }
        for number in 0..EACH {
            link.receives(round * EACH + number).await;
        }
    }
    let reads = link.script.reads();
    assert_eq!(reads.first(), reads.last(), "no read waited on the clock");
    assert!(link.receive_errors() >= u64::from(ROUNDS * EACH));
    link.transport.stop().await.unwrap();
}

/// Errors about one datagram without end, which another station could cause:
/// the receive loop still lets the runtime's other tasks run, and a stop end
/// it.
async fn a_flood_of_errors_about_one_datagram_lets_the_runtime_go<T: TransportPort>(link: Link<T>) {
    link.script
        .set(std::iter::repeat(Some(numbers::ONE_DATAGRAM)));
    link.send(1);
    spin_until("the flood to begin", async || link.receive_errors() > 0).await;
    let before = Instant::now();
    link.transport.stop().await.unwrap();
    assert_eq!(before.elapsed(), Duration::ZERO);
    let reads = link.script.reads().len();
    assert!(reads < MOST_READS, "the loop let no other task run");
    assert!(link.transport.closed_on_purpose());
}

/// A shortage that never passes: the receive side ends with the last error
/// after ten seconds, reported as a link that failed (#3160).
async fn a_run_of_passing_errors_ends_the_receive_side_after_ten_seconds<T: TransportPort>(
    mut link: Link<T>,
) {
    let (log, _guard) = LogCapture::start();
    let last = *numbers::PASSING_ALL.last().unwrap();
    // The hundred errors before the one at ten seconds are another.
    let run = std::iter::repeat_n(Some(numbers::PASSING), 100);
    link.script.set(run.chain(std::iter::repeat(Some(last))));
    link.send(1);
    link.has_ended().await;
    let reads = link.script.reads();
    assert_eq!(*reads.last().unwrap() - reads[0], LONGEST_RUN);
    assert_eq!(link.receive_errors(), reads.len() as u64);
    ended_with(&log, last);
    link.transport.stop().await.unwrap();
}

/// A passing error before every datagram, for longer than a run may last:
/// each costs its pause and no more, for each datagram ends the run.
async fn passing_errors_with_datagrams_between_never_end_the_receive_side<T: TransportPort>(
    mut link: Link<T>,
) {
    let failing = [Some(numbers::PASSING), None];
    link.script.set(failing.into_iter().cycle());
    let before = Instant::now();
    let mut number = 0;
    while before.elapsed() < LONGEST_RUN * 2 {
        link.send(number);
        link.receives(number).await;
        number += 1;
    }
    assert!(link.receive_errors() >= 199, "{}", link.receive_errors());
    link.transport.stop().await.unwrap();
}

/// The one warning that the transport stops receiving names `number`.
#[track_caller]
fn ended_with(log: &LogCapture, number: i32) {
    let ended = ["B/IP socket failed", "B/IPv6 socket failed"].map(|text| log.matching(text));
    let [ended] = &ended.concat()[..] else {
        panic!("not one end: {ended:?}");
    };
    assert_eq!(ended.level, Level::WARN);
    let error = io::Error::from_raw_os_error(number).to_string();
    assert_eq!(ended.fields["error"], error);
}

/// Each error of an unusable socket ends the receive side with no second
/// read.
async fn an_unusable_socket_ends_the_receive_side_at_once<T: TransportPort>(mut link: Link<T>) {
    for (index, number) in (1..).zip(numbers::UNUSABLE_ALL) {
        let (log, guard) = LogCapture::start();
        link.script.set([Some(*number)]);
        link.send(1);
        link.has_ended().await;
        assert_eq!(link.script.reads().len(), 1, "{number}");
        assert_eq!(link.receive_errors(), index);
        ended_with(&log, *number);
        drop(guard);
        // A host opens the link again.
        link.transport.stop().await.unwrap();
        link.rx = link.transport.start().await.unwrap();
        link.script = only_script();
        link.at.set_port((link.port)(&link.transport));
    }
    link.transport.stop().await.unwrap();
}

/// During a pause a send goes out and a stop ends the transport, neither
/// waiting for the pause to end.
async fn a_pause_holds_up_neither_a_send_nor_a_stop<T: TransportPort>(mut link: Link<T>) {
    // B/IPv6 learns where the peer's VMAC is from what it sends.
    link.send(1);
    link.receives(1).await;
    link.script.set(std::iter::repeat(Some(numbers::PASSING)));
    link.send(2);
    spin_until("the first error", async || link.receive_errors() == 1).await;

    let before = Instant::now();
    link.transport
        .send_unicast(&npdu(3), &link.peer.mac)
        .await
        .unwrap();
    link.transport.stop().await.unwrap();
    assert_eq!(before.elapsed(), Duration::ZERO);
    assert_eq!(link.script.reads().len(), 1, "stopped during the pause");

    // Sent before the stop, so already at the peer.
    let mut frame = [0; 64];
    let patience = Duration::from_secs(5);
    link.peer.socket.set_read_timeout(Some(patience)).unwrap();
    let (length, _) = link.peer.socket.recv_from(&mut frame).unwrap();
    assert!(frame[..length].ends_with(&npdu(3)));
}

/// Through real sockets, nothing scripted: the transport sends to a local
/// port that has just closed, and what a peer sends next still arrives.
///
/// On Windows the closed port comes back as an error of the next read, which
/// the counter shows, so this proves the rule on a real error there; or of
/// the next send ([`send_to_closed`]). Linux
/// and macOS don't report it on an unconnected socket, so there it shows
/// only that such a send leaves receiving alone; for Linux,
/// `a_port_unreachable_from_the_kernel_is_read_past` asks for the report.
async fn sends_to_a_closed_port<T: TransportPort>(mut link: Link<T>, gone: Peer) {
    // Heard once, so that B/IPv6 knows where its VMAC is.
    gone.send(link.at, 0);
    bounded(link.receives(0)).await;
    let Peer { socket, mac, .. } = gone;
    drop(socket);
    for number in 1..=5 {
        send_to_closed(&link.transport, &mac).await;
        link.send(number);
        bounded(link.receives(number)).await;
    }
    // A send can take the report before a read does, so send until one has.
    #[cfg(windows)]
    bacnet_test_support::wait_until("a read to report the closed port", async || {
        send_to_closed(&link.transport, &mac).await;
        link.receive_errors() > 0
    })
    .await;
    #[cfg(not(windows))]
    assert_eq!(link.receive_errors(), 0);
    link.send(6);
    bounded(link.receives(6)).await;
    link.transport.stop().await.unwrap();
}

/// Send to `mac`, whose port is closed. On Windows the send may fail with the
/// report of an earlier one, `WSAECONNRESET`, and with nothing else.
async fn send_to_closed<T: TransportPort>(transport: &T, mac: &[u8]) {
    match transport.send_unicast(&npdu(0), mac).await {
        Err(bacnet_types::error::Error::Transport(error))
            if cfg!(windows) && error.raw_os_error() == Some(10054) => {}
        sent => sent.unwrap(),
    }
}

#[tokio::test]
async fn a_send_to_a_closed_port_does_not_stop_a_bip_transport_receiving() {
    sends_to_a_closed_port(bip().await, bip_peer()).await;
}

#[cfg(feature = "ipv6")]
#[tokio::test]
async fn a_send_to_a_closed_port_does_not_stop_a_bip6_transport_receiving() {
    sends_to_a_closed_port(bip6().await, bip6_peer([0x00, 0x06, 0x52])).await;
}
