---
title: "Python shared endpoints"
description: "BACnetNode, the B/IP, SC and MS/TP endpoints and what their status reports, generated from the type stub."
---

:::note[On `dev` after the release]
This page is generated from the type stub on the `dev` branch and tracks the next release, so it can list classes, methods and keywords merged after v0.16.0 that the released wheel doesn't have. The [v0.16.0 release notes](https://github.com/jscott3201/rusty-bacnet/releases/tag/v0.16.0) and the [changes waiting for the next release](https://github.com/jscott3201/rusty-bacnet/tree/dev/changelog.d) say what changed.
:::

One transport that runs both the client and server roles. The [Python reference](/rusty-bacnet/reference/python/) lists every group. Each page opens with its main classes, then the other classes, the dictionaries (`TypedDict`) and the type aliases, in stub order.

<!-- generated:start by website/scripts/reference-python.py; do not edit this page -->

## BACnetNode

One BACnet node on one link (#2617): a full client and, with a
Device, a full server, on one address. Made by its link's constructor,
`BACnetNode.bip(...)`, `BACnetNode.ipv6(...)`,
`BACnetNode.sc(...)`, `BACnetNode.mstp(...)` or, on a
`BACnetRouter`'s own application port, `BACnetNode.router(...)`;
`BACnetNode(...)` itself raises TypeError.

Give exactly one of `device_instance`, for a node with a Device, and
`silent=True`, for a node with none, which answers no Who-Is and
serves nothing; neither or both is a ValueError.

`node.client` is a `BACnetClient` and `node.server` a
`BACnetServer` (None on a silent node), the same two objects for the
node's life. Objects are added with `node.server.add_*` before
`start()`; once the node runs an `add_*` raises BacnetStateError.
A client call before `start()` or after `close()` raises
BacnetStateError, and so do the server's calls other than `add_*`
and its configuration. Their own `start()`, `stop()` and the
client's `async with` raise RuntimeError: the node starts and stops
them.

A start takes the objects added to `node.server` and builds the node
from them; `close()` stops it. After `close()` the program adds its
objects again before the next `start()`: the run's objects, with
what peers wrote to them, go with it. A start refused before the node
runs gives the objects back. The server's configuration (its Audit
recipient, Reporters and their settings, Audit Log parents, device
bindings and Audit sink) persists across runs and may change between
them; no call clears it. A start reads it when it takes the objects,
after `start()` has returned its awaitable: a call before that
applies to the run, and one after it raises RuntimeError. A restart
needs each configured Reporter and the sink's Audit Log added again;
otherwise the start raises ValueError ("no pending Audit Reporter
object with instance N", "no pending Audit Log object with instance
N"). An Audit Log added again under its instance keeps its parent and
forwards to it.

A start checks the configuration before it opens the link, so a fault
there dials no hub and opens no serial port. It opens the link before it
puts the objects in the node's database: on BACnet/SC it reads the TLS
files and waits for the hub, on MS/TP it opens the serial port, on a
router it takes the router's port. So a start that fails there, is
cancelled there or meets a `close()` there gives the objects back. One
cancelled after that finishes, then stops the run, and its objects are
spent: add them again before the next start. A cancelled start raises
CancelledError. A start that meets a `close()` while it checks or
opens the link raises RuntimeError ("node startup cancelled by close");
a `close()` that comes later lets the start return, then stops the
run, whose objects are spent. An `add_*` of an object given back
raises ValueError as a duplicate.

What a cancelled start gives back returns a moment after the cancel, so
an `add_*` or a `start()` straight after it can be refused as still
in progress: `await node.close()` first, which waits for that start
to end.

When a start is refused once the node runs and its objects can't be
given back, or the node doesn't stop, the error is a RuntimeError that
says so, with the refusal as its `__cause__`.

Each constructor takes its link's keywords without a link prefix
(`hub`, not `sc_hub`), and a keyword of another link is a
TypeError. The keywords every link shares:

- The Device: `device_name`, `vendor_id`, `device_uuid`,
`network_number` and `network_port_instance` (the Network Port
for the link), `registered_network_port`, `max_apdu`,
`segmentation_supported`, `protocol_revision`,
`device_storage_path` and the source Audit Reporter's
`source_audit_reporter`, `audit_recipient` and
`audit_device_bindings`, as the endpoint classes take them
(`segmentation_supported` was their `segmentation`).
`max_apdu` left out is the most the link carries: 1476, or 480 on
MS/TP without `extended_frames`. `sc`, `mstp` and `router`
say which of the others differ there.
`audit_recipient` is the Device's one Audit recipient: beside it
`node.server.configure_audit_recipient(...)` and
`configure_audit_reporters(...)` raise ValueError. Add the Reporter
`source_audit_reporter` names with its settings,
`node.server.add_audit_reporter(1, "Source", audit_level=..., auditable_operations=...)`: without them that call raises ValueError,
and without the Reporter the start does.
- The requests, on either kind of node: `apdu_timeout_ms`,
`apdu_retries`, `apdu_segment_timeout_ms`,
`min_request_interval_ms`, `queue_capacity` and, on a silent
node, `max_apdu` as the largest answer its client accepts.
- The server: every non-link keyword of `BACnetServer()`, with its
name, default and refusals. `rpm_max_result_elements` is the
endpoint classes' `read_work_limit`.
- The client: `write_policy`, `resolve_scope`,
`accept_complex_ack_for_simple_services` and the `watch_*`
keywords, as `BACnetClient()` takes them.

On a silent node a Device keyword or a server keyword raises ValueError,
even at its default value: it would have nothing to act on. So that the
node can tell, those with a default show it as `...` here; it is the
default of the class the keyword comes from: `device_name="BACnet Device"`, `vendor_id=555`, `network_number=0`,
`network_port_instance=1`, `protocol_revision=22` and
`segmentation_supported=Segmentation.SEGMENTED_BOTH`, as on the
endpoint classes, and the server keywords' as on `BACnetServer()`.

The server's defaults are `BACnetServer()`'s, not the endpoint
classes': `mutation_policy` is `"permissive"`, so peers may write,
create and delete, and time synchronization is accepted.
`mutation_policy="read_only"` denies writes, creates and deletes and
leaves time synchronization to `time_sync_policy`; with
`time_sync_policy={"enabled": False}` it is the endpoint classes'
stance. A `reinit_password` without `on_reinitialize` makes
`start()` raise BacnetError.

Usage:

```python
node = BACnetNode.bip(1001, interface="192.168.1.10")
node.server.add_analog_input(1, "Zone Temp", present_value=21.5)
async with node:
    value = await node.client.read_property(
        "192.168.1.20:47808", oid, PropertyIdentifier.PRESENT_VALUE)
```

Properties:

- `client: BACnetClient`: The node's `BACnetClient`, the same object for the node's life.
- `server: BACnetServer | None`: The node's `BACnetServer`, the same object for the node's life, or None on a silent node.
- `device_instance: int | None`: The Device's instance, or None on a silent node.
- `vendor_id: int | None`: The Device's vendor identifier, or None on a silent node.
- `protocol_revision: int | None`: The Protocol\_Revision the Device claims, or None on a silent node.

### BACnetNode()

```python
BACnetNode(*_args: Any, **_kwargs: Any)
```

Raises TypeError naming the constructors.

### BACnetNode.bip

```python
@classmethod
def bip(
    cls,
    device_instance: Optional[int] = None,
    *,
    interface: str = "0.0.0.0",
    port: int = 0xBAC0,
    broadcast_address: str = "255.255.255.255",
    share_port_by_address: bool = False,
    share_wildcard_port: bool = False,
    bbmd: Optional[Bbmd] = None,
    foreign_device: Optional[ForeignDevice] = None,
    multicast: Optional[Multicast] = None,
    silent: bool = False,
    device_name: str = ...,
    vendor_id: int = ...,
    device_uuid: Optional[bytes] = None,
    network_number: int = ...,
    network_port_instance: int = ...,
    registered_network_port: Optional[int] = None,
    max_apdu: Optional[int] = None,
    segmentation_supported: Segmentation = ...,
    apdu_timeout_ms: int = 6000,
    apdu_retries: int = 3,
    apdu_segment_timeout_ms: int = 5000,
    min_request_interval_ms: int = 0,
    queue_capacity: int = 256,
    protocol_revision: int = ...,
    device_storage_path: Optional[str] = None,
    source_audit_reporter: Optional[ObjectIdentifier] = None,
    audit_recipient: Optional[AuditRecipientInput] = None,
    audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
    dcc_password: Optional[str] = None,
    dcc_policy: str = ...,
    dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
    dcc_disable_rate_limit: tuple[int, int] | None = None,
    reinit_password: Optional[str] = None,
    password_throttle: PasswordThrottle | None = None,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    max_confirmed_in_flight: int = ...,
    max_unconfirmed_in_flight: int = ...,
    max_confirmed_in_flight_per_peer: int = ...,
    max_unconfirmed_in_flight_per_peer: int = ...,
    confirmed_recovery_reserve: int = ...,
    max_recovery_in_flight_per_peer: int = ...,
    max_segmented_responses_per_peer: int = ...,
    rpm_max_result_elements: int = ...,
    rpm_max_service_ack_bytes: int = ...,
    alarm_summary_max_objects: int = ...,
    alarm_summary_max_service_ack_bytes: int = ...,
    enrollment_summary_max_objects: int = ...,
    enrollment_summary_max_service_ack_bytes: int = ...,
    atomic_read_file_max_requested_stream_octets: int = ...,
    atomic_read_file_max_requested_records: int = ...,
    atomic_read_file_max_service_ack_bytes: int = ...,
    atomic_write_file_max_stream_payload_octets: int = ...,
    atomic_write_file_max_records: int = ...,
    atomic_write_file_max_record_payload_bytes: int = ...,
    read_range_max_returned_items: int = ...,
    read_range_max_service_ack_bytes: int = ...,
    event_information_max_objects: int = ...,
    event_information_max_returned_summaries: int = ...,
    event_information_max_service_ack_bytes: int = ...,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    utc_offset_minutes: int = ...,
    daylight_savings: bool = ...,
    clock_zone_writable: bool = ...,
    write_policy: Optional[WritePolicy] = None,
    resolve_scope: Literal["local", "global"] | int | None = None,
    accept_complex_ack_for_simple_services: bool = False,
    watch_lifetime_ms: int = 300000,
    watch_poll_interval_ms: int = 10000,
    watch_subscribe: bool = True,
) -> BACnetNode
```

A node on one B/IP UDP socket.

`interface` is the announced IPv4 address or an interface name;
`port` 0 asks for an ephemeral port, which `local_address()`
reports. `share_port_by_address`, `share_wildcard_port`,
`bbmd`, `foreign_device` and `multicast` read as
`BipEndpoint`'s keywords of the same names do.

### BACnetNode.ipv6

```python
@classmethod
def ipv6(
    cls,
    device_instance: Optional[int] = None,
    *,
    interface: str,
    port: int = 0xBAC0,
    share_wildcard_port: bool = False,
    foreign_device: Optional[ForeignDevice] = None,
    silent: bool = False,
    device_name: str = ...,
    vendor_id: int = ...,
    device_uuid: Optional[bytes] = None,
    network_number: int = ...,
    network_port_instance: int = ...,
    registered_network_port: Optional[int] = None,
    max_apdu: Optional[int] = None,
    segmentation_supported: Segmentation = ...,
    apdu_timeout_ms: int = 6000,
    apdu_retries: int = 3,
    apdu_segment_timeout_ms: int = 5000,
    min_request_interval_ms: int = 0,
    queue_capacity: int = 256,
    protocol_revision: int = ...,
    device_storage_path: Optional[str] = None,
    source_audit_reporter: Optional[ObjectIdentifier] = None,
    audit_recipient: Optional[AuditRecipientInput] = None,
    audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
    dcc_password: Optional[str] = None,
    dcc_policy: str = ...,
    dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
    dcc_disable_rate_limit: tuple[int, int] | None = None,
    reinit_password: Optional[str] = None,
    password_throttle: PasswordThrottle | None = None,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    max_confirmed_in_flight: int = ...,
    max_unconfirmed_in_flight: int = ...,
    max_confirmed_in_flight_per_peer: int = ...,
    max_unconfirmed_in_flight_per_peer: int = ...,
    confirmed_recovery_reserve: int = ...,
    max_recovery_in_flight_per_peer: int = ...,
    max_segmented_responses_per_peer: int = ...,
    rpm_max_result_elements: int = ...,
    rpm_max_service_ack_bytes: int = ...,
    alarm_summary_max_objects: int = ...,
    alarm_summary_max_service_ack_bytes: int = ...,
    enrollment_summary_max_objects: int = ...,
    enrollment_summary_max_service_ack_bytes: int = ...,
    atomic_read_file_max_requested_stream_octets: int = ...,
    atomic_read_file_max_requested_records: int = ...,
    atomic_read_file_max_service_ack_bytes: int = ...,
    atomic_write_file_max_stream_payload_octets: int = ...,
    atomic_write_file_max_records: int = ...,
    atomic_write_file_max_record_payload_bytes: int = ...,
    read_range_max_returned_items: int = ...,
    read_range_max_service_ack_bytes: int = ...,
    event_information_max_objects: int = ...,
    event_information_max_returned_summaries: int = ...,
    event_information_max_service_ack_bytes: int = ...,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    utc_offset_minutes: int = ...,
    daylight_savings: bool = ...,
    clock_zone_writable: bool = ...,
    write_policy: Optional[WritePolicy] = None,
    resolve_scope: Literal["local", "global"] | int | None = None,
    accept_complex_ack_for_simple_services: bool = False,
    watch_lifetime_ms: int = 300000,
    watch_poll_interval_ms: int = 10000,
    watch_subscribe: bool = True,
) -> BACnetNode
```

A node on one B/IPv6 UDP socket on `interface`, an IPv6
address. A node with a Device takes the VMAC its device instance
gives it (Clause H.7.2); a silent node a random one.
`share_wildcard_port` and `foreign_device` read as
`BACnetClient(transport="ipv6")`'s keywords of the same names
do.

### BACnetNode.sc

```python
@classmethod
def sc(
    cls,
    device_instance: Optional[int] = None,
    *,
    hub: str,
    vmac: bytes,
    device_uuid: bytes,
    ca_cert: str,
    client_cert: str,
    client_key: str,
    heartbeat_interval_ms: int = 30000,
    heartbeat_timeout_ms: int = 60000,
    reconnect: Optional[ScReconnect] = None,
    failover_hub: str | None = None,
    connect_timeout_ms: int | None = None,
    key_exchange: ScKeyExchangePolicy = "prefer-hybrid",
    peer_chain_limit: int = 4,
    hub_name_check: ScHubNameCheck = "required",
    hub_key_pins: Sequence[str] | None = None,
    authentication: ScAuthenticationPolicy = "any-supported",
    npdu_per_origin_limit: int | None = None,
    control_rate_limit: tuple[int, int] | None = None,
    operational_certificate_file: int | None = None,
    issuer_certificate_files: tuple[int, int] | None = None,
    certificate_signing_request_file: int | None = None,
    port_change_policy: Literal["deny_all"] | ScPortChangeHandler | None = None,
    certificate_storage: Optional[str] = None,
    silent: bool = False,
    device_name: str = ...,
    vendor_id: int = ...,
    network_number: int = ...,
    network_port_instance: int = ...,
    registered_network_port: Optional[int] = None,
    max_apdu: Optional[int] = None,
    segmentation_supported: Segmentation = ...,
    apdu_timeout_ms: int = 6000,
    apdu_retries: int = 3,
    apdu_segment_timeout_ms: int = 5000,
    min_request_interval_ms: int = 0,
    queue_capacity: int = 256,
    protocol_revision: int = ...,
    device_storage_path: Optional[str] = None,
    source_audit_reporter: Optional[ObjectIdentifier] = None,
    audit_recipient: Optional[AuditRecipientInput] = None,
    audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
    dcc_password: Optional[str] = None,
    dcc_policy: str = ...,
    dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
    dcc_disable_rate_limit: tuple[int, int] | None = None,
    reinit_password: Optional[str] = None,
    password_throttle: PasswordThrottle | None = None,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    max_confirmed_in_flight: int = ...,
    max_unconfirmed_in_flight: int = ...,
    max_confirmed_in_flight_per_peer: int = ...,
    max_unconfirmed_in_flight_per_peer: int = ...,
    confirmed_recovery_reserve: int = ...,
    max_recovery_in_flight_per_peer: int = ...,
    max_segmented_responses_per_peer: int = ...,
    rpm_max_result_elements: int = ...,
    rpm_max_service_ack_bytes: int = ...,
    alarm_summary_max_objects: int = ...,
    alarm_summary_max_service_ack_bytes: int = ...,
    enrollment_summary_max_objects: int = ...,
    enrollment_summary_max_service_ack_bytes: int = ...,
    atomic_read_file_max_requested_stream_octets: int = ...,
    atomic_read_file_max_requested_records: int = ...,
    atomic_read_file_max_service_ack_bytes: int = ...,
    atomic_write_file_max_stream_payload_octets: int = ...,
    atomic_write_file_max_records: int = ...,
    atomic_write_file_max_record_payload_bytes: int = ...,
    read_range_max_returned_items: int = ...,
    read_range_max_service_ack_bytes: int = ...,
    event_information_max_objects: int = ...,
    event_information_max_returned_summaries: int = ...,
    event_information_max_service_ack_bytes: int = ...,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    utc_offset_minutes: int = ...,
    daylight_savings: bool = ...,
    clock_zone_writable: bool = ...,
    write_policy: Optional[WritePolicy] = None,
    resolve_scope: Literal["local", "global"] | int | None = None,
    accept_complex_ack_for_simple_services: bool = False,
    watch_lifetime_ms: int = 300000,
    watch_poll_interval_ms: int = 10000,
    watch_subscribe: bool = True,
) -> BACnetNode
```

A node on one BACnet/SC hub connection.

`hub` is the hub's `wss://` URL and `vmac` this node's six-byte
VMAC. `device_uuid` (16 bytes, not all zero) is the node's one
lasting identity: the link sends it to the hub, also on a silent
node, and a node with a Device has it as the Device's UUID.
`ca_cert`, `client_cert` and `client_key` are PEM file paths,
read at each start, never here.

The other link keywords read as `BACnetClient`'s with `sc_`
before the name do: `heartbeat_interval_ms`,
`heartbeat_timeout_ms`, `failover_hub` (needs `reconnect`),
`connect_timeout_ms`, `key_exchange`, `peer_chain_limit`,
`hub_name_check`, `hub_key_pins`, `authentication`,
`npdu_per_origin_limit` and `control_rate_limit`; `reconnect`
has the same name there.

`operational_certificate_file`, `issuer_certificate_files` and
`certificate_signing_request_file` name the File instances the
Device's Network Port points at, as on `ScEndpoint`. They describe
the Device, so a silent node refuses them with ValueError.

`port_change_policy` and `certificate_storage` (#2852) are
`BACnetServer`'s `sc_port_change_policy` and
`sc_certificate_storage`, for the Device's Network Port, which the
node has without a call; a silent node refuses them too.

`protocol_revision=24` lets peers change the port's certificates,
so `start()` refuses it with BacnetError, before it dials the hub,
without `certificate_storage`, `on_reinitialize`, `reconnect` or
another of the pieces `BACnetServer` lists there.
`registered_network_port` raises ValueError: only the B/IP and
B/IPv6 constructors register one.

The connection's events and state are `node.client`'s:
`connection_events()`, whose first caller in a run starts at that
run's first connect, and `connection_status()`.

### BACnetNode.mstp

```python
@classmethod
def mstp(
    cls,
    device_instance: Optional[int] = None,
    *,
    serial_port: str,
    mac: int = 1,
    baud: int = 38400,
    max_master: int = 127,
    max_info_frames: int = 1,
    extended_frames: bool = False,
    echo: bool = False,
    echo_grace_ms: Optional[int] = None,
    transmit_latency_pad_ms: Optional[int] = None,
    usage_timeout_ms: Optional[int] = None,
    reply_timeout_ms: Optional[int] = None,
    silent: bool = False,
    device_name: str = ...,
    vendor_id: int = ...,
    device_uuid: Optional[bytes] = None,
    network_number: int = ...,
    network_port_instance: int = ...,
    registered_network_port: Optional[int] = None,
    max_apdu: Optional[int] = None,
    segmentation_supported: Segmentation = ...,
    apdu_timeout_ms: int = 6000,
    apdu_retries: int = 3,
    apdu_segment_timeout_ms: int = 5000,
    min_request_interval_ms: int = 0,
    queue_capacity: int = 256,
    protocol_revision: int = ...,
    device_storage_path: Optional[str] = None,
    source_audit_reporter: Optional[ObjectIdentifier] = None,
    audit_recipient: Optional[AuditRecipientInput] = None,
    audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
    dcc_password: Optional[str] = None,
    dcc_policy: str = ...,
    dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
    dcc_disable_rate_limit: tuple[int, int] | None = None,
    reinit_password: Optional[str] = None,
    password_throttle: PasswordThrottle | None = None,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    max_confirmed_in_flight: int = ...,
    max_unconfirmed_in_flight: int = ...,
    max_confirmed_in_flight_per_peer: int = ...,
    max_unconfirmed_in_flight_per_peer: int = ...,
    confirmed_recovery_reserve: int = ...,
    max_recovery_in_flight_per_peer: int = ...,
    max_segmented_responses_per_peer: int = ...,
    rpm_max_result_elements: int = ...,
    rpm_max_service_ack_bytes: int = ...,
    alarm_summary_max_objects: int = ...,
    alarm_summary_max_service_ack_bytes: int = ...,
    enrollment_summary_max_objects: int = ...,
    enrollment_summary_max_service_ack_bytes: int = ...,
    atomic_read_file_max_requested_stream_octets: int = ...,
    atomic_read_file_max_requested_records: int = ...,
    atomic_read_file_max_service_ack_bytes: int = ...,
    atomic_write_file_max_stream_payload_octets: int = ...,
    atomic_write_file_max_records: int = ...,
    atomic_write_file_max_record_payload_bytes: int = ...,
    read_range_max_returned_items: int = ...,
    read_range_max_service_ack_bytes: int = ...,
    event_information_max_objects: int = ...,
    event_information_max_returned_summaries: int = ...,
    event_information_max_service_ack_bytes: int = ...,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    utc_offset_minutes: int = ...,
    daylight_savings: bool = ...,
    clock_zone_writable: bool = ...,
    write_policy: Optional[WritePolicy] = None,
    resolve_scope: Literal["local", "global"] | int | None = None,
    accept_complex_ack_for_simple_services: bool = False,
    watch_lifetime_ms: int = 300000,
    watch_poll_interval_ms: int = 10000,
    watch_subscribe: bool = True,
) -> BACnetNode
```

A node on one MS/TP serial port, as one master station.

`serial_port` is the device's path or name, opened at each start
and never here: a port that doesn't open makes `start()` raise
BacnetTransportError, with the objects still on `node.server`.
`mac` is this node's station.

The other link keywords read as `BACnetClient`'s with `mstp_`
before the name do: `baud`, `max_master`, `max_info_frames`,
`extended_frames`, `echo`, `echo_grace_ms`,
`transmit_latency_pad_ms`, `usage_timeout_ms` and
`reply_timeout_ms`. A value out of range raises ValueError, as on
`MstpEndpoint`.

`max_apdu` left out is 480, or 1476 with `extended_frames=True`;
a given value over that raises ValueError.

The Device on MS/TP has no Network Port object, so
`network_number`, `network_port_instance` and
`registered_network_port` raise ValueError, even at their
defaults.

### BACnetNode.router

```python
@classmethod
def router(
    cls,
    router: BACnetRouter,
    device_instance: Optional[int] = None,
    *,
    silent: bool = False,
    device_name: str = ...,
    vendor_id: int = ...,
    device_uuid: Optional[bytes] = None,
    network_number: int = ...,
    network_port_instance: int = ...,
    registered_network_port: Optional[int] = None,
    max_apdu: Optional[int] = None,
    segmentation_supported: Segmentation = ...,
    apdu_timeout_ms: int = 6000,
    apdu_retries: int = 3,
    apdu_segment_timeout_ms: int = 5000,
    min_request_interval_ms: int = 0,
    queue_capacity: int = 256,
    protocol_revision: int = ...,
    device_storage_path: Optional[str] = None,
    source_audit_reporter: Optional[ObjectIdentifier] = None,
    audit_recipient: Optional[AuditRecipientInput] = None,
    audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
    dcc_password: Optional[str] = None,
    dcc_policy: str = ...,
    dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
    dcc_disable_rate_limit: tuple[int, int] | None = None,
    reinit_password: Optional[str] = None,
    password_throttle: PasswordThrottle | None = None,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    max_confirmed_in_flight: int = ...,
    max_unconfirmed_in_flight: int = ...,
    max_confirmed_in_flight_per_peer: int = ...,
    max_unconfirmed_in_flight_per_peer: int = ...,
    confirmed_recovery_reserve: int = ...,
    max_recovery_in_flight_per_peer: int = ...,
    max_segmented_responses_per_peer: int = ...,
    rpm_max_result_elements: int = ...,
    rpm_max_service_ack_bytes: int = ...,
    alarm_summary_max_objects: int = ...,
    alarm_summary_max_service_ack_bytes: int = ...,
    enrollment_summary_max_objects: int = ...,
    enrollment_summary_max_service_ack_bytes: int = ...,
    atomic_read_file_max_requested_stream_octets: int = ...,
    atomic_read_file_max_requested_records: int = ...,
    atomic_read_file_max_service_ack_bytes: int = ...,
    atomic_write_file_max_stream_payload_octets: int = ...,
    atomic_write_file_max_records: int = ...,
    atomic_write_file_max_record_payload_bytes: int = ...,
    read_range_max_returned_items: int = ...,
    read_range_max_service_ack_bytes: int = ...,
    event_information_max_objects: int = ...,
    event_information_max_returned_summaries: int = ...,
    event_information_max_service_ack_bytes: int = ...,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    utc_offset_minutes: int = ...,
    daylight_savings: bool = ...,
    clock_zone_writable: bool = ...,
    write_policy: Optional[WritePolicy] = None,
    resolve_scope: Literal["local", "global"] | int | None = None,
    accept_complex_ack_for_simple_services: bool = False,
    watch_lifetime_ms: int = 300000,
    watch_poll_interval_ms: int = 10000,
    watch_subscribe: bool = True,
) -> BACnetNode
```

A node on the application port of `router`, a `BACnetRouter`
built with `application=True` (#3191); a router without it raises
ValueError.

The node is on each of the router's networks, at the router's own
address there, and its Device is the router's. A local broadcast,
such as its I-Am, goes to each of them, isolated ports included, and
an answer goes back on the network its request came from. Name a
peer by its network, as on `BACnetClient(transport="router")`: a
discovered device, `"5:1234"` or a `RoutedTarget`. An `ip:port`
names no one of the networks, and a request to it raises
BacnetError.

Start the router first: `start()` takes its port, and raises
BacnetStateError while the router doesn't run. A router makes one
port per start. It is spent once a node or a client has taken it,
also when that start then fails or the node closes: the next
`start()` raises RuntimeError until the router is restarted, with
`close()` and `start()`. A start that fails so gives the objects
back as on every link, and the same node starts with them after the
router's restart. Closing the node leaves the router forwarding.
Close the node before the router: once the router closes, each
request fails with BacnetStateError (state `"closed"`).

A router has one Network Port per router port, so
`network_number`, `network_port_instance` and
`registered_network_port`, which describe a node's one Network
Port, raise ValueError, even at their defaults. Add each to
`node.server` before the start, with
`add_bip_network_port(..., network_number=...)`.

`audit_device_bindings` takes a Device by its network and address,
as a `RoutedTarget` or `"5:0x0a000002bac0"`: a link address
names no one station here, and raises ValueError, as an
`audit_recipient` that is an address does.

`local_address()` is the first router port's `"ip:port"`; the
others are in `router.ports()`.

### BACnetNode.start

```python
def start(self) -> Awaitable[None]
```

Take the objects added to `node.server`, build the node on its
link and start both roles. A second start while it runs raises
BacnetStateError. A link that doesn't open gives the objects back,
and so does a start cancelled while it opens (see the class
docs).

### BACnetNode.close

```python
def close(self) -> Awaitable[None]
```

Stop both roles and release the link; safe before start and
twice.

### BACnetNode.__aenter__

```python
def __aenter__(self) -> Awaitable[BACnetNode]
```

### BACnetNode.__aexit__

```python
def __aexit__(
    self,
    _exc_type: Any = None,
    _exc_val: Any = None,
    _exc_tb: Any = None,
) -> Awaitable[None]
```

### BACnetNode.local_address

```python
def local_address(self) -> Awaitable[str]
```

The node's address while it runs: `"ip:port"` on B/IP, the
VMAC as `"bip6:0x..."` on B/IPv6, the VMAC the link connected with
as `"xx:xx:xx:xx:xx:xx"` on BACnet/SC, the station in decimal on
MS/TP, and the first router port's `"ip:port"` on a router.
BacnetStateError before start and after close.

### BACnetNode.status

```python
def status(self) -> Awaitable[NodeStatus]
```

Bounded snapshot: liveness, identity, link, leases and counters.
BacnetStateError before start and after close.

### BACnetNode.broadcast_i_am

```python
def broadcast_i_am(self) -> Awaitable[None]
```

Broadcast one I-Am for the node's Device. BacnetStateError when
the node isn't running; BacnetError on a silent node.

## BipEndpoint

B/IP endpoint: one UDP socket that both initiates and executes.

Two separately constructed objects (`BACnetClient` + `BACnetServer`)
are two connections (two sockets/ports). The endpoint is the
one-transport path: one socket serves both roles.

Admission is lifecycle-lock acquisition, not Future creation. Explicit
second start raises BacnetError; context reentry returns this endpoint.
Close cancels pending connection preparation, then joins earlier admitted
startup and teardown. A later start may restart without old registrations.
Cancelled waiters do not abandon admitted node startup or cleanup;
cancellation can race publication, so always await close for cleanup.
Setup errors are delivered by awaiting start/context entry. BIPv6/Ethernet
have no endpoint owner.

The server role is a full `BACnetServer` (#2617), from
`await endpoint.server()`: it executes the services a standalone server
does, answers Who-Is and Who-Has, and lists those services in the
Device's Protocol\_Services\_Supported. Without `mutation_policy` it is
read-only: a peer's write, create or delete is denied with SERVICES /
SERVICE\_REQUEST\_DENIED, and reads, discovery, COV subscriptions and alarm
acknowledgments are answered. Time synchronization is off on every
endpoint until `time_sync_policy` turns it on, whatever the
`mutation_policy`: a default that differs from `BACnetServer()`'s.

`segmentation` (default `Segmentation.SEGMENTED_BOTH`, #2617) is the
Device's Segmentation\_Supported, and both roles do what it says: the
server reassembles segmented requests and sends long answers in segments,
and `client()` takes segmented answers and sends a long request in
segments, each only where the value allows it. A request that would
need segments the endpoint doesn't send fails before anything goes out.
`Segmentation.NO_SEGMENTATION` keeps every request and answer to one
APDU, for a constrained link or a peer that can't segment.
`BACnetServer()` has the same default. The keyword-only
`apdu_segment_timeout_ms` (default 5000, positive when
segmenting) is the Device's APDU\_Segment\_Timeout, which both roles use
while they segment. `client()` reassembles a segmented COV
notification while the Device takes segments (#2646).

The keyword-only `protocol_revision` (default 22) is the
Protocol\_Revision the Device claims, 22, 23 or 24, as
`BACnetServer`'s is (#2846); any other value raises ValueError naming
the three. The `protocol_revision` property reads it.

`device_instance` takes 0 to 4194302. Instance 4194303 is reserved, as
no object may have it, so it, or anything larger, raises ValueError at
construction (#2171).

For B/IP, `interface` accepts an IPv4 literal or the exact OS interface
name (the adapter friendly name on Windows), resolved once, at
construction, to one usable IPv4 address; `broadcast_address` is not
derived from it. See "Selecting an interface" in docs/python-api.md.

Properties:

- `device_instance: int`
- `vendor_id: int`
- `protocol_revision: int`: The Protocol\_Revision the Device claims: the constructor's `protocol_revision` (#2846).

### BipEndpoint()

```python
BipEndpoint(
    device_instance: int,
    device_name: str = "BACnet Device",
    vendor_id: int = 555,
    interface: str = "0.0.0.0",
    port: int = 0xBAC0,
    broadcast_address: str = "255.255.255.255",
    network_number: int = 0,
    network_port_instance: int = 1,
    max_apdu: int = 1476,
    segmentation: Optional[Segmentation] = None,
    device_uuid: Optional[Union[bytes, bytearray]] = None,
    queue_capacity: int = 256,
    apdu_timeout_ms: int = 6000,
    apdu_retries: int = 3,
    registered_network_port: Optional[int] = None,
    *,
    apdu_segment_timeout_ms: int = 5000,
    protocol_revision: int = 22,
    read_work_limit: int = 256,
    share_port_by_address: bool = False,
    share_wildcard_port: bool = False,
    min_request_interval_ms: int = 0,
    bbmd: Optional[Bbmd] = None,
    foreign_device: Optional[ForeignDevice] = None,
    multicast: Optional[Multicast] = None,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    reinit_password: Optional[str] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler | None = None,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    device_storage_path: Optional[str] = None,
    source_audit_reporter: Optional[ObjectIdentifier] = None,
    audit_recipient: Optional[AuditRecipientInput] = None,
    audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
)
```

`mutation_policy` (#2617): who may change the endpoint's
objects, as `BACnetServer`'s keyword of the same name takes it:
`"permissive"` (any peer), `"deny_all"` (no peer, COV
subscriptions included), `"read_only"` (the stance the endpoint
takes without one) or a callable that gets a `MutationContext`
for each mutation and returns a bool, with that keyword's fail-closed
rules. Without it (None, the default) the server is read-only: every
write, create and delete is denied, and reads, discovery, COV
subscriptions and alarm acknowledgments are answered. Given one, the
server is the one `BACnetServer` with that policy is, but for time
synchronization. `cov_policy`: the server's `CovPolicy`, read as
`BACnetServer`'s is. `time_sync_policy`: None, the default, leaves
TimeSynchronization and UTCTimeSynchronization off whatever the
`mutation_policy`, a default that differs from `BACnetServer()`'s,
which takes every valid request; a `TimeSyncPolicy` dict, read as
`BACnetServer`'s is, turns them on (`{}` takes every valid
request). The application changes its objects through
`await endpoint.server()`, whose COV and event notifications follow
as on a standalone server, and records its own resets through that
server's `report_device_reset_local()`. `ScEndpoint` and
`MstpEndpoint` take all three too.

`device_storage_path` (#2730): the file in which the endpoint's
Device keeps what peers write to it, as `BACnetServer`'s keyword
of the same name: with a `mutation_policy` that lets peers write,
a written Description survives a restart. Without it, such a write
lasts until `close()`. A relative path is resolved here; an empty
one raises BacnetError; a file that can't be read or loaded raises
BacnetError at `start()`, naming the path.
`ScEndpoint` and `MstpEndpoint` take it too.

`source_audit_reporter` / `audit_recipient` /
`audit_device_bindings` (#2348): the Audit Reporter, added with
`add_audit_reporter`, through which the node reports the
ReinitializeDevice resets, backups and restores the server carries
out, its server's `report_device_reset_local()` calls and the reads
and writes of its `client()` (#2617), each filtered by the
Reporter's level and
operations. It needs `audit_recipient` (the Device's Audit
recipient) and a `mutation_policy` that decides writes, so that no
peer redirects the audit trail unasked: none or `"read_only"`,
`"deny_all"` or a callable, never `"permissive"` (ValueError).
The bindings are `(Device identifier, "ipv4:port")`
routes to recipient Devices, or `"network:0xMAC[:one-station]"` for one behind a
router on that network (#2371; network 1 to 65534, MAC 1 to 18
octets), or a `RoutedTarget` with no `router` for one there, the
form that can mark the address `one_station=True`, as the text
`"5:0xFF:one-station"` does (#2738; the
node learns the router, so one with a `router` raises
ValueError). A confirmed Reporter has no route to a Device bound at a
broadcast or group form on its network (`b"\xff"`, two octets
beginning `0x00` or `0xFF`, and the rest `RoutedTarget` lists)
and reads a configuration error; marked one station, it reaches
those `RoutedTarget` lifts. A Reporter identifier of another type and
the other shapes construction can check raise ValueError; a Reporter
that wasn't added raises BacnetError at start. `ScEndpoint` and
`MstpEndpoint` take them too, each binding address in its link's
format (#2357) or the routed form.
`on_reinitialize` / `after_reinitialize`: execute
ReinitializeDevice, as `BACnetServer`'s keywords do (#1566);
`reinit_password` (1 to 20 characters, else ValueError) is the
password a request must carry; it needs `on_reinitialize`, without
which `start()` raises BacnetError naming both. Without `on_reinitialize` the server denies every
ReinitializeDevice.
`bbmd` / `foreign_device` (at most one, else ValueError): run
the endpoint as a BBMD, or register it as a foreign device (#938).
`read_work_limit`: the server's ReadPropertyMultiple budget of
result rows, `BACnetServer`'s `rpm_max_result_elements`: a
ReadProperty counts its own row and a Group's member rows, a
ReadPropertyMultiple every result, and one past it is aborted with
OUT\_OF\_RESOURCES. Zero raises ValueError.
`share_port_by_address` (default False): bind the interface address
itself, so endpoints on other addresses of this host can share the
port. Needs an explicit interface. With `port=0` the endpoint opens
a free port, which `local_address()` reports, and takes unicast on
that interface address only; on macOS and the BSDs a receive-only
broadcast socket still binds `0.0.0.0` on the port, and drops
unicast. Broadcasts and unicast are still handled in the order they
arrived.
`share_wildcard_port` (default False): share an explicitly
requested port with other sockets on this host that bind it the
same way. By default the endpoint claims its port, and `start()`
raises when another socket holds it; with sharing, each unicast
reaches only one of the sockets on the port.
`min_request_interval_ms` (default 0, no pacing; at most 3,600,000,
else ValueError) paces the client role's confirmed requests to each
destination exactly as `BACnetClient`'s keyword does (#1542). A
retry keeps its request's turn; replies, notifications and
unconfirmed requests aren't paced.
`apdu_timeout_ms` (default 6000) must be 1 to 4294967295, the
range a Device can state, else ValueError.

### BipEndpoint.add_analog_input

```python
def add_analog_input(
    self,
    instance: int,
    name: str,
    units: EngineeringUnits | int = 62,
    present_value: float | None = None,
    *,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    high_limit: float | None = None,
    low_limit: float | None = None,
    deadband: float | None = None,
    limit_enable: BitString | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register an Analog Input before start.

`present_value` (a finite number) sets Present\_Value directly, as
a reading from the application; None gives none, and Present\_Value
starts at 0.0. NaN or an infinity raises BacnetProtocolError
VALUE\_OUT\_OF\_RANGE. Every point builder checks its registration as
`BACnetServer.add_analog_input` says, with the same code (#2711).

Profile keywords as on `BACnetServer.add_analog_input`: each
provisions its optional row, served only when given. The parameter
keywords set those parameters as there, with the same checks.

### BipEndpoint.add_analog_output

```python
def add_analog_output(
    self,
    instance: int,
    name: str,
    units: EngineeringUnits | int = 62,
    *,
    present_value: float | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    high_limit: float | None = None,
    low_limit: float | None = None,
    deadband: float | None = None,
    limit_enable: BitString | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register an Analog Output before start.

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. `None` keeps the object type's default.

### BipEndpoint.add_binary_output

```python
def add_binary_output(
    self,
    instance: int,
    name: str,
    *,
    present_value: int | None = None,
    polarity: Polarity | int = 0,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Binary Output before start.

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. `None` keeps the object type's default.

### BipEndpoint.add_multistate_input

```python
def add_multistate_input(
    self,
    instance: int,
    name: str,
    number_of_states: int,
    *,
    present_value: int | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_values: list[int] | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Multi-state Input before start.

`present_value` sets Present\_Value directly. `None` keeps the
object type's default. The three multi-state builders take 1 to
1024 states; another count raises BacnetError.

### BipEndpoint.add_multistate_output

```python
def add_multistate_output(
    self,
    instance: int,
    name: str,
    number_of_states: int,
    *,
    present_value: int | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Multi-state Output before start.

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. `None` keeps the object type's default.

### BipEndpoint.add_multistate_value

```python
def add_multistate_value(
    self,
    instance: int,
    name: str,
    number_of_states: int,
    *,
    present_value: int | None = None,
    present_value_access: Literal["commandable", "writable", "read_only"] = "commandable",
    value_source_tracking: bool = False,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_values: list[int] | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Multi-state Value before start.

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. `None`
keeps the object type's default.

### BipEndpoint.add_analog_value

```python
def add_analog_value(
    self,
    instance: int,
    name: str,
    units: EngineeringUnits | int = 62,
    *,
    present_value: float | None = None,
    present_value_access: Literal["commandable", "writable", "read_only"] = "commandable",
    value_source_tracking: bool = False,
    audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None,
    auditable_operations: int | None = None,
    audit_priority_filter: int | Literal["inherit"] | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    high_limit: float | None = None,
    low_limit: float | None = None,
    deadband: float | None = None,
    limit_enable: BitString | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Optional AV Audit rows: None is absent; priority 'inherit' is present NULL.

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. `None`
keeps the object type's default.

Access, Value\_Source, profile and parameter keywords as on
`BACnetServer.add_analog_value`; tracking on a commandable object
raises ValueError.

### BipEndpoint.add_binary_input

```python
def add_binary_input(
    self,
    instance: int,
    name: str,
    *,
    present_value: int | None = None,
    polarity: Polarity | int = 0,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_value: int | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Binary Input before start.

`present_value` is the logical value (already after Polarity): it
sets Present\_Value, and the object derives its physical input state
from it. Left as `None`, the object keeps its unset physical-input
state.

Profile keywords as on `add_analog_input`, `polarity`,
`alarm_value` and the delays as on `BACnetServer.add_binary_input`.

### BipEndpoint.add_binary_value

```python
def add_binary_value(
    self,
    instance: int,
    name: str,
    *,
    present_value: int | None = None,
    present_value_access: Literal["commandable", "writable", "read_only"] = "commandable",
    value_source_tracking: bool = False,
    audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None,
    auditable_operations: int | None = None,
    audit_priority_filter: int | Literal["inherit"] | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_value: int | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Optional BV Audit rows: None is absent; priority 'inherit' is present NULL.

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. `None`
keeps the object type's default.

Access, Value\_Source and profile keywords as on `add_analog_value`,
`alarm_value` and the delays as on `BACnetServer.add_binary_value`.

### BipEndpoint.add_audit_reporter

```python
def add_audit_reporter(
    self,
    instance: int,
    name: str,
    *,
    audit_level: Literal["none", "audit_config", "audit_all"],
    auditable_operations: int,
    issue_confirmed_notifications: bool = False,
) -> None
```

Add an Audit Reporter for `source_audit_reporter` to select
(#2348). `audit_level` and `auditable_operations` (bit n for
AuditOperation n) are required, as on
`BACnetServer.configure_audit_reporters`, and filter what the
node reports. Peers can't change them through an endpoint. A
Reporter that `source_audit_reporter` doesn't select records
nothing.

### BipEndpoint.add_group

```python
def add_group(
    self,
    instance: int,
    name: str,
    members: Optional[list[tuple[ObjectIdentifier, list[tuple[PropertyIdentifier, Optional[int]]]]]] = None,
) -> None
```

Group whose Present\_Value is rebuilt from `members` on each read.

`members` has the `read_property_multiple` spec shape. A member
with no properties, or one reporting a group's Present\_Value, raises
ValueError naming its position and the rule. Any property identifier
is taken, those ASHRAE assigns above 4194303 included. Indexes
outside unsigned32 raise OverflowError.

### BipEndpoint.start

```python
def start(self) -> Awaitable[None]
```

Admit one startup; second start while running raises BacnetError.

### BipEndpoint.close

```python
def close(self) -> Awaitable[None]
```

Join earlier startup and cleanup; idempotent and safe after cancellation.

### BipEndpoint.__aenter__

```python
def __aenter__(self) -> Awaitable[BipEndpoint]
```

### BipEndpoint.__aexit__

```python
def __aexit__(
    self,
    _exc_type: Any = None,
    _exc_val: Any = None,
    _exc_tb: Any = None,
) -> Awaitable[None]
```

### BipEndpoint.client

```python
def client(self) -> Awaitable[BACnetClient]
```

The `BACnetClient` on this endpoint's socket (#2617): the
standalone class, with all its calls, on the endpoint's one address.
While it runs, each call returns the same object; once its `stop()`
has finished, a fresh one. Its `stop()` and `async with` exit end
the client role alone; the endpoint's close stops it too, and calls
in flight end as a stopping client's do. RuntimeError before start,
after close, and while the last client is still stopping or its stop
failed (the error names the cause). On an endpoint built with
`source_audit_reporter`, the endpoint audits the client's reads
and writes (#2617).

### BipEndpoint.server

```python
def server(self) -> Awaitable[BACnetServer]
```

The `BACnetServer` the endpoint's node runs on its socket
(#2617): the standalone class, with its runtime calls, on the
endpoint's one address and its objects. Each call returns a new
handle on the one server. Its `start()` and `stop()` raise
RuntimeError: the endpoint starts it, and the endpoint's
`close()` stops it, after which its calls raise RuntimeError
rather than wait. RuntimeError before start and after close.

### BipEndpoint.local_address

```python
def local_address(self) -> Awaitable[str]
```

Active announced IP and actual UDP port; RuntimeError outside active state.

### BipEndpoint.status

```python
def status(self) -> Awaitable[EndpointStatus]
```

Bounded snapshot (RuntimeError before start/after close).

### BipEndpoint.foreign_registration

```python
def foreign_registration(self) -> Awaitable[ForeignRegistrationStatus]
```

How the foreign-device registration is going (#938), as for
`BACnetClient`. RuntimeError before start and after close.

### BipEndpoint.frames

```python
def frames(self, capacity: int = 1024) -> Awaitable[FrameIterator]
```

Observe the raw frames on the endpoint's own socket from now on,
beside both roles' traffic, `capacity` frames queued at most (1 to
65536, else ValueError). RuntimeError before start and after close.
Close ends the iterator; a restart needs a new one.

### BipEndpoint.i_am_arrivals

```python
def i_am_arrivals(self, capacity: int = 1024) -> Awaitable[IAmArrivalIterator]
```

Follow every I-Am the endpoint's socket receives from now on, as
`BACnetClient.i_am_arrivals` does (#2612). The endpoint's own I-Am
come back to it, from its own address and naming its own device
instance, is left out and counted in `own_echoes`; another
instance from that address is a record. RuntimeError before start
and after close. Close ends the iterator.

### BipEndpoint.read_bdt

```python
def read_bdt(self, address: str) -> Awaitable[list[tuple[str, str]]]
```

Read the Broadcast Distribution Table of the BBMD at `address`
(`"ip"` or `"ip:port"`) through this endpoint's own socket, beside
the roles' traffic (#2612), as `BACnetClient.read_bdt` does: the
same `("ip:port", "mask")` rows, and the same errors: a NAK raises
BacnetBvlcNakError with its `result_code` (0x0020 from a node that
is no BBMD), no answer within 3 seconds BacnetTimeoutError. A bad
address raises ValueError before I/O; RuntimeError before start and
after close, and for a read that `close()` cuts off (`close()`
doesn't wait for one). A cancelled read gives its request up, so the
same read can start again at once; the same read beside one still
running is refused, as `BACnetClient`'s is.

### BipEndpoint.read_fdt

```python
def read_fdt(self, address: str) -> Awaitable[list[FdtEntry]]
```

Read the Foreign Device Table of the BBMD at `address` through
this endpoint's own socket (#2612), as `BACnetClient.read_fdt`
does, with the errors of `read_bdt`. The BVLC writes stay on
`BACnetClient`.

### BipEndpoint.broadcast_i_am

```python
def broadcast_i_am(self) -> Awaitable[None]
```

Broadcast one I-Am consistent with the composed identity.

## ScEndpoint

SC endpoint: one hub connection that both initiates and executes.

`sc_device_uuid` is the single durable lifetime identity for both the
hub dial and DEVICE\_UUID. Lifecycle, `segmentation` (default
`SEGMENTED_BOTH`), `apdu_segment_timeout_ms` and
`protocol_revision` mirror `BipEndpoint`, but 24 raises ValueError:
on BACnet/SC it needs storage for the device's certificates, which
`BACnetNode.sc` takes (#2852).
`device_instance` takes 0 to 4194302, as there: 4194303 or more raises
ValueError at construction (#2171).

Properties:

- `device_instance: int`
- `vendor_id: int`
- `protocol_revision: int`: The Protocol\_Revision the Device claims: the constructor's `protocol_revision` (#2846).

### ScEndpoint()

```python
ScEndpoint(
    device_instance: int,
    sc_hub: str,
    sc_vmac: Union[bytes, bytearray],
    sc_ca_cert: str,
    sc_client_cert: str,
    sc_client_key: str,
    *,
    sc_device_uuid: Union[bytes, bytearray],
    device_name: str = "BACnet Device",
    vendor_id: int = 555,
    sc_heartbeat_interval_ms: int = 30000,
    sc_heartbeat_timeout_ms: int = 60000,
    network_number: int = 0,
    network_port_instance: int = 2,
    operational_certificate_file: int | None = None,
    issuer_certificate_files: tuple[int, int] | None = None,
    certificate_signing_request_file: int | None = None,
    max_apdu: int = 1476,
    segmentation: Optional[Segmentation] = None,
    apdu_segment_timeout_ms: int = 5000,
    protocol_revision: int = 22,
    queue_capacity: int = 256,
    read_work_limit: int = 256,
    min_request_interval_ms: int = 0,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    reinit_password: Optional[str] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler | None = None,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    device_storage_path: Optional[str] = None,
    source_audit_reporter: Optional[ObjectIdentifier] = None,
    audit_recipient: Optional[AuditRecipientInput] = None,
    audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
    reconnect: Optional[ScReconnect] = None,
    sc_failover_hub: str | None = None,
    sc_connect_timeout_ms: int | None = None,
    sc_key_exchange: ScKeyExchangePolicy = "prefer-hybrid",
    sc_peer_chain_limit: int = 4,
    sc_hub_name_check: ScHubNameCheck = "required",
    sc_hub_key_pins: Sequence[str] | None = None,
    sc_authentication: ScAuthenticationPolicy = "any-supported",
)
```

`read_work_limit`, `min_request_interval_ms`,
`on_reinitialize`, `after_reinitialize`, `reinit_password`,
`mutation_policy`, `cov_policy`, `time_sync_policy` and
`device_storage_path` are as for `BipEndpoint`.

`source_audit_reporter` / `audit_recipient` /
`audit_device_bindings`: as on `BipEndpoint` (#2357), each
binding address a VMAC as `local_address()` gives it
(`"xx:xx:xx:xx:xx:xx"`) or as twelve hex digits, or a routed
`"network:0xMAC[:one-station]"` or `RoutedTarget`. An address
`audit_recipient` takes another node's VMAC: never the broadcast
or all-zero VMAC or this endpoint's own.

`reconnect`, `sc_failover_hub` and `sc_connect_timeout_ms`: as
on `BACnetClient` (#1946). `reconnect` (an `ScReconnect`)
redials a lost hub; `sc_failover_hub` (needs `reconnect`, else
ValueError) is a second hub's `wss://` URL, dialled with the same
TLS settings when the primary can't be reached, and the endpoint
keeps trying the primary and returns to it. `sc_connect_timeout_ms`
(at least 1, default 10000) bounds each hub dial and Connect-Request.
Follow the link with `connection_events()` and
`connection_status()`.

`sc_key_exchange` (#2871): the TLS key-exchange policy of every
hub dial, an `ScKeyExchangePolicy` name; any other value raises
ValueError.

`sc_peer_chain_limit` (#2891): how many certificates the hub may
present, its own included (default 4, 1 to 16; ValueError outside
that, OverflowError when negative). A longer chain is refused
before any of it is checked. It counts certificates, not bytes.

`sc_hub_name_check` and `sc_hub_key_pins` (#2855): as on
`BACnetClient`, on dials to either hub URL.

`sc_authentication` (#2872): the TLS authentication policy of
every hub dial, an `ScAuthenticationPolicy` name; any other value
raises ValueError, and so does `"ml-dsa-required"` without
`sc_key_exchange="hybrid-required"`.

`network_port_instance`'s BACnet/SC Network Port reports the
VMAC the link connected with as its MAC\_Address, which a hub's
duplicate refusal can change (#2852).
`operational_certificate_file`, `issuer_certificate_files` and
`certificate_signing_request_file` name the File instances its
certificate rows point at: one, a pair and one, all four distinct
and each left out keeping its default (4194299, (4194300, 4194301)
and 4194302); a repeated or unaddressable instance raises
ValueError. The Files themselves come with protocol revision 24.

### ScEndpoint.add_analog_input

```python
def add_analog_input(
    self,
    instance: int,
    name: str,
    units: EngineeringUnits | int = 62,
    present_value: float | None = None,
    *,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    high_limit: float | None = None,
    low_limit: float | None = None,
    deadband: float | None = None,
    limit_enable: BitString | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register an Analog Input before start.

`present_value` (a finite number) sets Present\_Value directly, as
a reading from the application; None gives none, and Present\_Value
starts at 0.0. NaN or an infinity raises BacnetProtocolError
VALUE\_OUT\_OF\_RANGE. Every point builder checks its registration as
`BACnetServer.add_analog_input` says, with the same code (#2711).

Profile keywords as on `BACnetServer.add_analog_input`: each
provisions its optional row, served only when given. The parameter
keywords set those parameters as there, with the same checks.

### ScEndpoint.add_analog_output

```python
def add_analog_output(
    self,
    instance: int,
    name: str,
    units: EngineeringUnits | int = 62,
    *,
    present_value: float | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    high_limit: float | None = None,
    low_limit: float | None = None,
    deadband: float | None = None,
    limit_enable: BitString | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register an Analog Output before start.

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. `None` keeps the object type's default.

### ScEndpoint.add_binary_output

```python
def add_binary_output(
    self,
    instance: int,
    name: str,
    *,
    present_value: int | None = None,
    polarity: Polarity | int = 0,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Binary Output before start.

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. `None` keeps the object type's default.

### ScEndpoint.add_multistate_input

```python
def add_multistate_input(
    self,
    instance: int,
    name: str,
    number_of_states: int,
    *,
    present_value: int | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_values: list[int] | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Multi-state Input before start.

`present_value` sets Present\_Value directly. `None` keeps the
object type's default. The three multi-state builders take 1 to
1024 states; another count raises BacnetError.

### ScEndpoint.add_multistate_output

```python
def add_multistate_output(
    self,
    instance: int,
    name: str,
    number_of_states: int,
    *,
    present_value: int | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Multi-state Output before start.

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. `None` keeps the object type's default.

### ScEndpoint.add_multistate_value

```python
def add_multistate_value(
    self,
    instance: int,
    name: str,
    number_of_states: int,
    *,
    present_value: int | None = None,
    present_value_access: Literal["commandable", "writable", "read_only"] = "commandable",
    value_source_tracking: bool = False,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_values: list[int] | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Multi-state Value before start.

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. `None`
keeps the object type's default.

### ScEndpoint.add_analog_value

```python
def add_analog_value(
    self,
    instance: int,
    name: str,
    units: EngineeringUnits | int = 62,
    *,
    present_value: float | None = None,
    present_value_access: Literal["commandable", "writable", "read_only"] = "commandable",
    value_source_tracking: bool = False,
    audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None,
    auditable_operations: int | None = None,
    audit_priority_filter: int | Literal["inherit"] | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    high_limit: float | None = None,
    low_limit: float | None = None,
    deadband: float | None = None,
    limit_enable: BitString | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Optional AV Audit rows: None is absent; priority 'inherit' is present NULL.

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. `None`
keeps the object type's default.

Access, Value\_Source, profile and parameter keywords as on
`BACnetServer.add_analog_value`; tracking on a commandable object
raises ValueError.

### ScEndpoint.add_binary_input

```python
def add_binary_input(
    self,
    instance: int,
    name: str,
    *,
    present_value: int | None = None,
    polarity: Polarity | int = 0,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_value: int | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Binary Input before start.

`present_value` is the logical value (already after Polarity): it
sets Present\_Value, and the object derives its physical input state
from it. Left as `None`, the object keeps its unset physical-input
state.

Profile keywords as on `add_analog_input`, `polarity`,
`alarm_value` and the delays as on `BACnetServer.add_binary_input`.

### ScEndpoint.add_binary_value

```python
def add_binary_value(
    self,
    instance: int,
    name: str,
    *,
    present_value: int | None = None,
    present_value_access: Literal["commandable", "writable", "read_only"] = "commandable",
    value_source_tracking: bool = False,
    audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None,
    auditable_operations: int | None = None,
    audit_priority_filter: int | Literal["inherit"] | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_value: int | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Optional BV Audit rows: None is absent; priority 'inherit' is present NULL.

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. `None`
keeps the object type's default.

Access, Value\_Source and profile keywords as on `add_analog_value`,
`alarm_value` and the delays as on `BACnetServer.add_binary_value`.

### ScEndpoint.add_audit_reporter

```python
def add_audit_reporter(
    self,
    instance: int,
    name: str,
    *,
    audit_level: Literal["none", "audit_config", "audit_all"],
    auditable_operations: int,
    issue_confirmed_notifications: bool = False,
) -> None
```

Add an Audit Reporter for `source_audit_reporter` to select
(#2348). `audit_level` and `auditable_operations` (bit n for
AuditOperation n) are required, as on
`BACnetServer.configure_audit_reporters`, and filter what the
node reports. Peers can't change them through an endpoint. A
Reporter that `source_audit_reporter` doesn't select records
nothing.

### ScEndpoint.add_group

```python
def add_group(
    self,
    instance: int,
    name: str,
    members: Optional[list[tuple[ObjectIdentifier, list[tuple[PropertyIdentifier, Optional[int]]]]]] = None,
) -> None
```

Group whose Present\_Value is rebuilt from `members` on each read.

`members` has the `read_property_multiple` spec shape. A member
with no properties, or one reporting a group's Present\_Value, raises
ValueError naming its position and the rule. Any property identifier
is taken, those ASHRAE assigns above 4194303 included. Indexes
outside unsigned32 raise OverflowError.

### ScEndpoint.start

```python
def start(self) -> Awaitable[None]
```

Admit one hub connection; second start while running raises BacnetError.

### ScEndpoint.close

```python
def close(self) -> Awaitable[None]
```

Join earlier startup and cleanup; idempotent and safe after cancellation.

### ScEndpoint.__aenter__

```python
def __aenter__(self) -> Awaitable[ScEndpoint]
```

### ScEndpoint.__aexit__

```python
def __aexit__(
    self,
    _exc_type: Any = None,
    _exc_val: Any = None,
    _exc_tb: Any = None,
) -> Awaitable[None]
```

### ScEndpoint.client

```python
def client(self) -> Awaitable[BACnetClient]
```

The `BACnetClient` on this endpoint's hub connection (#2617): the
standalone class, with all its calls, on the endpoint's one address.
While it runs, each call returns the same object; once its `stop()`
has finished, a fresh one. Its `stop()` and `async with` exit end
the client role alone; the endpoint's close stops it too, and calls
in flight end as a stopping client's do. RuntimeError before start,
after close, and while the last client is still stopping or its stop
failed (the error names the cause). On an endpoint built with
`source_audit_reporter`, the endpoint audits the client's reads
and writes (#2617).

It starts after the hub link is up, so its `connection_events()`
begins at that call, after the first `connected`: read the link's
state at once with its `connection_status()`, or use this
endpoint's `connection_events()`, whose first call holds the
events from the start.

### ScEndpoint.server

```python
def server(self) -> Awaitable[BACnetServer]
```

The `BACnetServer` the endpoint's node runs on its hub
connection (#2617), as `BipEndpoint.server()` gives one.

### ScEndpoint.local_address

```python
def local_address(self) -> Awaitable[str]
```

VMAC hex for this SC node.

### ScEndpoint.status

```python
def status(self) -> Awaitable[EndpointStatus]
```

Bounded snapshot (RuntimeError before start/after close).

### ScEndpoint.broadcast_i_am

```python
def broadcast_i_am(self) -> Awaitable[None]
```

Broadcast one I-Am via the hub relay.

### ScEndpoint.connection_events

```python
def connection_events(self) -> Awaitable[ScEventIterator]
```

Subscribe to the SC hub-connector events (#1946), as
`BACnetClient.connection_events()` does. The first call after a
start gets the events since the node was built, starting with
the first `connected` (#1908); a later call gets the events from
that call on. A slow reader never holds up the connector: see
`ScEventIterator.missed`. Iteration ends when the endpoint closes.
RuntimeError before start or after close.

### ScEndpoint.connection_status

```python
def connection_status(self) -> Awaitable[ScLinkStatus]
```

Snapshot the SC hub link without I/O (#1946), as
`BACnetClient.connection_status()` does. RuntimeError before start
or after close.

### ScEndpoint.sc_peer_info

```python
def sc_peer_info(self) -> Awaitable[ScPeerInfo | None]
```

Observe the accepted active SC Hub without I/O, as
`BACnetClient.sc_peer_info()` does (#2889); None while the hub link
is down. RuntimeError before start or after close. Historical results
own data only. Observation time is not certificate validation time.

## MstpEndpoint

MS/TP endpoint: one serial owner that both initiates and executes.

Opens a real serial device via `TokioSerialPort` like the current
wrappers. Lifecycle, `segmentation` (default `SEGMENTED_BOTH`),
`apdu_segment_timeout_ms` and `protocol_revision` mirror
`BipEndpoint`.
`device_instance` takes 0 to 4194302, as there: 4194303 or more raises
ValueError at construction (#2171).

Properties:

- `device_instance: int`
- `vendor_id: int`
- `protocol_revision: int`: The Protocol\_Revision the Device claims: the constructor's `protocol_revision` (#2846).

### MstpEndpoint()

```python
MstpEndpoint(
    device_instance: int,
    serial_port: str,
    device_name: str = "BACnet Device",
    vendor_id: int = 555,
    mstp_baud: int = 38400,
    mstp_mac: int = 1,
    mstp_max_master: int = 127,
    mstp_max_info_frames: int = 1,
    max_apdu: int = 480,
    segmentation: Optional[Segmentation] = None,
    device_uuid: Optional[Union[bytes, bytearray]] = None,
    queue_capacity: int = 256,
    apdu_timeout_ms: int = 6000,
    apdu_retries: int = 3,
    *,
    apdu_segment_timeout_ms: int = 5000,
    protocol_revision: int = 22,
    read_work_limit: int = 256,
    min_request_interval_ms: int = 0,
    mstp_extended_frames: bool = False,
    mstp_echo: bool = False,
    mstp_echo_grace_ms: Optional[int] = None,
    mstp_transmit_latency_pad_ms: Optional[int] = None,
    mstp_usage_timeout_ms: Optional[int] = None,
    mstp_reply_timeout_ms: Optional[int] = None,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    reinit_password: Optional[str] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler | None = None,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    device_storage_path: Optional[str] = None,
    source_audit_reporter: Optional[ObjectIdentifier] = None,
    audit_recipient: Optional[AuditRecipientInput] = None,
    audit_device_bindings: Optional[list[tuple[ObjectIdentifier, str | RoutedTarget]]] = None,
)
```

`read_work_limit`, `min_request_interval_ms`,
`on_reinitialize`, `after_reinitialize`, `reinit_password`,
`mutation_policy`, `cov_policy`, `time_sync_policy` and
`device_storage_path` are as for `BipEndpoint`, and so is the
range of `apdu_timeout_ms`. Here
`after_reinitialize` runs once the SimpleACK is queued, before the
token sends it: stopping the endpoint at once can drop the reply, so
wait a short while first.

`max_apdu` must fit the link: 480 by default, or 1476 with
`mstp_extended_frames=True`, which turns on extended frames (Types
32 and 33, NPDUs of up to 1497 octets) as for `BACnetClient`.
Every node on the link must then take extended frames; each port's
transmit queues reserve 768 KiB instead of 272 KiB.

`mstp_echo=True` declares an adapter that returns every octet the
station sends, and `mstp_echo_grace_ms` how long after a frame its
echo may still arrive (None: 40 ms), as for `BACnetClient`. A grace
of 0, or one given without `mstp_echo=True`, raises ValueError here;
a negative grace, or one above 4294967295, raises OverflowError.

`mstp_transmit_latency_pad_ms`, `mstp_usage_timeout_ms` and
`mstp_reply_timeout_ms` are as for `BACnetClient`, but a value
out of range raises ValueError here.

`source_audit_reporter` / `audit_recipient` /
`audit_device_bindings`: as on `BipEndpoint` (#2357), each
binding address a station in decimal digits, as `local_address()`
gives it (`"2"`), or a routed `"network:0xMAC[:one-station]"` or
`RoutedTarget`. An address
`audit_recipient` takes another station: never 255 or this
endpoint's own.

### MstpEndpoint.add_analog_input

```python
def add_analog_input(
    self,
    instance: int,
    name: str,
    units: EngineeringUnits | int = 62,
    present_value: float | None = None,
    *,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    high_limit: float | None = None,
    low_limit: float | None = None,
    deadband: float | None = None,
    limit_enable: BitString | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register an Analog Input before start.

`present_value` (a finite number) sets Present\_Value directly, as
a reading from the application; None gives none, and Present\_Value
starts at 0.0. NaN or an infinity raises BacnetProtocolError
VALUE\_OUT\_OF\_RANGE. Every point builder checks its registration as
`BACnetServer.add_analog_input` says, with the same code (#2711).

Profile keywords as on `BACnetServer.add_analog_input`: each
provisions its optional row, served only when given. The parameter
keywords set those parameters as there, with the same checks.

### MstpEndpoint.add_analog_output

```python
def add_analog_output(
    self,
    instance: int,
    name: str,
    units: EngineeringUnits | int = 62,
    *,
    present_value: float | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    high_limit: float | None = None,
    low_limit: float | None = None,
    deadband: float | None = None,
    limit_enable: BitString | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register an Analog Output before start.

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. `None` keeps the object type's default.

### MstpEndpoint.add_binary_output

```python
def add_binary_output(
    self,
    instance: int,
    name: str,
    *,
    present_value: int | None = None,
    polarity: Polarity | int = 0,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Binary Output before start.

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. `None` keeps the object type's default.

### MstpEndpoint.add_multistate_input

```python
def add_multistate_input(
    self,
    instance: int,
    name: str,
    number_of_states: int,
    *,
    present_value: int | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_values: list[int] | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Multi-state Input before start.

`present_value` sets Present\_Value directly. `None` keeps the
object type's default. The three multi-state builders take 1 to
1024 states; another count raises BacnetError.

### MstpEndpoint.add_multistate_output

```python
def add_multistate_output(
    self,
    instance: int,
    name: str,
    number_of_states: int,
    *,
    present_value: int | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Multi-state Output before start.

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. `None` keeps the object type's default.

### MstpEndpoint.add_multistate_value

```python
def add_multistate_value(
    self,
    instance: int,
    name: str,
    number_of_states: int,
    *,
    present_value: int | None = None,
    present_value_access: Literal["commandable", "writable", "read_only"] = "commandable",
    value_source_tracking: bool = False,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_values: list[int] | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Multi-state Value before start.

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. `None`
keeps the object type's default.

### MstpEndpoint.add_analog_value

```python
def add_analog_value(
    self,
    instance: int,
    name: str,
    units: EngineeringUnits | int = 62,
    *,
    present_value: float | None = None,
    present_value_access: Literal["commandable", "writable", "read_only"] = "commandable",
    value_source_tracking: bool = False,
    audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None,
    auditable_operations: int | None = None,
    audit_priority_filter: int | Literal["inherit"] | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    high_limit: float | None = None,
    low_limit: float | None = None,
    deadband: float | None = None,
    limit_enable: BitString | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Optional AV Audit rows: None is absent; priority 'inherit' is present NULL.

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. `None`
keeps the object type's default.

Access, Value\_Source, profile and parameter keywords as on
`BACnetServer.add_analog_value`; tracking on a commandable object
raises ValueError.

### MstpEndpoint.add_binary_input

```python
def add_binary_input(
    self,
    instance: int,
    name: str,
    *,
    present_value: int | None = None,
    polarity: Polarity | int = 0,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_value: int | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Register a Binary Input before start.

`present_value` is the logical value (already after Polarity): it
sets Present\_Value, and the object derives its physical input state
from it. Left as `None`, the object keeps its unset physical-input
state.

Profile keywords as on `add_analog_input`, `polarity`,
`alarm_value` and the delays as on `BACnetServer.add_binary_input`.

### MstpEndpoint.add_binary_value

```python
def add_binary_value(
    self,
    instance: int,
    name: str,
    *,
    present_value: int | None = None,
    present_value_access: Literal["commandable", "writable", "read_only"] = "commandable",
    value_source_tracking: bool = False,
    audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None,
    auditable_operations: int | None = None,
    audit_priority_filter: int | Literal["inherit"] | None = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
    alarm_value: int | None = None,
    time_delay: int | None = None,
    time_delay_normal: int | None = None,
) -> None
```

Optional BV Audit rows: None is absent; priority 'inherit' is present NULL.

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. `None`
keeps the object type's default.

Access, Value\_Source and profile keywords as on `add_analog_value`,
`alarm_value` and the delays as on `BACnetServer.add_binary_value`.

### MstpEndpoint.add_audit_reporter

```python
def add_audit_reporter(
    self,
    instance: int,
    name: str,
    *,
    audit_level: Literal["none", "audit_config", "audit_all"],
    auditable_operations: int,
    issue_confirmed_notifications: bool = False,
) -> None
```

Add an Audit Reporter for `source_audit_reporter` to select
(#2348). `audit_level` and `auditable_operations` (bit n for
AuditOperation n) are required, as on
`BACnetServer.configure_audit_reporters`, and filter what the
node reports. Peers can't change them through an endpoint. A
Reporter that `source_audit_reporter` doesn't select records
nothing.

### MstpEndpoint.add_group

```python
def add_group(
    self,
    instance: int,
    name: str,
    members: Optional[list[tuple[ObjectIdentifier, list[tuple[PropertyIdentifier, Optional[int]]]]]] = None,
) -> None
```

Group whose Present\_Value is rebuilt from `members` on each read.

`members` has the `read_property_multiple` spec shape. A member
with no properties, or one reporting a group's Present\_Value, raises
ValueError naming its position and the rule. Any property identifier
is taken, those ASHRAE assigns above 4194303 included. Indexes
outside unsigned32 raise OverflowError.

### MstpEndpoint.start

```python
def start(self) -> Awaitable[None]
```

Admit one serial owner; second start while running raises BacnetError.

### MstpEndpoint.close

```python
def close(self) -> Awaitable[None]
```

Join earlier startup and cleanup; idempotent and safe after cancellation.

### MstpEndpoint.__aenter__

```python
def __aenter__(self) -> Awaitable[MstpEndpoint]
```

### MstpEndpoint.__aexit__

```python
def __aexit__(
    self,
    _exc_type: Any = None,
    _exc_val: Any = None,
    _exc_tb: Any = None,
) -> Awaitable[None]
```

### MstpEndpoint.client

```python
def client(self) -> Awaitable[BACnetClient]
```

The `BACnetClient` on this endpoint's serial link (#2617): the
standalone class, with all its calls, on the endpoint's one address.
While it runs, each call returns the same object; once its `stop()`
has finished, a fresh one. Its `stop()` and `async with` exit end
the client role alone; the endpoint's close stops it too, and calls
in flight end as a stopping client's do. RuntimeError before start,
after close, and while the last client is still stopping or its stop
failed (the error names the cause). On an endpoint built with
`source_audit_reporter`, the endpoint audits the client's reads
and writes (#2617).

Its requests wait for this node's token, as the server role's
answers do.

### MstpEndpoint.server

```python
def server(self) -> Awaitable[BACnetServer]
```

The `BACnetServer` the endpoint's node runs on its serial
link (#2617), as `BipEndpoint.server()` gives one. Its answers
wait for this node's token, as the client's requests do.

### MstpEndpoint.local_address

```python
def local_address(self) -> Awaitable[str]
```

Station MAC as a decimal string.

### MstpEndpoint.status

```python
def status(self) -> Awaitable[EndpointStatus]
```

Bounded snapshot (RuntimeError before start/after close).

### MstpEndpoint.broadcast_i_am

```python
def broadcast_i_am(self) -> Awaitable[None]
```

Broadcast one I-Am (MS/TP local broadcast).

## EndpointStatus

`class EndpointStatus(TypedDict)`

Bounded endpoint snapshot: liveness, identity, transport, leases, policy counts.

The `*_full_drops` keys count what a full queue had no room for, by
class; a full queue never ends the node (#2635).
`unconfirmed_full_drops` counts unconfirmed requests (I-Am, Who-Is,
notifications) past their share of the request queue, which keeps a
quarter for confirmed requests; `confirmed_full_drops` confirmed
requests for the endpoint's own roles dropped unanswered, which their
requesters send again (one the client's seat refuses counts in
`client_seat_full_drops`);
`answer_full_drops` answers and segments (one no lease holds may not
take the last quarter of the answer queue); `policy_full_drops`
refused APDUs (malformed, an unknown PDU type). Each queue of
`queue_capacity` 2 or more keeps at least one slot in reserve; a
capacity of 1 keeps none.

Keys:

- `is_running: bool`
- `device_instance: int`
- `vendor_id: int`
- `max_apdu: int`
- `transport: str`
- `local_address: str`
- `active_leases: int`
- `ingress_policy: int`
- `no_server_role: int`
- `no_client_role: int`
- `unclaimed_terminal: int`
- `unconfirmed_full_drops: int`
- `confirmed_full_drops: int`
- `answer_full_drops: int`
- `policy_full_drops: int`
- `number_control_full_drops: int`: Network-number controls (What-Is-Network-Number and Network-Number-Is) the full queue of the node's network-number owner had no room for (#2640), over the node's run.
- `client_seat_apdus: int`: APDUs handed to the client on the link (#2617), over the node's run.
- `client_seat_full_drops: int`: APDUs the client's queue refused, never waited for: those it had no room for, and those its tiers held back (copies of unconfirmed requests use at most half of it, confirmed requests to the client all but the quarter kept for its answers). On an endpoint with no server role, a confirmed request refused here is counted here, not in `confirmed_full_drops`.
- `client_seat_control_full_drops: int`: Network controls dropped the same way.
- `server_seat_apdus: int`: APDUs handed to the endpoint's server (#2617), over the node's run.
- `server_seat_full_drops: int`: APDUs the server's queue refused, never waited for, as the client's are counted: a confirmed request counted here went unanswered, and its requester's retry is its recovery.
- `server_seat_unclaimed_cov_notifications: int`: Confirmed COV notifications of either form that came while no client was attached, which the server acknowledged in the client's place and dropped (#3029). One that doesn't decode draws the Reject a client gives it and isn't counted. A segmented one counts once, though each segment counts in `server_seat_apdus`.

## ReadRangeResult

`class ReadRangeResult(TypedDict)`

Keys:

- `object_id: ObjectIdentifier`
- `property_id: PropertyIdentifier`
- `array_index: int | None`
- `result_flags: BitString`
- `item_count: int`
- `item_data: bytes`
- `first_sequence_number: int | None`
- `violations: list[str]`

## LogGap

`class LogGap(TypedDict)`

A page whose first record isn't the one asked for.

Keys:

- `expected: int`
- `first: int`
- `skipped: int | None`

## LogPage

`class LogPage(TypedDict)`

One page of `read_log_page`.

`records` are dicts, oldest first, as `decode_log_records` returns
them. `next` is never `None` or `"oldest"`.

Keys:

- `records: list[dict[str, Any]]`
- `first_sequence_number: int | None`
- `result_flags: BitString`
- `gap: LogGap | None`
- `violations: list[str]`
- `next: LogCursor`
- `done: bool`
- `wrapped: bool`

## ReadPropertyResult

`class ReadPropertyResult(TypedDict)`

Keys:

- `property_id: PropertyIdentifier`
- `array_index: int | None`
- `value: PropertyValue | bytes | None`
- `error: tuple[ErrorClass, ErrorCode] | None`

## ReadAccessResult

`class ReadAccessResult(TypedDict)`

Keys:

- `object_id: ObjectIdentifier`
- `results: list[ReadPropertyResult]`

## NodeStatus

`class NodeStatus(TypedDict)`

`BACnetNode.status()` (#2617): `EndpointStatus`'s keys, with
`device_instance` and `vendor_id` None on a silent node. The
counters read as `EndpointStatus` describes them.

Keys:

- `is_running: bool`
- `device_instance: int | None`
- `vendor_id: int | None`
- `max_apdu: int`
- `transport: str`
- `local_address: str`
- `active_leases: int`
- `ingress_policy: int`
- `no_server_role: int`
- `no_client_role: int`
- `unclaimed_terminal: int`
- `unconfirmed_full_drops: int`
- `confirmed_full_drops: int`
- `answer_full_drops: int`
- `policy_full_drops: int`
- `number_control_full_drops: int`
- `client_seat_apdus: int`
- `client_seat_full_drops: int`
- `client_seat_control_full_drops: int`
- `server_seat_apdus: int`
- `server_seat_full_drops: int`
- `server_seat_unclaimed_cov_notifications: int`

## ReferenceTime

```python
ReferenceTime = Union[
    datetime.datetime,
    tuple[tuple[int, int, int, int], tuple[int, int, int, int]],
]
```

## LogCursor

```python
LogCursor = Union[
    None,
    Literal["oldest"],
    tuple[Literal["sequence"], int],
    tuple[Literal["position"], int],
    tuple[Literal["time"], ReferenceTime],
]
```
<!-- generated:end -->
