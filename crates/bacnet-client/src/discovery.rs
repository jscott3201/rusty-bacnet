//! Device discovery table: the devices the client has heard, one row per
//! address, with an index from each Device instance to the addresses that
//! claim it.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;
use std::time::{Duration, Instant};

use bacnet_types::MacAddr;
use bacnet_types::constructed::BACnetAddress;
use bacnet_types::enums::Segmentation;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

/// The most rows the table holds, one per address, before an I-Am nobody
/// asked for is dropped. Answers to this client's own lookups have a reserve
/// above them (`reserve`, #2833).
pub(crate) const MAX_DEVICE_TABLE_ENTRIES: usize = 4096;

/// The clock the client ages rows by: Tokio's, which reads the system's
/// monotonic clock unless a test has paused it, so a test's virtual time
/// ages rows too.
pub(crate) use bacnet_transport::runtime_clock::now;

/// Information about a discovered BACnet device.
#[derive(Debug, Clone)]
pub struct DiscoveredDevice {
    /// The device's object identifier (always ObjectType::DEVICE).
    pub object_identifier: ObjectIdentifier,
    /// The MAC address from which the IAm was received: the device itself,
    /// or for a routed device the router it was heard through.
    pub mac_address: MacAddr,
    /// Maximum APDU length the device accepts.
    pub max_apdu_length: u32,
    /// Segmentation support level.
    pub segmentation_supported: Segmentation,
    /// Maximum segments the remote device accepts (None = unlimited/unspecified).
    pub max_segments_accepted: Option<u32>,
    /// Vendor identifier.
    pub vendor_id: u16,
    /// When the device was last heard from: its latest I-Am, or its latest
    /// answer to one of this client's confirmed requests.
    pub last_seen: Instant,
    /// When the device last announced itself at this address with an I-Am;
    /// `None` for a row registered by hand. An answer to a request doesn't
    /// move it, as it moves `last_seen`, so another device answering at a
    /// reused address doesn't keep the row's announcement young (#2560).
    pub last_announced: Option<Instant>,
    /// If this device is behind a router, the BACnet network number it resides on.
    pub source_network: Option<u16>,
    /// If this device is behind a router, its MAC address on the remote network.
    pub source_address: Option<MacAddr>,
}

impl DiscoveredDevice {
    /// True when this row represents a local peer: neither routing field is
    /// set. See the [`DeviceTable`] address-space invariant.
    pub fn is_local(&self) -> bool {
        self.source_network.is_none() && self.source_address.is_none()
    }

    /// Where the device answers, which identifies it in the [`DeviceTable`]:
    /// network 0 and `mac_address` for a local device, `source_network` and
    /// `source_address` for a routed one. `None` when the routing fields name
    /// no one station: only one of them is set, the network is 0 or 65535,
    /// or the remote MAC is empty.
    pub fn address(&self) -> Option<BACnetAddress> {
        Key::of(self).map(Key::address)
    }
}

/// Manual registration details for a known routed peer, for use with
/// [`crate::client::BACnetClient::add_routed_device`].
///
/// Everything a caller must supply so requests to the peer route correctly
/// and are sized by the peer's advertised limits rather than local defaults.
#[derive(Debug, Clone)]
pub struct RoutedDeviceConfig {
    /// Device instance number.
    pub instance: u32,
    /// MAC of the immediate-hop router (transport next hop, not peer identity).
    pub router_mac: Vec<u8>,
    /// Remote network number (SNET) the peer resides on.
    pub remote_network: u16,
    /// Peer's MAC on the remote network (SADR).
    pub remote_mac: Vec<u8>,
    /// The peer's advertised Max APDU Length Accepted.
    pub max_apdu_length: u32,
    /// The peer's advertised segmentation capability.
    pub segmentation_supported: Segmentation,
    /// The peer's Max Segments Accepted, if known (None = unspecified).
    pub max_segments_accepted: Option<u32>,
}

/// Provenance of a row's `Segmentation_Supported` value (Clause 12.11).
///
/// Only authoritative capability may drive a preflight refusal: a legacy
/// manual registration stores placeholder defaults that must not be mistaken
/// for a peer advertising NO_SEGMENTATION (#371).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeerSegmentation {
    /// The value is authoritative: learned from the peer's I-Am or explicitly
    /// supplied by a caller (`add_routed_device`, `DeviceTable::upsert`).
    Authoritative(Segmentation),
    /// The row stores manual placeholder defaults; capability is unknown.
    Placeholder,
}

#[derive(Debug)]
struct TableEntry {
    device: DiscoveredDevice,
    segmentation: PeerSegmentation,
    /// A local row that is local only because the client's network number
    /// said so (#2572): a routed row the number's learning folded in, or a
    /// relayed I-Am or routed registration naming that number. Direct
    /// evidence, an I-Am heard with no SNET, clears it; a change of number
    /// drops the rows that still carry it.
    by_number: bool,
    /// When the table first held a row at this address. A refresh, a new
    /// instance there or a new router keeps it; it ranks the paths the
    /// client checks (#2823).
    since: Instant,
}

/// A row's address: the network (0 for the local one) and the MAC there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    network: u16,
    mac: MacAddr,
}

impl Key {
    fn at(network: u16, mac: &[u8]) -> Self {
        Self {
            network,
            mac: MacAddr::from_slice(mac),
        }
    }

    /// The device's address, unless its routing fields name no one station:
    /// one of them alone, network 0 or 65535, or an empty remote MAC.
    fn of(device: &DiscoveredDevice) -> Option<Self> {
        match (device.source_network, &device.source_address) {
            (None, None) => Some(Self::at(0, &device.mac_address)),
            (Some(network @ 1..=0xFFFE), Some(mac)) if !mac.is_empty() => {
                Some(Self::at(network, mac))
            }
            _ => None,
        }
    }

    /// Sorts before every key, so `(instance, Key::lowest())` starts the
    /// instance's run of claims.
    fn lowest() -> Self {
        Self {
            network: 0,
            mac: MacAddr::new(),
        }
    }

    fn address(self) -> BACnetAddress {
        BACnetAddress {
            network_number: self.network,
            mac_address: self.mac,
        }
    }
}

/// Thread-safe device discovery table.
///
/// # Identity
///
/// A row is keyed by where the device answers: the network number, 0 for the
/// local network, and the MAC on that network. Hearing an address again
/// refreshes its row in place, whatever instance, capabilities or vendor it
/// now announces. A routed device's router MAC is how to reach its network,
/// kept on the row, and not part of the key, so the same MAC on two networks
/// is two devices.
///
/// # Routers
///
/// A routed row's router is the station its first I-Am came through, or the
/// one a registration names. Once a row is known, no later frame moves its
/// router (#2823): an I-Am naming the address through another station
/// changes nothing on the row and marks its path for the client's own
/// check. The row moves only when two checks about a minute apart each find
/// its Who-Is through the old router unanswered, nothing else carried back
/// through that router in between, and the same one other router alone
/// answering its router-discovery query. [`upsert`](Self::upsert) and
/// `add_routed_device` set the router they are given, at once.
///
/// What stays open to any station on the link: a row's first sight, also
/// after a row ages out ([`purge_stale`](Self::purge_stale)), takes the
/// station its I-Am came through; and since any station can answer a
/// broadcast router query, one that answers alone in two windows a minute
/// apart while the old router and its devices stay silent through both is
/// taken. A router's answer the link or the transport dropped before the
/// network layer's control queue is not seen as lost. Two kinds of frame
/// can keep a path without coming from its router, though never move one:
/// an answer the transaction matching accepted, and on B/IP a forwarded
/// frame whose origin a BBMD gives as the router's (#2829). Confirming a
/// device before a write is #2824. The network number a Network-Number-Is
/// teaches folds rows too.
///
/// An index maps each Device instance to the addresses whose rows claim it.
/// Two or more addresses can claim one instance, and every one keeps its row:
/// each stays reachable by its address, and a lookup by that instance
/// ([`find`](Self::find)) refuses with [`Error::AmbiguousDevice`]. The
/// ambiguity ends when only one claimant is left, because a row aged out
/// ([`purge_stale`](Self::purge_stale)) or its address announced another
/// instance.
///
/// The table holds at most 4,096 rows, one per address: an instance two
/// addresses claim takes two. A new address beyond that is dropped, an
/// I-Am's as well as a registration's, which the client's `add_device` and
/// `add_routed_device` then refuse (#3248); a known address is still
/// refreshed.
///
/// 1,024 more rows are kept for the devices a client asks for by their
/// instance (#2833): with 4,096 held, an I-Am for an instance the client
/// named alone in a Who-Is within the last 30 seconds still takes a row, at
/// most four addresses for each such Who-Is, and at most 256 instances at
/// once. So a station that fills the table can't stop those lookups. A
/// Who-Is for a range of instances, or for every device, finds no new
/// device then. No row in use gives way to another, and once a row goes the
/// rows left count against the 4,096 first.
///
/// # Address-space invariant
///
/// A row is *routed* when it carries routed-source identity (`source_network`
/// and `source_address`, per Clause 6.2.2 the original source SNET/SADR); its
/// `mac_address` is then only the immediate-hop router, shared by every peer
/// behind that router. A row is *local* only when it is unambiguously local:
/// both routing fields are `None`. A device whose routing fields name no one
/// station ([`DiscoveredDevice::address`] is `None`) has no row: the table
/// doesn't store it.
///
/// # Capability provenance
///
/// Each row records whether its `segmentation_supported` is authoritative
/// (an I-Am, explicit [`upsert`][DeviceTable::upsert], or
/// `add_routed_device`) or a legacy placeholder (`add_device`). Provenance
/// lives in the same table entry as the device data, so it stays coherent
/// across insert, update, purge, and clear.
#[derive(Debug, Default)]
pub struct DeviceTable {
    rows: BTreeMap<Key, TableEntry>,
    /// Every row's instance and address, so the rows that claim one
    /// instance are found without a scan.
    claims: BTreeSet<(u32, Key)>,
    /// The paths a routed I-Am through another station than their rows'
    /// router marked, waiting for the client's check, with their pacing
    /// (#2823).
    route_paths: routes::RoutePaths,
    /// The instances the client asked for by a Who-Is of their own, whose
    /// answers may take rows above [`MAX_DEVICE_TABLE_ENTRIES`] (#2833).
    lookups: reserve::Lookups,
}

/// Where a row [`DeviceTable::insert`] stores comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The device's own I-Am, which may answer a lookup of the client's.
    IAm,
    /// The application's registration.
    Registration,
}

/// What an I-Am or a registration did to the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    /// A row for a new address.
    Inserted,
    /// The address's row, refreshed: the same instance.
    Updated,
    /// The address announced another instance: one device at the address
    /// took the place of another, whose row is [`Heard::replaced`].
    Replaced,
    /// Not stored, for want of room: the table is full and holds no row for
    /// the device's address.
    NoRoom,
    /// Not stored: the device's routing fields name no one station.
    NoAddress,
    /// Not stored: a routed I-Am naming a known address through another
    /// station than the router its row names. The row stays as it was, and
    /// the I-Am waits as a cue for the client's check of the path (#2823).
    /// Never a registration's: it sets the router it names.
    Held,
}

/// [`DeviceTable::heard`]'s outcome.
#[derive(Debug)]
pub(crate) struct Heard {
    pub(crate) change: Change,
    /// The row a [`Change::Replaced`] took the place of.
    pub(crate) replaced: Option<DiscoveredDevice>,
    /// Instances whose claimants changed while two or more claimed them,
    /// before or after the change.
    pub(crate) contested: Vec<u32>,
}

/// [`DeviceTable::purge_stale_collect`]'s outcome.
#[derive(Debug, Default)]
pub(crate) struct Purged {
    /// The rows removed.
    pub(crate) lost: Vec<DiscoveredDevice>,
    /// Instances two or more addresses claimed before the purge, of which it
    /// removed at least one.
    pub(crate) contested: Vec<u32>,
}

impl DeviceTable {
    /// Create an empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert a device, or refresh the row at its address.
    ///
    /// The row's `segmentation_supported` is treated as authoritative
    /// capability (explicit configuration); see `PeerSegmentation`. A row
    /// another address holds for the same instance stays, and the instance
    /// is then ambiguous. A device with no address
    /// ([`DiscoveredDevice::address`]), or a new address once the table is
    /// full ([`is_full`](Self::is_full)), is not stored.
    pub fn upsert(&mut self, device: DiscoveredDevice) {
        let _ = self.register(device);
    }

    /// [`upsert`](Self::upsert), saying what it did, so a registration the
    /// table had no room for doesn't pass for a stored one (#3248).
    pub(crate) fn register(&mut self, device: DiscoveredDevice) -> Change {
        self.registered_router(&device);
        let segmentation = PeerSegmentation::Authoritative(device.segmentation_supported);
        self.insert(device, segmentation, false, Source::Registration)
            .change
    }

    /// [`register`](Self::register) a local row that is local only because
    /// the client's network number says so: a routed registration naming
    /// that number (#2572).
    pub(crate) fn register_by_number(&mut self, device: DiscoveredDevice) -> Change {
        let segmentation = PeerSegmentation::Authoritative(device.segmentation_supported);
        self.insert(device, segmentation, true, Source::Registration)
            .change
    }

    /// Ingest a device heard in an I-Am: [`upsert`](Self::upsert), saying
    /// what changed, unless it names a routed row through another router,
    /// which it leaves as it was ([`Change::Held`]).
    pub(crate) fn heard(&mut self, device: DiscoveredDevice) -> Heard {
        if self.held_route(&device) {
            return Heard {
                change: Change::Held,
                replaced: None,
                contested: Vec::new(),
            };
        }
        let segmentation = PeerSegmentation::Authoritative(device.segmentation_supported);
        self.insert(device, segmentation, false, Source::IAm)
    }

    /// [`heard`](Self::heard) for a relayed I-Am that names the client's own
    /// network, so lands on a local row by the number alone (#2572).
    pub(crate) fn heard_by_number(&mut self, device: DiscoveredDevice) -> Heard {
        let segmentation = PeerSegmentation::Authoritative(device.segmentation_supported);
        self.insert(device, segmentation, true, Source::IAm)
    }

    /// [`register`](Self::register) a device whose capability fields are
    /// manual placeholders rather than learned or explicitly supplied values
    /// (legacy `add_device`). Its `segmentation_supported` must never drive
    /// a capability decision (#371).
    pub(crate) fn register_placeholder(&mut self, device: DiscoveredDevice) -> Change {
        let placeholder = PeerSegmentation::Placeholder;
        self.insert(device, placeholder, false, Source::Registration)
            .change
    }

    /// Store `device`. `by_number` says the row is local by the network
    /// number alone: a refresh keeps that only while no direct evidence
    /// comes, and another instance at the address takes this one's. A new
    /// address with the ordinary rows taken is stored only when `source` is
    /// an I-Am the client asked for and the reserve has a row for it.
    fn insert(
        &mut self,
        device: DiscoveredDevice,
        segmentation: PeerSegmentation,
        by_number: bool,
        source: Source,
    ) -> Heard {
        let mut heard = Heard {
            change: Change::NoAddress,
            replaced: None,
            contested: Vec::new(),
        };
        let Some(key) = Key::of(&device) else {
            return heard;
        };
        let instance = device.object_identifier.instance_number();
        let mut entry = TableEntry {
            device,
            segmentation,
            by_number,
            since: now(),
        };
        let held = self.rows.len();
        let full = held >= MAX_DEVICE_TABLE_ENTRIES;
        let previous = match self.rows.get_mut(&key) {
            Some(row) => {
                let same = row.device.object_identifier.instance_number() == instance;
                entry.by_number = by_number && (row.by_number || !same);
                entry.since = row.since;
                let old = std::mem::replace(row, entry).device;
                let previous = old.object_identifier.instance_number();
                if same {
                    heard.change = Change::Updated;
                    return heard;
                }
                heard.change = Change::Replaced;
                heard.replaced = Some(old);
                self.claims.remove(&(previous, key.clone()));
                Some(previous)
            }
            None if full
                && !(source == Source::IAm && self.lookups.take(instance, held, now())) =>
            {
                heard.change = Change::NoRoom;
                return heard;
            }
            None => {
                self.rows.insert(key.clone(), entry);
                heard.change = Change::Inserted;
                None
            }
        };
        self.claims.insert((instance, key));
        // The address moved to `instance`: a contest it left ends or shrinks,
        // and one it joined begins or grows.
        if let Some(previous) = previous
            && self.claims_of(previous).next().is_some()
        {
            heard.contested.push(previous);
        }
        if self.claims_of(instance).nth(1).is_some() {
            heard.contested.push(instance);
        }
        heard
    }

    /// The addresses that claim `instance`, in order.
    fn claims_of(&self, instance: u32) -> impl Iterator<Item = &Key> + '_ {
        let end = match instance.checked_add(1) {
            Some(next) => Bound::Excluded((next, Key::lowest())),
            None => Bound::Unbounded,
        };
        self.claims
            .range((Bound::Included((instance, Key::lowest())), end))
            .map(|(_, key)| key)
    }

    /// Every row, ordered by network number and then MAC.
    pub fn all(&self) -> Vec<DiscoveredDevice> {
        self.rows.values().map(|e| e.device.clone()).collect()
    }

    /// The row at `mac` on `network`: network 0 is the local network, where
    /// `mac` is the device's own; on a remote network it is the device's
    /// MAC there (SADR), never the router's.
    pub fn get(&self, network: u16, mac: &[u8]) -> Option<&DiscoveredDevice> {
        self.entry(network, mac).map(|e| &e.device)
    }

    /// The entry at `mac` on `network`. A few rows, as a small site or a
    /// client naming its devices by address holds, are scanned, which costs
    /// less on the request path than building a key to search with.
    fn entry(&self, network: u16, mac: &[u8]) -> Option<&TableEntry> {
        const SCANNED: usize = 4;
        if self.rows.len() <= SCANNED {
            return self
                .rows
                .iter()
                .find(|(key, _)| key.network == network && key.mac.as_slice() == mac)
                .map(|(_, entry)| entry);
        }
        self.rows.get(&Key::at(network, mac))
    }

    /// The rows that claim `instance`, ordered by address: none, one, or
    /// more when the instance is ambiguous.
    pub fn claiming(&self, instance: u32) -> impl Iterator<Item = &DiscoveredDevice> + '_ {
        self.claims_of(instance)
            .filter_map(|key| self.rows.get(key).map(|e| &e.device))
    }

    /// The one row that claims `instance`, or `Ok(None)` when no row does.
    ///
    /// # Errors
    ///
    /// [`Error::AmbiguousDevice`], naming every claimant's address, when two
    /// or more rows claim it.
    pub fn find(&self, instance: u32) -> Result<Option<&DiscoveredDevice>, Error> {
        let mut claims = self.claims_of(instance);
        let Some(first) = claims.next() else {
            return Ok(None);
        };
        if claims.next().is_none() {
            return Ok(self.rows.get(first).map(|e| &e.device));
        }
        Err(Error::AmbiguousDevice {
            instance,
            candidates: self
                .claims_of(instance)
                .cloned()
                .map(Key::address)
                .collect(),
        })
    }

    /// The row at `mac` on `network`, as [`get`](Self::get) finds it, with
    /// its segmentation provenance: request sizing reads both under one
    /// borrow, so they come from the same row.
    pub(crate) fn peer(
        &self,
        network: u16,
        mac: &[u8],
    ) -> Option<(&DiscoveredDevice, PeerSegmentation)> {
        self.entry(network, mac)
            .map(|e| (&e.device, e.segmentation))
    }

    /// The device at `mac` on `network` answered a confirmed request: its
    /// row's age starts again, so a device that keeps answering is not
    /// purged for want of an I-Am.
    pub(crate) fn answered(&mut self, network: u16, mac: &[u8]) {
        if let Some(entry) = self.rows.get_mut(&Key::at(network, mac)) {
            entry.device.last_seen = entry.device.last_seen.max(now());
        }
    }

    /// Clear all entries. The instances asked for stay noted: their
    /// answers may still be on the way.
    pub fn clear(&mut self) {
        self.rows.clear();
        self.claims.clear();
        self.route_paths = routes::RoutePaths::default();
    }

    /// Number of rows, one per address.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether the table holds 4,096 rows or more: an I-Am from an address
    /// it holds no row for is dropped, unheard, until rows go, unless its
    /// instance is one the client asked for alone in a Who-Is and one of
    /// the rows kept for those answers is left (see [`DeviceTable`]).
    pub fn is_full(&self) -> bool {
        self.rows.len() >= MAX_DEVICE_TABLE_ENTRIES
    }

    /// Whether the table is empty.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Remove entries whose `last_seen` is older than `max_age`.
    pub fn purge_stale(&mut self, max_age: Duration) {
        let _ = self.purge_stale_at(now(), max_age);
    }

    pub(crate) fn purge_stale_collect(&mut self, max_age: Duration) -> Purged {
        self.purge_stale_at(now(), max_age)
    }

    fn purge_stale_at(&mut self, now: Instant, max_age: Duration) -> Purged {
        let stale: Vec<Key> = self
            .rows
            .iter()
            .filter(|(_, entry)| {
                now.checked_duration_since(entry.device.last_seen)
                    .is_some_and(|age| age > max_age)
            })
            .map(|(key, _)| key.clone())
            .collect();
        let mut purged = Purged::default();
        for key in stale {
            let Some(entry) = self.rows.remove(&key) else {
                continue;
            };
            let instance = entry.device.object_identifier.instance_number();
            self.claims.remove(&(instance, key));
            if self.claims_of(instance).next().is_some() && !purged.contested.contains(&instance) {
                purged.contested.push(instance);
            }
            purged.lost.push(entry.device);
        }
        purged
    }
}

#[path = "discovery_localize.rs"]
mod localize;
pub(crate) use localize::Folded;

#[path = "discovery_reserve.rs"]
mod reserve;

#[path = "discovery_routes.rs"]
mod routes;
pub(crate) use routes::{Checked, PathKey, Strike};
#[cfg(test)]
pub(crate) use routes::{FIRST_HOLD, STRIKE_GAP};

#[cfg(test)]
#[path = "discovery_collision_tests.rs"]
mod discovery_collision_tests;

#[cfg(test)]
#[path = "discovery_tests.rs"]
mod tests;
