//! The VMAC collision probe a normal-mode B/IPv6 transport runs at start
//! (U.5). In each window, after it sends an Address-Resolution for its own
//! VMAC, it reads until the window closes, answers another node probing for
//! the same VMAC, and watches for an answer from a node that already uses
//! it. The reads go through [`ProbeSocket`], so a test can script them.
//!
//! Only a node on the link counts as using the VMAC (#2971): the socket
//! takes a unicast from any source that can route to this node, and an
//! answer to the probe needs nothing its sender can't guess when the VMAC
//! follows from a configured Device instance. [`Claim::settle`] runs the
//! windows: a random VMAC that collides is replaced, and a configured one is
//! probed once more before the start is refused.

use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6};
use std::time::Duration;

use bacnet_types::error::Error;
use tokio::time::Instant;
use tracing::{debug, warn};

use super::frame::encoded;
use super::ingress::{LocalBinding, is_local_unicast_delivery};
use super::link::OnLink;
use super::resolve_counters::ResolutionCounts;
use super::socket::{Bip6Socket, Inbound};
use super::vmac::generate_random_vmac;
use super::{Bip6Vmac, Bvll6, MAX_VMAC_RETRIES};
use crate::udp_receive_errors::costs_one_datagram;

/// How long one probe window stays open for an answer.
pub(super) const PROBE_WINDOW: Duration = Duration::from_millis(200);
/// Probes a configured VMAC gets after one that found a collision, before
/// the start is refused. One answer, which a single stray or forged
/// datagram can be, then no longer fails a start.
pub(super) const CONFIGURED_VMAC_REPROBES: u32 = 1;

/// The socket operations a probe window uses.
pub(super) trait ProbeSocket {
    /// The next read, as [`Bip6Socket::recv_from`] returns it.
    async fn recv_from(&self, buf: &mut [u8]) -> io::Result<Inbound>;
    /// Send `bytes` to `peer`.
    async fn send_to(&self, bytes: &[u8], peer: SocketAddr) -> io::Result<usize>;
}

impl ProbeSocket for Bip6Socket {
    async fn recv_from(&self, buf: &mut [u8]) -> io::Result<Inbound> {
        Bip6Socket::recv_from(self, buf).await
    }

    async fn send_to(&self, bytes: &[u8], peer: SocketAddr) -> io::Result<usize> {
        Bip6Socket::send_to(self, bytes, peer).await
    }
}

/// What a probe window judges its reads against.
pub(super) struct Probe<'a> {
    /// The VMAC being probed for.
    pub(super) vmac: Bip6Vmac,
    /// The selected local address.
    pub(super) local_ip: Ipv6Addr,
    /// The socket's UDP port.
    pub(super) local_port: u16,
    /// The local unicast addresses.
    pub(super) local_unicast_ips: &'a [Ipv6Addr],
    /// Whether the socket is bound to the wildcard address.
    pub(super) wildcard_bind: bool,
    /// The BACnet group the probe went to.
    pub(super) group: Ipv6Addr,
    /// Whether a failed send or read fails the start, as for a random VMAC,
    /// rather than ending the window.
    pub(super) required: bool,
    /// The prefixes on the selected link: a collision counts only from a
    /// source inside one, or a link-local one.
    pub(super) on_link: &'a OnLink,
    /// Where a claim to the VMAC from off the link is counted.
    pub(super) counts: &'a ResolutionCounts,
}

impl Probe<'_> {
    /// Whether a claim to this VMAC from `peer` counts as a collision: one
    /// from off the link is counted and otherwise ignored.
    fn collides(&self, peer: SocketAddr) -> bool {
        let on_link = matches!(peer, SocketAddr::V6(peer) if self.on_link.contains(*peer.ip()));
        if !on_link {
            self.counts.probe_off_link();
            debug!(%peer, vmac = ?self.vmac, "Ignoring a claim to this VMAC from off the link");
        }
        on_link
    }

    /// Read `socket` into `buf` until `deadline`, and say whether another
    /// node on the link uses this VMAC. A read the selected link doesn't
    /// take, and a failed one that cost one datagram at most
    /// ([`costs_one_datagram`]), is skipped and the window goes on, as it
    /// does after a claim from off the link.
    pub(super) async fn window(
        &self,
        socket: &impl ProbeSocket,
        buf: &mut [u8],
        deadline: Instant,
    ) -> Result<bool, Error> {
        loop {
            let Ok(read) = tokio::time::timeout_at(deadline, socket.recv_from(buf)).await else {
                // The window closed with no collision.
                return Ok(false);
            };
            let received = match read {
                Ok(Inbound::Datagram(received)) => received,
                Ok(Inbound::OffLink) => continue,
                Err(e) if costs_one_datagram(&e) => {
                    debug!(error = %e, "Error during VMAC collision check");
                    // The timeout looks at the clock only when a read has to
                    // wait. While every read fails at once, none does, also
                    // when the task's budget runs out: the read that spends
                    // the last of it is ready, and Tokio then polls neither
                    // the next read nor the timer until the budget is back.
                    if Instant::now() >= deadline {
                        return Ok(false);
                    }
                    continue;
                }
                Err(e) => {
                    if self.required {
                        return Err(Error::Transport(e));
                    }
                    debug!(error = %e, "Configured-VMAC collision probe receive failed");
                    return Ok(false);
                }
            };
            let Ok(message) = bacnet_bip_codec::ipv6::decode(&buf[..received.len]) else {
                continue;
            };
            let is_self_loop = matches!(
                received.peer,
                SocketAddr::V6(peer)
                    if peer.port() == self.local_port
                        && (*peer.ip() == self.local_ip
                            || self.local_unicast_ips.contains(peer.ip()))
            );
            if let Bvll6::AddressResolution { source, target } = message
                && target == self.vmac
                && matches!(received.destination, IpAddr::V6(ip) if ip == self.group)
                && received.os_group_delivery != Some(false)
                && !is_self_loop
            {
                let ack = encoded(&Bvll6::AddressResolutionAck {
                    source: self.vmac,
                    destination: source,
                })?;
                if let Err(error) = socket.send_to(&ack, received.peer).await {
                    if self.required {
                        return Err(Error::Transport(error));
                    }
                    debug!(error = %error, "Configured-VMAC AR-Ack send failed");
                }
                if source == self.vmac && self.collides(received.peer) {
                    return Ok(true);
                }
            }
            // AR-ACK from another node using our VMAC.
            if let Bvll6::AddressResolutionAck {
                source,
                destination,
            } = message
            {
                let local = LocalBinding {
                    ip: self.local_ip,
                    vmac: self.vmac,
                    unicast_ips: self.local_unicast_ips,
                    wildcard_bind: self.wildcard_bind,
                };
                if source == self.vmac
                    && is_local_unicast_delivery(
                        received.destination,
                        Some(destination),
                        &local,
                        received.os_group_delivery,
                    )
                    && self.collides(received.peer)
                {
                    return Ok(true);
                }
            }
        }
    }
}

/// What a start claims its VMAC with.
pub(super) struct Claim<'a> {
    /// The selected local address.
    pub(super) local_ip: Ipv6Addr,
    /// The socket's UDP port.
    pub(super) local_port: u16,
    /// The BACnet group the probes go to.
    pub(super) group: Ipv6Addr,
    /// The selected interface's index, the scope of the probes.
    pub(super) if_index: u32,
    /// The prefixes on the selected link.
    pub(super) on_link: &'a OnLink,
    /// Where collisions, and claims from off the link, are counted.
    pub(super) counts: &'a ResolutionCounts,
}

impl Claim<'_> {
    /// Probe for a VMAC until one is free, and return it: `configured`, the
    /// VMAC of a configured Device instance, or else a random one.
    ///
    /// A random VMAC that another node on the link uses is replaced, up to
    /// [`MAX_VMAC_RETRIES`] times, and a failed send or read fails the
    /// start. A configured one can't be replaced: a collision is counted
    /// and warned of, the VMAC is probed [`CONFIGURED_VMAC_REPROBES`] more
    /// time, and a second collision refuses the start with `AddrInUse`
    /// (#2971). Its probe is best effort, so a failed send or read doesn't
    /// fail the start.
    pub(super) async fn settle(
        &self,
        socket: &impl ProbeSocket,
        configured: Option<Bip6Vmac>,
    ) -> Result<Bip6Vmac, Error> {
        let mut vmac = match configured {
            Some(vmac) => vmac,
            None => generate_random_vmac()?,
        };
        let required = configured.is_none();
        let retries = if required {
            MAX_VMAC_RETRIES
        } else {
            CONFIGURED_VMAC_REPROBES
        };
        let to = SocketAddrV6::new(self.group, self.local_port, 0, self.if_index);
        let local_unicast_ips = [self.local_ip];
        let mut buf = [0u8; 64];
        for attempt in 0..=retries {
            let request = encoded(&Bvll6::AddressResolution {
                source: vmac,
                target: vmac,
            })?;
            if let Err(error) = socket.send_to(&request, to.into()).await {
                if required {
                    return Err(Error::Transport(error));
                }
                debug!(error = %error, "Configured-VMAC collision probe send failed");
            }
            let probe = Probe {
                vmac,
                local_ip: self.local_ip,
                local_port: self.local_port,
                local_unicast_ips: &local_unicast_ips,
                wildcard_bind: false,
                group: self.group,
                required,
                on_link: self.on_link,
                counts: self.counts,
            };
            let deadline = Instant::now() + PROBE_WINDOW;
            if !probe.window(socket, &mut buf, deadline).await? {
                return Ok(vmac);
            }
            self.counts.probe_collision();
            if attempt == retries {
                break;
            }
            if required {
                let old_vmac = vmac;
                vmac = generate_random_vmac()?;
                warn!(
                    old_vmac = ?old_vmac,
                    new_vmac = ?vmac,
                    attempt = attempt + 1,
                    max_retries = MAX_VMAC_RETRIES,
                    "BIP6 VMAC collision detected, re-deriving new VMAC"
                );
            } else {
                warn!(
                    ?vmac,
                    "A node on the link answered for the configured Device instance's \
                     VMAC; probing once more before refusing the start"
                );
            }
        }
        let message = if required {
            format!("random BIP6 VMAC collision persists after {MAX_VMAC_RETRIES} retries")
        } else {
            "configured BACnet Device instance VMAC is already in use".to_owned()
        };
        Err(Error::Transport(io::Error::new(
            io::ErrorKind::AddrInUse,
            message,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bip6::BACNET_IPV6_MULTICAST_SITE_LOCAL;
    use crate::udp_metadata::read_script::{ReadScript, numbers};
    use crate::udp_metadata::{DestinationReceiver, IpVersion, ReceivedDatagram};
    use std::collections::VecDeque;
    use std::net::SocketAddrV6;
    use std::sync::Mutex;

    const VMAC: Bip6Vmac = Bip6Vmac::new([0x00, 0x07, 0x10]);
    const OTHER_VMAC: Bip6Vmac = Bip6Vmac::new([0x00, 0x07, 0x11]);
    const GROUP: Ipv6Addr = BACNET_IPV6_MULTICAST_SITE_LOCAL;
    const PORT: u16 = 0xBAC0;

    fn local_ip() -> Ipv6Addr {
        Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0x10)
    }

    /// A node on the link: inside the local address's /64.
    fn peer() -> SocketAddr {
        SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0x30),
            PORT,
            0,
            0,
        ))
    }

    /// A host on another subnet, which reaches this node through a router.
    fn routed() -> SocketAddr {
        SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0x2001, 0xdb8, 0, 7, 0, 0, 0, 0x30),
            PORT,
            0,
            0,
        ))
    }

    /// The link's prefixes: the local address's /64.
    fn on_link() -> OnLink {
        OnLink::new([(local_ip(), 64)])
    }

    /// One scripted read.
    enum Read {
        OffLink,
        /// A message from [`peer`], sent to the address given.
        Datagram(Bvll6<'static>, Ipv6Addr),
        /// The same from the source given.
        From(SocketAddr, Bvll6<'static>, Ipv6Addr),
        /// An answer from [`peer`] for the VMAC the last probe asked for.
        Answer,
        Error(io::ErrorKind),
        /// The operating system's error with this number.
        Os(i32),
    }

    /// A socket whose reads are scripted, and which records what it sends.
    /// Once the script runs out, a read waits for ever.
    #[derive(Default)]
    struct Scripted {
        reads: Mutex<VecDeque<Read>>,
        sent: Mutex<Vec<(Bvll6<'static>, SocketAddr)>>,
        /// The Address-Resolutions sent: each one's VMAC.
        probes: Mutex<Vec<Bip6Vmac>>,
    }

    impl Scripted {
        fn new(reads: impl IntoIterator<Item = Read>) -> Self {
            Self {
                reads: Mutex::new(reads.into_iter().collect()),
                ..Self::default()
            }
        }
    }

    impl ProbeSocket for Scripted {
        async fn recv_from(&self, buf: &mut [u8]) -> io::Result<Inbound> {
            let next = self.reads.lock().unwrap().pop_front();
            let next = match next {
                Some(Read::Datagram(message, destination)) => {
                    Some(Read::From(peer(), message, destination))
                }
                Some(Read::Answer) => {
                    let probed = self.probes.lock().unwrap().last().copied();
                    let vmac = probed.expect("a probe went out first");
                    let ack = Bvll6::AddressResolutionAck {
                        source: vmac,
                        destination: vmac,
                    };
                    Some(Read::From(peer(), ack, local_ip()))
                }
                next => next,
            };
            match next {
                Some(Read::OffLink) => Ok(Inbound::OffLink),
                Some(Read::Datagram(..) | Read::Answer) => unreachable!("rewritten above"),
                Some(Read::From(peer, message, destination)) => {
                    let frame = encoded(&message).unwrap();
                    buf[..frame.len()].copy_from_slice(&frame);
                    Ok(Inbound::Datagram(ReceivedDatagram {
                        len: frame.len(),
                        peer,
                        destination: IpAddr::V6(destination),
                        arrival_index: Some(1),
                        os_group_delivery: None,
                        arrival_stamp: None,
                    }))
                }
                Some(Read::Error(kind)) => Err(io::Error::from(kind)),
                Some(Read::Os(number)) => Err(io::Error::from_raw_os_error(number)),
                None => std::future::pending().await,
            }
        }

        async fn send_to(&self, bytes: &[u8], peer: SocketAddr) -> io::Result<usize> {
            let (source, destination) = match bacnet_bip_codec::ipv6::decode(bytes) {
                Ok(Bvll6::AddressResolutionAck {
                    source,
                    destination,
                }) => (source, destination),
                // A probe: an Address-Resolution for the sender's own VMAC.
                Ok(Bvll6::AddressResolution { source, target }) if source == target => {
                    self.probes.lock().unwrap().push(source);
                    return Ok(bytes.len());
                }
                other => panic!("the probe doesn't send {other:?}"),
            };
            let ack = Bvll6::AddressResolutionAck {
                source,
                destination,
            };
            self.sent.lock().unwrap().push((ack, peer));
            Ok(bytes.len())
        }
    }

    /// An Address-Resolution-ACK from a node that uses this VMAC, sent to
    /// this node: a collision.
    fn collision() -> Read {
        let ack = Bvll6::AddressResolutionAck {
            source: VMAC,
            destination: VMAC,
        };
        Read::Datagram(ack, local_ip())
    }

    /// The same answer from a host that reaches this node through a router.
    fn routed_collision() -> Read {
        let ack = Bvll6::AddressResolutionAck {
            source: VMAC,
            destination: VMAC,
        };
        Read::From(routed(), ack, local_ip())
    }

    async fn counted_window(
        socket: &Scripted,
        required: bool,
        counts: &ResolutionCounts,
    ) -> Result<bool, Error> {
        window_until(socket, required, counts, Instant::now() + PROBE_WINDOW).await
    }

    async fn window_until(
        socket: &impl ProbeSocket,
        required: bool,
        counts: &ResolutionCounts,
        deadline: Instant,
    ) -> Result<bool, Error> {
        let ips = [local_ip()];
        let on_link = on_link();
        let mut buf = [0u8; 64];
        let probe = Probe {
            vmac: VMAC,
            local_ip: local_ip(),
            local_port: PORT,
            local_unicast_ips: &ips,
            wildcard_bind: false,
            group: GROUP,
            required,
            on_link: &on_link,
            counts,
        };
        probe.window(socket, &mut buf, deadline).await
    }

    async fn window(socket: &Scripted, required: bool) -> Result<bool, Error> {
        counted_window(socket, required, &ResolutionCounts::default()).await
    }

    /// Run the whole claim of a VMAC against `socket`.
    async fn settle(
        socket: &Scripted,
        configured: Option<Bip6Vmac>,
        counts: &ResolutionCounts,
    ) -> Result<Bip6Vmac, Error> {
        let on_link = on_link();
        let claim = Claim {
            local_ip: local_ip(),
            local_port: PORT,
            group: GROUP,
            if_index: 1,
            on_link: &on_link,
            counts,
        };
        claim.settle(socket, configured).await
    }

    fn probe_counts(counts: &ResolutionCounts) -> (u64, u64) {
        let counters = counts.snapshot();
        (counters.probe_collisions, counters.probe_off_link_ignored)
    }

    /// #2971: an answer for this VMAC from a host off the link is counted
    /// and ignored, and so is another prober's Address-Resolution from one;
    /// the window goes on and still sees a node on the link. Link-local
    /// sources are on the link whatever the prefixes say.
    #[tokio::test(start_paused = true)]
    async fn a_claim_from_off_the_link_is_not_a_collision() {
        let counts = ResolutionCounts::default();
        let probing = Bvll6::AddressResolution {
            source: VMAC,
            target: VMAC,
        };
        let socket = Scripted::new([routed_collision(), Read::From(routed(), probing, GROUP)]);
        assert!(!counted_window(&socket, true, &counts).await.unwrap());
        assert_eq!(probe_counts(&counts), (0, 2));
        // The other prober is still answered: that needs no trust.
        assert_eq!(socket.sent.lock().unwrap().len(), 1);

        let socket = Scripted::new([routed_collision(), collision()]);
        assert!(counted_window(&socket, true, &counts).await.unwrap());

        let ack = Bvll6::AddressResolutionAck {
            source: VMAC,
            destination: VMAC,
        };
        let link_local = SocketAddr::V6(SocketAddrV6::new("fe80::30".parse().unwrap(), PORT, 0, 1));
        let socket = Scripted::new([Read::From(link_local, ack, local_ip())]);
        assert!(counted_window(&socket, true, &counts).await.unwrap());
        assert_eq!(probe_counts(&counts), (0, 3), "the window counts none");
    }

    /// #2971: with a configured Device instance, an answer from off the
    /// link doesn't fail the start, and neither does one answer from the
    /// link: the VMAC is probed once more. A second answer refuses it.
    #[tokio::test(start_paused = true)]
    async fn a_configured_vmac_is_probed_again_before_the_start_is_refused() {
        let counts = ResolutionCounts::default();
        let socket = Scripted::new([routed_collision(), routed_collision()]);
        assert_eq!(settle(&socket, Some(VMAC), &counts).await.unwrap(), VMAC);
        assert_eq!(*socket.probes.lock().unwrap(), [VMAC], "one probe did");
        assert_eq!(probe_counts(&counts), (0, 2));

        let counts = ResolutionCounts::default();
        let socket = Scripted::new([collision()]);
        let start = Instant::now();
        assert_eq!(settle(&socket, Some(VMAC), &counts).await.unwrap(), VMAC);
        assert_eq!(*socket.probes.lock().unwrap(), [VMAC, VMAC]);
        assert_eq!(probe_counts(&counts), (1, 0));
        assert_eq!(start.elapsed(), PROBE_WINDOW, "the second window ran out");

        let counts = ResolutionCounts::default();
        let socket = Scripted::new([collision(), collision(), collision()]);
        let refused = settle(&socket, Some(VMAC), &counts).await;
        assert!(matches!(
            refused,
            Err(Error::Transport(error)) if error.kind() == io::ErrorKind::AddrInUse
        ));
        assert_eq!(*socket.probes.lock().unwrap(), [VMAC, VMAC]);
        assert_eq!(probe_counts(&counts), (2, 0));
    }

    /// A random VMAC that collides is replaced and probed for again, and
    /// the start fails once every retry has collided.
    #[tokio::test(start_paused = true)]
    async fn a_random_vmac_that_collides_is_replaced() {
        let counts = ResolutionCounts::default();
        let socket = Scripted::new([Read::Answer]);
        let vmac = settle(&socket, None, &counts).await.unwrap();
        let probes = socket.probes.lock().unwrap().clone();
        assert_eq!(probes.len(), 2);
        assert_ne!(probes[0], probes[1]);
        assert_eq!(vmac, probes[1]);
        assert_eq!(probe_counts(&counts), (1, 0));

        let counts = ResolutionCounts::default();
        let socket = Scripted::new((0..=MAX_VMAC_RETRIES).map(|_| Read::Answer));
        let refused = settle(&socket, None, &counts).await;
        assert!(matches!(
            refused,
            Err(Error::Transport(error)) if error.kind() == io::ErrorKind::AddrInUse
        ));
        let probes = socket.probes.lock().unwrap().len();
        assert_eq!(probes, MAX_VMAC_RETRIES as usize + 1);
        assert_eq!(probe_counts(&counts).0, u64::from(MAX_VMAC_RETRIES) + 1);
    }

    /// A read the selected link doesn't take, or one with unusable metadata,
    /// doesn't end the window: the collision after it is still seen.
    #[tokio::test(start_paused = true)]
    async fn a_skipped_read_does_not_end_the_window() {
        for skipped in [Read::OffLink, Read::Error(io::ErrorKind::InvalidData)] {
            let socket = Scripted::new([skipped, Read::OffLink, collision()]);
            assert!(window(&socket, true).await.unwrap());
        }
        let quiet = Scripted::new([Read::OffLink]);
        assert!(!window(&quiet, true).await.unwrap(), "the window closes");
    }

    /// #3166: a read a signal interrupted neither fails a required probe nor
    /// ends an optional one's window: the claim after a run of them is seen.
    #[tokio::test(start_paused = true)]
    async fn an_interrupted_read_is_read_again() {
        let interrupted = || Read::Error(io::ErrorKind::Interrupted);
        for required in [true, false] {
            let socket = Scripted::new([interrupted(), interrupted(), interrupted(), collision()]);
            let collided = window(&socket, required).await.unwrap();
            assert!(collided, "required: {required}");
        }
    }

    /// #3161: an error about an earlier datagram, which another station can
    /// cause, neither fails a required probe nor ends an optional one's
    /// window; and a run of them doesn't hold the window open past its end.
    #[tokio::test(start_paused = true)]
    async fn an_error_about_one_datagram_is_read_past() {
        let reported = || Read::Os(numbers::ONE_DATAGRAM);
        for required in [true, false] {
            let socket = Scripted::new([reported(), reported(), collision()]);
            let collided = window(&socket, required).await.unwrap();
            assert!(collided, "required: {required}");

            let socket = Scripted::new([reported(), collision()]);
            let counts = ResolutionCounts::default();
            let collided = window_until(&socket, required, &counts, Instant::now()).await;
            assert!(!collided.unwrap(), "the window was over");
        }
    }

    /// Another node probing for this VMAC is answered, and the window goes
    /// on; a probe from this VMAC elsewhere is answered and is a collision.
    #[tokio::test(start_paused = true)]
    async fn another_nodes_probe_for_this_vmac_is_answered() {
        let probing = |source| Bvll6::AddressResolution {
            source,
            target: VMAC,
        };
        let socket = Scripted::new([Read::Datagram(probing(OTHER_VMAC), GROUP)]);
        assert!(!window(&socket, true).await.unwrap());
        let answer = Bvll6::AddressResolutionAck {
            source: VMAC,
            destination: OTHER_VMAC,
        };
        assert_eq!(*socket.sent.lock().unwrap(), [(answer, peer())]);

        let socket = Scripted::new([Read::Datagram(probing(VMAC), GROUP)]);
        assert!(window(&socket, true).await.unwrap());
        assert_eq!(socket.sent.lock().unwrap().len(), 1);
    }

    /// A real socket, read as in production, on which only the errors are
    /// scripted (udp_read_script.rs).
    impl ProbeSocket for (tokio::net::UdpSocket, DestinationReceiver) {
        async fn recv_from(&self, buf: &mut [u8]) -> io::Result<Inbound> {
            let received = self.1.recv_from(&self.0, buf).await?;
            Ok(Inbound::Datagram(received))
        }

        async fn send_to(&self, bytes: &[u8], peer: SocketAddr) -> io::Result<usize> {
            self.0.send_to(bytes, peer).await
        }
    }

    /// Errors about one datagram without end don't hold the window of a real
    /// socket open either. Tokio's timeout alone doesn't end it, for all of
    /// the task's budget: the script then panics (`MOST_READS`).
    #[tokio::test]
    async fn a_flood_on_a_real_socket_does_not_hold_the_window_open() {
        let loopback = std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0);
        let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None);
        let socket = socket.unwrap();
        socket.set_nonblocking(true).unwrap();
        let receiver = DestinationReceiver::configure(&socket, IpVersion::V4).unwrap();
        socket.bind(&loopback.into()).unwrap();
        let udp = tokio::net::UdpSocket::from_std(socket.into()).unwrap();
        // Something to read, or the script isn't asked.
        udp.send_to(&[0], udp.local_addr().unwrap()).await.unwrap();
        let script = ReadScript::opened().remove(0);
        script.set(std::iter::repeat(Some(numbers::ONE_DATAGRAM)));

        let counts = ResolutionCounts::default();
        let deadline = Instant::now() + std::time::Duration::from_millis(5);
        let collided = window_until(&(udp, receiver), true, &counts, deadline).await;
        assert!(!collided.unwrap());
        assert!(!script.reads().is_empty(), "the errors were read");
    }

    /// Any other failed read fails the start when the probe is required,
    /// and otherwise just ends the window.
    #[tokio::test(start_paused = true)]
    async fn a_failed_read_ends_the_window() {
        for number in [numbers::PASSING, numbers::UNUSABLE] {
            let failed = || Scripted::new([Read::Os(number), collision()]);
            assert!(matches!(
                window(&failed(), true).await,
                Err(Error::Transport(_))
            ));
            assert!(!window(&failed(), false).await.unwrap());
        }
    }
}
