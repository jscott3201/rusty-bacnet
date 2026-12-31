---
title: "Python shared endpoints"
description: "BACnetNode, its status and the results of its reads, generated from the type stub."
---

:::note[On `dev` after the release]
This page is generated from the type stub on the `dev` branch and tracks the next release, so it can list classes, methods and keywords merged after v0.16.0 that the released wheel doesn't have. The [v0.16.0 release notes](https://github.com/jscott3201/rusty-bacnet/releases/tag/v0.16.0) and the [changes waiting for the next release](https://github.com/jscott3201/rusty-bacnet/tree/dev/changelog.d) say what changed.
:::

One transport that runs both the client and server roles. The [Python reference](/rusty-bacnet/reference/python/) lists every group. Each page opens with its main classes, then the other classes, the dictionaries (`TypedDict`) and the type aliases, in stub order.

<!-- generated:start by website/scripts/reference-python.py; do not edit this page -->

## BACnetNode

One BACnet node on one link (#2617): a full client and, with a
Device, a full server, on one address. A `BACnetClient` and a
`BACnetServer` made apart are two nodes, each with a link of its own.
Made by its link's constructor,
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
`audit_device_bindings`. `device_instance` is 0 to 4194302:
4194303 is reserved, as no object may have it, so it, or anything
larger, raises ValueError (#2171). `protocol_revision` is 22, 23 or
24 (#2846). `max_apdu` left out is the most the link carries: 1476, or 480 on
MS/TP without `extended_frames`. `sc`, `mstp` and `router`
say which of the others differ there.
- Segmentation: `segmentation_supported` is the Device's
Segmentation\_Supported, and both roles do what it says. The server
reassembles segmented requests and sends long answers in segments,
and the client takes segmented answers and sends a long request in
segments, each only where the value allows it: a request that needs
segments the node doesn't send fails before anything goes out.
`Segmentation.NO_SEGMENTATION` keeps every request and answer to
one APDU, for a constrained link or a peer that can't segment.
`apdu_segment_timeout_ms`, positive while the node segments, is the
Device's APDU\_Segment\_Timeout, which both roles use.
- The source Audit Reporter (#2348): `source_audit_reporter` names the
Reporter through which the node reports its client's reads and writes,
the ReinitializeDevice resets, backups and restores its server carries
out and `node.server.report_device_reset_local()` calls, each
filtered by the Reporter's level and operations. It needs
`audit_recipient` and a `mutation_policy` that decides writes, so
that no peer redirects the audit trail unasked: `"read_only"`,
`"deny_all"` or a callable, never `"permissive"`, the default
(ValueError). `audit_device_bindings` are `(Device identifier, address)` routes to recipient Devices, each address in the link's
form: `"ipv4:port"` on B/IP, `"bip6:<device instance>"` or
`"bip6:0x..."` on B/IPv6, a VMAC as `local_address()` gives it or
as twelve hex digits on BACnet/SC, a station in decimal on MS/TP.
`"network:0xMAC[:one-station]"` is one behind a router on any link
(#2371; network 1 to 65534, MAC 1 to 18 octets), and so is a
`RoutedTarget`, which can mark the address `one_station=True`
(#2738); the node learns the router, so one with a `router` raises
ValueError. A confirmed Reporter has no route to a Device bound at a
broadcast or group form on its network (`b"ÿ"`, two octets
beginning `0x00` or `0xFF`, and the rest `RoutedTarget` lists)
and reads a configuration error; marked one station, it reaches those
`RoutedTarget` lifts. An `audit_recipient` that is an address is
another node's unicast address on the link.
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
name, default and refusals.
- The client: `write_policy`, `resolve_scope`,
`accept_complex_ack_for_simple_services` and the `watch_*`
keywords, as `BACnetClient()` takes them.

On a silent node a Device keyword or a server keyword raises ValueError,
even at its default value: it would have nothing to act on. So that the
node can tell, those with a default show it as `...` here; it is the
default of the class the keyword comes from: `device_name="BACnet Device"`, `vendor_id=555`, `network_number=0`,
`network_port_instance=1`, `protocol_revision=22` and
`segmentation_supported=Segmentation.SEGMENTED_BOTH`, and the server
keywords' as on `BACnetServer()`.

The server's defaults are `BACnetServer()`'s: `mutation_policy` is
`"permissive"`, so peers may write, create and delete, and time
synchronization is accepted. `mutation_policy="read_only"` denies
writes, creates and deletes and leaves time synchronization to
`time_sync_policy`; add `time_sync_policy={"enabled": False}` for a
node no peer changes at all. A `reinit_password` without `on_reinitialize` makes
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

- `client: BACnetClient`: The node's `BACnetClient`, the same object for the node's life. With `source_audit_reporter`, the node audits its reads and writes.
- `server: BACnetServer | None`: The node's `BACnetServer`, the same object for the node's life, or None on a silent node. The program changes its objects through it, and their COV and event notifications follow as on a standalone server.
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
    device_uuid: Optional[bytes | bytearray] = None,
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

`interface` is the announced IPv4 address or the exact OS
interface name (the adapter friendly name on Windows), resolved
once, at construction, to one usable IPv4 address;
`broadcast_address` is not derived from it. See "Selecting an
interface" in docs/python-api.md. `port` 0 asks for an ephemeral
port, which `local_address()` reports.

`share_port_by_address` binds the interface address itself, so
nodes on other addresses of this host can share the port. It needs
an explicit interface. With `port=0` the node opens a free port,
which `local_address()` reports, and takes unicast on that
interface address only; on macOS and the BSDs a receive-only
broadcast socket still binds `0.0.0.0` on the port, and drops
unicast. Broadcasts and unicast are still handled in the order they
arrived. `share_wildcard_port` shares an explicitly requested port
with other sockets on this host that bind it the same way: each
unicast then reaches only one of them. By default the node claims its
port, and `start()` raises when another socket holds it.

`bbmd` / `foreign_device` (at most one, else ValueError): run
the node as a BBMD, or register it as a foreign device (#938).
`multicast` sends its broadcasts to a group (Annex J.8). The
registration's state, the raw frames, the I-Am arrivals and the BBMD
table calls are `node.client`'s: `foreign_registration()`,
`frames()`, `i_am_arrivals()`, `read_bdt()` and the rest.

`network_port_instance` is the Device's Network Port for this
link. `registered_network_port` names it again to register that
port on one concrete-interface bind, in any one mode (normal,
`foreign_device` or `bbmd`); only a registered port supplies the
configured network number, and None leaves the number unknown until
the node learns it.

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
    device_uuid: Optional[bytes | bytearray] = None,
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
    vmac: bytes | bytearray,
    device_uuid: bytes | bytearray,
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
certificate rows of the Device's Network Port point at: one, a pair
and one, all four distinct and each left out keeping its default
(4194299, (4194300, 4194301) and 4194302); a repeated or
unaddressable instance raises ValueError. They describe the Device,
so a silent node refuses them with ValueError. That port reports the
VMAC the link connected with as its MAC\_Address, which a hub's
duplicate refusal can change (#2852).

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
run's first connect, `connection_status()` and
`sc_peer_info()`.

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
    device_uuid: Optional[bytes | bytearray] = None,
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
`reply_timeout_ms`. A value out of range raises ValueError here,
and so does an `echo_grace_ms` of 0 or one without `echo=True`.

`max_apdu` left out is 480, or 1476 with `extended_frames=True`;
a given value over that raises ValueError. Every node on the link
must then take extended frames.

The client's requests and the server's answers wait for this node's
token. `after_reinitialize` runs once the SimpleACK is queued,
before the token sends it: closing the node at once can drop the
reply, so wait a short while first.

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
    device_uuid: Optional[bytes | bytearray] = None,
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

## NodeStatus

`class NodeStatus(TypedDict)`

`BACnetNode.status()` (#2617): a bounded snapshot of liveness,
identity, link, leases and counters. `device_instance` and
`vendor_id` are None on a silent node.

The `*_full_drops` keys count what a full queue had no room for, by
class; a full queue never ends the node (#2635).
`unconfirmed_full_drops` counts unconfirmed requests (I-Am, Who-Is,
notifications) past their share of the request queue, which keeps a
quarter for confirmed requests; `confirmed_full_drops` confirmed
requests for the node's own roles dropped unanswered, which their
requesters send again (one the client's seat refuses counts in
`client_seat_full_drops`); `answer_full_drops` answers and segments
(one no lease holds may not take the last quarter of the answer queue);
`policy_full_drops` refused APDUs (malformed, an unknown PDU type).
Each queue of `queue_capacity` 2 or more keeps at least one slot in
reserve; a capacity of 1 keeps none.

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
- `number_control_full_drops: int`: Network-number controls (What-Is-Network-Number and Network-Number-Is) the full queue of the node's network-number owner had no room for (#2640), over the node's run.
- `client_seat_apdus: int`: APDUs handed to `node.client` (#2617), over the node's run.
- `client_seat_full_drops: int`: APDUs the client's queue refused, never waited for: those it had no room for, and those its tiers held back (copies of unconfirmed requests use at most half of it, confirmed requests to the client all but the quarter kept for its answers). On a silent node, a confirmed request refused here is counted here, not in `confirmed_full_drops`.
- `client_seat_control_full_drops: int`: Network controls dropped the same way.
- `server_seat_apdus: int`: APDUs handed to `node.server` (#2617), over the node's run.
- `server_seat_full_drops: int`: APDUs the server's queue refused, never waited for, as the client's are counted: a confirmed request counted here went unanswered, and its requester's retry is its recovery.
- `server_seat_unclaimed_cov_notifications: int`: Confirmed COV notifications of either form that came while no client was attached, which the server acknowledged in the client's place and dropped (#3029). A `BACnetNode` has its client for its whole run, which answers them itself, so this stays 0.
<!-- generated:end -->
