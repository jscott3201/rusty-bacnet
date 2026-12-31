# Design: the node facade, `Node` and `BACnetNode` (#2617 step 5)

Status: **decided** (2026-12-06), except the one question in §14. It
builds on the decisions on #2617 listed in §2. Line references are to dev
at `3f9f6326f`; paths without a crate are in `crates/bacnet-endpoint/src/`.
BACnet references are clause numbers in ANSI/ASHRAE 135-2020. The shared
types this note builds on, `LinkSpec` and `RequestSettings`, are specified
in [request-settings.md](request-settings.md).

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

Three things change on the wire, each with a migration row (§9): a node
given a device and no server settings accepts writes and time
synchronization, where an endpoint refused both (§4.3, §8.3); a program that
was `ServerOnly` now states the client's services in its Device's
Protocol_Services_Supported (§4.2); and a `ClientOnly` session that carried
a device now serves it.

## 2. Decisions this note builds on

None is re-opened here.

**Maintainer, 2026-12-05 (#2617):** roles follow what is given, and a node
without a device must be asked for explicitly (1); the names are `Node` and
`NodeBuilder`, and the crates keep theirs (2); Python has per-link
constructors, flat server keywords that match `BACnetServer`, and
`node.client` and `node.server` as attributes (3), with `BACnetServer()`'s
defaults (4); `LinkSpec` and `RequestSettings` land first (5); the
standalone client and server keep their internals (6); the router's
`into_application_ports` is removed outright (7); source Audit's remaining
services are #2972 (8).

**Maintainer, 2026-12-06 (#2617):**

| Subject | Decision |
|---|---|
| A Rust node with a device and no `server(..)` | runs the standalone default, what `BACnetServer::generic_builder()` builds, as Python. `read_only_server()` stays as a stance to pass in. This replaces the read-only default of 2026-11-16 |
| The form without a device | `silent_client()` in Rust, `silent=True` in Python |
| Python read-only stance | a new literal, `mutation_policy="read_only"`, on `BACnetNode` and `BACnetServer` |
| `node.client.stop()` in Python | raises RuntimeError, as `node.server.stop()` does |
| The Python router's keyword | `application: bool`; the strings `"client"` and `"client_and_server"` and `BACnetServer(router=...)` are removed |
| The instruction-count gate | the facade PR is two PRs, and so is the builder reshape: the first adds the new builder and makes the old ones thin wrappers over it, the second moves the counts harness and deletes them (§10). The old API is on dev for one PR and in no release |

**Lead, 2026-12-06 (#2617):** the router PR lands after the Python
`BACnetNode` and carries the Python and website changes (§7); `Node` lives
in `bacnet-endpoint`, nothing public is added to `bacnet-endpoint-core`, and
its home after the cores track is decided in the 1.0 crate-naming pass
(§11); a Python node's restart keeps the endpoint classes' behaviour (§5).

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
| `with_server()`, `server()` | `session_server_seat.rs:161`, `:175` | the session owns the server; the free function `read_only_server()` (`:463`) builds the read-only stance |
| `BipEndpointBuilder` | `bip.rs:60` | `build_session` (`:338`), `build_session_wrapped` (`:352`) |
| `ScEndpointBuilder` | `sc.rs:67` | `build_loopback_session` (`:285`), `build_hub_session` (`:320`), `connect_hub_session` (`:371`, dials), its `_wrapped` form (`:389`) |
| `MstpEndpointBuilder<S>` | `mstp.rs:87` | `build_session` (`:394`), `build_session_wrapped` (`:406`) |
| Router application entity | `crates/bacnet-network/src/router/application.rs` | `into_application_port` (`:240`): one port; its two-port form went with PR 7 (§7) |
| Python endpoint classes | `crates/rusty-bacnet/src/endpoint/` (5,655 lines); stub `rusty_bacnet.pyi:11498`, `:11906`, `:12207` | 34 to 37 keywords each; `await endpoint.client()`, `await endpoint.server()` |

The three builders differ where they should not: `client_timers` is on
B/IP (`bip.rs:150`) and MS/TP (`mstp.rs:272`) and not on BACnet/SC;
`min_request_interval_ms` is written three times; a source Audit device
binding takes a socket address, a VMAC or a station number in three methods
of one name. There is no B/IPv6 builder.

Users of the surface, by grep over `.rs` files: 45 source and 33 test files
in `bacnet-endpoint`; in `rusty-bacnet`, 7 files import the crate and 5
name the API; `bacnet-integration-tests` (`endpoint_full_client.rs`,
`shared_endpoint.rs`, `shared_endpoint_source.rs`); the counts harness (two
constructions, `benchmarks/counts/src/bin/node_counts.rs:172-176` and
`:187-191`); 6 examples, 5 files in `docs/` and 5 website pages.
`SessionRole::Both` is written about 240 times, `ClientOnly` 194 and
`ServerOnly` 38. `ClientOnly` with a device (the source Audit shape, §4.2)
is in 38 files of `bacnet-endpoint`, 34 of them tests. The tools
(`bacnet-cli`, `bacnet-mcp`, `bacnet-ops`, `bacnet-tool`) never name
`EndpointSession`.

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

    // Source Audit, as today's with_source_audit_reporter and bindings;
    // the two routed bindings keep their signatures.
    pub fn source_audit_reporter(self, reporter: ObjectIdentifier) -> Self;
    pub fn source_audit_device_binding(self, device: ObjectIdentifier, peer: L::Peer) -> Self;

    // A binding's own transport type around the link's (§4.5).
    pub fn map_transport<U, F>(self, wrap: F) -> NodeBuilder<Mapped<L, F>>
    where
        U: TransportPort + 'static,
        F: FnOnce(L::Transport) -> U + Send;

    // Checks, opens the link (BACnet/SC dials) and returns an unstarted node.
    pub async fn build(self) -> Result<Node<L::Transport>, StartError>;
    // build() then Node::start().
    pub async fn start(self) -> Result<Node<L::Transport>, StartError>;
}

impl<T: TransportPort + 'static> Node<T> {
    // EndpointSession's methods, unchanged: start, stop, can_start,
    // is_running, client, client_with, server, identity, broadcast_i_am,
    // bip_local_address, active_leases, frames, write_audit_recipient,
    // report_device_reset_local. And:
    pub async fn stop(&mut self) -> Result<NodeExit, Error>;            // was SessionExit
    pub async fn into_database(self) -> Result<ObjectDatabase, Self>;   // §5
    pub fn link(&self) -> &LinkHandles;                                 // §4.4
    pub fn counters(&self) -> NodeCounters;                             // §4.5
}
```

Builder setters are bare names taking `self`
([request-settings.md](request-settings.md) §6). `frames`
(`session/frame_observation.rs:15`), `write_audit_recipient` and
`report_device_reset_local` (`source_profile.rs:50`, `:97`) act on a running
node and stay as they are. Removed from the type: `session_role()`, the
`#[doc(hidden)]` `coordinator()` (`session.rs:959`; tests reach it through
`test-support`), and the four per-link accessors, which move behind
`link()`.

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
  the application calls `client()`: today the seated server is told
  `client: matches!(role, Both)` (`session_server_seat.rs:191`), so a
  `ServerOnly` program that moves to `device()` states more services than
  it did. The server's share of the invoke-ID pool is at most 128, where a
  `ServerOnly` session could take all 256. A program that wants a server
  alone runs a standalone `BACnetServer`.
- **`ClientOnly` with a Device.** A session could carry an identity and a
  database and serve neither (the source Audit example at `session.rs:628`
  does). A node given a device serves it. Since the default server now
  accepts writes (§4.3), a source-audited node must pass `server(..)` with
  a policy that decides mutations; the check that requires one for `Both`
  today applies to every node with a reporter.

`server(..)` on a silent client, and `database`, `device_storage_path`,
`registered_network_port` or `source_audit_reporter` without a device, are
refused by `build()`: each would be accepted and then do nothing (#2886).

### 4.3 The server's settings

A node with a device always runs a full server. Without a `server(..)` call
it is the standalone default: what `BACnetServer::generic_builder()` builds,
so a Rust node, a Python node and a standalone server share one set of
defaults. `server(read_only_server())` is the stance an endpoint had without
a builder: writes and object changes refused, the COV subscription services
allowed, time synchronization off.

`server(builder)` takes what `with_server` takes: a `ServerBuilder<T>` with
no transport, database, registered Network Port or storage path of its own.
The checks in `check_server_builder` (`session_server_seat.rs:214`) and
`ServerBuilder::check_node`
(`crates/bacnet-server/src/server/server_seat.rs:340`) carry over; those
that need no link move from `start()` to `build()`.

When the server builder is reshaped (#2928, PRs 14a and 14b,
[request-settings.md](request-settings.md) §9.6) the argument becomes
`ServerBuilder<OnNode>`, from a constructor that cannot set those four
things, so the four refusals become compile errors and node users change
one constructor name. A settings type invented now only to avoid
that would be written twice.

### 4.4 One place for a link's own handles

The session has five `Option` fields filled by whichever builder made it
(`session.rs:446-453`) and an accessor for each; a session made with
`EndpointSession::new` has none. `LinkSpec::open` returns the transport with
a `LinkHandles` ([request-settings.md](request-settings.md) §3.1: the BVLC
status and table reader, the frame tap, the MS/TP diagnostics, the SC link
monitor), the node keeps it, and `Node::link()` borrows it. `Node::frames`
reads its tap from there. `map_transport` takes the handles before the
wrap, as `build_session_wrapped` does, so a wrapped node keeps them.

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
    .requests(RequestSettings::new().with_apdu_timeout(Duration::from_secs(2)).with_apdu_retries(0))
    .start()
    .await?;
let ops = bacnet_ops::Client::over(scanner.client()?);
```

A server that never asks is the first node with `client()` never called.
`client()` keeps returning an owned `BACnetClient<T>`, one at a time, since
`bacnet_ops::Client::over` takes it by value
(`crates/bacnet-ops/src/client/connect.rs:170`); `server()` keeps borrowing.

`Prebuilt::new(transport)` is the link spec for a transport the caller built
(a `LoopbackTransport`, the shared `TestTransport`, a router's application
port, and Ethernet, which has no builder anywhere today and gets no spec
until one is asked for) and replaces `EndpointSession::new`.

`map_transport` replaces the three `*_wrapped` methods. The Python crate
uses it to put every link behind its `AppTransport` enum
(`crates/rusty-bacnet/src/app_transport.rs:21`; its `Session` alias is at
`endpoint/running.rs:42`), so one `BACnetClient` class serves a node's
client and a standalone one. **It is called before `server(..)`.** A server
builder is typed by the transport it will run on, so one given first is a
`ServerBuilder<L::Transport>` and cannot become a `ServerBuilder<U>`.
`map_transport` on a builder that already holds server settings keeps the
call chain compiling and makes `build()` refuse, naming the order; the
Python crate already works in that order (`build_session_wrapped`, then
`with_server`, `crates/rusty-bacnet/src/endpoint/server_role.rs:116`). The
rule ends with PR 14a: the node then keeps a `ServerBuilder<OnNode>`, which
names no transport.

**"A node with one role" is a statement about the API** (decision 6). A
standalone client or server owns its transport and reads its own receive
queue; a role on a node reads a seat's queue that the node's classifier
fills, one more queue hop per request and per answer. Nothing in the facade
routes a standalone type through a node, and the docs say so where the ways
to run are compared: standalone is the lightest way to run one role, a node
the way to run both on one address.

**Counters.** `policy_counters()`, `client_seat_counters()` and `server_seat_counters()`
become one `counters() -> NodeCounters` with three public fields of today's
snapshot types (`PolicyCountersSnapshot` renamed `ClassifierCounters`), as
the Python `status()` already merges them.

## 5. Start, stop and restart

The lifecycle is `EndpointSession`'s, with the build step made uniform.

| Step | What happens | On refusal |
|---|---|---|
| `NodeBuilder::build()` | settings checked (request settings, queue capacity, the link spec against the identity, source Audit routes, the server builder's facts); the link opened: BACnet/SC dials its hub, no other link touches the network | `StartError` hands back the database as given |
| `Node::start()` | identity resolved against the link, the server's settings checked; then the link started, the server seat attached before the first request is classified, the registered port published, the server built, the roles started (`session_server_seat.rs:299`) | before the link starts the node keeps the database and `can_start()` is true; after, `StartError` hands it back and the node is closed |
| `Node::stop()` | the server first, then source Audit, dispatch, ingress and the link; one call, a live client included | the first error, once the teardown has finished |
| drop without stop | aborts the link at once; nothing graceful is sent | |

`build()` is async on every link so one signature covers the SC dial.
`NodeBuilder::start()` is the short form. The two-step form stays for a
caller that needs the unstarted node: to subscribe to `link().sc` events
before the first connection, or to correct a setting and retry with the
database kept.

**Restart.** A node starts once. A second `start()`, after a stop too,
returns `Error::State` with `Lifecycle::AlreadyStarted`, as today
(`session.rs:727`). To run again, build a new node; `into_database()`
carries the objects over. It gives the database of a stopped node once
every other handle has gone, reusing the hand-back a refused start performs
(`hand_back_database`, `session.rs:777`). A restartable `Node` is left out:
the SC dial, the registered port's reservation and the source Audit
installation each have an undo path only for a refused start.

A Python `BACnetNode` does restart, as the endpoint classes do: each
`start()` builds a new Rust node from the objects added to `node.server`
since the last start, and takes them; after `close()` the program adds its
objects again before the next `start()` (lead decision, 2026-12-14, as
`test_endpoint_server.py` and `test_endpoint.py` restart). A start refused
before the node runs gives them back. Values that peers wrote during the
earlier run are not carried over. Whether they should be is a follow-up
(§14), not part of the rename.

## 6. Errors

No new error type. `build()`, the builder's `start()` and `Node::start()`
return `StartError` (`crates/bacnet-server/src/server/start_error.rs:54`),
which carries the `Error` and, when it can, the database; a refused setting
is `Error::InvalidConfig(Refusal)` inside it, naming the setter to call.
`stop()`, `client()` and `broadcast_i_am()` return `Error`, with
`Error::State(Lifecycle::..)` for a call in the wrong state (#1833), as
today. Every refusal that needs no I/O happens in `build()`. Two checks
stay in `start()` because they need the opened or started link: the
identity resolved against the link's receive capacity, and target Audit's
recipient as the bound link sees it.

## 7. The router's application entity runs a node

A router gave its application entity out as one port for one stack, or as
two ports for a client and a server. The two-port form kept its own table
of requests and answers to send each APDU to the right side
(`application_transactions.rs`, the `Side` split in `application_feed.rs`),
with a rule that both stacks keep their timeouts under 60 seconds. That was
the node's classifier written a second time. Since PR 7 (#3191):

```rust
let started = BACnetRouter::start(ports, RouterOptions::new()).await?;
let (router, port, _controls) = started.into_application_port();
let mut node = Node::builder(Prebuilt::new(port)).device(identity).start().await?;
```

- `into_application_ports`, `RouterApplicationPorts`, the `Side` split and
  `application_transactions.rs` are gone, and the 60-second rule with
  them: the node's coordinator owns the invoke IDs. The reply plans
  (`application_replies.rs`) stay: any stack on the port answers through
  them, along the path a request came by.
- The node needs nothing new from the port. `RouterApplicationPort` reports
  the router's networks and links (`attached_networks`,
  `attached_data_links`), and the node already reads the links for the
  Protocol_Revision limit. The node's Device is the router's (Clause 6.1).
- The port has one queue now, which both roles depend on, so the node must
  never stop reading it: a server that stops reading fills its own seat, and
  the client's answers still arrive
  (`crates/bacnet-endpoint-core/src/endpoint_router_port_tests.rs`).
- One refusal is new. The port is on every one of the router's networks, so
  a link address names no one station there, and
  `NodeBuilder::source_audit_device_binding` is refused at build on it.
  `source_audit_routed_device_binding` binds a Device by its network.

**What Python adds.** A Rust program holds the port itself; a Python program
holds the router, so the rules of the port's life are the binding's:

- Each `start()` of a `BACnetRouter(..., application=True)` parks one port.
  The start of a node or of a client takes it, once: a second start, of any
  stack, raises RuntimeError and says to restart the router.
- A node's start takes the port where another link opens. What is refused or
  cancelled before that leaves the port parked. After it the port is spent,
  also when the start then fails: the objects come back, and the same node
  starts with them once the router has been restarted.
- A router has a Network Port per router port, so `.router` refuses the three
  keywords that describe a node's one Network Port, as `.mstp` does, and
  says to add each port to `node.server`.
- `local_address()` is the first router port's address, in the form its own
  link uses. A Python router has B/IP ports alone, so that is `"ip:port"`.
- `audit_device_bindings` takes routed addresses only, and `audit_recipient`
  a Device only. Both are refused at construction, before the port is
  touched.

**PR 7 landed after the Python `BACnetNode` (PR 11), in one PR with
everything that used what it deletes:**

- Rust: the tests that pinned behaviour on the split run on a node on the one
  port and are the PR's acceptance tests:
  `crates/bacnet-server/src/server/*router_app*_tests.rs`,
  `claim_on_router_tests.rs`, `claim_on_link_tests.rs`, and
  `crates/bacnet-integration-tests/tests/router_application_node.rs` with
  `router_application_node_roles.rs`. The feed's own tests
  (`application_feed_tests.rs`) keep what is left of it, its back-pressure.
- Python: `BACnetRouter(application=...)` is `application: bool = False`.
  `True` gives the application entity to one stack:
  `BACnetNode.router(router, ...)`, or a `BACnetClient.router(router, ...)`
  (#2930). The two strings and `BACnetServer(router=...)` are removed.
- Website: `website/src/content/docs/integrate/router.mdx` and
  `website/tests/unit/server-router.test.mjs`, so the PR's merge gate
  includes Docs validation.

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
    def router(cls, router: BACnetRouter, device_instance=None, *, silent=False, ...): ...  # §7

    client: BACnetClient            # always present
    server: BACnetServer | None     # None on a silent node

    # Properties, None on a silent node: device_instance, vendor_id, protocol_revision
    # Methods: start, close, async with, status, local_address, broadcast_i_am
```

The stub spells every keyword out; `...` stands for the groups in §8.2.
`BACnetNode(...)` itself raises TypeError naming the constructors. Exactly
one of `device_instance` and `silent=True` is given, or the constructor
raises ValueError.

Each constructor takes only its link's keywords, with no link prefix: inside
`.sc(...)` the keyword is `hub`. A keyword of another link is a TypeError from
Python itself. `BACnetClient` and `BACnetServer` read theirs from the same list
(`link_keywords!`, #2930).

`node.client` and `node.server` are attributes, the same two objects for
the node's life:

- `node.server` exists before start, so objects are added to it as on a
  standalone server (`node.server.add_analog_input(...)`), with all 67
  `add_*` methods `BACnetServer` has. The endpoint classes' own 11 go. They
  had one keyword the server's lacked, `present_value` on eight of the nine
  point builders; PR 12 adds it to `BACnetServer`'s, by keyword only.
- `node.client` is a `BACnetClient`. Its calls before `start()` and after
  `close()` raise `BacnetStateError`, as a stopped client's do.
- Both objects' own `start()` and `stop()` raise RuntimeError: the node
  starts and stops them. The server's already do on an endpoint.
- The endpoint classes' three read-only properties, `device_instance`,
  `vendor_id` and `protocol_revision`, stay on the node.
- Methods the endpoint classes duplicate from the client go: `read_bdt`,
  `read_fdt`, `frames`, `i_am_arrivals` and `foreign_registration` are
  `node.client`'s (`rusty_bacnet.pyi:8122`, `:8134`, `:7278`, `:7287`,
  `:8165`). `local_address()` stays on the node; the client has none.

### 8.2 Keywords

| Group | Keywords | Source |
|---|---|---|
| Link | per constructor | the endpoint classes' and `BACnetClient`'s link keywords, unprefixed |
| Node | `device_instance`, `silent`, `device_name`, `vendor_id`, `device_uuid`, `network_number`, `network_port_instance`, `registered_network_port`, `max_apdu`, `segmentation_supported`, `apdu_timeout_ms`, `apdu_retries`, `apdu_segment_timeout_ms`, `min_request_interval_ms`, `queue_capacity`, `protocol_revision`, `device_storage_path`, `source_audit_reporter`, `audit_recipient`, `audit_device_bindings` | the endpoint classes; `segmentation` takes `BACnetServer`'s name |
| Server | every non-link keyword of `BACnetServer.__init__` (`rusty_bacnet.pyi:8598`; the class is at `:8536`): `mutation_policy`, the DCC keywords, `reinit_password`, `password_throttle`, the admission limits, the service budgets, `cov_policy`, `time_sync_policy`, the clock keywords, `on_reinitialize`, `after_reinitialize` | `BACnetServer`, same names and defaults |
| Client | `accept_complex_ack_for_simple_services`, `write_policy`, `resolve_scope`, the watch keywords | `BACnetClient` |

This closes the list #1138's Python bullet left open (DCC settings,
admission limits, the other budgets, clock settings) and adds
`password_throttle`, which the endpoint classes never got. `read_work_limit`
goes: it is `rpm_max_result_elements`. Timers stay `_ms` integers
([request-settings.md](request-settings.md) §7). On a silent node a keyword
that describes a Device, and every Server keyword, raises ValueError.

`device_uuid` is a link keyword on `.sc`: required there, also with
`silent=True`, and the Device's UUID when there is one. The three
certificate-File keywords of `.sc` describe the Device's Network Port, so a
silent node refuses them. A node on MS/TP has no Network Port object, and one
on a router has one per router port, so `.mstp` and `.router` refuse the
keywords that describe one.

### 8.3 Defaults (decision 4)

| Setting | Endpoint classes today | `BACnetNode` |
|---|---|---|
| `mutation_policy` | `None`: read-only (writes, creates and deletes denied; COV subscriptions allowed) | `"permissive"`, as `BACnetServer()` |
| `time_sync_policy` | off unless given | `BACnetServer()`'s default: accepted |
| `apdu_timeout_ms`, `apdu_retries` | 6000, 3 | 6000, 3 |
| `segmentation_supported`, `apdu_segment_timeout_ms` | `SEGMENTED_BOTH`, 5000 | the same |

The first two rows change what a peer may do to a program that moves from
an endpoint class and sets neither keyword. The migration note leads with
them. `mutation_policy="read_only"`, new on `BACnetNode` and `BACnetServer`
in PR 11, is the policy of `read_only_server()`; with a disabled
`time_sync_policy` it is the old stance. `"deny_all"` is not: it refuses
the COV subscription services too.

### 8.4 Removal of the endpoint classes

`BipEndpoint`, `ScEndpoint`, `MstpEndpoint` and `EndpointStatus` are removed
in PR 12, with no alias. That PR moves the Python tests (about 210
constructor calls), the docs and the website pages, and
`test_endpoint_stub_parity.py` becomes a node parity test. `BACnetClient` and
`BACnetServer` then took the same per-link classmethods (#2930), from the one
list of each link's keywords `BACnetNode` reads, so Python users see one
grammar; the flat constructors are gone, with no alias.

#2930 settled the enum model too, in a pull request of its own after the
constructors. All 21 Python enumerations are `enum.IntEnum` classes, built at
import from the names in `bacnet-types` on one base; 15 of them were classes
whose members weren't ints. An argument that takes one of the 15 still takes
only a member of that class, and one that takes an enum or an int (`units`,
`polarity`, an error class and code pair) refuses a member of another class.
`docs/python-api.md`, "Enums", has the rules and the migration table.

## 9. Migration

### 9.1 Rust

| Before | After |
|---|---|
| a session with a device and no `with_server` call: read-only, time synchronization off | **the node accepts writes and time synchronization.** Pass `.server(read_only_server())` to keep the old stance |
| `EndpointSession<T>`, `SessionExit` | `Node<T>`, `NodeExit` |
| `EndpointSession::new(transport, role, config)` | `Node::builder(Prebuilt::new(transport))` |
| `BipEndpointBuilder::new(i, p, b)`, `MstpEndpointBuilder::new(serial, station)` | `Node::builder(BipLink::new(i, p, b))`, `MstpLink::new(serial, station)`; link setters move to the link spec |
| `ScEndpointBuilder::new(vmac, uuid).connect_hub_session(hubs)` | `Node::builder(ScHubLink::new(hubs, vmac, uuid)).build()` |
| `build_hub_session(ws)`, `build_loopback_session(ws)` | `Node::builder(ScSocketLink::new(ws, vmac, uuid))` |
| `.role(SessionRole::Both)`, or no `role` call | `.device(identity)` |
| `.role(SessionRole::ClientOnly)` without a device | `.silent_client()` |
| `.role(SessionRole::ClientOnly)` with a device | `.device(identity)`: the node now serves it; with a source Audit reporter, pass a `server(..)` whose policy decides mutations (§4.2) |
| `.role(SessionRole::ServerOnly)` | `.device(identity)`: the Device then lists the client's services (§4.2); or a standalone `BACnetServer` |
| `SessionConfig`'s timers, `client_timers(ms, n)`, `min_request_interval_ms(ms)` | `.requests(RequestSettings::new()..)` |
| `SessionConfig::queue_capacity`, `max_apdu_length` | `.queue_capacity(n)`, `.max_apdu_length(n)` |
| `SessionConfig::accept_complex_ack_for_simple_services` | `.accept_complex_ack_for_simple_services(bool)`: the legacy-device switch stays |
| `with_server`, `with_database`, `with_source_audit_reporter`, `with_registered_network_port`, `with_device_storage_path` after `build_session()` | builder setters without `with_`, before `build()` |
| `build_session_wrapped(wrap)`, `connect_hub_session_wrapped(hubs, wrap)` | `.map_transport(wrap)`, before `.server(..)` |
| `build_transport()` | `link.open_now(LinkNode::silent())?.transport` |
| `foreign_registration()`, `bvlc_tables()`, `mstp_diagnostics()`, `sc_link()` | `node.link()` |
| the three counter calls | `node.counters()` |
| `session_role()` | removed; `node.server().is_some()` |
| `StartedRouter::into_application_ports()` | `into_application_port()` and a node on it (§7) |

### 9.2 Python

| Before | After |
|---|---|
| no `mutation_policy`: read-only | **permissive.** Pass `mutation_policy="read_only"` to keep the old stance |
| no `time_sync_policy`: off | **accepted.** Pass a disabled policy to keep it off |
| `BipEndpoint(...)`, `ScEndpoint(...)`, `MstpEndpoint(...)` | `BACnetNode.bip(...)`, `.sc(...)`, `.mstp(...)` |
| `sc_hub=`, `sc_vmac=`, `mstp_mac=`, `mstp_baud=` and the like | `hub=`, `vmac=`, `mac=`, `baud=` inside the link's constructor |
| `ScEndpoint`'s `network_port_instance` default of 2 | 1, as on every link; pass 2 to keep it |
| `max_apdu` default of 480 on `MstpEndpoint`, 1476 elsewhere | not given, the link's own limit: 480 on MS/TP, 1476 there with `extended_frames=True` and on the other links |
| `await endpoint.client()`, `await endpoint.server()` | `node.client`, `node.server` |
| a client or server kept past `close()`: `state` `"closed"`, for good | `"not_running"`, and it works again once the node restarts |
| `client.stop()` on an endpoint's client, then a fresh `await endpoint.client()` | RuntimeError; the node stops both roles |
| `endpoint.add_*(...)` | `node.server.add_*(...)` |
| `add_audit_reporter(...)` needs `audit_level=` and `auditable_operations=` for every Reporter | only for the Reporter `source_audit_reporter` names; any other one given them is a `ValueError` |
| `source_audit_reporter=` without a `mutation_policy`; `BacnetError` at start for a Reporter never added | a `mutation_policy` that decides writes is required (`ValueError`); `ValueError` at start for the Reporter |
| `present_value=` on `endpoint.add_*(...)` | the same keyword on `node.server.add_*(...)`, new on eight `BACnetServer` builders in PR 12 |
| `endpoint.read_bdt(...)`, `.read_fdt(...)`, `.frames()`, `.i_am_arrivals()`, `.foreign_registration()` | the same call on `node.client` |
| a cancelled `endpoint.read_bdt(...)` or `.read_fdt(...)` frees its request at once | the same on `node.client` and on a standalone `BACnetClient`, since PR 12 |
| `ScEndpoint`'s `connection_events()`, `connection_status()`, `sc_peer_info()` | the same call on `node.client` |
| `endpoint.status()`, `.local_address()`, `.broadcast_i_am()`, the three properties | the same on the node; `EndpointStatus` becomes `NodeStatus` |
| `segmentation=`, `read_work_limit=` | `segmentation_supported=`, `rpm_max_result_elements=` |
| `BACnetRouter(application="client")`, `application="client_and_server"` | `application=True` |
| `BACnetServer(transport="router", router=r)`, alone or beside a `BACnetClient(transport="router", router=r)` | `BACnetNode.router(r, device_instance)`, with its objects on `node.server` and its requests from `node.client`; the router port's Network Ports from `node.server.add_bip_network_port(...)` |
| `BACnetClient(transport=...)`, `BACnetServer(1, transport=...)` | the link's constructor: `BACnetClient.sc(...)`, `BACnetServer.sc(1, ...)`, with the link keywords the node's constructor takes (#2930). On `.sc` neither takes the three certificate File keywords, and the client doesn't take `port_change_policy` and `certificate_storage` either |

## 10. Instruction counts

The baseline is the six node rows merged in #2976: `node-rp`, `node-wp` and
`node-rpm` on both runtimes, from `benchmarks/counts/src/bin/node_counts.rs`,
which sends the standalone rows' requests from one node's seated client to
another node's seated server. The six standalone rows stand beside them.

**The gate builds one harness source, the candidate's, against both trees**
(#2918), and refuses a compat setup for round-trip rows
(`scripts/perf/perf_counts.py:861`). The harness makes its nodes with
`BipEndpointBuilder`, `SessionRole`, `build_session` and `with_server`
(`node_counts.rs:172-176`, `:187-191`) and its standalone pair with the
server's and the client's `bip_builder()`
(`benchmarks/counts/src/setup.rs:60`, `:73`). A PR that deleted any of
those could not be compared with its base. So each change that replaces a
builder the harness calls is two PRs (decision of 2026-12-06):

| Step | Harness source | Builds against | What the comparison shows |
|---|---|---|---|
| 5a: `NodeBuilder` added; the old endpoint surface kept as thin wrappers over it | unchanged | dev (old internals) and 5a (old calls, new internals) | the cost of the facade's internals: the gate that matters |
| 5b: the harness moves to `NodeBuilder`; the wrappers are deleted | new | 5a and 5b, which both have `NodeBuilder` | that the harness change and the deletion moved nothing |
| 14a: `ClientBuilder<L>` and `ServerBuilder<L>` added; `bip_builder()` and the other per-link builders kept as thin wrappers | unchanged | dev and 14a | the cost of the reshaped configs and build path |
| 14b: the harness moves to `BACnetClient::builder`, `BACnetServer::builder` and `on_node()`; the wrappers are deleted | new | 14a and 14b | as 5b |

A wrapper is thin when it only translates its arguments and calls the new
builder: it holds no settings and no checks of its own, so the first PR of
each pair measures the code that stays. 14a has one exception, the old
server builder's conversion for a node
([request-settings.md](request-settings.md) §9.6), which runs at build.

Expectations, each run with `rp,wp,rpm,node` and `aim=none`:

- **PR 4:** `RequestSettings` in `ClientConfig` puts a `Duration` where
  `request_wait.rs:43` converts milliseconds on each request: equal or a
  few instructions lower on every row. The struct's layout changes, so it
  is measured, not assumed.
- **5a:** the same seats, classifier and coordinator under a new builder;
  every row within the current-thread floor (4 to 10 instructions).
- **5b, 14b:** no library code on a request path changes.
- **PR 10** (`BACnetClient::stop(&self)`): the client's task handles move
  behind one pointer, with no lock, which the request path doesn't read;
  the transaction state machine gains a `stopped` flag that only the cold
  refusal reads. The client struct shrinks by two pointers.
- **14a:** construction only, but `ClientConfig` and `ServerConfig` change
  shape again.
- PR 6 changes no code (the build only). PR 7 is on no counted row; the
  `router` stress scenario is compared before and after.

A rise on a gated row is attributed with `perf_counts.py attribute` before
anything else. The codegen lessons in the project notes apply to PRs 4, 5a
and 14a: a refusal built inline in a small per-request function (#2817), a
`#[cold]` constructor inside a send future (#2820), a second caller of a hot
helper (#2913). The facade's refusals are all at build time, so none should
sit on a request path. The node rows are not expected to approach the
standalone rows: the seat's queue hop is the difference, and decision 6
accepts it.

## 11. Where `Node` lives

`Node`, `NodeBuilder` and `NodeCounters` go into `bacnet-endpoint`, and the
facade adds no public API to `bacnet-endpoint-core`. The sans-IO cores
track's step A1 moves the invoke-ID coordinator and the segmented-request
receiver out of that crate (about 1,740 of its 4,900 non-test lines);
whether the Tokio remainder is then folded into the facade's crate is
decided in the 1.0 crate-naming pass (lead, 2026-12-06). A fold is not a
plain move: `bacnet-client` and `bacnet-server` depend on
`bacnet-endpoint-core` for the seat types, and `bacnet-endpoint` on both.
Step A1 must not overlap PRs 5a, 5b and 6, which own the endpoint files.

## 12. PR sequence

The numbers are the plan's on #2617, kept as names; the table is in landing
order. PR 1 (the node count rows) is merged as #2976. PRs 2 (stubtest and
the `watch_*` units) and 3 (acceptance tests for #2050 and #2405) do not
depend on this note. Each PR is green alone.

| PR | What | Deletes | Depends on |
|---|---|---|---|
| 4 | `LinkSpec` and the link specs; `RequestSettings` in the client's, the session's and the seat's configs ([request-settings.md](request-settings.md) §8). Breaking: public config fields change | the timer fields of `SessionConfig`, `ClientConfig`, `TsmConfig` and `NodeDevice`; the copied SC heartbeat check | this note |
| 5a | `Node` (the struct renamed in place), `NodeBuilder`, `LinkHandles` on the node, `NodeCounters`, `into_database`; builder and stance tests; the old surface as wrappers (below) | the bodies of the three endpoint builders; nothing public | 4 |
| 5b | everything that calls the wrappers moves to `NodeBuilder`: the crate's tests, examples and README, `bacnet-integration-tests`, the 7 `rusty-bacnet` files, the counts harness | the three endpoint builders, `SessionRole`, `SessionConfig`, the `EndpointSession` alias, `EndpointSession::new` and the `with_*` methods, the per-link accessors, `session_role()`, `coordinator()` | 5a |
| 6 | file and module names (`session*.rs`), "session" in rustdoc, `docs/` and the website; the three public renames `bacnet_endpoint::session` → `bacnet_endpoint::node`, `SessionExit` → `NodeExit` and `PolicyCountersSnapshot` → `ClassifierCounters` | the old file and module names | 5b |
| 8, 9 | #2929: documented host modules | the eight `__endpoint_*` aliases (`crates/bacnet-server/src/server/mod.rs:363`, `:448-455`), `__endpoint_into_database` (`shutdown.rs:385`), the duplicated audit-notification literal, `ObjectDatabase`'s `*_internal` methods | 6 |
| 10 | `BACnetClient::stop(&self)` (#2637 item 1; it is `&mut self` at `crates/bacnet-client/src/client/lifecycle.rs:773`) | the TUI's shared-stop polling, the Python client's `Arc::get_mut` | none |
| 11 | Python `BACnetNode` (`.bip`, `.ipv6`, `.sc`, `.mstp`) beside the endpoint classes; `mutation_policy="read_only"`; `password_throttle` and the missing server keywords | nothing yet | 2, 5b, 10 |
| 7 | a node on the router's one application port; `BACnetNode.router`; `application: bool`; the Python and website changes of §7 (Docs validation gate) | `into_application_ports`, `RouterApplicationPorts`, `application_transactions.rs`, the `Side` split; Python's two `application` strings and `BACnetServer(router=...)` | 5b, 11 |
| 12 | Python tests, docs and website moved to `BACnetNode` | `BipEndpoint`, `ScEndpoint`, `MstpEndpoint`, `EndpointStatus` and their modules | 7 (both edit the stub and the router tests) |
| 13 | #2930: `BACnetClient` and `BACnetServer` per-link classmethods; in a second pull request, one enum shape: all 21 classes are `IntEnum` | the flat constructors' link keywords and `transport=`; the 15 enum classes that weren't ints | 12 |
| 14a | #2928: `ClientBuilder<L>`, `ServerBuilder<L>`, `on_node()`, `ServiceBudgets`, the server's timers in `RequestSettings` with the two default changes, a node's TLS algorithms in its PICS ([request-settings.md](request-settings.md) §9); the per-link builders as wrappers | the link fields of `ClientConfig` and `ServerConfig`; the server's two timer fields; the seven budget fields; the old builders' own build paths; `SeatedServerBuilder`, `SeatedClientBuilder` | 13, 9c (#2929) |
| 14b | callers and the counts harness moved to the new builders | `BipClientBuilder`, `Bip6ClientBuilder`, `ScClientBuilder`, `BipServerBuilder`, `ScServerBuilder`, the generic builders over a transport; every `bip_builder()`, `bip6_builder()`, `sc_builder()` and `generic_builder()` | 14a |

**What 5a keeps, and for how long.** The harness names `EndpointSession`,
`BipEndpointBuilder` and `SessionRole`, so 5a keeps the whole old surface
compiling: the three builders, `EndpointSession::new` and the `with_*`
methods forward to `NodeBuilder`, and `pub type EndpointSession<T> =
Node<T>` is the one alias. No other alias for the name exists at any point,
and it goes in 5b with the wrappers; nothing of the old surface is in a
release. The wrappers must keep `ServerOnly`, and `ClientOnly` with a
device, working for one PR, which `NodeBuilder`'s public API refuses: they
set them through a crate-private field that 5b deletes. The wrappers pass
`read_only_server()` where a session had no builder, so no existing test
changes behaviour in 5a.

**Two refusals 5b can move from start to build.** While the crate-private
role field exists, a session made through the wrappers is checked at its
start as before, and 5a leaves two refusals there for every node: a
`registered_network_port` on an MS/TP or BACnet/SC link, and source Audit
bindings given without a reporter. Once 5b deletes the field, both can be
refused by `build()`, before the link is opened.

**Sizes.** 5a is the design: about the size of the three builders it
replaces (roughly 1,500 lines) plus tests. 5b is wide and mechanical: 78
files in `bacnet-endpoint`, about 470 `SessionRole` uses, and the 38 files
with `ClientOnly` and a device, which change what they are (they gain a
server with a deciding policy) and are listed in the PR one by one. #2972
edits `session_seat.rs` and stays out of 5a, 5b and 6: it lands before 5a
or after 6. PR 6 keeps its diff to names, so a reviewer checks it with a
word diff, and nothing else touches the endpoint files during it.

Each PR that removes or renames public API carries a `changelog.d` fragment
marked Breaking and a `-migration.md` fragment with its rows of §9. 5a adds
API and removes none; 5b carries the Rust rows.

## 13. Test strategy

- **5a changes no existing test:** the endpoint suite runs through the
  wrappers. New (`node_builder_tests.rs`): a test per row of §4.2 and per
  refusal of §6, the `map_transport` order refusal, a refused build handing
  back the database, a refusal before the link starts leaving `can_start()`
  true, and a start test per link spec (a B/IPv6 silent node takes a random
  VMAC, one with a device its instance's).
- **Both stances are pinned in 5a**, on raw reply PDUs: a node with a
  device and no `server(..)` accepts a WriteProperty and a time
  synchronization; with `server(read_only_server())` it refuses the write
  and accepts a SubscribeCOV, and its clock is not set.
- **5b moves tests without changing assertions**, except those that set
  `ServerOnly` or `ClientOnly` with a device: the PR lists each with what
  it now asserts.
- **Lifecycle:** stop, `into_database`, and a second node serves the same
  objects; `start()` on a stopped node is `AlreadyStarted`; a drop without
  stop frees the B/IP port.
- **Router (PR 7):** the split's tests on one port; a confirmed request to
  the router's Device from each attached network; a COV notification to the
  node's client; both roles with timeouts above 60 seconds.
- **Python (PRs 11, 12):** the endpoint suite moved to `BACnetNode`; a raw
  reply PDU test per default of §8.3 and for `mutation_policy="read_only"`;
  a TypeError test per link for another link's keyword; a silent node has
  no `server` and answers no Who-Is; `node.client.stop()` raises.
- **Mutation checks**, reported in each PR: the neither-call refusal
  removed, the reserves swapped, the default server made read-only, and the
  server seat attached after the link's start each make their test fail.
- Paused time and the shared test transport throughout; no new
  `impl TransportPort`.

## 14. Open questions

The six questions of the draft are decided (§2). One remains, and it
blocks nothing in this plan.

**Should a Python node's restart keep the values peers wrote?** Today a
restart builds from the objects the program adds again after `close()`,
and this plan keeps that (lead, 2026-12-06 and 2026-12-14).

1. *(Recommended)* A follow-up issue after PR 12: carrying the database
   over needs `into_database` to succeed on every stop path, which is not
   verified (below).
2. Carry it over in PR 11.

### Not verified

- **Nothing was built.** The signatures were checked by reading the callers
  named in this note; no prototype was compiled. That includes the 5a
  wrappers (in particular that a sync `build_session` can forward to the
  builder through a link's `open_now`,
  [request-settings.md](request-settings.md) §3.1).
- **`NodeBuilder::server` across 14a** was tried on 2026-12-23, on a reduced
  copy of the types. A parameter of `impl Into<ServerBuilder<OnNode>>` does
  not compile for the harness's call; a sealed trait generic over the
  link's transport does
  ([request-settings.md](request-settings.md) §9.6).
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
  and 5a's tests should pin it.
- **`into_database` after a clean stop:** `stop()`'s rustdoc says settling
  may be handed to a task that still holds the server's handle; the call
  would then return the node. What `client()` returns on a stopped node was
  not read either; the note keeps whatever it is.
- **The counts** in §10 are predictions; none was measured.
- **The sizes** in §12 and the Python figures (about 210 constructor calls,
  67 and 11 `add_*` methods) come from grep and include docstrings; the
  1,500 lines for 5a is an estimate from the three builders' files.
