//! A relay on loopback between our end and the peer. It passes each datagram
//! on unchanged and notes it first, so an answer is always noted after what
//! it answers.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use bacnet_transport::bvll::encode_bip_mac;
use bytes::Bytes;
use tokio::net::UdpSocket;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::exchange::{Datagram, End};

/// An exchange is over when nothing has passed for this long. The call at our
/// end can return before its last acknowledgement has passed, and one too many
/// would come later still.
const QUIET: Duration = Duration::from_millis(200);
/// The longest wait for that.
const SETTLE: Duration = Duration::from_secs(2);

/// The relay, and what passed it.
pub struct Relay {
    /// Its B/IP address, which our end takes for the peer's.
    pub mac: [u8; 6],
    noted: watch::Receiver<Vec<Datagram>>,
    /// How many of them an earlier check has read.
    read: usize,
    task: JoinHandle<()>,
}

impl Relay {
    /// Start one in front of `peer`.
    pub async fn start(peer: SocketAddrV4) -> std::io::Result<Self> {
        let front = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let back = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let mac = encode_bip_mac(Ipv4Addr::LOCALHOST.octets(), front.local_addr()?.port());
        let (note, noted) = watch::channel(Vec::new());
        let task = tokio::spawn(async move {
            // The reads fail when this ends, and the script prints why.
            if let Err(error) = pass(&front, &back, peer, &note).await {
                eprintln!("the relay stopped: {error}");
            }
        });
        Ok(Self {
            mac,
            noted,
            read: 0,
            task,
        })
    }

    /// Forget what passed up to now.
    pub fn skip(&mut self) {
        self.read = self.noted.borrow().len();
    }

    /// Run `check` over what passed since the last call, once it is quiet.
    pub async fn check<T>(
        &mut self,
        check: impl FnOnce(&[Datagram]) -> Result<T, String>,
    ) -> Result<T, String> {
        let quiet = async {
            while let Ok(Ok(())) = tokio::time::timeout(QUIET, self.noted.changed()).await {}
        };
        // Quiet or not, the check below says what is there now.
        let _ = tokio::time::timeout(SETTLE, quiet).await;
        let from = self.read;
        let noted = self.noted.borrow();
        self.read = noted.len();
        check(&noted[from..])
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn pass(
    front: &UdpSocket,
    back: &UdpSocket,
    peer: SocketAddrV4,
    note: &watch::Sender<Vec<Datagram>>,
) -> std::io::Result<()> {
    let (mut from_ours, mut from_peer) = ([0; 2048], [0; 2048]);
    let mut ours: Option<SocketAddr> = None;
    loop {
        let (from, octets) = tokio::select! {
            got = front.recv_from(&mut from_ours) => {
                let (length, address) = got?;
                ours = Some(address);
                (End::Ours, &from_ours[..length])
            }
            got = back.recv_from(&mut from_peer) => {
                (End::Peer, &from_peer[..got?.0])
            }
        };
        note.send_modify(|noted| {
            noted.push(Datagram {
                from,
                octets: Bytes::copy_from_slice(octets),
            });
        });
        match (from, ours) {
            (End::Ours, _) => back.send_to(octets, peer).await?,
            (End::Peer, Some(ours)) => front.send_to(octets, ours).await?,
            (End::Peer, None) => 0,
        };
    }
}
