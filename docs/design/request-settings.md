# Design: `LinkSpec`, `RequestSettings` and one builder per role (#2928)

Status: **decided** (2026-12-06), except the one question in §11. The
maintainer decided on 2026-12-04 that this note is written now and the
builders are reshaped after #2617 step 5, and on 2026-12-05 that the two
shared types land first, so the node builder is written once on them.
Sections 3 to 8 are that PR ("PR 4" in [node-facade.md](node-facade.md)
§12) in the detail it is built from; §9 outlines the builder reshape that
follows the facade (PRs 14a and 14b). Line references are to dev at
`3f9f6326f`; a path beginning `client/` is in `crates/bacnet-client/src/`,
one beginning `server/` in `crates/bacnet-server/src/`, and one beginning
`endpoint/` in `crates/bacnet-endpoint/src/`. BACnet references are clause
numbers in ANSI/ASHRAE 135-2020.

## 1. Summary

Two things are written once per transport and once per layer today: how a
link is described, and how long a request waits. This note gives each one
type.

- **`LinkSpec`** is a trait with one implementation per link (`BipLink`,
  `Bip6Link`, `ScHubLink`, `ScSocketLink`, `MstpLink`, `Prebuilt`). A spec
  holds a link's settings, checks them without I/O against the node it will
  serve, and opens the transport with its handles. `NodeBuilder<L>` is
  generic over it first; `ClientBuilder<L>` and `ServerBuilder<L>` follow
  (§9).
- **`RequestSettings`** holds the four timers a requester needs, as
  `Duration`, checked in one place. It is embedded wherever a request is
  made, in place of fields named `*_ms`.
- **`ServiceBudgets`** gathers the server's seven per-service budgets (§5).
  It lands with the server builder, not in PR 4.
- **Conventions** (§6): every builder and settings type is `#[must_use]`,
  and setters take one form per kind of type.

Python keeps `_ms` integer keywords (§7); only Rust changes.

**Decisions this note builds on** (2026-12-06, on #2928 and #2617):

| Subject | Decision | By |
|---|---|---|
| The standalone server's own request timeout | one value, 6 s and 3 retries, which drives its confirmed notifications and is what its Device states; today they wait 3 s while the Device states 6000 | maintainer |
| The default segment timeout | 5 s for every holder; a standalone client's default moves from 6 s (its APDU timeout) to 5 s | maintainer |
| When those two land | with the builder reshape (14a), not with PR 4 | maintainer |
| The count gate across the reshape | two PRs, 14a and 14b ([node-facade.md](node-facade.md) §10) | maintainer |
| Home of `RequestSettings` | `bacnet-types` | lead |
| Its accessors | `with_*` setters and bare getters, as `DeviceIdentity` has | lead |
| APDU capabilities (max APDU, segmentation, max segments) | not in it: they describe a device and stay with the identity | lead |
| Its segment-timeout setter | takes a `Duration` from PR 4, so the default change in 14a changes no signature | lead |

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
(`endpoint/session.rs:273`); a zero APDU timeout is refused by the server
for its own field and accepted by the client and the session.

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
`:284`). The server's setters are written on up to three builders, and a
miss is silent: `discovery_policy` is on `ServerBuilder` and
`BipServerBuilder` and not on `ScServerBuilder`.

**A link is checked against the identity in the builder that holds both.**
The SC endpoint builder compares the identity's device UUID, and the VMAC of
any SC port the identity declares, with its own (`check_identity`,
`endpoint/sc.rs:407`). `Bip6Transport::new` takes `Option<u32>`
(`crates/bacnet-transport/src/bip6/port.rs:152`): a device instance to
derive the VMAC from, or none for a random one. Each endpoint builder
checks its source Audit bindings against something of the link's: the
broadcast address and port (`endpoint/bip.rs:400`), this station
(`endpoint/mstp.rs:416`), the VMAC (`endpoint/sc.rs:236`).

**Units and conventions:** the SC transport's timers are `with_*_ms`
(`crates/bacnet-transport/src/sc/config.rs:88` to `:107`) and
`ScHubDialer::connect_timeout_ms` beside `Duration` in the MS/TP link
settings (`endpoint/mstp.rs:94` to `:96`) and in `bacnet-ops`. No builder
or config type is `#[must_use]`. Setters come as bare names (the builders),
`with_*` (the session, `ClientOptions`, the transports, `DeviceIdentity`)
and `set_*` (`BipTransport`).

**One setting accepted and ignored:** `Bip6ClientBuilder` logs a warning
and carries on when `release_previous_bbmd` is set without a foreign-device
registration (`client/client/builder_build.rs:79`). A link spec refuses
that (#2886).

## 3. `LinkSpec`

### 3.1 The trait

In `bacnet-transport`, module `link`, re-exported by `bacnet-client`,
`bacnet-server` and `bacnet-endpoint`. Every type it names is in that crate
or in `bacnet-types`, and its features already gate the links.

```rust
/// One link's settings: checked without I/O, then opened into a transport.
/// Sealed: `Sealed` is a supertrait no other crate can name.
pub trait LinkSpec: Sealed + Send + Sized {
    /// The transport this link opens.
    type Transport: TransportPort + 'static;
    /// How a setting names one station on this link.
    type Peer;

    /// Every check that needs no I/O, the link's agreement with `node`
    /// included. `open` runs it first.
    fn validate(&self, node: LinkNode<'_>) -> Result<(), Error>;

    /// The unstarted transport and the handles taken from it. Only a
    /// BACnet/SC hub link touches the network here: it dials. The future
    /// borrows nothing of `node` (`use<Self>`).
    fn open(self, node: LinkNode<'_>)
        -> impl Future<Output = Result<OpenLink<Self::Transport>, Error>> + Send + use<Self>;

    /// What a source Audit binding on this link is checked against before
    /// the link is open. `None`: nothing to check until the link starts.
    fn binding_reference(&self) -> Option<Self::Peer>;

    /// `peer` as a MAC on this link.
    fn peer_mac(peer: &Self::Peer) -> MacAddr;
}

/// What a link may know of the node it will serve, as plain facts: the
/// identity type is above this crate. Fields are private, so one can be
/// added; a settings value, so `with_*` setters and bare getters (§6).
#[derive(Clone, Copy, Debug, Default)]
pub struct LinkNode<'a> { /* instance, UUID, port MACs */ }
impl<'a> LinkNode<'a> {
    /// A silent client, or a standalone client given no instance.
    pub const fn silent() -> Self;
    pub const fn device(instance: u32) -> Self;
    /// An all-zero UUID is one the identity does not state.
    pub const fn with_device_uuid(self, uuid: [u8; 16]) -> Self;
    /// The network type and MAC of each Network Port the identity declares.
    pub const fn with_port_macs(self, ports: &'a [(NetworkType, MacAddr)]) -> Self;
    pub const fn device_instance(&self) -> Option<u32>;
    pub fn device_uuid(&self) -> Option<[u8; 16]>;
    pub const fn port_macs(&self) -> &'a [(NetworkType, MacAddr)];
}

#[non_exhaustive]
pub struct OpenLink<T> {
    pub transport: T,
    pub handles: LinkHandles,
}

/// What a link gives beside `TransportPort`. A field is `None` on a link
/// that has no such thing.
#[non_exhaustive]
#[derive(Clone, Debug, Default)]
pub struct LinkHandles {
    pub bip: Option<BipHandles>,       // BvlcClientStatus, BvlcTableReader
    pub frame_tap: Option<FrameTap>,   // on every link that has a tap
    pub mstp: Option<MstpDiagnostics>,
    pub sc: Option<ScLinkMonitor>,
}
// with_bip, with_frame_tap, with_mstp, with_sc: for the owner of a
// Prebuilt transport, who cannot write a literal of a non_exhaustive type.
```

`LinkSpec`, the six specs, `LinkNode`, `OpenLink` and `LinkHandles` are
built (PR 4a) as `bacnet_transport::link`, and the three endpoint builders
open their transports through them. Two things this section named wait for
the PR that first uses them: the re-exports from `bacnet-client`,
`bacnet-server` and `bacnet-endpoint`, and the `Mapped<L, F>` adapter,
which is made only by a builder's `map_transport` (5a).

**Sealed (decision, lead, 2026-12-06).** Only the specs of
`bacnet_transport::link` implement `LinkSpec`, and only they make an
`OpenLink` (its constructor is crate-private). An application's own
transport goes through `Prebuilt`. Opening a sealed trait later breaks
nobody; sealing an open one would. `Mapped<L, F>` must implement the trait
and make an `OpenLink`, so it lives in `bacnet_transport::link` too, with a
public constructor that the builders' `map_transport` calls; nothing it
needs is above that crate (`L: LinkSpec`, `F: FnOnce(L::Transport) -> U`,
`U: TransportPort`).

**The future does not borrow the node.** `open` reads `node` before it
returns, and its return type says so (`use<Self>`: the node's lifetime is
not captured). A builder generic over the link can therefore fill a
`LinkNode` from a port list it holds locally and spawn `link.open(node)`.
Making `LinkNode` own its port list instead would cost an allocation per
build and take away `const` and `Copy`, for no gain once the capture is
stated; a test spawns the future of a node built from a local list.

It is a trait and not an enum so that a link keeps its concrete transport
type: `Node<BipTransport>`, not a node over `AnyTransport`. The counted rows
and every existing builder return concrete types, and a caller that wants
the erased type maps into it (`NodeBuilder::map_transport`).

**The node's facts.** A spec cannot name `DeviceIdentity`
(`bacnet-objects` is above `bacnet-transport`), so the builder that holds
both hands the spec a `LinkNode`. `NodeBuilder` fills it from its identity,
or passes `LinkNode::silent()` for a silent client; a standalone client
builder passes what it was given. That gives each link the checks its
endpoint builder makes today, in the spec:

| Link | Uses `node` for | Refuses in `validate` | `binding_reference` |
|---|---|---|---|
| `BipLink` | nothing | | the broadcast address and port |
| `Bip6Link` | `device_instance`: `Some` derives the VMAC from it, `None` takes a random one. The spec has no instance of its own, so a node's VMAC cannot disagree with its identity | | `None` |
| `ScHubLink`, `ScSocketLink` | `device_uuid`, and `port_macs` of the virtual network type with six octets | a UUID that is stated and differs from the spec's; SC ports declared and none with the spec's VMAC (the two refusals of `check_identity`) | the VMAC |
| `MstpLink` | nothing | | this station |
| `Prebuilt` | nothing | | `None` |

**Sync and async.** `open` is async so that one signature covers the SC
dial. Every other spec opens without waiting and has an inherent
`pub fn open_now(self, node: LinkNode<'_>) -> Result<OpenLink<T>, Error>`;
its `open` returns that result at once. `open_now` is public API, not a
bridge: it replaces the sync `build_transport()` methods, and it is how the
sync `build_session()` methods of the endpoint builders go through the
specs in PR 4 and stay sync as wrappers in 5a. `ScHubLink` has no
`open_now`; its callers (`connect_hub_session`) are async already.

`validate` exists apart from `open` so that a builder can check the link
beside its own settings and report the first problem before anything is
dialed, as `ScEndpointBuilder::validate_only` does today.

### 3.2 The specs

Each is a `#[must_use]` struct with a `new` that takes what the link cannot
do without, and bare-name setters for the rest. Timers are `Duration`.

| Spec | `new` | Setters | `Transport` | `Peer` | Feature |
|---|---|---|---|---|---|
| `BipLink` | `(interface: Ipv4Addr, port: u16, broadcast: Ipv4Addr)` | `share_port_by_address`, `share_wildcard_port`, `mode(BipMode)`, `multicast`, `release_previous_bbmd`, `bbmd_resolver` | `BipTransport` | `SocketAddrV4` | none |
| `Bip6Link` | `(interface: Ipv6Addr, port: u16)` | `share_wildcard_port`, `foreign_device`, `release_previous_bbmd`, `bbmd_resolver` | `Bip6Transport` | `Bip6Vmac` (3 octets) | `ipv6` |
| `ScHubLink` | `(hubs: ScHubDialer, vmac: Vmac, device_uuid: [u8; 16])` | `heartbeat(interval, timeout)`, `reconnect(ScReconnectConfig)`, `npdu_admission_policy` | `ScTransport<TlsWebSocket>` | `Vmac` | `sc-tls` |
| `ScSocketLink<W>` | `(socket: W, vmac: Vmac, device_uuid: [u8; 16])` | `heartbeat`, `connect_timeout`, `reconnect`, `npdu_admission_policy` | `ScTransport<W>` | `Vmac` | none |
| `MstpLink<S>` | `(serial: S, station: u8)`, or `from_config(serial, MstpConfig)` for a caller that holds a whole configuration (the endpoint builder), so a field added to `MstpConfig` cannot be left at a default there | `max_master`, `max_info_frames`, `baud_rate`, `extended_frames`, `usage_timeout`, `reply_timeout`, `transmit_latency_pad`, `execution_mode` | `MstpTransport<S>` | `u8` | none |
| `Prebuilt<T>` | `Prebuilt::new(transport)` | `handles(LinkHandles)` | `T` | `MacAddr` | none |

- `BipLink::open_now` is the body of `BipEndpointBuilder::build_transport`
  (`endpoint/bip.rs:296`), and takes the BVLC status, the table reader and
  the frame tap as `build_session_wrapped` does (`:352`).
- `Bip6Link` is new for the endpoint. Its `validate` refuses
  `release_previous_bbmd` without `foreign_device`.
- `ScHubLink` takes the dialer that exists
  (`crates/bacnet-transport/src/sc/connector.rs:170`), which holds the hub
  URLs, the TLS configuration and the connect timeout, and whose own
  checks `validate` calls. The heartbeat check is the transport's own,
  called, not copied; the two `Duration`s must be whole milliseconds,
  which is what the transport takes. `npdu_admission_policy` takes the
  transport's `ScNpduAdmissionPolicy`; `validate` calls the policy's own
  check and `open` applies it through the transport's two setters
  (`with_npdu_per_origin_limit`, `with_control_rate_limit`), as
  `ScClientBuilder::sc_settings` does, so the cutover of the client cannot
  drop it. The defaults are the transport's (its heartbeat constants and
  the policy's `Default`).
- `ScSocketLink` is for a socket the caller connected: the loopback socket
  of the tests, or a TLS socket dialed by hand (`endpoint/sc.rs:285`,
  `:320`). It can reuse its socket after a loss but cannot dial again.
- `Prebuilt` is every other case: `LoopbackTransport`, the shared
  `TestTransport`, Ethernet, a router's application port. It is a struct
  with private fields, not a tuple struct, so it can carry handles; its
  `validate` accepts, and its handles are empty unless given. It does not
  check that the transport is unstarted; a started one is refused by the
  `start()` its new owner makes.
- A `Mapped<L, F>` adapter, made only by a builder's `map_transport`, opens
  `L` and passes the transport through `F`, keeping the handles.

**Where a spec is stricter or looser than today's builders.** The endpoint
builders already open through the specs with their own checks first, so
nothing changed for them in PR 4a. Each later cutover PR lists the rows
that apply to it as Breaking notes with a migration line.

| Builder cut over | What changes when it opens through the spec |
|---|---|
| B/IP client and server builders (`BipLink`) | **Decision (lead, 2026-12-06):** at this cutover `BipLink` refuses `release_previous_bbmd` without a foreign-device mode, as `Bip6Link` does. Today the spec accepts it, because the endpoint builder does, and the transport warns and drops the flag; the flag is lost today anyway. PR 4a leaves `BipLink` as it is so the endpoint builder does not change |
| B/IPv6 client and server builders (`Bip6Link`) | stricter: `release_previous_bbmd` without `foreign_device` is refused; today it is accepted and dropped with a warning |
| Every SC builder | stricter: a heartbeat interval or timeout that is not whole milliseconds is refused (only reachable where the builder takes a `Duration`) |
| `ScServerBuilder` | stricter, all before the dial: the VMAC refusals (zero, broadcast), the heartbeat range check and the dialer's hub URL checks, which today surface only from the dial or from `start()`; the identity check (UUID, SC port VMAC), which it does not make today. Different: the dial goes through `ScHubDialer`, so it has the dialer's connect bound (10 s by default) and the reconnect path uses the dialer's connector, not the builder's own closure |
| `ScClientBuilder` | the VMAC refusal has the spec's text, and the order of refusals is the spec's (VMAC, UUID, reconnect, heartbeat, admission policy, identity, then the dialer); stricter: the heartbeat range check and the identity check now come before the dial |
| MS/TP builders | none: `MstpLink` runs `MstpConfig::validate` and the echo check, which the builders run |

For 5a: the endpoint's `check_identity` (`endpoint/sc.rs`) makes the same
two refusals as the SC specs' node check, and is removed there once the
builder's own refusal text is no longer pinned.

A spec holds no request settings and no device settings. That is the line
that removes `interface`, `port` and the share flags from `ClientConfig` and
`ServerConfig` (§9).

## 4. `RequestSettings`

### 4.1 The type

In `bacnet-types`, module `request_settings`, re-exported from
`bacnet-client` and `bacnet-endpoint` (PR 4b), and from `bacnet-server`
when its configuration first holds one (14a). It needs only
`core::time::Duration` and the crate's own `Error`, so it sits below every
crate that embeds it.

```rust
/// How a requester waits: one value for a client, a node, or a server's
/// own requests.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestSettings {
    apdu_timeout: Duration,
    apdu_retries: u8,
    segment_timeout: Option<Duration>,   // private: None is "not set"
    min_request_interval: Duration,
}

impl RequestSettings {
    /// The longest pacing interval: an hour.
    pub const MAX_MIN_REQUEST_INTERVAL: Duration = Duration::from_secs(3600);

    /// The defaults: 6 s, 3 retries, no pacing.
    pub const fn new() -> Self;

    pub const fn with_apdu_timeout(self, timeout: Duration) -> Self;
    pub const fn with_apdu_retries(self, retries: u8) -> Self;
    pub const fn with_segment_timeout(self, timeout: Duration) -> Self;
    pub const fn with_min_request_interval(self, interval: Duration) -> Self;

    pub const fn apdu_timeout(&self) -> Duration;
    pub const fn apdu_retries(&self) -> u8;
    /// The segment timeout in force.
    pub const fn segment_timeout(&self) -> Duration;
    pub const fn min_request_interval(&self) -> Duration;

    /// Every check, in one place. Each embedding calls it once, where it
    /// checks its settings today.
    pub fn validate(&self) -> Result<(), Error>;
}

impl Default for RequestSettings { /* new() */ }
```

Fields are private so that a value in a config has always come through the
setters, and so a field can be added without breaking a struct literal. It
is `Copy`: four small fields, read by value on the request path.

The segment timeout's public surface is a `Duration` in and a `Duration`
out. What an unset one means is private, so it can change without a
signature changing: in PR 4 it is the APDU timeout, as the client has
today; in 14a it becomes 5 s for every holder (decision of 2026-12-06). A
`segment_timeout_is_set()` serves the node's two-holder rule (§8) and goes
with it. It is `pub` and hidden from the docs, not crate-private as the
draft had it: the rule is checked in `bacnet-endpoint`, another crate.

### 4.2 Fields, defaults and checks

| Field | Default | Refused by `validate` | Replaces |
|---|---|---|---|
| `apdu_timeout` | 6 s | zero; a fraction of a millisecond; more than `u32::MAX` ms | `apdu_timeout_ms` |
| `apdu_retries` | 3 | nothing | `apdu_retries` |
| `segment_timeout` | PR 4: the APDU timeout. 14a: 5 s | when set: zero, a fraction of a millisecond, or more than `u32::MAX` ms | `apdu_segment_timeout_ms` |
| `min_request_interval` | zero: no pacing | more than an hour | `min_request_interval_ms`, `MAX_MIN_REQUEST_INTERVAL_MS` |

The defaults are the ones in force: the suggested APDU_Timeout and
Number_Of_APDU_Retries of Clauses 12.11.28 and 12.11.29, set for every
session on 2026-11-16.

**Three refusals are new**, each for both timeouts:

| Refused | Today | Why |
|---|---|---|
| zero | the server refuses it for its own field; the client and the session accept it | a request with a zero timeout ends the instant it begins |
| more than `u32::MAX` ms | accepted in a `u64` | a Device states both timeouts as unsigned 32-bit milliseconds |
| not a whole number of milliseconds | cannot be written | refused, not rounded: what a Device states must be what it does. Only a Rust caller passing a `Duration` can reach it |

The error is `Error::InvalidConfig(Refusal)`, as today. No new error type:
callers match on `InvalidConfig` already, and a builder wraps it in its
`StartError` unchanged. The refusal is built in a `#[cold]
#[inline(never)]` function, since `validate` is called from start paths
that sit near request code (#2817).

**What a user of a front end sees.** The message names the setting in
words and its range (`APDU timeout 0 ms: must be 1 ms to 4294967295 ms`,
`APDU segment timeout: must be a whole number of milliseconds`, `minimum
request interval 3600001 ms: must be at most 3600000 ms`), never a Rust
setter, so it reads correctly wherever it surfaces. A count is printed only
when it is whole: a timeout's fraction is refused before its range, and a
pacing interval over the hour by part of a millisecond is refused without
its count. Each front
end also checks at its own boundary, so the user is told which input to
change:

| Front end | Input | Check added in PR 4 |
|---|---|---|
| CLI | `--timeout` (`crates/bacnet-cli/src/args.rs:76-78`, a `u64`, default 6000) | a clap range of 1 to `u32::MAX`; clap's error names the flag. `--timeout 0` is accepted today |
| TUI profiles | `timeout_ms` (`crates/bacnet-cli/src/tui/profile/overrides.rs:17`) | the profile loader refuses the value with the profile's name and the field; a saved profile holding 0 is shown as invalid, not dropped |
| MCP | none of its own: `bacnet mcp serve` takes a saved profile's `timeout_ms` and the CLI's global `--timeout` | the profile loader's and the CLI's |
| Python | `apdu_timeout_ms`, `apdu_segment_timeout_ms` | the binding checks first and names the keyword (§7) |

### 4.3 What is not in it, and why

`max_apdu_length`, `segmentation`, `max_segments`, `proposed_window_size`
and `accept_complex_ack_for_simple_services` stay fields of `ClientConfig`.
The first three say what a device accepts, not how a requester waits: on a
node they come from the `DeviceIdentity`, and the server never reads the
client's (lead, 2026-12-06). The last two are client behaviour with no
second holder.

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
    pub fn with_read_property_multiple(self, budget: ReadPropertyMultipleBudget) -> Self;
    // ... one with_ setter per field ...
    /// Each budget's own check, in field order.
    pub fn validate(&self) -> Result<(), Error>;
}
```

The seven budget types keep their fields and defaults. `ServerConfig` gets
one field, `budgets: ServiceBudgets`, and the builder one setter,
`budgets(ServiceBudgets)`. The seven per-budget builder setters go. Fields
are public here, unlike `RequestSettings`, because each is already a
checked type and a server reads them by name on the request path.

It lands in 14a, not in PR 4: nothing in the node facade reads a budget,
and the type touches 21 call sites in server tests.

## 6. Conventions

**`#[must_use]`.** Every builder and settings type carries it with a
message: `NodeBuilder`, `ClientBuilder`, `ServerBuilder`, each link spec,
`RequestSettings`, `ServiceBudgets`, `ClientOptions`. A chain whose result
is dropped is then a warning, and the workspace denies warnings. Methods
need no attribute of their own: a setter returns the `#[must_use]` type.

**One setter form per kind of type.**

| Kind | Setter | Getter | Types |
|---|---|---|---|
| Builders and link specs: consumed by `build()` or `open()` | the bare name, `self` by value | none | `NodeBuilder`, `ClientBuilder`, `ServerBuilder`, the link specs |
| Settings values: kept, copied and read back | `with_*`, `self` by value | the bare name | `RequestSettings`, `ServiceBudgets`, `ClientOptions`, `DeviceIdentity` |
| Live objects | `set_*`, `&mut self` or `&self` | the bare name | `BipTransport::set_mode` |

```rust
builder.requests(RequestSettings::new().with_apdu_timeout(Duration::from_secs(3)))
```

- A unit is never in a name. The type carries it: `Duration`, not `_ms` or
  `_secs`.
- A setter is infallible. What it is given is checked by the type's
  `validate`, once, at build. The exceptions that exist
  (`ServerBuilder::device_binding`, `DeviceIdentity::with_max_apdu`) stay
  until the PR that reshapes each.

In PR 4 this applies to the new types and to what PR 4 touches. Existing
builders change in the PR that reshapes each (§9), not before.

## 7. Python

Python keeps `_ms` integer keywords. Every timer in the bindings is an
integer of milliseconds since #2930's first part moved `watch_lifetime` and
`watch_poll_interval` to `watch_lifetime_ms` and `watch_poll_interval_ms`,
and a `timedelta` grammar beside it would be a second one.

| Python keyword | Becomes |
|---|---|
| `apdu_timeout_ms`, `apdu_retries`, `apdu_segment_timeout_ms`, `min_request_interval_ms` | one `RequestSettings`, built in the binding by `Duration::from_millis` |
| `sc_heartbeat_interval_ms`, `sc_heartbeat_timeout_ms`, `sc_connect_timeout_ms` | the SC link spec's `Duration`s |
| `mstp_*_ms` | the MS/TP link spec's `Duration`s |

No Python signature changes in PR 4. Two of the new refusals are reachable
from an integer of milliseconds (zero, and more than `u32::MAX`); for both
the binding checks first and raises ValueError naming the keyword.

## 8. PR 4, config by config

PR 4 adds the two types and embeds `RequestSettings` on the node's path
only: the client, the session and the seat. The server's own timers and the
identity's segment timeout wait for 14a, because moving them changes two
defaults.

| Config | Today | After PR 4 | Notes |
|---|---|---|---|
| `ClientConfig` | `apdu_timeout_ms`, `apdu_retries`, `apdu_segment_timeout_ms`, `min_request_interval_ms` | `requests: RequestSettings` | the four public fields go; defaults unchanged. `validate_request_settings` calls `requests.validate()` and keeps its other checks. `request_wait.rs` and `segmentation.rs` read `Duration`s |
| `TsmConfig` | `apdu_segment_timeout_ms: u64` | `segment_timeout: Duration` | filled from `requests.segment_timeout()` in `new_coordinated_tsm` (`client/client/mod.rs:270`) |
| `SessionConfig` | `apdu_timeout_ms`, `apdu_retries`, `min_request_interval_ms` | `requests: RequestSettings` | `SessionConfig::validate` loses its copy of the pacing check and its message. The struct itself goes in 5b |
| `NodeDevice` | `apdu_timeout_ms`, `apdu_retries` | `apdu_timeout: Duration`, `apdu_retries` | the seated server turns it into its Device's two properties as today |
| Client builders (four) | `apdu_timeout_ms(u64)`, `apdu_retries(u8)`, `apdu_segment_timeout_ms(u64)`, `min_request_interval_ms(u64)` | unchanged signatures, writing into `requests` | reshaped once, in 14a |
| Endpoint builders (three) | `client_timers(ms, n)`, `min_request_interval_ms(ms)` | unchanged signatures, writing into `requests` | wrappers in 5a, deleted in 5b. The counts harness calls both kinds (`benchmarks/counts/src/setup.rs:77`, `src/bin/node_counts.rs:189`) and one harness source is built against dev and the candidate, so PR 4 changes no builder signature |
| Endpoint builders' transports | built inline; the SC builder has its own heartbeat range check and `check_identity` | through the link specs: `open_now` for B/IP, MS/TP and the SC socket forms, `open().await` in `connect_hub_session`; each builder fills `LinkNode` from its identity | the specs have real callers before 5a, and `build_session()` stays sync |
| `DeviceIdentity` | `apdu_segment_timeout_ms` | unchanged | 14a |
| `ServerConfig` | `cov_retry_timeout_ms`, `notification_retries` | unchanged | 14a |

**The segment timeout on a node, until 14a.** A node has two holders: its
identity (5000 ms by default, the Device's APDU_Segment_Timeout) and now
its `RequestSettings`. The identity stays the source, as today. A node with
a device whose `requests` sets a segment timeout that differs from its
identity's is refused at build; unset, it takes the identity's. A silent
client has only its `requests`.

**Not in PR 4:** `ServiceBudgets`; any server setter; the transports' own
`with_*_ms` setters; `#[must_use]` on existing builders.

**Built (PR 4b).** The table above is on the branch as written, with these
details settled in the build:

- `apply_segmentation` (`endpoint/identity.rs`) replaces whatever segment
  timeout a client's settings held and keeps every other setting as it is:
  the identity's when the Device segments, none when it does not
  (`without_segment_timeout`, hidden from the docs beside
  `segment_timeout_is_set`, both gone with the second holder in 14a). The
  two-holder refusal is made at the
  session's start, before the identity is prepared, so a refused session
  can be corrected and started again.
- `NodeDevice` keeps a `Duration` and gives the seated server the
  milliseconds through `apdu_timeout_ms()`.
- The wait for an answer reads the APDU timeout and the retries as kept;
  four segment timeouts are worked out only once an answer is segmented,
  not for every request.
- The profile's own `validate` refuses a `timeout_ms` out of range with
  the field's name, beside its pacing check, and the loader names the
  profile in front of whatever `validate` refuses; Python checks
  `apdu_timeout_ms` on `BACnetClient`, `BipEndpoint` and `MstpEndpoint`
  (its segment keyword goes to the identity, which is 14a's).
- `ScSocketLink` gained `connect_timeout`, so a client cut over on the
  socket path keeps its handshake bound; `ScHubLink` needs none, because
  the dialer sets the transport's from its own.
- The counts harness needed no change: it calls only builder setters.

### 8.1 Size and breaks

PR 4 is neither small nor compatible. It changes no builder signature, but
the configs it reshapes are public and written as struct literals:

| What | Where, by grep over `.rs` files |
|---|---|
| `ClientConfig { .. }` literals | 49 files: 31 in `bacnet-client`, 5 each in `bacnet-cli` and `bacnet-ops`, 4 in `bacnet-endpoint`, 2 in `bacnet-integration-tests`, 1 each in `bacnet-mcp` and `bacnet-tool` |
| `SessionConfig { .. }` literals | 40, in 24 files |
| files that write one of the four timer fields by name | about 80 across `bacnet-client` (29), `bacnet-endpoint` (19), `rusty-bacnet` (11), `bacnet-cli` (5), `bacnet-ops` (5) and six more crates; a few of those are `DeviceIdentity`'s, which does not change |
| `MAX_MIN_REQUEST_INTERVAL_MS` | 18 uses |

A literal that sets no timer and ends in `..Default::default()` compiles
unchanged; one that names a timer field changes. The breaks, each a row of
the PR's `-migration.md` fragment:

| Before | After |
|---|---|
| `ClientConfig { apdu_timeout_ms: 3000, apdu_retries: 1, .. }` | `ClientConfig { requests: RequestSettings::new().with_apdu_timeout(Duration::from_secs(3)).with_apdu_retries(1), .. }` |
| `ClientConfig::apdu_segment_timeout_ms: Option<u64>` | `requests.with_segment_timeout(..)`; unset behaves as before |
| `SessionConfig`'s `apdu_timeout_ms`, `apdu_retries`, `min_request_interval_ms` | `SessionConfig::requests` |
| `TsmConfig::apdu_segment_timeout_ms`, `NodeDevice::apdu_timeout_ms` | `Duration` fields without the unit |
| `MAX_MIN_REQUEST_INTERVAL_MS` | `RequestSettings::MAX_MIN_REQUEST_INTERVAL` |
| a zero APDU or segment timeout, or one above `u32::MAX` ms | refused at build (§4.2) |
| `--timeout 0`, a profile with `timeout_ms = 0` | refused by the CLI and the profile loader |
| the session's pacing message, `endpoint session min-request-interval .. ms is more than .. ms` | the one message of `RequestSettings` |

The link half (the specs, and the endpoint builders opening through them)
adds API and breaks nothing. Whether the two halves are one PR is §11.

## 9. The builder reshape (#2928's build, PRs 14a and 14b)

Outline only. The reshape is two PRs for the count gate, as the facade is
([node-facade.md](node-facade.md) §10): the counts harness builds its
standalone pair with the server's and the client's `bip_builder()`
(`benchmarks/counts/src/setup.rs:60`, `:73`), and one harness source is
built against both trees.

- **14a** adds `ClientBuilder<L>` and `ServerBuilder<L>`, moves the configs
  onto them, and keeps every per-link builder and constructor as a thin
  wrapper that translates its arguments and calls the new builder. The
  harness is unchanged, so the gate compares the new build path and config
  layout with dev's. The two default changes land here. So does
  `bacnet-ops`'s `apdu_timeout(Duration)`
  (`crates/bacnet-ops/src/client/connect.rs`), which predates PR 4 and cuts
  its argument to whole milliseconds, so half a millisecond is refused as
  "APDU timeout 0 ms": it hands the `Duration` over as given once the
  builders take one, and the fraction is refused as a fraction. Also
  open for 14a: `Store::save` returns `validate()`'s errors and the 64 KiB
  refusal without the profile's name, unlike `load`.
- **14b** moves the harness and every caller to the new builders and
  deletes the wrappers. The old builders are on dev for one PR and in no
  release.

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
    pub fn device_instance(self, instance: u32) -> Self;   // LinkNode, for B/IPv6
    // ... each client setter, once ...
    pub fn map_transport<U, F>(self, wrap: F) -> ClientBuilder<Mapped<L, F>>;
    pub async fn build(self) -> Result<BACnetClient<L::Transport>, Error>;
}
```

- Deleted in 14b: `BipClientBuilder`, `Bip6ClientBuilder` and
  `ScClientBuilder`, with `bip_builder()`, `bip6_builder()`, `sc_builder()`
  and `generic_builder()`. `ClientBuilder<T>` over a transport becomes
  `ClientBuilder<Prebuilt<T>>`.
- One `build()`. `build_any` and `build_into` become `map_transport`. The SC
  builder's `*_with_events` terminals go: the events come from
  `LinkHandles::sc`, which the built client keeps.
- `ClientConfig` loses `interface`, `port`, `broadcast_address` and the two
  share flags to `BipLink`.
- A standalone client's default segment timeout moves from its APDU timeout
  (6 s) to 5 s, with a migration row; an explicit setting still wins.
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

- Deleted in 14b: `BipServerBuilder`, `ScServerBuilder` and
  `SeatedServerBuilder`, with the server's `bip_builder()`, `sc_builder()`
  and `generic_builder()`. About 86 of the 106 builder methods are
  duplicates today; each setting is then written once, and
  `discovery_policy` cannot be missed on one link.
- `NodeBuilder::server` takes `ServerBuilder<OnNode>`. The four refusals in
  `check_server_builder` (a transport, a database, a registered port, a
  storage path on the builder) become unrepresentable,
  `NodeBuilderFacts` (`server_seat.rs:382`) shrinks to what is left, and
  `NodeBuilder::map_transport` no longer has to come before `server(..)`.
- `ServerConfig` loses its five link fields, gains `requests` and `budgets`,
  and `event_enrollment_interval_secs` becomes
  `event_enrollment_interval: Duration`.
- **The server's request timeout.** `cov_retry_timeout_ms` and
  `notification_retries` become `requests: RequestSettings`, defaulting to
  6 s and 3 retries. A standalone server's confirmed notifications then
  wait 6 s where they waited 3 s, and its Device states the value in use.
  Migration row: a site that wants 3 s sets it, and its Device then says
  3000.
- **The segment timeout** moves from `DeviceIdentity` into
  `RequestSettings` with a default of 5 s, so no served Device changes what
  it states, and the two-holder rule of §8 ends.
  `DeviceIdentity::with_apdu_segment_timeout_ms` goes.
- The transports' `with_*_ms` setters and `ScHubDialer::connect_timeout_ms`
  become `Duration` in the same PR as the builder that calls them.

### 9.3 Order

Within 14a the client comes first, as its own commit: it is the smaller
surface and the counted rows run through it. Then the server with
`ServiceBudgets`. PR 13 (the Python constructors,
[node-facade.md](node-facade.md) §12) lands before 14a; Python's keywords
do not change shape with the Rust builders.

## 10. Tests and counts

- **`RequestSettings`:** a test per row of §4.2 for the default, each
  refused value and each boundary (1 ms, one hour, an hour and 1 ms,
  `u32::MAX` ms and one more); that `segment_timeout()` follows the APDU
  timeout when unset; a `const` construction, so the setters stay
  `const fn`.
- **Link specs:** per spec, `validate` refuses what the builder it replaces
  refused, with the endpoint builders' existing refusal tests moved onto
  it; the two SC identity refusals through `LinkNode`; a `Bip6Link` opened
  with and without an instance; `open` gives the handles the `*_wrapped`
  methods took; `Bip6Link` refuses `release_previous_bbmd` without a
  registration.
- **Embedding:** the client's and the session's existing timeout, retry and
  pacing tests pass with their assertions untouched, except those that pin
  a message that changes: `endpoint/client_pacing_tests.rs:293` pins the
  session's pacing text and takes the new one. A node whose `requests` and
  identity disagree on the segment timeout is refused.
- **Front ends:** `--timeout 0` is refused by clap naming the flag; a
  profile with a zero timeout is refused naming the profile and field; the
  Python suite asserts ValueError naming the keyword.
- **Mutation checks**, reported in the PR: a zero timeout accepted makes
  its test fail; the segment timeout read from the wrong holder makes the
  node test fail; a spec's `validate` skipped by `open` makes that test
  fail; `LinkNode` ignored by the SC spec makes the identity test fail.
- **Counts:** `perf-counts.yml` with `rp,wp,rpm,node` and `aim=none`.
  Expected: equal or a few instructions lower on each row, since the
  per-request conversions go (the wait no longer converts or multiplies
  anything for an unsegmented answer). `ClientConfig`'s layout changes, so a rise is
  possible and is attributed before anything else. PR 4 keeps the builder
  signatures the harness calls (§8).
- **Gates beyond the usual:** `bacnet-types` without `std` and without
  `alloc` (clippy and nextest), since the new module is in that crate;
  `check-no-std.sh`; `check-default-features.sh` for the `link` module with
  each feature off; the Python suite, since a binding check is added.

## 11. Open questions

The five questions of the draft are decided (§1). One remains, for the
lead. The recommended option is first.

**PR 4 as one PR or two.** Its halves are a link half that adds API and a
request half that touches about 80 files (§8.1).

1. *(Recommended)* Two PRs, link specs first. Each is reviewable alone;
   they meet only in the three endpoint builder files, and the request
   half's count run is then not mixed with the link half's.
2. One PR, as the plan on #2617 has it: one changelog entry, one count
   run, and a diff near 100 files.

### Not verified

- **No count was taken.** Both halves of PR 4 are built; the count
  expectation in §10 is still a prediction, from the conversions that go,
  until `perf-counts.yml` runs on the PR.
- **`binding_reference` for B/IP** returns what the builder passes to
  `SourceRoutes::new` today (the broadcast address and port); why the route
  check wants that and not the bound address was not traced. `None` for
  `Prebuilt` and `Bip6Link` assumes the generic path's check at start is
  enough for them. No builder calls `binding_reference` yet: the endpoint
  builders still pass their own fields to the route check, until 5a.
- **`LinkNode` in a builder above the endpoint crate.** The SC endpoint
  builder fills it from a `DeviceIdentity` and the specs make its checks
  (built and tested in PR 4a); a standalone client builder has not used
  it yet.
- **The TUI's display of a refused saved profile.** The profile's
  `validate` refuses a `timeout_ms` out of range as it refuses its pacing
  field; what the screen shows for such a profile was not looked at.
- **The counts of §8.1** are greps: a file is counted when it contains the
  text, tests included, and no literal was read to see whether it names a
  timer.
- **The method counts** (86 of 106 server builder methods, 21 budget
  setters) are #2928's and a grep's; they were not recounted by hand.
- **The six terminal methods of `ScClientBuilder`** were read from
  signatures; which of them `bacnet-ops`, the CLI and the Python crate call
  was not traced, so §9.1's "events come from `LinkHandles::sc`" needs
  that check before 14a.
