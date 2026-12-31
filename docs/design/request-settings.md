# Design: `LinkSpec`, `RequestSettings` and one builder per role (#2928)

Status: **decided** (2026-12-06). The maintainer decided on 2026-12-04 that
this note is written now and the builders are reshaped after #2617 step 5,
and on 2026-12-05 that the two shared types land first, so the node builder
is written once on them. Sections 3 to 8 are that PR ("PR 4" in
[node-facade.md](node-facade.md) §12), which is **built**, as 4a (#3001)
and 4b (#3012). §9 is the builder reshape that follows the facade (PRs 14a
and 14b), **not built**; it was rewritten on 2026-12-23 in the detail it is
built from. Line references are to dev at `3f9f6326f`, and in §9 to
`d43b24073`; a path beginning `client/` is in `crates/bacnet-client/src/`,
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

    /// The kind of data link, when the spec knows it. `None` for a
    /// transport the caller built.
    fn data_link(&self) -> Option<DataLink>;

    /// The BACnet/SC port this link will dial for, whose certificates can
    /// still be changed (#2852). `Some` only for `ScHubLink` and a `Mapped`
    /// over it.
    fn sc_port(&self) -> Option<&dyn ScPortBeforeDial>;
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
    /// The VMAC of each BACnet/SC Network Port the node declares.
    pub const fn with_sc_port_macs(self, macs: &'a [MacAddr]) -> Self;
    pub const fn device_instance(&self) -> Option<u32>;
    pub fn device_uuid(&self) -> Option<[u8; 16]>;
    pub const fn sc_port_macs(&self) -> &'a [MacAddr];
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

`LinkSpec`, the six specs, `LinkNode`, `OpenLink` and `LinkHandles` were
built in PR 4a as `bacnet_transport::link`, and the `Mapped<L, F>` adapter,
which a builder's `map_transport` makes, in 5a. `data_link` and `sc_port`
came later, with the BACnet/SC certificate storage. 14a adds one more
method, `local_receive_apdu_capacity` (§9.3).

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
| `ScHubLink`, `ScSocketLink` | `device_uuid`, and `sc_port_macs` | a UUID that is stated and differs from the spec's; SC ports declared and none with the spec's VMAC (the two refusals of `check_identity`) | the VMAC |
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
| `ScHubLink` | `(hubs: ScHubDialer, vmac: Vmac, device_uuid: [u8; 16])` | `heartbeat(interval, timeout)`, `reconnect(ScReconnectConfig)`, `disconnect_wait`, `npdu_admission_policy` | `ScTransport<TlsWebSocket>` | `Vmac` | `sc-tls` |
| `ScSocketLink<W>` | `(socket: W, vmac: Vmac, device_uuid: [u8; 16])` | `heartbeat`, `connect_timeout`, `reconnect`, `disconnect_wait`, `npdu_admission_policy` | `ScTransport<W>` | `Vmac` | none |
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
| `ScServerBuilder` | stricter, all before the dial: the VMAC refusals (zero, broadcast), the heartbeat range check and the dialer's hub URL checks, which today surface only from the dial or from `start()`. The identity check (UUID, SC port VMAC) it has made itself since #2852, so only the text of the refusal is the spec's. Different: the dial goes through `ScHubDialer`, so it has the dialer's connect bound (10 s by default; today's has none), the reconnect path uses the dialer's connector, and the dialer's failover hub, connect timeout and the link's admission policy can be set on a server for the first time |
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
with it. It is a function of `bacnet_types::host` (#3189), outside semver,
not crate-private as the draft had it: the rule is checked in
`bacnet-endpoint`, another crate.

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

It lands in 14a, not in PR 4: nothing in the node facade reads a budget.
About 60 lines in 32 files call one of the seven setters today.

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
| `heartbeat_interval_ms`, `heartbeat_timeout_ms`, `connect_timeout_ms` on `.sc` | the SC link spec's `Duration`s |
| the `_ms` keywords of `.mstp` | the MS/TP link spec's `Duration`s |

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
  (`without_segment_timeout`, in `bacnet_types::host` beside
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
adds API and breaks nothing. The two halves were built as two PRs, 4a and
4b (§11).

## 9. The builder reshape (#2928's build, PRs 14a and 14b)

This section is what both PRs are built from. It was rewritten on
2026-12-23 against dev at `d43b24073`; its line references are to that
commit, and a decision marked (lead, 2026-12-23) was made in that rewrite.

### 9.1 What each PR holds

The reshape is two PRs for the count gate, as the facade is
([node-facade.md](node-facade.md) §10): one harness source is built against
both trees, and the harness makes its standalone pair with the server's and
the client's `bip_builder()` (`benchmarks/counts/src/setup.rs`) and its node
with `.server(BACnetServer::generic_builder())`
(`benchmarks/counts/src/bin/node_counts.rs:175`).

| | 14a | 14b |
|---|---|---|
| Builders | `ClientBuilder<L>`, `ServerBuilder<L>` and `ServerBuilder<OnNode>` are added. Every old builder stays, but only translates and calls the new one (§9.6) | the old builders and their constructors are deleted |
| Configs | every change to `ClientConfig`, `ServerConfig`, `ClientOptions` and `DeviceIdentity` | none |
| Defaults | the two default changes (§9.5) | none |
| Callers | only what stops compiling, `bacnet-ops`'s connect builders, and the node | everything else, the counts harness and the docs included |
| Harness | unchanged | moves to the new builders |

They merge back to back, with no release between them, so the old names are
in no release beside the new ones. **All config breaks are in 14a.** An
application that starts from a config and its own transport
(`BACnetClient::start`, `BACnetServer::start*`) changes once, at 14a, and
14b does not touch it.

### 9.2 Client

```rust
#[must_use = "a builder does nothing until build() or open()"]
pub struct ClientBuilder<L: LinkSpec> { link: L, settings: Box<ClientSettings> }

impl BACnetClient {
    pub fn builder<L: LinkSpec>(link: L) -> ClientBuilder<L>;
}
impl<L: LinkSpec> ClientBuilder<L> {
    pub fn requests(self, settings: RequestSettings) -> Self;
    pub fn max_apdu_length(self, len: u16) -> Self;
    // ... each client setter, once ...
    pub fn map_transport<U, F>(self, wrap: F) -> ClientBuilder<Mapped<L, F>>;
    /// Check everything, then open the link. Nothing is started.
    pub async fn open(self) -> Result<OpenedClient<L::Transport>, Error>;
    /// `open`, then `start`.
    pub async fn build(self) -> Result<BACnetClient<L::Transport>, Error>;
}
impl ClientBuilder<Bip6Link> {
    /// Derive the VMAC from a Device instance. Without it, a random one.
    pub fn device_instance(self, instance: u32) -> Self;
}

/// A client whose link is open and which has not started.
#[must_use = "an opened client does nothing until start()"]
pub struct OpenedClient<T> { /* transport, handles, settings */ }
impl<T: TransportPort + 'static> OpenedClient<T> {
    pub fn link(&self) -> &LinkHandles;
    pub async fn start(self) -> Result<BACnetClient<T>, Error>;
}
```

**Setters**, each written once: `requests`, `max_apdu_length`,
`max_segments`, `segmentation`, `proposed_window_size`,
`accept_complex_ack_for_simple_services`, `cov_channel_capacity`,
`event_channel_capacity`, `confirmed_cov_notification_ack_policy`,
`request_records`, and `network_number` (§9.7). The four timer setters
(`apdu_timeout_ms`, `apdu_retries`, `apdu_segment_timeout_ms`,
`min_request_interval_ms`) become `requests`.

`bacnet-client` and `bacnet-server` re-export `bacnet_transport::link`, as
`bacnet-endpoint` does, so a builder and its link come from one crate.

`device_instance` exists only for `Bip6Link`, because it does nothing on
any other link, and a setting that does nothing should not compile. It is
called before `map_transport`.

**`open` checks, then opens:** the request settings, the options and the
client's own checks (`validate_request_settings`, `validate_window`), then
`link.validate(node)`, then `link.open(node)`. The node is
`LinkNode::silent()`, or `LinkNode::device(instance)` for B/IPv6.

**Every way of finishing the SC builder has one replacement.** The old
builder has six terminal methods because each combines two choices, the
transport type and whether the caller gets the events. In the new builder
the two are separate calls:

| Today | Becomes | Callers to move in 14b |
|---|---|---|
| `build_any()` (all four builders) | `.map_transport(AnyTransport::from).build()` | `bacnet-ops` `client/connect.rs:243`, `:288`, `:381` (these move in 14a, below); tests `bacnet-client` `tests/build_any.rs`, `tests/sc_peer_info.rs`, `client/sc_builder_tests.rs`, `client/transport_access_tests.rs`; benchmarks `tests/client_build_any*.rs`, `tests/sc_mtls/node_reconnect.rs:178` |
| `build_into::<T>()` | `.map_transport(T::from).build()` | Python `client/client_methods/lifecycle.rs:309`, `:331`; its `client/state_tests.rs` |
| `build_with_events()` | `.open()`, then `link()`, then `start()` | the TUI, `crates/bacnet-cli/src/tui/worker/session.rs:267`; tests `bacnet-endpoint` `tests/node_links.rs:187`, `tests/sc_link.rs:213`, `bacnet-client` `tests/sc_observability.rs:336` |
| `build_into_with_events::<T>()` | `.map_transport(T::from)`, then as above | Python `lifecycle.rs:381` |
| `build_any_with_events()` | `.map_transport(AnyTransport::from)`, then as above | one test, `sc_observability.rs:366` |

```rust
let opened = BACnetClient::builder(ScHubLink::new(hubs, vmac, uuid))
    .map_transport(AppTransport::from)
    .open()
    .await?;
// Subscribed before the start, so the first `Connected` is not missed.
let events = opened.link().sc.as_ref().map(|sc| sc.connection_events());
let client = opened.start().await?;
```

**Why `open` and `start` are two calls (lead, 2026-12-23).** The outline
had the events come from the built client. That loses the first `Connected`
event, which is sent while the client starts. The TUI and the Python client
both depend on it (#1908). The node solves this the same way: `build()`
gives a node whose `link()` can be read before `start()`. The client itself
keeps no handles: `LinkHandles` is `Clone`, a caller that wants one takes
it from `OpenedClient`, and `BACnetClient`'s layout does not change.

**`bacnet-ops`.** `BipConnect`, `Bip6Connect`, `ScConnect` and
`MstpConnect` keep their public surface. Inside, each stops holding a
low-level builder and holds the link's arguments and its `Kept`, which
gains a `RequestSettings` and the record sink; `connect()` makes the link
spec and calls the new builder. This is in 14a, because the
`common_settings!` macro writes through setters that go. Two defects go
with it:

- `apdu_timeout(Duration)` cuts its argument to whole milliseconds today
  (`millis`, `connect.rs:29`), so half a millisecond is refused as "APDU
  timeout 0 ms". It passes the `Duration` on, and the fraction is refused
  as a fraction.
- `Store::save` returns `validate()`'s errors and the 64 KiB refusal
  without the profile's name, unlike `load`. It names the profile.

### 9.3 Server

```rust
#[must_use = "a builder does nothing until build()"]
pub struct ServerBuilder<L> { link: L, settings: Box<ServerSettings> }

/// The link of a server that runs on a node's seat: it has none.
pub struct OnNode(());

impl BACnetServer {
    pub fn builder<L: LinkSpec>(link: L) -> ServerBuilder<L>;
    pub fn on_node() -> ServerBuilder<OnNode>;
}
impl<L> ServerBuilder<L> {
    // Every policy, handler and budget setter, once, for every L.
    pub fn budgets(self, budgets: ServiceBudgets) -> Self;
    pub fn clock(self, clock: impl Into<DeviceClock>) -> Self;
    pub fn sc_port_persistence(self, storage: Arc<dyn ScPortPersistence>) -> Self;
}
impl<L: LinkSpec> ServerBuilder<L> {
    pub fn requests(self, settings: RequestSettings) -> Self;
    pub fn device(self, identity: DeviceIdentity) -> Self;
    pub fn database(self, db: ObjectDatabase) -> Self;
    pub fn registered_network_port(self, oid: ObjectIdentifier) -> Self;
    pub fn device_storage_path(self, path: impl Into<PathBuf>) -> Self;
    pub fn map_transport<U, F>(self, wrap: F) -> ServerBuilder<Mapped<L, F>>;
    pub async fn build(self) -> Result<BACnetServer<L::Transport>, StartError>;
}
```

- **What only a server with a link has:** `requests`, `device`, `database`,
  `registered_network_port`, `device_storage_path`. On a node those are the
  node's, so on `ServerBuilder<OnNode>` they do not exist. The outline had
  `requests` on both; a node has one `RequestSettings`, its own (lead,
  2026-12-23).
- **What both have:** `device_binding`, `audit_reporters`,
  `audit_notification_sink`, `enable_fault_detection`,
  `enable_event_enrollment`, `event_enrollment_interval(Duration)`,
  `discovery_policy`, `cov_policy`, `request_admission_policy`,
  `time_sync_policy`, `mutation_policy`, `policy`, the four `dcc_*`
  setters, `password_throttle`, `reinit_password`, `on_reinitialize`,
  `clock_zone_writable`, `sc_port_persistence`, `budgets`, `clock`, and two
  that have a field and no setter today: `on_time_sync` and `object_types`.
- **A new config field needs a setter.** A new test sets each field through
  the builder and then destructures `ServerConfig` with no `..`, so a field
  added later does not compile until the test names it. `discovery_policy`,
  `audit_reporters` and `registered_network_port` are all missing from
  `ScServerBuilder` today, and nothing said so.
- The settings are boxed, as `NodeSettings` is: a builder is moved by each
  setter, and unboxed moves grew a caller's `poll` frame past what the
  count rows allow (#2617).

#### The order `build()` works in

One order for every link. Steps 1 to 4 make every check that needs no
network, and nothing is bound or dialed before step 5. **Every refusal, at
any step, hands the database back** in its `StartError`, as today.

1. **Settings.** `requests.validate()`, `budgets.validate()`, each policy,
   the DCC and time synchronization settings, admission, the segment
   timeout's deadline. A `registered_network_port` is refused unless
   `link.data_link()` is B/IP or B/IPv6, as the node refuses it. When the
   link is BACnet/SC the binding table is checked for the broadcast VMAC
   here; on other links the start's group rule checks it, as today.
2. **Identity and link.** When `link.sc_port()` is `Some` and the identity
   states no device UUID, the identity takes the link's, as
   `ScServerBuilder` does today. Then `link.validate(node)`, with a
   `LinkNode` holding the Device instance, the UUID and the MACs of the
   identity's SC ports. A `ServerBuilder<Bip6Link>` so derives its VMAC
   from its Device instance.
3. **Database.** `prepare_database` with the link's receive capacity,
   which the link must now say before it is open (below).
4. **BACnet/SC ports.** When `link.sc_port()` is `Some`: check the
   database's SC ports against the link (`db.check_sc_ports`), then restore
   what the storage holds (§9.4).
5. **Open.** `link.open(node)`, boxed.
6. **Start**, with the TLS algorithms the open link reports (§9.4). It
   checks the receive capacity again against the transport it was given, so
   a wrapper that takes less than its link is still caught.

`ScServerBuilder` works in this order today. For B/IP and the generic
builder the change is that the checks of step 3 come before the bind.

**One method is added to `LinkSpec`:** `fn local_receive_apdu_capacity(&self)
-> u16`. The trait is sealed, so this breaks nobody. B/IP and B/IPv6 return
their transport's constant, MS/TP `MstpConfig::max_apdu_length()`, SC its
constant, `Prebuilt` asks its transport, `Mapped` forwards.

### 9.4 BACnet/SC on a server: certificates, storage and the PICS

Two things `ScServerBuilder` does today arrived after the outline of this
section, and the new builder keeps both. The outline named neither.

**The stored certificate set is in force before the first dial** (#2852).
The restore itself is one function, `restore_before_dial`
(`server/server/sc_port_start.rs:429`), but the steps around it (the check
of the database's SC ports, reading them, the refusals) are written three
times: in `ScServerBuilder` (`server/server/sc_builder.rs`), in the node
(`Prepared::restore_sc_port`, `endpoint/node_build.rs`) and in the Python
crate for its standalone SC server (`crates/rusty-bacnet/src/sc_port.rs:166`).

- 14a makes **one function in `bacnet-server`** that takes the server's
  config, the database and the link's `&dyn ScPortBeforeDial` and does all
  of step 4. `ServerBuilder::build` and the node call it.
- 14b moves Python's standalone SC server onto
  `builder(ScHubLink).map_transport(AppTransport::from)`, and its own copy
  goes. That server fills its database after the dial today; it fills it
  before `build()` instead, and a refusal hands the database back, which it
  already takes the registrations from (`take_back`).

**Where the storage belongs: on the server builder, for every link and for
`OnNode` (lead, 2026-12-23).** `sc_port_persistence` stays a field of
`ServerConfig` and a setter of `ServerBuilder<L>`, next to
`on_reinitialize`. Reasons:

- The storage has two users: the restore before the dial, and the
  Network Port object's writes and its activation while the server runs.
  The second is the server's work. A link spec that held the storage would
  have to hand it over.
- Activating a pending set is a ReinitializeDevice, so the storage and that
  handler are one decision and are set in one place.
- It is where a node reads both from already (maintainer, 2026-12-14). A
  node with no `server(..)` has the default server settings, and so no
  storage.

| Server | Restores before the dial | Why |
|---|---|---|
| `builder(ScHubLink)` | yes | the link reports its port through `sc_port()` |
| `builder(ScHubLink).map_transport(wrap)` | yes | `Mapped` forwards `sc_port()`; this is how an application that wraps its SC link keeps the restore |
| `on_node()`, the node over either of the above | yes | the node calls the same function with the node's database |
| `Prebuilt`, `ScSocketLink` | no: a stored set is refused at start | the connection was made before the server existed. The refusal is today's |

**The TLS algorithms the PICS states** (#2871) come from the port's TLS
configuration. Today `ScServerBuilder` reads them from its own `ScPortTls`
and sets `BACnetServer::sc_tls`; nothing else sets it. So **a node's server
over BACnet/SC generates a PICS that names no TLS algorithms**, and a
`PicsConfig` that contradicts the link is not refused there. 14a closes
that gap with one source for both:

- `ScLinkMonitor::tls_algorithms(&self) -> Option<ScTlsAlgorithms>`, read
  from the port configuration bound to the monitor's observer
  (`bind_port_tls`, which `ScHubDialer::connect` calls after its
  connectors are made, failover included). `None` on a link with no port
  TLS configuration, such as `ScSocketLink`.
- `build()` reads it from `OpenLink::handles` after the open and before the
  start. The handles are taken before a wrap, so `map_transport` loses
  nothing.
- The node reads it from its own handles and gives it to the server with
  the seat (§9.6).

Reading it once is enough: the algorithms follow from the policies and from
this end's own key, and neither a restore nor an activation changes the
key. The node's PICS changes, so 14a has a Fixed fragment for it, and a
node whose `PicsConfig` names other algorithms is now refused with
`PicsScTlsMismatch`, as a standalone server is.

### 9.5 Configs and defaults

- `ClientConfig` and `ServerConfig` lose `interface`, `port`,
  `broadcast_address`, `share_port_by_address` and `share_wildcard_port`.
  An application that calls `start(config, transport)` with its own
  `BipTransport` sets them on the transport, where they already take
  effect.
- `ServerConfig` gains `requests` and `budgets` (§5), and
  `event_enrollment_interval_secs` becomes `event_enrollment_interval:
  Duration`.
- **The server's request timeout.** `cov_retry_timeout_ms` and
  `notification_retries` become `requests: RequestSettings`, with its
  defaults of 6 s and 3 retries. A standalone server's confirmed
  notifications then wait 6 s where they waited 3 s. A site that wants 3 s
  sets it.
- **The segment timeout** moves from `DeviceIdentity` into
  `RequestSettings`, and is 5 s for every holder when not set. No served
  Device changes what it states; a standalone client's default moves from
  its APDU timeout (6 s) to 5 s. `DeviceIdentity::apdu_segment_timeout_ms`
  and `with_apdu_segment_timeout_ms`, `segment_timeout_is_set` and
  `without_segment_timeout` go, and with them the two-holder rule of §8. A
  Device that does not segment still states no APDU_Segment_Timeout.
- **What the Device states is what the server does (lead, 2026-12-23).**
  The rule a node has today (`node_contradictions`,
  `server/server/server_seat.rs:622`) becomes the rule for both, for all
  three values. A Device that declares the object model's defaults is given
  the values in force; one that declares those values is kept; one that
  declares others is refused before I/O, naming both.
  `DeviceRuntime::set_apdu_timing` gains the segment timeout, and
  `DeviceConfig` a segment timeout beside its other two timers. For a
  standalone server this refusal is new, for APDU_Timeout and
  Number_Of_APDU_Retries, where today a Device may state anything.
- The transports' `with_*_ms` setters and `ScHubDialer::connect_timeout_ms`
  become `Duration`, in 14a, with their unit out of the name (§6).
- `BipLink` refuses `release_previous_bbmd` without a foreign-device mode
  (§3.2).

### 9.6 The node, and the old builders during 14a

**`NodeBuilder::server` accepts both builders for one PR.** The harness
passes `BACnetServer::generic_builder()`, and 14a must take it unchanged
beside `on_node()`. The candidate in the node note,
`impl Into<ServerBuilder<OnNode>>`, **does not compile**: nothing in the
call fixes the old builder's transport parameter (E0283). A trait generic
over the transport does, and was tried with rustc 1.97.0 on a reduced copy
of the types:

```rust
/// In `bacnet_server::host`, sealed. Goes in 14b.
pub trait NodeServer<T>: Sealed {
    fn into_node_server(self) -> Result<ServerBuilder<OnNode>, Error>;
}
impl<T> NodeServer<T> for ServerBuilder<OnNode> { /* itself */ }
impl<T: TransportPort + 'static> NodeServer<T> for TransportServerBuilder<T> {
    /* its checks, then its settings */
}

impl<L: LinkSpec> NodeBuilder<L> {
    pub fn server(self, builder: impl NodeServer<L::Transport>) -> Self;
}
```

- The four refusals (a transport, a database, a registered port, a storage
  path) and the refusals of a different identity, timeout or retry count
  move into the old builder's conversion. `NodeBuilder` keeps the `Err` and
  returns it from `build()`, where these are refused today. In 14b
  `server` takes `ServerBuilder<OnNode>`, and the trait and the refusals
  are deleted: none of them can be written any more. The check of the
  database's Device stays (§9.5).
- The node stores a `ServerBuilder<OnNode>`, which names no transport, so
  **`map_transport` may come after `server(..)` from 14a on**.
  `mapped_after_server` and its test go.
- `read_only_server()` returns `ServerBuilder<OnNode>` and loses its type
  parameter. The harness's call (`node_counts.rs:193`) compiles unchanged.
- `SeatedServerBuilder`, `ServerBuilder::seat` and the host traits
  `NodeServerBuilder` and `NodeSeatedServerBuilder` are replaced by one
  sealed host trait on `ServerBuilder<OnNode>` with two methods: the checks
  before the link starts, and `build_on_seat(NodeParts)`. `NodeParts` holds
  what the node gives: the seat, the identity, the database, the start
  gate, the registered port, the ReinitializeDevice observer and the TLS
  algorithms. A part added later is then a field the compiler asks for, not
  a setter that can be forgotten.
- On the client's side `ClientBuilder::seat` and `SeatedClientBuilder` have
  no caller but tests: a node starts its client with `start_on_seat` and
  `start_on_audited_seat`. They go in 14a, and those tests use the node.

**The old builders.** The new types take the names `ClientBuilder` and
`ServerBuilder`, and today's generic builders have them. For the length of
14a the old two are renamed `TransportClientBuilder<T>` and
`TransportServerBuilder<T>`, hidden from the docs, and are what
`generic_builder()` returns. No caller of the constructor notices; the
places that write the type's name change in 14a (`rusty-bacnet`:
`sc_port.rs:154`, `reinitialize.rs:405`, `server/settings.rs:182`,
`server/start_plan.rs:237`, `:260`, `node/class.rs:175`, `:304`,
`endpoint/server_role.rs:115` where PR 12 has not deleted it;
`bacnet-endpoint`: `node.rs:288`, `node_builder.rs`, `node_build.rs`,
`node_server_seat.rs`; `bacnet-ops`: `client/connect.rs:422`).

Each old builder keeps today's setters and signatures over the **same boxed
settings** the new builder uses, and its link arguments beside them. Its
terminal methods build the link spec and call the new `build()` or
`open()`. It makes no check of its own except the conversion above, and
**its old build path is deleted in 14a, not in 14b**: that is what makes the
14a count run measure the code that stays.

### 9.7 Settings asked for since: #3153, #3154, #3157

These three may be built before or after 14a. Each gets its final shape on
a type that the reshape carries over unchanged, and none adds a setter to a
per-link builder, so nothing is built twice. The builder setters below
arrive with 14a.

**#3153: any free port when binding by address.** No API is added: it is
what `share_port_by_address(true)` with port 0 means, in
`crates/bacnet-transport/src/bip/socket.rs`. Built before 14a.

- Accepted with an explicit interface address, any of them, not only
  loopback. An unspecified interface with port 0 is refused.
- Bind the address socket to port 0, read the port it was given, bind the
  broadcast listeners to that port. When a listener finds the port taken,
  start over on another port, 8 ports at most, then fail with an error that
  says so and has the last one as its source. The address sockets of the
  ports that failed stay open until then, so none is picked twice. Only a
  held port (`listener_error::port_held`) is tried again.
- A multicast group's own listeners still need a port that is named.
- `check_bind` follows the same rule. `BipLink`, `ClientConfig` (until 14a)
  and `BipTransport::set_share_port_by_address` need no change.

**#3154: a clock the application owns.** One type says what clock a
server's Device has:

```rust
#[non_exhaustive]
pub enum DeviceClock {
    /// The server's own clock, which a peer may set. The default.
    Own(ClockConfig),
    /// The application's, read-only to peers.
    Host(Arc<dyn ClockReader>),
    /// None: the Device states no time.
    Absent,
}
impl From<ClockConfig> for DeviceClock { /* Own */ }
```

- `BACnetServer::start_with_clock(config, db, transport, clock: impl
  Into<DeviceClock>)`. A call that passes a `ClockConfig` compiles
  unchanged. `start` and `start_clockless` stay, as `Own` with the default
  and `Absent`.
- The reader is installed in the start's first phase, before the link
  starts, so no request is answered and nothing is written without it.
- **With `Host`, time synchronization is not executed and not listed.**
  `DeviceExecution::server` lists it today whenever the policy executes it
  and the database has a clock, while the request itself is refused when
  the server has no clock of its own. So a database with a reader set by
  hand and a clockless start lists two services it refuses. The listing
  must ask whether the server's own clock runs; the call sites are
  `server_seat.rs:195`, `:259` and `request_services.rs:251`. The time
  synchronization policy is not consulted with `Host`, and its rustdoc says
  so: it executes by default, so a refusal could not tell a choice from the
  default. `clock_zone_writable` is refused at start with `Host` unless the
  reader takes zone writes.
- 14a's `ServerBuilder::clock(impl Into<DeviceClock>)` replaces
  `clock_zone`, for a standalone server and on a node.

**#3157: who asks for the network's number.** An enum in `bacnet-client`,
on `ClientOptions`:

```rust
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum NetworkNumberSource {
    /// Ask when something needs it: today's behaviour.
    #[default]
    AskAsNeeded,
    /// Ask only in `what_is_network_number`.
    AskOnCall,
    /// The application's own number. Never asks by itself.
    Given(u16),
}
impl ClientOptions {
    pub fn with_network_number(self, source: NetworkNumberSource) -> Self;
}
```

It so reaches `start_with_options` and `Node::client_with` at once, and
gets one setter, `network_number`, in 14a.

- `AskOnCall` stops all four paths in `client/client/network_number.rs`:
  `first_need` (before a Who-Is, and in `discovery.rs:333`), `want`,
  `owner_need` and `again`. The last matters most: a question the
  application asked is noted in the shared slot, so a link return would
  repeat it without the caller. A Who-Is on B/IP then sends exactly one
  datagram.
- **A fifth place asks, in `bacnet-network`** (found while building it,
  2026-12-27): the `NumberOwner` that a standalone client, a server and a
  node each run asks when an announcement nobody asked for names another
  number than the one held (#2826). It gets one setting,
  `NumberOwner::asking_on_announcements(bool)`, on by default; a standalone
  client turns it off with `AskOnCall`. The announcement still reaches
  `network_reports()`, so the application can ask when it hears one.
- **On a node's seat** `AskOnCall` stops the client's own questions. The
  node's owner, which serves its server too, still asks after an
  announcement, unless the node's registered Network Port has a configured
  number. That number is how an application on a node keeps the question off
  the link; the node gets no setting of its own.
- `Given` takes 1 to 65534 and is refused at start otherwise. It is
  published as a configured number before the first send, so a number heard
  from the link does not replace it (Clause 6.4.20). A wrong number sends
  the requests for the network of that number to the local link; a
  contradicting configured announcement is logged as a warning, at most once
  every ten seconds, and comes through `network_reports()`.
- `Given` is refused on a node's seat: a node's number is its registered
  Network Port's, and the client shares the node's. On a router's
  application port it is refused too: the port is on every one of the
  router's networks (`attached_networks()`), and a request to the one given
  would go out with no DNET, which the port refuses.
- Answers to other devices' questions do not change. With `Given`, the
  client answers with its number flagged as configured (Clause 6.4.19).
- **The records.** A question sent in the caller's task (`first_need`, or
  the call itself) makes one `RequestRecord`, charged to the same account
  as the request it goes ahead of, by #3149's rule: service
  `Service::WhatIsNetworkNumber`, a new variant of a `non_exhaustive` enum,
  no invoke ID, and as destination `LocalBroadcast` or the station that was
  asked. `owner_need`, `again` and the question after an announcement run in
  the client's own task, where there is no caller to charge, and make none,
  as now; an application that must account for every question chooses
  `AskOnCall` or `Given`, where none of them runs. The module docs of
  `client/outcome.rs` say today that the question never makes a record, and
  change.
- **What a record says of its send.** One that the link refused is
  `NotSent`; a closed seat or a dropped future makes none; callers that share
  a question have one record, from the caller that sent it. The question
  takes no turn at the limits, so in `bacnet-ops` its record shows a wait of
  zero (`limits_waited`) and the call's wait stays for the Who-Is's record.
- **That is every question, not every frame.** Whatever the setting, the
  client's own tasks still send, with no record: one
  Who-Is-Router-To-Network after the answers to a question agreed on a new
  number (never with `Given`, and with `AskOnCall` only after a call), the
  checks of a routed path (#2823: a Who-Is and a router query), and the
  answers that other devices' messages call for. The rustdoc names them;
  their behaviour does not change.
- The rustdoc says what is lost while the number is unknown: a row of the
  discovery table that names this network by its number is not matched with
  the same station's local row.

### 9.8 What an application outside the workspace keeps

A host application builds on this API today. These hold after 14b, and each
has a test that fails when it stops being true:

1. **It can put its own transport around ours, and nothing goes around it.**
   `Prebuilt<T>`, `map_transport` on the client, the server and the node,
   and the `start` functions that take a transport all stay public. Every
   NPDU that leaves goes through the wrapper's `TransportPort` methods:
   unicast, broadcast, and the forms with data attributes. The builders
   keep no second path to the inner transport; `LinkHandles` gives the
   application, and only it, the link's own management calls.
2. **Zero retries is a valid setting**, for a client, a node and a server,
   and a request with zero retries is sent once. No layer sends a write
   again on its own. `RequestCutOff { sent }`, `ReceiveEnded { sent }` and
   `InitiationDisabled { sent }` still say whether a request left.
3. **`bacnet-ops` runs over a client the application built:**
   `Client::over` and `Client::new` do not change, with the application's
   `RequestLimits` and its accounts.
4. **The request records** keep their sink, origins and times. The builder
   and `ClientOptions::with_request_records` set the same field.
5. `receive_ended()`, `closed_on_purpose()`, the watch settings, the typed
   errors, `set_clock_reader` and `write_local` are not touched.

### 9.9 Order

| Step | Must come after | Why |
|---|---|---|
| #3153, #3154, #3157 | nothing here | their final shape is in §9.7. Each is smaller before 14a, but does not wait for it or hold it up |
| #2617 PR 7, then 12, then 13 | each other, in that order | 7 and 12 delete server and client construction paths; 13 rewrites the Python constructors (`client_methods/lifecycle.rs`, `server/start_plan.rs`) that 14b would otherwise move first and 13 then rewrite |
| #2929 PR 9c, if anything is left of it | nothing here | it settles which `bacnet-server` and `bacnet-objects` items are public. 14a does not need it to compile; it comes first so that an item is not made public by one PR and hidden by the next. #2929 was closed with PR 9b, so check first whether there is a 9c |
| 14a | 13 and 9c | |
| 14b | 14a | the next merge after it, with no release between |

**Inside 14a, five commits**, each of which builds and passes its crates'
tests:

1. `LinkSpec::local_receive_apdu_capacity`, `ScLinkMonitor::tls_algorithms`
   and the `Duration` setters of the transports.
2. The client: `ClientBuilder<L>`, `OpenedClient`, the config fields, the
   segment timeout's default, `bacnet-ops`. First, because it is the
   smaller surface and the counted rows run through it.
3. `ServiceBudgets`.
4. The server: the settings, `build()`'s order, the timers, the one restore
   function, the TLS algorithms.
5. The node: `on_node()`, `NodeServer`, `NodeParts`, and the PICS fix.

**14b, in any order:** the counts harness; the callers in §9.2's table and
every other `bip_builder()`, `bip6_builder()`, `sc_builder()` and
`generic_builder()` (743 lines in 316 `.rs` files, tests included); then the
deletions: `BipClientBuilder`, `Bip6ClientBuilder`, `ScClientBuilder`,
`TransportClientBuilder`, `BipServerBuilder`, `ScServerBuilder`,
`TransportServerBuilder`, `NodeServer`. `benchmarks/compat/v013_adapter.rs`
and the harness's `v013_setup.rs` are built against the released v0.13 and
do not move. The CLI's `sc_client_builder`
(`crates/bacnet-cli/src/transport.rs:278`) returns
`ClientBuilder<ScHubLink>`. Pages to change: the root README and those of
`bacnet-client`, `bacnet-server` and `bacnet-endpoint`; `docs/rust-api.md`,
`docs/mutation-policy.md`, `docs/dcc-policy.md`, `docs/time-sync-policy.md`;
the website's `integrate/server.mdx` and `connect/ipv6.mdx`.

### 9.10 Breaks

Rows for the two `-migration.md` fragments. 14a:

| Before | After |
|---|---|
| `ClientConfig { interface, port, broadcast_address, share_port_by_address, share_wildcard_port, .. }`, and the same five of `ServerConfig` | the arguments and setters of `BipLink`, or of the `BipTransport` given to `start` |
| `ServerConfig { cov_retry_timeout_ms: 3000, notification_retries: 3, .. }` | `requests: RequestSettings::new().with_apdu_timeout(Duration::from_secs(3))`; not set, 6 s and 3 |
| a standalone client with no segment timeout: its APDU timeout | 5 s; `with_segment_timeout` sets another |
| `DeviceIdentity::with_apdu_segment_timeout_ms(ms)` | `RequestSettings::with_segment_timeout(Duration)`, on the server, the client or the node |
| a standalone server whose Device declares an APDU_Timeout or Number_Of_APDU_Retries that is not the server's | refused; leave the Device's at the default, or set `requests` to match |
| `ServerConfig::read_property_multiple_budget` and the six others | `budgets: ServiceBudgets` |
| `event_enrollment_interval_secs: 10` | `event_enrollment_interval: Duration::from_secs(10)` |
| `ScTransport::with_*_ms`, `ScHubDialer::connect_timeout_ms` | the same without `_ms`, taking a `Duration` |
| an SC server's dial had no time limit | 10 s, the dialer's; `connect_timeout` sets another |
| `release_previous_bbmd` without a foreign-device mode, on any B/IP or B/IPv6 builder | refused |
| `read_only_server::<T>()` | `read_only_server()` |
| `ServerBuilder::seat`, `ClientBuilder::seat` | a node |
| the PICS of a node over BACnet/SC names no TLS algorithms | it names the link's; a contradicting `PicsConfig` is refused |

14b:

| Before | After |
|---|---|
| `BACnetClient::bip_builder().interface(i).port(p)` | `BACnetClient::builder(BipLink::new(i, p, broadcast))` |
| `bip6_builder()`, `sc_builder()` | `builder(Bip6Link::new(..))`, `builder(ScHubLink::new(..))` |
| `generic_builder().transport(t)` | `builder(Prebuilt::new(t))` |
| `NodeBuilder::server(BACnetServer::generic_builder()..)` | `.server(BACnetServer::on_node()..)` |
| `.apdu_timeout_ms(3000).apdu_retries(1)` | `.requests(RequestSettings::new().with_apdu_timeout(Duration::from_secs(3)).with_apdu_retries(1))` |
| the six ways to finish an SC client | §9.2's table |
| the seven budget setters | `budgets(ServiceBudgets::default().with_..)` |
| `clock_zone(config)` | `clock(config)` |

### 9.11 Tests and counts

**14a changes no assertion of an existing test**, except the ones that pin
a row of §9.10. The old suites run through the old builders and so test the
new build path. New tests:

- **Restore before the dial**, on the raw handshake (which certificate the
  hub is shown first): `builder(ScHubLink)`, the same through
  `map_transport`, and a node. A `Prebuilt` over a connected SC transport
  with a stored set is refused.
- **The database comes back** from a refusal at each of the six steps, and
  no socket was bound or dialed for a refusal in steps 1 to 4.
- **PICS:** a standalone SC server, the same through `map_transport`, and a
  node over BACnet/SC each state the link's algorithms; a contradicting
  `PicsConfig` is refused on each.
- **The first `Connected`** arrives at a subscriber that read
  `OpenedClient::link()`, also through `map_transport`.
- **What the Device states:** the three timers of a standalone server read
  back over the wire as set, with a stock database and with the
  application's; a different declaration is refused.
- **Setters:** the exhaustive destructure of `ServerConfig` (§9.3).
- **Outside the workspace** (§9.8): an integration test with a wrapper that
  counts and can refuse each send, on a client, a server and a node; a
  WriteProperty with zero retries and no answer is seen by it exactly once.
- **`map_transport` after `server(..)`** builds and serves.
- **Mutation checks**, reported in the PR: the restore moved after the open;
  the TLS algorithms not passed to the seat; `Mapped` not forwarding
  `sc_port()`; `open` calling `start`; the Device given the default timeout
  in place of the one in force. Each must make a test fail.

**Counts:** `perf-counts.yml` with `rp,wp,rpm,node` and `aim=none`, on both
PRs. 14a: construction only, but both configs change shape, so a small move
is possible on every row; it is attributed before anything else changes.
14b: the harness source is new and is built against 14a and 14b; every row
is within the floor.

**Gates beyond the usual:** `check-default-features.sh` with `sc-tls` and
`ipv6` off, since `ServerBuilder` now names their links; the Python suite;
the docs validation gate for 14b.

## 10. PR 4's tests and counts

The tests and counts of 14a and 14b are in §9.11.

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

None. The five questions of the draft are decided (§1). The last one,
whether PR 4 is one PR or two, was settled by building it as two, the link
specs first: 4a (#3001) and 4b (#3012).

### Not verified

- **§9 was not built.** Its signatures were checked by reading the callers
  it names. One was compiled on a reduced copy of the types: that
  `NodeBuilder::server` can take both builders through a trait generic over
  the transport (§9.6).
- **What a longer APDU timeout does to a standalone server under load.** A
  confirmed notification to a silent subscriber holds its slot for up to
  24 s with the new default, where it held it for 12 s. No test of that was
  looked for.
- **`tls_algorithms` over a `Mapped` SC link** is read from the handles
  taken before the wrap, which share the transport's observer. That the
  observer has its port configuration by then follows from the order in
  `ScHubDialer::connect`; it was read, not run.
- **#3153 on Windows and macOS.** The bind and its retry were planned from
  the socket options each platform sets today. The issue's wire test on
  each platform decides.
- **`binding_reference` for B/IP** returns the broadcast address and port;
  why the route check wants that and not the bound address was not traced.
- **The counts in §8.1, §9.6 and §9.9** come from grep and include tests
  and docs in the source.
