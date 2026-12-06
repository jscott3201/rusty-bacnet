//! BACnet/IPv6 VMACs: deriving and generating this node's (H.7.2), and the
//! table that maps its peers' VMACs to their B/IPv6 addresses (U.5).
//!
//! The table is plain state, driven with explicit instants, so that
//! [`Neighbours`](super::resolve::Neighbours) can keep it and its pending
//! resolutions under one lock, and tests can step through time.

use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv6Addr, SocketAddrV6};
use std::time::Duration;

use bacnet_types::bip6_vmac::{VmacHex, device_instance_vmac};
use bacnet_types::error::{Error, Refusal};
use tokio::time::Instant;

use super::Bip6Vmac;
use super::link::OnLink;

/// Most peers the table maps. A new peer past this replaces another, if
/// one may give way ([`VmacTable::make_room`]).
pub(super) const MAX_VMAC_TABLE_ENTRIES: usize = 4096;
/// Most peers the table maps at one IPv6 address on this node's link,
/// whatever their ports. One B/IPv6 node has one address and port, so only
/// a host that runs several nodes comes near it (#2971).
pub(super) const MAX_PER_ADDRESS: usize = 16;
/// Most peers the table maps in one /64 off this node's link: a quarter of
/// the table, which leaves room for a large remote subnet behind a BBMD and
/// keeps one such prefix from holding the rest (#2971).
pub(super) const MAX_PER_PREFIX: usize = MAX_VMAC_TABLE_ENTRIES / 4;
/// How long after a datagram from a peer's address last named it that
/// binding is defended: nothing evicts it, and a datagram to a group under
/// its VMAC from another address doesn't move it (#2837). It is
/// [`REVALIDATE_AFTER`]: once a peer has been quiet that long, a send
/// checks it anyway.
pub(super) const BINDING_WINDOW: Duration = REVALIDATE_AFTER;
/// The least time between two checks of one contested binding, so a stream
/// of forged claims draws at most one round of queries per VMAC in it.
pub(super) const CHALLENGE_HOLDOFF: Duration = Duration::from_secs(10);
/// How long a VMAC whose resolution failed fails a send at once.
pub(super) const UNREACHABLE_FOR: Duration = Duration::from_secs(10);
/// Most VMACs held as unreachable; the oldest goes first.
pub(super) const MAX_UNREACHABLE: usize = 256;
/// How long a peer may stay silent before a send to it asks again whether
/// it is still there, and the least time between two such checks.
pub(super) const REVALIDATE_AFTER: Duration = Duration::from_secs(300);
/// The VMAC that device instance `instance` gives a B/IPv6 node, as
/// [`device_instance_vmac`] derives it (H.7.2). Fails for an instance above
/// 4194303.
///
/// ```
/// use bacnet_transport::bip6::{vmac_from_device_instance, Bip6Vmac};
///
/// assert_eq!(vmac_from_device_instance(1234)?, Bip6Vmac::new([0x00, 0x04, 0xD2]));
/// assert!(vmac_from_device_instance(4_194_304).is_err());
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
pub fn vmac_from_device_instance(instance: u32) -> Result<Bip6Vmac, Error> {
    device_instance_vmac(instance)
        .map(Bip6Vmac::new)
        .ok_or(Error::invalid_argument(
            "BACnet Device instance must be in 0..=4194303",
        ))
}

/// What starts a B/IPv6 VMAC written as text: see [`parse_vmac_text`].
pub const VMAC_TEXT_PREFIX: &str = "bip6:";

/// Read a B/IPv6 VMAC written as text, the way the CLI and the Python
/// bindings name a B/IPv6 node: `bip6:` and a device instance in decimal,
/// 0 to 4194303, whose VMAC it is (H.7.2), or `bip6:0x` (or `0X`) and six hex
/// digits for any VMAC, such as a random one. [`format_vmac_text`] writes
/// the hex form, which this reads back.
///
/// Fails with [`Error::InvalidArgument`] for an instance past 4194303 and
/// for any other text it can't read; the message says what to write.
///
/// ```
/// use bacnet_transport::bip6::{format_vmac_text, parse_vmac_text, Bip6Vmac};
///
/// let vmac = parse_vmac_text("bip6:1234")?;
/// assert_eq!(vmac, Bip6Vmac::new([0x00, 0x04, 0xD2]));
/// assert_eq!(parse_vmac_text("bip6:0x0004d2")?, vmac);
/// assert_eq!(format_vmac_text(vmac), "bip6:0x0004D2");
/// assert!(parse_vmac_text("bip6:4194304").is_err());
/// assert!(parse_vmac_text("00:04:d2").is_err());
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
pub fn parse_vmac_text(text: &str) -> Result<Bip6Vmac, Error> {
    let malformed = || {
        Error::InvalidArgument(Refusal::text(format!(
            "'{text}' is not a B/IPv6 VMAC: write bip6:<device instance 0..=4194303> \
             or bip6:0x<6 hex digits>"
        )))
    };
    let body = text.strip_prefix(VMAC_TEXT_PREFIX).ok_or_else(malformed)?;
    if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(malformed());
        }
        let value = u32::from_str_radix(hex, 16).map_err(|_| malformed())?;
        let [_, high, middle, low] = value.to_be_bytes();
        return Ok(Bip6Vmac::new([high, middle, low]));
    }
    if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
        return Err(malformed());
    }
    // More digits than a u32 holds are out of range like any instance past
    // 4194303.
    let instance = body.parse::<u32>().unwrap_or(u32::MAX);
    vmac_from_device_instance(instance).map_err(|_| {
        Error::InvalidArgument(Refusal::text(format!(
            "B/IPv6 device instance must be in 0..=4194303, not {body}"
        )))
    })
}

/// A B/IPv6 VMAC as text, `bip6:0x0004D2`, which [`parse_vmac_text`] reads
/// back.
pub fn format_vmac_text(vmac: Bip6Vmac) -> String {
    format!("{VMAC_TEXT_PREFIX}{}", VmacHex(vmac.octets()))
}

/// Generate a Random Device Instance VMAC for collision resolution (Clause H.7.2).
pub fn generate_random_vmac() -> Result<Bip6Vmac, Error> {
    let mut vmac = [0u8; 3];
    getrandom::fill(&mut vmac)
        .map_err(|e| crate::io_context::entropy(e, "failed to generate Random Instance VMAC"))?;
    vmac[0] = (vmac[0] & 0x3F) | 0x40;
    Ok(Bip6Vmac::new(vmac))
}

/// How the table heard of a peer's address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Heard {
    /// From a datagram the peer sent this node from that address, by
    /// unicast.
    Direct,
    /// From a datagram the peer sent a group from that address. One such
    /// datagram reaches every node of the group, so it never starts a check
    /// of the address on file: a forged one would start one in each of them.
    Group,
    /// From an address a Forwarded-NPDU or a Forwarded-Address-Resolution
    /// carries, which whoever sent the message chose.
    Carried,
}

/// What [`VmacTable::learn`] did with a peer's address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Learn {
    /// The table maps the VMAC to the address: a new peer, or one heard
    /// again where it was.
    Bound,
    /// The table maps the VMAC to the address, and mapped it to another
    /// before.
    Moved,
    /// Refused: the VMAC is this node's own.
    Own,
    /// Refused: the VMAC is bound to this other address, and that binding
    /// is not this claim's to move.
    Conflict(SocketAddrV6),
    /// Refused: a carried address that belongs to another VMAC.
    Taken,
    /// Refused: a new peer with no room in the table, since every peer that
    /// could give way is defended, or was heard directly and the newcomer's
    /// address is only a carried one.
    Full,
    /// Refused: a new peer whose own source holds its whole share, of peers
    /// that may not give way either.
    SourceFull,
}

impl Learn {
    /// Whether the table now maps the VMAC to the address.
    pub(super) fn is_bound(self) -> bool {
        matches!(self, Self::Bound | Self::Moved)
    }
}

/// Where a peer stands in the eviction order: its tier, then a stamp that
/// grows with time. `false`, never heard directly, sorts first. A peer
/// heard directly takes a new stamp only when it is heard directly again,
/// so that tier is in the order of [`Entry::direct`]; one never heard
/// directly takes a new stamp each time it is heard.
type Rank = (bool, u64);

/// Whose share of the table a peer's address counts against (#2971).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Source {
    /// A whole address on this node's link: link-local, or inside one of
    /// the interface's prefixes. Its ports share [`MAX_PER_ADDRESS`].
    Address(Ipv6Addr),
    /// The /64 of an address off the link, the leading half of it. A host
    /// there is usually given the whole /64 and can send from any address
    /// in it, so a share per address would not hold it. All of it shares
    /// [`MAX_PER_PREFIX`].
    Prefix(u64),
}

impl Source {
    /// Most peers the table maps for this source.
    fn cap(self) -> usize {
        match self {
            Self::Address(_) => MAX_PER_ADDRESS,
            Self::Prefix(_) => MAX_PER_PREFIX,
        }
    }
}

/// One peer.
#[derive(Clone, Copy, Debug)]
struct Entry {
    /// Where the peer is.
    addr: SocketAddrV6,
    /// When the table last heard of the peer at `addr`, by any path.
    heard: Instant,
    /// When a datagram from `addr` last named the peer, if one ever did.
    /// Only this defends the binding: an address a forwarded message
    /// carried is its sender's word, and defends nothing.
    direct: Option<Instant>,
    /// When a check of the peer last started: a send's, after silence or a
    /// refused claim, or a challenge of the address on file.
    revalidated: Option<Instant>,
    /// Whether a claim to the VMAC from another address was refused since
    /// the peer was last heard directly: the next send checks the peer.
    contested: bool,
    /// The peer's key in the eviction order.
    rank: Rank,
}

impl Entry {
    /// Whether the binding is defended at `now`: a datagram from the
    /// address on file named the peer within [`BINDING_WINDOW`].
    fn defended(&self, now: Instant) -> bool {
        self.direct
            .is_some_and(|at| now.saturating_duration_since(at) < BINDING_WINDOW)
    }
}

/// Peers the table dropped to make room, for the caller to count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Evictions {
    /// For [`MAX_VMAC_TABLE_ENTRIES`].
    pub(super) full: u64,
    /// For [`MAX_PER_ADDRESS`] or [`MAX_PER_PREFIX`].
    pub(super) per_source: u64,
}

/// The peers' VMACs and addresses, and the VMACs recently found
/// unreachable.
///
/// A VMAC is bound to the address it was first heard or resolved at
/// (#2837). What a later claim from another address does is
/// [`learn`](Self::learn)'s to say; the short of it is that no single
/// datagram to this node moves a binding its holder ever spoke for, and a
/// forwarded message never moves one.
#[derive(Debug, Default)]
pub(super) struct VmacTable {
    /// This node's own VMAC, which is never learned.
    own: Option<Bip6Vmac>,
    /// The prefixes on this node's link, which decide how a peer's address
    /// is counted ([`Source`]). Empty until a start sets it: then only
    /// link-local addresses count singly.
    on_link: OnLink,
    entries: HashMap<Bip6Vmac, Entry>,
    /// Which VMAC owns each exact address: one at a time.
    owners: HashMap<SocketAddrV6, Bip6Vmac>,
    /// The peers of each [`Source`] in eviction order, at most its cap.
    by_source: HashMap<Source, BTreeMap<Rank, Bip6Vmac>>,
    /// Every peer by [`Rank`], so the next to evict is the first: no scan of
    /// the table under the lock every send takes (#2971).
    order: BTreeMap<Rank, Bip6Vmac>,
    /// The last stamp a [`Rank`] took.
    stamp: u64,
    /// VMACs whose resolution failed, and when they were marked.
    unreachable: HashMap<Bip6Vmac, Instant>,
    /// Peers dropped to make room since the caller last took the count.
    pub(super) evictions: Evictions,
}

impl VmacTable {
    /// Set this node's own VMAC, which the table then refuses to learn.
    pub(super) fn set_own(&mut self, own: Option<Bip6Vmac>) {
        self.own = own;
        if let Some(own) = own {
            self.forget(own);
        }
    }

    /// Set the prefixes on this node's link, as a start does. The table
    /// forgets its peers: their shares were counted by the old prefixes,
    /// and a stopped transport holds none anyway.
    pub(super) fn set_on_link(&mut self, on_link: OnLink) {
        self.on_link = on_link;
        self.entries.clear();
        self.owners.clear();
        self.by_source.clear();
        self.order.clear();
    }

    /// Forget every peer, and every VMAC held as unreachable.
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.owners.clear();
        self.by_source.clear();
        self.order.clear();
        self.unreachable.clear();
    }

    /// Whose share `ip` counts against.
    pub(super) fn source(&self, ip: Ipv6Addr) -> Source {
        if self.on_link.contains(ip) {
            Source::Address(ip)
        } else {
            Source::Prefix((ip.to_bits() >> 64) as u64)
        }
    }

    /// Learn that `vmac` is at `addr`, heard at `now`, and say what the
    /// table did. This node's own VMAC is refused. Otherwise:
    ///
    /// - A VMAC the table lacks is bound to `addr`, and one bound there
    ///   already is heard again.
    /// - A VMAC bound to another address that no datagram from there ever
    ///   named, one known only from a forwarded message, moves at once on a
    ///   datagram that names it, from whatever address: the table can't
    ///   tell the peer from another sender. Such a binding is its
    ///   forwarder's word and defends nothing, or whoever got a forged one
    ///   in first would keep the VMAC from its real holder.
    /// - A VMAC bound to another address that did speak for it stays on a
    ///   datagram sent to this node, however long ago that was: the claim
    ///   is a [`Learn::Conflict`], and the caller checks the address on
    ///   file before anything moves.
    /// - On a datagram sent to a group it stays, as a conflict, while the
    ///   address on file was heard directly within [`BINDING_WINDOW`], and
    ///   moves at once after that. A group datagram can start no check (see
    ///   [`Heard::Group`]), and a node that only listens must not lose a
    ///   peer that moved and only broadcasts.
    /// - A carried address never moves a binding, at any age: a conflict.
    /// - Another VMAC bound to exactly `addr` gives way to a datagram from
    ///   that address, since the node there now names itself differently. A
    ///   carried address leaves it alone ([`Learn::Taken`]).
    ///
    /// A refused claim marks the binding contested, so the next send to it
    /// checks the address on file. Binding a peer clears it as unreachable.
    ///
    /// A new peer needs room ([`Self::make_room`]), and is refused without
    /// it ([`Learn::SourceFull`], [`Learn::Full`]).
    pub(super) fn learn(
        &mut self,
        vmac: Bip6Vmac,
        addr: SocketAddrV6,
        heard: Heard,
        now: Instant,
    ) -> Learn {
        if self.own == Some(vmac) {
            return Learn::Own;
        }
        let direct = heard != Heard::Carried;
        let bound = self.entries.get(&vmac).map(|entry| entry.addr);
        if let Some(on_file) = bound.filter(|on_file| *on_file != addr)
            && let Some(entry) = self.entries.get_mut(&vmac)
        {
            let stays = match heard {
                Heard::Carried => true,
                Heard::Direct => entry.direct.is_some(),
                Heard::Group => entry.defended(now),
            };
            if stays {
                entry.contested = true;
                return Learn::Conflict(on_file);
            }
        }
        let owner = self
            .owners
            .get(&addr)
            .copied()
            .filter(|owner| *owner != vmac);
        if let Some(owner) = owner {
            if !direct {
                return Learn::Taken;
            }
            self.forget(owner);
        }
        if bound == Some(addr) {
            self.heard_again(vmac, direct, now);
            self.unreachable.remove(&vmac);
            return Learn::Bound;
        }
        // A binding that moves is a new peer at its new address. Should
        // that address have no room, the old binding, which nothing
        // defended, is gone all the same.
        self.forget(vmac);
        if let Err(refused) = self.make_room(self.source(*addr.ip()), direct, now) {
            return refused;
        }
        self.insert(vmac, addr, direct, now);
        self.unreachable.remove(&vmac);
        if bound.is_some() {
            Learn::Moved
        } else {
            Learn::Bound
        }
    }

    /// Move `vmac`'s binding to `addr`, which claimed it at `now`'s check of
    /// the address on file, a check nothing answered. The move counts as a
    /// check of the new binding, so the next claim waits out
    /// [`CHALLENGE_HOLDOFF`]. Says what became of it: the VMAC is bound
    /// there, or the new address has no room and the VMAC is forgotten.
    pub(super) fn rebind(&mut self, vmac: Bip6Vmac, addr: SocketAddrV6, now: Instant) -> Learn {
        self.forget(vmac);
        let learned = self.learn(vmac, addr, Heard::Direct, now);
        if learned.is_bound()
            && let Some(entry) = self.entries.get_mut(&vmac)
        {
            entry.revalidated = Some(now);
        }
        learned
    }

    /// The next stamp of the eviction order.
    fn next_stamp(&mut self) -> u64 {
        self.stamp += 1;
        self.stamp
    }

    /// Record that `vmac` was heard again where it is bound. A carried
    /// address neither defends a binding nor moves a peer heard directly
    /// in the eviction order.
    fn heard_again(&mut self, vmac: Bip6Vmac, direct: bool, now: Instant) {
        let newest = self.stamp;
        let Some(entry) = self.entries.get_mut(&vmac) else {
            return;
        };
        entry.heard = now;
        if direct {
            entry.direct = Some(now);
            entry.contested = false;
        }
        let tier = entry.direct.is_some();
        let ranked = direct || !tier;
        // Nothing to do for the peer heard last, as in a run of its frames.
        if !ranked || entry.rank == (tier, newest) {
            return;
        }
        let (old, addr) = (entry.rank, entry.addr);
        let rank = (tier, newest + 1);
        entry.rank = rank;
        self.stamp = newest + 1;
        self.order.remove(&old);
        self.order.insert(rank, vmac);
        let source = self.source(*addr.ip());
        if let Some(peers) = self.by_source.get_mut(&source) {
            peers.remove(&old);
            peers.insert(rank, vmac);
        }
    }

    /// Bind `vmac`, which the table lacks, to `addr`.
    fn insert(&mut self, vmac: Bip6Vmac, addr: SocketAddrV6, direct: bool, now: Instant) {
        let rank = (direct, self.next_stamp());
        let entry = Entry {
            addr,
            heard: now,
            direct: direct.then_some(now),
            revalidated: None,
            contested: false,
            rank,
        };
        self.entries.insert(vmac, entry);
        self.owners.insert(addr, vmac);
        let source = self.source(*addr.ip());
        self.by_source.entry(source).or_default().insert(rank, vmac);
        self.order.insert(rank, vmac);
    }

    /// Whether the peer `first` in an eviction order may give way at `now`
    /// to a newcomer heard directly or not: never one that is defended, and
    /// never one heard directly to a carried address.
    fn gives_way(&self, first: Bip6Vmac, direct: bool, now: Instant) -> bool {
        self.entries
            .get(&first)
            .is_none_or(|entry| !entry.defended(now) && (direct || entry.direct.is_none()))
    }

    /// Make room for a new peer of `source`, or say which bound refuses it.
    ///
    /// Past its source's cap the newcomer replaces that source's own first
    /// peer in the eviction order, so a host sending from many ports, or
    /// from many addresses of an off-link /64, pushes out nobody else's.
    /// Past [`MAX_VMAC_TABLE_ENTRIES`] it replaces the table's first: peers
    /// never heard directly before any that were, and of those the one
    /// heard directly longest ago.
    ///
    /// Either way the peer to go must not be defended, and a carried
    /// address never replaces a peer heard directly. With no such peer the
    /// newcomer is refused: otherwise a flood of fresh sources could empty
    /// the table of its real peers, and the next datagram under one of
    /// their VMACs would bind it unopposed (#2971). The first of a tier is
    /// its least recently defended, so when it can't go none can.
    fn make_room(&mut self, source: Source, direct: bool, now: Instant) -> Result<(), Learn> {
        let peers = self.by_source.get(&source);
        if let Some(peers) = peers.filter(|peers| peers.len() >= source.cap())
            && let Some((_, &first)) = peers.first_key_value()
        {
            if !self.gives_way(first, direct, now) {
                return Err(Learn::SourceFull);
            }
            self.forget(first);
            self.evictions.per_source += 1;
        }
        if self.entries.len() < MAX_VMAC_TABLE_ENTRIES {
            return Ok(());
        }
        let Some((_, &first)) = self.order.first_key_value() else {
            return Ok(());
        };
        if !self.gives_way(first, direct, now) {
            return Err(Learn::Full);
        }
        self.forget(first);
        self.evictions.full += 1;
        Ok(())
    }

    /// Drop `vmac`'s entry, if there is one.
    pub(super) fn forget(&mut self, vmac: Bip6Vmac) {
        let Some(entry) = self.entries.remove(&vmac) else {
            return;
        };
        self.order.remove(&entry.rank);
        if self.owners.get(&entry.addr) == Some(&vmac) {
            self.owners.remove(&entry.addr);
        }
        let source = self.source(*entry.addr.ip());
        if let Some(peers) = self.by_source.get_mut(&source) {
            peers.remove(&entry.rank);
            if peers.is_empty() {
                self.by_source.remove(&source);
            }
        }
    }

    /// Where `vmac` is, if the table knows.
    pub(super) fn lookup(&self, vmac: Bip6Vmac) -> Option<SocketAddrV6> {
        self.entries.get(&vmac).map(|entry| entry.addr)
    }

    /// The one VMAC the table maps to `peer`'s IP address and port, if
    /// exactly one: a scope ID in `peer` must match too. Two VMACs at the
    /// same link-local address on different interfaces answer none.
    pub(super) fn by_address(&self, peer: SocketAddrV6) -> Option<Bip6Vmac> {
        let peers = self.by_source.get(&self.source(*peer.ip()))?;
        let mut matches = peers.values().filter(|vmac| {
            self.entries.get(vmac).is_some_and(|entry| {
                entry.addr.ip() == peer.ip()
                    && entry.addr.port() == peer.port()
                    && (peer.scope_id() == 0 || entry.addr.scope_id() == peer.scope_id())
            })
        });
        let vmac = matches.next()?;
        matches.next().is_none().then_some(*vmac)
    }

    /// Whether a send to `vmac` at `now` should first check the peer is
    /// still there: it has been silent for [`REVALIDATE_AFTER`] and no
    /// check started within that time, or a claim to its VMAC from another
    /// address was refused and no check started within
    /// [`CHALLENGE_HOLDOFF`]. Saying yes records the check.
    pub(super) fn revalidation_due(&mut self, vmac: Bip6Vmac, now: Instant) -> bool {
        let Some(entry) = self.entries.get_mut(&vmac) else {
            return false;
        };
        let since = |at: Instant| now.saturating_duration_since(at);
        let quiet = since(entry.heard) >= REVALIDATE_AFTER;
        let apart = if entry.contested {
            CHALLENGE_HOLDOFF
        } else {
            REVALIDATE_AFTER
        };
        let due =
            (quiet || entry.contested) && entry.revalidated.is_none_or(|at| since(at) >= apart);
        if due {
            entry.revalidated = Some(now);
            entry.contested = false;
        }
        due
    }

    /// Whether a challenge of `vmac`'s address on file may start at `now`:
    /// none, and no other check of it, started within
    /// [`CHALLENGE_HOLDOFF`]. Saying yes records the challenge.
    pub(super) fn challenge_due(&mut self, vmac: Bip6Vmac, now: Instant) -> bool {
        let Some(entry) = self.entries.get_mut(&vmac) else {
            return false;
        };
        let due = entry
            .revalidated
            .is_none_or(|at| now.saturating_duration_since(at) >= CHALLENGE_HOLDOFF);
        if due {
            entry.revalidated = Some(now);
            entry.contested = false;
        }
        due
    }

    /// Whether `vmac` failed to resolve within [`UNREACHABLE_FOR`] of `now`.
    pub(super) fn is_unreachable(&mut self, vmac: Bip6Vmac, now: Instant) -> bool {
        match self.unreachable.get(&vmac) {
            Some(at) if now.saturating_duration_since(*at) < UNREACHABLE_FOR => true,
            Some(_) => {
                self.unreachable.remove(&vmac);
                false
            }
            None => false,
        }
    }

    /// Hold `vmac` as unreachable from `now`, evicting the oldest such VMAC
    /// when [`MAX_UNREACHABLE`] are held already.
    pub(super) fn mark_unreachable(&mut self, vmac: Bip6Vmac, now: Instant) {
        if !self.unreachable.contains_key(&vmac) && self.unreachable.len() >= MAX_UNREACHABLE {
            let oldest = self
                .unreachable
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(vmac, _)| *vmac);
            if let Some(oldest) = oldest {
                self.unreachable.remove(&oldest);
            }
        }
        self.unreachable.insert(vmac, now);
    }

    /// Move every time the table keeps `by` into the past, as if that long
    /// had gone by, so a test on real sockets needn't wait it out.
    #[cfg(test)]
    pub(super) fn backdate(&mut self, by: Duration) {
        let back = |at: &mut Instant| *at = at.checked_sub(by).unwrap_or(*at);
        for entry in self.entries.values_mut() {
            back(&mut entry.heard);
            entry.direct.iter_mut().for_each(back);
            entry.revalidated.iter_mut().for_each(back);
        }
        self.unreachable.values_mut().for_each(back);
    }

    /// How many peers the table maps.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    /// How many VMACs the table holds as unreachable.
    #[cfg(test)]
    pub(super) fn unreachable_len(&self) -> usize {
        self.unreachable.len()
    }

    /// Whether every index agrees with the entries: one owner, one place in
    /// its source's order and one place in the table's per peer.
    #[cfg(test)]
    pub(super) fn is_consistent(&self) -> bool {
        let listed: usize = self.by_source.values().map(BTreeMap::len).sum();
        self.owners.len() == self.entries.len()
            && self.order.len() == self.entries.len()
            && listed == self.entries.len()
            && self
                .by_source
                .iter()
                .all(|(source, peers)| peers.len() <= source.cap())
            && self.entries.iter().all(|(vmac, entry)| {
                entry.rank.0 == entry.direct.is_some()
                    && self.owners.get(&entry.addr) == Some(vmac)
                    && self.order.get(&entry.rank) == Some(vmac)
                    && self
                        .by_source
                        .get(&self.source(*entry.addr.ip()))
                        .is_some_and(|peers| peers.get(&entry.rank) == Some(vmac))
            })
    }
}
