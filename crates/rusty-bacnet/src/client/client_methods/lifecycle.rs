use super::super::*;

#[pymethods]
impl BACnetClient {
    #[new]
    #[pyo3(signature = (
        interface="0.0.0.0",
        port=0xBAC0,
        broadcast_address="255.255.255.255",
        apdu_timeout_ms=6000,
        transport="bip",
        sc_hub=None,
        sc_vmac=None,
        sc_ca_cert=None,
        sc_client_cert=None,
        sc_client_key=None,
        sc_heartbeat_interval_ms=None,
        sc_heartbeat_timeout_ms=None,
        ipv6_interface=None,
        *,
        serial_port=None,
        mstp_baud=38400,
        mstp_mac=1,
        mstp_max_master=127,
        mstp_max_info_frames=1,
        mstp_extended_frames=false,
        mstp_echo=false,
        mstp_echo_grace_ms=None,
        mstp_transmit_latency_pad_ms=None,
        mstp_usage_timeout_ms=None,
        mstp_reply_timeout_ms=None,
        sc_device_uuid=None,
        share_port_by_address=false,
        share_wildcard_port=false,
        min_request_interval_ms=0,
        ipv6_device_instance=None,
        bbmd=None,
        foreign_device=None,
        multicast=None,
        reconnect=None,
        sc_npdu_per_origin_limit=None,
        sc_failover_hub=None,
        sc_connect_timeout_ms=None,
        sc_key_exchange=None,
        sc_peer_chain_limit=None,
        sc_hub_name_check=None,
        sc_hub_key_pins=None,
        sc_authentication=None,
        sc_control_rate_limit=None,
        router=None,
        write_policy=None,
        resolve_scope=None,
        accept_complex_ack_for_simple_services=false,
        watch_lifetime_ms=300000,
        watch_poll_interval_ms=10000,
        watch_subscribe=true
    ))]
    fn new(
        py: Python<'_>,
        interface: &str,
        port: u16,
        broadcast_address: &str,
        apdu_timeout_ms: u64,
        transport: &str,
        sc_hub: Option<String>,
        sc_vmac: Option<Vec<u8>>,
        sc_ca_cert: Option<String>,
        sc_client_cert: Option<String>,
        sc_client_key: Option<String>,
        sc_heartbeat_interval_ms: Option<u64>,
        sc_heartbeat_timeout_ms: Option<u64>,
        ipv6_interface: Option<String>,
        serial_port: Option<String>,
        mstp_baud: u32,
        mstp_mac: u8,
        mstp_max_master: u8,
        mstp_max_info_frames: u8,
        mstp_extended_frames: bool,
        mstp_echo: bool,
        mstp_echo_grace_ms: Option<u32>,
        mstp_transmit_latency_pad_ms: Option<u32>,
        mstp_usage_timeout_ms: Option<u32>,
        mstp_reply_timeout_ms: Option<u32>,
        sc_device_uuid: Option<Vec<u8>>,
        share_port_by_address: bool,
        share_wildcard_port: bool,
        min_request_interval_ms: u64,
        ipv6_device_instance: Option<u32>,
        bbmd: Option<PyRef<'_, crate::bip_options::PyBbmd>>,
        foreign_device: Option<PyRef<'_, crate::bip_options::PyForeignDevice>>,
        multicast: Option<PyRef<'_, crate::bip_options::PyMulticast>>,
        reconnect: Option<PyRef<'_, crate::sc_reconnect::PyScReconnect>>,
        sc_npdu_per_origin_limit: Option<usize>,
        sc_failover_hub: Option<String>,
        sc_connect_timeout_ms: Option<u64>,
        sc_key_exchange: Option<&str>,
        sc_peer_chain_limit: Option<usize>,
        sc_hub_name_check: Option<&str>,
        sc_hub_key_pins: Option<Vec<String>>,
        sc_authentication: Option<&str>,
        sc_control_rate_limit: Option<(u32, u32)>,
        router: Option<PyRef<'_, crate::router::PyBACnetRouter>>,
        write_policy: Option<PyRef<'_, crate::high_level::PyWritePolicy>>,
        resolve_scope: Option<Bound<'_, PyAny>>,
        accept_complex_ack_for_simple_services: bool,
        #[pyo3(from_py_with = crate::high_level::watch_lifetime_ms_arg)] watch_lifetime_ms: u64,
        #[pyo3(from_py_with = crate::high_level::watch_poll_ms_arg)] watch_poll_interval_ms: u64,
        #[pyo3(from_py_with = crate::high_level::watch_subscribe_arg)] watch_subscribe: bool,
    ) -> PyResult<Self> {
        let resolve_scope = crate::high_level::resolve_scope_arg(resolve_scope.as_ref())?;
        let watch_settings = crate::high_level::client_settings(
            watch_lifetime_ms,
            watch_poll_interval_ms,
            watch_subscribe,
        )?;
        let router = crate::router::application::stack_router(
            transport,
            router,
            crate::router::application::Role::Client,
            apdu_timeout_ms,
            "apdu_timeout_ms",
        )?;
        let sc_npdu_admission_policy =
            crate::sc_npdu::policy(transport, sc_npdu_per_origin_limit, sc_control_rate_limit)?;
        if reconnect.is_some() && transport != "sc" {
            return Err(PyValueError::new_err(
                "reconnect applies only to transport='sc'",
            ));
        }
        let sc_tls = crate::tls::sc_tls_settings_arg(
            transport,
            crate::tls::ScNodeTlsArgs {
                key_exchange: sc_key_exchange,
                authentication: sc_authentication,
                peer_chain_limit: sc_peer_chain_limit,
                hub_name_check: sc_hub_name_check,
                hub_key_pins: sc_hub_key_pins,
            },
        )?;
        crate::sc_reconnect::hub_options(
            "sc_",
            transport,
            reconnect.is_some(),
            sc_failover_hub.as_deref(),
            sc_connect_timeout_ms,
        )?;
        crate::bip_options::only_on_bip("share_port_by_address", share_port_by_address, transport)?;
        crate::bip_options::share_wildcard_port(share_wildcard_port, transport)?;
        let crate::bip_options::IpModes {
            bip: bip_mode,
            bip6_foreign,
        } = crate::bip_options::ip_modes(transport, bbmd, foreign_device)?;
        let interface = if transport == "bip" {
            crate::bip_options::interface_ipv4(py, interface)?
        } else {
            std::net::Ipv4Addr::UNSPECIFIED
        };
        let multicast = crate::bip_options::bip_multicast(
            transport,
            interface,
            port,
            share_port_by_address,
            &bip_mode,
            multicast,
        )?;
        let ipv6_device_instance = ipv6_device_instance_for(transport, ipv6_device_instance)?;
        if bip6_foreign.is_some() && ipv6_device_instance.is_none() {
            // A random VMAC would need the BBMD's help to settle a
            // collision, which the transport doesn't do yet.
            return Err(PyValueError::new_err(
                "foreign_device with transport='ipv6' needs ipv6_device_instance: a B/IPv6 \
                 foreign device uses its instance's VMAC",
            ));
        }
        if transport == "sc" {
            crate::tls::required_sc_credentials(
                "sc_",
                sc_ca_cert.as_deref(),
                sc_client_cert.as_deref(),
                sc_client_key.as_deref(),
            )
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        }
        let sc_device_uuid = crate::sc_identity::device_uuid(transport, sc_device_uuid)?;
        let min_request_interval_ms = parse_min_request_interval_ms(min_request_interval_ms)?;
        let apdu_timeout_ms = crate::client::parse_apdu_timeout_ms(apdu_timeout_ms)?;
        Ok(Self {
            inner: Arc::new(state::ClientState::default()),
            transport_type: transport.to_string(),
            interface,
            port,
            broadcast_address: broadcast_address.to_string(),
            share_port_by_address,
            share_wildcard_port,
            bip_mode,
            bip6_foreign,
            multicast,
            apdu_timeout_ms,
            sc_hub,
            sc_vmac,
            sc_device_uuid,
            sc_npdu_admission_policy,
            sc_ca_cert,
            sc_client_cert,
            sc_client_key,
            sc_heartbeat_interval_ms,
            sc_heartbeat_timeout_ms,
            reconnect: reconnect.map(|options| options.config.clone()),
            sc_failover_hub,
            sc_connect_timeout_ms,
            sc_tls,
            ipv6_interface,
            ipv6_device_instance,
            mstp: crate::mstp_py::MstpOptions {
                serial_port,
                baud: mstp_baud,
                mac: mstp_mac,
                max_master: mstp_max_master,
                max_info_frames: mstp_max_info_frames,
                extended_frames: mstp_extended_frames,
                echo: mstp_echo,
                echo_grace_ms: mstp_echo_grace_ms,
                timing: crate::mstp_py::MstpTiming {
                    transmit_latency_pad_ms: mstp_transmit_latency_pad_ms,
                    usage_timeout_ms: mstp_usage_timeout_ms,
                    reply_timeout_ms: mstp_reply_timeout_ms,
                },
            },
            router,
            min_request_interval_ms,
            write_policy: write_policy.map_or_else(Default::default, |policy| policy.0),
            resolve_scope,
            watch_settings,
            accept_complex_ack_for_simple_services,
        })
    }

    /// Start the client (called by `async with`). A client from
    /// `endpoint.client()` is already started on the endpoint's link: this
    /// only enters it, and raises RuntimeError once it is stopped (#2617).
    /// A node's client (`node.client`) raises RuntimeError: its node starts
    /// and stops it.
    fn __aenter__<'py>(slf: Bound<'py, Self>, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        crate::logging_bridge::refresh_at_start(py);
        let self_ref = slf.clone().unbind();
        let inner = slf.borrow().inner.clone();
        match inner.owner() {
            state::Owner::Standalone => {}
            state::Owner::Endpoint => {
                return crate::py_async::future_into_py(py, async move {
                    drop(started(&inner).await?);
                    Ok(self_ref)
                });
            }
            state::Owner::Node => return Err(node_refusal("async with")),
        }
        let transport_type = slf.borrow().transport_type.clone();
        let interface = slf.borrow().interface;
        let port = slf.borrow().port;
        let broadcast_str = slf.borrow().broadcast_address.clone();
        let share_port_by_address = slf.borrow().share_port_by_address;
        let share_wildcard_port = slf.borrow().share_wildcard_port;
        let bip_mode = slf.borrow().bip_mode.clone();
        let bip6_foreign = slf.borrow().bip6_foreign.clone();
        let multicast = slf.borrow().multicast;
        let timeout_ms = slf.borrow().apdu_timeout_ms;
        let sc_hub = slf.borrow().sc_hub.clone();
        let sc_vmac = slf.borrow().sc_vmac.clone();
        let sc_device_uuid = slf.borrow().sc_device_uuid;
        let sc_npdu_admission_policy = slf.borrow().sc_npdu_admission_policy;
        let sc_ca_cert = slf.borrow().sc_ca_cert.clone();
        let sc_client_cert = slf.borrow().sc_client_cert.clone();
        let sc_client_key = slf.borrow().sc_client_key.clone();
        let sc_tls = slf.borrow().sc_tls.clone();
        let sc_heartbeat_interval_ms = slf.borrow().sc_heartbeat_interval_ms;
        let sc_heartbeat_timeout_ms = slf.borrow().sc_heartbeat_timeout_ms;
        let reconnect = slf.borrow().reconnect.clone();
        let sc_failover_hub = slf.borrow().sc_failover_hub.clone();
        let sc_connect_timeout_ms = slf.borrow().sc_connect_timeout_ms;
        let ipv6_interface = slf.borrow().ipv6_interface.clone();
        let ipv6_device_instance = slf.borrow().ipv6_device_instance;
        let mstp = slf.borrow().mstp.clone();
        let min_request_interval_ms = slf.borrow().min_request_interval_ms;
        let accept_complex_ack = slf.borrow().accept_complex_ack_for_simple_services;
        let router = slf.borrow().router.clone();
        let write_policy = slf.borrow().write_policy;
        let resolve_scope = slf.borrow().resolve_scope;
        let watch_settings = slf.borrow().watch_settings.clone();

        crate::py_async::future_into_py(py, async move {
            let mut slot = state::starting(&inner).await?;
            let c = match transport_type.as_str() {
                "bip" => {
                    let broadcast: Ipv4Addr = broadcast_str
                        .parse()
                        .map_err(|e| PyRuntimeError::new_err(format!("invalid broadcast: {e}")))?;
                    Box::pin(
                        client::BACnetClient::bip_builder()
                            .interface(interface)
                            .port(port)
                            .broadcast_address(broadcast)
                            .share_port_by_address(share_port_by_address)
                            .share_wildcard_port(share_wildcard_port)
                            .mode(bip_mode)
                            .multicast(multicast)
                            .apdu_timeout_ms(timeout_ms)
                            .min_request_interval_ms(min_request_interval_ms)
                            .accept_complex_ack_for_simple_services(accept_complex_ack)
                            .build_into(),
                    )
                    .await
                }
                "ipv6" => {
                    let iface_str = ipv6_interface.as_deref().unwrap_or("::");
                    let interface: std::net::Ipv6Addr = iface_str.parse().map_err(|e| {
                        PyRuntimeError::new_err(format!("invalid IPv6 interface: {e}"))
                    })?;
                    let mut builder = client::BACnetClient::bip6_builder()
                        .interface(interface)
                        .port(port)
                        .share_wildcard_port(share_wildcard_port)
                        .apdu_timeout_ms(timeout_ms)
                        .min_request_interval_ms(min_request_interval_ms)
                        .accept_complex_ack_for_simple_services(accept_complex_ack);
                    if let Some(instance) = ipv6_device_instance {
                        builder = builder.device_instance(instance);
                    }
                    if let Some(foreign) = bip6_foreign {
                        builder = builder.foreign_device(foreign);
                    }
                    Box::pin(builder.build_into()).await
                }
                "sc" => {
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

                    let tls_config = crate::tls::build_client_tls_config(
                        sc_ca_cert.as_deref(),
                        sc_client_cert.as_deref(),
                        sc_client_key.as_deref(),
                        &sc_tls,
                    )
                    .map_err(|e| PyRuntimeError::new_err(format!("TLS config error: {e}")))?;

                    let mut builder = client::BACnetClient::sc_builder()
                        .hub_url(&hub_url)
                        .tls_config(tls_config)
                        .vmac(vmac)
                        .device_uuid(sc_device_uuid)
                        .npdu_per_origin_limit(sc_npdu_admission_policy.per_origin_limit)
                        .control_rate_limit(sc_npdu_admission_policy.control_rate)
                        .apdu_timeout_ms(timeout_ms)
                        .min_request_interval_ms(min_request_interval_ms)
                        .accept_complex_ack_for_simple_services(accept_complex_ack);
                    if let Some(ms) = sc_heartbeat_interval_ms {
                        builder = builder.heartbeat_interval_ms(ms);
                    }
                    if let Some(ms) = sc_heartbeat_timeout_ms {
                        builder = builder.heartbeat_timeout_ms(ms);
                    }
                    if let Some(reconnect) = reconnect {
                        builder = builder.reconnect(reconnect);
                    }
                    if let Some(url) = &sc_failover_hub {
                        builder = builder.failover_hub_url(url);
                    }
                    if let Some(ms) = sc_connect_timeout_ms {
                        builder = builder.connect_timeout_ms(ms);
                    }
                    // Subscribed before the client starts, so the first
                    // connection_events() sees the first Connected (#1908).
                    Box::pin(builder.build_into_with_events())
                        .await
                        .map(|(client, events)| {
                            inner.keep_first_sc_events(events);
                            client
                        })
                }
                "mstp" => {
                    let transport = crate::mstp_py::build_mstp_transport(&mstp)?;
                    Box::pin(
                        client::BACnetClient::generic_builder()
                            .transport(AppTransport::from(transport))
                            .apdu_timeout_ms(timeout_ms)
                            .min_request_interval_ms(min_request_interval_ms)
                            .accept_complex_ack_for_simple_services(accept_complex_ack)
                            .build(),
                    )
                    .await
                }
                "router" => {
                    let router = router.ok_or_else(|| {
                        PyRuntimeError::new_err("transport='router' needs router=")
                    })?;
                    // Nothing the build checks before starting the port
                    // can fail here: the constructor checked the pacing
                    // interval, the rest are defaults, and every router
                    // port carries a full APDU. So a taken port is a
                    // started one.
                    let port = router.take().await?;
                    Box::pin(
                        client::BACnetClient::generic_builder()
                            .transport(AppTransport::Router(port))
                            .apdu_timeout_ms(timeout_ms)
                            .min_request_interval_ms(min_request_interval_ms)
                            .accept_complex_ack_for_simple_services(accept_complex_ack)
                            .build(),
                    )
                    .await
                }
                other => {
                    return Err(PyRuntimeError::new_err(format!(
                        "unknown transport: '{other}'. Use 'bip', 'ipv6', 'sc', 'mstp' or \
                         'router'"
                    )));
                }
            }
            .map_err(to_py_err)?;
            *slot = Some(
                state::Started::new(c, write_policy, resolve_scope).with_watches(watch_settings),
            );
            Ok(self_ref)
        })
    }

    /// Stop the client (called by `async with` exit).
    #[pyo3(signature = (_exc_type=None, _exc_val=None, _exc_tb=None))]
    fn __aexit__<'py>(
        &self,
        py: Python<'py>,
        _exc_type: Option<Bound<'py, PyAny>>,
        _exc_val: Option<Bound<'py, PyAny>>,
        _exc_tb: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.stop(py)
    }
    /// Stop admission, drain outstanding operations, and join native teardown.
    ///
    /// Cancelling this Future leaves shutdown running. A later stop joins that
    /// same task. Draining depends on request completion or cancellation.
    /// On a client from `endpoint.client()` this ends the client role alone:
    /// the endpoint keeps its link and its server role (#2617). A node's
    /// client (`node.client`) raises RuntimeError: its node's close stops
    /// it.
    fn stop<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        if self.inner.owner() == state::Owner::Node {
            return Err(node_refusal("stop()"));
        }
        crate::py_async::future_into_py(py, crate::unit_result(state::close(self.inner.clone())))
    }
}

/// What a node's client refuses (`call`, its `async with` or `stop()`):
/// its node starts and stops it (#2617).
fn node_refusal(call: &str) -> PyErr {
    PyRuntimeError::new_err(format!(
        "{call} refused: this BACnetClient is a node's, which starts it with the node's \
         start() and stops it with the node's close()"
    ))
}

/// The `ipv6_device_instance` keyword: the device instance whose VMAC an ipv6
/// client uses (H.7.2), 0 to 4194303, or `None` for a random VMAC. Any other
/// transport refuses it, and so does an instance out of range, before any
/// I/O.
fn ipv6_device_instance_for(transport: &str, instance: Option<u32>) -> PyResult<Option<u32>> {
    let Some(instance) = instance else {
        return Ok(None);
    };
    if transport != "ipv6" {
        return Err(PyValueError::new_err(
            "ipv6_device_instance applies only to transport='ipv6'",
        ));
    }
    bacnet_transport::bip6::vmac_from_device_instance(instance).map_err(|_| {
        PyValueError::new_err(format!(
            "ipv6_device_instance must be in 0..=4194303, not {instance}"
        ))
    })?;
    Ok(Some(instance))
}
