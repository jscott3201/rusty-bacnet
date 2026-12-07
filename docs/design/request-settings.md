# Design: `LinkSpec`, `RequestSettings` and one builder per role (#2928)

Status: **draft for review** (2026-12-06). The maintainer decided on
2026-12-04 that this note is written now and the builders are reshaped after
#2617 step 5, and on 2026-12-05 that the two shared types land first, as a
small PR, so the node builder is written once on them. Sections 3 to 8 are
that PR ("PR 4" in [node-facade.md](node-facade.md) §12) in the detail it is
built from; §9 outlines the builder reshape that follows the facade. Open
questions are in §11. Line references are to dev at `3f9f6326f`; a path
beginning `client/` is in `crates/bacnet-client/src/`, one beginning
`server/` in `crates/bacnet-server/src/`, and one beginning `endpoint/` in
`crates/bacnet-endpoint/src/`. BACnet references are clause numbers in
ANSI/ASHRAE 135-2020.

## 1. Summary

Two things are written once per transport and once per layer today: how a
link is described, and how long a request waits. This note gives each one
type.

- **`LinkSpec`** is a trait with one implementation per link (`BipLink`,
  `Bip6Link`, `ScHubLink`, `ScSocketLink`, `MstpLink`, `Prebuilt`). A spec
  holds a link's settings, checks them without I/O, and opens the transport
  with its handles. `NodeBuilder<L>` is generic over it now; `ClientBuilder<L>`
  and `ServerBuilder<L>` follow (§9).
- **`RequestSettings`** holds the four timers a requester needs, as
  `Duration`, checked in one place. It is embedded wherever a request is
  made, in place of fields named `*_ms`.
- **`ServiceBudgets`** gathers the server's seven per-service budgets (§5).
  It lands with the server builder, not in PR 4.
- **Conventions** (§6): every builder and settings type is `#[must_use]`,
  and setters take one form.

Python keeps `_ms` integer keywords (§7); only Rust changes.

## 2. What exists today

**Timers, in milliseconds, repeated per layer:**

| Where | Fields | Default |
|---|---|---|
| `ClientConfig` (`client/client/mod.rs:126`) | `apdu_timeout_ms`, `apdu_retries`, `apdu_segment_timeout_ms: Option<u64>`, `min_request_interval_ms` | 6000, 3, none (the APDU timeout), 0 |
| `TsmConfig` (`client/tsm.rs:41`) | `apdu_segment_timeout_ms` | 6000 |
| `SessionConfig` (`endpoint/session.rs:197`) | `apdu_timeout_ms`, `apdu_retries`, `min_request_interval_ms` | 6000, 3, 0 |
| `NodeDevice` (`crates/bacnet-endpoint-core/src/seat.rs:402`) | `apdu_timeout_ms`, `apdu_retries` | from the session |
| `DeviceIdentity` (`crates/bacnet-objects/src/device_identity/mod.rs:37`) | `apdu_segment_timeout_ms` | 5000 |
| `ServerConfig` (`server/server/config.rs:82`, `:89`) | `cov_retry_timeout_ms`, `notification_retries`; `event_enrollment_interval_secs` | 3000, 3; 10 |

The request path converts on every request:
`client/client/request_wait.rs:43` and `:45` build two `Duration`s from
milliseconds, and `client/client/segmentation.rs:157` a third. The public
getter already returns a `Duration` (`BACnetClient::apdu_timeout`,
`client/client/lifecycle.rs:733`).

**Checks, spread out:** the client checks its segmentation, maximum APDU,
segment timeout and pacing interval in `validate_request_settings`
(`client/client/lifecycle.rs:17`) and its window in `validate_window`
(`:71`); the session checks pacing again with its own message
(`endpoint/session.rs:273`); a zero APDU
timeout is refused by the server for its own field and accepted by the
client and the session.

**Link settings, repeated per role:**

| Link | Client | Server | Endpoint |
|---|---|---|---|
| B/IP | `BipClientBuilder` (`client/client/mod.rs:334`), with the fields in `ClientConfig` | `BipServerBuilder` (`server/server/bip_builder.rs:21`), with the fields in `ServerConfig` | `BipEndpointBuilder` (`endpoint/bip.rs:60`) |
| B/IPv6 | `Bip6ClientBuilder` (`client/client/builder_bip6.rs:25`) | none | none |
| BACnet/SC | `ScClientBuilder` (`client/client/mod.rs:711`), six terminal methods (`client/client/builder_build.rs:237` to `:403`) | `ScServerBuilder` (`server/server/sc_builder.rs:33`) | `ScEndpointBuilder` (`endpoint/sc.rs:67`), over `ScHubDialer` |
| MS/TP | none (a transport is built by hand) | none | `MstpEndpointBuilder` (`endpoint/mstp.rs:87`) |

`ClientConfig` and `ServerConfig` each carry `interface`, `port`,
`broadcast_address`, `share_port_by_address` and `share_wildcard_port`,
which only the B/IP builders read. The client's nine request setters are
written four times (`client/client/builder_options.rs:3`, `:79`, `:175`,
`:284`). The
server's setters are written on up to three builders, and a miss is silent:
`discovery_policy` is on `ServerBuilder` and `BipServerBuilder` and not on
`ScServerBuilder`.

**Units and conventions:** the SC transport's timers are `with_*_ms`
(`crates/bacnet-transport/src/sc/config.rs:88` to `:107`) and
`ScHubDialer::connect_timeout_ms` beside `Duration` in the MS/TP link
settings (`endpoint/mstp.rs:94` to `:96`) and in `bacnet-ops`. No builder or config
type is `#[must_use]`. Setters come as bare names (the builders), `with_*`
(the session, `ClientOptions`, the transports) and `set_*` (`BipTransport`).

**One setting accepted and ignored:** `Bip6ClientBuilder` logs a warning
and carries on when `release_previous_bbmd` is set without a foreign-device
registration (`client/client/builder_build.rs:79`). A link spec refuses that (#2886).

## 3. `LinkSpec`

### 3.1 The trait

In `bacnet-transport`, module `link`, re-exported by `bacnet-client`,
`bacnet-server` and `bacnet-endpoint`. Every type it names is already in
that crate, and its features already gate the links.

```rust
/// One link's settings: checked without I/O, then opened into a transport.
pub trait LinkSpec: Send + Sized {
    /// The transport this link opens.
    type Transport: TransportPort + 'static;
    /// How a setting names one station on this link.
    type Peer;

    /// Every check that needs no I/O. `open` runs it first.
    fn validate(&self) -> Result<(), Error>;

    /// The unstarted transport and the handles taken from it. Only a
    /// BACnet/SC hub link touches the network here: it dials.
    fn open(self) -> impl Future<Output = Result<OpenLink<Self::Transport>, Error>> + Send;

    /// `peer` as a MAC on this link.
    fn peer_mac(peer: &Self::Peer) -> MacAddr;
}

#[non_exhaustive]
pub struct OpenLink<T> {
    pub transport: T,
    pub handles: LinkHandles,
}

/// What a link gives beside `TransportPort`. A field is `None` on a link
/// that has no such thing.
#[non_exhaustive]
#[derive(Clone, Default)]
pub struct LinkHandles {
    pub bip: Option<BipHandles>,       // BvlcClientStatus, BvlcTableReader
    pub frame_tap: Option<FrameTap>,
    pub mstp: Option<MstpDiagnostics>,
    pub sc: Option<ScLinkMonitor>,
}
```

It is a trait and not an enum so that a link keeps its concrete transport
type: `Node<BipTransport>`, not a node over `AnyTransport`. The counted rows
and every existing builder return concrete types, and a caller that wants
the erased type maps into it (`NodeBuilder::map_transport`, or
`AnyTransport::from`).

`open` is async for every link so that one signature covers the SC dial;
the other links return at once. `validate` exists apart from `open` so that
a builder can check the link beside its own settings and report the first
problem before anything is dialed, as `ScEndpointBuilder::validate_only`
does today.

### 3.2 The specs

Each is a `#[must_use]` struct with a `new` that takes what the link cannot
do without, and bare-name setters for the rest. Timers are `Duration`.

| Spec | `new` | Setters | `Transport` | `Peer` | Feature |
|---|---|---|---|---|---|
| `BipLink` | `(interface: Ipv4Addr, port: u16, broadcast: Ipv4Addr)` | `share_port_by_address`, `share_wildcard_port`, `mode(BipMode)`, `multicast`, `release_previous_bbmd`, `bbmd_resolver` | `BipTransport` | `SocketAddrV4` | none |
| `Bip6Link` | `(interface: Ipv6Addr, port: u16, device_instance: u32)` | `share_wildcard_port`, `foreign_device`, `release_previous_bbmd`, `bbmd_resolver` | `Bip6Transport` | `Bip6Vmac` (3 octets) | `ipv6` |
| `ScHubLink` | `(hubs: ScHubDialer, vmac: Vmac, device_uuid: [u8; 16])` | `heartbeat(interval, timeout)`, `reconnect(ScReconnectConfig)`, `npdu_admission_policy` | `ScTransport<TlsWebSocket>` | `Vmac` | `sc-tls` |
| `ScSocketLink<W>` | `(socket: W, vmac: Vmac, device_uuid: [u8; 16])` | `heartbeat`, `reconnect` | `ScTransport<W>` | `Vmac` | none |
| `MstpLink<S>` | `(serial: S, station: u8)` | `max_master`, `max_info_frames`, `baud_rate`, `extended_frames`, `usage_timeout`, `reply_timeout`, `transmit_latency_pad`, `execution_mode` | `MstpTransport<S>` | `u8` | none |
| `Prebuilt<T>` | `Prebuilt(transport)` | `handles(LinkHandles)` | `T` | `MacAddr` | none |

- `BipLink::open` is the body of `BipEndpointBuilder::build_transport`
  (`endpoint/bip.rs:296`), and takes the BVLC status, the
  table reader and the frame tap as `build_session_wrapped` does (`:352`).
- `Bip6Link` is new for the endpoint. Its `validate` refuses
  `release_previous_bbmd` without `foreign_device`.
- `ScHubLink` takes the dialer that exists
  (`crates/bacnet-transport/src/sc/connector.rs:170`), which holds the hub
  URLs, the TLS configuration and the connect timeout. Its heartbeat check
  is the transport's own, called, not copied.
- `ScSocketLink` is for a socket the caller connected: the loopback socket
  of the tests, or a TLS socket dialed by hand (`endpoint/sc.rs:285`,
  `:320`). It can
  reuse its socket after a loss but cannot dial again.
- `Prebuilt` is every other case: `LoopbackTransport`, the shared
  `TestTransport`, Ethernet, a router's application port. Its `validate`
  accepts, and its handles are empty unless given.
- A `Mapped<L, F>` adapter, made only by a builder's `map_transport`, opens
  `L` and passes the transport through `F`, keeping the handles.

A spec holds no request settings and no device settings. That is the line
that removes `interface`, `port` and the share flags from `ClientConfig` and
`ServerConfig` (§9).

## 4. `RequestSettings`

### 4.1 The type

In `bacnet-types`, module `request_settings`, re-exported from
`bacnet-client`, `bacnet-server` and `bacnet-endpoint`. It needs only
`core::time::Duration` and the crate's own `Error`, so it sits below every
crate that embeds it (§11 Q4).

```rust
/// How a requester waits: one value for a client, a node, or a server's
/// own requests.
#[must_use]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestSettings {
    apdu_timeout: Duration,
    apdu_retries: u8,
    segment_timeout: Option<Duration>,
    min_request_interval: Duration,
}

impl RequestSettings {
    /// The longest pacing interval: an hour.
    pub const MAX_MIN_REQUEST_INTERVAL: Duration = Duration::from_secs(3600);

    /// The defaults: 6 s, 3 retries, the APDU timeout as the segment
    /// timeout, no pacing.
    pub const fn new() -> Self;

    pub const fn apdu_timeout(self, timeout: Duration) -> Self;
    pub const fn apdu_retries(self, retries: u8) -> Self;
    pub const fn segment_timeout(self, timeout: Option<Duration>) -> Self;
    pub const fn min_request_interval(self, interval: Duration) -> Self;

    pub const fn get_apdu_timeout(&self) -> Duration;
    pub const fn get_apdu_retries(&self) -> u8;
    /// The segment timeout in force: the one set, or the APDU timeout.
    pub const fn get_segment_timeout(&self) -> Duration;
    pub const fn get_min_request_interval(&self) -> Duration;

    /// Every check, in one place. Each embedding calls it once, where it
    /// checks its settings today.
    pub fn validate(&self) -> Result<(), Error>;
}

impl Default for RequestSettings { /* new() */ }
```

Fields are private so that a value in a config has always come through the
setters, and so a field can be added without breaking a struct literal. The
getter names are §11 Q5.

### 4.2 Fields, defaults and checks

| Field | Default | Refused by `validate` | Replaces |
|---|---|---|---|
| `apdu_timeout` | 6 s | zero; a fraction of a millisecond; more than `u32::MAX` ms | `apdu_timeout_ms` |
| `apdu_retries` | 3 | nothing | `apdu_retries` |
| `segment_timeout` | `None`: the APDU timeout | `Some` of zero, of a fraction of a millisecond, or of more than `u32::MAX` ms | `apdu_segment_timeout_ms` |
| `min_request_interval` | zero: no pacing | more than an hour | `min_request_interval_ms`, `MAX_MIN_REQUEST_INTERVAL_MS` |

The defaults are the ones in force: the suggested APDU_Timeout and
Number_Of_APDU_Retries of Clauses 12.11.28 and 12.11.29, set for every
session on 2026-11-16.

Two checks are new. A zero APDU timeout is refused everywhere, where only
the server refuses it today: a request with one ends the instant it begins.
A timeout that is not a whole number of milliseconds is refused, not
rounded, because a Device states both timeouts in milliseconds and what it
states must be what it does.

The error is `Error::InvalidConfig(Refusal)`, as today, with one message
per field that names the setter and the range. No new error type: callers
match on `InvalidConfig` already, and a builder wraps it in its `StartError`
unchanged. The refusal is built in a `#[cold] #[inline(never)]` function,
since `validate` is called from start paths that sit near request code
(#2817).

### 4.3 What is not in it, and why

`max_apdu_length`, `segmentation`, `max_segments`, `proposed_window_size`
and `accept_complex_ack_for_simple_services` stay fields of `ClientConfig`.
The first three say what a device accepts, not how a requester waits: on a
node they come from the `DeviceIdentity`, and the server never reads the
client's. The last two are client behaviour with no second holder. Putting
them in would make `RequestSettings` a second `ClientConfig` (§11 Q3).

The server's periodic intervals (`event_enrollment_interval_secs`) and the
links' timers are not request settings; they become `Duration` where they
are (§9).

## 5. `ServiceBudgets`

`ServerConfig` has seven public budget fields
(`server/server/config.rs:18` to `:30`):
`get_alarm_summary_budget`, `get_enrollment_summary_budget`,
`atomic_read_file_budget`, `atomic_write_file_budget`, `read_range_budget`,
`get_event_information_budget` and `read_property_multiple_budget`. Each
has its own type with a `validate()`, and a setter on each of three
builders: 21 methods.

```rust
/// The work one request of each bounded service may ask of the server.
#[must_use]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServiceBudgets {
    pub read_property_multiple: ReadPropertyMultipleBudget,
    pub read_range: ReadRangeBudget,
    pub atomic_read_file: AtomicReadFileBudget,
    pub atomic_write_file: AtomicWriteFileBudget,
    pub get_alarm_summary: GetAlarmSummaryBudget,
    pub get_enrollment_summary: GetEnrollmentSummaryBudget,
    pub get_event_information: GetEventInformationBudget,
}

impl ServiceBudgets {
    pub fn read_property_multiple(self, budget: ReadPropertyMultipleBudget) -> Self;
    // ... one setter per field ...
    /// Each budget's own check, in field order.
    pub fn validate(&self) -> Result<(), Error>;
}
```

The seven budget types keep their fields and defaults. `ServerConfig` gets
one field, `budgets: ServiceBudgets`, and the builder one setter,
`budgets(ServiceBudgets)`. The seven per-budget builder setters go. Fields
are public here, unlike `RequestSettings`, because each is already a
checked type and a server reads them by name on the request path.

It lands with the server builder (PR 14), not in PR 4: nothing in the node
facade reads a budget, and the type touches 21 call sites in server tests.

## 6. Conventions

**`#[must_use]`.** Every builder and settings type carries it with a
message: `NodeBuilder`, `ClientBuilder`, `ServerBuilder`, each link spec,
`RequestSettings`, `ServiceBudgets`, `ClientOptions`. A chain whose result
is dropped is then a warning, and the workspace denies warnings. Methods
need no attribute of their own: a setter returns the `#[must_use]` type.

**One setter form.** A setter is the bare name of what it sets, takes
`self` by value and returns `Self`:

```rust
builder.apdu_timeout(Duration::from_secs(3))
```

- No `with_` and no `set_` on builders, link specs or settings types.
  `with_*` stays for value types that are not builders, where it reads as
  "this value, with that changed" (`DeviceIdentity::with_name`); `set_*`
  stays for `&mut self` methods on live objects (`BipTransport::set_mode`).
- A unit is never in a name. The type carries it: `Duration`, not
  `_ms` or `_secs`.
- A setter is infallible. What it is given is checked by the type's
  `validate`, once, at build. The one exception that exists,
  `ServerBuilder::device_binding`, which returns `Result`, stays until §9
  moves its check to build.
- A getter on a settings type that has a setter of the same name takes a
  `get_` prefix (§11 Q5). A built object's getters are bare
  (`BACnetClient::apdu_timeout`).

In PR 4 this applies to the new types and to what PR 4 touches. Existing
builders change in the PR that reshapes each (§9), not before: renaming
`ClientOptions::with_cov_channel_capacity` alone would break callers twice.

## 7. Python

Python keeps `_ms` integer keywords. Every timer in the bindings is an
integer of milliseconds once #2930's first part has moved `watch_lifetime`
and `watch_poll_interval`, and a `timedelta` grammar beside it would be a
second one.

| Python keyword | Becomes |
|---|---|
| `apdu_timeout_ms`, `apdu_retries`, `apdu_segment_timeout_ms`, `min_request_interval_ms` | one `RequestSettings`, built in the binding by `Duration::from_millis` |
| `sc_heartbeat_interval_ms`, `sc_heartbeat_timeout_ms`, `sc_connect_timeout_ms` | the SC link spec's `Duration`s |
| `mstp_*_ms` | the MS/TP link spec's `Duration`s |

A `RequestSettings` refusal reaches Python as `InvalidConfig` does today.
Its text names the Rust setter, so where a refusal is new (a zero timeout)
the binding checks first and names the Python keyword. No Python signature
changes in PR 4.

## 8. Where each lands in PR 4, config by config

PR 4 adds the two types and embeds `RequestSettings` on the node's path
only: the client, the session and the seat. The server's own timers and the
identity's segment timeout wait for PR 14, because moving them changes a
default (§11 Q1, Q2).

| Config | Today | After PR 4 | Notes |
|---|---|---|---|
| `ClientConfig` | `apdu_timeout_ms`, `apdu_retries`, `apdu_segment_timeout_ms`, `min_request_interval_ms` | `requests: RequestSettings` | the four fields go; defaults unchanged. `validate_request_settings` calls `requests.validate()` and keeps its other checks. `request_wait.rs` and `segmentation.rs` read `Duration`s |
| `TsmConfig` | `apdu_segment_timeout_ms: u64` | `segment_timeout: Duration` | filled from `requests.get_segment_timeout()` in `new_coordinated_tsm` (`client/client/mod.rs:270`) |
| `SessionConfig` | `apdu_timeout_ms`, `apdu_retries`, `min_request_interval_ms` | `requests: RequestSettings` | `SessionConfig::validate` loses its copy of the pacing check. The struct itself goes in PR 5 |
| `NodeDevice` | `apdu_timeout_ms`, `apdu_retries` | `apdu_timeout: Duration`, `apdu_retries` | the seated server turns it into its Device's two properties as today |
| Client builders (four) | `apdu_timeout_ms(u64)`, `apdu_retries(u8)`, `apdu_segment_timeout_ms(u64)`, `min_request_interval_ms(u64)` | unchanged signatures, writing into `requests` | reshaped once, in PR 14 |
| Endpoint builders (three) | `client_timers(ms, n)`, `min_request_interval_ms(ms)` | unchanged signatures, writing into `requests` | deleted in PR 5. The counts harness calls both kinds (`benchmarks/counts/src/setup.rs:77`, `src/bin/node_counts.rs:189`) and one harness source is built against dev and the candidate, so PR 4 changes no builder signature |
| `ScEndpointBuilder` | its own heartbeat range check | the transport's check, through `ScHubLink::validate` | the three endpoint builders build their transports through the link specs from PR 4 on, so the specs have real callers before PR 5 |
| `DeviceIdentity` | `apdu_segment_timeout_ms` | unchanged | PR 14 |
| `ServerConfig` | `cov_retry_timeout_ms`, `notification_retries` | unchanged | PR 14 |

**The segment timeout on a node, until PR 14.** A node has two holders: its
identity (5000 ms by default, the Device's APDU_Segment_Timeout) and now
its `RequestSettings`. The identity stays the source, as today. A node with
a device whose `requests` sets a segment timeout that differs from its
identity's is refused at build; unset, it takes the identity's. A silent
client has only its `requests`.

**Not in PR 4:** `ServiceBudgets`; any server setter; the transports' own
`with_*_ms` setters; `#[must_use]` on existing builders.

## 9. The builder reshape (#2928's build, PR 14)

Outline only; each half gets its own PR with its own counts run.

### 9.1 Client

```rust
#[must_use]
pub struct ClientBuilder<L: LinkSpec> { link: L, config: ClientConfig, options: ClientOptions }

impl BACnetClient {
    pub fn builder<L: LinkSpec>(link: L) -> ClientBuilder<L>;
}
impl<L: LinkSpec> ClientBuilder<L> {
    pub fn requests(self, settings: RequestSettings) -> Self;
    pub fn max_apdu_length(self, len: u16) -> Self;
    pub fn segmentation(self, segmentation: Segmentation) -> Self;
    // ... each client setter, once ...
    pub fn map_transport<U, F>(self, wrap: F) -> ClientBuilder<Mapped<L, F>>;
    pub async fn build(self) -> Result<BACnetClient<L::Transport>, Error>;
}
```

- `BipClientBuilder`, `Bip6ClientBuilder` and `ScClientBuilder` are
  deleted, with `bip_builder()`, `bip6_builder()`, `sc_builder()` and
  `generic_builder()`. `ClientBuilder<T>` over a transport becomes
  `ClientBuilder<Prebuilt<T>>`.
- The counts harness builds its standalone client with `bip_builder()`
  (`benchmarks/counts/src/setup.rs:77`), and one harness source is built
  against both trees. `perf_counts.py` refuses a compat setup for
  round-trip rows (`scripts/perf/perf_counts.py:861`), so this PR first
  settles how the standalone rows are compared across a change of the
  builder they are made with (§11, not verified).
- One `build()`. `build_any` and `build_into` become `map_transport`. The SC
  builder's `*_with_events` terminals go: the events come from
  `LinkHandles::sc`, which the built client keeps.
- `ClientConfig` loses `interface`, `port`, `broadcast_address` and the two
  share flags to `BipLink`.
- `ClientOptions::with_cov_channel_capacity` takes the bare form.
- `bacnet-ops`'s connect builders (`BipConnect` and the others,
  `crates/bacnet-ops/src/client/connect.rs:176`) wrap `ClientBuilder<L>`
  and keep their own surface.

### 9.2 Server

```rust
#[must_use]
pub struct ServerBuilder<L> { link: L, config: ServerConfig, /* db, bindings, clock */ }

impl BACnetServer {
    pub fn builder<L: LinkSpec>(link: L) -> ServerBuilder<L>;
    /// The settings of a server on a node's seat: no link, database,
    /// registered Network Port or storage path to set.
    pub fn on_node() -> ServerBuilder<OnNode>;
}
impl<L> ServerBuilder<L> {
    // Every policy, handler and budget setter, once, for every L.
    pub fn requests(self, settings: RequestSettings) -> Self;
    pub fn budgets(self, budgets: ServiceBudgets) -> Self;
}
impl<L: LinkSpec> ServerBuilder<L> {
    pub fn device(self, identity: DeviceIdentity) -> Self;
    pub fn database(self, db: ObjectDatabase) -> Self;
    pub fn registered_network_port(self, oid: ObjectIdentifier) -> Self;
    pub fn device_storage_path(self, path: impl Into<PathBuf>) -> Self;
    pub async fn build(self) -> Result<BACnetServer<L::Transport>, StartError>;
}
```

- `BipServerBuilder`, `ScServerBuilder` and `SeatedServerBuilder` are
  deleted. About 86 of the 106 builder methods are duplicates today; each
  setting is then written once, and `discovery_policy` cannot be missed on
  one link.
- `NodeBuilder::server` takes `ServerBuilder<OnNode>`. The four refusals in
  `check_server_builder` (a transport, a database, a registered port, a
  storage path on the builder) become unrepresentable, and
  `NodeBuilderFacts` (`server_seat.rs:382`) shrinks to what is left.
- `ServerConfig` loses its five link fields, gains `requests` and `budgets`,
  and `event_enrollment_interval_secs` becomes
  `event_enrollment_interval: Duration`.
- `cov_retry_timeout_ms` and `notification_retries` become
  `requests: RequestSettings` (§11 Q1), and the segment timeout moves from
  `DeviceIdentity` into it (§11 Q2), which ends the two-holder rule of §8.
- The transports' `with_*_ms` setters and `ScHubDialer::connect_timeout_ms`
  become `Duration` in the same PR as the builder that calls them.

### 9.3 Order

Client first: it is the smaller surface and the counted rows run through
it. Then the server with `ServiceBudgets`. PR 13 (the Python constructors,
[node-facade.md](node-facade.md) §12) can run beside either, since Python's
keywords do not change shape with the Rust builders.

## 10. Tests and counts

- **`RequestSettings`:** a test per row of §4.2 for the default, each
  refused value and each boundary (1 ms, one hour, an hour and 1 ms,
  `u32::MAX` ms); that `get_segment_timeout` follows the APDU timeout when
  unset; a `const` construction, so the setters stay `const fn`.
- **Link specs:** per spec, `validate` refuses what the builder it replaces
  refused, with the endpoint builders' existing refusal tests moved onto
  it; `open` gives the handles the `*_wrapped` methods took; `Bip6Link`
  refuses `release_previous_bbmd` without a registration.
- **Embedding:** the client's and the session's existing timeout, retry and
  pacing tests pass with their assertions untouched; a node whose
  `requests` and identity disagree on the segment timeout is refused.
- **Mutation checks**, reported in the PR: a zero timeout accepted makes
  its test fail; the segment timeout read from the wrong holder makes the
  node test fail; a spec's `validate` skipped by `open` makes that test
  fail.
- **Counts:** `perf-counts.yml` with `rp,wp,rpm,node` and `aim=none`.
  Expected: equal or a few instructions lower on each row, since three
  per-request conversions go. `ClientConfig`'s layout changes, so a rise is
  possible and is attributed before anything else. One harness, the
  candidate's, is built against both trees (#2918), and it sets its timers
  through `apdu_timeout_ms` and `client_timers`; PR 4 keeps both signatures
  for that reason (§8).
- **Gates beyond the usual:** `bacnet-types` without `std` and without
  `alloc` (clippy and nextest), since the new module is in that crate;
  `check-no-std.sh`; `check-default-features.sh` for the `link` module with
  each feature off.

## 11. Open questions

Each is the maintainer's to decide. The recommended option is first.

**Q1. The server's own request timeout when it moves into
`RequestSettings` (PR 14).** A standalone server sends its confirmed
notifications with `cov_retry_timeout_ms`, 3000 by default, while its Device
states an APDU_Timeout of 6000. On a node both are the node's 6000.

1. *(Recommended)* One value: the standalone server's `requests` defaults
   to `RequestSettings::new()` (6 s, 3 retries), drives its notifications
   and is what its Device states. A standalone server's notifications then
   wait 6 s where they waited 3 s, with a migration note; a site that wants
   3 s sets it and its Device says so.
2. Keep 3 s as the standalone server's default and have its Device state
   3 s. Behaviour is unchanged; the property a peer reads changes.
3. Keep the two apart, as today, under a server-only name. The Device goes
   on stating a timeout the server does not use.

**Q2. The default segment timeout once it has one holder (PR 14).** The
identity's default is 5000 ms; the standalone client's is its APDU timeout,
6000 ms.

1. *(Recommended)* `RequestSettings` defaults the segment timeout to 5 s
   for every holder, the value a Device built from an identity states
   today. A standalone client's default moves from 6 s to 5 s.
2. Keep "unset means the APDU timeout" everywhere. A default server or
   node then states 6000 where it states 5000 today.

**Q3. Whether the APDU capabilities join `RequestSettings`.** #2928 lists
the maximum APDU among the fields carried four times.

1. *(Recommended)* No (§4.3): `max_apdu_length`, `segmentation` and
   `max_segments` describe a device and stay with the identity, and with
   `ClientConfig` for a client that has none.
2. Yes: one struct for everything a request states. A node would then hold
   them twice, in its identity and its settings, with a refusal when they
   disagree.

**Q4. The home of `RequestSettings`.**

1. *(Recommended)* `bacnet-types`: every embedding crate already depends on
   it, and the type needs nothing else. The cores track's portable
   transaction crate, when it exists, takes its own time type and is fed
   from this one by the hosted layer.
2. `bacnet-endpoint-core`, beside the coordinator: closer in meaning, but
   that crate is the one the cores track empties.
3. `bacnet-transport`, beside `LinkSpec`: one import for both, but the
   timers are not a link's.

**Q5. Getter names on `RequestSettings`.** A setter and a getter cannot
share a name.

1. *(Recommended)* Bare setters and `get_` getters, so a chain reads as the
   builders do. Getters are read in few places, all internal to the stack.
2. `with_` setters and bare getters, as `DeviceIdentity` has. It makes
   `RequestSettings` the one settings type that breaks the setter form of
   §6.
3. Public fields and no getters. A struct literal then skips the setters,
   and a new field breaks every literal unless the type is
   `#[non_exhaustive]`, which forbids literals anyway.

### Not verified

- **Nothing was built**, and no count was taken. The count expectation in
  §10 is a prediction from the three conversions that go.
- **`Bip6Vmac` as `Bip6Link::Peer`.** The 3-octet VMAC type's name was not
  looked up, and source Audit bindings over B/IPv6 have no caller today.
- **`ScSocketLink` and `ScHubLink` sharing one heartbeat check** assumes
  the transport exposes its range check without a started transport; today
  it runs at `TransportPort::start`.
- **`const fn` setters** on a struct holding `Option<Duration>` are assumed
  to compile on the workspace's Rust 1.95.
- **That `Error::InvalidConfig` and `Refusal` are available in
  `bacnet-types` without `std`** was read from the enum (the variant has no
  `cfg`), not built.
- **The method counts** (86 of 106 server builder methods, 21 budget
  setters) are #2928's and a grep's; they were not recounted by hand.
- **How the counted rows are compared across PR 14.** The harness cannot
  call a builder that exists in only one of the two trees, and round-trip
  rows take no compat setup. Whether a compat setup that makes the same
  client is acceptable for them, or the script should build each tree's
  own harness, was not worked out.
- **The six terminal methods of `ScClientBuilder`** were read from
  signatures; which of them `bacnet-ops`, the CLI and the Python crate call
  was not traced, so §9.1's "events come from `LinkHandles::sc`" needs
  that check before PR 14.
