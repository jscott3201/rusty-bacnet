# Design: the node facade, `Node` and `BACnetNode` (#2617 step 5)

Status: **draft for review** (2026-12-06). It builds on the maintainer's
decisions of 2026-12-05 on #2617 (§2) and ends with the questions still open
(§14). Line references are to dev at `3f9f6326f`; paths without a crate are
in `crates/bacnet-endpoint/src/`. BACnet references are clause numbers in
ANSI/ASHRAE 135-2020. The shared types this note builds on, `LinkSpec` and
`RequestSettings`, are specified in [request-settings.md](request-settings.md).

## 1. Summary

Steps 1 to 4 of #2617 made `EndpointSession` the one owner of a link: it
holds the transport, the network layer and the pool of invoke IDs, and a full
`BACnetClient` and a full `BACnetServer` run on it through seats. What is
left is the surface. A user picks among three per-link builders, a
`SessionRole`, a `SessionConfig` in milliseconds and a chain of `with_*`
calls, and in Python among three endpoint classes whose defaults differ from
`BACnetServer()`. Step 5 replaces that surface:

- **Rust:** `Node<T>`, built by `NodeBuilder<L>` over a link spec `L`. The
  per-link builders, `SessionRole`, `SessionConfig` and the `EndpointSession`
  name go. The machinery under them (ingress, seats, coordinator, source
  Audit) stays.
- **Python:** `BACnetNode`, made by `BACnetNode.bip(...)`, `.ipv6(...)`,
  `.sc(...)`, `.mstp(...)` or `.router(...)`, with `node.client` and
  `node.server`. `BipEndpoint`, `ScEndpoint` and `MstpEndpoint` go.
- **The router:** its application entity is one port, and a node runs on it.
  The router's own client/server split is deleted.

Nothing changes on the wire except where a default changes (§8.3, §14 Q1).

## 2. Decisions this note builds on

The maintainer's eight decisions of 2026-12-05 on #2617 are not re-opened
here. In short: roles follow what is given, and a node without a device must
be asked for as a silent client (1); the names are `Node` and `NodeBuilder`,
and the crates keep theirs (2); Python has per-link constructors, flat
server keywords that match `BACnetServer`, and `node.client` and
`node.server` as attributes (3), with `BACnetServer()`'s defaults (4);
`LinkSpec` and `RequestSettings` land first (5); the standalone client and
server keep their internals (6); the router's `into_application_ports` is
removed outright (7); source Audit's remaining services are #2972 (8).

Earlier decisions still bind the node: one set of device settings for both
roles and node-wide DeviceCommunicationControl (2026-11-15); an APDU timeout
of 6000 ms and 3 retries (2026-11-16); invoke-ID reserves of 128 for the
client, 64 for the server and 64 shared (2026-11-23); `client()` returns the
full `BACnetClient` (2026-11-22).

## 3. What exists today

| Piece | Where | Notes |
|---|---|---|
| `EndpointSession<T>` | `session.rs:395` | start once (`:723`) and stop once (`:843`), both `&mut self`; drop aborts the link |
| `SessionRole` | `session.rs:158` | `ClientOnly`, `ServerOnly`, `Both`; picks the invoke-ID reserves |
| `SessionConfig` | `session.rs:197` | queue capacity, timers in ms, max APDU, one client flag |
| `EndpointSession::new` | `session.rs:491` | the generic path, then six `with_*` and `device` calls |
| `client()`, `client_with()` | `session_seat.rs:165`, `:173` | an owned `BACnetClient<T>`, one at a time |
| `with_server()`, `server()` | `session_server_seat.rs:161`, `:175` | the session owns the server; `read_only_server()` (`:463`) without a builder |
| `BipEndpointBuilder` | `bip.rs:60` | `build_session` (`:338`), `build_session_wrapped` (`:352`) |
| `ScEndpointBuilder` | `sc.rs:67` | `build_loopback_session` (`:285`), `build_hub_session` (`:320`), `connect_hub_session` (`:371`, dials), its `_wrapped` form (`:389`) |
| `MstpEndpointBuilder<S>` | `mstp.rs:87` | `build_session` (`:394`), `build_session_wrapped` (`:406`) |
| Router application entity | `crates/bacnet-network/src/router/application.rs` | `into_application_port` (`:240`): one port; `into_application_ports` (`:249`): two, with invoke-ID tracking between them |
| Python endpoint classes | `crates/rusty-bacnet/src/endpoint/` (5,655 lines); stub `rusty_bacnet.pyi:11498`, `:11906`, `:12207` | 34 to 37 keywords each; `await endpoint.client()`, `await endpoint.server()` |

One builder removes what the three do differently: `client_timers` is on
B/IP (`bip.rs:150`) and MS/TP (`mstp.rs:272`) and not on BACnet/SC;
`min_request_interval_ms` is written three times; the SC builder copies the
transport's heartbeat range check; a source Audit device binding takes a
socket address, a VMAC or a station number in three methods of one name.
There is no B/IPv6 builder: `EndpointSession::new` takes a `Bip6Transport`
the user built by hand.

Users of the surface, by grep: 45 source and 33 test files in
`bacnet-endpoint`, 2 files in `rusty-bacnet`, the counts harness, 6 examples,
5 files in `docs/` and 5 website pages. `SessionRole::Both` is written 244
times, `ClientOnly` 197 and `ServerOnly` 40. The tools (`bacnet-cli`,
`bacnet-mcp`, `bacnet-ops`, `bacnet-tool`) never name `EndpointSession`.

## 4. The Rust facade

### 4.1 Shape

`Node` is `EndpointSession` reshaped and renamed, not a wrapper around it.
`NodeBuilder` is the only way to make one.

```rust
pub struct Node<T: TransportPort + 'static = AnyTransport> { /* as EndpointSession */ }

impl Node {
    pub fn builder<L: LinkSpec>(link: L) -> NodeBuilder<L>;
}

#[must_use = "a builder does nothing until build() or start()"]
pub struct NodeBuilder<L: LinkSpec> { /* link, settings, database, server, audit */ }

impl<L: LinkSpec> NodeBuilder<L> {
    // What the node is: exactly one of the two (§4.2).
    pub fn device(self, identity: DeviceIdentity) -> Self;
    pub fn silent_client(self) -> Self;

    // Objects.
    pub fn database(self, db: ObjectDatabase) -> Self;
    pub fn device_storage_path(self, path: impl Into<PathBuf>) -> Self;
    pub fn registered_network_port(self, oid: ObjectIdentifier) -> Self;

    // The server role's settings (§4.3). Needs device().
    pub fn server(self, builder: ServerBuilder<L::Transport>) -> Self;

    // The node's one set of request settings, used by both roles.
    pub fn requests(self, settings: RequestSettings) -> Self;
    // A silent client's largest APDU; a node with a device takes its identity's.
    pub fn max_apdu_length(self, len: u16) -> Self;
    pub fn queue_capacity(self, capacity: usize) -> Self;

    // Source Audit, as today's with_source_audit_reporter and bindings.
    pub fn source_audit_reporter(self, reporter: ObjectIdentifier) -> Self;
    pub fn source_audit_device_binding(self, device: ObjectIdentifier, peer: L::Peer) -> Self;
    pub fn source_audit_routed_device_binding(/* as today */) -> Self;
    pub fn source_audit_routed_one_station_binding(/* as today */) -> Self;

    // A binding's own transport type around the link's (§4.5).
    pub fn map_transport<U, F>(self, wrap: F) -> NodeBuilder<Mapped<L, F>>
    where
        U: TransportPort + 'static,
        F: FnOnce(L::Transport) -> U + Send;

    /// Checks all that needs no I/O, opens the link (a BACnet/SC link
    /// dials here) and returns an unstarted node.
    pub async fn build(self) -> Result<Node<L::Transport>, StartError>;
    /// `build()` then `Node::start()`.
    pub async fn start(self) -> Result<Node<L::Transport>, StartError>;
}

impl<T: TransportPort + 'static> Node<T> {
    // EndpointSession's methods (start, stop, can_start, is_running, client,
    // client_with, server, identity, broadcast_i_am, bip_local_address,
    // active_leases), and:
    pub async fn stop(&mut self) -> Result<NodeExit, Error>;            // was SessionExit
    pub async fn into_database(self) -> Result<ObjectDatabase, Self>;   // §5
    pub fn link(&self) -> &LinkHandles;                                 // §4.4
    pub fn counters(&self) -> NodeCounters;                             // §4.6
}
```

Setters are bare names taking `self`, the one convention
[request-settings.md](request-settings.md) §6 sets for every builder.
Removed from the type: `session_role()`, the `#[doc(hidden)]`
`coordinator()` (`session.rs:959`; tests reach it through `test-support`),
and the per-link accessors, which move behind `link()`.

### 4.2 Roles follow what is given

`SessionRole` is deleted. The builder is told what the node is, once:

| Builder call | The node | Reserves (client, server) | Today |
|---|---|---|---|
| `device(identity)` | serves a Device and can ask | 128, 64 | `Both` with `device()` |
| `silent_client()` | no Device, answers no Who-Is, serves nothing; `server()` is `None` | 128, 0 | `ClientOnly` without `device()` |
| neither, or both | refused by `build()`, before any I/O | | fails at start |

`silent_client()` is the passive tool of #2617's description: a scanner or a
monitor that must not appear as a device. Refusing a node with neither call
keeps a forgotten `device()` from producing a node that starts and answers
nothing; the refusal names both calls.

Two shapes that exist today do not survive, and the migration note names
both:

- **`ServerOnly`.** A node with a device can always ask. Its Device lists
  the services the node's client executes (Clause 12.11.14) whether or not
  the application calls `client()`, and the server's share of the invoke-ID
  pool is at most 128, where a `ServerOnly` session could take all 256. A
  program that wants a server alone can run a standalone `BACnetServer`.
- **`ClientOnly` with a Device.** A session could carry an identity and a
  database and serve neither (the source Audit example at `session.rs:628`
  does). A node given a device serves it, so a source-audited node always
  runs a server whose policy decides mutations, as `Both` requires today.

`server(..)` on a silent client, and `database`, `device_storage_path`,
`registered_network_port` or `source_audit_reporter` without a device, are
refused by `build()`: each would be accepted and then do nothing (#2886).

### 4.3 The server's settings

A node with a device always runs a full server. `server(builder)` takes what
`with_server` takes: a `ServerBuilder<T>` from
`BACnetServer::generic_builder()` with no transport, database, registered
Network Port or storage path of its own. The checks in
`check_server_builder` (`session_server_seat.rs:214`) and
`ServerBuilder::check_node`
(`crates/bacnet-server/src/server/server_seat.rs:340`) carry over; those
that need no link move from `start()` to `build()`. What the server is when
no builder is given is §14 Q1.

When the server builder is reshaped (#2928, PR 14) the argument becomes a
`ServerBuilder` whose link is the node's seat, from a constructor that
cannot set a transport, a database, a port or a storage path, so those four
refusals become compile errors. Node users then change one constructor
name. A settings type invented in PR 5 only to avoid that would be written
twice.

### 4.4 One place for a link's own handles

The session has five `Option` fields filled by whichever builder made it
(`session.rs:446-453`) and an accessor for each; a session made with
`EndpointSession::new` has none, and each accessor's rustdoc explains how to
take the handle from the transport first. `LinkSpec::open` returns the
transport with a `LinkHandles` ([request-settings.md](request-settings.md)
§3.1: the BVLC status and table reader, the frame tap, the MS/TP
diagnostics, the SC link monitor), the node keeps it, and `Node::link()`
borrows it. `map_transport` takes the handles before the wrap, as
`build_session_wrapped` does, so a wrapped node keeps them.

### 4.5 One, two and no roles

```rust
// Both roles: the documented default.
let mut node = Node::builder(BipLink::new(interface, 47808, broadcast))
    .device(DeviceIdentity::new(1001, 555)?)
    .database(db)
    .server(BACnetServer::generic_builder().policy(policy))
    .start()
    .await?;
let client = node.client()?;            // BACnetClient<BipTransport>
let server = node.server().unwrap();    // &BACnetServer<BipTransport>

// A silent client: no Device, no answers.
let mut scanner = Node::builder(BipLink::new(interface, 0, broadcast))
    .silent_client()
    .requests(RequestSettings::new().apdu_timeout(Duration::from_secs(2)).apdu_retries(0))
    .start()
    .await?;
let ops = bacnet_ops::Client::over(scanner.client()?);
```

A server that never asks is the first node with `client()` never called.
`client()` keeps returning an owned `BACnetClient<T>`, one at a time, since
`bacnet_ops::Client::over` takes it by value
(`crates/bacnet-ops/src/client/connect.rs:170`); `server()` keeps borrowing.

`Prebuilt(transport)` is the link spec for a transport the caller built (a
`LoopbackTransport`, the shared `TestTransport`, a router's application
port, and Ethernet, which has no builder anywhere today and gets no spec
until one is asked for) and replaces `EndpointSession::new`. `map_transport`
replaces the three `*_wrapped` methods; the Python crate uses it to put
every link behind its `AppTransport` enum
(`crates/rusty-bacnet/src/endpoint/running.rs:42`), so one `BACnetClient`
class serves a node's client and a standalone one.

**"A node with one role" is a statement about the API** (decision 6). A
standalone client or server owns its transport and reads its own receive
queue; a role on a node reads a seat's queue that the node's classifier
fills, one more queue hop per request and per answer. Nothing in the facade
routes a standalone type through a node. The docs say so where the ways to
run are compared: standalone is the lightest way to run one role; a node is
the way to run both on one address; a silent node's client behaves as a
standalone one on the wire, costs the hop, and can gain a server later
without a second socket.

### 4.6 Counters

`policy_counters()`, `client_seat_counters()` and `server_seat_counters()`
become one `counters() -> NodeCounters` with three public fields of today's
snapshot types (`PolicyCountersSnapshot` renamed `ClassifierCounters`), as
the Python `status()` already merges them.

## 5. Start, stop and restart

The lifecycle is `EndpointSession`'s, with the build step made uniform.

| Step | What happens | On refusal |
|---|---|---|
| `NodeBuilder::build()` | settings checked (request settings, queue capacity, the link spec, source Audit routes, the server builder's facts); the link opened: BACnet/SC dials its hub, no other link touches the network | `StartError` hands back the database as given |
| `Node::start()` | identity resolved against the link, the server's settings checked; then the link started, the server seat attached before the first request is classified, the registered port published, the server built, the roles started (`session_server_seat.rs:299`) | before the link starts the node keeps the database and `can_start()` is true; after, `StartError` hands it back and the node is closed |
| `Node::stop()` | the server first, then source Audit, dispatch, ingress and the link; one call, a live client included | the first error, once the teardown has finished |
| drop without stop | aborts the link at once; nothing graceful is sent | |

`build()` is async on every link so one signature covers the SC dial.
`NodeBuilder::start()` is the short form. The two-step form stays for a
caller that needs the unstarted node: to subscribe to `link().sc` events
before the first connection, or to correct a setting and retry with the
database kept.

**Restart.** A node starts once. After `stop()` it is closed: `start()` and
`client()` return `Error::State` with `Lifecycle::Closed`. To run again,
build a new node; `into_database()` carries the objects over. It gives the
database of a stopped node once every other handle has gone, reusing the
hand-back a refused start performs (`hand_back_database`, `session.rs:777`).
The Python `BACnetNode` restarts by building a new Rust node at each
`start()`, as the endpoint classes do.

A restartable `Node` is left out: the SC dial, the registered port's
reservation and the source Audit installation each have an undo path only
for a refused start.

## 6. Errors

No new error type.

| Where | Type | Notes |
|---|---|---|
| `build()`, the builder's `start()`, `Node::start()` | `StartError` (`crates/bacnet-server/src/server/start_error.rs:54`) | carries the `Error` and, when it can, the database; `?` turns it into `Error`; re-exported from `bacnet_endpoint` as today |
| A refused setting | `Error::InvalidConfig(Refusal)` inside it | the message names the setter to call |
| `stop()`, `client()`, `broadcast_i_am()` | `Error`; `Error::State(Lifecycle::..)` for a call in the wrong state (#1833) | unchanged |

Every refusal that needs no I/O happens in `build()`. Two checks stay in
`start()` because they need the opened or started link: the identity
resolved against the link's receive capacity, and target Audit's recipient
as the bound link sees it.

## 7. The router's application entity runs a node

A router gives its application entity out as one port for one stack, or as
two ports for a client and a server. The two-port form keeps its own table
of requests and answers to send each APDU to the right side
(`application_transactions.rs`, the `Side` split in `application_feed.rs`),
with a rule that both stacks keep their timeouts under 60 seconds. That is
the node's classifier written a second time. After PR 7:

```rust
let started = BACnetRouter::start(ports, RouterOptions::new()).await?;
let (router, port, _controls) = started.into_application_port();
let mut node = Node::builder(Prebuilt(port)).device(identity).start().await?;
```

- `into_application_ports`, `RouterApplicationPorts`, the `Side` split and
  `application_transactions.rs` are deleted, and the 60-second rule with
  them: the node's coordinator owns the invoke IDs. The reply plans
  (`application_replies.rs`) stay: any stack on the port answers through
  them, along the path a request came by.
- The node needs nothing new from the port. `RouterApplicationPort` reports
  the router's networks and links (`application.rs:471`, `:479`), and the
  session already reads the links for the Protocol_Revision limit
  (`session.rs:507`). The node's Device is the router's (Clause 6.1).

The tests that pin behaviour on the split move to a node on the one port
and are the PR's acceptance tests:
`crates/bacnet-server/src/server/*router_app*_tests.rs`,
`claim_on_router_tests.rs`,
`crates/bacnet-integration-tests/tests/router_application_shared.rs` and
`crates/bacnet-network/src/router/application_feed_tests.rs`. The Python
router's `application=` keyword is §14 Q5.

## 8. Python: `BACnetNode`

### 8.1 Shape

```python
class BACnetNode:
    @classmethod
    def bip(cls, device_instance: int | None = None, *, silent: bool = False,
            interface: str = "0.0.0.0", port: int = 0xBAC0,
            broadcast_address: str = "255.255.255.255",
            bbmd: Bbmd | None = None, foreign_device: ForeignDevice | None = None,
            multicast: Multicast | None = None, ...) -> BACnetNode: ...
    @classmethod
    def ipv6(cls, device_instance=None, *, silent=False, interface: str, ...): ...
    @classmethod
    def sc(cls, device_instance=None, *, silent=False, hub: str, vmac: bytes,
           device_uuid: bytes, ca_cert: str, client_cert: str, client_key: str, ...): ...
    @classmethod
    def mstp(cls, device_instance=None, *, silent=False, serial_port: str,
             mac: int = 1, baud: int = 38400, ...): ...
    @classmethod
    def router(cls, router: BACnetRouter, device_instance=None, *, silent=False, ...): ...

    client: BACnetClient            # always present
    server: BACnetServer | None     # None on a silent node

    # start, close, async with, status, local_address, broadcast_i_am
```

The stub spells every keyword out; `...` stands for the groups in §8.2.
`BACnetNode(...)` itself raises TypeError naming the five constructors.
Exactly one of `device_instance` and `silent=True` is given, or the
constructor raises ValueError.

Each constructor takes only its link's keywords, without the `sc_`, `mstp_`
and `ipv6_` prefixes the flat constructors need: inside `.sc(...)` the
keyword is `hub`. A keyword of another link is a TypeError from Python
itself, where `BACnetClient(transport="bip", sc_hub=...)` is refused at run
time.

`node.client` and `node.server` are attributes, the same two objects for
the node's life:

- `node.server` exists before start, so objects are added to it as on a
  standalone server (`node.server.add_analog_input(...)`), with all 67
  `add_*` methods `BACnetServer` has. The endpoint classes' own 11, a
  subset with fewer keywords (`rusty_bacnet.pyi:11683` against `:8874`), go.
- `node.client` is a `BACnetClient`. Its calls before `start()` and after
  `close()` raise `BacnetStateError`, as a stopped client's do.
- Both objects' own `start()` and `stop()` raise RuntimeError: the node
  starts and stops them (§14 Q4). The server's already do on an endpoint.
- Methods the endpoint classes duplicate from the client go: `read_bdt`,
  `read_fdt`, `frames`, `i_am_arrivals` and `foreign_registration` are
  `node.client`'s (`rusty_bacnet.pyi:8122`, `:8134`, `:7278`, `:7287`,
  `:8165`). `local_address()` stays on the node; the client has none.

A node restarts: `close()` then `start()` builds a new Rust node over the
same objects.

### 8.2 Keywords

| Group | Keywords | Source |
|---|---|---|
| Link | per constructor | the endpoint classes' and `BACnetClient`'s link keywords, unprefixed |
| Node | `device_instance`, `silent`, `device_name`, `vendor_id`, `device_uuid`, `network_number`, `network_port_instance`, `registered_network_port`, `max_apdu`, `segmentation_supported`, `apdu_timeout_ms`, `apdu_retries`, `apdu_segment_timeout_ms`, `min_request_interval_ms`, `queue_capacity`, `protocol_revision`, `device_storage_path`, `source_audit_reporter`, `audit_recipient`, `audit_device_bindings` | the endpoint classes; `segmentation` takes `BACnetServer`'s name |
| Server | every non-link keyword of `BACnetServer.__init__` (`rusty_bacnet.pyi:8536`): `mutation_policy`, the DCC keywords, `reinit_password`, `password_throttle`, the admission limits, the service budgets, `cov_policy`, `time_sync_policy`, the clock keywords, `on_reinitialize`, `after_reinitialize` | `BACnetServer`, same names and defaults |
| Client | `accept_complex_ack_for_simple_services`, `write_policy`, `resolve_scope`, the watch keywords | `BACnetClient` |

This closes the list #1138's Python bullet left open (DCC settings,
admission limits, the other budgets, clock settings) and adds
`password_throttle`, which the endpoint classes never got. `read_work_limit`
goes: it is `rpm_max_result_elements`. Timers stay `_ms` integers
([request-settings.md](request-settings.md) §7). On a silent node a keyword
that describes a Device, and every Server keyword, raises ValueError.

### 8.3 Defaults (decision 4)

| Setting | Endpoint classes today | `BACnetNode` |
|---|---|---|
| `mutation_policy` | `None`: read-only (writes, creates and deletes denied; COV subscriptions allowed) | `"permissive"`, as `BACnetServer()` |
| `time_sync_policy` | off unless given | `BACnetServer()`'s default: accepted |
| `apdu_timeout_ms`, `apdu_retries` | 6000, 3 | 6000, 3 |
| `segmentation_supported`, `apdu_segment_timeout_ms` | `SEGMENTED_BOTH`, 5000 | the same |

The first two rows change what a peer may do to a program that moves from
an endpoint class and sets neither keyword. The migration note leads with
them. How a user asks for the old stance in one keyword is §14 Q3.

### 8.4 Removal of the endpoint classes

`BipEndpoint`, `ScEndpoint`, `MstpEndpoint` and `EndpointStatus` are removed
in the PR after `BACnetNode` lands (PR 12), with no alias. That PR moves the
Python tests (about 210 constructor calls), the docs and the website pages,
and `test_endpoint_stub_parity.py` becomes a node parity test. The flat
`BACnetClient(...)` and `BACnetServer(...)` constructors take the same
per-link classmethods in PR 13 (#2930), reusing the link keyword groups
`BACnetNode` defines, so Python users see one grammar.

## 9. Migration

### 9.1 Rust

```rust
// Before
let mut session = BipEndpointBuilder::new(interface, 47808, broadcast)
    .role(SessionRole::Both)
    .client_timers(3_000, 1)
    .database(db)
    .device(identity)
    .build_session()?
    .with_server(BACnetServer::generic_builder().policy(policy));
session.start().await?;
let tables = session.bvlc_tables();

// After
let node = Node::builder(BipLink::new(interface, 47808, broadcast))
    .device(identity)
    .database(db)
    .requests(RequestSettings::new().apdu_timeout(Duration::from_secs(3)).apdu_retries(1))
    .server(BACnetServer::generic_builder().policy(policy))
    .start()
    .await?;
let tables = node.link().bip.as_ref().map(|bip| bip.tables.clone());
```

| Before | After |
|---|---|
| `EndpointSession<T>`, `SessionExit` | `Node<T>`, `NodeExit` |
| `EndpointSession::new(transport, role, config)` | `Node::builder(Prebuilt(transport))` |
| `BipEndpointBuilder::new(i, p, b)`, `MstpEndpointBuilder::new(serial, station)` | `Node::builder(BipLink::new(i, p, b))`, `MstpLink::new(serial, station)`; link setters move to the link spec |
| `ScEndpointBuilder::new(vmac, uuid).connect_hub_session(hubs)` | `Node::builder(ScHubLink::new(hubs, vmac, uuid)).build()` |
| `build_hub_session(ws)`, `build_loopback_session(ws)` | `Node::builder(ScSocketLink::new(ws, vmac, uuid))` |
| `.role(SessionRole::Both)`, or no `role` call | `.device(identity)` |
| `.role(SessionRole::ClientOnly)` without a device | `.silent_client()` |
| `.role(SessionRole::ClientOnly)` with a device | `.device(identity)`: the node now serves it (§4.2) |
| `.role(SessionRole::ServerOnly)` | `.device(identity)`, or a standalone `BACnetServer` |
| `SessionConfig`'s timers, `client_timers(ms, n)`, `min_request_interval_ms(ms)` | `.requests(RequestSettings::new()..)` |
| `SessionConfig::queue_capacity`, `max_apdu_length` | `.queue_capacity(n)`, `.max_apdu_length(n)` |
| `with_server`, `with_database`, `with_source_audit_reporter`, `with_registered_network_port`, `with_device_storage_path` after `build_session()` | builder setters without `with_`, before `build()` |
| `build_session_wrapped(wrap)`, `connect_hub_session_wrapped(hubs, wrap)` | `.map_transport(wrap)` |
| `build_transport()` | `link.open().await?.transport` |
| `foreign_registration()`, `bvlc_tables()`, `mstp_diagnostics()`, `sc_link()` | `node.link()` |
| the three counter calls | `node.counters()` |
| `session_role()` | removed; `node.server().is_some()` |
| `StartedRouter::into_application_ports()` | `into_application_port()` and a node on it (§7) |

### 9.2 Python

```python
# Before
async with BipEndpoint(1001, port=47808, mutation_policy="permissive") as endpoint:
    endpoint.add_analog_value(1, "setpoint")
    client = await endpoint.client()
    value = await client.read_property("192.0.2.9:47808", oid, prop)

# After
node = BACnetNode.bip(1001, port=47808)
node.server.add_analog_value(1, "setpoint")
async with node:
    value = await node.client.read_property("192.0.2.9:47808", oid, prop)
```

| Before | After |
|---|---|
| `BipEndpoint(...)`, `ScEndpoint(...)`, `MstpEndpoint(...)` | `BACnetNode.bip(...)`, `.sc(...)`, `.mstp(...)` |
| `sc_hub=`, `sc_vmac=`, `mstp_mac=`, `mstp_baud=` and the like | `hub=`, `vmac=`, `mac=`, `baud=` inside the link's constructor |
| `await endpoint.client()`, `await endpoint.server()` | `node.client`, `node.server` |
| `endpoint.add_*(...)` | `node.server.add_*(...)` |
| `endpoint.read_bdt(...)`, `.read_fdt(...)`, `.frames()`, `.i_am_arrivals()`, `.foreign_registration()` | the same call on `node.client` |
| `endpoint.status()`, `.local_address()`, `.broadcast_i_am()` | the same call on the node; `EndpointStatus` becomes `NodeStatus` |
| no `mutation_policy`: read-only | permissive; ask for read-only explicitly (§14 Q3) |
| no `time_sync_policy`: off | accepted; pass a disabled policy to keep it off |
| `segmentation=`, `read_work_limit=` | `segmentation_supported=`, `rpm_max_result_elements=` |
| `BACnetClient(transport="router", router=r)` beside `BACnetServer(transport="router", router=r)` | `BACnetNode.router(r, device_instance)` |

## 10. Instruction counts

The baseline is the six node rows merged in #2976: `node-rp`, `node-wp` and
`node-rpm` on both runtimes, from `benchmarks/counts/src/bin/node_counts.rs`,
which sends the standalone rows' requests from one node's seated client to
another node's seated server. The six standalone rows stand beside them.

| PR | Expectation | Run |
|---|---|---|
| 4, shared types | `RequestSettings` in `ClientConfig` puts a `Duration` where `request_wait.rs:43` converts milliseconds on each request: equal or a few instructions lower on every row. The struct's layout changes, so it is measured, not assumed | `rp,wp,rpm,node`, `aim=none` |
| 5, `Node` and `NodeBuilder` | the same seats, classifier and coordinator under a new builder, and no code on the request path changes: every row within the current-thread floor (4 to 10 instructions) | the same; see below for the node rows |
| 6, rename | no code change | the build only |
| 7, router | not on a counted row; the `router` stress scenario is compared before and after | none |
| 10, `BACnetClient::stop(&self)` | the client's task handles move behind a lock that the request path must not read | `rp,wp,rpm,node`, `aim=none` |
| 14, builders | construction only, but `ClientConfig` and `ServerConfig` change shape again | the same |

**The node rows across PR 5.** One harness source, the candidate's, is
built against both trees (#2918), and `node_counts.rs` makes its nodes with
`BipEndpointBuilder` and `SessionRole` (`:186-193`), which PR 5 deletes. No
single source compiles against dev and against PR 5, and the script refuses
a compat setup for round-trip rows (`scripts/perf/perf_counts.py:861`). PR 5
therefore includes the harness change that lets each tree build the node
binary with its own way of making a node, the request loop staying one
source, and reports the node rows from that. The standalone rows are not
affected: PR 5 changes nothing `setup.rs` calls.

A rise on a gated row is attributed with `perf_counts.py attribute` before
anything else. The codegen lessons in the project notes apply to PRs 4 and
5: a refusal built inline in a small per-request function (#2817), a
`#[cold]` constructor inside a send future (#2820), a second caller of a hot
helper (#2913). The facade's refusals are all at build time, so none should
sit on a request path. The node rows are not expected to approach the
standalone rows: the seat's queue hop is the difference, and decision 6
accepts it.

## 11. Where `Node` lives

`Node` and `NodeBuilder` go into `bacnet-endpoint`, where `EndpointSession`
is: decision 2 keeps the crate names. `bacnet-endpoint-core` keeps the
seats, the ingress, the egress and the routing rule.

The sans-IO cores track changes what `bacnet-endpoint-core` holds. Its step
A1 moves the invoke-ID coordinator and the segmented-request receiver into
a new portable crate: about 1,740 of the crate's 4,900 non-test lines. What
stays is Tokio code that only `bacnet-endpoint` and the two seats use, and
that track's note proposes folding it into the facade's crate. For this
plan:

- the facade adds no public API to `bacnet-endpoint-core`; `Node`,
  `NodeBuilder` and `NodeCounters` are in `bacnet-endpoint`;
- a fold cannot be a plain move. `bacnet-client` and `bacnet-server` depend
  on `bacnet-endpoint-core` for the seat types, and `bacnet-endpoint`
  depends on both, so the seat types must sit below the client and the
  server, or each seat's half must move into its role's crate;
- step A1 must not overlap PRs 5 and 6, which own the endpoint files.

Whether to fold, and when, is §14 Q6.

## 12. PR sequence

PR 1 of the plan on #2617 (the node count rows) is merged as #2976. PRs 2
(stubtest and the `watch_*` units) and 3 (acceptance tests for #2050 and
#2405) do not depend on this note.

| PR | What | Deletes | After |
|---|---|---|---|
| 4 | `LinkSpec` with `BipLink`, `Bip6Link`, `ScHubLink`, `ScSocketLink`, `MstpLink`, `Prebuilt`; `RequestSettings` in the client's, the session's and the seat's configs ([request-settings.md](request-settings.md) §8) | the timer fields of `SessionConfig`, `ClientConfig`, `TsmConfig` and `NodeDevice`; the copied SC heartbeat check | this note |
| 5 | `Node`, `NodeBuilder`, `LinkHandles`, `NodeCounters`, `into_database`; the crate's examples and README | the three endpoint builders, `SessionRole`, `SessionConfig`, `EndpointSession::new` and its `with_*` methods, the per-link accessors, `coordinator()` | 4 |
| 6 | the mechanical rename across tests, the counts harness, examples, `docs/` and the website | the `EndpointSession` name; `session*.rs` file and module names | 5 |
| 7 | a node on the router's one application port; the split's tests moved onto it | `into_application_ports`, `RouterApplicationPorts`, `application_transactions.rs`, the `Side` split | 5 |
| 8, 9 | #2929: documented host modules | the eight `__endpoint_*` aliases (`crates/bacnet-server/src/server/mod.rs:363`, `:448-455`), `__endpoint_into_database` (`shutdown.rs:385`), the duplicated audit-notification literal, `ObjectDatabase`'s `*_internal` methods | 6 |
| 10 | `BACnetClient::stop(&self)` (#2637 item 1; it is `&mut self` at `crates/bacnet-client/src/client/lifecycle.rs:773`) | the TUI's shared-stop polling, the Python client's `Arc::get_mut` | |
| 11 | Python `BACnetNode` beside the endpoint classes, with `password_throttle` and the missing server keywords | nothing yet | 5, 10 |
| 12 | Python tests, docs and website moved to `BACnetNode` | `BipEndpoint`, `ScEndpoint`, `MstpEndpoint`, `EndpointStatus` and their modules | 11 |
| 13 | #2930: `BACnetClient` and `BACnetServer` per-link classmethods | the flat constructors' link keywords and `transport=` | 11 |
| 14 | #2928: `ClientBuilder<L>`, then `ServerBuilder<L>` ([request-settings.md](request-settings.md) §9) | the per-link client and server builders, `SeatedServerBuilder`, the link fields of `ClientConfig` and `ServerConfig` | 4, 6 |

PR 5 keeps the file names and the word "session" inside the crate so its
diff is the API change; PR 6 is then a rename a reviewer checks with a word
diff, and nothing else touches the endpoint files during it. PRs 7 and 11
run side by side after 5. Each PR that removes or renames public API
carries a `changelog.d` fragment marked Breaking and a `-migration.md`
fragment with its rows of §9.

## 13. Test strategy

- **PR 5 changes what no test asserts.** Every endpoint test is rebuilt on
  `NodeBuilder` in the same PR and passes with its assertions untouched,
  except tests that set `ServerOnly`, or `ClientOnly` with a device: the PR
  lists each with what it now asserts.
- **Builder tests** (`node_builder_tests.rs`): one per row of §4.2 and per
  refusal of §6; a refused build hands back the database as given; a
  refusal before the link starts leaves `can_start()` true.
- **One start test per link spec**, over the shared `TestTransport` where
  the link allows and over real loopback sockets where the existing tests
  already do (B/IP, B/IPv6, SC with the test PKI).
- **Lifecycle:** stop, `into_database`, and a second node serves the same
  objects; `start()` on a stopped node is `Lifecycle::Closed`; a drop
  without stop frees the B/IP port.
- **Router (PR 7):** the split's tests on one port; a confirmed request to
  the router's Device from each attached network; a COV notification to the
  node's client; both roles with timeouts above 60 seconds.
- **Python (PRs 11, 12):** the endpoint suite moved to `BACnetNode`; a test
  per default of §8.3 that asserts the raw reply PDU; a TypeError test per
  link for another link's keyword; a silent node has no `server` and
  answers no Who-Is.
- **Mutation checks**, reported in each PR: the neither-call refusal
  removed, the reserves swapped, and the server seat attached after the
  link's start each make their test fail.
- Paused time and the shared test transport throughout; no new
  `impl TransportPort`.

## 14. Open questions

Each is the maintainer's to decide. The recommended option is first.

**Q1. What server does a Rust node with a device run when `server(..)` is
not called?** Decision 4 settles Python ("one set of defaults everywhere")
and does not name Rust, where the decision of 2026-11-16 made the server
read-only without a builder.

1. *(Recommended)* The standalone default: what
   `BACnetServer::generic_builder()` builds, as Python's node now does.
   `read_only_server()` stays as a named stance to pass to `server(..)`.
   The 2026-11-16 default existed so that a 0.15.0 endpoint upgraded
   without code changes would not become writable. With the rename no
   endpoint program compiles unchanged, so the user is already in the code,
   and the migration note's first row tells them. One consequence: a
   source-audited node must then call `server(..)` with a policy that
   decides mutations, where today the read-only default passes that check.
2. Keep read-only as the Rust default. The Python binding then passes the
   permissive builder explicitly, and Rust and Python nodes differ by
   default.

**Q2. The name of the silent form.**

1. *(Recommended)* `silent_client()` in Rust and `silent=True` in Python:
   it says what a peer sees.
2. `client_only()` and `client_only=True`: closer to the old
   `SessionRole::ClientOnly`, but that role could carry a Device.
3. No flag, only a missing device: less to type, but a forgotten instance
   then makes a silent node, which decision 1 rules out.

**Q3. One keyword for the read-only stance in Python.**
`mutation_policy="deny_all"` is not the old endpoint default: it also denies
COV subscriptions, which the read-only server allows.

1. *(Recommended)* Add `mutation_policy="read_only"` to `BACnetNode` and
   `BACnetServer`, backed by `read_only_server()`'s policy, so the migration
   is one keyword plus a disabled `time_sync_policy`.
2. No new literal: the migration note gives a `MutationHandler` callable
   that allows the three subscription services.

**Q4. `node.client.stop()` in Python.** Today `client.stop()` on an endpoint
ends the client role alone, and `await endpoint.client()` then gives a fresh
one.

1. *(Recommended)* It raises RuntimeError, as `node.server.stop()` does: the
   node owns both lifecycles, and `node.client` is one object for the
   node's life.
2. It stops the client role, and `node.client` is a fresh object afterwards.
   An attribute that changes identity is surprising, and stopping one role
   has no user that this note found.

**Q5. The Python router's `application=` keyword** once the split is gone.

1. *(Recommended)* `application: bool = False`. `True` keeps the router's
   application entity for one stack: a `BACnetNode.router(router, ...)`, or
   a `BACnetClient` built with `router=`. `"client"` and
   `"client_and_server"` are removed, and `BACnetServer(router=...)` with
   them, with a migration row.
2. Keep the two strings as spellings of `True`: an option whose two values
   mean the same thing.

**Q6. Where `Node` lives once the cores track has taken the coordinator and
the segmented receiver out of `bacnet-endpoint-core`.**

1. *(Recommended)* Decide it in the 1.0 crate-naming pass that decision 2
   already defers to. Until then `Node` is in `bacnet-endpoint` and nothing
   public is added to `bacnet-endpoint-core`. A fold needs the seat types
   below the client and the server (§11), a dependency change best made
   once, with the rename.
2. Fold the remainder into `bacnet-endpoint` as part of step 5. That adds a
   crate move to PRs that already rename a type, before the cores track has
   removed what it will remove.
3. Keep `bacnet-endpoint-core` for good as the hosted seat crate.

### Not verified

- **Nothing was built.** The signatures were checked by reading the callers
  named in this note; no prototype was compiled.
- **`L::Peer` for source Audit bindings.** The session keeps B/IP bindings
  (socket addresses) apart from other links' (MACs). Whether one builder
  method over an associated peer type can feed both without changing
  `SourceRoutes` was not tried.
- **`map_transport`** against the Python crate's `AppTransport`: that the SC
  dial's future stays `Send` and within that crate's async depth (#2637
  item 5).
- **What a serving node answers to a ConfirmedCOVNotification while no
  client is attached.** Every serving node lists the client's services
  (§4.2); the classifier's path with an empty client seat was not traced,
  and PR 5's tests should pin it.
- **`into_database` after a clean stop.** `stop()`'s rustdoc says a stopped
  server has let go of its handle, except for settling handed to a task; in
  that case the call would return the node.
- **The counts** in §10 are predictions; none was measured. How the
  harness builds the node binary against a tree with `EndpointSession` and
  one with `Node` is stated as a need, not designed.
- **The Python figures** (about 210 constructor calls, 67 and 11 `add_*`
  methods) come from grep and include docstrings.
