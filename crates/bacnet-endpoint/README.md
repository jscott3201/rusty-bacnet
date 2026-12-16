# bacnet-endpoint

Compose client and server roles for one BACnet device under one transport
owner in the [Rusty BACnet](https://github.com/jscott3201/rusty-bacnet) workspace.
One [`Node`] owns the transport, ingress and shared outbound coordinator.
Make one with [`Node::builder`] over a link spec from [`link`]: a
[`BipLink`](link::BipLink), an [`MstpLink`](link::MstpLink), a BACnet/SC
link, or [`Prebuilt`](link::Prebuilt) for a transport you built.

This hosted crate requires `std`, Tokio and allocating state. It has no
alloc-only or no-heap profile. Its one optional feature, `sc-tls`, enables
composition over the constrained-TLS SC hub connection
(`link::ScHubLink`); a node over a BACnet/SC socket the caller
dialed ([`ScSocketLink`](link::ScSocketLink)) needs no feature. The
lifecycle, service and data-link limits below apply to every entry point.

## Quickstart from development source

Place an application directory beside a checkout named `rusty-bacnet` and add
this dependency block. It describes development source, not a published crate
version; adjust the paths for another layout. The program declares all its
direct dependencies, including Tokio's current-thread runtime, macros and time
support.

```toml
[dependencies]
bacnet-endpoint = { path = "../rusty-bacnet/crates/bacnet-endpoint" }
bacnet-objects = { path = "../rusty-bacnet/crates/bacnet-objects" }
bacnet-transport = { path = "../rusty-bacnet/crates/bacnet-transport" }
bacnet-types = { path = "../rusty-bacnet/crates/bacnet-types" }
tokio = { version = "1", features = ["macros", "rt", "time"] }
```

Run a silent client and a node with a Device over paired in-process
loopback channels. The serving node is Device 1001 and holds an Analog Input
with Present_Value 72.5; a node with a Device runs a full `bacnet-server`
`BACnetServer`, here the read-only one. The silent client reads the input
under a two-second timeout and checks the returned object, property, array
index and literal application-tagged REAL bytes. Both nodes are stopped
explicitly; no socket, retry or sleep is needed.

```rust
use bacnet_endpoint::link::Prebuilt;
use bacnet_endpoint::{DeviceIdentity, Node, RequestSettings, read_only_server};
use bacnet_endpoint::build_database_with_extra;
use bacnet_objects::analog::AnalogInputObject;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_types::enums::{EngineeringUnits, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use tokio::time::{timeout, Duration};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (client_port, server_port) = LoopbackTransport::pair(vec![1], vec![2]);
    let mut analog = AnalogInputObject::new(7, "room-temperature", EngineeringUnits::DEGREES_FAHRENHEIT)?;
    analog.set_present_value(72.5);
    let identity = DeviceIdentity::new(1001, 42)?;
    let database = build_database_with_extra(&identity, vec![Box::new(analog)])?;
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_secs(1))
        .with_apdu_retries(0);
    let mut client = Node::builder(Prebuilt::new(client_port))
        .silent_client()
        .queue_capacity(16)
        .requests(requests.clone())
        .start()
        .await?;
    let mut server = Node::builder(Prebuilt::new(server_port))
        .device(identity)
        .database(database)
        .server(read_only_server())
        .queue_capacity(16)
        .requests(requests)
        .start()
        .await?;

    let object = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 7)?;
    let handle = client.client()?;
    let ack = timeout(
        Duration::from_secs(2),
        handle.read_property(&[2], object, PropertyIdentifier::PRESENT_VALUE, None),
    )
    .await??;
    assert_eq!(ack.object_identifier, object);
    assert_eq!(ack.property_identifier, PropertyIdentifier::PRESENT_VALUE);
    assert_eq!(ack.property_array_index, None);
    assert_eq!(ack.property_value, [0x44, 0x42, 0x91, 0x00, 0x00]);

    client.stop().await?;
    server.stop().await?;
    Ok(())
}
```

The server node passes `server(read_only_server())` beside `device(identity)`:
a node with a Device given no `server(..)` runs the standalone server's
default, which accepts writes and time synchronization from any peer.

Loopback delivers to its paired peer. This example establishes an in-process
ReadProperty exchange and lifecycle cleanup; it does not establish destination
filtering, UDP, TLS or serial operation, real-time behavior, firmware behavior,
physical-device interoperability or BACnet conformance.

## Features and documentation

| Feature selection | Availability |
|---|---|
| Default or `--no-default-features` | Hosted nodes over B/IP, MS/TP, a caller-dialed BACnet/SC socket and prebuilt transports; `std`, Tokio and allocation remain required. |
| `sc-tls` | Adds `link::ScHubLink`, whose build dials the hub over the constrained-TLS SC connection with the client's reconnect and failover hub (#1946); it does not enable full standalone-server dispatch parity. |

The docs.rs profile selects `sc-tls` with default features disabled for
`x86_64-unknown-linux-gnu`. The hub link is labeled with its feature
requirement; the socket link remains available without it. This README
is also the crate landing page, so the primary program runs as a doctest.

## Optional B/IP socket example

Using the same dependencies, this separate example binds a real IPv4 UDP socket
on an ephemeral port and broadcasts I-Am. It is compile-checked, not run as a
doctest; choose interface and broadcast addresses appropriate to your network
before running it. It does not extend the loopback quickstart's qualification.

```no_run
use std::net::Ipv4Addr;

use bacnet_endpoint::identity::DeviceIdentity;
use bacnet_endpoint::link::BipLink;
use bacnet_endpoint::{Node, read_only_server};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), bacnet_types::error::Error> {
    let identity = DeviceIdentity::new(1001, 42)?
        .with_bip_port(1, 0, Ipv4Addr::LOCALHOST, 0)?;
    let db = identity.build_database()?;
    let mut node = Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST))
        .database(db)
        .device(identity)
        .server(read_only_server())
        .start()
        .await?;
    node.broadcast_i_am().await?;
    node.stop().await?;
    Ok(())
}
```

## The client on the node

[`Node::client`] gives a full
`bacnet-client` `BACnetClient` on the node's one transport, beside the
server: discovery in every scope, segmented reads, files, COV, router
discovery, and the link's own calls and frame tap through its `transport()`. A
running node of either kind gives one, one at a time: it is owned, so keep it
and share it by reference or in an `Arc`. It shares the node's invoke-ID
pool, so its requests and the server role's notifications never collide, and
`bacnet_ops::Client::over` takes it as it is. Beside a server the client
answers only the COV notifications of its own subscriptions; the server
answers everything else, a ConfirmedEventNotification among them, which the
client hears a copy of. Of one that comes in segments the server hands the
client the whole notification once it has reassembled it (#2743), so the
client publishes it once per transmission either way. The node has the one
owner of the local network number. With a source Audit Reporter the node
audits the client's reads and writes, each owned by the node once admitted
(#2617); an audited write whose value isn't whole application data is refused
before it is sent, where an unaudited one sends its value as given. One stop
stops the node with the client still alive (#2617): its tasks end, its open
requests fail and the link stops. From then on the client sends nothing more:
its requests and unconfirmed sends fail at once, and a call made directly on
its `transport()`, such as a BVLC query, fails with the transport's stopped
error. Dropping the client afterwards changes nothing. Dropping the node
without a stop ends the client the same way and aborts the link the client
still holds: nothing graceful is sent, and the link's sockets close as the
runtime drops its aborted tasks.

## The server role

A node with a Device ([`NodeBuilder::device`]) runs a full
`bacnet-server` `BACnetServer` on the same transport, which the node builds
at start (#2617). [`NodeBuilder::server`] gives it a builder, such as
`BACnetServer::generic_builder()` with the policies you want, whose policies
then apply as given; without one the node runs the standalone default, which
lets any peer write, create and delete, as a standalone server does. Give it
[`read_only_server`] for the read-only server: peers read, discover the node
and its objects and subscribe to COV, while every write, create and delete is
denied, ReinitializeDevice and DeviceCommunicationControl are refused, and
time synchronization is ignored. AcknowledgeAlarm is executed, as on any
server. A silent client ([`NodeBuilder::silent_client`]) serves nothing, and
its build refuses a server builder.

The node owns the server: [`server`](Node::server)
borrows it while the node runs, and [`stop`](Node::stop)
stops it first, so its work joins and its saves settle while the link is
still up. The node hands it its database, and it answers every request but
the client's COV notifications. The server's seat is attached as the
link starts, before its first request is classified, so a request that
arrives while the server builds waits for it; its queue is as deep as the
node's request queue. What the server builder may not bring (a transport, a database, a
registered Network Port, a storage path) is refused at
[`build`](NodeBuilder::build); a builder setting a server's start would
refuse is refused before the link starts, leaving the node ready to retry
with its database; only target Audit's recipient as the started link sees
it is checked after, and that refusal ends the node, whose start hands the
database back (#2766). It shares the node's invoke-ID pool, in which each
role keeps a reserve the other can't take: on a node with a Device the
server always finds 64 of the 256 and may hold 128, and the client always
finds 128 and may hold 192; a silent client's client may take all 256. It also shares the node's network-number
owner, which target Audit follows. The node's registered
Network Port and source Audit Reporter work beside it.

The node is one device. A node is told what it is once: a Device identity
([`NodeBuilder::device`]) or none ([`NodeBuilder::silent_client`]); its
build refuses a builder given neither or both. The server serves the
node's Device from the node's settings: its
identity, Max_APDU_Length_Accepted the smaller of the two roles', the node's
APDU timeout and retries (which the server's confirmed notifications use too),
and the client's executed services beside the server's. A
builder or database that contradicts them is refused. A DeviceCommunicationControl
the server accepts binds the whole node (Clause 16.1): the client's
requests and the node's own I-Am fail with
`Error::InitiationDisabled` until it ends, unless an operator starts a client
with `ClientOptions::with_node_dcc_override`. Both roles segment as the
identity says, both ways by default (#2617): the server reassembles requests
and segments answers, and the client accepts segmented answers, sends
segmented requests and takes the identity's segment timeout only as far as the
Device's Segmentation_Supported allows. Each segment, Segment-ACK and Abort
reaches the role whose transaction it is. When the Device receives segments
the client also reassembles a segmented COV notification of either form, as
the answering side, and answers it once it is whole (#2646). A segmented
ConfirmedEventNotification is the server's to reassemble and answer; the
client gets the whole notification from the server (#2743).

## What is proven

- The client is the full client, with its own tests in `bacnet-client`. On
  the node, in-memory wire tests show source reporting of its reads and
  writes: one record per eligible ReadProperty, ReadRange or WriteProperty
  and per ReadPropertyMultiple reference, sharing the request's retries, and
  kept through a caller that goes away. Source filters may suppress records.

- One socket / one serial owner per node (RB-16 B/IP + SC-hub proofs,
  RB-17 MS/TP simulator proof). No second hidden socket or serial owner is
  created by the links or the node.
- I-Am identical to Device ReadProperty for the composed [`identity`]
  on real B/IP loopback UDP and on the constrained-TLS SC hub
  (I-Am readback matrix in `rb16_*_proof` tests).
- Loopback-only coverage for port/UUID/capability corners beyond that
  matrix: [`DeviceIdentity`] Network-Port population, SC UUID sync into
  `DEVICE_UUID`, and service-profile alignment are exercised on
  `LoopbackTransport` / `LoopbackWebSocket` for determinism, not as
  on-wire claims.
- The server role is the full server's, with its own tests in
  `bacnet-server`. On the node, in-memory wire tests show the read-only
  server ([`read_only_server`]) deny every write, create and delete
  (WriteProperty, WritePropertyMultiple, AddListElement, RemoveListElement,
  CreateObject, DeleteObject, AtomicWriteFile, an inbound WriteGroup),
  refuse ReinitializeDevice and DeviceCommunicationControl, leave the clock
  alone on both time synchronizations, and still answer reads, Who-Is,
  Who-Has and COV subscriptions. Make the application's own changes through
  the server's `write_local`, `set_present_value_local` and
  `set_reliability_local`, whose COV and event work follows them.

## Data-link support matrix (explicit, not silent)

| Data link | Link spec | Evidence |
|-----------|------------------|----------|
| B/IP IPv4 unicast + local broadcast | [`link::BipLink`] | Real loopback UDP proof (RB-16) |
| B/IP BBMD / foreign-device mode | [`link::BipLink::mode`] | The standalone builders' transport and modes; loopback Network Number wire coverage; the node's [`link`](Node::link) handles report a registration (`bip.status`) and read a BBMD's tables through the node's socket (`bip.tables`); the BVLC writes stay on [`BipTransport`](bacnet_transport::bip::BipTransport) |
| BACnet/SC via hub | `link::ScHubLink` (`sc-tls`), [`link::ScSocketLink`] | Real constrained-TLS hub proof (RB-16, `sc-tls`); loopback composition for unit validation |
| MS/TP | [`link::MstpLink`] | **Simulator evidence only** (`LoopbackSerial` ownership + frame sequencing); no bench or on-wire conformance; timing is RB-26 |
| BIPv6 | `Bip6Link` (`ipv6` feature of `bacnet-transport`), or [`link::Prebuilt`] over a `Bip6Transport` | Real loopback UDP: a registered Network Port in NORMAL and FOREIGN mode (#1940) |
| Ethernet | None | Explicitly unsupported: no link spec; use `bacnet-transport` directly |

Do not expect identical administration across data links: BBMD, SC hub
dial, and MS/TP station/timing knobs stay transport-specific by design.

## Ownership and lifecycle

- [`Node`] is the sole lifecycle owner:
  start-once/completed-stop-once; canceled stop can resume joining. `Drop`
  aborts owned tasks and the link, a live client or not (#2617), and retains
  Audit membership through their quiescence.
- The client ([`client`](Node::client)) is an owned
  `BACnetClient`. Its own `stop` stops it alone, never the link. Stopping or
  dropping the node ends its work; a client kept past that survives as a
  value and fails each call.
  The server is the node's, borrowed through `server()`.
- `start(&mut self)` / `stop(&mut self)` take `&mut` so only the owner can
  drive lifecycle; `&self` borrows (`client`, `server`, counters,
  `broadcast_i_am`) stay usable while running. Cancellation is
  await-boundary only: dropping a pending request's future cancels it and
  releases its invoke ID. Admitted audited
  requests are node-owned through their terminal outcome. `stop()` seals admission, cancels
  waiters, and joins dispatch exactly once.
- Ingress never waits for its queues and a full one never ends the node
  (#2635): what finds no room is dropped, counted by class in
  [`policy_counters`](Node::policy_counters) and logged
  at most every ten seconds. Unconfirmed requests may fill the request queue
  only down to a quarter of its
  [`queue_capacity`](NodeBuilder::queue_capacity) (default 256),
  kept for confirmed requests, and answers no lease holds the answer queue
  only down to a quarter kept for answers to the node's own requests (a
  capacity of 1 keeps no reserve); a confirmed request with no room gets no
  answer and is recovered by its requester's retry; an answer with no room
  ends its request by timeout, as if the link had lost it.
- All fallible boundaries return typed [`bacnet_types::error::Error`];
  queue-capacity, BBMD-ordering, SC identity/heartbeat, and MS/TP
  addressing misconfiguration fail fast at build time. The builder's
  `build()` and `start()` and the node's `start()` return [`StartError`],
  which `?` turns into that `Error`, and which hands back the object
  database (#2766): a builder's refusal the one it was given, as given, and
  a start that ends the node (any refusal once the link has started) the
  one it took. A refusal before the link starts leaves it with the node,
  ready to start again, which
  [`can_start`](Node::can_start) tells.

## Trust: verified-origin getters

Provenance stays on [`bacnet_transport::port::TransportProvenance`];
the endpoint preserves it structurally. Configured authorizers decide whether
that provenance permits an operation. Read it with the existing getters:

- `is_unverified()` — legacy origin, no assertion (B/IP, MS/TP, loopback).
- `is_direct_peer()` — accepted direct SC-TLS ingress.
- `direct_sc_identity()` — its sealed verified leaf/incarnation snapshot;
  claimed VMAC and routed addresses remain separate claims.
- `is_hub_channel()` — scope-only channel used by Hub admission callbacks.
- `is_relayed_origin()` — hub-validated relayed origin (post
  source-admission; the hub peer is never substituted for the leaf).
- `is_verified()` — any verified scope; it need not carry a direct identity.

Only trusted SC validation code constructs verified values; every other
transport (including caller-supplied doubles) reports unverified.

## Choosing standalone or shared client/server roles

Standalone `BACnetClient` and `BACnetServer` remain public APIs with their own
service and data-link capabilities; they are not deprecated. Use a node
when both roles need one transport and lifecycle owner; a node with a
Device runs the full server, with the policies of the builder it is given.

| Standalone construction | Shared endpoint composition |
|---------------------|---------------------|
| `BACnetClient::bip_builder()...build().await` | `Node::builder(BipLink::new(iface, port, bcast)).silent_client().start().await?` |
| `BACnetServer::bip_builder()...build().await` | `Node::builder(BipLink::new(iface, port, bcast)).database(db).device(id).server(builder).start().await?` |
| Client + server on one device | The same node: a node with a Device can ask too (or over the SC / MS/TP link) |
| `BACnetClient::sc_builder()...build().await` | `Node::builder(ScHubLink::new(hubs, vmac, uuid)).silent_client().start().await?` (`sc-tls`; reconnect and failover as on the client), or `ScSocketLink::new(ws, vmac, uuid)` over a caller-dialed socket |
| `BACnetServer::sc_builder()...build().await` | The same link with `database` + `device` + `server` |
| `generic_builder().transport(mstp)...` | `Node::builder(MstpLink::new(serial, station))...start().await?` (one serial owner, simulator evidence) |

Standalone BBMD helpers (`read_bdt` / `write_bdt` / `read_fdt` / foreign
registration) stay on [`BipTransport`](bacnet_transport::bip::BipTransport);
[`BipLink::mode`](link::BipLink::mode) sets the node's B/IP mode before
start. A node over B/IPv6 registers its port with
[`registered_network_port`](NodeBuilder::registered_network_port), as one
over B/IP does.
Ethernet has no link spec: keep the standalone path there.
See `docs/rust-api.md` for the same table with service-scope notes.

## Module map

- [`node`] — [`Node`], [`NodeBuilder`],
  [`NodeCounters`], [`ClassifierCounters`],
  [`NodeExit`], [`read_only_server`], [`read_only_allows`].
- [`identity`] — [`DeviceIdentity`],
  [`NetworkPortEntry`],
  [`build_database_with_extra`].
- [`link`] — the link specs a node is built over (`bacnet_transport::link`).

The node runs its client and server through the `host` modules of
`bacnet-server`, `bacnet-client`, `bacnet-endpoint-core` and
`bacnet-objects`: the interface the workspace's own crates share, documented
but outside their semver promise. Applications don't need them; this
crate's API covers what a node does.
