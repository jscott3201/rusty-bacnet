---
title: "Python server"
description: "BACnetServer, its policies and counters, and ScHub, generated from the type stub."
---

:::note[On `dev` after the release]
This page is generated from the type stub on the `dev` branch and tracks the next release, so it can list classes, methods and keywords merged after v0.17.0 that the released wheel doesn't have. The [v0.17.0 release notes](https://github.com/jscott3201/rusty-bacnet/releases/tag/v0.17.0) and the [changes waiting for the next release](https://github.com/jscott3201/rusty-bacnet/tree/dev/changelog.d) say what changed.
:::

The server, its policies and counters, and the BACnet/SC hub. The [Python reference](/rusty-bacnet/reference/python/) lists every group. Each page opens with its main classes, then the other classes, the dictionaries (`TypedDict`) and the type aliases, in stub order.

<!-- generated:start by website/scripts/reference-python.py; do not edit this page -->

## BACnetServer

BACnet server that hosts objects and responds to client requests.

Made by its link's constructor: `BACnetServer.bip(...)` (BACnet/IP),
`BACnetServer.ipv6(...)` (BACnet/IPv6), `BACnetServer.sc(...)`
(BACnet/SC) or `BACnetServer.mstp(...)` (BACnet MS/TP);
`BACnetServer(...)` itself raises TypeError. A device on a
`BACnetRouter` is a `BACnetNode.router(...)`. Every argument but
`device_instance` is a keyword. Each constructor takes its link's
keywords, those of `BACnetNode`'s constructor for the same link with
the same defaults, and a keyword of another link is a TypeError. It
checks them and opens nothing: `start()` opens the link.

A refused start gives the registrations back, so repair the cause and
start the same server again: a TLS file that can't be used
(RuntimeError), a serial port that doesn't open, a
`registered_network_port` that names no Network Port or differs from
the link's, an SC hub that refuses the dial, a Device
that cannot be prepared (#2748), and a refusal inside the Rust server's
own startup, such as a transport that will not bind (#2752). Only a
cancel that lands once the registrations are in the Rust server's
builder drops them: an SC dial waits before that hand-off, while a
B/IP, B/IPv6 or MS/TP start hands them over at once.

Every `add_*` builder checks its object at the call (#2711, #2748):
instance 4194303 raises BacnetError; an identifier or name the Device or
an earlier registration already has raises ValueError. A repeated
identifier is refused, not replaced: register each object once.

Segmentation defaults to SEGMENTED\_BOTH, as the Rust server's and a
node's do (#2617); `segmentation_supported=Segmentation.NO_SEGMENTATION`
keeps every request and answer to one APDU. While it segments,
apdu\_segment\_timeout\_ms must be positive; it supplies Device
APDU\_SEGMENT\_TIMEOUT, response SegmentACK waits, and the 4\*Tseg receive
inactivity timer. A separate 16-second
no-progress resource limit aborts abandoned request transfers with OTHER.

`device_instance` takes 0 to 4194302. Instance 4194303 is reserved, as
no object may have it, so it, or anything larger, raises ValueError at
construction (#2171).

`node.server` is a server of this class on a `BACnetNode`'s link
(#2617), on the node's one address, with the server keywords of the
node's constructor. Its `add_*`, `configure_*` and runtime calls work
as here. Its `start()` and `stop()` raise RuntimeError: the node's
`start()` starts it and the node's `close()` stops it.

Usage:

```python
server = BACnetServer.bip(1234, device_name="My Device")
server.add_analog_input(1, "Temperature", units=62)
await server.start()
```

The keywords every link shares:

`mutation_policy` (default `"permissive"`): who may
change the server's objects. `"permissive"` lets every peer,
`"deny_all"` none, COV subscriptions included, and a callable
decides each mutation from its `MutationContext`. `"read_only"`
(#2617) refuses every write, create, delete, list change, file write
and WriteGroup Channel write and answers the three COV subscription
services: the stance of the Rust `read_only_server()`. It leaves
time synchronization to `time_sync_policy`; `{"enabled": False}`
there keeps peers off the clock too. Any other string raises
ValueError, any other type TypeError.

`dcc_password` and `reinit_password` hold 1 to 20 characters; a
longer one (#2060) or an empty one (#2094) raises ValueError here.
None configures no password. `reinit_password` needs
`on_reinitialize`: without a handler every ReinitializeDevice is
refused before its password is compared, so `start()` raises
BacnetError naming both.

`password_throttle` (default None: the defaults): a
`PasswordThrottle` dict for the throttle on wrong `dcc_password`
and `reinit_password` guesses (#2915), which is always on. A source
out of guesses gets PASSWORD\_FAILURE for the right password too until
a token comes back. A key it doesn't have, or a value of the wrong
type, raises TypeError; a negative or oversized integer OverflowError;
a value out of range ValueError.

`protocol_revision` (default 22): the
Protocol\_Revision the device claims, 22, 23 or 24 (#2846). The
Device's Protocol\_Revision reads it, and
Protocol\_Object\_Types\_Supported has the length that revision gives it:
63 bits at 22 and 23, 65 at 24. An `add_*` call for something a
later revision added raises ValueError naming the revision to claim:
`add_color` and `add_color_temperature`, and a lighting output's
trim and colour keywords, need `protocol_revision=24`. Any other
integer raises ValueError naming the three.

`on_reinitialize` (default None): carry out ReinitializeDevice
(#1566). It is called with a `ReinitializeRequest` once a request
has passed its password and state checks, while the server holds its
object database, so it must return at once: no awaiting, no blocking,
and no other `rusty_bacnet` call (one would raise RuntimeError).
That check sees only its own thread: never wait on the event loop or
another thread from it (`run_coroutine_threadsafe(...).result()`,
`Thread.join`, any future's `.result()`), which deadlocks the
server. An `async def` handler is answered SERVICES / OTHER. Return
None or True to accept, False to refuse with SERVICES /
SERVICE\_REQUEST\_DENIED, or an `(ErrorClass, ErrorCode)` tuple to
refuse with those. An exception, or any other return value, answers
SERVICES / OTHER and goes to `sys.unraisablehook`. Without it every
request is refused. With it, a registered BBMD port's BDT and
foreign-device rows take writes, which ACTIVATE\_CHANGES or WARMSTART
puts into effect.

`after_reinitialize` (default None; needs `on_reinitialize`):
called with the `ReinitializeRequest` on the event loop that started
the server, once the accepted request's SimpleACK has been handed to
the transport. Restart, back up or restore here. It never runs for a
refused request, nor after a `stop()` that began before the
hand-off. A coroutine it returns runs as a task. On MS/TP, handed off
means queued: the frame still waits for the token, so stopping at once
can drop the reply; wait a short while first.

`utc_offset_minutes` / `daylight_savings` (default 0
and False): the zone the Device clock starts in, as `set_clock_zone`
takes them and checked the same way, at construction. Every
`start()` begins in it, so the Schedule pass that runs as the server
starts already judges local time there; `set_clock_zone` changes it
while the server runs, until `stop()`.

`clock_zone_writable` (default False): let peers write
the Device's UTC\_Offset and Daylight\_Savings\_Status. Off, both are
read-only on the wire, as before. On, a WriteProperty or
WritePropertyMultiple of either moves the clock as `set_clock_zone`
does, and an Audit Reporter monitoring the Device reports it like any
write. UTC\_Offset takes a multiple of 15 within -1440..=1440 (else
VALUE\_OUT\_OF\_RANGE), Daylight\_Savings\_Status a BOOLEAN. Without
`device_storage_path` a written zone lasts until `set_clock_zone`,
which is newer, or `stop()`; the next `start()` uses the
constructor's zone. With it, the written half is kept and wins over
the constructor's zone at the next start.

`device_storage_path` (default None): the file in
which the Device keeps what peers write to it (#2730): a written
Description, and with `clock_zone_writable` a written UTC\_Offset and
Daylight\_Savings\_Status. Each such write is saved before it is
answered, and the next server started on the same path serves it
again. Without it the writes are answered and served until `stop()`,
then lost. The Device has no Tags row. A relative path is resolved
against the current directory here. A missing file or directory starts
with nothing kept; `start()` raises BacnetError, naming the path,
for a file it can't read or load (damaged, from a newer release, or
another Device's, which names both Devices: remove or move it, or give
each instance its own path), and leaves the file alone. A write whose
save fails is refused with DEVICE / OPERATIONAL\_PROBLEM. One server at
a time per path; an empty path raises BacnetError, as an object's
`storage_path` does. The full rules are in docs/rust-api.md, "The
Device's storage".

`registered_network_port` (`bip` and `ipv6` only, else
ValueError; 1 to 255): the Network Port object, added with
`add_bip_network_port` on B/IP or `add_bip6_network_port` on
B/IPv6, that represents the server's link. Start checks the object's
address and UDP port against the link's, then publishes the bound
port. A B/IPv6 port also publishes its VMAC and multicast group, and
reports BACnet\_IPv6\_Mode NORMAL (0), or FOREIGN (1) with
`foreign_device=` and its FD\_BBMD\_Address and
FD\_Subscription\_Lifetime rows. With `on_reinitialize`, a client may
write those two rows; a ReinitializeDevice ACTIVATE\_CHANGES then
registers with the new values at once.

Properties:

- `protocol_revision: int`: The Protocol\_Revision this server's device claims (#2846): the constructor's `protocol_revision`, 22 unless given; on a node's server, the node's. The Device's Protocol\_Revision reads the same.

### BACnetServer()

```python
BACnetServer(*_args: Any, **_kwargs: Any)
```

Raises TypeError naming the constructors.

### BACnetServer.bip

```python
@classmethod
def bip(
    cls,
    device_instance: int,
    *,
    interface: str = "0.0.0.0",
    port: int = 0xBAC0,
    broadcast_address: str = "255.255.255.255",
    share_port_by_address: bool = False,
    share_wildcard_port: bool = False,
    bbmd: Optional[Bbmd] = None,
    foreign_device: Optional[ForeignDevice] = None,
    multicast: Optional[Multicast] = None,
    device_name: str = "BACnet Device",
    registered_network_port: Optional[int] = None,
    segmentation_supported: Segmentation = ...,
    apdu_segment_timeout_ms: int = 5000,
    protocol_revision: int = 22,
    device_storage_path: Optional[str] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
    dcc_password: Optional[str] = None,
    dcc_policy: str = "deny_all",
    dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
    dcc_disable_rate_limit: tuple[int, int] | None = None,
    reinit_password: Optional[str] = None,
    password_throttle: PasswordThrottle | None = None,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    max_confirmed_in_flight: int = 64,
    max_unconfirmed_in_flight: int = 32,
    max_confirmed_in_flight_per_peer: int = 16,
    max_unconfirmed_in_flight_per_peer: int = 8,
    confirmed_recovery_reserve: int = 4,
    max_recovery_in_flight_per_peer: int = 1,
    max_segmented_responses_per_peer: int = 8,
    rpm_max_result_elements: int = 256,
    rpm_max_service_ack_bytes: int = 16384,
    alarm_summary_max_objects: int = 4096,
    alarm_summary_max_service_ack_bytes: int = 16384,
    enrollment_summary_max_objects: int = 4096,
    enrollment_summary_max_service_ack_bytes: int = 16384,
    atomic_read_file_max_requested_stream_octets: int = 16384,
    atomic_read_file_max_requested_records: int = 256,
    atomic_read_file_max_service_ack_bytes: int = 16384,
    atomic_write_file_max_stream_payload_octets: int = 16384,
    atomic_write_file_max_records: int = 256,
    atomic_write_file_max_record_payload_bytes: int = 16384,
    read_range_max_returned_items: int = 256,
    read_range_max_service_ack_bytes: int = 16384,
    event_information_max_objects: int = 4096,
    event_information_max_returned_summaries: int = 256,
    event_information_max_service_ack_bytes: int = 16384,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    utc_offset_minutes: int = 0,
    daylight_savings: bool = False,
    clock_zone_writable: bool = False,
) -> BACnetServer
```

A server on one B/IP UDP socket.

`interface` accepts an IPv4 literal or the exact OS interface name
(the adapter friendly name on Windows), resolved once, at
construction, to one usable IPv4 address; `broadcast_address` is not
derived from it. See "Selecting an interface" in docs/python-api.md.
An address that isn't one raises ValueError.

`bbmd` / `foreign_device` (at most one, else ValueError): run the
device as a BBMD, or register it with a BBMD on another subnet as a
foreign device (#938). See `Bbmd` and `ForeignDevice`. A
registered Network Port reports the mode in BACnet\_IP\_Mode (normal 0,
foreign 1, BBMD 2). `multicast` sends the server's broadcasts to a
group (Annex J.8).

`share_port_by_address` (default False): bind the interface address
itself, so devices on other addresses of this host can share the port.
Needs an explicit interface. With `port=0` the server opens a free
port, which `local_address()` reports, and takes unicast on that
interface address only; on macOS and the BSDs a receive-only broadcast
socket still binds `0.0.0.0` on the port, and drops unicast.
Broadcasts and unicast are still handled in the order they arrived.

`share_wildcard_port` (default False): share an explicitly requested
port with other sockets on this host that bind it the same way. By
default the server claims its port, so a second bind of it fails, and
`start()` raises when another socket holds it. With sharing,
broadcasts reach every socket on the port, but each unicast reaches
only one of them; prefer `share_port_by_address` (B/IP) or separate
ports. macOS and the BSDs never let two sockets share one address and
port this way, so there the keyword only lets a stack bound to
`0.0.0.0` or `::` start beside one bound to a specific address (a
B/IPv6 foreign device), or the reverse.

### BACnetServer.ipv6

```python
@classmethod
def ipv6(
    cls,
    device_instance: int,
    *,
    interface: str,
    port: int = 0xBAC0,
    share_wildcard_port: bool = False,
    foreign_device: Optional[ForeignDevice] = None,
    device_name: str = "BACnet Device",
    registered_network_port: Optional[int] = None,
    segmentation_supported: Segmentation = ...,
    apdu_segment_timeout_ms: int = 5000,
    protocol_revision: int = 22,
    device_storage_path: Optional[str] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
    dcc_password: Optional[str] = None,
    dcc_policy: str = "deny_all",
    dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
    dcc_disable_rate_limit: tuple[int, int] | None = None,
    reinit_password: Optional[str] = None,
    password_throttle: PasswordThrottle | None = None,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    max_confirmed_in_flight: int = 64,
    max_unconfirmed_in_flight: int = 32,
    max_confirmed_in_flight_per_peer: int = 16,
    max_unconfirmed_in_flight_per_peer: int = 8,
    confirmed_recovery_reserve: int = 4,
    max_recovery_in_flight_per_peer: int = 1,
    max_segmented_responses_per_peer: int = 8,
    rpm_max_result_elements: int = 256,
    rpm_max_service_ack_bytes: int = 16384,
    alarm_summary_max_objects: int = 4096,
    alarm_summary_max_service_ack_bytes: int = 16384,
    enrollment_summary_max_objects: int = 4096,
    enrollment_summary_max_service_ack_bytes: int = 16384,
    atomic_read_file_max_requested_stream_octets: int = 16384,
    atomic_read_file_max_requested_records: int = 256,
    atomic_read_file_max_service_ack_bytes: int = 16384,
    atomic_write_file_max_stream_payload_octets: int = 16384,
    atomic_write_file_max_records: int = 256,
    atomic_write_file_max_record_payload_bytes: int = 16384,
    read_range_max_returned_items: int = 256,
    read_range_max_service_ack_bytes: int = 16384,
    event_information_max_objects: int = 4096,
    event_information_max_returned_summaries: int = 256,
    event_information_max_service_ack_bytes: int = 16384,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    utc_offset_minutes: int = 0,
    daylight_savings: bool = False,
    clock_zone_writable: bool = False,
) -> BACnetServer
```

A server on one B/IPv6 UDP socket.

`interface` is an IPv6 address; `"::"` takes every interface. A
text that isn't one raises ValueError. The server's VMAC is its
`device_instance` (Clause H.7.2), `bip6:0x0004D2` for 1234; the
start fails when another node on the link already uses it.

`foreign_device` (default None): register the device with a B/IPv6
BBMD on another subnet (#1941). See `ForeignDevice`. A registered
Network Port reports the mode in BACnet\_IPv6\_Mode (normal 0, foreign
1).

`share_wildcard_port` (default False): share an explicitly requested
port with other sockets on this host that bind it the same way. By
default the server claims its port, so a second bind of it fails, and
`start()` raises when another socket holds it. With sharing,
broadcasts reach every socket on the port, but each unicast reaches
only one of them; prefer `share_port_by_address` (B/IP) or separate
ports. macOS and the BSDs never let two sockets share one address and
port this way, so there the keyword only lets a stack bound to
`0.0.0.0` or `::` start beside one bound to a specific address (a
B/IPv6 foreign device), or the reverse.

### BACnetServer.sc

```python
@classmethod
def sc(
    cls,
    device_instance: int,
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
    port_change_policy: Literal["deny_all"] | ScPortChangeHandler | None = None,
    certificate_storage: Optional[str] = None,
    device_name: str = "BACnet Device",
    registered_network_port: Optional[int] = None,
    segmentation_supported: Segmentation = ...,
    apdu_segment_timeout_ms: int = 5000,
    protocol_revision: int = 22,
    device_storage_path: Optional[str] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
    dcc_password: Optional[str] = None,
    dcc_policy: str = "deny_all",
    dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
    dcc_disable_rate_limit: tuple[int, int] | None = None,
    reinit_password: Optional[str] = None,
    password_throttle: PasswordThrottle | None = None,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    max_confirmed_in_flight: int = 64,
    max_unconfirmed_in_flight: int = 32,
    max_confirmed_in_flight_per_peer: int = 16,
    max_unconfirmed_in_flight_per_peer: int = 8,
    confirmed_recovery_reserve: int = 4,
    max_recovery_in_flight_per_peer: int = 1,
    max_segmented_responses_per_peer: int = 8,
    rpm_max_result_elements: int = 256,
    rpm_max_service_ack_bytes: int = 16384,
    alarm_summary_max_objects: int = 4096,
    alarm_summary_max_service_ack_bytes: int = 16384,
    enrollment_summary_max_objects: int = 4096,
    enrollment_summary_max_service_ack_bytes: int = 16384,
    atomic_read_file_max_requested_stream_octets: int = 16384,
    atomic_read_file_max_requested_records: int = 256,
    atomic_read_file_max_service_ack_bytes: int = 16384,
    atomic_write_file_max_stream_payload_octets: int = 16384,
    atomic_write_file_max_records: int = 256,
    atomic_write_file_max_record_payload_bytes: int = 16384,
    read_range_max_returned_items: int = 256,
    read_range_max_service_ack_bytes: int = 16384,
    event_information_max_objects: int = 4096,
    event_information_max_returned_summaries: int = 256,
    event_information_max_service_ack_bytes: int = 16384,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    utc_offset_minutes: int = 0,
    daylight_savings: bool = False,
    clock_zone_writable: bool = False,
) -> BACnetServer
```

A server on one BACnet/SC hub connection.

`hub` is the hub's `wss://` URL, and `vmac` this server's VMAC:
exactly six bytes (RuntimeError), neither all zero nor all 0xff
(ValueError).

`ca_cert`, `client_cert` and `client_key` are PEM file paths; an
empty one raises ValueError. `start()` reads them, each file up to 1
MiB; invalid TLS configuration, a larger file included, raises
RuntimeError before dialing. No system-root or unauthenticated-client
fallback is available.

`device_uuid` is exactly 16 bytes, not all zero (ValueError), copied
at construction. Provision it before deployment and durably reuse the
same UUID for the device's lifetime. No generation, persistence,
change detection, or version/variant enforcement is provided.

`heartbeat_interval_ms` (default 30000) is 3000 to 300000, and
`heartbeat_timeout_ms` (default 60000) more than the interval, else
ValueError.

`reconnect` (default None, no reconnection): an `ScReconnect`, how
the server dials its hub again after a lost connection.

`failover_hub`, `connect_timeout_ms`, `key_exchange`,
`peer_chain_limit`, `hub_name_check`, `hub_key_pins`,
`authentication`, `npdu_per_origin_limit` and
`control_rate_limit` read as on `BACnetClient.sc`.

`port_change_policy` (#2852, default None): who may change the
certificates and settings of the server's BACnet/SC Network Port,
which peers can from `protocol_revision=24`. `"deny_all"`, which
None also means, lets no peer; a callable decides each change from its
`ScPortChangeContext`. A `mutation_policy` that lets peers write
does not let them change the port. Given below revision 24 it raises
ValueError, as does a callable beside `mutation_policy="deny_all"`
or `"read_only"`: it would never be asked.

`certificate_storage` (#2852, default None): the file that keeps the
port's certificates. Until a certificate has been activated, each
start runs `ca_cert` and `client_cert` as they are then. Once one
has, all those the port ran at that moment run from the first dial of
each start, and those two are ignored, a CA taken out of them
included, until the file is deleted: a start that ignores them logs a
warning with both sets' fingerprints. An activated direct-connect
setting is kept on its own and leaves the certificates to `ca_cert`
and `client_cert`. While the port lends a `hub` those two run, and
activated certificates stay in the file. The file holds certificates,
never a key. Keep its directory writable by this process's user alone.
On Unix a directory or file others can write to is refused; on Windows
nothing checks who can write the file or its directory (no access
control list is read, #3113), so keep that directory to the device's
own account. A start at revision 24 is refused, before it dials, where
a save can never be made durable: on a file system that can't
synchronize a directory (on Windows a save is written through, #3078;
on a network share that promise is the share's server's to keep). Both
keywords need the port, `add_sc_network_port`, or `start()` raises
ValueError.

`protocol_revision=24` lets peers change the port's certificates
(#2852), so `start()` refuses it with BacnetError, before it dials
the hub, unless the server has all of: `add_sc_network_port`, one
port; `certificate_storage`; `on_reinitialize`; `reconnect`;
heartbeat and reconnect times of whole seconds; a client certificate
file with one certificate and no intermediates, a CA file with at most
two; and a key that can sign a certificate signing request. The error
names what is missing.

### BACnetServer.mstp

```python
@classmethod
def mstp(
    cls,
    device_instance: int,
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
    device_name: str = "BACnet Device",
    registered_network_port: Optional[int] = None,
    segmentation_supported: Segmentation = ...,
    apdu_segment_timeout_ms: int = 5000,
    protocol_revision: int = 22,
    device_storage_path: Optional[str] = None,
    mutation_policy: Literal["permissive", "deny_all", "read_only"] | MutationHandler = ...,
    dcc_password: Optional[str] = None,
    dcc_policy: str = "deny_all",
    dcc_source_restriction: list[tuple[int | None, bytes]] | None = None,
    dcc_disable_rate_limit: tuple[int, int] | None = None,
    reinit_password: Optional[str] = None,
    password_throttle: PasswordThrottle | None = None,
    on_reinitialize: Optional[ReinitializeHandler] = None,
    after_reinitialize: Optional[AfterReinitialize] = None,
    max_confirmed_in_flight: int = 64,
    max_unconfirmed_in_flight: int = 32,
    max_confirmed_in_flight_per_peer: int = 16,
    max_unconfirmed_in_flight_per_peer: int = 8,
    confirmed_recovery_reserve: int = 4,
    max_recovery_in_flight_per_peer: int = 1,
    max_segmented_responses_per_peer: int = 8,
    rpm_max_result_elements: int = 256,
    rpm_max_service_ack_bytes: int = 16384,
    alarm_summary_max_objects: int = 4096,
    alarm_summary_max_service_ack_bytes: int = 16384,
    enrollment_summary_max_objects: int = 4096,
    enrollment_summary_max_service_ack_bytes: int = 16384,
    atomic_read_file_max_requested_stream_octets: int = 16384,
    atomic_read_file_max_requested_records: int = 256,
    atomic_read_file_max_service_ack_bytes: int = 16384,
    atomic_write_file_max_stream_payload_octets: int = 16384,
    atomic_write_file_max_records: int = 256,
    atomic_write_file_max_record_payload_bytes: int = 16384,
    read_range_max_returned_items: int = 256,
    read_range_max_service_ack_bytes: int = 16384,
    event_information_max_objects: int = 4096,
    event_information_max_returned_summaries: int = 256,
    event_information_max_service_ack_bytes: int = 16384,
    cov_policy: CovPolicy | None = None,
    time_sync_policy: TimeSyncPolicy | None = None,
    utc_offset_minutes: int = 0,
    daylight_savings: bool = False,
    clock_zone_writable: bool = False,
) -> BACnetServer
```

A server on one MS/TP serial port, as one master station.

`serial_port` is the port's name, as `list_serial_ports()` gives
it; `start()` opens it. The other link keywords read as on
`BACnetClient.mstp`. With `extended_frames=True` the device
accepts APDUs of up to 1476 octets instead of 480.

### BACnetServer.add_analog_input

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
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

The nine analog, binary and multi-state builders check each
registration before anything is kept, in the same order (#2711): instance 4194303 or past raises
BacnetError; an object identifier or name the Device or an earlier
registration already has raises ValueError (a repeated identifier
used to replace the earlier object silently); then the profile
keywords and the values. A refused registration leaves the others
for start and touches no `storage_path` file, even with
`clear_written_reporting=True`. `present_value` must
be finite: NaN or an infinity raises BacnetProtocolError
VALUE\_OUT\_OF\_RANGE. On an Analog Input it counts as a reading from
the application; None gives none, and Present\_Value starts at 0.0.
A multi-state builder takes 1 to 1024 states; another count raises
BacnetError.

`tags`, `profile_location` and `profile_name` provision the
optional Tags, Profile\_Location and Profile\_Name rows; each is served
only when given. Tags takes writes over the network, the other two
are read-only. A tag name with a semicolon, a tag value that isn't
primitive, a location whose URI scheme isn't http, https or bacnet,
or a profile name without its vendor-number prefix (`"555-room"`)
raises BacnetProtocolError, and wrong shapes TypeError or
ValueError.

`storage_path` (a `str`) keeps the reporting settings a peer
writes (Notification\_Class, Event\_Enable, Notify\_Type,
Event\_Detection\_Enable, Event\_Message\_Texts\_Config and the
Event\_Algorithm\_Inhibit pair) and a written Description in that
file: such a write is saved before it is answered, refused when it
can't be, and served again after a restart; a Description past
16 KiB is refused with NO\_SPACE\_TO\_WRITE\_PROPERTY. The analog,
binary and multi-state builders keep the event algorithm parameters
a peer writes there too, and the restarted object's event detection
uses them: Time\_Delay and Time\_Delay\_Normal on all nine, High\_Limit,
Low\_Limit, Deadband and Limit\_Enable on the analog ones, Alarm\_Value
on a Binary Input or Value, and Alarm\_Values on a Multi-state Input
or Value. The three multi-state builders keep a written State\_Text
there too, and with it the state count, which the restarted object
takes over `number_of_states`; with `storage_path` a write
leaving more than 1,024 labels or a label past 512 octets of UTF-8
is refused with NO\_SPACE\_TO\_WRITE\_PROPERTY. `add_access_door`,
`add_access_zone` and `add_event_enrollment` keep theirs too,
as each says.
`clear_written_reporting=True` drops what was saved first,
Description and parameters included, so the object starts from its
defaults. A file that doesn't load, or holds a value the object
refuses on the wire, raises BacnetError, with the clear too: the
file is read before it is cleared. One such value doesn't:
saved Alarm\_Values naming a state past the object's count are
restored as written. A peer that added a state and listed it
leaves the State\_Text that added it saved beside the list, so the
count comes back with it. A list naming a state past the count can
still arise two ways: a file holding no State\_Text (one saved
before State\_Text was kept among them) on an object now built with
a smaller `number_of_states`, and an `alarm_values` keyword,
checked against `number_of_states` before the file is read,
beside a restored State\_Text with fewer states. Either way the
object serves the list. A Multi-state Input reports no fault and
alarms on the states it has; a Multi-state Value reports
CONFIGURATION\_ERROR and is in FAULT, raising no OFFNORMAL on any
listed state, until a list within its states is written. Every analog, binary and
multi-state builder takes both, as do `add_access_door`,
`add_access_zone`, `add_event_enrollment` and
`add_alert_enrollment`.

The parameter keywords configure those parameters (#2410):
`high_limit`, `low_limit` and `deadband` (floats),
`limit_enable` (a `BitString` of two bits, low limit first, the
form a read of Limit\_Enable gives: `BitString(6, b"\x40")` enables
the high limit alone), and `time_delay` and `time_delay_normal`
(seconds) on the analog builders; `alarm_value` (0 or 1, for
INACTIVE or ACTIVE) and the delays on a Binary Input or Value;
`alarm_values` (a list of states) and the delays on a Multi-state
Input or Value; the delays alone on a Binary or Multi-state Output.
None leaves the object's default. Each value is checked as a write
of the property is, and one the object refuses raises
BacnetProtocolError: VALUE\_OUT\_OF\_RANGE for a non-finite limit, a
negative deadband, an `alarm_value` past 1 or a state of 0 or
past `number_of_states`, and INVALID\_DATA\_ENCODING for a
`limit_enable` that isn't two bits wide. A negative delay raises
OverflowError.
The keywords apply before storage attaches, so they are never saved:
a value a peer wrote and the file holds is served over its keyword,
and the keyword applies again on a start that passes
`clear_written_reporting=True`. A `write_property_local` of a
parameter after the builder call is kept like a peer's write. An
`alarm_values` keyword is checked against `number_of_states`,
so a restored State\_Text with fewer states (#2414) leaves it naming
a state past the count: a Multi-state Value then reports
CONFIGURATION\_ERROR.

### BACnetServer.add_analog_output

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
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. None keeps the object type's default.

Profile and parameter keywords as on `add_analog_input`.

### BACnetServer.add_analog_value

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
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

Optional AV Audit rows: None is absent; priority 'inherit' is present NULL.

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. None keeps
the object type's default.

`present_value_access` is `"commandable"` (writes go through
Priority\_Array), `"writable"` (a write replaces Present\_Value) or
`"read_only"` (peers write it only while out of service).
`value_source_tracking` serves Value\_Source on a noncommandable
object: the writer of the last Present\_Value write, who alone may
then correct it. A commandable object tracks its sources through
Priority\_Array already, so asking it to track raises ValueError.
Profile and parameter keywords as on `add_analog_input`.

### BACnetServer.add_binary_input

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
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

`present_value` is the logical value (already after Polarity): it
sets Present\_Value, and the object derives its physical input state
from it. It counts as a reading from the application; None gives
none, and the object keeps its unset physical-input state.

Profile and parameter keywords as on `add_analog_input`.

`polarity` is a `Polarity` or its number: NORMAL (0, the default)
or REVERSE (1), which inverts the state `set_physical_input_local`
reports on its way to Present\_Value. Any other int, negative
included, raises BacnetProtocolError VALUE\_OUT\_OF\_RANGE. Clients can
read Polarity but not write it; `set_polarity_local` changes it
later.

### BACnetServer.add_binary_output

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
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. None keeps the object type's default.

Profile and parameter keywords as on `add_analog_input`.

`polarity` is a `Polarity` or its number: NORMAL (0, the default)
or REVERSE (1), which inverts the state `physical_output_local`
gives for the commanded Present\_Value. Any other int, negative
included, raises BacnetProtocolError VALUE\_OUT\_OF\_RANGE. Clients can
read Polarity but not write it; `set_polarity_local` changes it
later.

### BACnetServer.add_binary_value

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
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

Optional BV Audit rows: None is absent; priority 'inherit' is present NULL.

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. None keeps
the object type's default.

Access, Value\_Source and profile keywords as on `add_analog_value`,
parameter keywords as on `add_analog_input`.

### BACnetServer.add_multistate_input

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
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

`present_value` sets Present\_Value directly, as a reading from the
application. None keeps the object type's default.

Profile and parameter keywords as on `add_analog_input`.

### BACnetServer.add_multistate_output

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
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

`present_value` sets Relinquish\_Default. The priority array starts
empty, so Present\_Value reads as that value until something is
commanded. None keeps the object type's default.

Profile and parameter keywords as on `add_analog_input`.

### BACnetServer.add_multistate_value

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
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

`present_value` is the initial value. With
`present_value_access="commandable"` (the default) it sets
Relinquish\_Default and the priority array starts empty, so
Present\_Value reads as that value until something is commanded; with
"writable" or "read\_only" it sets Present\_Value directly. None keeps
the object type's default.

Access, Value\_Source and profile keywords as on `add_analog_value`,
parameter keywords as on `add_analog_input`.

### BACnetServer.add_calendar

```python
def add_calendar(
    self,
    instance: int,
    name: str,
    *,
    date_list: Optional[list[CalendarEntry]] = None,
) -> None
```

`date_list` seeds Date\_List with calendar entries, the form a typed
read of it gives. An entry the Calendar refuses, such as a month
outside 1 to 14 or 255, raises BacnetProtocolError (VALUE\_OUT\_OF\_RANGE)
and nothing is registered; wrong shapes raise TypeError or
ValueError.

### BACnetServer.add_schedule

```python
def add_schedule(
    self,
    instance: int,
    name: str,
    *,
    weekly_schedule: Optional[list[list[TimeValue]]] = None,
    exception_schedule: Optional[list[SpecialEvent]] = None,
    effective_period: Optional[tuple[BACnetDate, BACnetDate]] = None,
    write_every_scheduled_action: bool = False,
) -> None
```

Add a Schedule object; Schedule\_Default is NULL.

The keywords take the forms typed reads of the properties give, so a
read's `.value` builds the same Schedule: `weekly_schedule` seven
days, Monday first, each a list of `(time, value)` pairs;
`exception_schedule` a list of `SpecialEvent` mappings;
`effective_period` a `(start_date, end_date)` pair, each date
specific or wholly unspecified (the default covers every date). What
the Schedule refuses, such as a time given twice in a day, a value
that isn't primitive or a priority outside 1 to 16, raises
BacnetProtocolError and nothing is registered.

`write_every_scheduled_action` sets Write\_Every\_Scheduled\_Action,
which protocol revision 24 added: with it True the Schedule writes
its references each time another time-value or Schedule\_Default
comes into effect, a clock change included, even when the value is
the one already written (a NULL entry is an action too: one that
hands control to Schedule\_Default writes it again, and an
exception's NULL that hands control back to a weekly entry already
in effect writes that entry's value again, so an exception made only
of NULLs rewrites the weekly value at each of its entries); False
writes only a change of value. A
server claiming 24 serves the property (False unless set, and
writable); below 24 it has none, and True raises ValueError naming
24.

### BACnetServer.add_date_value

```python
def add_date_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_time_value

```python
def add_time_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_date_time_value

```python
def add_date_time_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_date_pattern_value

```python
def add_date_pattern_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_time_pattern_value

```python
def add_time_pattern_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_date_time_pattern_value

```python
def add_date_time_pattern_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_notification_class

```python
def add_notification_class(
    self,
    instance: int,
    name: str,
    notification_class: int = 0,
    storage_path: Optional[str] = None,
    *,
    recipients: Optional[list[Destination]] = None,
) -> None
```

Add a Notification Class (Clause 12.21). With `storage_path`, a
Recipient\_List or Description a client writes is kept in that file
across restarts; a write that cannot be saved is refused with DEVICE /
OPERATIONAL\_PROBLEM and the old value stays, and a Description past
16 KiB is refused with RESOURCES / NO\_SPACE\_TO\_WRITE\_PROPERTY. Without
it they live in memory only.

`storage_path` is a `str`; a `pathlib.Path` raises TypeError, as
for `add_notification_forwarder`. Give each class a file of its own:
the file names the class it belongs to, so one that holds another
object's list, or anything this backend did not write, makes this call
raise BacnetError (BacnetProtocolError for a saved list a client's write
would be refused).

`recipients` seeds Recipient\_List with `Destination` mappings, in
order, with the checks and errors `add_notification_forwarder`'s
`recipients` has: more than 32, or an address MAC past 18 octets,
raises BacnetProtocolError, and nothing is registered. With
`storage_path`, a Recipient\_List a client wrote, once saved, wins:
until a write sets the list, the seed applies at every start and is
not saved.

### BACnetServer.add_notification_forwarder

```python
def add_notification_forwarder(
    self,
    instance: int,
    name: str,
    process_identifier_filter: Optional[int] = None,
    local_forwarding_only: bool = False,
    storage_path: Optional[str] = None,
    *,
    recipients: list[Destination] | None = None,
    port_filter: list[tuple[int, bool]] | None = None,
) -> None
```

Add a Notification Forwarder (Clause 12.51) that sends the event
notifications this server receives on to its Recipient\_List and
Subscribed\_Recipients. `process_identifier_filter=None` forwards every
process identifier. With `storage_path`, Recipient\_List,
Subscribed\_Recipients and a Description a client writes are kept in
that file across restarts; a Description past 16 KiB is refused with
RESOURCES / NO\_SPACE\_TO\_WRITE\_PROPERTY.

`recipients` seeds Recipient\_List in order; more than 32 destinations,
or an address MAC past 18 octets, raises BacnetProtocolError, as a
client's write would be refused. With `storage_path`, a
Recipient\_List a client wrote, once saved, wins over the seed.

`port_filter` serves Port\_Filter as `(port_id, enabled)` pairs. The
server receives through Port\_ID 0, and without `port_filter` the
property is absent. On a router there is one pair for each router port,
with Port IDs from 1 in the order the router was given its ports: left
out, the start fills it in with every port enabled, and a list that
doesn't name each port once makes `start()` raise BacnetError. There,
name each recipient's network by its number, and broadcast only on
networks the router is attached to: a local broadcast without a number
gets no copy of a received notification.

### BACnetServer.add_trend_log

```python
def add_trend_log(
    self,
    instance: int,
    name: str,
    buffer_size: int = 100,
    *,
    reference: tuple[ObjectIdentifier, PropertyIdentifier] | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]] | DeviceObjectPropertyReference | None = None,
    log_interval: int | None = None,
    logging_type: Literal["polled", "triggered", "cov"] | None = None,
    client_cov_increment: float | None = None,
    cov_resubscription_interval: int | None = None,
    start_time: tuple[tuple[int, int, int, int], tuple[int, int, int, int]] | None = None,
    stop_time: tuple[tuple[int, int, int, int], tuple[int, int, int, int]] | None = None,
    align_intervals: bool | None = None,
    interval_offset: int | None = None,
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
    total_record_count: int = 0,
) -> None
```

Add a Trend Log (Clause 12.25) that the server polls, triggers or
logs by COV (before starting).

`reference` sets Log\_DeviceObjectProperty, one element in any form
`add_trend_log_multiple` takes for `members`. `log_interval`,
`start_time`, `stop_time`, `align_intervals` and
`interval_offset` are as there. `logging_type` `"polled"` with
no `log_interval` takes a one-minute interval; `"triggered"`
zeroes Log\_Interval and makes it read-only, so a `log_interval`
with it raises BacnetProtocolError (WRITE\_ACCESS\_DENIED); `"cov"`
zeroes it too, and a nonzero `log_interval` then turns the log back
to polled (Clause 12.25.9). Any other string raises ValueError, and
so does `"polled"` with `log_interval=0`, a pair that would make a
COV log; `log_interval=0` alone leaves the new log polled and idle.

While COV, the poller looks at the referenced property of this
device on each pass and logs it, with its object's Status\_Flags,
whenever it changes as a COV notification would report it. Enable
turned off and on again within one pass (about 100 ms) isn't seen.
`client_cov_increment` (a REAL) is the increment a numeric value is
held to; None, the default, is NULL: the object's own COV\_Increment
for a numeric Present\_Value, any change otherwise. A negative or
non-finite one raises BacnetProtocolError (VALUE\_OUT\_OF\_RANGE).
`cov_resubscription_interval` is in seconds, nonzero; it is served
but unused, since the server doesn't subscribe to other devices: a
reference to one logs a single OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED
failure.

Log\_DeviceObjectProperty reads as one
`device_object_property_reference` value whose mapping includes all
four keys; while unset its object is Analog Input
4194303's Present\_Value, and writing a reference to instance 4194303
unsets it. A null written to it succeeds and changes nothing.

`total_record_count` seeds Total\_Record\_Count, an Unsigned32, so
the log's first record is numbered one past it: seeded at
4294967294, records number 4294967295, then 1, 2 and on, which lets
a reader's handling of the wrap be tested. Out of range raises
OverflowError.

`storage_path` keeps the log in files, as on
`add_trend_log_multiple`. A Client\_COV\_Increment or
COV\_Resubscription\_Interval written over the network, or with
`write_property_local`, is saved too, and refused when it can't be;
once saved it wins over `client_cov_increment` and
`cov_resubscription_interval` at every later start.
`clear_written_reporting=True` drops the saved writes first, so
the keywords apply again. Unwritten, they apply on every start.

### BACnetServer.add_trend_log_multiple

```python
def add_trend_log_multiple(
    self,
    instance: int,
    name: str,
    buffer_size: int = 100,
    *,
    members: Optional[list[tuple[ObjectIdentifier, PropertyIdentifier] | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]] | DeviceObjectPropertyReference]] = None,
    log_interval: int | None = None,
    logging_type: Literal["polled", "triggered"] | None = None,
    start_time: tuple[tuple[int, int, int, int], tuple[int, int, int, int]] | None = None,
    stop_time: tuple[tuple[int, int, int, int], tuple[int, int, int, int]] | None = None,
    align_intervals: bool | None = None,
    interval_offset: int | None = None,
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
    total_record_count: int = 0,
) -> None
```

Add a Trend Log Multiple (Clause 12.30) that the server polls or
triggers, logging one value per member in each record.

`members` fills Log\_DeviceObjectProperty in order, each an
`(object, property)` or `(object, property, array_index)` tuple
or a `DeviceObjectPropertyReference` mapping; one naming this
server's Device is kept in its local form. More than 64 raises
BacnetProtocolError (NO\_SPACE\_TO\_WRITE\_PROPERTY), and a
`device_identifier` that isn't a Device raises ValueError.
`log_interval` is in hundredths of a second. `logging_type`
`"polled"` with no `log_interval` takes a one-minute interval;
`"triggered"` zeroes Log\_Interval and makes it read-only, so a
`log_interval` with it raises BacnetProtocolError
(WRITE\_ACCESS\_DENIED). `"cov"` raises BacnetProtocolError
(VALUE\_OUT\_OF\_RANGE), as a client's write of COV does, since a Trend
Log Multiple never logs by COV; any other string raises ValueError. With neither, Log\_Interval stays 0 and
nothing is polled.

`start_time` and `stop_time` bound when records are kept, each a
`((full_year, month, day, day_of_week), (hour, minute, second, hundredths))` pair: every field 255 leaves that side open, 255
seconds or hundredths count as zero, and anything else that isn't an
actual date and time raises BacnetProtocolError (VALUE\_OUT\_OF\_RANGE). Records are kept from the
start up to, not including, the stop, and each opening and closing
is logged. `align_intervals` aligns a polled log's acquisitions to
the clock when Log\_Interval divides a day, shifted by
`interval_offset` hundredths (modulo Log\_Interval).

Peers can write each of these. To ask a triggered log for one
record, write Trigger TRUE, from a peer or with
`write_property_local`; it reads TRUE until the poller acquires
the record. Read the records with `read_range`.

`total_record_count` seeds Total\_Record\_Count as on
`add_trend_log`.

`storage_path` keeps the log in `<storage_path>.slot0`,
`.slot1`, `.journal` and `.lock`. It is a `str`; a
`pathlib.Path` raises TypeError. Each record is appended to the
journal as the log takes it, and the journal is synchronized every
100 records or, while the log changes, once a minute, and once more
at `stop()`: a power loss costs at most about a minute of records,
and a process that dies loses only the few records not yet written.
Storage that fails is retried with the whole log. One process opens
a log at a time; back the four files up and restore them together,
with the server stopped. Files that 0.16 wrote are upgraded at the
first open, and 0.16 then refuses them. A log reopened
from those files serves its saved records, Total\_Record\_Count,
BUFFER\_READY counts and Notification\_Threshold, Enable,
Stop\_When\_Full and every setting a peer can write, Notification\_Class,
the other reporting settings and Description among them
(`clear_written_reporting=True` drops those first, as on
`add_trend_log`; a Description past 16 KiB is refused with
RESOURCES / NO\_SPACE\_TO\_WRITE\_PROPERTY), and appends one
LOG\_INTERRUPTED record to mark the restart (none when it reopens full
and stopped); the saved state wins over the keyword arguments.
`buffer_size` wins over the saved Buffer\_Size: a smaller one keeps
the newest records. A durable Trend Log Multiple holds at most 15848
records (178426 for an Event Log, 828251 for a Trend Log); a larger
`buffer_size`, or files that can't be read, that another process
has open or that hold another object's state, raise BacnetError. To
tell whether a log will
reopen, check before the call whether either slot file exists and is
not empty: a first start that was cut short can leave both empty. The
files outlive the log: one added again on them reopens. One log has
the files open at a time; `await server.stop()` lets go of them,
so a server built after it can add the log again at once. A stopped
server's logs store nothing more.

### BACnetServer.add_event_log

```python
def add_event_log(
    self,
    instance: int,
    name: str,
    buffer_size: int = 100,
    log_received_notifications: bool = False,
    *,
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
    total_record_count: int = 0,
) -> None
```

Register an Event Log of `buffer_size` records before start().

The log records each event notification the server builds. With
`log_received_notifications` it also records the Confirmed and
UnconfirmedEventNotifications the server receives, unicast or
broadcast, as they decoded; each source is held to a few records a
second, and the rest show in `event_notification_counters()` as
`received_not_logged`.

The log reports BUFFER\_READY to its Notification Class once its
Notification\_Threshold is set (zero, the default, reports nothing);
write it and Notification\_Class with `write_property_local` or
from a peer.

`total_record_count` seeds Total\_Record\_Count as on
`add_trend_log`; BUFFER\_READY counts from the seeded value.

`storage_path` keeps the log in files, as on
`add_trend_log_multiple`, Notification\_Class, the other reporting
settings and Description a write set included; such a write is
refused when it can't be saved, and `clear_written_reporting=True`
drops them first, as on `add_trend_log`. `log_received_notifications` isn't
saved and applies on every start.

### BACnetServer.add_audit_log

```python
def add_audit_log(
    self,
    instance: int,
    name: str,
    storage_path: str,
    buffer_size: int = 100,
    allow_unlocked_storage: bool = False,
) -> None
```

Register an Audit Log kept in files beside storage\_path.

The log keeps two image slots (the files 0.16 wrote, which open as
they are and are then written again in a form 0.16 refuses), a
journal, and a lock file it holds while open, so a second opener is
refused. Each record is synchronized before it is served or
acknowledged. On a file system without file locks, registration
raises BacnetError unless allow\_unlocked\_storage is True.

### BACnetServer.add_device_binding

```python
def add_device_binding(self, device_instance: int, address: str) -> None
```

Register a direct B/IP (IPv4) Device binding on a B/IP server.

Accept IPv4:port or exactly six hex bytes (four IPv4 octets and two port octets).
Another link or parsed address length raises ValueError without retention.
The shared parser's broader grammar remains available to other APIs, not bindings.
Invalid instance/address or duplicate Device raises ValueError. No overwrite,
routing or discovery. Syntax validation precedes the state check: once a
start has taken the objects and while the server runs, parseable calls
raise RuntimeError before the transport/shape checks. Bindings persist
across runs: after stop() the call works again, and adding a binding
still held raises ValueError. start() refuses a binding at a
broadcast or other group address of the link (a multicast address,
255.255.255.255, or the broadcast IP at another port), raising BacnetError
naming the device and the address; bind each device at its unicast address.

### BACnetServer.configure_audit_log_parent

```python
def configure_audit_log_parent(
    self,
    instance: int,
    *,
    parent_device_instance: int,
    parent_audit_log_instance: int,
) -> None
```

Set a registered Audit Log's remote parent; valid pre-start calls replace it.

Identifiers are integers in 0..=4194303, not bool. Invalid/missing/duplicate
local logs or a local parent Device raise ValueError without mutation.
Startup revalidates local identity. Once a start has taken the objects
and while the server runs it raises RuntimeError. The parent persists
across runs with its log instance: the log added again after stop()
gets it at the next start and forwards, with no second call. No call
clears it. Only the selected inbound sink forwards,
using a configured direct B/IP binding with the existing one-attempt confirmed
policy, never deletion or a durable queue. IPv6/SC/MS/TP forwarding is not exposed.

### BACnetServer.configure_audit_notification_sink

```python
def configure_audit_notification_sink(
    self,
    instance: int,
    *,
    policy: Literal["deny_all", "allow_all"],
) -> None
```

Select one registered Audit Log before start(); omission denies receipt.

Invalid policy/instance, missing or duplicate log raises ValueError without
mutation. Startup revalidates before transport preparation/registration
transfer. Once a start has taken the objects and while the server runs
it raises RuntimeError. The sink persists across runs: a restart needs
its Audit Log added again, or start() raises ValueError ("no pending
Audit Log object with instance N"). Payload Source\_Device and
Target\_Device remain peer-reported, not verified origin. No Python callbacks.

### BACnetServer.add_audit_reporter

```python
def add_audit_reporter(
    self,
    instance: int,
    name: str,
    *,
    audit_level: Literal["none", "audit_config", "audit_all"] | None = None,
    auditable_operations: int | None = None,
    issue_confirmed_notifications: bool = False,
) -> None
```

Add an Audit Reporter before start().

A target Reporter is added by `instance` and `name` alone:
`configure_audit_reporters` selects it and gives it its settings.

The Reporter a `BACnetNode`'s `source_audit_reporter` names,
which reports what the node itself sends, gets its settings here:
`audit_level` and
`auditable_operations` (bit n for AuditOperation n), which it
needs, and `issue_confirmed_notifications`. Nothing changes them
later, and an added object can't be taken back, so this call raises
ValueError for that Reporter without both, with nothing added;
`audit_level="none"` is a choice, and records nothing. After
`close()` give them again with the Reporter.

ValueError for any other Reporter given one of the three, since
nothing would audit by it: a target Reporter's settings come from
`configure_audit_reporters`. On a standalone `BACnetServer`, and
on a node without `source_audit_reporter`, that is every one.

### BACnetServer.configure_audit_recipient

```python
def configure_audit_recipient(
    self,
    recipient: AuditRecipientInput,
    *,
    audit_level: Literal["default", "none", "audit_config", "audit_all"] | None = None,
    auditable_operations: int | None = None,
) -> None
```

Provision the copied Device-owned recipient before startup.

Accepts a concrete remote Device (not instance 4194303), or a supported
direct unicast IPv4 BACnetAddress on B/IP. The selected target Reporter
requires provision even at Audit\_Level NONE. Add Device routes with
add\_device\_binding independently. Missing Device routes start with
CONFIGURATION\_ERROR; live changes require usable old and new routes.
A start reads it when it takes the objects; from then until stop() the
call raises RuntimeError. The recipient persists across runs and may
change after stop(); no call clears it. Use Device property writes after start for atomic
old/new delivery. No NULL recipient sentinel.

The Device serves Audit\_Level and Auditable\_Operations beside the
recipient, both writable. audit\_level and auditable\_operations take
the forms add\_analog\_value takes; each left out keeps its default:
"default", which inherits the Reporter's level, and every operation
but READ, NOTIFICATION and SUBSCRIPTION.

ValueError on a node with `source_audit_reporter`: its Device's one
recipient is the node's `audit_recipient`.

### BACnetServer.configure_audit_reporters

```python
def configure_audit_reporters(self, reporters: list[AuditReporterConfiguration]) -> None
```

Replace the complete target Reporter set before start (one through 64).

Each configuration identifies a registered concrete Reporter (0..4194302).
Invalid instance values (including bool and non-int), duplicate identities,
invalid settings or missing objects raise ValueError. Wrong container types
and wrong types for other setting fields raise TypeError. The entire input
is copied and validated before pending changes. Once a start has taken
the objects and while the server runs it raises RuntimeError. The
settings persist across runs: a restart needs each configured Reporter
added again, which gets them at the next start; otherwise start() raises
ValueError ("no pending Audit Reporter object with instance N"). No call
clears them.
Omitted optional fields reset to catch-all selectors, all priorities and
absent delay/control properties. maximum\_send\_delay accepts None or an
integer 0..3600: zero exposes immediate Maximum\_Send\_Delay/Send\_Now;
positive values enable bounded ordinary target batching. Bool/non-integer
delay raises TypeError; an integer outside unsigned32 raises
OverflowError and one past 3600 ValueError. An `instance`,
`auditable_operations` or `audit_priority_filter` outside its
integer type (unsigned32, unsigned64, unsigned16) raises OverflowError
too.
Enabled nominal overlaps expose CONFIGURATION\_ERROR on every affected
Reporter's RELIABILITY; the lowest instance emits, before operation filters.
Empty/all-None selectors select no nominal targets. Mandatory Reporter
writes and Device recipient changes have separate bounded capture rules.
All Reporters use the one provisioned Device recipient and share the same
64-operation admission budget. Source reporting remains exactly one.

ValueError on a node with `source_audit_reporter`, which can't have
target Audit beside it: its Device has one Audit recipient.

### BACnetServer.add_loop

```python
def add_loop(
    self,
    instance: int,
    name: str,
    output_units: EngineeringUnits | int = 62,
    *,
    controlled_variable_units: Optional[EngineeringUnits | int] = None,
    proportional_constant_units: Optional[EngineeringUnits | int] = None,
    integral_constant_units: Optional[EngineeringUnits | int] = None,
    derivative_constant_units: Optional[EngineeringUnits | int] = None,
    priority_for_writing: Optional[int] = None,
) -> None
```

Add a Loop (PID) object to the server (before starting).

The keyword arguments set rows that are read-only over the network:
Controlled\_Variable\_Units and the three gain units rows (NO\_UNITS when
omitted) and Priority\_For\_Writing (16 when omitted). Units above 65535
or a priority outside 1..=16 raise BacnetProtocolError with
VALUE\_OUT\_OF\_RANGE; a priority outside 0..=255 raises OverflowError.
Peers can write Action (DIRECT until written).

Controlled\_Variable\_Reference and Manipulated\_Variable\_Reference read
as a `tagged` value holding the context-tagged reference; while
unset they name instance 4194303 (an Analog Input and an Analog Output
respectively), and writing a reference to that instance unsets them.
A null written to any Loop reference succeeds and changes nothing.

### BACnetServer.add_command

```python
def add_command(
    self,
    instance: int,
    name: str,
    *,
    action: Optional[list[list[ActionCommand]]] = None,
    action_text: Optional[list[str]] = None,
) -> None
```

Add a Command object; writing N to its Present\_Value runs action\[N-1\].

`action_text` serves Action\_Text and needs one text per list. A
command whose `device_identifier` isn't a Device raises ValueError.
A priority outside 1..=16, a value with no encoding, or a text count
that differs from the list count raises BacnetProtocolError with
VALUE\_OUT\_OF\_RANGE.

### BACnetServer.add_timer

```python
def add_timer(
    self,
    instance: int,
    name: str,
    *,
    state_change_values: Optional[list[Optional[PropertyValue]]] = None,
    references: Optional[list[tuple[ObjectIdentifier, PropertyIdentifier] | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]] | DeviceObjectPropertyReference]] = None,
    priority_for_writing: Optional[int] = None,
    storage_path: Optional[str] = None,
    clear_written_config: bool = False,
) -> None
```

Add a Timer object.

With `state_change_values` or `references` the Timer serves
State\_Change\_Values, List\_Of\_Object\_Property\_References and
Priority\_For\_Writing, and each transition writes its entry of
`state_change_values` to every reference at
`priority_for_writing` (16 when omitted). The seven entries run from
IDLE\_TO\_RUNNING to EXPIRED\_TO\_RUNNING; `None` writes nothing and a
NULL relinquishes. References take the `add_channel` members shape.
A wrong entry count, or `priority_for_writing` without either of
the other two, raises ValueError, a non-primitive entry TypeError,
and a priority outside 1..=16 BacnetProtocolError with
VALUE\_OUT\_OF\_RANGE.

With `storage_path` the Timer keeps in that file what a peer writes
to State\_Change\_Values, List\_Of\_Object\_Property\_References (with
Priority\_For\_Writing), Default\_Timeout and Description, and a saved
write wins over the keywords at the next start; such a write is refused when it can't
be saved, and a Description past 16 KiB is refused with RESOURCES /
NO\_SPACE\_TO\_WRITE\_PROPERTY. `clear_written_config=True` drops what
was saved first, so the keywords apply again. A file that doesn't
load raises BacnetError.

### BACnetServer.add_load_control

```python
def add_load_control(
    self,
    instance: int,
    name: str,
    *,
    shed_levels: Optional[Sequence[tuple[int, str]]] = None,
    shed: Optional[Callable[[ShedRequest], ShedStatus]] = None,
    stop: Optional[Callable[[], object]] = None,
    full_duty_baseline: Optional[float] = None,
    state_description: Optional[str] = None,
    agreed_duty_window: Optional[int] = None,
    storage_path: Optional[str] = None,
    clear_written_shed_levels: bool = False,
) -> None
```

Add a Load Control object (#2479).

`shed_levels` sets Shed\_Levels and Shed\_Level\_Descriptions as
`(level, description)` pairs in order of increasing shed; a level
of 0, the no-shed level, raises BacnetProtocolError with
VALUE\_OUT\_OF\_RANGE. Clients may rewrite a level but not resize the
array.

`shed` is the application's route for the loads. The object calls
it with a `ShedRequest` each time it looks at a request, on every
write that changes it, on a change of its shed levels or baseline
through `set_load_control_shed_levels_local` or
`set_load_control_full_duty_baseline_local`, and on the server's
once-a-second pass while
one is pending or under way, and it answers `(progress, expected, actual)`: `"waiting"`, `"shedding"` or `"compliant"`, then
the expected and actual levels as `ShedLevel` mappings in the
requested choice. `stop` (optional, needs `shed`) is called with
no arguments once a request `shed` was asked about ends, removal
of the object included, and when a start that asked fails or is
cancelled. A start that fails keeps the request for the next start
(#2752); a cancelled one drops the objects, so only the file a
`storage_path` names keeps it. Make
it idempotent: it may come with no loads shed, and twice with no
`shed` between. Without `shed` nothing is shed: a request runs
SHED\_NON\_COMPLIANT from Start\_Time to its end.

Both run with the server's object database locked: they must return
at once, may not await, and may not start a binding operation (it
raises RuntimeError), nor wait on the event loop or another thread
for one. An exception, or an answer of another shape (a coroutine
from either callable included, closed unawaited), is shown through
`sys.unraisablehook`; `shed` then counts as nothing shed, and the
request ends anyway after `stop`.
A callable that isn't callable raises TypeError, and `stop`
without `shed` ValueError.

`full_duty_baseline` (kilowatts, finite and not negative, or
BacnetProtocolError) and `state_description` serve those optional
properties, read-only; the baseline reaches `shed` as
`ShedRequest.full_duty_baseline`. `agreed_duty_window` (minutes,
0 when omitted) is the Duty\_Window a request takes when no client
wrote one, and the one a finished request returns to.

With `storage_path` the object keeps its shed request in that file
(#2497): the request properties, the agreed Duty\_Window, the shed
state, Enable, and a Description and the Shed\_Levels elements a
client wrote (#2502). A rebuilt object looks at a request that was
pending or being shed again, as though Start\_Time had just been
written, and calls `shed` for it; one that was being shed calls
`stop` when it ends. A write that cannot be saved is refused with
DEVICE / OPERATIONAL\_PROBLEM. The shed levels, baseline and state
description are configuration the file does not keep: give them as
keywords at every start, so a restored request is put to `shed`
with them. A written Shed\_Levels element wins over the
`shed_levels` keyword's level for it, one past the end of the
keyword's array is dropped, and `set_load_control_shed_levels_local`
drops them all; `clear_written_shed_levels=True` drops them first,
so the keyword applies whole (a refused level raises with the file
untouched; without `storage_path` the keyword does nothing).
Without `shed_levels` the written ones
are neither served nor dropped: the file keeps them for a start that
gives the levels. The
`set_load_control_*_local` methods work only once the server runs,
after that first look, so use them for changes while it runs. Give
each Load Control its own file; one that holds another object's
request raises BacnetError.

### BACnetServer.add_program

```python
def add_program(self, instance: int, name: str) -> None
```

### BACnetServer.add_lighting_output

```python
def add_lighting_output(
    self,
    instance: int,
    name: str,
    *,
    high_end_trim: Optional[float] = None,
    low_end_trim: Optional[float] = None,
    trim_fade_time: Optional[int] = None,
    color_reference: Optional[ObjectIdentifier] = None,
    color_override: Optional[bool] = None,
    override_color_reference: Optional[ObjectIdentifier] = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
) -> None
```

Add a Lighting Output object.

Its Lighting\_Command reads as a `tagged` value, and writes as
`application_data`, holding the context-tagged BACnetLightingCommand,
operation NONE
(`b"\x09\x00"`) until written. An `octet_string` or any other
datatype is refused with INVALID\_DATA\_TYPE, and a command its operation
can't take with VALUE\_OUT\_OF\_RANGE. The object carries each command
out: a fade or ramp puts its level in Present\_Value at once and moves
Tracking\_Value there over time, with In\_Progress showing FADE\_ACTIVE
or RAMP\_ACTIVE; a step changes the level at once; and with
Blink\_Warn\_Enable TRUE the warn commands hold the level for
Egress\_Time seconds before relinquishing or turning it off.

A Present\_Value or Relinquish\_Default level above 0.0 and below 1.0
is stored as 1.0, and one outside 0.0 to 100.0 is refused with
VALUE\_OUT\_OF\_RANGE, but for Present\_Value's warn values -1.0 (WARN),
-2.0 (WARN\_RELINQUISH) and -3.0 (WARN\_OFF). Tracking\_Value reads the
same level as Present\_Value whenever no fade or ramp is running.

`high_end_trim` and `low_end_trim` (1.0 to 100.0 percent) serve
the trims that bound Tracking\_Value, and with either one
Trim\_Fade\_Time, set in milliseconds (0 to 86400000) by
`trim_fade_time`; without a trim none of the three rows is served.
A value out of range raises BacnetProtocolError (VALUE\_OUT\_OF\_RANGE).
The colour keywords are as on `add_binary_lighting_output`, and the
profile keywords as on `add_analog_input`. The trim and colour
keywords need a server made with `protocol_revision=24`
(ValueError otherwise, #2846).

### BACnetServer.add_binary_lighting_output

```python
def add_binary_lighting_output(
    self,
    instance: int,
    name: str,
    *,
    color_reference: Optional[ObjectIdentifier] = None,
    color_override: Optional[bool] = None,
    override_color_reference: Optional[ObjectIdentifier] = None,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
) -> None
```

Add a Binary Lighting Output object.

`color_reference` serves Color\_Reference, the Color or Color
Temperature object the output takes its colour from (instance
4194303 names none). `override_color_reference` adds Color\_Override
and Override\_Color\_Reference, and `color_override=True` turns the
override on; it needs an `override_color_reference`, and both need
a `color_reference` (ValueError otherwise). `color_override=False`
on its own means no override. A reference to another object type raises
BacnetProtocolError (VALUE\_OUT\_OF\_RANGE). All three rows take writes;
`lighting_color` follows them. Profile keywords as on
`add_analog_input`. The three colour keywords need a server made
with `protocol_revision=24` (ValueError otherwise, #2846).

### BACnetServer.add_color

```python
def add_color(
    self,
    instance: int,
    name: str,
    *,
    present_value: Optional[tuple[float, float]] = None,
    default_color: Optional[tuple[float, float]] = None,
    storage_path: Optional[str] = None,
    clear_written_default: bool = False,
    value_source_tracking: bool = False,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
) -> None
```

Add a Color object: a CIE 1931 xy colour, D65 white
`(0.3127, 0.3290)` unless `present_value` gives an `(x, y)`
pair, each 0.0 to 1.0 (BacnetProtocolError otherwise). It reads as a
`list` of two `real` values. `value_source_tracking` serves
Value\_Source, the writer of the last Present\_Value or Color\_Command
that set it. Profile keywords as on `add_analog_input`.

At start the server drives the output to `default_color` (D65
unless given), at once, over any `present_value`. `(0.0, 0.0)`
keeps the colour from before the restart instead, kept in
`storage_path` (the file the object keeps Present\_Value in); with
nothing stored it keeps `present_value`, and with neither,
In\_Progress reads NOT\_CONTROLLED until a write drives the output.
The file keeps a Default\_Color written over the network too, which
wins over `default_color` at the next start; such a write is
refused when it can't be saved. `clear_written_default=True` drops
a saved one first, so `default_color` applies again. The file
keeps a Description a client writes as well, across restarts: it is
saved before the write is answered, refused with DEVICE /
OPERATIONAL\_PROBLEM when it can't be, and refused with RESOURCES /
NO\_SPACE\_TO\_WRITE\_PROPERTY past 16 KiB. `clear_written_default`
leaves a saved Description in place. A file that doesn't load
raises BacnetError.

The Color object type came with Protocol\_Revision 24: on a server
made without `protocol_revision=24` this raises ValueError, before
any file is opened (#2846).

### BACnetServer.add_color_temperature

```python
def add_color_temperature(
    self,
    instance: int,
    name: str,
    *,
    present_value: Optional[int] = None,
    min_pres_value: Optional[int] = None,
    max_pres_value: Optional[int] = None,
    default_color_temperature: Optional[int] = None,
    storage_path: Optional[str] = None,
    clear_written_default: bool = False,
    value_source_tracking: bool = False,
    tags: Optional[list[NameValue]] = None,
    profile_location: Optional[str] = None,
    profile_name: Optional[str] = None,
) -> None
```

Add a Color Temperature object: a correlated colour temperature in
kelvin, 4000 unless `present_value` says otherwise.
`min_pres_value` and `max_pres_value` narrow the 1000 to 30000
range and come together (ValueError otherwise); `present_value` is
clamped to them. A value out of range raises BacnetProtocolError.
`value_source_tracking` is as on `add_color`.
`default_color_temperature` (4000 unless given, clamped to the
limits), `storage_path` and `clear_written_default` work as on
`add_color`, with 0 keeping the temperature from before the
restart; the file keeps a written Description the same way. It
needs `protocol_revision=24` as `add_color` does (#2846).

### BACnetServer.add_channel

```python
def add_channel(
    self,
    instance: int,
    name: str,
    channel_number: int,
    members: Optional[list[tuple[ObjectIdentifier, PropertyIdentifier] | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]] | DeviceObjectPropertyReference]] = None,
    execution_delay: Optional[list[int]] = None,
    control_groups: Optional[list[int]] = None,
    *,
    allow_group_delay_inhibit: bool = False,
    storage_path: Optional[str] = None,
    clear_written_config: bool = False,
) -> None
```

Add a Channel; a write of its Present\_Value is passed on to `members`.

`channel_number` (0..=65535) is the number a WriteGroup names. Each
member is an `(object, property)` or `(object, property, array_index)` tuple for a property in this device, or a
`DeviceObjectPropertyReference` mapping; one naming this server's
Device is kept in its local form, and one naming another Device is
written there through the server's device bindings
(`add_device_binding` or a heard I-Am). `execution_delay` holds
one delay in milliseconds per member (zeros when omitted),
`control_groups` the WriteGroup groups the Channel is in (`[0]`,
none, when omitted), and `allow_group_delay_inhibit` lets a
WriteGroup that asks for no delays skip them. All of them are
writable over the network too.

A wrong shape or type raises TypeError. An unknown or missing mapping
key or a device that isn't a Device raises ValueError. A channel
number outside unsigned16, or an index (a tuple's or a mapping's), a
delay or a group outside unsigned32, raises OverflowError. A delay
count that differs from the member count or an empty group list
raises BacnetProtocolError with VALUE\_OUT\_OF\_RANGE; more than
1024 members or 64 groups, NO\_SPACE\_TO\_WRITE\_PROPERTY. Nothing is
registered after any of them.

With `storage_path` the Channel keeps in that file what a peer
writes to its members, Execution\_Delay, Channel\_Number,
Control\_Groups, Allow\_Group\_Delay\_Inhibit and Description, and each
saved write wins over its argument at the next start; such a write is refused
when it can't be saved, and a Description past 16 KiB is refused with
RESOURCES / NO\_SPACE\_TO\_WRITE\_PROPERTY. `clear_written_config=True`
drops what was saved first, so the arguments apply again. A file
that doesn't load raises BacnetError.

### BACnetServer.add_life_safety_point

```python
def add_life_safety_point(self, instance: int, name: str) -> None
```

### BACnetServer.add_life_safety_zone

```python
def add_life_safety_zone(self, instance: int, name: str) -> None
```

### BACnetServer.add_group

```python
def add_group(
    self,
    instance: int,
    name: str,
    members: Optional[list[tuple[ObjectIdentifier, list[tuple[PropertyIdentifier, Optional[int]]]]]] = None,
) -> None
```

Group whose Present\_Value is rebuilt from `members` on each read.

`members` has the `read_property_multiple` spec shape. A member with no properties, or one
reporting a group's Present\_Value, raises ValueError naming its
position and the rule. Any property identifier is taken, those ASHRAE
assigns above 4194303 included. Indexes outside unsigned32 raise
OverflowError.

### BACnetServer.add_global_group

```python
def add_global_group(
    self,
    instance: int,
    name: str,
    *,
    members: Optional[list[tuple[ObjectIdentifier, PropertyIdentifier] | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]] | DeviceObjectPropertyReference]] = None,
) -> None
```

Add a Global Group object; `members` seeds Group\_Members, in the
form a typed read of it gives. A member naming this server's Device
is stored in its local form, and a device identifier that isn't a
Device raises ValueError.

### BACnetServer.add_structured_view

```python
def add_structured_view(self, instance: int, name: str) -> None
```

### BACnetServer.add_access_door

```python
def add_access_door(
    self,
    instance: int,
    name: str,
    *,
    door_members: Optional[list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]] = None,
    alarm_values: Optional[list[int]] = None,
    fault_values: Optional[list[int]] = None,
    masked_alarm_values: Optional[list[int]] = None,
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

Add an Access Door object to the server (before starting).

`door_members` sets Door\_Members, the objects that make up the door
(read-only over the network). Each element is an `ObjectIdentifier`
in this device or a `(device, object)` pair of identifiers for one
in another device. A pair whose device isn't a Device object
identifier raises ValueError, and nothing is registered.

`alarm_values`, `fault_values` and `masked_alarm_values` set the
starting Alarm\_Values, Fault\_Values and Masked\_Alarm\_Values, as
BACnetDoorAlarmState numbers other than NORMAL (1 to 8, or 256 to
65535); peers can write all three. Door\_Alarm\_State stays NORMAL or a member of the
alarm or fault values, never a masked state: a simulated value
outside them is refused, and masking the current state returns the
door to NORMAL. An alarm value raises a CHANGE\_OF\_STATE alarm after
Time\_Delay, and a fault value makes Reliability MULTI\_STATE\_FAULT. Any
other number, NORMAL (0) included, raises BacnetProtocolError with
VALUE\_OUT\_OF\_RANGE, and nothing is registered.

`storage_path` and `clear_written_reporting` keep the reporting
settings and Description a peer writes in that file, as on
`add_analog_input`, and the door's event algorithm parameters:
Time\_Delay, Time\_Delay\_Normal, Alarm\_Values, Fault\_Values and
Masked\_Alarm\_Values. A list a peer wrote is served again after a
restart, over its keyword here, and the door's event detection uses
it; `clear_written_reporting=True` drops it, so the keyword
applies again. A saved list is held to what a write is, so a file
naming NORMAL or a number outside the enumeration raises
BacnetError.

### BACnetServer.add_access_credential

```python
def add_access_credential(
    self,
    instance: int,
    name: str,
    *,
    assigned_access_rights: Optional[list[AssignedAccessRights]] = None,
    authorization_exemptions: Optional[list[int]] = None,
) -> None
```

Configure a credential before starting; invalid input registers nothing.

Assignments default to an empty array. Each mapping needs its reference
and an actual bool enable flag. Missing/unknown keys or a non-Device
device member raise ValueError; incorrect Python types raise TypeError.
Wrong object kinds raise BacnetProtocolError PROPERTY/VALUE\_OUT\_OF\_RANGE,
except instance 4194303, the existing unused marker.

Omitted/None exemptions leave the optional row absent; \[\] serves an
empty row. Integers 0..6 and 64..255 are accepted by the Rust setter.
Bool/non-int elements raise TypeError; values outside u32 raise
OverflowError; reserved values within u32 raise BacnetProtocolError
PROPERTY/VALUE\_OUT\_OF\_RANGE. Value 2 exempts this rights criterion only.

### BACnetServer.evaluate_access_rights

```python
def evaluate_access_rights(
    self,
    credential: ObjectIdentifier,
    point: ObjectIdentifier,
) -> Awaitable[AccessRightsEvaluation]
```

Inspect the native local rights stage (Clause 12.34.9.2).

Returns a plain mapping. Every key is present; access\_event and rule
are None where inapplicable. A rule index is its one-based position
in the positive/negative array. Unresolved assignments retain their
original one-based indices, order, duplicates and device references;
skipped entries do not compact later indices. Granted may coexist
with unresolved rights; exempt has no unresolved entries.

Granted means this stage passed, not final authorization. Exempt
applies only to this criterion (Clause 12.35.25). The denial event
is evidence, not a recorded Access\_Event. No remote reads, COV/event
reports or physical actions occur. Credential validity, point health,
threat, accompaniment, passback and occupancy remain separate checks.

Requires a started server (RuntimeError otherwise). Missing or wrong
object types raise BacnetProtocolError OBJECT/UNKNOWN\_OBJECT, checking
the credential first. Future unmapped result variants raise RuntimeError.

### BACnetServer.add_access_point

```python
def add_access_point(
    self,
    instance: int,
    name: str,
    *,
    access_doors: Optional[list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]] = None,
    number_of_authentication_policies: Optional[int] = None,
    authentication_policies: Optional[list[tuple[str, AuthenticationPolicy]]] = None,
    supported_authorization_modes: Optional[list[int]] = None,
    priority_for_writing: Optional[int] = None,
) -> None
```

Add an Access Point object to the server (before starting).

`access_doors` sets Access\_Doors (read-only over the network), in the
element forms `add_access_door` takes for `door_members`. A pair
whose device isn't a Device object identifier raises ValueError, and a
reference to anything but an Access Door raises BacnetProtocolError
with VALUE\_OUT\_OF\_RANGE; either way nothing is registered.

`number_of_authentication_policies` (1 when omitted, never 0) and
`priority_for_writing` (16 when omitted, else 1 to 16; outside
0..=255 OverflowError) set Number\_Of\_Authentication\_Policies and
Priority\_For\_Writing, which are read-only over the network. `supported_authorization_modes` lists
the BACnetAuthorizationMode numbers the application carries out, the
values a write of Authorization\_Mode can take: AUTHORIZE (0) alone
when omitted, and AUTHORIZE must be in any list given; proprietary
modes run from 64 to 65535. A value outside those raises
BacnetProtocolError with VALUE\_OUT\_OF\_RANGE. Peers write
Active\_Authentication\_Policy (1 to the policy count) and
Authorization\_Mode (one of the supported modes).

`authentication_policies` sets Authentication\_Policy\_List and
Authentication\_Policy\_Names as `(name, policy)` pairs, both
read-only over the network, and the policy count to their number. A
policy's entries name the Credential Data Inputs and the step each
serves, from 1. An empty list, or more than 256 pairs, raises
BacnetProtocolError with VALUE\_OUT\_OF\_RANGE; an index or timeout
outside 0..=4294967295 raises OverflowError. A policy with no
entries, a reference to anything but a Credential Data Input, or
indexes that don't start at 1 and climb by at most one is kept but
can't be in effect: while it is, Active\_Authentication\_Policy reads 0
until a peer writes a usable policy. While any such policy is listed,
or the active policy is 0, Reliability reads CONFIGURATION\_ERROR and
the point takes no access events. A
`number_of_authentication_policies` given as well is applied after
and resizes both arrays, new policies empty and new names `""`; it
can be at most 256 with the pairs (VALUE\_OUT\_OF\_RANGE above).

### BACnetServer.add_access_rights

```python
def add_access_rights(
    self,
    instance: int,
    name: str,
    *,
    positive_access_rules: Optional[list[AccessRule]] = None,
    negative_access_rules: Optional[list[AccessRule]] = None,
    enable: bool = True,
    accompaniment: Optional[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]] = None,
    storage_path: Optional[str] = None,
) -> None
```

Add an Access Rights object to the server (before starting).

`positive_access_rules` and `negative_access_rules` set the two
rule arrays as `AccessRule` mappings, and `enable` sets Enable
(`PropertyIdentifier.ENABLE`, property 133), whose FALSE
disables every rule. Peers can write all three over the network. A
wrong shape or type raises TypeError, an unknown or missing key or a
device that isn't a Device raises ValueError, and a location naming
anything but an Access Point or Access Zone raises BacnetProtocolError
with VALUE\_OUT\_OF\_RANGE, and so does a list of more than 1024 rules
(NO\_SPACE\_TO\_WRITE\_PROPERTY). Nothing is registered after any of
them. The server stores and serves the rules. Applications can call
`evaluate_access_rights` to inspect the local rights stage.

`accompaniment` serves the optional Accompaniment row: the Access
Rights, Access Credential or Access User object that a second
credential, presented with the first, has to match. It takes an
`ObjectIdentifier` in this device or a `(device, object)` pair,
as `door_members` does; instance 4194303 asks for no
accompaniment. Left out, the object has no Accompaniment row and
clients can't add one; once served, clients can write it. A pair
whose device isn't a Device raises ValueError, and any other object
type raises BacnetProtocolError with VALUE\_OUT\_OF\_RANGE. A read
gives the reference back in the form the keyword takes.

With `storage_path`, a rule array, Enable, Accompaniment or
Description that a client writes is kept in that file across
restarts, and wins over the keyword given for it at the next start,
which is then checked but not applied; a saved Accompaniment is
served even without the keyword. A Description past 16 KiB is
refused with RESOURCES / NO\_SPACE\_TO\_WRITE\_PROPERTY.
To lift a saved requirement, write the no-accompaniment reference
(instance 4194303), which keeps the row; to drop the row, remove the
storage file, which also drops the saved rules and Enable. A
write that cannot be saved is refused with DEVICE /
OPERATIONAL\_PROBLEM and the old value stays. Without it, written
values live in memory only. `storage_path` is a `str`; a
`pathlib.Path` raises TypeError. Give each object a file of its
own: one that holds another object's state, or anything this backend
did not write, makes this call raise BacnetError
(BacnetProtocolError for a saved rule or Accompaniment the object
would refuse).

### BACnetServer.add_access_user

```python
def add_access_user(
    self,
    instance: int,
    name: str,
    *,
    credentials: Optional[list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]] = None,
    members: Optional[list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]] = None,
    member_of: Optional[list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]] = None,
) -> None
```

Add an Access User object to the server (before starting).

`credentials` sets Credentials, the Access Credential objects the
user holds, and `members` and `member_of` set Members and
Member\_Of, the Access Users one level below and above this one in a
hierarchy of users. All three are read-only over the network and
take the element forms `add_access_door` takes for
`door_members`. A pair whose device isn't a Device object
identifier raises ValueError, and a reference to anything but an
Access Credential in `credentials`, or an Access User in the other
two, raises BacnetProtocolError with VALUE\_OUT\_OF\_RANGE; either way
nothing is registered. A read of a list gives the references back in
the forms the keywords take, or `[]` while it is empty.

### BACnetServer.add_access_zone

```python
def add_access_zone(
    self,
    instance: int,
    name: str,
    *,
    entry_points: Optional[list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]] = None,
    exit_points: Optional[list[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]]] = None,
    alarm_values: Optional[list[int]] = None,
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

Add an Access Zone object to the server (before starting).

`entry_points` and `exit_points` set Entry\_Points and Exit\_Points,
the Access Points leading into and out of the zone (read-only over
the network), in the element forms `add_access_door` takes for
`door_members`. A pair whose device isn't a Device object
identifier raises ValueError, and a reference to anything but an
Access Point raises BacnetProtocolError with VALUE\_OUT\_OF\_RANGE;
either way nothing is registered. A read of either list gives the
references back in the forms the keywords take.

`alarm_values` sets the starting Alarm\_Values, the occupancy states
the zone reports with a CHANGE\_OF\_STATE alarm after Time\_Delay, as
BACnetAccessZoneOccupancyState numbers other than NORMAL (1 to 6, or
64 to 65535); peers can write it too. Any other number, NORMAL (0)
included, raises BacnetProtocolError with VALUE\_OUT\_OF\_RANGE and
`first_failed_element_number` naming it, from 1, and nothing is
registered. Left out, the list starts empty.

`storage_path` and `clear_written_reporting` keep the reporting
settings and Description a peer writes in that file, as on
`add_analog_input`, and the zone's event algorithm parameters:
Time\_Delay, Time\_Delay\_Normal and Alarm\_Values. A list a peer wrote
is served again after a restart, over `alarm_values` here, and
the zone's event detection uses it;
`clear_written_reporting=True` drops it, so the keyword applies
again. A saved list is held to what a write is, so a file naming
NORMAL or a number outside the enumeration raises BacnetError.

### BACnetServer.add_credential_data_input

```python
def add_credential_data_input(
    self,
    instance: int,
    name: str,
    *,
    supported_formats: Optional[list[tuple[int | tuple[int, int | None, int | None], int]]] = None,
) -> None
```

Add a Credential Data Input object to the server (before starting).

`supported_formats` sets Supported\_Formats and
Supported\_Format\_Classes (read-only over the network) as
`(format, format_class)` pairs. A format is a
BACnetAuthenticationFactorType number, or a
`(format_type, vendor_id, vendor_format)` triple whose vendor
members may each be None (absent), as a read gives them; a CUSTOM
format (2) needs both. A format outside the closed production, a CUSTOM
format without its vendor members or a nonzero vendor member on
another format raises BacnetProtocolError with VALUE\_OUT\_OF\_RANGE; a
vendor member above 65535 raises OverflowError. While Out\_Of\_Service is TRUE a client's simulated
Present\_Value must name one of these formats with its class, or be
the UNDEFINED or ERROR factor with class 0.

### BACnetServer.add_alert_enrollment

```python
def add_alert_enrollment(
    self,
    instance: int,
    name: str,
    initial_source: ObjectIdentifier,
    *,
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

Add an Alert Enrollment to the server (before starting).

`storage_path` and `clear_written_reporting` keep the reporting
settings and Description a peer writes in that file, as on
`add_analog_input`.

### BACnetServer.add_event_enrollment

```python
def add_event_enrollment(
    self,
    instance: int,
    name: str,
    event_type: EventType = ...,
    *,
    object_property_reference: tuple[ObjectIdentifier, PropertyIdentifier] | tuple[ObjectIdentifier, PropertyIdentifier, Optional[int]] | DeviceObjectPropertyReference | None = None,
    event_parameters: Optional[PropertyValue] = None,
    fault_parameters: Optional[PropertyValue] = None,
    time_delay_normal: Optional[int] = None,
    storage_path: Optional[str] = None,
    clear_written_reporting: bool = False,
) -> None
```

Add an Event Enrollment (Clause 12.12) to the server (before starting).

Event\_Type follows Event\_Parameters: it reads NONE while they are
unset (the `none` alternative) and the written algorithm's type
after. `event_type` only applies to the legacy octet-string
Event\_Parameters, which name no algorithm: it is the algorithm they
run and the Event\_Type served while they are held.

Object\_Property\_Reference, read-only to peers, reads as one typed
`device_object_property_reference` mapping. It names Analog Input
4194303's Present\_Value while the enrollment has no reference.
Fault\_Parameters reads as the context-tagged `none` choice while no
fault algorithm is set, and writing that clears it; a null written to
it succeeds and changes nothing.

`storage_path` and `clear_written_reporting` keep the reporting
settings and Description a peer writes in that file, as on
`add_analog_input`. The file keeps a written Event\_Parameters,
Fault\_Parameters and Time\_Delay\_Normal too, and the restarted
enrollment is evaluated with them: Event\_Type and Fault\_Type follow
the restored parameters. Time\_Delay is a member of
Event\_Parameters and is kept with them. With `storage_path`,
Event\_Parameters or Fault\_Parameters whose encoding is past 64 KiB
are refused with NO\_SPACE\_TO\_WRITE\_PROPERTY; without it the
enrollment takes them as before.

`object_property_reference` names the property the enrollment
monitors, as an `(object, property)` or `(object, property, array_index)` tuple or a `DeviceObjectPropertyReference` mapping,
the forms `add_trend_log` takes for `reference`. Peers can't
write it, so it applies at every start and is never saved; without
it the enrollment monitors nothing.

The parameter keywords configure those three (#2426):
`event_parameters` and `fault_parameters`, each a
`PropertyValue` in the form `write_property_local` takes for the
property (the encoding through `PropertyValue.application_data`,
or a value a read of the property returned), and
`time_delay_normal` (seconds). None leaves the enrollment's
default. Each value is checked as a write of the property is, and
one the enrollment refuses raises BacnetProtocolError, such as
octets that aren't one whole parameter value. A negative delay
raises OverflowError. A keyword value is not held to the 64 KiB
cap, which only a saved write meets. The keywords apply before storage attaches,
so they are never saved: a value a peer wrote and the file holds is
served over its keyword, and the keyword applies again on a start
that passes `clear_written_reporting=True`. A
`write_property_local` of a parameter after the builder call is
kept like a peer's write.

### BACnetServer.add_elevator_group

```python
def add_elevator_group(
    self,
    instance: int,
    name: str,
    machine_room_id: Optional[ObjectIdentifier] = None,
    *,
    members: Optional[list[ObjectIdentifier]] = None,
) -> None
```

Add an Elevator Group; machine\_room\_id must be a Positive Integer Value.

members fills Group\_Members with lifts or escalators; any other
object type raises BacnetProtocolError (VALUE\_OUT\_OF\_RANGE).
Group\_Mode, Landing\_Calls and Landing\_Call\_Control are served only
while one member is a Lift.

### BACnetServer.add_escalator

```python
def add_escalator(self, instance: int, name: str) -> None
```

### BACnetServer.add_lift

```python
def add_lift(self, instance: int, name: str, num_floors: int) -> None
```

### BACnetServer.add_staging

```python
def add_staging(
    self,
    instance: int,
    name: str,
    present_value: float,
    min_present_value: float,
    units: EngineeringUnits | int,
    priority_for_writing: int,
    stages: list[tuple[float, list[bool], float]],
    target_references: list[ObjectIdentifier],
    stage_names: list[str] | None = None,
) -> None
```

Add a validated local-target Staging object before start().

### BACnetServer.add_averaging

```python
def add_averaging(
    self,
    instance: int,
    name: str,
    *,
    window_interval: int | None = None,
    window_samples: int | None = None,
) -> None
```

Add an Averaging object before start().

`window_interval` sets Window\_Interval in seconds (900 when omitted)
and `window_samples` sets Window\_Samples (15 when omitted). Peers
can write both, and each write discards the samples. An interval of 0,
or a sample count of 0 or above 1440, raises VALUE\_OUT\_OF\_RANGE.

Object\_Property\_Reference reads as one
`device_object_property_reference` value whose mapping includes all
four keys; while unset its object is Analog Input
4194303's Present\_Value, and writing a reference whose object or
Device is at instance 4194303 unsets it. A null written to it succeeds
and changes nothing.

### BACnetServer.add_integer_value

```python
def add_integer_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_positive_integer_value

```python
def add_positive_integer_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_large_analog_value

```python
def add_large_analog_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_character_string_value

```python
def add_character_string_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_octet_string_value

```python
def add_octet_string_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_bit_string_value

```python
def add_bit_string_value(self, instance: int, name: str) -> None
```

### BACnetServer.add_accumulator

```python
def add_accumulator(
    self,
    instance: int,
    name: str,
    units: EngineeringUnits | int = 62,
    *,
    scale: float | int | None = None,
    prescale: Optional[tuple[int, int]] = None,
) -> None
```

Add an Accumulator (Clause 12.61) to the server (before starting).

`scale` sets Scale: a `float` is a float scale, sent as a
single-precision REAL that multiplies Present\_Value, and an `int`
an integer scale, the power of ten Present\_Value is multiplied by.
Left out, Scale is the float scale 1.0. `prescale`, a
`(multiplier, modulo_divide)` pair of unsigned32 values, serves the
optional Prescale; left out, the object doesn't serve it and a read
of it is UNKNOWN\_PROPERTY. Both read back as these values (tags
`"scale"` and `"prescale"`). A bool or another type raises
TypeError, an integer outside its type OverflowError, a float that
isn't finite as a REAL or a `prescale` of another length
ValueError; nothing is registered then.

### BACnetServer.add_pulse_converter

```python
def add_pulse_converter(
    self,
    instance: int,
    name: str,
    units: EngineeringUnits | int = 62,
) -> None
```

Add a Pulse Converter (Clause 12.23) to the server (before starting).

Input\_Reference reads as a `tagged` value holding the
context-tagged reference; while unset it reads as Accumulator
4194303's Present\_Value, and writing a reference to instance 4194303
unsets it. A null written to it succeeds and changes nothing.
While the reference names a missing object, or a property that isn't
an Unsigned or INTEGER, Reliability reads CONFIGURATION\_ERROR and
Status\_Flags FAULT; out of service, Reliability is writable for
simulation. The running server counts each increase of the named
property into Count at least once a second, across an Accumulator's
wrap at Max\_Pres\_Value.

### BACnetServer.add_file

```python
def add_file(
    self,
    instance: int,
    name: str,
    file_type: str = "application/octet-stream",
) -> None
```

### BACnetServer.set_file_access_method

```python
def set_file_access_method(self, /, instance: int, access_method: str) -> None
```

Select `"stream"` or `"record"` on a pending built-in File.

This synchronous operation is valid only before `start()`. Select the
access method before loading the corresponding payload; changing modes
does not convert stream data to records or vice versa.

### BACnetServer.set_file_data

```python
def set_file_data(self, /, instance: int, data: bytes) -> None
```

Copy bytes into a pending stream-access built-in File before `start()`.

### BACnetServer.get_file_data

```python
def get_file_data(self, /, instance: int) -> bytes
```

Return a fresh bytes copy from a pending stream File before `start()`.

### BACnetServer.set_file_records

```python
def set_file_records(self, /, instance: int, records: list[bytes]) -> None
```

Copy records into a pending record-access built-in File before `start()`.

### BACnetServer.get_file_records

```python
def get_file_records(self, /, instance: int) -> list[bytes]
```

Return a fresh list and fresh bytes from a pending record File before `start()`.

### BACnetServer.set_max_file_size

```python
def set_max_file_size(self, /, instance: int, max_octets: int) -> int
```

Set and return the effective octet growth cap before `start()`.

The built-in File clamp is authoritative. This does not truncate
preloaded content.

### BACnetServer.set_max_record_count

```python
def set_max_record_count(self, /, instance: int, max_records: int) -> int
```

Set and return the effective record growth cap before `start()`.

The built-in File clamp is authoritative. This does not truncate
preloaded records.

### BACnetServer.add_bip_network_port

```python
def add_bip_network_port(
    self,
    instance: int,
    name: str,
    *,
    ip_address: str = "0.0.0.0",
    udp_port: int = 47808,
    network_number: int = 0,
    apdu_length: int = 1476,
    subnet_mask: str = "0.0.0.0",
    default_gateway: str = "0.0.0.0",
    dns_servers: Optional[list[str]] = None,
) -> None
```

Add a configured, unbound IPV4 (B/IP) Network Port snapshot.

Every configuration row is read-only and nothing binds a socket.
Raises ValueError for an address that isn't IPv4 (`ip_address`,
`subnet_mask`, `default_gateway` or a DNS server);
BacnetProtocolError for an instance outside 1..255, a
`network_number` of 65535, an `apdu_length` under 50 or an empty
`dns_servers`; OverflowError for a number too large for its type;
RuntimeError once the server has started.

### BACnetServer.add_bip6_network_port

```python
def add_bip6_network_port(
    self,
    instance: int,
    name: str,
    *,
    ip_address: str = "::",
    udp_port: int = 47808,
    network_number: int = 0,
    apdu_length: int = 1476,
    prefix_length: int = 64,
    default_gateway: str = "::",
    dns_servers: Optional[list[str]] = None,
    multicast_address: str = "ff05::bac0",
    vmac: Optional[bytes] = None,
) -> None
```

Add a configured, unbound IPV6 (B/IPv6) Network Port snapshot.

The B/IPv6 counterpart of `add_bip_network_port`: every row is
read-only and nothing binds a socket. `vmac` is the 3-octet
MAC\_Address until a registered B/IPv6 server publishes
the VMAC it uses; `multicast_address` is the broadcast group.
Raises ValueError for an address that isn't IPv6 or a `vmac` that
isn't 3 octets; BacnetProtocolError for an instance outside 1..255,
a `network_number` of 65535, an `apdu_length` under 50, an empty
`dns_servers`, a `prefix_length` outside 1..128, a
`multicast_address` that isn't multicast or an IPv4-mapped
`ip_address`; OverflowError for a number too large for its type;
RuntimeError once the server has started.

### BACnetServer.add_sc_network_port

```python
def add_sc_network_port(
    self,
    instance: int,
    name: str,
    *,
    network_number: int = 0,
    apdu_length: int = 1476,
    operational_certificate_file: int | None = None,
    issuer_certificate_files: tuple[int, int] | None = None,
    certificate_signing_request_file: int | None = None,
    hub: ScHub | None = None,
    hub_accept_uris: list[str] | None = None,
) -> None
```

Add the server's BACnet/SC Network Port (#2852).

Only on a BACnet/SC link: the port's VMAC is the link's `vmac`. At
start the port is lent the link's view, so its MAC\_Address is the
VMAC the link connected with, which a hub's duplicate refusal can
change. Network\_Type reads 64, a proprietary value, below protocol
revision 24. From 24 the port also serves its certificate Files and
a signing request, which peers the `port_change_policy` allows
can change and activate, and the server has one such port at most: a
second raises ValueError.
`operational_certificate_file`, `issuer_certificate_files` and
`certificate_signing_request_file` name the File instances the
port's certificate rows point at: one, a pair and one, all four
distinct, each left out keeping its default (4194299, (4194300,
4194301) and 4194302). Raises ValueError on another link
and for a repeated or unaddressable File instance; BacnetProtocolError
for a `network_number` of 65535 or an `apdu_length` under 50;
RuntimeError once the server has started.

`hub`, a running `ScHub` this device hosts, is lent to the port
as its hub function: the port serves the hub's connections
(`ScHubFunctionConnection`) and the requests it refused
(`ScFailedConnectionRequest`), and `hub_accept_uris`, the URIs
nodes reach the hub by (informational; at most 16 printable ASCII
URIs of 256 octets, none with user information). The port gets a
read-only view of the hub's records, never a way to change the hub.
The view keeps that run's records: after the hub stops it serves
them as ended, and a hub started again is not followed. The records
are dated by the server's clock; a hub lent to two servers is dated
by the clock of the server that lent it last. Every
reader of the port learns the address, VMAC and device UUID of
each node the hub accepted and of each peer it refused; a site that
must not show them does not lend the hub. The rows are served at
protocol revision 24; there, a port that lends a hub refuses every
write to its certificate Files, whatever the policy says, since the
hub runs on certificates of its own, the ones the `ScHub` was made
with.
Raises
BacnetStateError (a RuntimeError) for a hub not running, and
ValueError for `hub_accept_uris` without a hub or one the row
can't show. A lend never waits for the hub, so a `status()` call
in flight doesn't hold it up.

### BACnetServer.start

```python
def start(self) -> Awaitable[None]
```

Start the server and begin accepting BACnet requests.

Every registration was checked at its `add_*` call, so the database
takes them all. A refused start keeps them, with the forwarders' save
counters, for the next call: a `registered_network_port` that names no port or
differs from the transport's, an SC hub that refuses the dial, a
Device that cannot be prepared (#2748), and a refusal from the Rust
server's own start, such as a port already in use or start-up
validation (#2752). A cancel gives the registrations back only
before they reach the Rust server: an SC dial waits before that,
while a B/IP, B/IPv6 or MS/TP start hands them over at once, so
cancelling it once it runs drops them. What a cancelled start gives
back returns when its future is dropped, so an immediate retry can
raise "in progress" once. A running
server raises RuntimeError; so do `add_*`, `set_file_*`, Audit
selection and a second `start()` while a start is in progress. A
node's server (`node.server`) raises RuntimeError: its node starts
it.

A start takes the registered objects; after `stop()`, add them
again before the next start. The Audit configuration (recipient,
Reporters and their settings, Audit Log parents, device bindings and
sink) is not taken: it persists across runs and may change between
them, and no call clears it. A restart therefore needs each configured
Reporter and the sink's Audit Log added again; otherwise start()
raises ValueError ("no pending Audit Reporter object with instance N",
"no pending Audit Log object with instance N"). An Audit Log added
again under its instance keeps its parent and forwards to it.

### BACnetServer.stop

```python
def stop(self) -> Awaitable[None]
```

Join admitted work and release the owned transport. A node's
server (`node.server`) raises RuntimeError: the node's `close()`
stops it.

Cancelling the returned Future retains shutdown ownership. Call stop()
again to join it; a cleanup error also retains the owner for retry.
Local mutation is rejected once shutdown starts. Calls already running
return first: a local write waiting for its event notifications (a
Device recipient's I-Am) does so within cov\_retry\_timeout\_ms. Other
calls run beside such a write rather than waiting for it.

A Notification Forwarder, Notification Class or Audit Log write staged
for a request that stop() cut short is dropped, and stop() waits, with
no limit, until every save those objects queued has run, so storage
holds what they serve. While storage holds it up, a warning naming the
objects still saving is logged after 5 s and every 30 s after that.

A log that keeps its records in files lets go of them here, so the
same files can be opened again when stop() returns. When a log's
storage failed and could not be written again by then, the files
may hold less than the log served: stop() still stops everything and
frees the files, then raises BacnetError naming each such log.
Call stop() again, which then returns, to finish the shutdown.

### BACnetServer.local_address

```python
def local_address(self) -> Awaitable[str]
```

Get the retained server instance's last bound address snapshot.

B/IP gives `"ip:port"`. B/IPv6 gives the VMAC peers address the
server by, `"bip6:0x0004D2"` for `device_instance=1234`: an ipv6
server's VMAC is its device instance (Clauses U.1.3, H.7.2), and
startup fails when another node on the link already uses it. MS/TP
gives the station, SC the colon-hex VMAC.

Available during interrupted shutdown; successful stop clears the
instance and subsequent address queries raise RuntimeError.

### BACnetServer.foreign_registration

```python
def foreign_registration(
    self,
) -> Awaitable[Union[ForeignRegistrationStatus, Bip6ForeignRegistrationStatus]]
```

How the foreign-device registration is going (#938), as for
`BACnetClient`. RuntimeError before start and after stop.

### BACnetServer.read_property

```python
def read_property(
    self,
    object_id: ObjectIdentifier,
    property_id: PropertyIdentifier,
    array_index: Optional[int] = None,
) -> Awaitable[PropertyValue]
```

Read a property from a local object through the server's
ReadProperty evaluator, the one network reads use.

The result equals what a network `read_property` of the same
property returns: a Group's Present\_Value is rebuilt from its
members, Device instance 4194303 names this server's Device, and the
Device's COV subscription lists are live. Its Device\_Address\_Binding
is a list with one `"address_binding"` element per device binding
the server holds (each `add_device_binding`, and each device that
answered the server's own Who-Is, while heard from in the last ten
minutes; an I-Am the server did not ask for lists nothing): a mapping of
`device_identifier`, `network_number` (0 on this network) and
`mac_address`. An unknown object or
property raises `BacnetProtocolError` with the network error, and a
Group whose member rows exceed `rpm_max_result_elements` raises
`BacnetAbortError` (reason 9, OUT\_OF\_RESOURCES).

### BACnetServer.write_property_local

```python
def write_property_local(
    self,
    object_id: ObjectIdentifier,
    property_id: PropertyIdentifier,
    value: PropertyValue,
    priority: Optional[int] = None,
    array_index: Optional[int] = None,
    *,
    source_object: Optional[ObjectIdentifier],
) -> Awaitable[None]
```

Write locally with an explicit source: None selects the server Device.

A source object must exist in the database. Tracked commands require a
concrete server Device; corrections retain the original Device owner.
The value is encoded and decoded as a network WriteProperty's would
be, so any value a network write takes works, including whatever
`read_property` returns, and array-index errors match the network's.

### BACnetServer.lighting_color

```python
def lighting_color(
    self,
    object_id: ObjectIdentifier,
) -> Awaitable[Optional[tuple[ObjectIdentifier, tuple[float, float] | int]]]
```

The colour the lighting output `object_id` shows now: the
Tracking\_Value of the colour object its Color\_Reference names, or its
Override\_Color\_Reference while Color\_Override is TRUE, so a colour
fade shows as it runs.

Returns `(source, colour)`, the colour object's identifier and an
`(x, y)` pair for a Color object or an `int` in kelvin for a
Color Temperature object, or `None` when the output has no
Color\_Reference, the reference in use names no object (instance
4194303), the server holds no colour object by that identifier, or
that object reads In\_Progress NOT\_CONTROLLED (nothing has driven it).
Raises RuntimeError before `start()`.

### BACnetServer.set_present_value_local

```python
def set_present_value_local(
    self,
    object_id: ObjectIdentifier,
    value: PropertyValue,
) -> Awaitable[None]
```

Update Present\_Value through the narrow, non-generic application Input authority.

Accepted values are a finite REAL for Analog Input and for a Loop's
control output, logical Enumerated 0/1 (INACTIVE/ACTIVE) for Binary Input,
and Unsigned 1..=Number\_Of\_States for Multi-state Input. A noncommandable
Analog, Binary or Multi-state Value takes the same datatype as its Input
counterpart; a commandable one raises OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED
(use `write_property_local` with a priority). Binary values are
BACnet logical values after Polarity, not raw hardware/interface levels
(a raw Binary Input state goes through `set_physical_input_local`).
While Out\_Of\_Service is set, Present\_Value stays as it is to preserve
network simulation ownership: an Input keeps the update, and its
Present\_Value becomes the latest one on the return to service; a
Value or Loop raises WRITE\_ACCESS\_DENIED. A Life Safety Point or Zone
takes an Enumerated BACnetLifeSafetyState (standard, or 256..=65535)
whether or not Out\_Of\_Service is set, since clients never write its
Present\_Value; Tracking\_Value, Silenced and Operation\_Expected stay as
they are. Other object types are not writable through this method.

### BACnetServer.set_reliability_local

```python
def set_reliability_local(
    self,
    object_id: ObjectIdentifier,
    reliability: Reliability,
) -> Awaitable[None]
```

Set the Reliability the application works out for an object, such as
NO\_SENSOR when its hardware reports a missing sensor.

The built-in Inputs, Outputs and Values, the Integer Value, Loop,
Schedule, Life Safety Point and Zone, Access Zone, Credential Data Input
and Accumulator take it. Status\_Flags' FAULT follows the change, and a
COV subscriber is notified of it. The value stays until the application
sets another: the object's own evaluation doesn't clear it. Like the
other `*_local` inputs it is not audited.

An object with Out\_Of\_Service set, whose Reliability a client may be
simulating, raises WRITE\_ACCESS\_DENIED, and so does one whose
Reliability\_Evaluation\_Inhibit is TRUE. A value outside
BACnetReliability (11, 26 to 63, or past 65535) raises
VALUE\_OUT\_OF\_RANGE. An unknown object raises UNKNOWN\_OBJECT and one that
takes no Reliability OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED. Raises
RuntimeError before `start()`.

### BACnetServer.set_physical_input_local

```python
def set_physical_input_local(
    self,
    object_id: ObjectIdentifier,
    on: bool,
) -> Awaitable[None]
```

Report the state the application read from a Binary Input's
physical input, `True` for ON.

In service Present\_Value becomes that state through Polarity: ACTIVE
for ON under NORMAL (0), INACTIVE for ON under REVERSE (1). A logical
value goes through `set_present_value_local` instead. This route is
taken while Out\_Of\_Service is set too: Present\_Value then keeps a
client's simulated value, and the return to service derives it from
the latest input. Event and COV processing see the logical
Present\_Value. An unknown object raises UNKNOWN\_OBJECT and any object
other than a Binary Input OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED.
Raises RuntimeError before `start()`.

### BACnetServer.set_polarity_local

```python
def set_polarity_local(
    self,
    object_id: ObjectIdentifier,
    polarity: Polarity | int,
) -> Awaitable[None]
```

Set the Polarity of a Binary Input or Binary Output: a `Polarity`
or its number, NORMAL (0) or REVERSE (1). Clients can't write it.

In service a Binary Input derives Present\_Value again from the
physical input it last took, and a Binary Output drives its physical
output from its unchanged Present\_Value with the new Polarity; out of
service neither changes until the return to service. Any other int,
negative included, raises VALUE\_OUT\_OF\_RANGE before anything is
awaited, an unknown object UNKNOWN\_OBJECT and any other object
OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED. Raises RuntimeError before
`start()`.

### BACnetServer.physical_output_local

```python
def physical_output_local(self, object_id: ObjectIdentifier) -> Awaitable[bool]
```

The state to drive a Binary Output's physical output to, `True`
for ON.

In service it is the commanded Present\_Value through Polarity: ON for
ACTIVE under NORMAL, OFF for ACTIVE under REVERSE. While
Out\_Of\_Service is set it stays at the state it had when
Out\_Of\_Service was set, though commands keep moving Present\_Value. An
unknown object raises UNKNOWN\_OBJECT and any object other than a
Binary Output OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED. Raises
RuntimeError before `start()`.

### BACnetServer.report_access_event_local

```python
def report_access_event_local(
    self,
    object_id: ObjectIdentifier,
    event: int,
    tag: int,
    *,
    time: Optional[BACnetTimeStamp] = None,
    credential: Optional[ObjectIdentifier | tuple[ObjectIdentifier, ObjectIdentifier]] = None,
    authentication_factor: Optional[tuple[int, int, bytes]] = None,
) -> Awaitable[None]
```

Report an access event at an Access Point the server holds.

Access\_Event (`event`, a BACnetAccessEvent number),
Access\_Event\_Tag (`tag`, the access transaction), Access\_Event\_Time
(`time`, the Device clock's when omitted), Access\_Event\_Credential
(`credential`, the no-credential reference when omitted) and
Access\_Event\_Authentication\_Factor (`authentication_factor` as
`(format_type, format_class, value)`, the UNDEFINED factor when
omitted) change together. A credential that isn't an Access
Credential, a factor format outside the closed production, or an
event that is neither a named BACnetAccessEvent nor a proprietary one
from 512 to 65535, raises VALUE\_OUT\_OF\_RANGE. While the point is out
of service, or its Reliability isn't NO\_FAULT\_DETECTED, the event is
refused with WRITE\_ACCESS\_DENIED and nothing changes. An unknown
object raises UNKNOWN\_OBJECT and any object other than an Access
Point OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED. A new time sends the
point's COV report, and a time the point stamps itself always moves,
so events of one transaction each send one.

### BACnetServer.report_credential_read_local

```python
def report_credential_read_local(
    self,
    object_id: ObjectIdentifier,
    factor: tuple[int, int, bytes],
    *,
    update_time: Optional[BACnetTimeStamp] = None,
) -> Awaitable[None]
```

Report a factor a Credential Data Input's reader has read.

Present\_Value takes `factor`, `(format_type, format_class, value)`, and Update\_Time `update_time`, the Device clock's when
omitted, together. The factor must name one of the reader's
`supported_formats` with its class, or be the UNDEFINED (0) or
ERROR (1) factor with class 0, else VALUE\_OUT\_OF\_RANGE. While the
reader is out of service the read is kept aside, in place of the
reader's earlier one: a client's simulated values stay served, no
COV report goes out, and the return to service serves the latest
read. An unknown object raises UNKNOWN\_OBJECT and any object other
than a Credential Data Input OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED. A
new Update\_Time sends the reader's COV report.

### BACnetServer.report_door_state_local

```python
def report_door_state_local(
    self,
    object_id: ObjectIdentifier,
    *,
    door_status: Optional[int] = None,
    lock_status: Optional[int] = None,
    door_alarm_state: Optional[int] = None,
) -> Awaitable[None]
```

Report an Access Door's hardware state.

Whichever of Door\_Status, Lock\_Status and Door\_Alarm\_State is given,
as BACnetDoorStatus, BACnetLockStatus and BACnetDoorAlarmState
numbers, changes together; the others keep their values. A number
outside its production, or an alarm state the door's Alarm\_Values,
Fault\_Values and Masked\_Alarm\_Values don't admit, raises
VALUE\_OUT\_OF\_RANGE and nothing changes. While the door is out of
service the values are kept aside, in place of the device's earlier
ones: a client's simulated values stay served, no COV report or event
follows, and the return to service serves the latest values
reported. An unknown object raises UNKNOWN\_OBJECT and any object
other than an Access Door OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED. In
service a new Door\_Alarm\_State sends the door's COV report, and the
door's event algorithm sees it at once.

### BACnetServer.set_tracking_value_local

```python
def set_tracking_value_local(
    self,
    object_id: ObjectIdentifier,
    value: PropertyValue,
) -> Awaitable[None]
```

Set a Life Safety Point's or Zone's Tracking\_Value, the live state the application derived.

The value is an Enumerated BACnetLifeSafetyState, standard or from
256..=65535: another number raises VALUE\_OUT\_OF\_RANGE and another
datatype INVALID\_DATA\_TYPE. An unknown object raises UNKNOWN\_OBJECT and
any object other than a Life Safety Point or Zone
OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED. Present\_Value, Silenced and
Operation\_Expected stay as they are, so an application that latches
Present\_Value until reset keeps reporting the live state here. While
Out\_Of\_Service is set the value is held for the return to service and
a client's simulated Tracking\_Value stays in place. In service a
SubscribeCOVProperty on Tracking\_Value is notified of the change; a
SubscribeCOV report doesn't carry it.

### BACnetServer.set_program_state_local

```python
def set_program_state_local(
    self,
    object_id: ObjectIdentifier,
    value: PropertyValue,
) -> Awaitable[None]
```

Report a Program's Program\_State, the state of the process the application runs.

Program\_State is read-only on the network, and `write_property_local`
refuses it with WRITE\_ACCESS\_DENIED too, so this is the application's
route; a client asks for a change through Program\_Change. The value
is an Enumerated BACnetProgramState from 0 (IDLE) to 5 (UNLOADING): a
larger number raises VALUE\_OUT\_OF\_RANGE and another datatype
INVALID\_DATA\_TYPE. An unknown object raises UNKNOWN\_OBJECT and any
object other than a Program OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED.

### BACnetServer.set_load_control_shed_levels_local

```python
def set_load_control_shed_levels_local(
    self,
    object_id: ObjectIdentifier,
    shed_levels: Sequence[tuple[int, str]],
) -> Awaitable[None]
```

Replace a running Load Control's Shed\_Levels and Shed\_Level\_Descriptions (#2497).

`shed_levels` is the `add_load_control` shape, `(level, description)` pairs in order of increasing shed, and may be a
different number from before. A level of 0 raises
BacnetProtocolError with VALUE\_OUT\_OF\_RANGE and changes nothing; an
unknown object raises UNKNOWN\_OBJECT and any object other than a
Load Control OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED. A request under
way is put to `shed` again, and stays in its state unless the
answer moves it; what that moves is reported through COV and saved
with the request. Storage keeps only the elements a client wrote
(#2502), not these levels: give them as `add_load_control`
keywords at every start, so a restored request is put to `shed`
with them. These replace the written elements, which win over the
keywords' levels until then, and storage drops those in a save
nobody waits for. If that save fails, the file holds the older state,
written elements included, until a retry succeeds, and a restart
before then serves them: the running server's next look tries again,
and later tries back off to once every 64 s. Not audited, like
`set_reliability_local`.

### BACnetServer.set_load_control_full_duty_baseline_local

```python
def set_load_control_full_duty_baseline_local(
    self,
    object_id: ObjectIdentifier,
    kilowatts: Optional[float],
) -> Awaitable[None]
```

Set a running Load Control's Full\_Duty\_Baseline in kilowatts, or clear it with None (#2497).

A negative or non-finite value raises VALUE\_OUT\_OF\_RANGE; the other
errors are those of `set_load_control_shed_levels_local`. A request
under way is put to `shed` again with the new
`ShedRequest.full_duty_baseline`. Not audited.

### BACnetServer.set_load_control_state_description_local

```python
def set_load_control_state_description_local(
    self,
    object_id: ObjectIdentifier,
    text: Optional[str],
) -> Awaitable[None]
```

Set a running Load Control's State\_Description, or clear it with None (#2497).

The errors are those of `set_load_control_shed_levels_local`. A
SubscribeCOVProperty on State\_Description hears of the change; the
request is not looked at again. Clearing it sends a subscriber
nothing, and the call is not audited.

### BACnetServer.report_device_reset_local

```python
def report_device_reset_local(self) -> Awaitable[None]
```

Record a reset the application makes for its own reasons: a
DEVICE\_RESET Audit record from this device, with no invoke ID
(#1564). A peer's accepted restart is recorded already. RuntimeError
when the server is not running. On a node's server (#2617) the
record goes through the node's `source_audit_reporter`, as its
peers' resets do, and nothing is recorded without one.

### BACnetServer.purge_audit_log

```python
def purge_audit_log(self, object_id: ObjectIdentifier) -> Awaitable[None]
```

Purge an Audit Log: clear its records and append a BUFFER\_PURGED status record.

No peer can purge an Audit Log, since its Record\_Count is read-only,
so this is the application's route. The record is appended whether or
not logging is enabled, and also carries LOG\_DISABLED while logging is
off; Total\_Record\_Count keeps counting. The purge reaches storage
before the log serves it. An unknown object
raises UNKNOWN\_OBJECT, any object other than an Audit Log
OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED, and a missing clock or a failed
commit DEVICE / OPERATIONAL\_PROBLEM, leaving the log as it was. A
server that is not running raises RuntimeError.

### BACnetServer.set_controlled_variable_value_local

```python
def set_controlled_variable_value_local(
    self,
    object_id: ObjectIdentifier,
    value: PropertyValue,
) -> Awaitable[None]
```

Feed a Loop's measured Controlled\_Variable\_Value while the application runs its algorithm.

The value must be a finite REAL: another datatype raises
INVALID\_DATA\_TYPE and NaN or an infinity VALUE\_OUT\_OF\_RANGE. An unknown
object raises UNKNOWN\_OBJECT and any object other than a Loop
OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED. Unlike Present\_Value, the update
is accepted while Out\_Of\_Service is set. A SubscribeCOVProperty on the
property is notified of the change; a SubscribeCOV on the Loop is not,
and its next notification carries the new value. The property stays
read-only over the network.

### BACnetServer.add_averaging_sample_local

```python
def add_averaging_sample_local(
    self,
    object_id: ObjectIdentifier,
    value: PropertyValue | None,
) -> Awaitable[None]
```

Record one sample for an Averaging object, taken by the application.

The server samples an object holding an Object\_Property\_Reference
itself, every Window\_Interval / Window\_Samples seconds. For an object
without one (its reference reads as the unset form, instance
4194303), the application samples about that often and passes each
result here; on one the server samples, a call is one more attempt and
doesn't move the server's schedule. The value is a BOOLEAN (FALSE and
TRUE count as 0 and 1), Signed, Unsigned, Enumerated or finite REAL;
`None` records an attempt that produced no value, which counts
toward Attempted\_Samples but not Valid\_Samples. Another datatype,
Double included, raises INVALID\_DATA\_TYPE and NaN or an infinity
VALUE\_OUT\_OF\_RANGE, and a refused sample isn't counted. An unknown
object raises UNKNOWN\_OBJECT and any object other than an Averaging
object OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED. Each call fills the next
slot of the Window\_Samples window, dropping the oldest once it is
full, and Minimum\_Value, Maximum\_Value, Average\_Value and the sample
counts change together; with no valid sample in the window they read
positive infinity, negative infinity and NaN. A SubscribeCOVProperty
on one of them is notified when it changes (by the subscription's COV
increment, if it gave one); SubscribeCOV on an Averaging object is
refused.

### BACnetServer.add_pulses_local

```python
def add_pulses_local(self, object_id: ObjectIdentifier, pulses: int) -> Awaitable[None]
```

Feed an Accumulator the input pulses its meter produced since the
last call, counted by the application.

In service the pulses step Present\_Value, through Prescale's ratio
when the object has one, rolling over modulo Max\_Pres\_Value + 1. They
also count toward Pulse\_Rate: once Limit\_Monitoring\_Interval is set
(`write_property_local` or a client's write), the server closes a
window at the end of each interval and Pulse\_Rate becomes that
window's count, which a SubscribeCOVProperty on it is notified of.
While Out\_Of\_Service is set Present\_Value holds and Pulse\_Rate keeps
a client's value: the pulses still fill the rate window, but
Present\_Value drops them rather than catching up later. Present\_Value
takes a write only then, an Unsigned up to Max\_Pres\_Value, and once
back in service the pulses count on from the written value.
Reliability takes a write only then too, to simulate a fault: one
that isn't an Enumerated raises INVALID\_DATA\_TYPE, and the return to
service puts back the Reliability held before.
`pulses` is an unsigned 64-bit count; a negative or larger int
raises OverflowError. An unknown object raises
UNKNOWN\_OBJECT and any object other than an Accumulator
OPTIONAL\_FUNCTIONALITY\_NOT\_SUPPORTED.

### BACnetServer.set_clock_zone

```python
def set_clock_zone(
    self,
    utc_offset_minutes: int,
    daylight_savings: bool,
) -> Awaitable[None]
```

Change the Device clock's zone while the server runs.

`utc_offset_minutes` becomes the Device's UTC\_Offset: minutes west
of UTC, east negative, a multiple of 15 within -1440..=1440.
`daylight_savings` becomes its Daylight\_Savings\_Status, which puts
local time an hour ahead. A server starts in the zone its
constructor's keywords of the same names give, and the change lasts
until `stop()`.

The clock keeps its UTC instant, and one a TimeSynchronization set
stays set, so Local\_Date and Local\_Time move by the difference
between the zones. Schedules, calendars, Notification Class
recipient windows and new timestamps follow at their next look at
the clock; timestamps already recorded stay. A request sees the old
pair or the new, never one of each. Both properties stay read-only
to a peer unless the constructor's `clock_zone_writable` is True;
a peer's write then moves the clock the same way. With
`device_storage_path` too, this change, newer, drops a half a peer
wrote from the file first; a save that fails raises and changes
nothing.

An offset outside that range or off the 15-minute grid raises
ValueError when called, and an int past 16 bits OverflowError;
nothing changes. The awaitable raises RuntimeError before start and
after stop, and ValueError if the local date would leave 1900..=2154.

### BACnetServer.comm_state

```python
def comm_state(self) -> Awaitable[EnableDisable]
```

Get the DeviceCommunicationControl state.

Returns `EnableDisable.ENABLE` or `EnableDisable.DISABLE_INITIATION`;
the server refuses the deprecated `DISABLE`, so it never reports it.
ENABLE is 0 and so false: compare with the members.
Raises RuntimeError before start and after stop.

### BACnetServer.cov_counters

```python
def cov_counters(self) -> Awaitable[CovCounters]
```

Sample COV subscription and notification telemetry; zero at each start.

Every field of the Rust CovCounters under the same name.
subscriptions\_active is a gauge; the rest are running totals.
timed\_changes\_dropped counts timestamped COV-multiple changes lost for
good, in whole or in part, the running signal for a subscriber whose
maximum APDU can't hold one timestamped value.
untimed\_references\_oversized counts each report that left out an
untimestamped reference too large for one notification. Raises
RuntimeError before start and after stop.

### BACnetServer.event_notification_counters

```python
def event_notification_counters(self) -> Awaitable[EventNotificationCounters]
```

Sample the totals of event notifications the server did not deliver.

Every field of the Rust EventNotificationCounters under the same name,
zero at each start. The recipient-list fields count transitions whose
Notification Class lookup failed closed: the class is missing, its
Recipient\_List can't be read or decoded, or it serves more than 32
destinations. An empty or fully filtered list, DCC and Event\_Enable are
not counted. The next three count matched destinations skipped while
their route was resolved: a Device recipient with no current binding,
a recipient that can't be routed as configured, and a confirmed
recipient at a group address (a broadcast or a multicast one). The
confirmed fields count
notifications to one recipient that found no free invoke ID, were
answered with an Error, Reject or Abort, or drew no acknowledgment
after the last retry. unconfirmed\_send\_failed counts unconfirmed
notifications the transport refused to send, once per destination.
apdu\_too\_large counts notifications not sent to one destination
because they exceed the local APDU size, received\_not\_forwarded
counts received event notifications no Notification Forwarder took,
and forwarding\_cap\_dropped counts destinations dropped because one
notification already had 64 across the forwarders. Each destination's
notifications wait in a lane of their own to go out in order:
lane\_full counts notifications dropped because their destination
already had 64 waiting, lanes\_entries\_full those dropped with 1,024
waiting in all, and lanes\_full those dropped with 256 destinations
waiting. cov\_wait\_expired counts changes whose COV notifications went
out before their event notifications had, past the APDU timeout.
Fields are sampled independently. Raises
RuntimeError before start and after stop.

### BACnetServer.forwarder_save_counters

```python
def forwarder_save_counters(self) -> Awaitable[dict[int, ForwarderSaveCounters]]
```

Sample each Notification Forwarder's save counters, keyed by instance.

The totals belong to the objects: they count from registration, and
a forwarder without `storage_path` stays at zero. Raises
RuntimeError before start and after stop.

### BACnetServer.dcc_outcome_counters

```python
def dcc_outcome_counters(self) -> Awaitable[DccOutcomeCounters]
```

Sample completed admitted DCC handlers; zero on each new server lifetime.

Accepted means state/timer commit, not response delivery. Independent
samples are not an atomic aggregate. Excludes incomplete cancellation,
duplicates, pre-handler rejection and timer expiry. No trace bridge or
subscriber installation. `throttled_total` counts the requests
`password_throttle` refused without comparing the password (#2915).
Raises RuntimeError before start/after stop.

### BACnetServer.reinit_outcome_counters

```python
def reinit_outcome_counters(self) -> Awaitable[ReinitOutcomeCounters]
```

Sample ReinitializeDevice password refusals; zero on each new server lifetime (#2915).

`password_failure_total` counts wrong or missing passwords,
`throttled_total` the requests `password_throttle` refused without
comparing the password. A request that fails to decode is not
counted. Independent samples are not an atomic aggregate. Raises
RuntimeError before start/after stop.

### BACnetServer.device_binding_conflicts

```python
def device_binding_conflicts(self) -> Awaitable[int]
```

Count the server's Who-Is for a device that two or more stations answered.

None of them was bound (#2825), and each is logged with the device
and the stations: a first contact's Who-Is, a lapsed binding's, or
the broadcast of a binding check's second read, when a station other
than the one claiming the device answered it. The device is asked
again later; a configured `add_device_binding` settles it. Zero at
each start. Raises RuntimeError before start and after stop.

### BACnetServer.sc_port_activation

```python
def sc_port_activation(self) -> Awaitable[ScPortActivationStatus]
```

Whether changes to the server's BACnet/SC Network Port go into
effect, and when they don't, why (#2852); and how many saves that
were to put storage back after a refused activation failed
(`storage_rollback_failures`). Read it after `start()`: a server
whose certificate storage refuses a save starts all the same, with
the port read-only. RuntimeError before start and after stop.

### BACnetServer.stage_sc_certificate

```python
def stage_sc_certificate(
    self,
    port: int,
    slot: Literal["operational", "issuer-1", "issuer-2"],
    pem: bytes | str,
) -> Awaitable[None]
```

Stage `pem` in `slot` of the server's own BACnet/SC port
`port`, an instance (#2852). It replaces what the slot's File
holds, as File\_Size 0 and then the certificate would, and waits,
Changes\_Pending reading TRUE, until `activate_sc_port` or a peer's
ReinitializeDevice puts it in force. `pem` is one PEM certificate;
an empty one empties the slot. No `port_change_policy` is
asked: the application owns the device. The change is logged and
audited as from the local device. A node's server
(`BACnetNode.server`) has the same calls.

A wrong type raises TypeError and a slot name ValueError, when the
call is made. On await: ValueError for an instance with no BACnet/SC
port; `BacnetScPortRefusedError` when the port takes no change
(`reason`: `"activation_off"`, `"takes_no_changes"` or
`"hub_lent"`); `BacnetProtocolError` for octets the TLS library
doesn't read as one certificate (SECURITY / CERTIFICATE\_MALFORMED)
or too long for the File (OBJECT / FILE\_FULL); `BacnetStateError`
before start, while the server stops and after.

### BACnetServer.stage_sc_direct_connect

```python
def stage_sc_direct_connect(
    self,
    port: int,
    *,
    initiate: Optional[bool] = None,
    accept: Optional[bool] = None,
) -> Awaitable[None]
```

Stage one of the BACnet/SC port `port`'s direct-connect
settings (#2852): `initiate` (SC\_Direct\_Connect\_Initiate\_Enable)
or `accept` (SC\_Direct\_Connect\_Accept\_Enable), one per call. It
waits as a staged certificate does. Neither or both raise ValueError
when the call is made; a setting the link was not built for raises
`BacnetProtocolError` (PROPERTY / WRITE\_ACCESS\_DENIED) on await,
and the rest as `stage_sc_certificate`.

### BACnetServer.validate_sc_port

```python
def validate_sc_port(self, port: int) -> Awaitable[ScPortVerdict]
```

Have the BACnet/SC port `port`'s link judge what waits, changing
nothing, as a peer's VALIDATE\_CHANGES does, and return its verdict,
which the port's Command\_Validation\_Result then reads (#2852). A
write that lands after the copy the link judged makes it OBJECT /
BUSY. On await, the refusals of `stage_sc_certificate`.

### BACnetServer.activate_sc_port

```python
def activate_sc_port(self, port: int) -> Awaitable[None]
```

Put what waits on the BACnet/SC port `port` in force, as a
peer's ReinitializeDevice ACTIVATE\_CHANGES would, without its
password, policy and `on_reinitialize` (#2852): the link prepares
what waits, storage keeps it, and the link then connects again
under it. A refusal leaves the changes waiting and the connections
as they were, and saves storage back to what runs. When that save
fails, storage keeps the refused set, which the next start would
run: it is logged at warning and counted in `sc_port_activation()`'s
`storage_rollback_failures`.

On await: `BacnetScPortRefusedError` with `reason`
`"nothing_waits"` when nothing waits on the port;
`BacnetProtocolError` for a set the link refuses (PROPERTY /
INVALID\_CONFIGURATION\_DATA), a change that moved on since it was
prepared, or storage's failure; and the other refusals of
`stage_sc_certificate`.

### BACnetServer.sc_npdu_drop_counts

```python
def sc_npdu_drop_counts(self) -> Awaitable[ScNpduDropCounts]
```

Copy SC ingress counters; requires a started SC owner.

Available while disconnected. Each call returns an independent dictionary;
a new transport starts fresh counters. No network I/O is performed.

### BACnetServer.sc_peer_info

```python
def sc_peer_info(self) -> Awaitable[ScPeerInfo | None]
```

Observe the accepted active SC Hub without I/O, as
`BACnetClient.sc_peer_info()` does (#2889); None while disconnected.
RuntimeError for non-SC or stopped servers. Historical results own
data only. Observation time is not certificate validation time.

### BACnetServer.request_admission_counters

```python
def request_admission_counters(self) -> Awaitable[RequestAdmissionCounters]
```

Sample counters; RuntimeError before start and after stop.

Admitted totals count registered work, not successful response sends.

## ScHub

BACnet/SC Hub for relaying messages between SC nodes.

Usage:

```python
hub = ScHub("0.0.0.0:47809", "cert.pem", "key.pem", b"\x02\x00\x00\x00\x00\x01",
            ca_cert="ca.pem", device_uuid=provisioned_hub_uuid)
await hub.start()
print(await hub.url())
print(await hub.status())
print(await hub.shutdown_gracefully())  # "graceful" or "forced"
```

The hub also works as an async context manager (starts on entry,
forcefully stops on exit):

```python
async with ScHub(..., device_uuid=provisioned_hub_uuid) as hub:
    ...
```

`ca_cert` must name trusted issuer CA PEM certificates for mutual TLS.
Omitted, None, or empty values raise ValueError at construction. The None
default retains the existing positional layout only; there is no insecure
mode. Invalid/unreadable credentials, or a file over 1 MiB, raise BacnetError
from start(), before binding. Connections require TLS 1.3 and a valid trusted client certificate.

`device_uuid` is required, keyword-only and copied from bytes/bytearray into
owned storage. Missing/None, wrong length or all-zero UUID raises ValueError
before file I/O. The caller provisions this hosting device identity before
deployment and durably reuses the same bytes for its entire lifetime, including
stop/start and fresh objects. No generation/storage or UUID-bit validation is
provided. The hosting port's `vmac` must be six bytes (RuntimeError for wrong
length), neither all zero nor all ff (ValueError). CA presence remains first,
then VMAC validation, then UUID. No certificate-to-identity binding is implied.

Admission and timeout policy is constructor-validated, before bind:
`max_clients`/`max_handshakes`/`max_handshakes_per_source` caps
(zero/overflowing raise ValueError, negative values raise OverflowError);
`max_handshakes_per_source` (default 8) caps unregistered connections
from one source address, checked first at accept but only while the hub
holds at least half of `max_handshakes` of them, so a burst from one
site reaches a quiet hub (#2914). A source is an IPv4 address, the /64
of an off-link IPv6 address, or the whole address of a link-local peer
or one in the hub's own /64; `admission_policy` is the static
string `"allow_all"` (default), `"deny_all"` or
`"deny_uuid_replacement"` (unknown strings raise
ValueError, non-strings including callables raise TypeError — no Python
callback can run under the native registry lock). Replacement refusal is a
local security policy before protocol acceptance: it preserves an incumbent
when the same claimed UUID requests its current or another VMAC. Default
mode retains Annex AB replacement; a different-UUID VMAC collision keeps its
standard NAK. UUID equality is not certificate identity proof. Graceful per-peer ack /
close / overall millisecond bounds and handshake TLS / WebSocket-upgrade /
Connect-Request millisecond bounds (out-of-range values raise ValueError).
Optional Hub probes use `probe_scan_interval_ms` / `probe_idle_age_ms` /
`probe_ack_age_ms` / `probe_send_budget_ms` (defaults 30000/60000/5000/5000).
Strictly exceeded ages are checked at scans; ACK age starts at reservation,
not completed send, and is not a hard closure deadline. Delayed ticks are
skipped. Only matching valid ACKs refresh activity. Node keepalive is separate.
A connector need not answer probes (#2141): an unanswered probe retires it
only after `probe_liveness_bound_ms` (default 360000, at most 86400000)
passes with nothing received from it since the probe, and is not repeated
until it sends something. Its own Heartbeat-Request keeps it registered; a
dead connector lingers that much longer.
`relay_send_budget_ms` bounds each NPDU/opaque unicast, concurrent broadcast
recipient and forwarded BVLC-Result acquisition+send attempt (default 5000),
without timeout-driven retirement, retry or fabricated Result. Probe, control,
cleanup and graceful shutdown stay separate. Unicast counters keep their scope.
These values must be positive whole milliseconds \<=2\*\*63-1 and fit the native
monotonic clock. Broadcast sender/global burst/per-second settings use native
token buckets: bounds 1..=(2\*\*64-1)//1\_000\_000\_000, silent drops, existing counters.
The sender budget is per client certificate (#2900): reconnects and parallel
connections under one certificate share it, and so do clients that share one.
All are constructor-validated before I/O. Negative/over-u64 integers raise
OverflowError, nonintegers TypeError, other invalid bounds ValueError.
`certificate_bindings=None` retains CA-valid admission. A nonempty group
sequence enables mapped-only UUID/VMAC reservations, including offline nodes;
existing admission\_policy can further deny. Shared native validation rejects
overlapping ownership and local Hub VMAC conflicts before PEM I/O/bind.
Inputs are copied; status/repr/errors do not expose certificate contents.
This is installation policy, not end-to-end relayed authentication.
`key_exchange` (#2871) is the TLS key-exchange policy of every accepted
connection, an `ScKeyExchangePolicy` name (ValueError otherwise);
`status()` reports it with the sessions by kind and `sessions()`
lists what each client negotiated.
`authentication` (#2872) is the TLS authentication policy of every
accepted connection, an `ScAuthenticationPolicy` name (ValueError
otherwise). `"ml-dsa-required"` needs
`key_exchange="hybrid-required"` (ValueError otherwise) and ML-DSA-65
or ML-DSA-87 files for `ca_cert`, `cert` and `key`, checked at
`start()`; a client of another kind is refused and counted in
`status()["outcomes"]["authentication_refusals"]`.
`peer_chain_limit` (#2891, default 4, 1 to 16, ValueError outside
that) is how many certificates a client may present, its own included:
a longer chain is refused before any of it is checked and counted in
`status()["outcomes"]["peer_chain_refusals"]`. It counts
certificates, not bytes.
`control_rate_limit` (#2034, default None: the BACnet/SC transports'
256 then 32 a second) is `(burst, per_second)`, the network-layer
messages each client certificate may have relayed back to back and then
each second. The burst must be 1 to 4096 and the rate at least 1
(ValueError otherwise; negative values raise OverflowError). A message
over its certificate's budget is dropped before relay, unicast or
broadcast, spends no broadcast budget, and counts in
`status()["outcomes"]["control_rate_drops"]`. APDUs are never
charged. Reconnects and parallel connections under one certificate
share its budget, and so do clients that share a certificate.
`stop()` is forceful and idempotent; `shutdown_gracefully()` runs the
Disconnect/Ack/close exchange and consumes the hub; dropping the hub
without awaiting close only seals admission and cannot guarantee cleanup.

### ScHub()

```python
ScHub(
    listen: str,
    cert: str,
    key: str,
    vmac: bytes,
    ca_cert: Optional[str] = None,
    *,
    device_uuid: Optional[Union[bytes, bytearray]] = None,
    max_clients: int = 256,
    max_handshakes: int = 256,
    max_handshakes_per_source: int = 8,
    admission_policy: Literal["allow_all", "deny_all", "deny_uuid_replacement"] = "allow_all",
    graceful_disconnect_ack_ms: int = 5000,
    graceful_ws_close_ms: int = 5000,
    graceful_overall_ms: int = 15000,
    handshake_tls_ms: int = 10000,
    handshake_websocket_upgrade_ms: int = 10000,
    handshake_connect_request_ms: int = 10000,
    probe_scan_interval_ms: int = 30000,
    probe_idle_age_ms: int = 60000,
    probe_ack_age_ms: int = 5000,
    probe_send_budget_ms: int = 5000,
    probe_liveness_bound_ms: int = 360000,
    broadcast_sender_burst: int = 1024,
    broadcast_sender_per_second: int = 128,
    broadcast_global_burst: int = 4096,
    broadcast_global_per_second: int = 512,
    control_rate_limit: tuple[int, int] | None = None,
    relay_send_budget_ms: int = 5000,
    certificate_bindings: Sequence[ScHubCertificateBinding] | None = None,
    key_exchange: ScKeyExchangePolicy = "prefer-hybrid",
    peer_chain_limit: int = 4,
    authentication: ScAuthenticationPolicy = "any-supported",
)
```

### ScHub.start

```python
def start(self) -> Awaitable[None]
```

Start the SC hub.

### ScHub.stop

```python
def stop(self) -> Awaitable[None]
```

Stop the SC hub (forceful, idempotent).

### ScHub.shutdown_gracefully

```python
def shutdown_gracefully(self) -> Awaitable[Literal["graceful", "forced"]]
```

Graceful shutdown; consumes the hub (RuntimeError if not started).

### ScHub.status

```python
def status(self) -> Awaitable[ScHubStatus]
```

Bounded redacted snapshot (RuntimeError before start/after stop).

### ScHub.sessions

```python
def sessions(self) -> Awaitable[list[ScHubSession]]
```

What each registered client's TLS handshake negotiated (#2871),
ordered by VMAC: one entry per client, so at most `max_clients`.
RuntimeError before start and after stop.

### ScHub.__aenter__

```python
def __aenter__(self) -> Awaitable[ScHub]
```

### ScHub.__aexit__

```python
def __aexit__(
    self,
    _exc_type: Any = None,
    _exc_val: Any = None,
    _exc_tb: Any = None,
) -> Awaitable[None]
```

### ScHub.address

```python
def address(self) -> Awaitable[Optional[str]]
```

Get the address the hub is listening on (None before start).

### ScHub.url

```python
def url(self) -> Awaitable[Optional[str]]
```

Get the WebSocket URL of the hub (None before start).

## ReinitializeRequest

A ReinitializeDevice request handed to `on_reinitialize` and
`after_reinitialize` (#1566). The addresses are what the request
claims, not an authenticated identity. Not copyable or picklable.

Properties:

- `state: ReinitializedState`: The requested state.
- `source_mac: bytes`: The immediate link source: the requester, or the last router.
- `source_network: Optional[int]`: The originating network of a routed request, else None.
- `source_address: Optional[bytes]`: The originating MAC of a routed request, else None.
- `invoke_id: int`

## ShedRequest

A Load Control shed request handed to the `shed` callable of
`BACnetServer.add_load_control` (#2479). Not copyable or picklable.

Properties:

- `requested: ShedLevel`: Requested\_Shed\_Level.
- `shed_level: Optional[int]`: For a level request, the index in `shed_levels` of the level whose action it selects: the one requested, or the nearest below. None for a percent or an amount, or with no level at or below it.
- `start_time: tuple[BACnetDate, BACnetTime]`: Start\_Time.
- `shed_duration: int`: Shed\_Duration, in minutes.
- `duty_window: int`: Duty\_Window, in minutes.
- `full_duty_baseline: Optional[float]`: Full\_Duty\_Baseline in kilowatts, or None while none is served.
- `started: bool`: Whether Start\_Time has come.

## MutationContext

One mutation a `mutation_policy` callable is asked to allow
(#1966): a frozen, redacted copy of the request. It holds the target's
coordinates, never written values or file data. The addresses are what
the request claims, not an authenticated identity. Its repr shows the
service and invoke ID only. Not copyable or picklable.

Properties:

- `service: Literal['write_property', 'write_property_multiple', 'create_object', 'delete_object', 'add_list_element', 'remove_list_element', 'atomic_write_file', 'subscribe_cov', 'subscribe_cov_property', 'subscribe_cov_property_multiple', 'write_group']`: The service. WritePropertyMultiple asks once per element and WriteGroup once per Channel.
- `object_identifier: Optional[ObjectIdentifier]`: The target object (the Channel for WriteGroup, the File for AtomicWriteFile); None for a CreateObject that names only a type and for SubscribeCOVPropertyMultiple.
- `object_type: Optional[ObjectType]`: The target's type, also for a CreateObject by type; None for SubscribeCOVPropertyMultiple.
- `property_identifier: Optional[PropertyIdentifier]`: The property written, listed or subscribed to, else None.
- `array_index: Optional[int]`
- `priority: Optional[int]`: The write priority of a WriteProperty, a WritePropertyMultiple element or a WriteGroup, when there is one.
- `source_mac: bytes`: The immediate link source: the requester, or the last router.
- `source_network: Optional[int]`: The originating network a routed request claims, else None.
- `source_address: Optional[bytes]`: The originating MAC a routed request claims, else None.
- `provenance: Literal["unverified", "relayed_origin", "hub_channel", "direct_peer"]`: How the request arrived: `unverified` for B/IP, B/IPv6, MS/TP and Ethernet, `relayed_origin` through a BACnet/SC hub.
- `principal: Optional[bytes]`: The SHA-256 of the originating peer's verified leaf certificate, for a direct BACnet/SC connection without a routed source. A Python server has no direct SC listener, so this is None.
- `forwarding_peer_principal: Optional[bytes]`: The SHA-256 of the forwarding direct SC peer's leaf certificate, a router included; None, like `principal`, for a Python server.
- `certificate: None`: Always None: a Python server has no direct BACnet/SC listener, and hub-relayed, routed and non-SC requests carry no certificate.
- `forwarding_peer_certificate: None`: Always None, for the reason `certificate` gives.
- `invoke_id: Optional[int]`: A confirmed request's invoke ID; None for WriteGroup.

## ScPortChangeContext

One change a peer asks of the device's BACnet/SC port, which an
`port_change_policy` callable allows or denies (#2852): a frozen, redacted copy of
the request. It never holds an octet written to a certificate File nor a
setting's new value. The addresses are what the request claims, not an
authenticated identity. Not copyable or picklable.

Properties:

- `port: int`: The instance number of the Network Port that would change.
- `kind: Literal['operational_certificate', 'issuer_certificate_1', 'issuer_certificate_2', 'direct_initiate', 'direct_accept', 'command', 'activate', 'other']`: What would change: a certificate, by a write to its File; a direct-connect setting; `"command"`, a write to the port's Command, whose value is in `command`; or `"activate"`, a ReinitializeDevice that puts what is `pending` into effect. `"other"` is a change this release has no name for: deny it.
- `command: Optional[int]`: The value written to Command, for `kind` `"command"`.
- `pending: tuple[str, ...]`: For `"activate"`, what waits to go into effect, in the names `kind` uses; empty for any other kind.
- `source_mac: bytes`: The immediate link source: the requester, or the last router.
- `source_network: Optional[int]`: The originating network a routed request claims, else None.
- `source_address: Optional[bytes]`: The originating MAC a routed request claims, else None.
- `provenance: Literal["unverified", "relayed_origin", "hub_channel", "direct_peer"]`: How the request arrived, as `MutationContext.provenance` gives it. Through a hub it is `relayed_origin`: the hub, not the peer's certificate, vouches for `source_mac`.
- `principal: Optional[bytes]`: The SHA-256 of the originating peer's verified leaf certificate, for a direct BACnet/SC connection without a routed source. A Python server has no direct SC listener, so this is None.
- `forwarding_peer_principal: Optional[bytes]`: The SHA-256 of the forwarding direct SC peer's leaf certificate, a router included; None, like `principal`, for a Python server.
- `invoke_id: int`: The request's invoke ID.

## ScHubCertificateBinding

Frozen installation group; exact leaf DER SHA-256, with redacted repr.

Inputs are copied. UUID must be nonzero; VMAC and digest lists must be
nonempty and distinct; reserved VMACs are invalid. Raises ValueError.

Properties:

- `uuid: bytes`
- `allowed_vmacs: tuple[bytes, ...]`
- `leaf_sha256: tuple[bytes, ...]`

### ScHubCertificateBinding()

```python
ScHubCertificateBinding(
    *,
    uuid: bytes,
    allowed_vmacs: Sequence[bytes],
    leaf_sha256: Sequence[bytes],
)
```

## CovCounters

`class CovCounters(TypedDict)`

COV telemetry, zero at each start; fields are sampled one by one, not atomically.

Keys:

- `subscriptions_active: int`
- `subscriptions_created: int`
- `subscriptions_rejected_quota: int`
- `subscriptions_rejected_capacity: int`
- `subscriptions_rejected_indefinite: int`
- `subscriptions_cancelled: int`
- `subscriptions_purged: int`
- `notifications_sent: int`
- `notifications_confirmed: int`
- `notifications_unconfirmed: int`
- `notification_bytes_sent: int`
- `notifications_throttled_fanout: int`
- `notifications_throttled_peer: int`
- `timed_changes_dropped: int`
- `untimed_references_oversized: int`

## CovPolicy

`class CovPolicy(TypedDict, total=False)`

`BACnetServer`'s `cov_policy=` COV limits, checked at construction; omitted keys keep their defaults.

Keys:

- `max_subscriptions_global: int`
- `max_subscriptions_per_peer: int`
- `reserved_capacity: int`
- `reserved_peers: list[bytes]`
- `reserved_recipients: list[tuple[int | None, bytes]]`
- `allow_indefinite_subscriptions: bool`
- `max_indefinite_per_peer: int`
- `max_notifications_per_event: int`
- `max_notification_bytes_per_event: int`
- `max_confirmed_in_flight_per_peer: int`

## TimeSyncPolicy

`class TimeSyncPolicy(TypedDict, total=False)`

`BACnetServer`'s `time_sync_policy=` inbound clock limits, checked at construction; omitted keys keep their defaults.

Keys:

- `enabled: bool`
- `source_restriction: list[tuple[int | None, bytes]] | None`
- `max_step_ms: int | None`
- `per_source_rate: tuple[float, int] | None`
- `global_rate: tuple[float, int] | None`
- `coalesce_window_ms: int`
- `global_coalesce_window_ms: int`
- `max_sources: int`

## ForwarderSaveCounters

`class ForwarderSaveCounters(TypedDict)`

One Notification Forwarder's Subscribed\_Recipients save totals, saturating at 2\*\*64-1.

Keys:

- `failed_saves: int`

## EventNotificationCounters

`class EventNotificationCounters(TypedDict)`

Undelivered event notifications, and confirmed ones that waited for an invoke ID or COV fanouts that stopped waiting; zero at each start; independent u64 totals, saturating at 2\*\*64-1.

Keys:

- `notification_class_missing: int`
- `recipient_list_unavailable: int`
- `recipient_list_invalid: int`
- `recipient_list_too_long: int`
- `device_recipient_unbound: int`
- `recipient_unroutable: int`
- `confirmed_broadcast_recipient: int`
- `confirmed_waited_for_invoke_id: int`
- `confirmed_rejected: int`
- `confirmed_unanswered: int`
- `unconfirmed_send_failed: int`
- `apdu_too_large: int`
- `received_not_forwarded: int`
- `forwarding_cap_dropped: int`
- `received_not_logged: int`
- `lane_full: int`
- `lanes_entries_full: int`
- `lanes_full: int`
- `cov_wait_expired: int`

## DccOutcomeCounters

`class DccOutcomeCounters(TypedDict)`

Independent u64 lifetime totals, saturating at 2\*\*64-1; not an audit log.

Keys:

- `accepted_total: int`
- `policy_denied_total: int`
- `password_failure_total: int`
- `deprecated_denied_total: int`
- `malformed_total: int`
- `throttled_total: int`

## ReinitOutcomeCounters

`class ReinitOutcomeCounters(TypedDict)`

ReinitializeDevice password refusals (#2915): independent u64 lifetime totals, saturating at 2\*\*64-1; not an audit log.

Keys:

- `password_failure_total: int`
- `throttled_total: int`

## ScPortActivationStatus

`class ScPortActivationStatus(TypedDict)`

Whether a server puts changes to its BACnet/SC Network Port into
effect (#2852), as its start decided.

`activates` is true only for the `state` `"activates"`. Otherwise
the port is read-only to peers: `"not_configured"` (no
`on_reinitialize` or no certificate storage), `"no_port_takes_changes"`
(no BACnet/SC port, or one below protocol revision 24) or
`"storage_refused"`, when the start could not save to the storage, on a
full disk say: `port` is then the Network Port's instance and `error`
what the storage said, and both are None in every other state. Storage
that can never keep a change refuses the start at 24 instead.
`"other"` is a reason this release has no name for.

`storage_rollback_failures` counts, since start, the saves that were
to put storage back to what runs after an activation was refused (by
`on_reinitialize`, or by the link once storage kept the set) and
failed, each also logged at warning. Above zero, storage holds a refused
set, and the next start runs it in place of what runs now: fix the
storage, then activate a set before the device restarts so that the two
agree again, or accept that the restart puts the refused set in force.

Keys:

- `activates: bool`
- `state: Literal["activates", "not_configured", "no_port_takes_changes", "storage_refused", "other"]`
- `port: int | None`
- `error: str | None`
- `storage_rollback_failures: int`

## ScNpduDropCounts

`class ScNpduDropCounts(TypedDict)`

Owned, queue-wide lifetime counters for one started SC transport.

Keys:

- `control_rate_drops: int`
- `fairness_drops: int`
- `full_drops: int`
- `closed_drops: int`

## RequestAdmissionCounters

`class RequestAdmissionCounters(TypedDict)`

Independent counter samples, not a transactionally atomic aggregate.

`confirmed_peak_active` is the most confirmed handlers live at once
since start, protected recovery handlers included.

Keys:

- `recovery_active: int`
- `recovery_admitted_total: int`
- `recovery_overloaded_total: int`
- `confirmed_active: int`
- `confirmed_peak_active: int`
- `confirmed_admitted_total: int`
- `confirmed_overloaded_total: int`
- `confirmed_global_overloaded_total: int`
- `confirmed_peer_overloaded_total: int`
- `confirmed_shutdown_rejected_total: int`
- `unconfirmed_active: int`
- `unconfirmed_admitted_total: int`
- `unconfirmed_overloaded_total: int`
- `unconfirmed_global_overloaded_total: int`
- `unconfirmed_peer_overloaded_total: int`
- `unconfirmed_shutdown_rejected_total: int`
- `abort_active: int`
- `abort_admitted_total: int`
- `confirmed_fallback_dropped_total: int`
- `abort_shutdown_rejected_total: int`
- `segmented_global_overloaded_total: int`
- `segmented_peer_overloaded_total: int`

## ScHubOutcomeCounts

`class ScHubOutcomeCounts(TypedDict)`

Per-start saturating outcomes; selected refusals are not delivered NAK counts.

Keys:

- `uuid_replacements: int`
- `vmac_collision_rejections: int`
- `registered_capacity_rejections: int`
- `source_handshake_accept_drops: int`: TCP accepts dropped because their source address already held `max_handshakes_per_source` unregistered connections while the hub held at least half of `max_handshakes` (#2914). Checked first, so these are not also counted in the two drops below.
- `total_active_accept_drops: int`
- `handshake_accept_drops: int`
- `tls_timeouts: int`
- `websocket_timeouts: int`
- `websocket_upgrade_refusals: int`: WebSocket upgrades the hub refused (#2888): no BACnet/SC hub subprotocol offered, counted once the hub's 400 answer is written, or a request that is not a valid upgrade (method, HTTP version, a missing or malformed upgrade header or key, an unparseable request, or one too large or split across many small reads). Timeouts, a peer that resets before the 400 is written and a peer that ends the connection mid-request are not counted here.
- `connect_timeouts: int`
- `unicast_no_target: int`
- `unicast_target_limit: int`
- `unicast_send_timeout: int`
- `unicast_send_error: int`
- `heartbeat_retirements: int`
- `key_exchange_refusals: int`: Handshakes refused because the client offered no group the hub's key-exchange policy allows (#2871).
- `peer_chain_refusals: int`: Handshakes refused because the client presented more certificates than the hub's `peer_chain_limit` (#2891), counted before any of them was checked.
- `authentication_refusals: int`: Handshakes refused under the hub's `authentication` policy (#2872): a client whose certificates or handshake signature are not of a kind the policy verifies, or that offered no scheme it allows.
- `control_rate_drops: int`: Network-layer messages over their client certificate's budget under the hub's `control_rate_limit` (#2034), dropped before relay, unicast or broadcast alike. APDUs are never charged.

## ScHubStatus

`class ScHubStatus(TypedDict)`

Bounded hub snapshot: counts and kind labels only (no keys/VMAC maps).

Keys:

- `key_exchange_policy: ScKeyExchangePolicy`
- `key_exchange_policy_note: str | None`
- `key_exchange_fips_fallback: bool`: True when the policy is `"classical-only"` because the TLS library's FIPS module cannot run ML-KEM on this CPU.
- `authentication_policy: ScAuthenticationPolicy`: The hub's authentication policy (#2872).
- `authentication_policy_note: str | None`: Set for a policy other than the default: what it refuses.
- `hybrid_sessions: int`
- `classical_sessions: int`
- `listening: bool`
- `max_clients: int`
- `max_handshakes: int`
- `max_handshakes_per_source: int`
- `client_count: int`
- `handshake_count: int`
- `admin_denied: int`
- `broadcast_sender_exhausted: int`
- `broadcast_global_exhausted: int`
- `outcomes: ScHubOutcomeCounts`

## PasswordThrottle

```python
PasswordThrottle = TypedDict(
    "PasswordThrottle",
    {"per_source": tuple[int, int], "global": tuple[int, int], "max_sources": int},
    total=False,
)
```

BACnetServer's `password_throttle=`: the throttle on wrong DCC and ReinitializeDevice passwords (#2915), checked at construction; omitted keys keep their defaults. `per_source` and `global` are `(capacity, refill_interval_ms)` token buckets: capacity 1 to 65535, interval 1 to 86400000 ms. Each wrong or missing password spends a token from its source's bucket and from the global one; while either is empty, the source's requests get PASSWORD\_FAILURE whatever the password, the right one included. Defaults: 5 per source, one back a minute; 50 across the server, one back every 6 s. `max_sources` (1 to 65536, default 256) caps the table of sources; a new source past it replaces the one whose last wrong password is oldest. A source is the routed requester when a router relayed the request, else the link address. The throttle is always on, and applies only to a service with a configured password. The global bucket is there because source addresses can be forged; the price is that while an attacker keeps it empty, the operator's right password is refused too. Likewise, forging one operator's address keeps that operator out with a wrong password per refill interval. Declared in this form because `global` is a Python keyword.

## ReinitializeHandler

```python
ReinitializeHandler = Callable[
    [ReinitializeRequest], Union[None, bool, tuple[ErrorClass, ErrorCode]]
]
```

## AfterReinitialize

```python
AfterReinitialize = Callable[[ReinitializeRequest], Optional[Awaitable[None]]]
```

## MutationHandler

```python
MutationHandler = Callable[[MutationContext], bool]
```

## ScPortChangeHandler

```python
ScPortChangeHandler = Callable[[ScPortChangeContext], bool]
```
<!-- generated:end -->
