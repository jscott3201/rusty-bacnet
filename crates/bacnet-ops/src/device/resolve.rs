//! Making handles: from a target, an address, an instance or a discovery
//! result, and discovery by address.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use bacnet_client::client::DeviceEventKind;
use bacnet_client::discovery::DiscoveredDevice;
use bacnet_client::host::device_table_full_for;
use bacnet_services::who_is::DeviceInstanceRange;
use bacnet_transport::port::TransportPort;
use bacnet_transport::runtime_clock;
use bacnet_types::constructed::BACnetAddress;
use bacnet_types::error::Error;
use tokio::sync::broadcast::error::RecvError;

use super::follow::Joining;
use super::{Device, DeviceAddress, DeviceRef, Discovered, Duplicate, Pin};
use crate::client::{Client, Discover, ResolveScope, Scope, lock};
use crate::error::OpsError;
use crate::target::{Target, VmacLookup, bip6_vmac, check_local_mac, parse_target_on};

/// How long the one Who-Is for an instance no address claims listens on
/// past the first answer, for a second device claiming it too (within the
/// resolve wait), and how long the answers to one sent while claims exist
/// already are given before they are asked (#2824). Two devices answer one Who-Is moments apart, not
/// together: a few milliseconds apart on an IP link, but on an MS/TP trunk
/// each answers only when the token reaches it, which on a slow or busy
/// trunk is hundreds of milliseconds. Half a second keeps a handle's first
/// lookup quick while hearing a duplicate on all but the slowest trunks;
/// one heard later still shows in the table, as a duplicate.
pub(super) const SETTLE: Duration = Duration::from_millis(500);

impl<T: TransportPort + 'static> Client<T> {
    /// A handle on the device `target` names ([`DeviceRef`]); see the
    /// [module docs](crate::device) for the rules.
    ///
    /// # Errors
    ///
    /// A target the grammar refuses on this transport, a local address its
    /// link can't reach, or a B/IPv6 socket address on another link
    /// ([`OpsError::Parse`]); an instance two or more addresses claim
    /// ([`OpsError::Ambiguous`]); and an instance no address answered for,
    /// a remote address with no router known, or a B/IPv6 socket address
    /// whose node doesn't say its VMAC ([`OpsError::UnknownDevice`]).
    ///
    /// With the client's discovery table full (4,096 addresses), an address
    /// on this network needs no row and works as ever. A remote address
    /// does: its row names its router. One without a row is looked for, and
    /// when its answer may have been dropped for want of room this fails as
    /// [`OpsError::NoRoomForRoute`] (#3248); an instance may fail as
    /// [`OpsError::TableFull`].
    pub async fn device<'a>(
        &self,
        target: impl Into<DeviceRef<'a>>,
    ) -> Result<Device<T>, OpsError> {
        self.sweep();
        match target.into() {
            DeviceRef::Text(text) => {
                let transport = self.low_level().transport();
                let parse = |reason| OpsError::parse("target", text, reason);
                match parse_target_on(transport, text).map_err(parse)? {
                    Target::Mac(mac) => self.at(local(&mac).map_err(parse)?).await,
                    Target::RoutedMac {
                        dnet,
                        mac,
                        one_station,
                    } => {
                        let address = if one_station {
                            DeviceAddress::marked(dnet, &mac)
                        } else {
                            // On this client's own network the MAC is a
                            // local one: say why the link refuses it, and
                            // suggest no mark, which lifts nothing there.
                            let own = self.low_level().network_number();
                            DeviceAddress::new(dnet, &mac).map_err(|why| match own {
                                Some(own) if own == dnet => {
                                    DeviceAddress::new(0, &mac).err().unwrap_or(why)
                                }
                                _ => why,
                            })
                        };
                        self.at(address.map_err(parse)?).await
                    }
                    Target::Bip6(peer) => {
                        let vmac = bip6_vmac(transport, peer).await.map_err(|why| match why {
                            VmacLookup::NoAnswer { .. } => OpsError::UnknownDevice {
                                target: text.to_string(),
                                asked: None,
                            },
                            why => parse(why.to_string()),
                        })?;
                        self.at(local(&vmac).map_err(parse)?).await
                    }
                    Target::Instance(instance) => self.following(instance, None).await,
                    Target::Routed { dnet, instance } => self.following(instance, Some(dnet)).await,
                }
            }
            DeviceRef::Instance(instance) => self.following(instance, None).await,
            DeviceRef::Address(address) => self.at(address).await,
            DeviceRef::Found(found) => Ok(self.pinned(found.address.clone(), found.instance)),
            DeviceRef::Entry(entry) => {
                let address = DeviceAddress::of(entry).ok_or_else(|| OpsError::UnknownDevice {
                    target: entry.object_identifier.instance_number().to_string(),
                    asked: None,
                })?;
                Ok(self.pinned(address, entry.object_identifier.instance_number()))
            }
        }
    }

    /// A handle pinned to `address`, knowing `instance`.
    fn pinned(&self, address: DeviceAddress, instance: u32) -> Device<T> {
        Device {
            client: self.clone(),
            pin: Pin::At(address),
            instance: Some(instance),
        }
    }

    /// A handle pinned to `address`, with the instance the discovery table
    /// holds for it. An address on this client's own network is the local
    /// station at its MAC, which the link must be able to reach. A remote
    /// address without a row is looked for first ([`Self::find_station`]).
    async fn at(&self, address: DeviceAddress) -> Result<Device<T>, OpsError> {
        let address = self.localized(address);
        // A marked address lifts nothing on this client's own network,
        // where the station is on this link and the link judges its MAC
        // (#2738).
        if address.is_one_station() && Some(address.network()) == self.low_level().network_number()
        {
            let shown = address.to_string();
            return Err(OpsError::parse(
                "address",
                &shown,
                format!(
                    "network {} is this client's own network, so the station is on this link \
                     and ':{}' lifts nothing there; its MAC is judged by the link",
                    address.network(),
                    crate::target::ONE_STATION_SUFFIX
                ),
            ));
        }
        if address.is_local() {
            let shown = address.styled(self.address_style());
            check_local_mac(self.low_level().transport(), address.mac(), &shown)
                .map_err(|reason| OpsError::parse("address", &shown, reason))?;
        }
        let mut row = address.row(self.low_level()).await;
        if row.is_none() && !address.is_local() {
            row = Some(self.find_station(&address, None).await?);
        }
        Ok(Device {
            client: self.clone(),
            instance: row.map(|row| row.object_identifier.instance_number()),
            pin: Pin::At(address),
        })
    }

    /// Whether a lookup by `address` (a handle made from it, or a routed
    /// request with no router named) found no answer from the station to
    /// either Who-Is within the last [`MISS_MEMORY`](super::MISS_MEMORY).
    /// For a caller that fails at once instead of asking again; a handle
    /// made from the address asks again whatever this says.
    ///
    /// A lookup whose answer the full discovery table may have dropped
    /// counts only while the table stays full
    /// ([`BACnetClient::device_table_full`](bacnet_client::client::BACnetClient::device_table_full)):
    /// with room again, the station is worth asking at once (#3248). Any
    /// station's I-Am dropped during the lookup counts as that, as the
    /// client can't tell whose answer is missing: near the table's limit,
    /// where it is full for a moment at a time, a silent station can so be
    /// asked again by each call.
    /// [`answer_dropped_recently`](Self::answer_dropped_recently) tells the
    /// two misses apart.
    pub fn unanswered_recently(&self, address: &DeviceAddress) -> bool {
        let known = self.recent_miss(address);
        known.silent && (!known.dropped || self.low_level().device_table_full())
    }

    /// Whether the discovery table dropped an I-Am for want of room, the
    /// station's own or another's, during the last lookup by `address` that
    /// found no answer, within the last [`MISS_MEMORY`](super::MISS_MEMORY):
    /// such a station may have answered, one with `false` here didn't as far
    /// as the client heard (#3248). It says what that lookup met, whether
    /// or not the table is full now. For the text of a caller that fails on
    /// [`unanswered_recently`](Self::unanswered_recently).
    pub fn answer_dropped_recently(&self, address: &DeviceAddress) -> bool {
        self.recent_miss(address).dropped
    }

    /// What the client remembers now of the station at `address`.
    fn recent_miss(&self, address: &DeviceAddress) -> super::misses::Known {
        let address = self.localized(address.clone());
        lock(&self.shared.station_misses).get(&address, tokio::time::Instant::now())
    }

    /// `address` as the discovery table and the gates key it: one on this
    /// client's own network is the local station at its MAC, once the
    /// client knows the network's number. Until then the two stay apart.
    /// Applied wherever an address is used, not only when a handle is
    /// made, so a handle made before the number was learned keys as the
    /// local station once it is.
    pub(super) fn localized(&self, address: DeviceAddress) -> DeviceAddress {
        address.localized(self.low_level().network_number())
    }

    /// `network` as the discovery table numbers it: this client's own
    /// network, once known, is the local one (0).
    pub(super) fn scope(&self, network: Option<u16>) -> Option<u16> {
        let own = self.low_level().network_number();
        network.map(|network| if Some(network) == own { 0 } else { network })
    }

    /// A handle following `instance` (on `named` when the target names a
    /// network, network 0 for this client's own), placed where a device
    /// confirmed the instance to the client's own question (#2824): where
    /// the handles already following it are, once confirmed there and
    /// still the instance's ([`Client::joining`]); otherwise where its
    /// claims, asked after one Who-Is for it unless a row registered by
    /// hand claims it, say it is ([`Client::resolve_claims`]), for a lone
    /// claim provisionally ([`Client::provisional`]). One resolution of an
    /// instance runs at a time. A new handle never moves the handles
    /// already following it: placed elsewhere than they are, it fails as
    /// [`OpsError::NotConfirmed`] naming where they are, and a read through
    /// them moves them (#2795).
    async fn following(&self, instance: u32, named: Option<u16>) -> Result<Device<T>, OpsError> {
        let network = self.scope(named);
        let key = (network, instance);
        let since = std::time::Instant::from(tokio::time::Instant::now());
        let mut turn = self.resolving(key).await;
        let at = match self.joining(key).await {
            Joining::Join(at) => at,
            Joining::Ask(live) => {
                let (address, asked) = self
                    .resolve_claims((key, named), live, (&mut turn, since))
                    .await?;
                let provisional = self.provisional(instance, &address, &asked, since).await;
                self.place_confirmed(key, address, &asked, provisional)?
            }
        };
        drop(turn);
        Ok(Device {
            client: self.clone(),
            // As named: the follow key localizes it where it is used.
            pin: Pin::Follows {
                instance,
                network: named,
                at,
            },
            instance: Some(instance),
        })
    }

    /// The addresses whose rows claim `instance`, on `network` when one is
    /// named, ordered by address. A station on this client's own network
    /// is the local one, once the number is known: a routed row for it the
    /// table hasn't folded yet is no second claim.
    pub(super) async fn claims(&self, instance: u32, network: Option<u16>) -> Vec<DeviceAddress> {
        let own = self.low_level().network_number();
        let mut claims: Vec<DeviceAddress> = match self.low_level().get_device(instance).await {
            Ok(found) => found
                .as_ref()
                .and_then(DeviceAddress::of)
                .into_iter()
                .collect(),
            Err(Error::AmbiguousDevice { candidates, .. }) => candidates
                .iter()
                .filter_map(|c| DeviceAddress::new(c.network_number, &c.mac_address).ok())
                .collect(),
            Err(_) => Vec::new(),
        };
        for claim in &mut claims {
            *claim = claim.clone().localized(own);
        }
        claims.sort();
        claims.dedup();
        if let Some(network) = self.scope(network) {
            claims.retain(|address| address.network() == network);
        }
        claims
    }

    /// The device claiming `instance` that answers one Who-Is for it, to
    /// the network the target `named` (this client's own as a local
    /// broadcast) and to this clone's [`resolve_scope`](Self::resolve_scope)
    /// otherwise, listening past its answer for a second as long as
    /// [`settle_time`](Self::settle_time) says. A miss
    /// names the target as written and says where it asked: the network
    /// named, or the resolve scope.
    pub(super) async fn find_instance(
        &self,
        instance: u32,
        named: Option<u16>,
    ) -> Result<DiscoveredDevice, OpsError> {
        let range = DeviceInstanceRange::single(instance)?;
        let own = self.low_level().network_number();
        let network = self.scope(named);
        let sent_to = network.map_or(self.resolve_scope(), ResolveScope::on);
        let settle = self.settle_time(network, &[]);
        let found = self
            .wait_for(&sent_to.into(), Some(range), settle, |row| {
                row.object_identifier.instance_number() == instance
                    && network.is_none_or(|n| {
                        DeviceAddress::of(row)
                            .is_some_and(|address| address.localized(own).network() == n)
                    })
            })
            .await?;
        found.ok_or_else(|| self.missing(instance, named))
    }

    /// The error for `instance` (named on `named`) that no address claims
    /// after the Who-Is for it, naming the target as written and saying
    /// where it asked, if it did.
    pub(super) fn missing(&self, instance: u32, named: Option<u16>) -> OpsError {
        let sent_to = self
            .scope(named)
            .map_or(self.resolve_scope(), ResolveScope::on);
        let asked = named.map_or(sent_to, ResolveScope::Network);
        let sent = self.resolve_wait().is_some();
        match OpsError::from(unknown(instance, named)) {
            OpsError::UnknownDevice { target, .. } => OpsError::UnknownDevice {
                target,
                asked: sent.then(|| asked.into()),
            },
            other => other,
        }
    }

    /// The row of the station at the remote `address`, once it answers,
    /// optionally limited to `range`. The first Who-Is is addressed to the
    /// station (#2599). With no answer in the resolve wait, one Who-Is goes
    /// to its network, and only an I-Am from the station's own address is
    /// taken: an MS/TP slave behind a slave proxy is answered for only that
    /// way (Clause 16.10.2). A station found so is remembered
    /// ([`StationMisses`](super::StationMisses)), and its next lookup asks
    /// its network at once. Nothing goes further, and never globally.
    ///
    /// The row is the answer, so a full table may drop it. A lookup during
    /// which an I-Am was dropped says so ([`OpsError::NoRoomForRoute`],
    /// #3248) in place of calling the station silent, and
    /// [`Device::failed_at`] tells it later from the miss. For a `range`,
    /// one followed instance, the table keeps room (#2833), so only a drop
    /// with none of that left counts. A Who-Is that can't be sent ends the
    /// lookup with the link's own error, and is no miss.
    pub(super) async fn find_station(
        &self,
        address: &DeviceAddress,
        range: Option<DeviceInstanceRange>,
    ) -> Result<DiscoveredDevice, OpsError> {
        let unknown = |asked| OpsError::UnknownDevice {
            target: address.to_string(),
            asked,
        };
        if self.resolve_wait().is_none() {
            return Err(unknown(None));
        }
        let station = Scope::Directed(address.clone().into());
        let is_station = |row: &DiscoveredDevice| {
            let low = self.low_level();
            match DeviceAddress::of(row) {
                Some(at) => station.covers(&at, low.network_number(), &low.local_networks()),
                // A row at a MAC the one-station mark lifts has no
                // `DeviceAddress` (an I-Am can't mark itself), but the
                // station an operator marked is that row (#2738).
                None => row.address().is_some_and(|at| {
                    address.is_one_station()
                        && at.network_number == address.network()
                        && at.mac_address.as_slice() == address.mac()
                }),
            }
        };
        let (drops, since) = (self.device_table_drops(), runtime_clock::now());
        let misses = &self.shared.station_misses;
        let known = lock(misses).get(address, tokio::time::Instant::now());
        if !known.network_form
            && let Some(row) = self
                .wait_for(&station, range, Duration::ZERO, is_station)
                .await?
        {
            lock(misses).forget(address);
            return Ok(row);
        }
        let network = Scope::Network(address.network());
        let found = self
            .wait_for(&network, range, Duration::ZERO, is_station)
            .await?;
        let now = tokio::time::Instant::now();
        // Any I-Am's drop since the first Who-Is may be the station's own
        // (#3253), unless the table had room for that one; with none, it
        // answered nothing the client heard.
        let dropped = self.device_table_drops() != drops
            && range.is_none_or(|one| device_table_full_for(self.low_level(), one.low(), since));
        if found.is_some() {
            lock(misses).answered_network_form(address.clone(), now);
        } else {
            // Which form the station answers stays known: one lost I-Am
            // from a proxied slave must not send it back to the
            // station-addressed form.
            lock(misses).went_silent(address.clone(), now, dropped);
        }
        found.ok_or_else(|| match dropped {
            true => OpsError::NoRoomForRoute {
                address: address.clone(),
            },
            false => unknown(Some(network)),
        })
    }

    /// Send one Who-Is to `asked` for `range`, and wait
    /// up to [`resolve_wait`](Self::resolve_wait) for a row `wanted` takes,
    /// then up to `settle` more, within that wait, for one at another
    /// address, which ends the wait at once. The first such row; `None`
    /// when none came, or the client sends no Who-Is. A caller that wants
    /// every answer reads the table after.
    async fn wait_for(
        &self,
        asked: &Scope,
        range: Option<DeviceInstanceRange>,
        settle: Duration,
        wanted: impl Fn(&DiscoveredDevice) -> bool,
    ) -> Result<Option<DiscoveredDevice>, OpsError> {
        let Some(wait) = self.resolve_wait() else {
            return Ok(None);
        };
        // Subscribed before asking, so the answer can't slip in between.
        let mut events = self.device_events();
        let since = runtime_clock::now();
        self.who_is(asked, range).await?;
        let mut deadline = tokio::time::Instant::now() + wait;
        // Boxed, so that a lookup's future, which this is held in, stays small.
        let mut first: Option<Box<DiscoveredDevice>> = None;
        loop {
            let row = match tokio::time::timeout_at(deadline, events.recv()).await {
                Err(_) | Ok(Err(RecvError::Closed)) => return Ok(first.map(|row| *row)),
                Ok(Ok(event)) if event.kind != DeviceEventKind::Lost && wanted(&event.device) => {
                    event.device
                }
                Ok(Ok(_)) => continue,
                // Missed answers are in the table: the first, or a second
                // for the caller to read there. A row from before the
                // question answers nothing.
                Ok(Err(RecvError::Lagged(_))) => {
                    if first.is_some() {
                        return Ok(first.map(|row| *row));
                    }
                    let table = self.low_level().discovered_devices().await;
                    let mut answers = table.into_iter().filter(|row| announced(row, since));
                    match answers.find(|row| wanted(row)) {
                        Some(row) => row,
                        None => continue,
                    }
                }
            };
            match &first {
                None if settle.is_zero() => return Ok(Some(row)),
                None => {
                    deadline = deadline.min(tokio::time::Instant::now() + settle);
                    first = Some(Box::new(row));
                }
                Some(seen) if DeviceAddress::of(seen) != DeviceAddress::of(&row) => {
                    return Ok(first.map(|row| *row));
                }
                Some(_) => {}
            }
        }
    }

    /// Send the one Who-Is `request` describes, under the rate cap, and
    /// collect for its wait the devices that answer: one [`Discovered`]
    /// per address, flagged when another address claims its instance too.
    /// With no scope named ([`Discover::default`], [`Discover::local`]) the
    /// Who-Is is a local broadcast: no router passes it on.
    ///
    /// The answers are read from the client's discovery table, so a device
    /// it had no room for (4,096 addresses) isn't among them, and
    /// [`device_table_drops`](Self::device_table_drops) counts its answer
    /// (#3253). If that count moved from before this call to after it, the
    /// scan missed something. If it didn't, a device may still have been
    /// missed, as its answer can be lost on the way.
    ///
    /// ```no_run
    /// use std::net::Ipv4Addr;
    /// use bacnet_ops::{Client, Discover};
    /// # async fn example() -> Result<(), bacnet_ops::OpsError> {
    /// let client = Client::bip().interface(Ipv4Addr::new(192, 168, 1, 50)).connect().await?;
    /// for found in client.discover(Discover::local().range(1000..=2000)).await? {
    ///     println!("{} device {}", found.address, found.instance);
    /// }
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// Before anything is sent, [`OpsError::Parse`] for an instance range
    /// that is empty or past instance 4194303, or a scope that can't be
    /// sent (see [`Scope`]); then [`OpsError::Client`] for a send the link
    /// refused, when nothing is collected.
    pub async fn discover(&self, request: Discover) -> Result<Vec<Discovered>, OpsError> {
        let range = request.instances()?;
        let mut events = self.device_events();
        let since = runtime_clock::now();
        self.who_is(request.scope(), range).await?;
        let answered = |row: &DiscoveredDevice| {
            let instance = row.object_identifier.instance_number();
            let address = DeviceAddress::of(row).or_else(|| marked_answer(request.scope(), row))?;
            let low = self.low_level();
            let (own, local) = (low.network_number(), low.local_networks());
            (range.is_none_or(|r| r.contains(instance))
                && request.scope().covers(&address, own, &local))
            .then_some((address, instance))
        };
        let mut heard = BTreeSet::new();
        let deadline = tokio::time::Instant::now() + request.wait;
        loop {
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Err(_) | Ok(Err(RecvError::Closed)) => break,
                Ok(Ok(event)) if event.kind != DeviceEventKind::Lost => {
                    heard.extend(answered(&event.device));
                }
                Ok(Ok(_)) => {}
                // Missed answers are in the table: every row in range that
                // announced itself since counts.
                Ok(Err(RecvError::Lagged(_))) => {
                    let table = self.low_level().discovered_devices().await;
                    let fresh = table.iter().filter(|row| announced(row, since));
                    heard.extend(fresh.filter_map(answered));
                }
            }
        }
        let (own, table) = self.low_level().localized_device_snapshot();
        Ok(discovery_results(request.scope(), table, heard, own))
    }

    /// Every instance two or more addresses claim in the discovery table,
    /// in instance order. Sends nothing.
    pub async fn duplicates(&self) -> Vec<Duplicate> {
        let mut by_instance = std::collections::BTreeMap::<u32, Vec<DeviceAddress>>::new();
        for row in self.low_level().discovered_devices().await {
            if let Some(address) = DeviceAddress::of(&row) {
                let instance = row.object_identifier.instance_number();
                by_instance.entry(instance).or_default().push(address);
            }
        }
        by_instance
            .into_iter()
            .filter(|(_, addresses)| addresses.len() > 1)
            .map(|(instance, mut addresses)| {
                addresses.sort();
                Duplicate {
                    instance,
                    addresses,
                }
            })
            .collect()
    }
}

/// Join this call's answers to the final table with one local-number snapshot.
pub(super) fn discovery_results(
    scope: &Scope,
    table: Vec<DiscoveredDevice>,
    heard: BTreeSet<(DeviceAddress, u32)>,
    own: Option<u16>,
) -> Vec<Discovered> {
    let heard: BTreeSet<_> = heard
        .into_iter()
        .map(|(address, instance)| (address.localized(own), instance))
        .collect();
    let mut claims = BTreeMap::new();
    let stations: Vec<_> = table
        .into_iter()
        .filter_map(|entry| {
            let address = DeviceAddress::of(&entry).or_else(|| marked_answer(scope, &entry))?;
            let instance = entry.object_identifier.instance_number();
            *claims.entry(instance).or_insert(0usize) += 1;
            Some((address, instance, entry))
        })
        .collect();
    stations
        .into_iter()
        .filter_map(|(address, instance, entry)| {
            heard
                .contains(&(address.clone(), instance))
                .then(|| Discovered {
                    address,
                    instance,
                    duplicate: claims[&instance] > 1,
                    entry,
                })
        })
        .collect()
}

/// The local station at `mac`.
fn local(mac: &[u8]) -> Result<DeviceAddress, String> {
    DeviceAddress::local(mac)
}

/// Whether the device of `row` announced itself at or after `since`, a time
/// by the discovery table's clock.
fn announced(row: &DiscoveredDevice, since: std::time::Instant) -> bool {
    row.last_announced.is_some_and(|at| at >= since)
}

/// The ambiguity error for `instance`, naming every claimant.
pub(super) fn ambiguous(instance: u32, claims: &[DeviceAddress]) -> Error {
    Error::AmbiguousDevice {
        instance,
        candidates: claims.iter().map(BACnetAddress::from).collect(),
    }
}

/// The unknown-device error for `instance`, named as the caller did: with
/// the network the target named, or by the instance alone.
pub(super) fn unknown(instance: u32, network: Option<u16>) -> Error {
    Error::UnknownDevice {
        device: match network {
            Some(network) if network != 0 => format!("{network}:{instance}"),
            _ => instance.to_string(),
        },
    }
}

/// The marked address of `row`, an answer from a MAC the one-station mark
/// lifts, when `scope` is a directed Who-Is to exactly that station and the
/// caller marked it one station (#2738): the mark is the caller's word, not
/// the I-Am's, so any other answer from such a MAC stays unlisted.
fn marked_answer(scope: &Scope, row: &DiscoveredDevice) -> Option<DeviceAddress> {
    let Scope::Directed(station) = scope else {
        return None;
    };
    let (network, mac) = station.address();
    let at = row.address()?;
    (station.is_one_station() && at.network_number == network && at.mac_address.as_slice() == mac)
        .then(|| DeviceAddress::marked(network, mac).ok())
        .flatten()
}
