//! Failed reads of a passive socket: one a signal interrupted is read again
//! (#3182), and every other error goes up to the caller. The reads are
//! scripted in front of a real socket on loopback (udp_read_script.rs).

use std::sync::Arc;

use super::*;
use crate::udp_metadata::read_script::{ReadScript, numbers};

/// A passive socket with one datagram queued, which came from `peer`.
struct Passive {
    socket: PassiveBip,
    script: Arc<ReadScript>,
    peer: SocketAddrV4,
}

const DATAGRAM: &[u8] = b"queued";

async fn passive() -> Passive {
    let socket = PassiveBip::bind(Ipv4Addr::LOCALHOST, 0).await.unwrap();
    let [script] = &ReadScript::opened()[..] else {
        panic!("one socket");
    };
    let peer = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let at = socket.local_addr().unwrap();
    peer.send_to(DATAGRAM, at).unwrap();
    let std::net::SocketAddr::V4(peer) = peer.local_addr().unwrap() else {
        panic!("an IPv4 socket");
    };
    Passive {
        socket,
        script: Arc::clone(script),
        peer,
    }
}

impl Passive {
    /// The queued datagram is what the next receive returns.
    async fn receives(&self) {
        let mut buffer = [0; 64];
        let received = bacnet_test_support::bounded(self.socket.recv_from(&mut buffer)).await;
        assert_eq!(received.unwrap(), (DATAGRAM.len(), self.peer));
        assert_eq!(&buffer[..DATAGRAM.len()], DATAGRAM);
    }
}

/// On Unix, where a signal's interruption has a number to script.
#[cfg(unix)]
#[tokio::test]
async fn an_interrupted_read_is_read_again() {
    let passive = passive().await;
    passive.script.set([Some(libc::EINTR); 3]);
    passive.receives().await;
    assert_eq!(passive.script.reads().len(), 4);
}

/// Interrupted reads without end: the runtime's other tasks still run, and
/// the receive can be cancelled. A loop that kept the thread would run into
/// the script's limit and panic.
#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn interrupted_reads_without_end_let_the_runtime_go() {
    let Passive { socket, script, .. } = passive().await;
    script.set(std::iter::repeat(Some(libc::EINTR)));
    let receive = tokio::spawn(async move { socket.recv_from(&mut [0; 64]).await });
    bacnet_test_support::spin_until("the first reads", async || script.reads().len() > 1).await;
    receive.abort();
    assert!(receive.await.unwrap_err().is_cancelled());
}

/// Every other error, of each class, goes up as the system reported it after
/// one read, and receiving can go on.
#[tokio::test]
async fn every_other_error_goes_up() {
    let passive = passive().await;
    let classes = [
        numbers::ONE_DATAGRAM_ALL,
        numbers::PASSING_ALL,
        numbers::UNUSABLE_ALL,
    ];
    for number in classes.concat() {
        passive.script.set([Some(number)]);
        let received = bacnet_test_support::bounded(passive.socket.recv_from(&mut [0; 64])).await;
        assert_eq!(received.unwrap_err().raw_os_error(), Some(number));
        assert_eq!(passive.script.reads().len(), 1, "{number}");
    }
    passive.receives().await;
}
