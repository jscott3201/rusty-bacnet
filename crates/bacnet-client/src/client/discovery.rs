use super::*;
use crate::discovery::{Change, MAX_DEVICE_TABLE_ENTRIES};
use bacnet_services::who_am_i::WhoAmIRequest;
use bacnet_services::who_has::{WhoHasObject, WhoHasRequest};
use bacnet_services::who_is::{DeviceInstanceRange, WhoIsRequest};
use std::ops::RangeInclusive;
use std::time::Instant;

/// The instance a Who-Is with `service_data` asks for alone: the discovery
/// table keeps room for the answers (#2833). `None` for one for a range or
/// for every device, and for data that isn't a Who-Is's.
pub(super) fn instance_alone(service_data: &[u8]) -> Option<u32> {
    let range = WhoIsRequest::decode(service_data).ok()?.range?;
    (range.low() == range.high()).then(|| range.low())
}

impl<T: TransportPort + 'static> BACnetClient<T> {
    /// The station the discovery table holds for `device_instance`, for any
    /// typed call: [`Station::Local`] at the row's MAC, or
    /// [`Station::Routed`] through the router the row's I-Am came through
    /// (#2588). A call by instance is this and the call:
    ///
    /// ```no_run
    /// # use bacnet_client::client::BACnetClient;
    /// # use bacnet_types::enums::{ObjectType, PropertyIdentifier};
    /// # use bacnet_types::primitives::ObjectIdentifier;
    /// # async fn example(client: &BACnetClient) -> Result<(), bacnet_types::error::Error> {
    /// let object = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1)?;
    /// let device = client.resolve_device(1234).await?;
    /// let ack = client
    ///     .read_property(&device, object, PropertyIdentifier::PRESENT_VALUE, None)
    ///     .await?;
    /// # Ok(()) }
    /// ```
    ///
    /// The lookup comes first, so its error comes before any the request's
    /// own checks would give.
    ///
    /// # Errors
    ///
    /// [`Error::AmbiguousDevice`] when two or more addresses claim the
    /// instance (the device's address names it then), and
    /// [`Error::UnknownDevice`] naming the instance when the table holds
    /// none (#1833): discover it first. Nothing is sent either way.
    ///
    /// # Snapshot
    ///
    /// The station is the row as it was under one [`DeviceTable`] lock,
    /// released before anything is sent. A request to it takes the row at
    /// its address again for the device's Max APDU and segmentation, so a
    /// table update in between can size the request by a newer row than
    /// the one that placed it; holding the lock across the request would
    /// serialize every request.
    pub async fn resolve_device(&self, device_instance: u32) -> Result<Station, Error> {
        let table = self.device_table.lock();
        let device = table
            .find(device_instance)?
            .ok_or_else(|| not_in_table(device_instance))?;
        Ok(Station::from(device))
    }

    // -----------------------------------------------------------------------
    // Discovery
    // -----------------------------------------------------------------------

    /// Send a Who-Is to `scope` to discover devices: [`Broadcast::Global`]
    /// reaches devices behind routers too, [`Broadcast::Local`] this
    /// network alone, [`Broadcast::Network`] one remote network.
    ///
    /// `range` limits the devices that answer to those whose instance lies
    /// in it; `None` asks every device. A [`DeviceInstanceRange`] holds both
    /// limits, low no greater than high, so the request can't carry one
    /// alone (Clause 16.10, #1483).
    ///
    /// With the discovery table full ([`Self::device_table_full`]), a
    /// Who-Is for a range of instances, or for every device, finds no
    /// device the table holds no row for. One for a single instance still
    /// does: the table keeps room for its answers for 30 seconds (#2833).
    /// [`Self::device_table_drops`] counts the answers dropped so: if it
    /// moved between just before the Who-Is and the end of the wait for its
    /// answers, the scan missed something. If it didn't, a device may still
    /// have been missed, as its answer can be lost on the way (#3253).
    ///
    /// The client's first Who-Is, of any scope, goes right after one
    /// What-Is-Network-Number while the client doesn't know its network's
    /// number (#2572): the answer lets a device a router relays back from
    /// this network be one device. A question that fails to send doesn't
    /// hold the Who-Is back. A client whose options leave the asking to the
    /// application, or give the number, sends the Who-Is alone
    /// ([`ClientOptions::with_network_number`], #3157).
    pub async fn who_is(
        &self,
        scope: Broadcast,
        range: Option<DeviceInstanceRange>,
    ) -> Result<(), Error> {
        self.tell_all(scope, WhoIsRequest { range }).await
    }

    /// Send one Who-Is to `to`, limited to `range` as in [`Self::who_is`].
    /// A remote station's network and MAC are carried in the NPDU. An
    /// explicit or learned router receives it by unicast. Without a known
    /// router it goes onto the local link by broadcast, still addressed to
    /// that one remote station.
    pub async fn who_is_directed(
        &self,
        to: &(impl ToStation + ?Sized),
        range: Option<DeviceInstanceRange>,
    ) -> Result<(), Error> {
        self.tell(to, WhoIsRequest { range }).await
    }

    /// Send a Who-Has to `scope` to find an object by identifier or name,
    /// asking the devices in `range`, or every device for `None` (Clause
    /// 16.9, #1483). [`Broadcast::Global`] reaches devices behind routers
    /// too.
    pub async fn who_has(
        &self,
        scope: Broadcast,
        object: WhoHasObject,
        range: Option<DeviceInstanceRange>,
    ) -> Result<(), Error> {
        self.tell_all(scope, WhoHasRequest { range, object }).await
    }

    /// Send a Who-Has to the station `to` alone, as [`Self::who_has`]
    /// does to a scope.
    pub async fn who_has_directed(
        &self,
        to: &(impl ToStation + ?Sized),
        object: WhoHasObject,
        range: Option<DeviceInstanceRange>,
    ) -> Result<(), Error> {
        self.tell(to, WhoHasRequest { range, object }).await
    }

    /// Send a Who-Am-I to `scope` (Clause 16.11): this device asks to be
    /// given an identity, naming itself by the vendor, model name and
    /// serial number in `request`, which should be its Device object's.
    /// A model name or serial number that can't be encoded fails before
    /// anything is sent.
    ///
    /// Each call sends one; pacing repeats is the caller's. The standard
    /// lets a device send a Who-Am-I at any time but not repeat it more
    /// often than once in five minutes, unless it answers a Who-Is or an
    /// operator asks for it (Clause 16.11.2).
    pub async fn who_am_i(&self, scope: Broadcast, request: &WhoAmIRequest) -> Result<(), Error> {
        self.tell_all(scope, request).await
    }

    /// Send a Who-Am-I to the station `to` alone, as [`Self::who_am_i`]
    /// does to a scope: to answer a Who-Is from it, say.
    pub async fn who_am_i_directed(
        &self,
        to: &(impl ToStation + ?Sized),
        request: &WhoAmIRequest,
    ) -> Result<(), Error> {
        self.tell(to, request).await
    }

    /// Get a snapshot of all discovered devices, one per address, ordered by
    /// network number and then MAC. An instance two addresses claim is
    /// listed twice.
    pub async fn discovered_devices(&self) -> Vec<DiscoveredDevice> {
        self.device_table.lock().all()
    }

    /// Snapshot the discovered stations using the current local network number.
    /// The returned number is the one used to place the rows. A routed copy
    /// from that network appears at its local MAC. When a local row already
    /// exists there it wins, except that an announced or explicitly configured
    /// routed row supersedes an `add_device` placeholder. This reads the table
    /// without changing its rows or emitting device events.
    pub fn localized_device_snapshot(&self) -> (Option<u16>, Vec<DiscoveredDevice>) {
        let table = self.device_table.lock();
        let own = self.network_number();
        (own, table.localized_rows(own))
    }

    /// Look up the discovered device that claims `instance`, or `Ok(None)`
    /// when no address does.
    ///
    /// # Errors
    ///
    /// [`Error::AmbiguousDevice`], naming every claimant's address, when two
    /// or more addresses claim the instance. [`Self::get_device_at`] finds
    /// each of them.
    pub async fn get_device(&self, instance: u32) -> Result<Option<DiscoveredDevice>, Error> {
        Ok(self.device_table.lock().find(instance)?.cloned())
    }

    /// Look up the discovered device at `mac` on `network`: network 0 is the
    /// local network; on a remote network `mac` is the device's MAC there,
    /// not its router's.
    pub async fn get_device_at(&self, network: u16, mac: &[u8]) -> Option<DiscoveredDevice> {
        self.device_table.lock().get(network, mac).cloned()
    }

    /// Whether the discovered devices table is full (4,096 addresses): an
    /// I-Am from an address it holds no row for is dropped until rows go,
    /// with no device event, and counted by [`Self::device_table_drops`].
    ///
    /// - A Who-Is for a range of instances, or for every device, finds no
    ///   new device then. This says how the table is now, so it doesn't
    ///   show one that was full for a moment during a scan: a caller that
    ///   must hear every answer compares the count from before its Who-Is
    ///   with after its wait instead (#3253). If the count moved, the scan
    ///   missed something; if it didn't, a device may still have been
    ///   missed, as its answer can be lost on the way.
    /// - A device this client asked for by its instance, alone in a Who-Is,
    ///   may still get a row (#2833): 1,024 more are kept for those answers,
    ///   which count for 30 seconds after the Who-Is, at most four addresses
    ///   for each Who-Is and 256 instances at once.
    pub fn device_table_full(&self) -> bool {
        self.device_table.lock().is_full()
    }

    /// See [`device_table_full_for`](crate::host::device_table_full_for).
    pub(crate) fn device_table_full_for(&self, instance: u32, since: Instant) -> bool {
        self.device_table.lock().is_full_for(instance, since)
    }

    /// See [`device_answer_dropped`](crate::host::device_answer_dropped).
    pub(crate) fn device_answer_dropped(
        &self,
        instance: u32,
        within: &RangeInclusive<Instant>,
    ) -> bool {
        self.device_table.lock().answer_dropped(instance, within)
    }

    /// Clear the discovered devices table.
    pub async fn clear_devices(&self) {
        self.device_table.lock().clear();
    }

    /// Manually register a local device in the device table.
    ///
    /// Useful for adding known devices without requiring WhoIs/IAm exchange.
    /// The metadata defaults below (max_apdu_length 1476, segmentation NO_SEGMENTATION,
    /// vendor_id 0) are local/manual registration defaults, **not** values
    /// learned from an I-Am; requests to this device are bounded by them
    /// until a real I-Am refreshes the row. The row is unambiguously local:
    /// routed lookups by SNET/SADR will not match it. Like a discovered
    /// row, it is one claim on `instance`: another address claiming it too
    /// makes the instance ambiguous (see [`DeviceTable`]).
    ///
    /// The table holds one device per address: registering `instance` at
    /// a MAC that holds another instance replaces that row, so
    /// [`Self::get_device`] no longer finds the instance it held there.
    ///
    /// A row registered so is the application's own word on the address,
    /// never announced: `bacnet-ops` places a handle made from its instance
    /// there without a Who-Is or a question to the device (#2824). Register
    /// only an address known to be the device's.
    ///
    /// # Errors
    ///
    /// [`Error::LimitReached`], leaving the table unchanged, when it is full
    /// ([`Self::device_table_full`]) and holds no row for `mac` (#3248). An
    /// address it holds is refreshed as ever, and the rows kept above the
    /// 4,096 for a device asked for by its instance are not used. Room comes
    /// back as rows age out, ten minutes after their devices were last
    /// heard, or with [`Self::clear_devices`]. A request to the device
    /// doesn't need the row: [`Station::Local`] names it by its address.
    ///
    /// [`Error::InvalidArgument`], leaving the table unchanged, when `mac` is
    /// empty or longer than [`MAX_MAC_LEN`](bacnet_npdu::MAX_MAC_LEN), the
    /// bound [`Self::add_routed_device`] holds a station's MAC to: no
    /// link's MAC is longer, and an empty one names no station (#2606).
    /// An `instance` past 4194303 is refused as
    /// [`ObjectIdentifier::new`](bacnet_types::primitives::ObjectIdentifier::new)
    /// refuses it.
    pub async fn add_device(&self, instance: u32, mac: &[u8]) -> Result<(), Error> {
        if !(1..=bacnet_npdu::MAX_MAC_LEN).contains(&mac.len()) {
            return Err(Error::InvalidArgument(
                Refusal::new("device MAC address must contain 1..={} octets")
                    .with_value(bacnet_npdu::MAX_MAC_LEN as u64),
            ));
        }
        let oid = bacnet_types::primitives::ObjectIdentifier::new(
            bacnet_types::enums::ObjectType::DEVICE,
            instance,
        )?;
        let device = DiscoveredDevice {
            object_identifier: oid,
            mac_address: MacAddr::from_slice(mac),
            max_apdu_length: 1476,
            segmentation_supported: bacnet_types::enums::Segmentation::NO_SEGMENTATION,
            max_segments_accepted: None,
            vendor_id: 0,
            last_seen: crate::discovery::now(),
            last_announced: None,
            source_network: None,
            source_address: None,
        };
        // Placeholder capability defaults (NO_SEGMENTATION, 1476) are not I-Am evidence;
        // they must never drive a segmentation-capability decision (#371).
        registered(self.device_table.lock().register_placeholder(device))
    }

    /// Manually register a routed peer whose address and capabilities are
    /// already known, without fabricating an I-Am exchange.
    ///
    /// `router_mac` is only the immediate transport next hop (Clause 6.2.2);
    /// the peer's identity is the (`remote_network`, `remote_mac`) SNET/SADR
    /// pair, which is what a request to a routed [`Station`] and the
    /// device-table routed lookup match against. The supplied Max APDU
    /// Length Accepted, segmentation capability, and optional Max Segments
    /// Accepted are treated as advertised peer limits for request sizing.
    ///
    /// Vendor ID is recorded as 0 when unknown; this does not affect
    /// routing or request-size decisions.
    ///
    /// Malformed routing metadata is rejected deliberately: an empty
    /// `router_mac` or `remote_mac` cannot identify a next hop or a peer, so
    /// such a registration returns [`Error::InvalidArgument`] and the table is left
    /// unchanged (an empty SADR could never satisfy a routed lookup). A
    /// `remote_network` outside 1..=65534 or a `remote_mac` longer than
    /// [`MAX_MAC_LEN`](bacnet_npdu::MAX_MAC_LEN) is refused the same way, since
    /// a routed confirmed request ([`BACnetClient::confirmed_request`])
    /// refuses that destination.
    ///
    /// A `remote_network` that is this client's own network, once the client
    /// has learned its number, names a local device: it is stored as the
    /// local row at `remote_mac`, as requests to it go out locally (#1358).
    /// One registered before the number was learned became that local row
    /// when it was (#2572). Like the other manual registrations, this sends
    /// no device or collision notices. A routed device registered while the
    /// number is unknown has the client ask for it, once (#2572), unless its
    /// options leave the asking to the application
    /// ([`ClientOptions::with_network_number`], #3157).
    ///
    /// As with [`Self::add_device`], the row is the application's own word:
    /// `bacnet-ops` places a handle made from its instance there without a
    /// Who-Is or a question to the device (#2824).
    ///
    /// # Errors
    ///
    /// [`Error::LimitReached`], leaving the table unchanged and asking for
    /// no network number, when the table is full
    /// ([`Self::device_table_full`]) and holds no row for the peer's address
    /// (#3248), as for [`Self::add_device`]. A request to the peer doesn't
    /// need the row when it names the router too ([`Station::Routed`]).
    ///
    /// [`Error::InvalidArgument`] for the malformed metadata above, and an
    /// instance past 4194303 is refused as [`Self::add_device`] refuses it.
    pub async fn add_routed_device(&self, config: RoutedDeviceConfig) -> Result<(), Error> {
        if config.router_mac.is_empty() {
            return Err(Error::invalid_argument(
                "router_mac must not be empty: it is the immediate transport next hop",
            ));
        }
        if config.remote_mac.is_empty() {
            return Err(Error::invalid_argument(
                "remote_mac must not be empty: it is half of the routed peer's identity",
            ));
        }
        check_routed_unicast(config.remote_network, config.remote_mac.len())?;
        let oid = bacnet_types::primitives::ObjectIdentifier::new(
            bacnet_types::enums::ObjectType::DEVICE,
            config.instance,
        )?;
        // A station on this client's own network is the local device at that
        // MAC (#1358). The number is read under the lock its learning folds
        // the table under (#2572): a routed row registered before then has
        // become the local row, and none is registered after.
        let (this_network, change) = {
            let mut table = self.device_table.lock();
            let this_network = self.network.local_network_number().get();
            let local = this_network == Some(config.remote_network);
            let remote_mac = MacAddr::from_slice(&config.remote_mac);
            let (mac_address, source_network, source_address) = if local {
                (remote_mac, None, None)
            } else {
                let router = MacAddr::from_slice(&config.router_mac);
                (router, Some(config.remote_network), Some(remote_mac))
            };
            let device = DiscoveredDevice {
                object_identifier: oid,
                mac_address,
                max_apdu_length: config.max_apdu_length,
                segmentation_supported: config.segmentation_supported,
                max_segments_accepted: config.max_segments_accepted,
                vendor_id: 0,
                last_seen: crate::discovery::now(),
                last_announced: None,
                source_network,
                source_address,
            };
            let change = if local {
                table.register_by_number(device)
            } else {
                table.register(device)
            };
            (this_network, change)
        };
        registered(change)?;
        // A routed row stored while the number is unknown may be a local
        // device's twin: ask, once (#2572).
        if this_network.is_none() {
            self.ask_first_need().await;
        }
        Ok(())
    }
}

/// What a registration that did `change` to the table returns: an error when
/// it stored nothing (#3248). The full table is the one cause: both calls
/// check the address before they come here, and only an I-Am is held back.
fn registered(change: Change) -> Result<(), Error> {
    match change {
        Change::Inserted | Change::Updated | Change::Replaced => Ok(()),
        Change::NoRoom => Err(no_room()),
        Change::NoAddress | Change::Held => Err(Error::invalid_argument(
            "the device's address names no one station",
        )),
    }
}

#[cold]
#[inline(never)]
fn no_room() -> Error {
    Error::LimitReached(
        Refusal::new("the discovery table is full ({} addresses) and holds no row for this one")
            .with_value(MAX_DEVICE_TABLE_ENTRIES as u64),
    )
}

/// No row claims `instance` (#1833): the device can't be placed, so nothing
/// is sent, as for a routed address with no known router.
#[cold]
#[inline(never)]
fn not_in_table(instance: u32) -> Error {
    Error::UnknownDevice {
        device: instance.to_string(),
    }
}

#[cfg(test)]
#[path = "full_table_tests.rs"]
mod full_table_tests;
