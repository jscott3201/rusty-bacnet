use super::super::start_claim::{StartCells, StartClaim};
use super::super::*;
use bacnet_objects::object_profile::TagsPersistence;
use bacnet_transport::port::TransportPort;
use bacnet_types::sync::MutexExt;

/// The ValueError for an object the database refuses: a duplicate name, or
/// another refusal such as the reserved instance 4194303 (#2171).
fn refused_object(error: bacnet_types::error::Error) -> PyErr {
    use bacnet_types::enums::{ErrorClass, ErrorCode};
    use bacnet_types::error::{Error, RemoteError};
    let duplicate = matches!(
        &error,
        Error::Remote(RemoteError::Error { class, code })
            if *class == ErrorClass::PROPERTY && *code == ErrorCode::DUPLICATE_NAME
    );
    let what = if duplicate {
        "duplicate object name"
    } else {
        "object refused"
    };
    PyErr::new::<pyo3::exceptions::PyValueError, _>(format!("{what}: {error}"))
}

#[pymethods]
impl BACnetServer {
    /// Start the server. It will begin responding to BACnet requests. A
    /// running server, or one whose start is in progress, raises
    /// RuntimeError. An endpoint's server (#2617) raises RuntimeError: it
    /// started with its endpoint.
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.owned("start()")?;
        crate::logging_bridge::refresh_at_start(py);
        // Validate the selected sink before TLS/serial/network preparation or
        // ownership transfer. Keep registration stable until it is drained.
        let mut pending = self.lock_pending();
        if self.start_in_flight.load(Ordering::Acquire) {
            return Err(already_started("start() is already in progress"));
        }
        if self.started.load(Ordering::Acquire) {
            return Err(already_started(
                "cannot start() — server is already running",
            ));
        }
        let audit_notification_sink = self.audit_notification_sink;
        if let Some(sink) = audit_notification_sink {
            sink.validate(&pending)?;
        }
        let audit_reporter = self.audit_reporters.clone();
        let mut recipient_input = self.audit_recipient.locked();
        if let Some(profile) = &audit_reporter {
            for reporter in &profile.reporters {
                audit_configuration::pending_audit_reporter_index(&pending, *reporter)?;
            }
            let recipient = recipient_input.as_ref().ok_or_else(|| {
                pyo3::exceptions::PyValueError::new_err(
                    "target Audit requires configure_audit_recipient before start",
                )
            })?;
            self.validate_audit_recipient_input(recipient)?;
        }
        for object in pending.iter() {
            if object
                .audit_log()
                .and_then(|log| log.forwarding())
                .is_some()
            {
                audit_configuration::pending_audit_log_index(&pending, object.object_identifier())?;
            }
        }
        // What the Rust server's builder would refuse about the registered
        // port, checked while the registrations are still here to keep.
        self.check_registered_port(&pending)?;
        let identity = bacnet_objects::DeviceIdentity::new(self.device_instance, 555)
            .map_err(to_py_err)?
            .with_name(self.device_name.clone())
            .with_protocol_revision(self.protocol_revision)
            .with_segmentation(self.segmentation_supported)
            .with_apdu_segment_timeout_ms(self.apdu_segment_timeout_ms)
            // The UUID the SC link connects with, all zero on other links
            // (#2852).
            .with_device_uuid(self.sc_device_uuid);
        identity.validate().map_err(to_py_err)?;
        // Load the Device's file once before anything is drained, so one
        // that can't be loaded raises and leaves the registrations for the
        // next start (#2730). The Device loads it again as it is built,
        // after the transport is prepared: its identity needs the link's
        // receive capacity first, and a file of at most 1 MiB is cheap to
        // read twice.
        let device_storage = match &self.device_storage {
            Some(storage) => {
                storage.load(identity.device_oid()).map_err(to_py_err)?;
                let storage: Arc<dyn TagsPersistence> = Arc::new(storage.clone());
                Some(storage)
            }
            None => None,
        };
        let mut builder = server::BACnetServer::generic_builder().device(identity.clone());
        if let Some(instance) = self.registered_network_port {
            let oid = bacnet_types::primitives::ObjectIdentifier::new(
                bacnet_types::enums::ObjectType::NETWORK_PORT,
                instance,
            )
            .map_err(to_py_err)?;
            builder = builder.registered_network_port(oid);
        }
        if let Some(profile) = audit_reporter {
            builder = builder.audit_reporters(profile);
        }
        for binding in self.device_bindings.values() {
            builder = builder
                .device_binding(binding.clone())
                .map_err(|error| pyo3::exceptions::PyValueError::new_err(error.to_string()))?;
        }
        // Local TLS failures must leave pending registrations available for retry.
        // Load on each start, not in the constructor, so repaired files are used.
        let sc_tls_config = if self.transport_type == "sc" {
            Some(
                crate::tls::build_client_tls_config(
                    self.sc_ca_cert.as_deref(),
                    self.sc_client_cert.as_deref(),
                    self.sc_client_key.as_deref(),
                    &self.sc_tls,
                )
                .map_err(|e| PyRuntimeError::new_err(format!("TLS config error: {e}")))?,
            )
        } else {
            None
        };
        // MS/TP serial open is synchronous and must succeed before pending
        // registrations are moved into the startup future.
        let mut mstp_transport: Option<AnyTransport> = if self.transport_type == "mstp" {
            Some(crate::mstp_py::build_mstp_transport(&self.mstp)?)
        } else {
            None
        };

        let started = self.started.clone();
        let device_instance = self.device_instance;
        let transport_type = self.transport_type.clone();
        let interface = self.interface;
        let port = self.port;
        let broadcast_str = self.broadcast_address.clone();
        let share_port_by_address = self.share_port_by_address;
        let share_wildcard_port = self.share_wildcard_port;
        let bip_mode = self.bip_mode.clone();
        let bip6_foreign = self.bip6_foreign.clone();
        let multicast = self.multicast;
        let sc_hub = self.sc_hub.clone();
        let sc_vmac = self.sc_vmac.clone();
        let sc_device_uuid = self.sc_device_uuid;
        let sc_npdu_admission_policy = self.sc_npdu_admission_policy;
        let sc_heartbeat_interval_ms = self.sc_heartbeat_interval_ms;
        let sc_heartbeat_timeout_ms = self.sc_heartbeat_timeout_ms;
        let ipv6_interface = self.ipv6_interface.clone();
        let dcc_password = self.dcc_password.clone();
        let mutation_policy = self.mutation_policy;
        let mutation_callback = self.mutation_callback.clone();
        let dcc_policy = self.dcc_policy;
        let dcc_source_restriction = self.dcc_source_restriction.clone();
        let dcc_disable_rate_limit = self.dcc_disable_rate_limit;
        let reinit_password = self.reinit_password.clone();
        let password_throttle = self.password_throttle;
        let reinitialize = self.reinitialize.clone();
        if let Some(reinitialize) = &reinitialize {
            reinitialize.bind_event_loop(py)?;
        }
        let request_admission_policy = self.request_admission_policy;
        let read_property_multiple_budget = self.read_property_multiple_budget;
        let get_alarm_summary_budget = self.get_alarm_summary_budget;
        let get_enrollment_summary_budget = self.get_enrollment_summary_budget;
        let atomic_read_file_budget = self.atomic_read_file_budget;
        let atomic_write_file_budget = self.atomic_write_file_budget;
        let read_range_budget = self.read_range_budget;
        let get_event_information_budget = self.get_event_information_budget;
        let cov_policy = self.cov_policy.clone();
        let router = self.router.clone();
        let time_sync_policy = self.time_sync_policy.clone();
        let clock_zone = self.clock_zone;
        let clock_zone_writable = self.clock_zone_writable;
        let audit_recipient_policy = self.audit_recipient_policy;

        // Taken under the pending lock, with the forwarders they belong to.
        // The last fallible step: nothing is taken until it has passed.
        let forwarder_save_counters =
            std::mem::take(&mut *self.pending_forwarder_save_counters.locked());
        let live_forwarder_save_counters = Arc::clone(&self.forwarder_save_counters);
        // What the start takes goes back if the start is refused before the
        // objects reach the database (#2748).
        let mut claim = StartClaim::take(
            StartCells {
                pending_objects: Arc::clone(&self.pending_objects),
                pending_forwarder_save_counters: Arc::clone(&self.pending_forwarder_save_counters),
                audit_recipient: Arc::clone(&self.audit_recipient),
                forwarding_configuration_started: Arc::clone(
                    &self.forwarding_configuration_started,
                ),
                start_in_flight: Arc::clone(&self.start_in_flight),
            },
            &mut pending,
            forwarder_save_counters,
            recipient_input.take(),
        );
        drop(recipient_input);
        drop(pending);

        let future = async move {
            // Prepare non-SC transports locally before constructing our Device.
            let prepared_transport: Option<AppTransport> = match transport_type.as_str() {
                "bip" => {
                    let broadcast: Ipv4Addr = broadcast_str
                        .parse()
                        .map_err(|e| PyRuntimeError::new_err(format!("invalid broadcast: {e}")))?;
                    let mut bip = BipTransport::new(interface, port, broadcast);
                    bip.set_share_port_by_address(share_port_by_address);
                    bip.set_share_wildcard_port(share_wildcard_port);
                    bip.set_mode(bip_mode);
                    bip.set_multicast(multicast)
                        .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
                    Some(AnyTransport::Bip(Box::new(bip)).into())
                }
                "ipv6" => {
                    let iface_str = ipv6_interface.as_deref().unwrap_or("::");
                    let interface: std::net::Ipv6Addr = iface_str.parse().map_err(|e| {
                        PyRuntimeError::new_err(format!("invalid IPv6 interface: {e}"))
                    })?;
                    // A B/IPv6 device's VMAC is its device instance
                    // (Clauses U.1.3, H.7.2), so peers can name it by
                    // instance; startup fails if another node on the
                    // link already uses it.
                    let mut bip6 = Bip6Transport::new(interface, port, Some(device_instance));
                    bip6.set_share_wildcard_port(share_wildcard_port);
                    if let Some(foreign) = bip6_foreign {
                        bip6.register_as_foreign_device(foreign);
                    }
                    Some(AnyTransport::Bip6(bip6).into())
                }
                // SC can only be constructed after its dial; defer that I/O.
                "sc" => None,
                "mstp" => Some(
                    mstp_transport
                        .take()
                        .ok_or_else(|| PyRuntimeError::new_err("MS/TP transport was not prepared"))?
                        .into(),
                ),
                // The router's server port is taken below, after the Device
                // is built, so a refusal before that leaves it for the next
                // start.
                "router" => {
                    if router.is_none() {
                        return Err(PyRuntimeError::new_err("transport='router' needs router="));
                    }
                    None
                }
                other => {
                    return Err(PyRuntimeError::new_err(format!(
                        "unknown transport: '{other}'. Use 'bip', 'ipv6', 'sc', 'mstp' \
                             or 'router'"
                    )));
                }
            };

            let local_capacity = match (&prepared_transport, &router) {
                (Some(transport), _) => transport.local_receive_apdu_capacity(),
                // The router's port, read where it is parked.
                (None, Some(router)) => router.capacity().await?,
                // SC defers construction too. Its receive declaration
                // is owned by ScTransport and available before opening a socket.
                (None, None) => bacnet_transport::sc::ScTransport::<
                    bacnet_transport::sc_tls::TlsWebSocket,
                >::LOCAL_RECEIVE_APDU_CAPACITY,
            };

            // Validate the generated Device before SC I/O.
            let identity = identity.resolve(local_capacity).map_err(to_py_err)?;
            let device_oid = identity.device_oid();
            let claimed = identity.protocol_revision();
            let config = DeviceConfig {
                identity,
                ..DeviceConfig::default()
            };
            // With `device_storage_path`, the Device keeps what peers write
            // to it there (#2730).
            let mut device = match device_storage {
                Some(storage) => DeviceObject::with_tags_persistence(config, storage),
                None => DeviceObject::new(config),
            }
            .map_err(to_py_err)?;
            if let Some(recipient) = claim.recipient() {
                device
                    .provision_audit_recipient(recipient.clone())
                    .map_err(to_py_err)?;
                device.set_audit_policy(audit_recipient_policy);
            }

            let transport = match (prepared_transport, router) {
                (Some(transport), _) => transport,
                // Spend the router's port. A refusal after this one, in the
                // Rust server's own startup, spends it: the registrations
                // come back, the port only with the router's next start.
                (None, Some(router)) => AppTransport::Router(router.take().await?),
                (None, None) => {
                    let hub_url = sc_hub.ok_or_else(|| {
                        PyRuntimeError::new_err("sc_hub is required for SC transport")
                    })?;
                    let vmac_bytes = sc_vmac.ok_or_else(|| {
                        PyRuntimeError::new_err("sc_vmac is required for SC transport")
                    })?;
                    if vmac_bytes.len() != 6 {
                        return Err(PyRuntimeError::new_err("sc_vmac must be exactly 6 bytes"));
                    }
                    let mut vmac = [0u8; 6];
                    vmac.copy_from_slice(&vmac_bytes);

                    let tls_config = sc_tls_config
                        .ok_or_else(|| PyRuntimeError::new_err("SC TLS config was not prepared"))?;

                    let ws = bacnet_transport::sc_tls::TlsWebSocket::connect(&hub_url, tls_config)
                        .await
                        .map_err(to_py_err)?;

                    let mut sc = bacnet_transport::sc::ScTransport::new(ws, vmac)
                        .with_device_uuid(sc_device_uuid)
                        .with_npdu_per_origin_limit(sc_npdu_admission_policy.per_origin_limit)
                        .with_control_rate_limit(sc_npdu_admission_policy.control_rate);
                    if let Some(ms) = sc_heartbeat_interval_ms {
                        sc = sc.with_heartbeat_interval_ms(ms);
                    }
                    if let Some(ms) = sc_heartbeat_timeout_ms {
                        sc = sc.with_heartbeat_timeout_ms(ms);
                    }
                    AnyTransport::Sc(Box::new(sc)).into()
                }
            };

            // Move pending objects into the database. Each was checked
            // against the Device and the others when it was added, so the
            // database takes them all. The Device's Object_List is the
            // database's own: the Device, then the objects in the order they
            // were added (#2669). Should it refuse one anyway, the claim
            // keeps them all; a refusal from the Rust server's start hands
            // the database back, and the registrations go back with it.
            let db = claim
                .fill_database(Box::new(device), claimed)
                .map_err(refused_object)?;

            let mut builder = builder
                .database(db)
                .mutation_policy(mutation_policy)
                .request_admission_policy(request_admission_policy)
                .read_property_multiple_budget(read_property_multiple_budget)
                .get_alarm_summary_budget(get_alarm_summary_budget)
                .get_enrollment_summary_budget(get_enrollment_summary_budget)
                .atomic_read_file_budget(atomic_read_file_budget)
                .atomic_write_file_budget(atomic_write_file_budget)
                .read_range_budget(read_range_budget)
                .get_event_information_budget(get_event_information_budget)
                .cov_policy(cov_policy)
                .time_sync_policy(time_sync_policy)
                .clock_zone(clock_zone)
                .clock_zone_writable(clock_zone_writable)
                .transport(transport);
            if let Some(sink) = audit_notification_sink {
                builder = builder.audit_notification_sink(sink.object_id);
            }
            // deny_all deliberately retains the Rust fail-closed defaults.
            let audit_allow_all = audit_notification_sink.is_some_and(|sink| sink.allow_all);
            if let Some(policy) =
                crate::mutation_policy::server_policy(audit_allow_all, mutation_callback)
            {
                builder = builder.policy(policy);
            }
            if let Some(pw) = dcc_password {
                builder = builder.dcc_password(pw);
            }
            builder = builder
                .dcc_policy(dcc_policy)
                .dcc_source_restriction(dcc_source_restriction)
                .dcc_disable_rate_limit(dcc_disable_rate_limit)
                .password_throttle(password_throttle);
            if let Some(pw) = reinit_password {
                builder = builder.reinit_password(pw);
            }
            // With a handler, a BBMD port's written rows become writable and
            // ACTIVATE_CHANGES or WARMSTART activates them (#1578).
            if let Some(reinitialize) = reinitialize {
                builder = builder.on_reinitialize(reinitialize.handler());
            }
            let srv = match builder.build().await {
                Ok(srv) => srv,
                Err(refused) => {
                    // A port in use, or start-up validation: the next start
                    // has every registration again (#2752).
                    let (error, db) = refused.into_parts();
                    if let Some(db) = db {
                        claim.take_back(db, device_oid);
                    }
                    return Err(to_py_err(error));
                }
            };

            // No fallible step once the server runs: it must reach `inner`.
            let mut published = inner.write().await;
            *live_forwarder_save_counters.locked() = claim.take_forwarder_save_counters();
            *published = Some(srv);
            drop(published);
            started.store(true, Ordering::Release);
            Ok(())
        };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }

    /// Stop admitted work and release the owned transport, once the calls in
    /// flight have returned: a local write waiting for its event
    /// notifications returns within the COV retry timeout.
    /// Cancellation keeps shutdown available for a later stop to join.
    /// Waits, with no limit, for the saves durable objects have queued, and
    /// warns while storage holds it up (#1363). A log whose last save
    /// failed is raised as an error once everything is stopped and its
    /// files are free (#2921); the next stop returns. An endpoint's server
    /// (#2617) raises RuntimeError: the endpoint's close stops it.
    fn stop<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.owned("stop()")?;
        let started = self.started.clone();
        let future = async move {
            let mut guard = inner.write().await;
            if let Some(srv) = guard.as_mut() {
                srv.stop().await.map_err(to_py_err)?;
            }
            guard.take();
            started.store(false, Ordering::Release);
            Ok(())
        };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }

    /// Get the retained server instance's last bound address as a string.
    /// This remains a snapshot during interrupted shutdown; successful stop clears it.
    ///
    /// For BIP: `ip:port`; for IPv6: the VMAC peers address it by, as
    /// `bip6:0x0004D2` (its device instance, Clause H.7.2); for MS/TP: the
    /// station; for SC: the hex-encoded VMAC.
    fn local_address<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        let transport_type = self.transport_type.clone();
        crate::py_async::future_into_py(py, async move {
            let guard = inner.read().await;
            let srv = guard.server()?;
            let mac = srv.local_mac();
            match transport_type.as_str() {
                "bip" => {
                    if mac.len() < 6 {
                        return Err(PyRuntimeError::new_err(format!(
                            "unexpected BIP MAC length: {}",
                            mac.len()
                        )));
                    }
                    let ip = Ipv4Addr::new(mac[0], mac[1], mac[2], mac[3]);
                    let port = u16::from_be_bytes([mac[4], mac[5]]);
                    Ok(format!("{ip}:{port}"))
                }
                "ipv6" => {
                    let vmac = <[u8; 3]>::try_from(mac).map_err(|_| {
                        PyRuntimeError::new_err(format!(
                            "unexpected B/IPv6 MAC length: {}",
                            mac.len()
                        ))
                    })?;
                    Ok(bacnet_transport::bip6::format_vmac_text(
                        bacnet_transport::bip6::Bip6Vmac::new(vmac),
                    ))
                }
                "mstp" => {
                    if mac.len() != 1 {
                        return Err(PyRuntimeError::new_err(format!(
                            "unexpected MS/TP MAC length: {}",
                            mac.len()
                        )));
                    }
                    Ok(mac[0].to_string())
                }
                _ => {
                    // SC, Ethernet, or other: hex-encode
                    Ok(crate::frames::hex_address(mac))
                }
            }
        })
    }

    // -----------------------------------------------------------------------
    // Runtime object access
    // -----------------------------------------------------------------------

    /// Read a property from a local object through the server's ReadProperty
    /// evaluator, the one network reads use
    /// ([`read_local`](server::BACnetServer::read_local)).
    ///
    /// A Group's Present_Value is rebuilt from its members, Device instance
    /// 4194303 names the server's Device, and the Device's COV subscription
    /// lists are live. Errors match a network read's: an unknown object or
    /// property raises `BacnetProtocolError`.
    ///
    /// The value is encoded as the server sends it and decoded by the
    /// client's rules, so it has the shape a network `read_property` of the
    /// same property returns. It holds a read guard of the server, as
    /// [`write_property_local`](Self::write_property_local) does, so it runs
    /// beside a local write still waiting for its notifications.
    #[pyo3(signature = (object_id, property_id, array_index=None))]
    fn read_property<'py>(
        &self,
        py: Python<'py>,
        object_id: PyObjectIdentifier,
        property_id: PyPropertyIdentifier,
        array_index: Option<u32>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        let oid = object_id.to_rust();
        let pid = property_id.to_rust();

        crate::py_async::future_into_py(py, async move {
            let value = {
                let guard = inner.read().await;
                let srv = guard.server()?;
                srv.read_local(&oid, pid, array_index)
                    .await
                    .map_err(to_py_err)?
            };
            let mut encoded = bytes::BytesMut::new();
            bacnet_encoding::primitives::encode_property_value(&mut encoded, &value)
                .map_err(to_py_err)?;
            let value =
                crate::types::decode_read_value(oid.object_type(), pid, array_index, &encoded)
                    .map_err(to_py_err)?;
            Ok(value)
        })
    }

    /// Write a property on a local object in the server's database.
    ///
    /// Required `source_object=None` selects the server Device; an identifier
    /// selects an existing local initiator. Tracked writes require a concrete
    /// local Device, which retains correction ownership.
    ///
    /// The value is encoded as a network `WriteProperty` would carry it and
    /// handed to [`write_local_encoded`](server::BACnetServer::write_local_encoded),
    /// which decodes it as the WriteProperty handler does and then takes the
    /// server-owned [`write_local`](server::BACnetServer::write_local) path. So
    /// any value a network write takes works here, including whatever
    /// `read_property` returns, and a local write fires the same post-write
    /// COV and event notifications as a network one. `OBJECT_NAME` writes are
    /// routed through the database name index — a duplicate name is rejected
    /// up front with PROPERTY / `DUPLICATE_NAME` and a successful rename
    /// refreshes the index — so local writes obey the same uniqueness and
    /// lookup invariants as the network handlers.
    ///
    /// Errors are surfaced as `BacnetProtocolError` (with `error_class`/
    /// `error_code`) for parity with the network path — e.g. an unknown object
    /// yields `UNKNOWN_OBJECT` rather than a generic `RuntimeError`, and an
    /// array index on a property that isn't an array yields
    /// `PROPERTY_IS_NOT_AN_ARRAY`.
    ///
    /// A read guard of the server is held for the whole call, the post-write
    /// COV and event sends included, so `stop()`, which takes the write
    /// guard, never races those sends mid-flight; it waits for the call. Other
    /// calls on the same `BACnetServer` take read guards too and go on beside
    /// it, however long it waits for its event notifications (an unbound
    /// Device recipient's I-Am, up to the COV retry timeout, #2537).
    #[pyo3(signature = (object_id, property_id, value, priority=None, array_index=None, *, source_object))]
    fn write_property_local<'py>(
        &self,
        py: Python<'py>,
        object_id: PyObjectIdentifier,
        property_id: PyPropertyIdentifier,
        value: PyPropertyValue,
        priority: Option<u8>,
        array_index: Option<u32>,
        source_object: Option<PyObjectIdentifier>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        let oid = object_id.to_rust();
        let pid = property_id.to_rust();
        let prop_value = value.inner;
        let source = source_object.map_or(
            bacnet_device_core::write::local::LocalCommandSource::ServerDevice,
            |object| bacnet_device_core::write::local::LocalCommandSource::Object(object.to_rust()),
        );

        let future = async move {
            let mut encoded = bytes::BytesMut::new();
            bacnet_encoding::primitives::encode_property_value(&mut encoded, &prop_value)
                .map_err(to_py_err)?;
            // Hold the server guard for the duration of the call: the write
            // borrows `srv` and runs the post-write COV/event trigger path,
            // so the server must stay alive across the await.
            let guard = inner.read().await;
            let srv = guard.server()?;
            srv.write_local_encoded(&oid, pid, array_index, &encoded, priority, source)
                .await
                .map_err(to_py_err)
        };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }

    /// Update Present_Value for an application-owned Input, noncommandable
    /// Value, Loop or Life Safety object.
    ///
    /// This is the narrow application route for finite Analog Input and Loop
    /// REAL values, logical Binary Input Enumerated 0/1 values, in-range
    /// Multi-state Input Unsigned values, the same for noncommandable Analog,
    /// Binary and Multi-state Values, and Life Safety Point and Zone
    /// Enumerated BACnetLifeSafetyState values. The object implementation owns
    /// validation and Out_Of_Service simulation exclusivity.
    #[pyo3(signature = (object_id, value))]
    fn set_present_value_local<'py>(
        &self,
        py: Python<'py>,
        object_id: PyObjectIdentifier,
        value: PyPropertyValue,
    ) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        let oid = object_id.to_rust();
        let prop_value = value.inner;

        let future = async move {
            let guard = inner.read().await;
            let srv = guard.server()?;
            srv.set_present_value_local(&oid, prop_value)
                .await
                .map_err(to_py_err)
        };
        crate::py_async::future_into_py(py, crate::unit_result(future))
    }

    /// Get the server's current communication state.
    ///
    /// Returns `EnableDisable.ENABLE` or `EnableDisable.DISABLE_INITIATION`.
    /// The server refuses the deprecated DISABLE, so it never reports it.
    fn comm_state<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();

        crate::py_async::future_into_py(py, async move {
            let guard = inner.read().await;
            let srv = guard.server()?;
            Ok(crate::types::PyEnableDisable {
                inner: bacnet_types::enums::EnableDisable::from(srv.comm_state()),
            })
        })
    }
}

#[cfg(test)]
mod capacity_tests {
    use super::*;
    use bacnet_transport::mstp::{LoopbackSerial, MstpConfig, MstpTransport};
    #[tokio::test]
    async fn binding_generated_mstp_device_matches_local_480_before_io() {
        let (serial, _peer) = LoopbackSerial::pair();
        let transport: AnyTransport = MstpTransport::new(serial, MstpConfig::default()).into();
        let identity = bacnet_objects::DeviceIdentity::new(893, 555)
            .unwrap()
            .resolve(transport.local_receive_apdu_capacity())
            .unwrap();
        assert_eq!(identity.max_apdu_length(), 480);
        let config = DeviceConfig {
            identity,
            ..Default::default()
        };
        let device = DeviceObject::new(config).unwrap();
        assert_eq!(
            device
                .read_property(
                    bacnet_types::enums::PropertyIdentifier::MAX_APDU_LENGTH_ACCEPTED,
                    None
                )
                .unwrap(),
            PropertyValue::Unsigned(480)
        );
    }
}
