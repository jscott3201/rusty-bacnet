# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

Entries for the next release are fragment files in [`changelog.d/`](changelog.d/), assembled here when a version is released. Add one per change instead of editing this file: [`changelog.d/README.md`](changelog.d/README.md) has the format, and `python3 scripts/changelog.py preview` shows the section they make.

## [0.17.0] - 2027-01-01

### Release highlights

This pre-1.0 release puts a client and a server on one node in Python and
Rust, lets a BACnet/SC device claim protocol revision 24 and change its
certificates while it runs, keeps durable logs in a journal, and puts
`bacnet write` under the same tiers and records as the TUI. It breaks Rust,
Python and CLI APIs and changes some on-the-wire behaviour, most
visibly how a Python client or server is made, what a Python enumeration
member is, and what `bacnet write` needs. A log's files are upgraded when
this release first opens them, and 0.16.0 can't read them after that.
Building from source still needs Rust 1.95. Before moving a v0.16.0
integration, read the
[upgrade guide](https://jscott3201.github.io/rusty-bacnet/project/upgrading/v0-17/),
which groups what changes by area; the migration notes below give the exact
replacements. Conformance remains partial, and this release is not a
full-conformance or BTL certification claim.

- **One node, both roles.** `BACnetNode` in Python and `Node::builder` in
  Rust run a full client and a full server on one link, or at a router's own
  address, in place of the endpoint classes and builders (#2617, #3191,
  #3192).
- **Python enumerations are ints.** All 21 are `IntEnum` classes, so an
  enumerated value read from a device equals the member that names it
  (#2930).
- **BACnet/SC certificates that change in place.** At protocol revision 24 a
  BACnet/SC port with storage for them takes new certificates through its
  Files, checks them before they go into effect and keeps them across
  restarts, and `bacnet sc-cert`, Rust and Python replace those of another
  device (#2852).
- **Logs that append.** A Trend Log, Event Log, Trend Log Multiple or Audit
  Log with storage appends each record to a journal instead of writing the
  whole log again, and an Audit Log answers a change once its record is
  synchronized (#2921).
- **Watches that notice silence.** A watch shows a subscribed point as
  unreachable once it finds its device silent and goes on when the device
  answers, reads points again on request, and tells which device restarted
  (#3188, #3232, #3233).
- **One request rate.** The renewals of a watch's subscriptions count in the
  client's request rate, and in Rust a read, a write and a read back can go
  to one device with none of the client's other requests between them (#3231,
  #3241).
- **A failed link ends the wait.** A client whose link fails ends its
  requests at once, where they could wait for their timeouts, and in Rust it
  tells its host (#3160).
- **Safer writes from the tool.** One-shot writes go through a profile's
  tiers, ledger and audit log as the TUI's do, a revert reads its target
  first and leaves what changed since, and a write whose audit record can't
  be written isn't sent (#2968, #2969, #2973, #2979).
- **Long answers without a wait.** The client acknowledges the first segment
  of an answer at once, so a device that proposes a window above one no
  longer waits for its timeout first (#3256).
- **Smaller parts to build on.** `bacnet-ops-core`, the decoder and value
  grammar without a client or Tokio, builds for WebAssembly, and
  `bacnet-sc-codec`, the BACnet/SC message codec, builds without std; both
  publish for the first time (#2995).
- **One Python wheel per platform.** It serves CPython 3.11 and every later
  version.

**Known limit.** On a device that routes, the Network_Number of its Network
Port objects can be read but not written: a write is answered with
WRITE_ACCESS_DENIED, so renumber a network in the router's configuration. It
is the same in 0.16.0 (#3380).

**Thanks** to Andrew Rodgers of ACE IoT Solutions, for the service names of
#3133 and for the fixes and checks from the ACE IoT Solutions fork that
#3265, #3278, #3282 and #3333 carried, and to Beehtrix, whose #3302 fixed how
a router's own node reaches recipients given as addresses (#3291).

### Migration notes

- **Endpoint accessors (Rust API, #2617):** `EndpointSession`'s `sc_link()`,
  `mstp_diagnostics()`, `bvlc_tables()` and `foreign_registration()` are
  `Node::link()`'s `sc`, `mstp` and `bip` (`bip.tables`,
  `bip.status.snapshot().foreign_registration`); `session_role()` is
  `server().is_some()`; `validate_only()` is `LinkSpec::validate` or a
  build; `build_transport()` is the link's
  `open_now(LinkNode::silent())?.transport`. `coordinator()` is gone. ([541b124](https://github.com/jscott3201/rusty-bacnet/commit/541b124e27396b1dbf185c6bc7db93413bfcabe8))

- **Endpoint builders (Rust API, #2617):** `BipEndpointBuilder::new(i, p, b)` and `MstpEndpointBuilder::new(s, n)`
  become `Node::builder(BipLink::new(i, p, b))` and `Node::builder(MstpLink::new(s, n))`, with the link's settings
  on the link. `role(Both)`, `role(ServerOnly)`, no `role` call, and `role(ClientOnly)` with a device are each
  `device(id).server(read_only_server())`; `role(ClientOnly)` without a device is `silent_client()`.
  `build_session()?` is `build().await?`. ([541b124](https://github.com/jscott3201/rusty-bacnet/commit/541b124e27396b1dbf185c6bc7db93413bfcabe8))

- **BACnet/SC endpoint builder (Rust API, #2617):** `ScEndpointBuilder::new(vmac, uuid)...connect_hub_session(hubs)`
  is `Node::builder(ScHubLink::new(hubs, vmac, uuid))...build().await`, and `build_hub_session(ws)` and
  `build_loopback_session(ws)` are `Node::builder(ScSocketLink::new(ws, vmac, uuid))`. `heartbeat(ms, ms)` is the
  link's `heartbeat` with two `Duration`s; `reconnect` moves to the link too. ([541b124](https://github.com/jscott3201/rusty-bacnet/commit/541b124e27396b1dbf185c6bc7db93413bfcabe8))

- **Endpoint server (Rust API, #2617):** a node with a Device given no `server(..)` accepts writes and time
  synchronization from any peer, as a standalone server does. A session with a server role ran the read-only
  server: pass `server(read_only_server())` beside `device(id)` to keep that. A client-only session with a
  device served nothing; as a node it answers reads and Who-Is, read-only with that call. ([541b124](https://github.com/jscott3201/rusty-bacnet/commit/541b124e27396b1dbf185c6bc7db93413bfcabe8))

- **Endpoint session (Rust API, #2617):** `EndpointSession::new(t, role, config)` is
  `Node::builder(Prebuilt::new(t))`. `with_server`, `with_database`, `with_registered_network_port`,
  `with_device_storage_path` and `with_source_audit_*`, called after `build_session()`, are the node builder's
  setters without `with_`, called before `build()`. `build_session_wrapped(f)` and
  `connect_hub_session_wrapped(hubs, f)` are `map_transport(f)`, before `server(..)`. ([541b124](https://github.com/jscott3201/rusty-bacnet/commit/541b124e27396b1dbf185c6bc7db93413bfcabe8))

- **Endpoint settings (Rust API, #2617):** `client_timers(ms, n)`,
  `min_request_interval_ms(ms)` and `SessionConfig`'s timers are one
  `requests(RequestSettings::new()...)` on the node builder, and
  `queue_capacity` and `accept_complex_ack_for_simple_services` its setters
  of those names. `SessionConfig::max_apdu_length` is `max_apdu_length(n)`
  on a silent client only, 50 or more; beside `device()`, where a session
  overrode it, it is refused: set `DeviceIdentity::with_max_apdu`. ([541b124](https://github.com/jscott3201/rusty-bacnet/commit/541b124e27396b1dbf185c6bc7db93413bfcabe8))

- **Endpoint node names (Rust API, #2617):** import from the crate root or
  `bacnet_endpoint::node`, not `bacnet_endpoint::session`; match `NodeExit`
  from `Node::stop()` where `EndpointSession::stop()` returned
  `SessionExit`; name `ClassifierCounters` where `policy_counters()`
  returned `PolicyCountersSnapshot`. The endpoint's error texts say "node"
  where they said "session": update code that matches on them. ([a8f8a62](https://github.com/jscott3201/rusty-bacnet/commit/a8f8a621b7caa111f26cf5704587b84bd5b8259d))

- **ReinitializeDevice password (Rust API, Python API, #2617):** a
  `reinit_password` now needs `on_reinitialize`, or the start fails with
  `Error::InvalidConfig` (`BacnetError` in Python; 0.16's endpoint classes
  raised `ValueError` at construction). Add the handler, or drop the
  password: without a handler every ReinitializeDevice is refused anyway. ([5f165cd](https://github.com/jscott3201/rusty-bacnet/commit/5f165cd503628bf7613b6b2388a00eddbad9408d))

- **Energy units (Rust and Python API, #2848):** rename `JOULE_PER_HOURS`
  to `JOULES_PER_HOUR`, `WATT_HOURS_REACTIVE` to `WATT_REACTIVE_HOURS`,
  `KILOWATT_HOURS_REACTIVE` to `KILOWATT_REACTIVE_HOURS` and
  `MEGAWATT_HOURS_REACTIVE` to `MEGAWATT_REACTIVE_HOURS`. ([e99a12a](https://github.com/jscott3201/rusty-bacnet/commit/e99a12ae630996599590d3e3f03e2187eaebffd2))

- **Kelvin units (Rust and Python API, #2848):** rename `DEGREES_KELVIN`,
  `DELTA_DEGREES_KELVIN`, `DEGREES_KELVIN_PER_HOUR`,
  `DEGREES_KELVIN_PER_MINUTE`, `JOULES_PER_DEGREE_KELVIN`,
  `KILOJOULES_PER_DEGREE_KELVIN` and `MEGAJOULES_PER_DEGREE_KELVIN` to
  `KELVIN`, `DELTA_KELVIN`, `KELVIN_PER_HOUR`, `KELVIN_PER_MINUTE`,
  `JOULES_PER_KELVIN`, `KILOJOULES_PER_KELVIN` and `MEGAJOULES_PER_KELVIN`. ([e99a12a](https://github.com/jscott3201/rusty-bacnet/commit/e99a12ae630996599590d3e3f03e2187eaebffd2))

- **More kelvin units (Rust and Python API, #2848):** rename
  `JOULES_PER_KILOGRAM_DEGREE_KELVIN`, `WATTS_PER_SQUARE_METER_DEGREE_KELVIN`,
  `VOLTS_PER_DEGREE_KELVIN`, `WATTS_PER_METER_PER_DEGREE_KELVIN` and
  `MINUTES_PER_DEGREE_KELVIN` to `JOULES_PER_KILOGRAM_KELVIN`,
  `WATTS_PER_SQUARE_METER_KELVIN`, `VOLTS_PER_KELVIN`,
  `WATTS_PER_METER_PER_KELVIN` and `MINUTES_PER_KELVIN`. ([e99a12a](https://github.com/jscott3201/rusty-bacnet/commit/e99a12ae630996599590d3e3f03e2187eaebffd2))

- **MS/TP property names (Rust, Python, CLI, TUI, MCP, #2848):** rename
  `MAX_MASTER` to `MAX_MANAGER`, `AUTO_SLAVE_DISCOVERY` to
  `AUTO_SUBORDINATE_DISCOVERY`, `MANUAL_SLAVE_ADDRESS_BINDING` to
  `MANUAL_SUBORDINATE_ADDRESS_BINDING`, `SLAVE_ADDRESS_BINDING` to
  `SUBORDINATE_ADDRESS_BINDING` and `SLAVE_PROXY_ENABLE` to
  `SUBORDINATE_PROXY_ENABLE`. A saved profile whose `[mcp.plan] properties`
  names an old kebab-case spelling fails to load until it is edited; the
  error gives the new name. ([e99a12a](https://github.com/jscott3201/rusty-bacnet/commit/e99a12ae630996599590d3e3f03e2187eaebffd2))

- **Typed names (Rust API, CLI, TUI, MCP, #2848):** rename
  `NetworkPortCommand::RESTART_SLAVE_DISCOVERY` to
  `RESTART_SUBORDINATE_DISCOVERY`. Type and expect the kebab-case forms of
  the new names, such as `kelvin` for `degrees-kelvin`,
  `restart-subordinate-discovery` and `watt-reactive-hours`; a config read
  through the `serde` feature takes only the new names. ([e99a12a](https://github.com/jscott3201/rusty-bacnet/commit/e99a12ae630996599590d3e3f03e2187eaebffd2))

- **Reactive volt-ampere units (Rust and Python API, #2848):** rename
  `VOLT_AMPERE_HOURS_REACTIVE` to `VOLT_AMPERE_REACTIVE_HOURS`,
  `KILOVOLT_AMPERE_HOURS_REACTIVE` to `KILOVOLT_AMPERE_REACTIVE_HOURS` and
  `MEGAVOLT_AMPERE_HOURS_REACTIVE` to `MEGAVOLT_AMPERE_REACTIVE_HOURS`. ([e99a12a](https://github.com/jscott3201/rusty-bacnet/commit/e99a12ae630996599590d3e3f03e2187eaebffd2))

- **Revision 24 on BACnet/SC (Rust API, #2852):** drop calls to
  `ProtocolRevision::check_data_link` and `PicsConfig::check_claim`, and uses
  of `HIGHEST_WITH_SECURE_CONNECT` and `RevisionError::SecureConnectPort`; the
  start makes the checks. To claim 24, give the server builder
  `sc_port_persistence` and `on_reinitialize`, and the link `reconnect`. ([d79013b](https://github.com/jscott3201/rusty-bacnet/commit/d79013b8c869974f9f007ed075d5eec93b95f76c))

- **BACnet/SC ports (Rust API, #2852):** declare an SC port with
  `NetworkPortEntry::sc` (or type 64 or SECURE_CONNECT, never VIRTUAL), each
  with the link's VMAC; build a port object with
  `NetworkPortObject::new_sc`, not `new_non_bip` with VIRTUAL, which stays
  VIRTUAL. ([1ec38e0](https://github.com/jscott3201/rusty-bacnet/commit/1ec38e0525b0e7cae6b05e16f8d835c5423ce39f))

- **BACnet/SC port rows (Rust API, #2852):** `NetworkPortEntry` has an `sc`
  field, an SC port's profile (`None` on other ports; `NetworkPortEntry::sc`
  fills it), so a struct literal names it. An identity or database with an
  SC port needs `with_device_uuid` (the SC server builder fills it from its
  `device_uuid`). ([9ff0dc0](https://github.com/jscott3201/rusty-bacnet/commit/9ff0dc0a3f354986795a8a0d9e4dc18f31db6670))

- **Router port errors (Rust and Python APIs, #2875):** for a request or
  broadcast through a running router to a port that is down, match
  `Error::Transport` of kind `NetworkDown` where code matched `Error::State`
  with `Lifecycle::Closed`, and `OriginateFailure::PortDown` where it matched
  `Stopped`. An answer on a saved reply route still fails as
  `Lifecycle::Closed`. In Python, catch `BacnetTransportError` where code
  caught `BacnetStateError` (neither derives from the other), or catch
  `BacnetError`. ([6f87f7a](https://github.com/jscott3201/rusty-bacnet/commit/6f87f7ae5724c65f169bf3bf1ddc0daf5c7e2813))

- **Claim of an object (Rust API, #2882):** in place of
  `ChannelObject::set_protocol_revision`, add the Channel to a database of
  the claim you want, or call `ObjectDatabase::set_protocol_revision`. A
  wrapper forwards the new `check_claim` and `tell_claim`, passing on the
  token; an object of your own refuses the same claims in both. An object
  taken out of a database keeps its claim, so one claiming less may refuse
  it: lower the first database's claim first, or build the object again. ([d6e92a0](https://github.com/jscott3201/rusty-bacnet/commit/d6e92a0685dc93d3837a2fb8d29952060ea79ceb))

- **BACnet/SC NAK reason (Rust API, #2909):** `ScConnectError::HandshakeNak`'s
  `error_details` is the hub's text escaped (a quote, apostrophe, backslash or
  any character outside printable ASCII) and cut at 256 characters; code that
  compares it with a hub's text should compare with that form. ([40b757f](https://github.com/jscott3201/rusty-bacnet/commit/40b757f9dc91fda1e664adfaeb22ff28320d8ed9))

- **Enrollment summary (Rust API, #2916):** replace
  `request.try_encode(&mut buf)` with `request.encode(&mut buf)`, and handle
  the `Result` where the old `encode` was called. ([aa5995a](https://github.com/jscott3201/rusty-bacnet/commit/aa5995a34693b9fb20a0455032da1369ef6283e7))

- **`WebSocketPort` and `decode_sc_message` (Rust API, #2919):** an
  implementation changes `send(&self, data: &[u8])` to `data: Bytes` and
  `recv` to return `Bytes` (`Bytes::from(vec)` is free). Pass
  `decode_sc_message` a `&Bytes`; with borrowed octets,
  `&Bytes::copy_from_slice(octets)`. The payload now shares the input:
  copy it before keeping it longer than the input. ([6694f0c](https://github.com/jscott3201/rusty-bacnet/commit/6694f0c17646f35939e9f985fad4a30deff6315c))

- **`ScOption` (Rust API, #2919):** replace `ScOption { option_type,
  must_understand, data }` with `ScOption::new(option_type,
  must_understand, data)?`, and read the fields with `option_type()`,
  `must_understand()`, `data()` or `into_data()`. ([6694f0c](https://github.com/jscott3201/rusty-bacnet/commit/6694f0c17646f35939e9f985fad4a30deff6315c))

- **Audit batch staging (Rust API, #2921):** code that matches on `AuditBatchStage` adds an arm for `Held`. Treat
  it as stored nowhere yet: do not acknowledge or forward the batch. A sink of your own never needs to return it. ([977a144](https://github.com/jscott3201/rusty-bacnet/commit/977a144e4d23b89d43a98af106d668b3b5a8ff2b))

- **Audit Log storage (Rust API, #2921):** replace `AuditLogObject::new(..,
  FileAuditLogPersistence::new(path))` with `AuditLogObject::with_file(..,
  path, LockPolicy::Require)`; a backend of your own implements
  `LogStorage`, not `AuditLogPersistence`, and goes to `new` as an `Arc<dyn
  LogStorage>` with a `LockPolicy`. Pass `LockPolicy::WarnIfUnsupported`
  only where there are no locks and one process opens the storage. Back up
  the slots before the first start: 0.16 refuses them after it. ([b63f428](https://github.com/jscott3201/rusty-bacnet/commit/b63f428e5ecff8964ca708e53263a0fe084e620f))

- **Audit Log record numbers (#2921):** a record storage failed to keep spends its number, so numbers can skip
  after a storage failure, and a ReadRange by sequence number that starts at a skipped number returns no items.
  A client reading on from a number it kept should start again from the last number it read, read by time, or
  use AuditLogQuery. ([b63f428](https://github.com/jscott3201/rusty-bacnet/commit/b63f428e5ecff8964ca708e53263a0fe084e620f))

- **Durable log files (#2921):** a Trend Log, Event Log or Trend Log Multiple's files upgrade at this
  release's first open, and 0.16 then refuses them: back them up first. `<path>.journal` and `<path>.lock`
  belong to the log. Back up and restore the slots and the journal together, with the server stopped. One
  process per log; one file descriptor per open log and a second while it writes. Deleting the slots and
  the journal starts afresh. ([fec871a](https://github.com/jscott3201/rusty-bacnet/commit/fec871ad0b701edc973dea2d491f063eb5fde5c1))

- **Durable logs (Rust API, #2921):** replace `FileLogPersistence::new(path)` with
  `FileLogStorage::new(path, LockPolicy::WarnIfUnsupported)`, `with_persistence` with `with_storage` and
  `slot_paths()` with `paths()`; handle `set_commit_cadence`'s `Result`. A backend of your own implements
  `LogStorage` in place of `LogPersistence<R>`, and must keep the contract its documentation sets out for a
  call that is refused and one that fails. ([fec871a](https://github.com/jscott3201/rusty-bacnet/commit/fec871ad0b701edc973dea2d491f063eb5fde5c1))

- **Tool file publish (Rust API, #2921):** drop the first argument of `bacnet_tool::safety::file::publish`,
  calling `publish(path, text, create)`; the temporary file is now `.NAME.PID.COUNT.tmp` beside `path`. ([ab3344e](https://github.com/jscott3201/rusty-bacnet/commit/ab3344e7eb9455b0bb944a289c3b4604ae26f3cb))

- **Hex and MAC text (Rust API, #2926):** for `octets::hex`, `hex_sep` and
  `hex_upper` use `bacnet_types::hex::encode`, `Hex::lower(b).separated(c)`
  and `Hex::upper`; for `VmacHex(v)` write `0x` and `Hex::upper(&v)`. For
  `format_mac` use `MacText::new(link, mac)` with the transport's link, or
  `MacText::guessed(mac)` to keep the guess by length; for `format_sc_mac`
  `MacText::new(Some(DataLink::Sc), mac)`, which writes a 3-octet MAC as
  `0x` and hex where `format_sc_mac` wrote `bip6:0x…`. ([0c97fd6](https://github.com/jscott3201/rusty-bacnet/commit/0c97fd63c8322ea0f7aa9f380e51975aef7aff08))

- **MAC text in MCP and Python (#2926):** code that reads MCP's `router`
  (`network-reject`, `router_busy`), Python's `router` and `busy_router`, or
  `IAmArrival.link_source` as `ip:port`: take an Ethernet MAC as colon hex,
  and a value starting `0x` as the raw MAC (a wrong length, or a link the
  transport doesn't name), which no target takes; pass every other form back
  as a target unchanged. ([0c97fd6](https://github.com/jscott3201/rusty-bacnet/commit/0c97fd63c8322ea0f7aa9f380e51975aef7aff08))

- **Request settings (Rust API, #2928):** replace `apdu_timeout_ms`,
  `apdu_retries`, `apdu_segment_timeout_ms` and `min_request_interval_ms` in
  a `ClientConfig` literal with `requests:
  RequestSettings::new().with_apdu_timeout(Duration::from_secs(3))` and its
  `with_apdu_retries`, `with_segment_timeout` and
  `with_min_request_interval`. `MAX_MIN_REQUEST_INTERVAL_MS` is
  `RequestSettings::MAX_MIN_REQUEST_INTERVAL`. The client and server
  builders' setters are unchanged. ([5bc5b58](https://github.com/jscott3201/rusty-bacnet/commit/5bc5b581b01cc573b25d8c8a4f2802c5cbf44d20))

- **Timeouts (#2928):** give an APDU timeout of 1 to 4294967295 ms; zero was
  accepted before and ended a request at once. Code that matched the texts
  `invalid min-request-interval`, `endpoint session min-request-interval` or
  `invalid apdu-segment-timeout 0 ms` matches `minimum request interval` or
  `APDU segment timeout 0 ms` now. ([5bc5b58](https://github.com/jscott3201/rusty-bacnet/commit/5bc5b581b01cc573b25d8c8a4f2802c5cbf44d20))

- **Host modules, client and test hooks (Rust API, #2929):**
  `SourceAuditor`, `AuditedRequest`, `AuditTarget` and `AuditedOutcome` moved
  from `bacnet_client::client` to `bacnet_client::host`, and
  `BACnetClient::start_on_audited_seat` is a method of its `NodeClient`.
  `ObjectDatabase::lighting_blink_count_internal` (feature `test-support`) is
  `lighting_blink_count`. ([a5cfe60](https://github.com/jscott3201/rusty-bacnet/commit/a5cfe6034108a1eded8bc0368548722e9421e67d))

- **Host modules (Rust API, #2929):** code that reached into hidden items
  imports them from `bacnet_server::host` or `bacnet_endpoint_core::host`;
  the `__endpoint_*` methods, seat fields and ingress methods are methods of
  its traits (`NodeServer`, `NodeSeatedServerBuilder`, `SeatParts`,
  `NodeIngress`, `LeaseHolds`), and `ServerConfig::accepted_reinitialize_audit`
  became `NodeSeatedServerBuilder::on_accepted_reinitialize`. ([33f29fc](https://github.com/jscott3201/rusty-bacnet/commit/33f29fcb0ed1de22cf94fbe578a03d1bdedf034b))

- **Host module paths (Rust API, #2929):** `EndpointReinitializeAudit` is
  `bacnet_server::host::ReinitializeAudit`; `IngressReceivers`' link fields
  are read through `bacnet_endpoint_core::host::NodeReceivers::link()`;
  `network_number::control_writers_requested` is in
  `bacnet_server::test_support` (feature `test-support`). A literal of
  `RequestAdmissionCounters` sets `confirmed_peak_active` or ends with
  `..Default::default()`. ([33f29fc](https://github.com/jscott3201/rusty-bacnet/commit/33f29fcb0ed1de22cf94fbe578a03d1bdedf034b))

- **Host module test hooks (Rust API, #2929):** a notification pool's
  `with_coordinator`, `close`, `join_next` and `admit_terminal` are
  `bacnet_server::test_support`'s `notification_pool`,
  `close_notifications`, `join_notification_worker` and
  `admit_notification_answer` (feature `test-support`).
  `__endpoint_into_database` is `NodeServer::into_database`, which hands the
  server back when it is not on a node's seat. ([33f29fc](https://github.com/jscott3201/rusty-bacnet/commit/33f29fcb0ed1de22cf94fbe578a03d1bdedf034b))

- **Capabilities (Rust API, #2929):** `AuditPolicy`, `StagingSource`,
  `CommandRunner`, `AccessEvents`, `EnrollmentEval`, `CalendarState` and
  `NotificationLogger` moved from `bacnet_objects::traits` to
  `bacnet_objects::host`; update imports. `AuditLog`, `LogBuffer`,
  `FileConfiguration`, `EnrollmentSummaryCapability` and
  `BufferReadyReport` stay where they are, now documented public API. ([0ba4950](https://github.com/jscott3201/rusty-bacnet/commit/0ba4950fd0788211893146deca8b52c562187a68))

- **Links (Rust API, #2929):** `retain_network_port_lease_internal` of
  `TransportPort` and `NetworkLayer` is `retain_network_port_lease`; a
  transport that forwards it renames it. `AuditReporterStatus`'s changing
  methods are methods of `bacnet_objects::host::AuditStatusUpdates`; import
  it. `network_number::DelayedAnswer` is crate-private. ([0ba4950](https://github.com/jscott3201/rusty-bacnet/commit/0ba4950fd0788211893146deca8b52c562187a68))

- **Log hooks (Rust API, #2929):** `AuditLog::forwarding` is
  `BACnetObject::audit_log_forwarding`, which only the built-in Audit Log
  lends; a wrapper forwards it. `LogBuffer::notification_logger` is gone:
  every log carries the stack's own step, so remove an override of it. ([0ba4950](https://github.com/jscott3201/rusty-bacnet/commit/0ba4950fd0788211893146deca8b52c562187a68))

- **Network Ports (Rust API, #2929):** `ObjectDatabase`'s Network Port
  `*_internal` methods (`configured_`, `reserve_` and `publish_` for B/IP
  and B/IPv6, `registered_port`, `network_number`,
  `set_network_port_activation`, `set_network_port_multicast`) are methods
  of `bacnet_objects::host::NetworkPorts`, and `DeviceIdentity`'s of
  `IdentityRegistration`, without the suffix; import the trait.
  `withdraw_network_port_internal` is crate-private. ([0ba4950](https://github.com/jscott3201/rusty-bacnet/commit/0ba4950fd0788211893146deca8b52c562187a68))

- **Runs and staging (Rust API, #2929):** `CommandRun`, `RunPlan`,
  `WriteFailure`, `ChannelDistribution`, `ChannelMember`,
  `StagingWritePlan`, `StagingTargetWrite` and the enrollment-summary
  projection moved to `bacnet_objects::host`;
  `resolve_enrollment_summary_class_internal` is
  `host::resolve_enrollment_summary_class`, and `CreationOnly::initialize`
  is `host::InitialValues::initialize`. ([0ba4950](https://github.com/jscott3201/rusty-bacnet/commit/0ba4950fd0788211893146deca8b52c562187a68))

- **Audit Reporter write filter (Rust API, #2929):**
  `reports_write_internal(property, priority)` is
  `ObjectAuditPolicy::default().effective(&reporter.configuration())` and then
  `.reports(AuditOperation::WRITE, Some(property), priority)`, with the traits
  `AuditReporterState` and `AuditPolicyResolution` of `bacnet_objects::host`
  imported. ([a5cfe60](https://github.com/jscott3201/rusty-bacnet/commit/a5cfe6034108a1eded8bc0368548722e9421e67d))

- **Device and Reporter accessors (Rust API, #2929):**
  `BACnetObject::device_authority_internal` is `device_authority`; a type
  that overrides it or calls it renames it. `audit_reporter` and
  `audit_reporter_mut` keep their names. ([a5cfe60](https://github.com/jscott3201/rusty-bacnet/commit/a5cfe6034108a1eded8bc0368548722e9421e67d))

- **Audit types (Rust API, #2929):** these moved to `bacnet_objects::host`.
  From `audit`: `AuditReporterChangeSink`, `AuditReporterConfiguration`,
  `AuditReporterStatus`, `AuditDeliveryToken`, `AuditLogForwarding`,
  `AuditPolicyAuthority`, `PreparedAuditPolicyWrite`,
  `EffectiveAuditPolicy`, `SelectedAuditReporter`, `TargetAuditAssociation`.
  From `device`: `AuditRecipientChangeSink`, `AuditWriteSource`. ([a5cfe60](https://github.com/jscott3201/rusty-bacnet/commit/a5cfe6034108a1eded8bc0368548722e9421e67d))

- **Audit Reporter methods (Rust API, #2929):** import
  `host::AuditReporterState` for `status`, `confirmed`, `configuration` and
  `captures_changes` (each was `*_internal`), and
  `host::AuditPolicyResolution` for `effective` (was `effective_internal`).
  `monitors_object_internal(oid)` is `configuration().monitors(oid)`, and
  `monitors_unassigned_create_internal(kind)` is
  `configuration().monitors_unassigned(kind)`. ([a5cfe60](https://github.com/jscott3201/rusty-bacnet/commit/a5cfe6034108a1eded8bc0368548722e9421e67d))

- **Audit Reporter authority (Rust API, #2929):** import
  `bacnet_objects::host::AuditReporterRuntime` for `AuditReporterAuthority`'s
  `with_source_owner`, `install`, `uninstall` and `write_property`. Its
  `write_description` is crate-only: write Description through
  `write_property`, which takes the property before the value. ([a5cfe60](https://github.com/jscott3201/rusty-bacnet/commit/a5cfe6034108a1eded8bc0368548722e9421e67d))

- **Host modules, database (Rust API, #2929):** `ObjectDatabase`'s hidden
  methods for hosts are methods of the `bacnet_objects::host` traits
  `HostedDatabase`, `DeviceListReads`, `EventNumbers`, `MembershipChanges`
  and `AuditProtection`, without `_internal`; import the trait.
  `AuditOwnership`, `EventSequence`, `EventSequenceReservation`,
  `MembershipWork` and `MembershipWaker` moved there from `database`, and
  `ServingInternal` is `host::Serving`. ([a5cfe60](https://github.com/jscott3201/rusty-bacnet/commit/a5cfe6034108a1eded8bc0368548722e9421e67d))

- **Device authority (Rust API, #2929):** import
  `bacnet_objects::host::DeviceRuntime` for `DeviceAuthority`'s
  `set_apdu_timing`, `validate_audit_recipient_installation`,
  `install_audit_recipient`, `uninstall_audit_recipient`,
  `write_audit_recipient`, `written_zone`, `has_storage`, `stage_zone_reset`,
  `reset_written_zone` and `release_staged`. ([a5cfe60](https://github.com/jscott3201/rusty-bacnet/commit/a5cfe6034108a1eded8bc0368548722e9421e67d))

- **Enum members are ints (Python API, #2930):** three changes raise no error. `str(ObjectType.DEVICE)` and an f-string give `8`: use `.name` or `!r`. A member with number 0 is false (`ObjectType.ANALOG_INPUT`, `EventState.NORMAL`, `EnableDisable.ENABLE`): test `is not None`. Members of different classes are equal when their numbers are, so don't mix classes as keys of one dict or set. In an audit mask write `(1 << a) | (1 << b)`: `a | b` joins the two numbers. ([df1c144](https://github.com/jscott3201/rusty-bacnet/commit/df1c1446baaea7bd1f707e28c78446d567f2444c))

- **Enum members as values to write (Python API, #2930):** `Device.write` and `preview_write` take a member of any of the 21 enumerations as `value=` and write its number, whatever its class: `ObjectType.DEVICE` for a `units` property is unit 8. For 15 of them it was a `TypeError`. Pass the value's text (`"degrees-celsius"`), which is read for the property's datatype; `PropertyValue.enumerated(member)` checks no class either. ([df1c144](https://github.com/jscott3201/rusty-bacnet/commit/df1c1446baaea7bd1f707e28c78446d567f2444c))

- **Client and server by link (Python API, #2930):** `BACnetClient(transport="sc", sc_hub=...)` is `BACnetClient.sc(hub=...)`: link keywords lose `sc_`, `mstp_` and `ipv6_`, and `transport="router", router=r` is `.router(r)`. All but a server's `device_instance` and `.router`'s router is by keyword. On `.ipv6`, `interface` is required: pass `"::"` for the old default. [All rows](docs/python-api.md#migration-bacnetclient-and-bacnetserver-by-link-2930). ([6181e82](https://github.com/jscott3201/rusty-bacnet/commit/6181e82a7bbb757a63635d10c1827460ad3a14fe))

- **Client and server refusals (Python API, #2930):** now at construction, not at start: a bad `broadcast_address` or B/IPv6 `interface` (`ValueError`, was `RuntimeError`), an SC heartbeat out of range or a zero or broadcast VMAC (`ValueError`, was `BacnetError`), bad MS/TP settings and VMAC lengths. A missing or foreign link keyword is a `TypeError`. A TLS file or serial port `BACnetServer.start()` can't open raises when awaited. ([6181e82](https://github.com/jscott3201/rusty-bacnet/commit/6181e82a7bbb757a63635d10c1827460ad3a14fe))

- **SC defaults (Python API, #2930):** on `BACnetClient.sc` and `BACnetServer.sc`, `key_exchange`, `peer_chain_limit`, `hub_name_check`, `authentication`, `heartbeat_interval_ms` and `heartbeat_timeout_ms` no longer take `None`: leave them out for the same defaults, `"prefer-hybrid"`, `4`, `"required"`, `"any-supported"`, `30000` and `60000`. ([6181e82](https://github.com/jscott3201/rusty-bacnet/commit/6181e82a7bbb757a63635d10c1827460ad3a14fe))

- **Enum values (Python API, #2930):** `from_raw` raises `ValueError` out of range (was `OverflowError`) and for something that isn't a number (was `TypeError`), but takes `8.0`; and an unnamed value's repr is `ObjectType(200)`. An argument that names an enum still takes only a member of its class. [All rows](docs/python-api.md#migration-one-enum-shape-2930). ([df1c144](https://github.com/jscott3201/rusty-bacnet/commit/df1c1446baaea7bd1f707e28c78446d567f2444c))

- **Watch timers (Python API, #2930):** multiply seconds by 1000 and pass an
  int. A client's `watch_lifetime=300` is `watch_lifetime_ms=300_000` and
  `watch_poll_interval=2.5` is `watch_poll_interval_ms=2500`; on
  `Device.watch`, `lifetime=60` is `lifetime_ms=60_000` and
  `poll_interval=2.5` is `poll_interval_ms=2500`. The attributes of a client
  and a `Watch` are renamed the same way. An old keyword raises TypeError,
  an old attribute AttributeError. ([b6e51fd](https://github.com/jscott3201/rusty-bacnet/commit/b6e51fd083ba4f06beb72e6dd1fb847f05b85b92))

- **Direct BACnet/SC (#2954):** act only if a node renews its certificate
  while a peer still holds its old direct connection (it is refused until the
  peer drops that connection; keep retrying), or uses different certificates
  to dial and to accept (use one). See
  [who can replace a direct connection](docs/rust-api.md#direct-peer-membership-and-limits). ([1006912](https://github.com/jscott3201/rusty-bacnet/commit/10069122599ab73b9d4b59ff0c88e5d7d844d0d9))

- **Device audit settings (#2960):** Operations on the Device follow its own
  Auditable_Operations, not the Reporter's. By default that is broader: Device
  writes, DCC, reinitialize, backup and restore are recorded even where the
  Reporter left them out. It is narrower for READ, SUBSCRIPTION and
  NOTIFICATION: to audit reads of the Device, add READ through
  `DeviceObject::set_audit_policy` or Python's
  `configure_audit_recipient(auditable_operations=...)`. ([ccd5b5e](https://github.com/jscott3201/rusty-bacnet/commit/ccd5b5e7fb81ce365ac68bc6e6f4b333f3f7fb69))

- **Elevator Group lift rows (#2961):** Group_Mode, Landing_Calls and
  Landing_Call_Control are served only while a Lift is among the group's
  members: add one with `ElevatorGroupObject::add_member`, or in Python with
  `add_elevator_group(..., members=[...])`. A Schedule's Event_State is gone;
  read Status_Flags instead. ([ccd5b5e](https://github.com/jscott3201/rusty-bacnet/commit/ccd5b5e7fb81ce365ac68bc6e6f4b333f3f7fb69))

- **Elevator Group members (Rust API, #2961):**
  `ElevatorGroupObject::add_member` returns `Result` and refuses an object
  other than a Lift or Escalator with VALUE_OUT_OF_RANGE; handle or
  propagate the error. ([ccd5b5e](https://github.com/jscott3201/rusty-bacnet/commit/ccd5b5e7fb81ce365ac68bc6e6f4b333f3f7fb69))

- **Managed COV (Rust API, #2965, #3188):** rename `ManagedCOVSubscription`,
  `ManagedCOVSubscriptionOptions` and `ManagedCOVSubscriptionEvent` to
  `ManagedCovSubscription`, `ManagedCovSubscriptionOptions` and
  `ManagedCovSubscriptionEvent`. `station()` gives an owned `Station`: drop
  the `.clone()`. To cancel, use the `Station` that `stop()` returns now,
  not one kept from before: a station named by its address may be renewed
  through another router since. ([6adfb69](https://github.com/jscott3201/rusty-bacnet/commit/6adfb69337ff1516f4fac4545fef627229734fc4))

- **MCP revert (#2968):** `bacnet_revert` now asks the client to confirm
  (and arms, with `mcp_arm = "elicit"`) as a T1 write does, or runs under a
  plan grant that covers the write, which it spends; with `mcp_arm =
  "never"` and no plan it reverts nothing. Revert a T2 or T3 entry from the
  bacnet TUI, or attach the agent to it. ([4367641](https://github.com/jscott3201/rusty-bacnet/commit/43676418e795810e431493e4a917f0f180e18a90))

- **Revert reads first (#2968):** a revert leaves an entry whose target no
  longer holds the value written. That can happen with no other writer, on a
  device that stores a value otherwise than the tool encodes it (character
  set, truncation, float resolution). A fresh write of the old value puts it
  back, at that write's tier, and closes the entry. ([4367641](https://github.com/jscott3201/rusty-bacnet/commit/43676418e795810e431493e4a917f0f180e18a90))

- **TUI revert (#2968):** reverting an agent's change, or one of your own
  above T1, now needs an armed session (`W`) and a confirmation per device:
  Enter at T1, `y` at T2, the device instance typed at T3. Your own T1
  changes still revert on the ledger's `y`, armed or not. ([4367641](https://github.com/jscott3201/rusty-bacnet/commit/43676418e795810e431493e4a917f0f180e18a90))

- **MCP profiles (#2969):** a profile with `writes = "never"` and `mcp_writes = "elicit"` no longer serves. To let
  agents write, set `writes = "session"` in `[safety]`; to keep it read-only, take `mcp_writes`, `mcp_arm` and
  `[mcp.plan]` out of `[mcp]`. Neither needs authorizing again. ([55e3580](https://github.com/jscott3201/rusty-bacnet/commit/55e35806d5214a0c4f17645213f73dba151c57a4))

- **GPIO direction control (Rust API, #2970):** pass the line's baud rate to
  `GpioDirectionPort::new` and `GpioDirectionPort::with_post_tx_delay`,
  after `active_high` (and before `post_tx_delay_us`). It must be the rate
  the inner serial port was opened at; nothing checks that. See [GPIO
  direction control](docs/rust-api.md#gpio-direction-control-rs-485-hats). ([e718475](https://github.com/jscott3201/rusty-bacnet/commit/e7184756bb3cafa2d2c8f928b25593f93880a8a5))

- **bacnet-tool previews (Rust API, #2973, #3050, #3117):** a
  `safety::Planned` built by hand sets `why` (the reason the change is above
  T1) and `person_only` (why only a person may send it), and a
  `safety::Preview` sets `why` and `reverts: false`; `None` where there is
  no reason. Only `plan::undo_preview` makes a revert's preview, whose
  writes the desk's revert sends one WriteProperty each, newest first. ([17e185d](https://github.com/jscott3201/rusty-bacnet/commit/17e185d18645937b3e7377d340c4f01458601259))

- **Tool, MCP and PICS types (Rust API, #2852, #2973, #2979):**
  `bacnet_mcp::policy::PlanGrant::covers` takes `(object_type, property)`
  where it took a property; a match on `bacnet_tool::safety::FrontEnd` needs
  a `Cli` arm; `PicsScTls::declares_a_role` is gone. ([17e185d](https://github.com/jscott3201/rusty-bacnet/commit/17e185d18645937b3e7377d340c4f01458601259))

- **Write tiers (TUI and MCP, #2973):** A write off the T1 allow-list takes
  `y` or the device instance typed at any priority (an Accumulator's
  Present_Value at 16 takes `y`). Over MCP name such a property in
  `[mcp.plan]` `properties`, or confirm it in an attached TUI. A plan never
  covers a write the object type tiers, nor priority-for-writing,
  references, recipient lists, address bindings or schedule contents, and
  the strongest group is refused: a
  person sends those from the bacnet TUI. ([17e185d](https://github.com/jscott3201/rusty-bacnet/commit/17e185d18645937b3e7377d340c4f01458601259))

- **CLI writes for a person only (#2979):** Off a terminal, a `write` or
  `writem` holding a Command object's Present_Value, a Program's
  Program_Change or a Network Port's Command is refused (`person-only`,
  status 4), whatever `--accept-tier` says: run it at a terminal. An OS user
  (`USER`, or `USERNAME`) the ledger can't name is refused too
  (`principal-unusable`), as is a write the planner refuses (`blocked`). ([8e807fa](https://github.com/jscott3201/rusty-bacnet/commit/8e807fae10426b45b4fec9ea2fd8190116f40415))

- **CLI writes on a profile (#2979):** Give `write` and `writem`
  `--profile NAME`, a profile made in `bacnet tui` that allows write sessions
  and carries its authorization; its transport replaces the transport flags,
  which are refused beside it. A write is refused while a TUI or MCP server
  is connected on that profile, and in builds without the `tui` feature.
  Priority 6 needs a `dangerous` profile. ([8e807fa](https://github.com/jscott3201/rusty-bacnet/commit/8e807fae10426b45b4fec9ea2fd8190116f40415))

- **CLI write tiers and output (#2979):** Off a terminal a T2 or T3 write
  needs `--accept-tier t2` or `t3`; `--yes` never covers it, and every
  `writem` is at least T2. A number is sent as the datatype the property
  holds, as in the TUI. JSON output is `{status, message, device, tier,
  results}`, each result with its outcome and ledger entry; refusals have
  new reasons and `tier` and `audit` fields. ([8e807fa](https://github.com/jscott3201/rusty-bacnet/commit/8e807fae10426b45b4fec9ea2fd8190116f40415))

- **bacnet-tool ledger and desk (Rust API, #2969, #2985, #2988):**
  `Ledger::open` fails with `OpenError`, and `desk::prepare` and
  `Desk::prepare` with `Unplanned`, not `String`. Pass `desk::prepare` the
  ledger with the writer's `Origin` (`Origin::tui()` or
  `Origin::mcp(principal)`), not `Ledger::written_by`. `Desk::revert` returns
  `Undone` rows and `bacnet_mcp::attach::DeskJob::run` `desk::Sent` rows, not
  pairs; a `Sent` built by hand sets `audit`. ([3f9f632](https://github.com/jscott3201/rusty-bacnet/commit/3f9f6326fd277c6989f63dccdf9cfe41c846ea90))

- **Ledger format 2 (#2988):** a `ledger.json` written by 0.16 or earlier
  loads only when empty: revert its entries with that release first, or by
  hand from the file. A file naming a writer no release writes is refused
  too, and in Rust `McpServer::new` refuses a principal no entry may name. ([858b220](https://github.com/jscott3201/rusty-bacnet/commit/858b2200993f6c447331176764c35f4d032d850e))

- **Quoted strings (#2993):** a shown string (CLI JSON `value`, `datum`,
  `items` and `values`; Python `Value.text`; bacnet-ops `format`) escapes
  `"`, `\` and hidden characters; read the exact text from `decoded`,
  Python's `Value.data` or `quoted::unquote`. A typed double-quoted string
  takes only `\"`, `\\` and `\u{..}`, and nothing after its closing quote:
  write `"C:\temp"` as `"C:\\temp"`, or single-quoted in the TUI bar. ([6adfb69](https://github.com/jscott3201/rusty-bacnet/commit/6adfb69337ff1516f4fac4545fef627229734fc4))

- **Command priority errors (Rust API, #2995):** `Priority::new`, its
  `FromStr` and `TryFrom<u8>`, and `write::one_priority` return
  `bacnet_ops::error::ParseError` (`what`, `input`, `reason`), not `OpsError`.
  `?` into `OpsError` and the shown text are unchanged. `?` into your own
  error with only `From<OpsError>`, or a `Result<Priority, OpsError>`
  annotation, no longer compiles: add `.map_err(OpsError::from)` or a
  `From<ParseError>`. A match on `OpsError::Parse` reads `ParseError`'s
  fields. ([7e2d8a6](https://github.com/jscott3201/rusty-bacnet/commit/7e2d8a69e480a50bc71cc37fe1a7f8add64fd619))

- **BACnet/SC test seam (Rust API, #2995):** `bacnet_transport::sc_frame::admission`,
  the hidden module behind `test-support`, is gone. The checks are
  `bacnet_sc_codec::admission` now, also hidden and not a stable API; a
  harness that used them depends on `bacnet-sc-codec`. ([c084d0d](https://github.com/jscott3201/rusty-bacnet/commit/c084d0d176f2da6f2b04c77bc94de4f2995e7f7f))

- **Reporting counters (Rust API, #2999):** call `Reporter::take_counters`
  regularly and add each take to your own totals; `counters` only looks. Read
  the live subscriptions from `Reporter::table().len()` or `CovTable::len()`;
  `notifications_throttled_peer` is only in the server's type. For the result
  of `BACnetServer::cov_counters`, import `CovCounters` from
  `bacnet_server::cov`. ([62d5ebc](https://github.com/jscott3201/rusty-bacnet/commit/62d5ebc6f977e92d2bc69cde5ce84acd5dbd8015))

- **Confirmation text (MCP, #3002):** a program that reads it finds each
  value after a label. A write's `- TARGET: 55 -> 42` is now `- TARGET`,
  then `now: 55` and `writes: 42`. An old value that couldn't be read is
  `?`; it was `NULL`, which now means an empty priority slot only. ([6d35a57](https://github.com/jscott3201/rusty-bacnet/commit/6d35a573d91574a69ef0561b278976823f301d2b))

- **PICS (Rust API, #2852, #3014):** code that builds a `Pics` by hand adds the fields `sc_ports` and `ip_ports`, both empty for a device without such ports. ([59b0371](https://github.com/jscott3201/rusty-bacnet/commit/59b03716a3db27812f8b12c73c529392e79df11d))

- **Dropped requests (#3037):** a dropped request's invoke ID is held in
  the client's one pool for every device (256, or a seated client's
  share), so dropping more than about that many per APDU timeout (30 to 40
  a second at the default 6 s, as with a 1 s caller timeout around 37 or
  more requests at once) gets an immediate "invoke IDs exhausted" refusal.
  Set the APDU timeout to what the devices need instead; per-device holds
  are #3051. ([6749d2c](https://github.com/jscott3201/rusty-bacnet/commit/6749d2c1fa64b8df6aebbebb8f7168e93581d12c))

- **One front end per profile (#3038):** `bacnet mcp serve` and a TUI
  session no longer share a profile, in either order: a server started
  beside a connected TUI exits 1 before reading stdin, a TUI beside a server
  gets a retryable connect error, and a second `bacnet tui` doesn't connect.
  Give the TUI its own profile or attach the agent (`bacnet mcp connect`);
  passive watching needs B/IP with `share_port` on both. Holders are named
  with their pid, not on Windows; a 0.16.0 binary takes no marker. ([828f4e7](https://github.com/jscott3201/rusty-bacnet/commit/828f4e78711a16d41f735f9c892f60c70f484347))

- **Enumerated text (#3046):** where no known enumeration covers an
  enumerated value (Tags, a Schedule's or Channel's value, a proprietary
  property), the shown text (CLI JSON `value`, Python `Value.text`, the TUI
  and MCP) is `enumerated:N`, not `N`, and a life safety, Binary Lighting
  Output, Access Door or Load Control state is its name; read the number from
  `decoded` or Python's `Value.data` instead of parsing the text. A `match` on
  `ResolvedEnum` with no wildcard needs the three new variants. ([40be5de](https://github.com/jscott3201/rusty-bacnet/commit/40be5de610fb0bd215053899c981344954e3a3b8))

- **Audit Log sinks (Rust API, #3088):** a custom `AuditLogNotificationSink` that overrides
  `stage_notification_batch` takes `notifications: Arc<[BACnetAuditNotification]>` instead of a slice; borrow it
  with `&*notifications` where the old body used the slice. ([6273521](https://github.com/jscott3201/rusty-bacnet/commit/62735213e74159449401bf6cb767524da7ee5efc))

- **Object_List reads (Rust API, #3130):** `bacnet_ops::client::ListRead` is
  `#[non_exhaustive]`: match its fields with `..`, and take one from a read
  rather than build it. ([f0c4b43](https://github.com/jscott3201/rusty-bacnet/commit/f0c4b43f240f03d6cdceb0195a1e10891877ca37))

- **Watch options and snapshots (Rust API, #3137, #3138, #3188, #3233):**
  `watch::hub::WatchOptions` gains `check_every`, `max_subscriptions` and
  `silent_after`: end a literal with `..WatchOptions::default()`.
  `watch::hub::Snapshot` gains `checks`, `check_failures`, `silences` and
  `restarted`: end a literal with `..Snapshot::default()` and a pattern with
  `..`. A match on `watch::Via` needs a `Check` arm. ([e4d1fe8](https://github.com/jscott3201/rusty-bacnet/commit/e4d1fe82fb38315b5fd9459f713ec14913a72841))

- **Input updates out of service (Rust and Python API, #3156):**
  `set_present_value_local` no longer fails with WRITE_ACCESS_DENIED on an
  Input whose Out_Of_Service is TRUE. Code that used the error to notice that
  state reads Out_Of_Service instead, and code that set the value again after
  the return can stop. Python's `add_analog_input` takes `present_value=None`
  by default, not 0.0; the Input still starts at 0.0. ([82586c7](https://github.com/jscott3201/rusty-bacnet/commit/82586c7c37843ebd724bc328eee01da45a50aae0))

- **Link stopped under a client (Rust API, Python API, #3160):** A link its owner stops or aborts under a running client, or a router stopped or dropped under its application port, now cuts off the client's open requests at once (`Error::RequestCutOff { sent: true }`), where they waited for their timeout, and refuses later ones as closed (`Lifecycle::Closed`), where B/IP, B/IPv6 and Ethernet gave `Lifecycle::NotRunning`, which can still come in the moment before the client sees the close. ([0912c7c](https://github.com/jscott3201/rusty-bacnet/commit/0912c7cc73d41433c89e29e2eaf0870048459f34))

- **Receive end (Rust API, Python API, #3160, #3173):** when a client's link
  fails under it, its requests end at once with `Error::ReceiveEnded`
  (Python `BacnetError`), where they got a cut-off, the link's refusal or a
  timeout; `routing_table` gives `RoutingTableError::ReceiveEnded`, not
  `ClientStopped` (Python `BacnetStateError`). `sent: true` in it means the
  outcome is unknown: read a write back. Watch `receive_ended()` and open
  the link again with a new client. ([0912c7c](https://github.com/jscott3201/rusty-bacnet/commit/0912c7cc73d41433c89e29e2eaf0870048459f34))

- **Custom transports (Rust API, #3160):** A `TransportPort` implemented outside the workspace overrides the new `closed_on_purpose()` to return `true` from the moment its owner's stop or abort closes the link, and before its receive queue closes, until the next start. A wrapper forwards it to the transport it wraps. With the default `false`, every such stop under a client reads as a failed link, and the client's requests end with `Error::ReceiveEnded`. ([0912c7c](https://github.com/jscott3201/rusty-bacnet/commit/0912c7cc73d41433c89e29e2eaf0870048459f34))

- **Request limits (Rust API, #3188, #3231):** `RequestLimits::turn` returns
  `Result<Turn, TogetherError>`: add `?`, which converts into `OpsError` and
  `Error`. For `limits.slot(network)` before a later request of one `Turn`,
  write `turn = limits.again(turn).await?`; for `slot` or `acquire` before a
  request to no single device, `limits.without_turn(network).await?`. A task
  that holds a `Turn` for a device behind a router and takes one for another
  there waits for ever: drop the first. ([0fa38fb](https://github.com/jscott3201/rusty-bacnet/commit/0fa38fb57f0fb688027b065762763f810a9ba6ca))

- **Silent devices in a watch (#3188):** `State::Unreachable` (Python
  `"unreachable"`) and its `why` no longer mean that a point isn't
  subscribed: a subscribed point has both while its device is silent, and
  `watch::hub::Snapshot::source` stays `Source::Cov`. In Rust,
  `poll_backoff` spaces a silent device's probes, not its polls, and
  `MissingDevice::Fail` gives up only a point whose device no way was ever
  known to. ([7b71c38](https://github.com/jscott3201/rusty-bacnet/commit/7b71c38c6565ee7efc06b3398576c2860dc2c681))

- **Hidden items (Rust API, #3189):** `bacnet_tool::safety`: write through
  `desk`, not the now private `Ledger::begin` and `Ledger::finish`, and read
  `Planned::notes`, not `RESIZE`. `bacnet-device-core`'s hidden test hooks
  are behind its `test-support` feature. ([7dda6e9](https://github.com/jscott3201/rusty-bacnet/commit/7dda6e933da2940ce5a2fedf6fa5b1829436c66b))

- **Router application (Rust API, #3191):** in place of
  `into_application_ports()`, give `into_application_port()` to
  `Node::builder(Prebuilt::new(port)).device(identity).database(db)`: the
  node serves, and its `client()` asks. A client or a server alone takes the
  same port. As before, a port starts once: restart the router before the
  next start. ([4b1ec51](https://github.com/jscott3201/rusty-bacnet/commit/4b1ec51301280c2abf680cae3e43fe099f05be8c))

- **Router application (Python API, #3191):** pass `application=True` for
  either string. Replace `BACnetServer(1234, "Name", transport="router",
  router=r)` with `BACnetNode.router(r, 1234, device_name="Name")`, add
  objects to `node.server`, send from `node.client`, and call the node's
  `start()` and `close()`. A `BACnetClient` alone is
  `BACnetClient.router(r)`. Add one `add_bip_network_port` per router port,
  and restart the router before another start on it. ([4b1ec51](https://github.com/jscott3201/rusty-bacnet/commit/4b1ec51301280c2abf680cae3e43fe099f05be8c))

- **Endpoint calls (Python API, #3192):** `await endpoint.client()` and `.server()` become `node.client` and `node.server`, which the node alone stops. `endpoint.add_*(present_value=...)` is the same on `node.server`. `frames`, `i_am_arrivals`, `read_bdt`, `read_fdt`, `foreign_registration`, `connection_events`, `connection_status` and `sc_peer_info` are `node.client`'s. `EndpointStatus` is `NodeStatus`. ([b8b2c34](https://github.com/jscott3201/rusty-bacnet/commit/b8b2c34bf5c1a47e13bb1540c2d7d1751ea7d34f))

- **Endpoint classes (Python API, #3192):** on `BACnetNode` peers may write and set the clock by default: pass `mutation_policy="read_only"` and `time_sync_policy={"enabled": False}` to keep them out. `network_port_instance` defaults to 1 on every link; `ScEndpoint` had 2. `add_audit_reporter` takes `audit_level` and `auditable_operations` only for the `source_audit_reporter` one, and raises `ValueError` for any other. ([b8b2c34](https://github.com/jscott3201/rusty-bacnet/commit/b8b2c34bf5c1a47e13bb1540c2d7d1751ea7d34f))

- **Endpoint keywords (Python API, #3192):** everything after `device_instance` is by keyword, and link keywords lose their prefix (`sc_hub=` is `hub=`, `mstp_baud=` is `baud=`). `segmentation=` is `segmentation_supported=` and `read_work_limit=` is `rpm_max_result_elements=`. With `extended_frames=True`, MS/TP's `max_apdu` defaults to 1476, not 480. [All rows](docs/python-api.md#migration-the-endpoint-classes-to-bacnetnode-3192). ([b8b2c34](https://github.com/jscott3201/rusty-bacnet/commit/b8b2c34bf5c1a47e13bb1540c2d7d1751ea7d34f))

- **Watch bindings and reasons (Rust API, #3234):** a `match` on
  `watch::Binding` needs an arm for `Exactly { address, instance }`.
  `watch::Why::Replaced { found, .. }` holds an `Option<u32>`: match
  `Some(found)` where the instance is needed, and say "another device" for
  `None`. In Python, `why.found` can be `None` for `"replaced"`; it was
  already optional. ([f7b8713](https://github.com/jscott3201/rusty-bacnet/commit/f7b8713928b6039aea99a4a5fb0c4d99841efcfb))

- **Renewals under request limits (Rust API, #3241):** replace
  `with_renewal_gate(limits.gate(&device))` by
  `with_renewal_turns(limits.renewals(&device))`, or implement `RenewalTurns`
  over a gate of your own. A host that took `RequestLimits::gate` to keep its
  own requests to one at a time takes `limits.turn(&device).await?` for each,
  which also waits for a place at the rates. ([dfb5384](https://github.com/jscott3201/rusty-bacnet/commit/dfb538452d80bbc9a158f53d1897510950916c03))

- **Placement by instance (Rust API, #3268):** pass `Client::confirm_among`
  the network as its second argument (`None` for a bare instance), and all
  claims that the discovery table has there: another one makes it
  `Ambiguous`. Take `at` from the `RevertTo` that `revert_address` returns.
  `Placement` can no longer be built by hand. ([0ac93c4](https://github.com/jscott3201/rusty-bacnet/commit/0ac93c4570a9fc8f244590572990cae8ca86ddaf))

- **Port_Filter on a router (#3379):** Leave a Notification Forwarder's `port_filter` out, and the start fills it in with every router port enabled, or name each port once: Port IDs 1 to n, in the order the router was given its ports. `[(0, true)]`, which fits a device with one network port only, now refuses the start. ([b49fc5b](https://github.com/jscott3201/rusty-bacnet/commit/b49fc5b92189eaee071bac29221632792dac18e3))

### Security

- **Wire:** One datagram claiming a B/IPv6 peer's VMAC redirected its traffic.
  The VMAC now stays bound to the address it was heard at: a unicast frame
  from elsewhere is dropped, and the binding moves only if the old address
  doesn't answer, or was known only from a forwarded frame (#2837). ([d9f3c21](https://github.com/jscott3201/rusty-bacnet/commit/d9f3c21a7bb5b0f3396066af06a3c261afa7eb93))

- A flood of forged answers carrying a node's own network number could fill
  its client's queue and crowd out the real answer to a request. They now get
  only a limited part of the queue (#2837). ([70d4523](https://github.com/jscott3201/rusty-bacnet/commit/70d45238b870a52a42544ed27d6f37a77c1bc81e))

- **Wire:** A station could have a router relay back a forged answer from a
  remote device. Routers, `BACnetRouter` included, now drop a frame whose
  source network lies behind another port, without a reject, and count it
  (`source_behind_other_port_drops`, in Python's `counters()` too) (#2837). ([70d4523](https://github.com/jscott3201/rusty-bacnet/commit/70d45238b870a52a42544ed27d6f37a77c1bc81e))

- **Breaking (Rust API):** BACnet/SC errors hold nothing raw or unbounded
  from a peer: TLS refusals, a hub's NAK reason and close reasons are escaped
  and cut, and a name refusal lists 3 of the certificate's names in place of
  all of them; the CLI prints errors escaped (#2909). ([40b757f](https://github.com/jscott3201/rusty-bacnet/commit/40b757f9dc91fda1e664adfaeb22ff28320d8ed9))

- **Breaking (wire):** Only the certificate that holds a direct BACnet/SC
  connection replaces it; another claiming its device UUID gets a
  duplicate-VMAC refusal. A listener drops a peer silent for the idle
  bound even while writing to it. Password throttling counts direct
  peers by certificate (#2954). ([1006912](https://github.com/jscott3201/rusty-bacnet/commit/10069122599ab73b9d4b59ff0c88e5d7d844d0d9))

- **Breaking (MCP):** `bacnet_revert` sent any revert unasked. A revert now counts as the
  write that puts the old value back: it takes that write's tier, or a plan
  grant that covers it; the client confirms T1 ones, and the rest are left for
  a person, listed in `skipped` (#2968, #2973). ([4367641](https://github.com/jscott3201/rusty-bacnet/commit/43676418e795810e431493e4a917f0f180e18a90))

- **TUI:** revert-all (`R`) and the exit guard's `r` asked for one `y`,
  whatever they sent. An agent's change, or one above T1, now needs an armed
  session and a confirmation for each device; a person's own T1 changes keep
  the `y` (#2968). ([4367641](https://github.com/jscott3201/rusty-bacnet/commit/43676418e795810e431493e4a917f0f180e18a90))

- **MCP:** `bacnet_discover` with a range could send a directed Who-Is to a
  broadcast, multicast or loopback address. It now refuses those and the
  profile's own address, whether or not a device was found there (#2969). ([55e3580](https://github.com/jscott3201/rusty-bacnet/commit/55e35806d5214a0c4f17645213f73dba151c57a4))

- A write, revert, `:dcc` or `:reinit` was sent even when the profile's audit
  log couldn't record it. It is now recorded first or not sent, from `bacnet
  write`, the TUI and MCP; one already sent whose outcome can't be recorded
  says so in its result (#2969). ([55e3580](https://github.com/jscott3201/rusty-bacnet/commit/55e35806d5214a0c4f17645213f73dba151c57a4))

- `bacnet mcp serve` and `authorize` used an existing profile workspace
  unchecked. They now refuse a symbolic link, another user's directory or, on
  Windows, one open to others, and say what to change; your own looser one is
  narrowed to 0700 (#2969). ([55e3580](https://github.com/jscott3201/rusty-bacnet/commit/55e35806d5214a0c4f17645213f73dba151c57a4))

- On Windows, MCP was served from a profile workspace whose access list let
  another user read or change new files in it through an inherit-only entry.
  Such a workspace is now refused, as one with a direct entry was (#2969). ([55e3580](https://github.com/jscott3201/rusty-bacnet/commit/55e35806d5214a0c4f17645213f73dba151c57a4))

- **Breaking (MCP):** `bacnet mcp serve` and `bacnet mcp authorize` refuse a profile that sets `writes = "never"` in
  `[safety]` and `mcp_writes = "elicit"` in `[mcp]`: `never` now wins there, as it does in the TUI (#2969). ([55e3580](https://github.com/jscott3201/rusty-bacnet/commit/55e35806d5214a0c4f17645213f73dba151c57a4))

- One answer from a routed host could keep a B/IPv6 node from starting, as a
  VMAC collision. A start now counts only a source on the link (a filter, not
  proof against a forged source), and probes a Device instance's VMAC once
  more before it refuses (#2971). ([d9f3c21](https://github.com/jscott3201/rusty-bacnet/commit/d9f3c21a7bb5b0f3396066af06a3c261afa7eb93))

- A flood of B/IPv6 sources could push real peers out of a node's address
  table. Each on-link address now gets at most 16 entries and each off-link
  /64 1,024, and a peer heard directly in the last 5 minutes is never replaced
  (#2971). ([d9f3c21](https://github.com/jscott3201/rusty-bacnet/commit/d9f3c21a7bb5b0f3396066af06a3c261afa7eb93))

- **Breaking (tool safety):** A write is T1 only on a short allow-list, at
  priority 9 to 16 or none; the rest T2, commanding and safety ones T3.
  MCP plans never cover a write the object type tiers, nor priority,
  address, target, recipient or schedule properties; person-only writes
  are refused (#2973). ([17e185d](https://github.com/jscott3201/rusty-bacnet/commit/17e185d18645937b3e7377d340c4f01458601259))

- **CLI:** `--allow-write` alone sent a `write` that only a person should make
  (a Command object's Present_Value, a Program's Program_Change, a Network
  Port's Command). It now goes only at a terminal, once the device instance is
  typed; no option replaces that (#2979). ([8e807fa](https://github.com/jscott3201/rusty-bacnet/commit/8e807fae10426b45b4fec9ea2fd8190116f40415))

- **Breaking (CLI):** One-shot `write` and `writem` sent with no tier, ledger
  or audit record. They now run on a profile (`--profile NAME`) through the
  TUI's planner: the TUI lists and reverts them, and T2 and T3 need a typed
  confirmation or `--accept-tier` (#2979). ([8e807fa](https://github.com/jscott3201/rusty-bacnet/commit/8e807fae10426b45b4fec9ea2fd8190116f40415))

- The TUI and MCP server trusted the write ledger file. One that this release
  couldn't have written is now refused whole, left in place and never reverted
  from; values are shown as their bytes decode, not as the file's text
  (#2985). ([3f9f632](https://github.com/jscott3201/rusty-bacnet/commit/3f9f6326fd277c6989f63dccdf9cfe41c846ea90))

- A revert could undo another writer's change to the same property. The write
  ledger now keeps each writer's changes apart: a revert puts back only its
  own writer's, and waits, naming the other writer, while their later change
  stands (#2988). ([858b220](https://github.com/jscott3201/rusty-bacnet/commit/858b2200993f6c447331176764c35f4d032d850e))

- Some invisible characters (U+2065, and the unassigned ones from U+E0080 to
  U+E0FFF) passed through the screens and MCP text unseen.
  `bacnet_types::text::HIDDEN` now holds every default-ignorable code point
  (#2993). ([6adfb69](https://github.com/jscott3201/rusty-bacnet/commit/6adfb69337ff1516f4fac4545fef627229734fc4))

- **Breaking (Rust and Python API):** a character string, a tag's name and
  a host name show quoted, with `\"`, `\\` and `\u{..}` for quotes,
  backslashes and control or hidden characters, so device text can't fake
  a confirmation's two values or reach a terminal raw; the grammar reads
  it back (#2993). ([6adfb69](https://github.com/jscott3201/rusty-bacnet/commit/6adfb69337ff1516f4fac4545fef627229734fc4))

- **Breaking (confirmation text):** write and revert confirmations in the
  TUI, the one-shot CLI and MCP give each value a labelled line, so text in
  one can't pass for the other or for an arrow (#3002). An MCP host
  narrower than 80 columns can still wrap a value. ([6d35a57](https://github.com/jscott3201/rusty-bacnet/commit/6d35a573d91574a69ef0561b278976823f301d2b))

- Device text in the CLI's JSON output could carry control characters to a
  terminal. It and `Inventory::to_json` now write DEL, the C1 controls and
  invisible characters as `\uXXXX` escapes (`bacnet_ops::format::json`); a
  JSON reader gets the same string (#3003). ([290f3b4](https://github.com/jscott3201/rusty-bacnet/commit/290f3b4dc0a122c14d694cd55800fe1d4088d96c))

- **TUI:** A write, revert or exit-guard confirmation, an attached agent's
  batch included, cut off what didn't fit the screen and still sent it. It now
  lists every change in the order sent, pages a long list (`PgDn`, `PgUp`),
  and sends only once every page was shown (#3021, #3050). ([b91fc84](https://github.com/jscott3201/rusty-bacnet/commit/b91fc846dea996fbbb464c321c1f7a48e8536395))

- **Breaking (tool safety):** File_Size of a File that a device's BACnet/SC
  port names is for a person only in the CLI, TUI and MCP server, as is any
  File there when the ports can't be read. `file-write` refuses such a File,
  or for an unread port needs a terminal and `--profile` (#3117). ([46fb508](https://github.com/jscott3201/rusty-bacnet/commit/46fb508c4f32d047b519339c46d6faa275246ae9))

- `bacnet delete-object` deleted any File, a BACnet/SC port's certificate
  included. It now asks the device which instance it is and refuses a File
  that one of its ports names; when the ports can't be read, only a person at
  a terminal can delete it, with `--profile` (#3130). ([f0c4b43](https://github.com/jscott3201/rusty-bacnet/commit/f0c4b43f240f03d6cdceb0195a1e10891877ca37))

- The locked `serde_json` moves to 1.0.157, past three advisories (RUSTSEC-2026-0649, -0650, -0659). The one that matters here is a stack overflow when parsing deeply nested JSON from an untrusted source, as the MCP server does. ([d1fa0ed](https://github.com/jscott3201/rusty-bacnet/commit/d1fa0ed54b15003cdcbfba07d68cfcd8ce9c6828))

### Added

- **Rust API:** `bacnet_endpoint::Node::builder(link)` makes a node over any
  link: `device(identity)` gives a full client and a full server on that one
  link, `silent_client()` a client that serves no Device. It replaces the
  endpoint builders (#2617). ([82ef072](https://github.com/jscott3201/rusty-bacnet/commit/82ef072132167060b3d8b010f2067837b745a021))

- **Python API:** `BACnetNode` runs a full client and, with a Device, a full
  server on one link: `.bip`, `.ipv6`, `.sc`, `.mstp`, and `.router` on a
  `BACnetRouter`. It takes `BACnetServer`'s server keywords and defaults;
  `silent=True` gives a node with no Device (#2617, #3191). ([5f165cd](https://github.com/jscott3201/rusty-bacnet/commit/5f165cd503628bf7613b6b2388a00eddbad9408d))

- **Python API:** `BACnetServer.add_audit_reporter` takes `audit_level`, `auditable_operations` and `issue_confirmed_notifications` for the Reporter a `BACnetNode`'s `source_audit_reporter` names, which needs the first two. Any other Reporter given one is a `ValueError` (#2617). ([d70da0e](https://github.com/jscott3201/rusty-bacnet/commit/d70da0e8da3fd438f83e2e1af041a28e529b0dd0))

- **Python API:** `mutation_policy="read_only"` on `BACnetServer` and
  `BACnetNode` refuses peers' writes, creates and deletes and still answers
  COV subscriptions. **Rust API:** `bacnet_endpoint::read_only_allows` names
  what that stance lets through (#2617). ([e3fc45f](https://github.com/jscott3201/rusty-bacnet/commit/e3fc45f7e7affd24bf3501359f8b17e7a2559f4b))

- **Rust API, Python API:** A node counts the network-number messages it
  dropped because their queue was full (`number_control_full_drops`, in
  `ClassifierCounters` and `BACnetNode.status()`), and logs full-queue drops
  when the 10-second log interval ends, not only at the next drop (#2640). ([5db203e](https://github.com/jscott3201/rusty-bacnet/commit/5db203e5189efddab6b0ba5324a807d8f65163f6))

- The enum tables name the values published through revision 30, so values
  such as unit 47828 print by name, not number, in the CLI, TUI, MCP and
  Python. **Rust API:** `introduced_in()` says which revision added a member.
  Addendum cp's new types are not named yet (#2848, #2860). ([e99a12a](https://github.com/jscott3201/rusty-bacnet/commit/e99a12ae630996599590d3e3f03e2187eaebffd2))

- `BACnetClient::check_request_size` says whether a confirmed request
  could go to a device, sized and refused as `confirmed_request` would,
  without sending anything (#2852). ([b0c0c2f](https://github.com/jscott3201/rusty-bacnet/commit/b0c0c2f34319e81c2133bcd860097a6b6c0156aa))

- `bacnet sc-cert` stages, validates and activates a BACnet/SC port's
  certificates, a step a command, each needing --profile and the device
  instance typed at a terminal. A file that isn't the slot's certificate is
  refused first; an activation with nothing pending sends nothing (#2852). ([b0c0c2f](https://github.com/jscott3201/rusty-bacnet/commit/b0c0c2f34319e81c2133bcd860097a6b6c0156aa))

- BACnet/SC links take a disconnect wait, 1 to 300 seconds (default 1): how
  long a failover, a return to the primary hub or a closing outbound direct
  connection waits for the peer's Disconnect-ACK. A stop waits at most 2
  seconds (#2852). ([9ff0dc0](https://github.com/jscott3201/rusty-bacnet/commit/9ff0dc0a3f354986795a8a0d9e4dc18f31db6670))

- The BACnet/SC certificate inspection says whether a certificate is marked as
  a CA's, or why that isn't known: `ca` on `ScInspectedCertificate`, in Rust
  and Python (#2852). ([b0c0c2f](https://github.com/jscott3201/rusty-bacnet/commit/b0c0c2f34319e81c2133bcd860097a6b6c0156aa))

- The Audit record of a BACnet/SC port activation names the SHA-256 of each
  certificate in effect after it (#2852). ([b95ee51](https://github.com/jscott3201/rusty-bacnet/commit/b95ee51ef8b5c4ec0895fa5747bf04951a9f0c64))

- **Rust API:** a BACnet/SC port activation saves what it puts into effect
  to the server builder's `sc_port_persistence`, an `ScPortPersistence`,
  before the swap and puts it back on a refusal; a port takes changes only
  with that storage (#2852). ([7f3e358](https://github.com/jscott3201/rusty-bacnet/commit/7f3e35821faf3a8c255a2ff2c0eaf24c324a05d3))

- **Rust API:** `BACnetServer::sc_port(instance)` lets the application stage,
  validate and activate changes to its own BACnet/SC ports, with no policy
  asked; `sc_port_activation()` says whether changes go into effect, and if
  not why (#2852). ([b95ee51](https://github.com/jscott3201/rusty-bacnet/commit/b95ee51ef8b5c4ec0895fa5747bf04951a9f0c64))

- An application that dials its own BACnet/SC link works out what to put in
  force before the first dial, and what its storage keeps, with
  `ScPortInForce::before_dial` and the port's profile, by the rules the
  server's builders use (#2852). ([b0c0c2f](https://github.com/jscott3201/rusty-bacnet/commit/b0c0c2f34319e81c2133bcd860097a6b6c0156aa))

- A BACnet/SC port's certificates can be replaced through its Files. The TLS
  library checks a new set before it goes into effect, `FileScPortPersistence`
  keeps it across restarts, and a change that would shut out the hub in use is
  refused (#2852). ([5c696f8](https://github.com/jscott3201/rusty-bacnet/commit/5c696f8d918d8fd4d9f44f1522b7c3cdcc870936))

- **Rust API:** `bacnet-ops` replaces another device's BACnet/SC port
  certificates in three calls: stage, validate and activate. A certificate
  that isn't the slot's, or that the client can't send, is refused before
  anything is sent (#2852). ([b0c0c2f](https://github.com/jscott3201/rusty-bacnet/commit/b0c0c2f34319e81c2133bcd860097a6b6c0156aa))

- **Python API:** a `Device` stages, validates and activates the certificates
  of another device's BACnet/SC port, and a server those of its own port. Each
  fault is a typed exception that says what the File holds then (#2852). ([f84a985](https://github.com/jscott3201/rusty-bacnet/commit/f84a985034659dd27c4998c0871a4ee063c41da5))

- **Wire:** Peers can change a BACnet/SC port at protocol revision 24: its
  direct-connect settings, Command and certificate Files.
  `ServerPolicy::authorize_sc_port_change` decides, and refuses by default; a
  ReinitializeDevice password alone activates nothing (#2852). ([e36007a](https://github.com/jscott3201/rusty-bacnet/commit/e36007a594945d02ce68ade23f0363b910f393a8))

- A BACnet/SC device can claim protocol revision 24. It needs its link's
  Network Port, certificate storage that can make a save durable, a
  ReinitializeDevice handler, a link that reconnects, whole-second timers and a
  key that can sign a request, or the start is refused before it dials (#2852). ([d79013b](https://github.com/jscott3201/rusty-bacnet/commit/d79013b8c869974f9f007ed075d5eec93b95f76c))

- **Rust API:** `FileScPortPersistence`, the built-in storage of a BACnet/SC
  port's certificates, keeps one file per port, each with its own lock:
  `new` names the first port's file and refuses a second port, which needs
  `with_port(port, path)` (#2852). ([203660b](https://github.com/jscott3201/rusty-bacnet/commit/203660b4861fe035abd6e0d20a66ea0ed08a37b6))

- A BACnet/SC port can serve its device's own hub: `ScHub::port_status` lends
  the port the hub's records, and its rows show the hub's clients and the last
  connections it refused. Such a port refuses writes to its certificate Files
  (#2852). ([c725796](https://github.com/jscott3201/rusty-bacnet/commit/c72579637c936020bfa657518342ed6b5d9b3cbe))

- **Rust API:** `ScPortPersistence::save` fails with an `ScPortSaveError`:
  `NeverDurable` for storage that can never make a save durable, such as a
  file system that can't synchronize a directory, which refuses a start at
  revision 24, and `Failed` for any other error (#2852). ([d79013b](https://github.com/jscott3201/rusty-bacnet/commit/d79013b8c869974f9f007ed075d5eec93b95f76c))

- The PICS of a server with a BACnet/SC port at protocol revision 24 says how
  peers change the port: the writable rows, the Command values, the policy and
  storage it needs, and why changes can't take effect when they can't (#2852). ([d79013b](https://github.com/jscott3201/rusty-bacnet/commit/d79013b8c869974f9f007ed075d5eec93b95f76c))

- **Python API:** `BACnetServer.add_sc_network_port` registers an SC server's
  Network Port; `hub=` lends it a running `ScHub`. `BACnetServer.sc` and
  `BACnetNode.sc` take `certificate_storage` and `port_change_policy` for
  `protocol_revision=24`; `sc_port_activation()` tells faults (#2852). ([9ff0dc0](https://github.com/jscott3201/rusty-bacnet/commit/9ff0dc0a3f354986795a8a0d9e4dc18f31db6670))

- **Python API:** a BACnet/SC port's status rows and health read as typed
  values (#2852). ([6efbf4a](https://github.com/jscott3201/rusty-bacnet/commit/6efbf4aec28d0d7b1fd8109c41d600308eae51ef))

- **Wire:** A BACnet/SC Network Port reads its MAC_Address from the VMAC its
  link connected with. From protocol revision 24 it also serves Addendum cc's
  rows: hub URIs, timers, direct-connect settings, certificate Files, and the
  state, times and errors of its connections (#2852). ([9ff0dc0](https://github.com/jscott3201/rusty-bacnet/commit/9ff0dc0a3f354986795a8a0d9e4dc18f31db6670))

- At protocol revision 24 a BACnet/SC port's signing request File holds a
  request signed with the key its link uses, made at start and again when an
  operational certificate goes into effect. A start with a key that can't sign
  one is refused (#2852). ([3b550bc](https://github.com/jscott3201/rusty-bacnet/commit/3b550bc80287dd3ea572e349038cfb70f23c5089))

- **Rust API:** a server's start puts in force what an activation saved for
  each BACnet/SC port, checked by the TLS library, and refuses to start when
  that set is refused, rather than fall back to the built one; it logs both
  sets' fingerprints when they differ (#2852). ([944d440](https://github.com/jscott3201/rusty-bacnet/commit/944d4404972873320772fb1fd44cb21a96bf92da))

- `bacnet read`, its JSON, MCP property reads and frame decode show a
  BACnet/SC port's connection status rows and health decoded, and the TUI's SC
  screen has a Port rows view of this node's own hub connections (#2852). ([6efbf4a](https://github.com/jscott3201/rusty-bacnet/commit/6efbf4aec28d0d7b1fd8109c41d600308eae51ef))

- A BACnet/SC port's storage records whether an activation or the
  configuration gave its certificates, and its settings. An activated set
  wins over a changed configuration, with a warning at start, until the
  storage is cleared; one a start saved gives way to the configuration
  (#2852). ([d79013b](https://github.com/jscott3201/rusty-bacnet/commit/d79013b8c869974f9f007ed075d5eec93b95f76c))

- **Wire:** A Schedule in a device claiming protocol revision 24 serves the
  writable Write_Every_Scheduled_Action (FALSE unless set); TRUE writes the
  references at every scheduled action, clock changes included. Python's
  `add_schedule` takes it as `write_every_scheduled_action` (#2853). ([d6e92a0](https://github.com/jscott3201/rusty-bacnet/commit/d6e92a0685dc93d3837a2fb8d29952060ea79ceb))

- The TUI's BACnet/SC profile editor sets the hub name check and the hub key
  pins, with Ctrl-F to add the pin of a hub certificate file and name its
  subject, and its field
  list scrolls to keep the focused field in view at 80x24 (#2903). ([40b757f](https://github.com/jscott3201/rusty-bacnet/commit/40b757f9dc91fda1e664adfaeb22ff28320d8ed9))

- For a hub certificate for another host, `bacnet sc-check --connect` and the
  TUI's connection doctor list the DNS names and IP addresses it carries
  beside their hint, bounded and escaped (#2909). ([40b757f](https://github.com/jscott3201/rusty-bacnet/commit/40b757f9dc91fda1e664adfaeb22ff28320d8ed9))

- An Audit Log whose storage fails, at start or later, holds unconfirmed
  notifications in memory, up to `MAX_HELD_NOTIFICATION_OCTETS` (1 MiB), and
  stores and forwards them once storage is back. Past that the newest are
  dropped and counted; a restart loses what is held (#2921, #3088). ([977a144](https://github.com/jscott3201/rusty-bacnet/commit/977a144e4d23b89d43a98af106d668b3b5a8ff2b))

- **Rust API:** `bacnet_types::durable` replaces a file whole and syncs it and
  its directory. Object state, the BDT, profiles, the ledger and MCP's files
  are saved through it; on Windows the rename is written through to the disk,
  so they survive a power loss there too (#2921, #3078). ([ab3344e](https://github.com/jscott3201/rusty-bacnet/commit/ab3344e7eb9455b0bb944a289c3b4604ae26f3cb))

- **Rust API:** `bacnet_objects::log_persistence::LogStorage` keeps a log as
  two images and a journal (`FileLogStorage`, `MemoryLogStorage`);
  `snapshot::log::recover` and `snapshot::audit_log::recover` read what a
  start would serve (#2921). ([a4cdc22](https://github.com/jscott3201/rusty-bacnet/commit/a4cdc225092d85bb2760e746bbd81dacf7729c12))

- A stopped server lets go of its logs' files, so they can be opened again at
  once, by the same process too. **Rust API:** `LogStorage::close` does it for
  one log, and `DurableWrites::release_storage` for an object with storage of
  its own (#2921). ([fec871a](https://github.com/jscott3201/rusty-bacnet/commit/fec871ad0b701edc973dea2d491f063eb5fde5c1))

- **Rust API:** `LogStorage::open` returns `LogOpened`, whose
  `WriterExclusion` says how the backend keeps a second writer out. The
  three logs warn of one that keeps nobody out; the Audit Log refuses it
  unless `AuditLogObject::new` is given `LockPolicy::WarnIfUnsupported`
  (#2921). ([977a144](https://github.com/jscott3201/rusty-bacnet/commit/977a144e4d23b89d43a98af106d668b3b5a8ff2b))

- `bacnet_transport::link`: one spec per data link (`BipLink`, `Bip6Link`,
  `ScHubLink`, `ScSocketLink`, `MstpLink`, `Prebuilt`) that checks the
  link's settings without I/O and opens the transport with its handles,
  behind the sealed `LinkSpec` trait (#2928). ([943160f](https://github.com/jscott3201/rusty-bacnet/commit/943160fbc86490e562bb86f77fa005e491d56a67))

- `RequestSettings` (`bacnet_types::request_settings`, also exported by
  `bacnet_client::client` and `bacnet_endpoint`): the APDU timeout, retries,
  segment timeout and pacing interval as one value of `Duration`s with one
  `validate` (#2928). ([5bc5b58](https://github.com/jscott3201/rusty-bacnet/commit/5bc5b581b01cc573b25d8c8a4f2802c5cbf44d20))

- **Breaking (Rust API):** `RequestAdmissionCounters::confirmed_peak_active` (**Python
  API:** the `confirmed_peak_active` key) reports the most confirmed requests
  a server handled at once. A struct literal of the counters needs the new
  field (#2929). ([33f29fc](https://github.com/jscott3201/rusty-bacnet/commit/33f29fcb0ed1de22cf94fbe578a03d1bdedf034b))

- **Python API:** `BACnetServer.sc` takes `failover_hub`, `connect_timeout_ms`
  and `reconnect`, an `ScReconnect`. With `reconnect` it dials its hub again
  after a lost connection, as `BACnetClient` does; without it, it still
  doesn't (#2852, #2930). ([6181e82](https://github.com/jscott3201/rusty-bacnet/commit/6181e82a7bbb757a63635d10c1827460ad3a14fe))

- **Rust API:** `bacnet-mstp-core` has `EchoFilter`, which drops the frames an
  MS/TP port hears of its own, without an allocator. The Tokio MS/TP transport
  runs it too (#2933). ([38b948a](https://github.com/jscott3201/rusty-bacnet/commit/38b948af438a228dc08f5738c4950d894491682e))

- **Rust API:** `bacnet-bip-core` has the B/IPv6 neighbour state without I/O,
  in a `bip6` module behind the new `alloc` feature; the B/IPv6 transport runs
  on it (#2995). ([ba07d37](https://github.com/jscott3201/rusty-bacnet/commit/ba07d371f431e9c8f772df7f90625181f4e14d0c))

- **`bacnet-ops-core` (Rust API):** the frame decode, value formatter, value
  grammar, labels and quoting of `bacnet-ops` are a crate of their own with
  no client or Tokio underneath, which builds for WebAssembly; `bacnet-ops`
  re-exports them, so their public paths stay (#2995). ([7e2d8a6](https://github.com/jscott3201/rusty-bacnet/commit/7e2d8a69e480a50bc71cc37fe1a7f8add64fd619))

- **`bacnet-sc-codec` (Rust API):** the BACnet/SC BVLC message codec is a
  crate of its own, `no_std` with an allocator, moved out of
  `bacnet-transport`; `bacnet_transport::sc_frame` re-exports the message
  API, so its public paths stay (#2995). ([c084d0d](https://github.com/jscott3201/rusty-bacnet/commit/c084d0d176f2da6f2b04c77bc94de4f2995e7f7f))

- **Wire:** at protocol revision 24, a B/IP or B/IPv6 Network Port that takes changes serves Command and Command_Validation_Result: a peer can check pending changes (VALIDATE_CHANGES) or drop them (DISCARD_CHANGES). The PICS lists both (`Pics::ip_ports`, #3014). ([59b0371](https://github.com/jscott3201/rusty-bacnet/commit/59b03716a3db27812f8b12c73c529392e79df11d))

- The removed services ReadPropertyConditional, Authenticate and RequestKey
  show by name, in an older device's services bits and in old captures, and
  `bacnet-types` looks up a service's name by class and choice (#3134). Lookup
  by Andrew Rodgers, ACE IoT Solutions. ([f7b6df9](https://github.com/jscott3201/rusty-bacnet/commit/f7b6df913b67ad191147909f02f1705f9cc3c8cc))

- **Rust API:** a watch can cap the points of one device it subscribes
  (`WatchOptions::max_subscriptions`), ranked by a priority each point may
  carry, and poll the rest. A point may carry its own COV increment, sent by
  SubscribeCOVProperty (`watch::PointOptions`) (#3138). ([e4d1fe8](https://github.com/jscott3201/rusty-bacnet/commit/e4d1fe82fb38315b5fd9459f713ec14913a72841))

- **Rust API:** a `BACnetClient` builder's `request_records` hands a sink one
  record per request as it ends: station, service, sizes, timings and outcome,
  never service data. A watch's polls and check reads name their origin,
  `Origin::WatchPoll` or `Origin::WatchCheck` (#3149, #3164). ([87113bc](https://github.com/jscott3201/rusty-bacnet/commit/87113bc3d96bc244e3b96f95cad234ab1cb0e763))

- B/IP `share_port_by_address` takes port 0 with an explicit interface: the
  system picks a port free on that address, and the transport, or
  `local_address()` in Python, reports it. Python clients, servers and
  `BACnetNode.bip` take it too (#3153). ([78b0ce1](https://github.com/jscott3201/rusty-bacnet/commit/78b0ce15e375cf01975499194343e5de82644118))

- A client's options say who asks for its network's number
  (`ClientOptions::with_network_number`): the client as needed, only the
  application, or nobody, with the number given. A question sent for a
  caller now makes a request record (#3157). ([5d6f47d](https://github.com/jscott3201/rusty-bacnet/commit/5d6f47db2961f5fa5cd91a841ad85557c892a49f))

- `RequestLimits::again_keeping_path` (Rust): `again` for a write after the read
  that allows it. No other request under these limits goes to a network behind a
  router between the two, and the write waits for no token of the caller's
  (#3188). ([0fa38fb](https://github.com/jscott3201/rusty-bacnet/commit/0fa38fb57f0fb688027b065762763f810a9ba6ca))

- A watch update carries a note: `watch::Update::note` in Rust,
  `WatchUpdate.note` in Python, `note` in MCP. It says, for one, when the full
  discovery table may be why a device behind a router isn't found (#3188). ([07e0a23](https://github.com/jscott3201/rusty-bacnet/commit/07e0a230d6986fbb5f4cd600a17415e5d8649861))

- A watched point whose device answers but not for it is unreachable for
  `Why::Unanswered` (`"unanswered"` in Python and MCP). In the Rust API,
  `WatchSettings::with_silent_after` sets how many probes a device leaves
  unanswered before it counts as silent (#3188). ([7b71c38](https://github.com/jscott3201/rusty-bacnet/commit/7b71c38c6565ee7efc06b3398576c2860dc2c681))

- **Rust API:** on a router's application port,
  `NodeBuilder::source_audit_device_binding` and an Audit recipient that is
  a link address are refused, since neither names one station there. Name
  the recipient's Device and bind it with
  `source_audit_routed_device_binding` (#3191). ([4b1ec51](https://github.com/jscott3201/rusty-bacnet/commit/4b1ec51301280c2abf680cae3e43fe099f05be8c))

- **Python API:** all nine analog, binary and multi-state `BACnetServer.add_*` builders take `present_value`, the
  object's initial value, where only `add_analog_input` did (#3192). ([b8b2c34](https://github.com/jscott3201/rusty-bacnet/commit/b8b2c34bf5c1a47e13bb1540c2d7d1751ea7d34f))

- **Rust API:** `Device::together` keeps a read, a write and a read back to
  one device together: none of the client's other requests goes between, and
  polls keep half of the request rate. `RequestLimits::together` does it
  without a `Client`; `Error::Together` is one not sent (#3231, #3270). ([18e5b55](https://github.com/jscott3201/rusty-bacnet/commit/18e5b55df7e32ec23e067eca84b276c0e4cc930b))

- A watch reads its points again on request, with no new subscription:
  `WatchControl::read_again` and `read_again_of`, `Watch.read_again` in
  Python. For a subscribed point the update's `via` is then `"check"` in
  Python, and `check_failures` counts such reads that gave no value (#3137,
  #3232). ([c37af94](https://github.com/jscott3201/rusty-bacnet/commit/c37af94e491d6530342c1f4a9da2e0fa93ec0e04))

- A watch tells each point of a device that it finds restarted, so a host
  can check what it commanded there: `Update::restarted` in Rust,
  `WatchUpdate.restarted` in Python, a notice in the TUI and `restarted` in
  the MCP point resource (#3233). ([3f9348b](https://github.com/jscott3201/rusty-bacnet/commit/3f9348b1c4130d4eca39c5e4c931cbef6d6195ac))

- A watch may name an address and an instance: it takes values only from that
  device there. Rust: `device.point("ai:1")?.exactly(1234)?`
  (`watch::Binding::Exactly`); Python: `device.watch(points, instance=1234)`
  (#3234). ([f7b8713](https://github.com/jscott3201/rusty-bacnet/commit/f7b8713928b6039aea99a4a5fb0c4d99841efcfb))

- **Rust API:** a managed COV subscription's first renewal can have a time of
  its own, sooner than the margin says
  (`ManagedCovSubscriptionOptions::with_first_renewal_after`), and
  `ManagedCovSubscription::stop_renewing` lets no renewal begin any more
  (#3241). ([dfb5384](https://github.com/jscott3201/rusty-bacnet/commit/dfb538452d80bbc9a158f53d1897510950916c03))

- **Rust API:** A full discovery table can be told from a silent device:
  `OpsError::NoRoomForRoute` for a routed address,
  `bacnet_ops::Client::answer_dropped_recently`, and `device_table_drops` on
  both clients, which counts the I-Ams dropped for want of room (#3248,
  #3253). ([ecbf19b](https://github.com/jscott3201/rusty-bacnet/commit/ecbf19bf02e39b7afb18d136e3691e7603051a60))

### Changed

- **Python API:** A `BACnetServer`'s Audit configuration (recipient, Reporter
  settings, Audit Log parents, device bindings, sink) may change between runs:
  each start reads it, where the first start froze it (#2617). ([5f165cd](https://github.com/jscott3201/rusty-bacnet/commit/5f165cd503628bf7613b6b2388a00eddbad9408d))

- **Breaking (Rust API):** a node's build refuses, before its link opens,
  what a session's start refused, such as a server builder that brings a
  transport or database, and two settings a session ignored:
  `max_apdu_length()` beside `device()`, and Audit bindings with no Reporter
  (#2617). ([541b124](https://github.com/jscott3201/rusty-bacnet/commit/541b124e27396b1dbf185c6bc7db93413bfcabe8))

- **Breaking (Rust API):** the endpoint's `session` module is
  `bacnet_endpoint::node`, `SessionExit` is `NodeExit` and
  `PolicyCountersSnapshot` is `ClassifierCounters` (#2617). ([a8f8a62](https://github.com/jscott3201/rusty-bacnet/commit/a8f8a621b7caa111f26cf5704587b84bd5b8259d))

- **Breaking (Rust API, Python API):** a server given a ReinitializeDevice password without an `on_reinitialize` handler refuses to start, naming both: with no handler every such request is refused before its password is compared (#2617). ([5f165cd](https://github.com/jscott3201/rusty-bacnet/commit/5f165cd503628bf7613b6b2388a00eddbad9408d))

- **Rust API:** `BACnetClient::stop` takes `&self`, so a shared client can be
  stopped while others hold it. A request made after that is refused as
  closed; one under way ends cut off or with the link's stopped error (#2637). ([f631b8f](https://github.com/jscott3201/rusty-bacnet/commit/f631b8f8eca5ba159aa5c5af0a4cbb16673ed06e))

- **Breaking (Rust API, Python API):** properties 64 and 169 to 172 take
  the MS/TP role names of Addendum 135-2020ce (`MAX_MANAGER`, `SUBORDINATE`
  for `SLAVE`). A property, unit or Network Port command typed by an old
  name is refused with the new one in the error (#2848). ([e99a12a](https://github.com/jscott3201/rusty-bacnet/commit/e99a12ae630996599590d3e3f03e2187eaebffd2))

- **Breaking (Rust API):** nineteen engineering units take the names of
  Addendum 135-2020cn (kelvin without "degrees", reactive energy in
  reactive hours, joules per hour) and Network Port command 3 takes the
  MS/TP role name of Addendum ce; the old names no longer parse (#2848). ([e99a12a](https://github.com/jscott3201/rusty-bacnet/commit/e99a12ae630996599590d3e3f03e2187eaebffd2))

- **Breaking (Python API):** the same nineteen unit constants are renamed
  on `EngineeringUnits`, and `.name` returns the new names. The CLI, TUI
  and MCP server print the new kebab-case unit and Network Port command
  names and no longer accept the old ones (#2848). ([e99a12a](https://github.com/jscott3201/rusty-bacnet/commit/e99a12ae630996599590d3e3f03e2187eaebffd2))

- **Breaking (Rust API):** A device with a BACnet/SC port needs a Device_UUID
  equal to its link's, and server and endpoint starts hold the Network Port
  objects of a database the application supplies to the SC rules (#2852). ([9ff0dc0](https://github.com/jscott3201/rusty-bacnet/commit/9ff0dc0a3f354986795a8a0d9e4dc18f31db6670))

- **Breaking (Rust API):** `ProtocolRevision::HIGHEST_WITH_SECURE_CONNECT`,
  `ProtocolRevision::check_data_link`, `RevisionError::SecureConnectPort`
  and `PicsConfig::check_claim` are gone, with the refusal of revision 24 on
  BACnet/SC they served (#2852). ([d79013b](https://github.com/jscott3201/rusty-bacnet/commit/d79013b8c869974f9f007ed075d5eec93b95f76c))

- **Breaking (Rust API):** On a BACnet/SC link, server and endpoint starts
  and the SC builders refuse an identity unless every SC port it declares
  carries the link's VMAC, and refuse a port declared VIRTUAL with a
  six-octet MAC, naming it; the link now refuses if any port differs (#2852). ([1ec38e0](https://github.com/jscott3201/rusty-bacnet/commit/1ec38e0525b0e7cae6b05e16f8d835c5423ce39f))

- **Breaking (wire):** A BACnet/SC port's Network_Type reads 64, our
  proprietary value, below protocol revision 24 and SECURE_CONNECT from 24,
  where it read VIRTUAL (Annex AB.1.8 as Addendum cc amends it). VIRTUAL is
  left to the stack's loopback ports (#2852). ([1ec38e0](https://github.com/jscott3201/rusty-bacnet/commit/1ec38e0525b0e7cae6b05e16f8d835c5423ce39f))

- Python: `BACnetServer.sc` gives up a hub dial after 10
  seconds, where it set no limit, and checks its VMAC, device UUID, heartbeat
  times and hub URL before it dials, so a bad one is refused without a
  connection (#2852). ([d79013b](https://github.com/jscott3201/rusty-bacnet/commit/d79013b8c869974f9f007ed075d5eec93b95f76c))

- **Breaking (Rust API):** `ChannelObject::set_protocol_revision` is
  removed: the database an object is added to tells it its claim, through
  the new `BACnetObject::tell_claim`, whose `ClaimToken` only a database
  makes. The new `check_claim` asks an object, as `check_addable` does
  (#2882). ([d6e92a0](https://github.com/jscott3201/rusty-bacnet/commit/d6e92a0685dc93d3837a2fb8d29952060ea79ceb))

- **Breaking (Rust API):** `GetEnrollmentSummaryRequest::encode` returns a
  `Result` and no longer panics on an out-of-range filter or an enrollment
  filter MAC longer than `MAX_MAC_LEN`; `try_encode` is removed (#2916). ([aa5995a](https://github.com/jscott3201/rusty-bacnet/commit/aa5995a34693b9fb20a0455032da1369ef6283e7))

- **BACnet/SC hub:** a unicast relay finds its destination with one lookup
  instead of scanning every client, and a broadcast shares one buffer among
  its recipients instead of copying it for each (#2919). ([6694f0c](https://github.com/jscott3201/rusty-bacnet/commit/6694f0c17646f35939e9f985fad4a30deff6315c))

- **Breaking (Rust API):** `WebSocketPort::send` takes `Bytes`, `recv`
  returns `Bytes`, and `decode_sc_message` takes `&Bytes` and slices the
  payload out of it (#2919). The stack no longer copies a message per send,
  per hub recipient or at decode; the WebSocket driver still copies once
  per send. ([6694f0c](https://github.com/jscott3201/rusty-bacnet/commit/6694f0c17646f35939e9f985fad4a30deff6315c))

- **Breaking (Rust API):** `ScOption` is built with `ScOption::new`, which
  refuses a type outside 1 to 31 and data over 65,535 octets; its fields
  are private. `encode_sc_message` wrote a malformed message for such an
  option before (#2919). ([6694f0c](https://github.com/jscott3201/rusty-bacnet/commit/6694f0c17646f35939e9f985fad4a30deff6315c))

- **Breaking (Rust API):** `AuditBatchStage` gains `Held`: while storage fails it, the log keeps an unconfirmed
  batch in memory, not stored, until an image lands (#2921). ([977a144](https://github.com/jscott3201/rusty-bacnet/commit/977a144e4d23b89d43a98af106d668b3b5a8ff2b))

- **Breaking (Rust API):** the Audit Log keeps its records in two images and a journal on a `LogStorage`,
  answering a change once its sync returns. `AuditLogPersistence` and `FileAuditLogPersistence` are removed;
  `AuditLogObject::new` takes a `LogStorage` and `with_file` a `LockPolicy` (#2921). ([b63f428](https://github.com/jscott3201/rusty-bacnet/commit/b63f428e5ecff8964ca708e53263a0fe084e620f))

- **Breaking (files):** an Audit Log's files are upgraded at its first open
  and 0.16 then refuses them. It also keeps `<path>.journal` and
  `<path>.lock`, and refuses a file system without locks unless told to
  (`LockPolicy::WarnIfUnsupported`; Python: `allow_unlocked_storage`)
  (#2921). ([b63f428](https://github.com/jscott3201/rusty-bacnet/commit/b63f428e5ecff8964ca708e53263a0fe084e620f))

- **Wire:** Every Audit Log serves Reliability, not only one that forwards:
  UNRELIABLE_OTHER while its storage fails and it refuses records, with FAULT
  in Status_Flags. A storage fault is shown before a forwarding one (#2921). ([977a144](https://github.com/jscott3201/rusty-bacnet/commit/977a144e4d23b89d43a98af106d668b3b5a8ff2b))

- **Breaking (Rust API):** `set_commit_cadence` on the three logs returns `Result` and refuses a log without
  storage, where it did nothing. The cadence, still 100 records or 60 seconds, now says when the journal is
  synchronized (#2921). ([fec871a](https://github.com/jscott3201/rusty-bacnet/commit/fec871ad0b701edc973dea2d491f063eb5fde5c1))

- **Breaking (Rust API):** a durable Trend Log, Event Log or Trend Log Multiple appends each record to a
  journal instead of writing the whole log at every commit. `LogPersistence` and `FileLogPersistence` are
  removed; `with_persistence` is `with_storage`, taking a `LogStorage` (#2921). ([fec871a](https://github.com/jscott3201/rusty-bacnet/commit/fec871ad0b701edc973dea2d491f063eb5fde5c1))

- **Breaking (files):** the three logs' files are upgraded at the first open and 0.16 then refuses them. A
  log also keeps `<path>.journal` and `<path>.lock`, opens in one process at a time, and keeps a journal
  damaged in the middle as `<path>.journal.damaged.<n>` (#2921). ([fec871a](https://github.com/jscott3201/rusty-bacnet/commit/fec871ad0b701edc973dea2d491f063eb5fde5c1))

- **Python API:** a log added with `storage_path` appends to a journal beside
  it instead of writing the whole log each time: synced for each record of an
  Audit Log, else every 100 records or once a minute. Files 0.16 wrote are
  upgraded. A second server on them raises `BacnetError` (#2921). ([fec871a](https://github.com/jscott3201/rusty-bacnet/commit/fec871ad0b701edc973dea2d491f063eb5fde5c1))

- **Breaking (behaviour):** `BACnetServer::stop()` returns `Error::Persistence` (Python: raises `BacnetError`)
  naming each log whose storage failed and may hold less than the log served. Everything is stopped and the
  files are free by then; a second `stop()` returns (#2921). ([0084808](https://github.com/jscott3201/rusty-bacnet/commit/00848087b1d252cd006a5e8bdbf6c7a2bcd51746))

- **Breaking (behaviour):** a Trend Log, Event Log or Trend Log Multiple stores nothing more once its server
  has stopped: it serves on, warns once when it takes a record, and refuses `set_commit_cadence`. Build new
  log objects on the files for a new server (#2921). ([fec871a](https://github.com/jscott3201/rusty-bacnet/commit/fec871ad0b701edc973dea2d491f063eb5fde5c1))

- **Breaking (Rust API):** `bacnet_tool::safety::file::publish` takes no temporary path: it names its
  temporary file itself, as `bacnet_types::durable` does (#2921). ([ab3344e](https://github.com/jscott3201/rusty-bacnet/commit/ab3344e7eb9455b0bb944a289c3b4604ae26f3cb))

- **Breaking (Rust API):** `bacnet_types::hex` (hex encoding and decoding
  without allocation) and `bacnet_types::mac_text` (a MAC as its link writes
  it) replace `bacnet_ops::octets`, `bacnet_ops::target::{format_mac,
  format_sc_mac}` and `bacnet_types::bip6_vmac::VmacHex` (#2926). ([0c97fd6](https://github.com/jscott3201/rusty-bacnet/commit/0c97fd63c8322ea0f7aa9f380e51975aef7aff08))

- MACs are written one way per link, as targets are typed (`mstp:5`,
  `bip6:0x0004D2`, `10.0.0.1:47808`, colon hex for Ethernet), or as `0x` and
  hex when the length or link doesn't fit: in messages, CLI and TUI address
  columns, and the `router` fields of MCP and Python (#2926). ([0c97fd6](https://github.com/jscott3201/rusty-bacnet/commit/0c97fd63c8322ea0f7aa9f380e51975aef7aff08))

- **TUI and MCP:** a saved profile with a setting out of range is refused as
  `invalid profile NAME: ...`, as one that doesn't parse already was (#2928). ([5bc5b58](https://github.com/jscott3201/rusty-bacnet/commit/5bc5b581b01cc573b25d8c8a4f2802c5cbf44d20))

- **Breaking (Rust API):** `ClientConfig` carries `requests: RequestSettings` in place of its millisecond timer
  fields, and `MAX_MIN_REQUEST_INTERVAL_MS` is removed. No default changes (#2928). ([5bc5b58](https://github.com/jscott3201/rusty-bacnet/commit/5bc5b581b01cc573b25d8c8a4f2802c5cbf44d20))

- **Breaking:** an APDU timeout of zero, or an APDU or segment timeout of
  more than 4294967295 ms, is refused by a client, an endpoint node,
  `--timeout`, a TUI profile and Python's `apdu_timeout_ms` (ValueError).
  The pacing refusal has new text (#2928). ([5bc5b58](https://github.com/jscott3201/rusty-bacnet/commit/5bc5b581b01cc573b25d8c8a4f2802c5cbf44d20))

- **Breaking (Rust API):** hidden items our crates share are documented,
  outside semver, in `host` modules of `bacnet_objects`, `bacnet_server`,
  `bacnet_client` and `bacnet_endpoint_core`; no `__endpoint_*` name is
  left. `AuditReporterAuthority` and `DeviceAuthority` are public (#2929). ([33f29fc](https://github.com/jscott3201/rusty-bacnet/commit/33f29fcb0ed1de22cf94fbe578a03d1bdedf034b))

- **Breaking (Python API):** `units=`, `polarity=` and an `(ErrorClass, ErrorCode)` pair refuse a member of another
  enum with `TypeError`: `units=ErrorCode.UNKNOWN_OBJECT` was unit 31 (#2930). ([df1c144](https://github.com/jscott3201/rusty-bacnet/commit/df1c1446baaea7bd1f707e28c78446d567f2444c))

- **Breaking (Python API):** `BACnetClient` and `BACnetServer` are made by
  their link's constructor, `.bip`, `.ipv6`, `.sc` or `.mstp`, and a client
  on a router by `.router`, with the new `BACnetNode`'s keywords.
  `BACnetClient(...)`, `BACnetServer(...)` and `transport=` are gone
  (#2930). ([6181e82](https://github.com/jscott3201/rusty-bacnet/commit/6181e82a7bbb757a63635d10c1827460ad3a14fe))

- **Breaking (Python API):** all 21 enumerations are `enum.IntEnum` classes. `ObjectType`, `PropertyIdentifier`,
  `EventState` and 12 more weren't ints, so an enumerated value read from a device never equalled the member that names
  it (#2930). ([df1c144](https://github.com/jscott3201/rusty-bacnet/commit/df1c1446baaea7bd1f707e28c78446d567f2444c))

- **Python API:** the type stub follows the module more closely: constructors
  are declared as `__new__`, classes are marked `@final`, stub-only dicts
  `@type_check_only`, and `IntEnum` members have their values (#2930). ([b6e51fd](https://github.com/jscott3201/rusty-bacnet/commit/b6e51fd083ba4f06beb72e6dd1fb847f05b85b92))

- **Breaking (Python API):** a watch's timers are ints of milliseconds like
  every other timer: `watch_lifetime_ms` (whole seconds, 1000 to 28800000)
  and `watch_poll_interval_ms` (1000 to 3600000) on a client, `lifetime_ms`
  and `poll_interval_ms` on `Device.watch` and a `Watch` (#2930). ([b6e51fd](https://github.com/jscott3201/rusty-bacnet/commit/b6e51fd083ba4f06beb72e6dd1fb847f05b85b92))

- **Wire:** A direct BACnet/SC listener sends a quiet peer it has written to a
  Heartbeat-Request and a WebSocket Ping, at half the idle bound; a peer that
  answers either stays connected (#2954). ([1006912](https://github.com/jscott3201/rusty-bacnet/commit/10069122599ab73b9d4b59ff0c88e5d7d844d0d9))

- **Breaking (wire):** A Schedule no longer serves Event_State, which only an
  object with intrinsic reporting has, and an Elevator Group serves Group_Mode,
  Landing_Calls and Landing_Call_Control only while a Lift is among its
  members. Python's `add_elevator_group` takes the `members` (#2961). ([ccd5b5e](https://github.com/jscott3201/rusty-bacnet/commit/ccd5b5e7fb81ce365ac68bc6e6f4b333f3f7fb69))

- **Breaking (Rust API):** an Elevator Group takes only Lifts and Escalators
  as members: `ElevatorGroupObject::add_member` returns a `Result` and
  refuses any other object type (#2961). ([ccd5b5e](https://github.com/jscott3201/rusty-bacnet/commit/ccd5b5e7fb81ce365ac68bc6e6f4b333f3f7fb69))

- **Breaking (Rust API):** bacnet-client's `ManagedCOVSubscription`,
  `ManagedCOVSubscriptionOptions` and `ManagedCOVSubscriptionEvent` are now
  `ManagedCovSubscription`, `ManagedCovSubscriptionOptions` and
  `ManagedCovSubscriptionEvent`, like the other `Cov` names (#2965). ([6adfb69](https://github.com/jscott3201/rusty-bacnet/commit/6adfb69337ff1516f4fac4545fef627229734fc4))

- **Breaking (Rust API):** in `bacnet-tool`, `desk::Sent` gains `audit`, why its outcome isn't in the audit log, and
  `Desk::revert` returns `Undone` rows instead of pairs; `bacnet_mcp::attach::DeskJob::run` returns `Sent` rows
  (#2969). ([55e3580](https://github.com/jscott3201/rusty-bacnet/commit/55e35806d5214a0c4f17645213f73dba151c57a4))

- **Breaking (Rust API):** in bacnet-tool, `safety::Planned` has new fields
  `why` and `person_only`, and `safety::Preview` has `why` and `reverts`.
  `Preview::requests` says what a preview sends, and the new `safety::tiers`
  module what a write reaches and why it is above T1 (#2973). ([17e185d](https://github.com/jscott3201/rusty-bacnet/commit/17e185d18645937b3e7377d340c4f01458601259))

- **Breaking (Rust API):** bacnet-tool's `Ledger::open` returns a typed
  `OpenError` (the file and why it was refused or unreadable), and a desk
  whose ledger is refused says so through `Desk::ledger_error` (#2985). ([3f9f632](https://github.com/jscott3201/rusty-bacnet/commit/3f9f6326fd277c6989f63dccdf9cfe41c846ea90))

- **Breaking (Rust API):** `desk::prepare` takes the writer's `Origin`,
  and `Ledger::written_by` is removed; new are `Origin::tui`, `is_tui`,
  `known`, `who`, `mark`, `WHO_CHARS`, `Entry::by`, `Ledger::later` and
  `newer`, `desk::OVERTAKEN` and `NEWER_FIRST` (#2988). ([858b220](https://github.com/jscott3201/rusty-bacnet/commit/858b2200993f6c447331176764c35f4d032d850e))

- **Breaking (Rust API):** `bacnet_ops::Priority::new`, its `FromStr` and
  `TryFrom<u8>`, and `write::one_priority` fail with the new
  `error::ParseError` instead of `OpsError`. The text is the same, and
  `OpsError` takes one with `?` as its `Parse` (#2995). ([7e2d8a6](https://github.com/jscott3201/rusty-bacnet/commit/7e2d8a69e480a50bc71cc37fe1a7f8add64fd619))

- **Breaking (Rust API):** `bacnet_device_core`'s `ReporterCounters`,
  `CovCounters` and `TimedCounts` hold `u32` counts since the last take, with
  the new `Reporter::take_counters`. The server's `u64` totals are
  `bacnet_server::cov::CovCounters` (#2999). ([62d5ebc](https://github.com/jscott3201/rusty-bacnet/commit/62d5ebc6f977e92d2bc69cde5ce84acd5dbd8015))

- **Breaking (Rust API):** `Pics` gains `sc_ports`, a `PicsScPort` for each BACnet/SC Network Port, and `ip_ports`, a `PicsIpPort` for each B/IP or B/IPv6 Network Port with a Command (#2852, #3014). ([59b0371](https://github.com/jscott3201/rusty-bacnet/commit/59b03716a3db27812f8b12c73c529392e79df11d))

- **Breaking (CLI):** One front end has a profile at a time: a TUI session,
  `bacnet mcp serve` or one-shot write started while another has it is
  refused, naming the holder and its pid (not on Windows). A passive TUI
  session may still run beside them, on B/IP with the port shared (#3038). ([828f4e7](https://github.com/jscott3201/rusty-bacnet/commit/828f4e78711a16d41f735f9c892f60c70f484347))

- **Breaking (shown text: CLI, TUI, MCP, Python `Value.text`):** an enumerated
  value with no known enumeration shows as `enumerated:3`, not `3`: Tags,
  Schedule and Channel values, Command actions, proprietary properties and
  the like. CLI JSON `value` carries it; `decoded` is unchanged (#3046). ([40be5de](https://github.com/jscott3201/rusty-bacnet/commit/40be5de610fb0bd215053899c981344954e3a3b8))

- **Breaking (shown text and JSON `name`):** a life safety, Binary Lighting
  Output, Access Door or Load Control state shows by name (`alarm`, `on`,
  `pulse-unlock`, `shed-compliant`), not as a number, and a write takes those
  names (#3046). ([40be5de](https://github.com/jscott3201/rusty-bacnet/commit/40be5de610fb0bd215053899c981344954e3a3b8))

- **Breaking (Rust API):** `ResolvedEnum` gains `BinaryLightingPV`,
  `DoorValue` and `ShedState`, which a caller that knows the object type
  builds, and `ResolvedEnum::value_name` names another value of a resolved
  value's enumeration (#3046). ([40be5de](https://github.com/jscott3201/rusty-bacnet/commit/40be5de610fb0bd215053899c981344954e3a3b8))

- **MCP:** Write and revert confirmations say how many requests go out, as
  "one WriteProperty to device", and a revert's lists its changes newest
  first, as they are sent (#3050). ([937825b](https://github.com/jscott3201/rusty-bacnet/commit/937825b6cc58e855ed6a4274936f4ff783a27bb6))

- **Breaking (Rust API):** `AuditLogNotificationSink::stage_notification_batch` takes the batch as a shared
  `Arc<[BACnetAuditNotification]>`, so a sink can keep an unconfirmed batch without copying it (#3088). ([6273521](https://github.com/jscott3201/rusty-bacnet/commit/62735213e74159449401bf6cb767524da7ee5efc))

- **Tool:** The TUI, the MCP server and `bacnet write` on one workspace take
  turns at the audit log through `audit.lock` beside it. A write whose audit
  record can't get the lock within five seconds is refused (#3119). ([a45cf2f](https://github.com/jscott3201/rusty-bacnet/commit/a45cf2f5ef16b43713b4c6efb43de2adb1d61c35))

- **Breaking (Rust API):** `bacnet_ops::client::ListRead` is
  `#[non_exhaustive]` and has a `decoded` field: false when an Object_List
  held a value that isn't an object identifier or, read by index, gave one
  object twice, so the list may miss objects (#3130). ([f0c4b43](https://github.com/jscott3201/rusty-bacnet/commit/f0c4b43f240f03d6cdceb0195a1e10891877ca37))

- **Breaking (Rust API):** `watch::Via` has a `Check` variant, and
  `watch::hub::WatchOptions` and `Snapshot` new fields. A watch can read
  each subscribed point again at an interval; one whose device stopped
  notifying is polled, with `Why::Silent`, and subscribed again later
  (#3137). ([e4d1fe8](https://github.com/jscott3201/rusty-bacnet/commit/e4d1fe82fb38315b5fd9459f713ec14913a72841))

- **Breaking (behaviour):** an Analog, Binary or Multi-state Input out of
  service keeps its application's updates instead of refusing them, and returns
  to the latest one (#3156). A value set then through the Rust object's own
  `set_present_value` counts as simulated, and the return replaces it. ([82586c7](https://github.com/jscott3201/rusty-bacnet/commit/82586c7c37843ebd724bc328eee01da45a50aae0))

- **Breaking (Rust API, Python API):** a client tells its host when its
  receive side ends (`receive_end`, `receive_ended`, also on
  `bacnet_ops::Client`). A link that fails under it ends its open and later
  requests at once with `Error::ReceiveEnded`, not at their timeouts
  (#3160). ([0912c7c](https://github.com/jscott3201/rusty-bacnet/commit/0912c7cc73d41433c89e29e2eaf0870048459f34))

- **Rust API:** on Windows, `PassiveBip::recv_from` returns the system's own error for a datagram too large for the buffer, or for a report about an earlier one, and no longer `InvalidData` (#3161). ([9828e93](https://github.com/jscott3201/rusty-bacnet/commit/9828e930ea46ae64942859064fbae200a0bae082))

- **Breaking (Rust API, Python API):** After a client's receive side ends while nobody asked, a routing-table query ends with `RoutingTableError::ReceiveEnded` (Python `BacnetError`), and a source-audited request waiting for its turn with `Error::ReceiveEnded` (#3173). ([d43b240](https://github.com/jscott3201/rusty-bacnet/commit/d43b24073a949c60cb7b11f3e3e0bf9c8b88ad9d))

- **Breaking (Rust API):** `RequestLimits::slot` and `acquire` are gone: a
  later request in one `Turn` takes `again(turn)`, which lets other devices
  behind the same router go between, and one to no single device
  `without_turn(network)`. `turn` returns a `Result` (#3188). ([0fa38fb](https://github.com/jscott3201/rusty-bacnet/commit/0fa38fb57f0fb688027b065762763f810a9ba6ca))

- **Breaking (Rust API):** `ManagedCovSubscription::station()` returns a
  `Station` instead of a `&Station`: the station with the way the last
  request went, which a renewal can change. `stop()` returns it too, for the
  cancel (#3188). ([0fa38fb](https://github.com/jscott3201/rusty-bacnet/commit/0fa38fb57f0fb688027b065762763f810a9ba6ca))

- A watch's poll interval counts from the start of a poll, not its end; a poll
  still running when the next is due skips it (#3188). ([5c41029](https://github.com/jscott3201/rusty-bacnet/commit/5c4102969c5ef0d1b4a746e5105bb6300898af7a))

- `Client::rpm_limit` also reports a limit learnt from requests a device left
  unanswered, not only from its refusals. That one ends an hour later unless a
  larger request goes unanswered again (#3188). ([7b71c38](https://github.com/jscott3201/rusty-bacnet/commit/7b71c38c6565ee7efc06b3398576c2860dc2c681))

- A watch's subscribed point is unreachable once its device is found silent,
  not only when its renewal fails. It keeps its subscription, and goes on with
  a notification or the first read once the device answers (#3188). ([7b71c38](https://github.com/jscott3201/rusty-bacnet/commit/7b71c38c6565ee7efc06b3398576c2860dc2c681))

- **Breaking (Rust API):** hidden public items are gone from the crates'
  APIs: `Ledger::begin`, `Ledger::finish` and `RESIZE` in
  `bacnet_tool::safety` are private, test hooks are documented behind their
  features, and what the workspace's own crates share is in `host` modules,
  outside semver (#3189). ([7dda6e9](https://github.com/jscott3201/rusty-bacnet/commit/7dda6e933da2940ce5a2fedf6fa5b1829436c66b))

- **Router application (#3191):** with the server's queue full, a confirmed event notification is dropped, counted
  in `server_seat_counters().full_drops` and not answered. Before, the client answered it. ([4b1ec51](https://github.com/jscott3201/rusty-bacnet/commit/4b1ec51301280c2abf680cae3e43fe099f05be8c))

- **Breaking (Python API):** `BACnetRouter`'s `application` is a bool, in place of `"client"` and
  `"client_and_server"`, and `BACnetServer(transport="router")` and its `router` keyword are removed: use
  `BACnetNode.router` (#3191). ([4b1ec51](https://github.com/jscott3201/rusty-bacnet/commit/4b1ec51301280c2abf680cae3e43fe099f05be8c))

- A watch hub's cancel of a COV subscription waits up to 30 s for its turn at the device, then up to 30 s for its answer (#3231). One that never got its turn sent nothing, so it no longer starts the device's backoff. ([18e5b55](https://github.com/jscott3201/rusty-bacnet/commit/18e5b55df7e32ec23e067eca84b276c0e4cc930b))

- **Breaking (Rust API):** `watch::Binding` has a third variant, `Exactly`,
  and `watch::Why::Replaced::found` is an `Option<u32>`: `None` when another
  device answers at a watched address and doesn't say which it is (#3234). ([f7b8713](https://github.com/jscott3201/rusty-bacnet/commit/f7b8713928b6039aea99a4a5fb0c4d99841efcfb))

- A confirmed request that got no answer no longer holds up the next ones
  through the same router to that network, and a caller with less time than
  the APDU timeout hears that a router refuses it. If that refusal may be the
  old request's, the error says so (#3240, #3252). ([5b50509](https://github.com/jscott3201/rusty-bacnet/commit/5b50509bfaae54d1639c0b2c35bdb427d28eac64))

- **Breaking (Rust API):** `ManagedCovSubscriptionOptions` takes `RenewalTurns`
  in place of a semaphore. A renewal whose turn doesn't come within its
  subscription's lifetime isn't sent, and `RequestLimits::gate` is gone (#3241). ([dfb5384](https://github.com/jscott3201/rusty-bacnet/commit/dfb538452d80bbc9a158f53d1897510950916c03))

- The renewals of a watch's subscriptions count in the request rate, so a
  burst of them no longer goes past it. While other requests wait, renewals
  take three of four places and the fourth goes to the oldest other request,
  on any network; first renewals are spread out (#3241). ([dfb5384](https://github.com/jscott3201/rusty-bacnet/commit/dfb538452d80bbc9a158f53d1897510950916c03))

- `bacnet-ops`: the first reads of watched points that are only polled share ReadPropertyMultiple requests, as many points in each as in a poll. A silent point among them holds up the others for less time. A device that never answered is reported later: after 54 s by default, not 30 s (#3254). ([b862c2a](https://github.com/jscott3201/rusty-bacnet/commit/b862c2af1793923d61b6a90f669fc95fe843ef43))

- **Breaking (Rust API):** `bacnet_ops::Client::confirm_among` takes the
  network the device is named on, and `bacnet_tool::safety::revert_address`
  returns a `RevertTo` (#3268). ([0ac93c4](https://github.com/jscott3201/rusty-bacnet/commit/0ac93c4570a9fc8f244590572990cae8ca86ddaf))

- **Wire:** on a router's application port, a request or a local write that puts a link address (network 0 and a MAC)
  in a Notification Class Recipient_List is refused, CreateObject's initial values included, since the port can send
  nothing to it. Name the recipient's network (#3291). ([15348a4](https://github.com/jscott3201/rusty-bacnet/commit/15348a4208426608c69d87d7808dbd6579853fd4))

- **Python packaging:** each platform has one wheel, `cp311-abi3`, for CPython
  3.11 and every later version, in place of one per version. ([4220acb](https://github.com/jscott3201/rusty-bacnet/commit/4220acbb5491d8524f48aaef26bcb8d4a4ed8cd3))

### Removed

- **Breaking (Rust API):** `BipEndpointBuilder`, `ScEndpointBuilder`, `MstpEndpointBuilder`, `EndpointSession`,
  `SessionRole`, `SessionConfig` and the session's `with_*` setters are removed: `Node::builder(link)` is the one
  way to make a node (#2617). ([541b124](https://github.com/jscott3201/rusty-bacnet/commit/541b124e27396b1dbf185c6bc7db93413bfcabe8))

- **Breaking (Rust API):** `StartedRouter::into_application_ports()` and `RouterApplicationPorts` are removed. A
  client and a server at the router's address are one `Node` on `into_application_port()`, with no 60-second limit
  on their timeouts (#3191). ([4b1ec51](https://github.com/jscott3201/rusty-bacnet/commit/4b1ec51301280c2abf680cae3e43fe099f05be8c))

- **Breaking (Python API):** `BipEndpoint`, `ScEndpoint`, `MstpEndpoint` and `EndpointStatus` are gone: `BACnetNode.bip(...)`, `.sc(...)` and `.mstp(...)` run the same client and server on one link, with `BACnetServer`'s defaults, so peers may write unless told otherwise (#3192). ([b8b2c34](https://github.com/jscott3201/rusty-bacnet/commit/b8b2c34bf5c1a47e13bb1540c2d7d1751ea7d34f))

### Fixed

- A second `start` on a running BACnet/SC transport is refused before it
  replaces the connection and admission state, so later sends and
  receives keep working (#2637). ([f631b8f](https://github.com/jscott3201/rusty-bacnet/commit/f631b8f8eca5ba159aa5c5af0a4cbb16673ed06e))

- A station that fills the client's discovery table (4,096 addresses) no longer stops lookups by instance: 1,024 more rows are kept for their answers, not for a Who-Is for a range. A device that doesn't answer is `UnknownDevice` then, not `TableFull` (#2833). ([603b4be](https://github.com/jscott3201/rusty-bacnet/commit/603b4beeeb0237178d8b2a111ebcef23503b0944))

- A watch no longer gives up healthy points at an address as `moved`, without
  asking the device there, because another address claims that device's
  instance after a point of an earlier device at the address was given up
  (#2833). ([4d729cf](https://github.com/jscott3201/rusty-bacnet/commit/4d729cf0aec3236efd1076bacc7f2e3bf847f25d))

- A device that fails the read asking which instance it is, as when short of
  resources, is no longer taken to refuse it for good: it is asked again later,
  after an hour if it did refuse it, and a watch that follows it starts then
  (#2833). ([4d729cf](https://github.com/jscott3201/rusty-bacnet/commit/4d729cf0aec3236efd1076bacc7f2e3bf847f25d))

- A watch that follows a device takes no values from an address whose device
  answers without naming its instance: the point waits as `unconfirmed`, looks
  elsewhere too, and starts once the device names itself. A move no longer
  shows a value such a device gave at the old address (#2833). ([4d729cf](https://github.com/jscott3201/rusty-bacnet/commit/4d729cf0aec3236efd1076bacc7f2e3bf847f25d))

- A watch of an address that starts again no longer subscribes at another device
  there when that device answers the start itself: the point is given up as
  `replaced` at once. A name the client only remembers gives up nothing (#2833). ([4d729cf](https://github.com/jscott3201/rusty-bacnet/commit/4d729cf0aec3236efd1076bacc7f2e3bf847f25d))

- The decode tree no longer shows a field running past its parent when damage
  stops the decoder inside a nested element: every field it stopped in ends
  where the enclosing value's closing tag starts (#2851). ([27bfd18](https://github.com/jscott3201/rusty-bacnet/commit/27bfd1812a456044a96bafbd03928d385d4c27bf))

- A BACnet/SC send dials each URI of an Address-Resolution-ACK once, however
  often the ACK names it (#2852). ([9ff0dc0](https://github.com/jscott3201/rusty-bacnet/commit/9ff0dc0a3f354986795a8a0d9e4dc18f31db6670))

- A BACnet/SC heartbeat timeout or expired rejection that met a stop could
  cut short the stop's wait for its Disconnect-ACK. The stop now finishes
  (#2852). ([203660b](https://github.com/jscott3201/rusty-bacnet/commit/203660b4861fe035abd6e0d20a66ea0ed08a37b6))

- **Breaking (Rust and Python APIs):** a request through a router to a down
  port fails with `Error::Transport`, not `Error::State`; in Python,
  `BacnetTransportError` (`ENETDOWN`), not `BacnetStateError`. `originate`
  gives `PortDown`. Python's errno for an unknown network is `ENETUNREACH`
  (#2875). ([6f87f7a](https://github.com/jscott3201/rusty-bacnet/commit/6f87f7ae5724c65f169bf3bf1ddc0daf5c7e2813))

- `ObjectDatabase::retire_refused` records an Event Enrollment whose evaluator
  reset fails for a later reset, as `remove` does (#2882). ([d6e92a0](https://github.com/jscott3201/rusty-bacnet/commit/d6e92a0685dc93d3837a2fb8d29952060ea79ceb))

- Saving an object's file, the persisted BDT or the multicast group no longer writes through a file or link
  already at its temporary name: the temporary file is always created new (#2921). ([ab3344e](https://github.com/jscott3201/rusty-bacnet/commit/ab3344e7eb9455b0bb944a289c3b4604ae26f3cb))

- A log kept in files no longer fails to start when its two image files hold
  the same generation and a record holds a NaN (#2921). ([4b0ff33](https://github.com/jscott3201/rusty-bacnet/commit/4b0ff33b06633acd8f5dbcb39da6ca7584e201a6))

- Hex text no longer takes a sign: `+f` in a MAC target, an MCP cursor or
  token, or octets to decode was read as `0x0F` and is now refused. An MS/TP
  target's hex form takes one or two digits, so `mstp:0x005` is refused
  (#2926). ([0c97fd6](https://github.com/jscott3201/rusty-bacnet/commit/0c97fd63c8322ea0f7aa9f380e51975aef7aff08))

- **Python API:** a `BACnetServer` on MS/TP starts on Linux. In 0.16.0 its `start()` panicked (`PanicException`: no
  reactor running) as soon as the serial port opened, so no Python MS/TP server could run there (#2930). ([6181e82](https://github.com/jscott3201/rusty-bacnet/commit/6181e82a7bbb757a63635d10c1827460ad3a14fe))

- **Wire:** ReadPropertyMultiple REQUIRED and the PICS count a conditional
  row as required while its object meets the condition: the Value types'
  command rows, fault limits and Event Enrollment fault rows, the Device
  clock, COV and backup rows, and the Audit Reporter delay rows (#2959). ([ccd5b5e](https://github.com/jscott3201/rusty-bacnet/commit/ccd5b5e7fb81ce365ac68bc6e6f4b333f3f7fb69))

- **Breaking (wire):** With target auditing the Device serves Audit_Level and
  Auditable_Operations beside its recipient, writable, and they govern
  operations on the Device. Set them with `DeviceObject::set_audit_policy` or,
  in Python, the new `configure_audit_recipient` keywords (#2960). ([ccd5b5e](https://github.com/jscott3201/rusty-bacnet/commit/ccd5b5e7fb81ce365ac68bc6e6f4b333f3f7fb69))

- A revert from the TUI or MCP overwrote a value changed since. It now reads
  its target first and leaves an entry that no longer holds the value written;
  its write goes right after that read, and not to an address that has become
  another device's (#2968, #3188). ([4367641](https://github.com/jscott3201/rusty-bacnet/commit/43676418e795810e431493e4a917f0f180e18a90))

- **MCP:** `bacnet_write` refuses a `reason` over 200 characters, and
  `bacnet_revert` more than 100 `entries`, as their schemas say, before
  anything is read or asked (#2969). ([55e3580](https://github.com/jscott3201/rusty-bacnet/commit/55e35806d5214a0c4f17645213f73dba151c57a4))

- An `audit.jsonl` record cut short by a full disk no longer spoils the next one: that record starts on a line of its own
  (#2969). ([55e3580](https://github.com/jscott3201/rusty-bacnet/commit/55e35806d5214a0c4f17645213f73dba151c57a4))

- `GpioDirectionPort` over an inner serial port without a drain times each
  frame by its wire time and returns `Ok`, instead of failing every write
  (#2970). ([e718475](https://github.com/jscott3201/rusty-bacnet/commit/e7184756bb3cafa2d2c8f928b25593f93880a8a5))

- `TokioSerialPort::enable_kernel_rs485` reads the port's RS-485 settings
  first and writes them back when setting them fails or reads back
  different, so a failed setup no longer leaves the port half changed
  (#2970). ([e718475](https://github.com/jscott3201/rusty-bacnet/commit/e7184756bb3cafa2d2c8f928b25593f93880a8a5))

- **Breaking (Rust API):** `GpioDirectionPort` turns the RS-485 driver off
  when dropped with a frame pending, after a failed drain once the frame
  can have left, and when a write or drain hangs past its time limit; its
  constructors take the line's baud rate for that (#2970). ([e718475](https://github.com/jscott3201/rusty-bacnet/commit/e7184756bb3cafa2d2c8f928b25593f93880a8a5))

- A write batch (the TUI's `writem`, or `bacnet_write` with `batch`) that
  writes an array element and the whole of that array is refused before
  anything is sent: its ledger entry could leave one write untracked or
  its revert stuck (#2988). ([858b220](https://github.com/jscott3201/rusty-bacnet/commit/858b2200993f6c447331176764c35f4d032d850e))

- The TUI no longer quits after a later revert-all once the exit guard's
  own revert has ended with its session or its wait was closed, and an
  empty `USER` no longer gives MCP writes an empty principal (#2988). ([858b220](https://github.com/jscott3201/rusty-bacnet/commit/858b2200993f6c447331176764c35f4d032d850e))

- `bacnet-types` with `std` compiles for 32-bit hosted targets such as
  `i686-pc-windows-msvc` and `wasm32-unknown-unknown`: its error type's
  32-bit size check now covers only builds without `std`, which firmware
  uses (#2995). ([4c76646](https://github.com/jscott3201/rusty-bacnet/commit/4c76646e5bc7606730844f3732c591990b93832e))

- The TUI's connection profiles dialog and Who-Is form count their rows as
  their lines wrap, so a long path or message no longer pushes the last
  line off the dialog (#2996). ([6adfb69](https://github.com/jscott3201/rusty-bacnet/commit/6adfb69337ff1516f4fac4545fef627229734fc4))

- **Rust API:** `bacnet_device_core::report::Reporter` takes a `now` earlier
  than the latest one passed in as that latest one, so a host clock that
  steps back no longer shortens a lifetime, re-arms a resend early or moves
  the next deadline back (#2999). ([62d5ebc](https://github.com/jscott3201/rusty-bacnet/commit/62d5ebc6f977e92d2bc69cde5ce84acd5dbd8015))

- `Client::shutdown_watches` now also waits for the notification receiver
  and schedulers of a watch hub that ended with its last watch, so those no
  longer hold the low-level client after it returns (#3007). ([4d32b67](https://github.com/jscott3201/rusty-bacnet/commit/4d32b67a25b9c49c7bc5c86554b670043fa8fe55))

- A TUI write or revert confirmation still open when the TUI ends, by a quit,
  a signal or its input ending, now leaves a `declined` audit record, and
  one whose session ends under it gives the reason `session-ended` (#3022). ([b91fc84](https://github.com/jscott3201/rusty-bacnet/commit/b91fc846dea996fbbb464c321c1f7a48e8536395))

- A BACnet/SC transport whose first hub connect fails, or whose `start` is
  dropped before it ends, reads as never connected, and a later `start` or
  send on it is refused as closed: make a new one (#3027). ([a51c184](https://github.com/jscott3201/rusty-bacnet/commit/a51c18482ed4df32a60a87f28a6f76948ea2723b))

- **Wire:** A node whose Device lists the COV notification services
  acknowledges a confirmed one while no client is attached, where it rejected
  it as unrecognized, and counts it: `unclaimed_cov_notifications`, in Python
  `server_seat_unclaimed_cov_notifications` (#3029). ([021de83](https://github.com/jscott3201/rusty-bacnet/commit/021de8380a45a665d5960c0d8364cbeaa3324121))

- A confirmed request that its caller drops, or that a stopped client on a
  running node ends, keeps its invoke ID for one APDU timeout or until the
  link stops, so no later request to that device reuses it while the old frame
  may still go out (#3024, #3037). ([6749d2c](https://github.com/jscott3201/rusty-bacnet/commit/6749d2c1fa64b8df6aebbebb8f7168e93581d12c))

- On Windows, the TUI's MCP listener no longer refuses a profile workspace
  with an OWNER RIGHTS entry, as a directory Python makes private has: it
  grants only the owner, who must already be you, SYSTEM or Administrators
  (#3123). ([e31730f](https://github.com/jscott3201/rusty-bacnet/commit/e31730f28f5d886ad33bc9e9107750a2d9cc9bd3))

- **Rust API:** `what_is_network_number` refuses an empty destination MAC, as
  every other request to one station does, instead of sending to it (#3157). ([5d6f47d](https://github.com/jscott3201/rusty-bacnet/commit/5d6f47db2961f5fa5cd91a841ad85557c892a49f))

- A value a device answers by ReadPropertyMultiple is given only for the
  object, property and array index it names. An element left out or out of
  order was shown as another's value, in `Device::read_many`, watches and
  `raw::rpm_rows` (#3158). ([0add8e1](https://github.com/jscott3201/rusty-bacnet/commit/0add8e1f9cbc2e02ddb67d987b8416549d33ccc1))

- An I-Am claiming a Max APDU Length Accepted below 50 octets no longer takes a usable value from its own device's row or another's, so one wrong or forged I-Am can't stop requests to a working device; `below_minimum_max_apdu_i_ams()` on `BACnetClient` and `bacnet_ops::Client` counts them (#3159). ([0912c7c](https://github.com/jscott3201/rusty-bacnet/commit/0912c7cc73d41433c89e29e2eaf0870048459f34))

- A passing socket error no longer ends a B/IP or B/IPv6 transport's receive
  side. A read a signal interrupts, or an error about one datagram, is read
  past at once (in the TUI's capture too), a shortage after 100 ms; only 10 s
  of errors in a row end it (#3161, #3166, #3182). ([9828e93](https://github.com/jscott3201/rusty-bacnet/commit/9828e930ea46ae64942859064fbae200a0bae082))

- A B/IPv6 start's VMAC probe ends on time when datagrams or read errors arrive without a gap; such a flood used to hold the start up for as long as it lasted (#3161). ([9828e93](https://github.com/jscott3201/rusty-bacnet/commit/9828e930ea46ae64942859064fbae200a0bae082))

- A managed COV subscription to a station named by its address follows it
  when its router changes: each renewal goes through the router the
  discovery table names then, or with no row the way the last one went
  (#3188). ([0fa38fb](https://github.com/jscott3201/rusty-bacnet/commit/0fa38fb57f0fb688027b065762763f810a9ba6ca))

- A watched point whose device refuses to renew its subscription is polled at
  once with its value kept: it is no longer unreachable until the first poll
  (#3188). ([820fc18](https://github.com/jscott3201/rusty-bacnet/commit/820fc18d1c004ddb404a7ff46a565b606b7ef529))

- Requests to the devices behind a router keep to the rate: those that waited
  behind one that got no answer left all at once when it was given up, and now
  go one by one (#3188). ([0fa38fb](https://github.com/jscott3201/rusty-bacnet/commit/0fa38fb57f0fb688027b065762763f810a9ba6ca))

- Devices behind a router that are known to be silent no longer hold up the
  watched ones beside them: a watch sends one attempt a turn there, and its
  requests that may go unanswered take a quarter of the network's time at most.
  No other request keeps those from going, however busy it is (#3188). ([820fc18](https://github.com/jscott3201/rusty-bacnet/commit/820fc18d1c004ddb404a7ff46a565b606b7ef529))

- A watch goes on through the router a device last answered by once the client
  has forgotten that device, ten minutes after its last word: a long poll
  interval no longer makes a healthy device's points unreachable. If another
  device's announcement names another router, both are tried (#3188). ([820fc18](https://github.com/jscott3201/rusty-bacnet/commit/820fc18d1c004ddb404a7ff46a565b606b7ef529))

- One object that never answers, or a request a device drops for its size, no
  longer makes every watched point of that device unreachable: only a point
  that doesn't answer alone is. The watch asks for such points in smaller
  requests, and together again after an hour (#3188). ([7b71c38](https://github.com/jscott3201/rusty-bacnet/commit/7b71c38c6565ee7efc06b3398576c2860dc2c681))

- A polled point that is read again after an outage no longer keeps the outage's
  note (`watch::hub::Snapshot::note`, `note` in MCP): it says why the point is
  polled again (#3188). ([07e0a23](https://github.com/jscott3201/rusty-bacnet/commit/07e0a230d6986fbb5f4cd600a17415e5d8649861))

- **Breaking (wire):** Access Rights and Access Zone refuse a written
  Global_Identifier too large for its 32 bits, as Access User and Access
  Credential do. They stored and served it before (#3190). ([cca8cd5](https://github.com/jscott3201/rusty-bacnet/commit/cca8cd569e705503930722cd3f4edad81848526b))

- On a router's application port, a server's confirmed notification completes when its acknowledgement returns
  through another router than the one its recipient was heard through, as a client's request there does (#3191). ([4b1ec51](https://github.com/jscott3201/rusty-bacnet/commit/4b1ec51301280c2abf680cae3e43fe099f05be8c))

- **Python API:** a cancelled `BACnetClient.read_bdt()` or `read_fdt()` frees
  its request at once; the same read started next was refused as already in
  flight (#3192). ([b8b2c34](https://github.com/jscott3201/rusty-bacnet/commit/b8b2c34bf5c1a47e13bb1540c2d7d1751ea7d34f))

- A request rate for one network holds whatever waits for other networks, and
  is an upper limit. A request that is dropped while it waits leaves no place
  empty (#3237). ([a12b2c9](https://github.com/jscott3201/rusty-bacnet/commit/a12b2c9d6814986332ccaf1b895fc4a3d48500ae))

- A managed COV subscription is renewed once in a lifetime. A notification
  that came while the renewal was waiting for its answer made the client send
  the next one at once (#3241). ([dfb5384](https://github.com/jscott3201/rusty-bacnet/commit/dfb538452d80bbc9a158f53d1897510950916c03))

- A request that a router refused no longer says that it never reached its
  device while the refusal may have been for another frame of the client,
  such as the acknowledgment of a notification or an unconfirmed request, and
  never says so on a node with a server (#3244). ([fbd3ba0](https://github.com/jscott3201/rusty-bacnet/commit/fbd3ba0d26ebed01e72389651bcb5f262868259b))

- `BACnetClient::add_device` and `add_routed_device` (Python `add_device`) can now fail: a full discovery table refuses a new address with `Error::LimitReached`, where they returned `Ok` and stored nothing. A routed address looked up in vain names the full table (#3248). ([ecbf19b](https://github.com/jscott3201/rusty-bacnet/commit/ecbf19bf02e39b7afb18d136e3691e7603051a60))

- The client now acknowledges a segmented answer's first segment at once.
  With a proposed window above one it left the device waiting for a timeout,
  or the read failed. The window it states is always 1 to 127 (#3256). By
  Andrew Rodgers, ACE IoT Solutions. ([53cedb1](https://github.com/jscott3201/rusty-bacnet/commit/53cedb171eafce65070309ad818e14a74f9e2974))

- A client busy with one peer's segmented notifications now ends another
  peer's unfinished one before it takes any segment that came after its time
  was up. Before, it took every waiting segment first (#3257). By Andrew
  Rodgers, ACE IoT Solutions. ([c155d1a](https://github.com/jscott3201/rusty-bacnet/commit/c155d1a718dbd1ec0b44010ea9d011571c89e130))

- A client too busy to take a segment of a confirmed notification no longer
  answers it with an Abort: the peer could be told that a notification failed
  which the application then received. The peer sends the segment again
  (#3257). By Andrew Rodgers, ACE IoT Solutions. ([c155d1a](https://github.com/jscott3201/rusty-bacnet/commit/c155d1a718dbd1ec0b44010ea9d011571c89e130))

- A segment of a confirmed request that names another service than the
  request's first segment now ends the request with an Abort. The client and
  the server joined it to the request before (#3257). By Andrew Rodgers, ACE
  IoT Solutions. ([c155d1a](https://github.com/jscott3201/rusty-bacnet/commit/c155d1a718dbd1ec0b44010ea9d011571c89e130))

- A write or command to a device named by its instance is refused, not sent,
  when another device claims that instance, or the device's address announces
  itself as another, while the device is asked or the write waits (#3268). ([0ac93c4](https://github.com/jscott3201/rusty-bacnet/commit/0ac93c4570a9fc8f244590572990cae8ca86ddaf))

- A burst of announcements no longer ends a lookup's wait for a second device
  with the same instance, and a discovery during one lists only devices that
  answered it (#3268). ([0ac93c4](https://github.com/jscott3201/rusty-bacnet/commit/0ac93c4570a9fc8f244590572990cae8ca86ddaf))

- A send that is held up no longer fails a segmented request whose next
  segment came in time, at the server and the client (#3277). ([27db937](https://github.com/jscott3201/rusty-bacnet/commit/27db9371488a29711c3a6e3fd7d213d2772f2a79))

- On a router's application port, a source Audit recipient given as an address on one of the router's networks gets
  its records, whatever the length of its MAC there. Before, the node reported CONFIGURATION_ERROR or refused to
  start (#3291). ([15348a4](https://github.com/jscott3201/rusty-bacnet/commit/15348a4208426608c69d87d7808dbd6579853fd4))

- **Breaking (behaviour):** A Notification Forwarder on a router goes by the port a notification came in on: it no longer broadcasts a copy back onto that network, nor sends one to a station that heard the broadcast. A Port_Filter that doesn't name the router's ports refuses the start (#3379). ([b49fc5b](https://github.com/jscott3201/rusty-bacnet/commit/b49fc5b92189eaee071bac29221632792dac18e3))

## [0.16.0] - 2026-12-05

### Release highlights

This pre-1.0 release makes `bacnet-ops` the high-level client, reaches
devices only where they answered the client's own questions, brings
post-quantum key exchange to BACnet/SC, and moves the device request path
into a sans-IO core that firmware can run. It breaks Rust, Python and CLI
APIs and changes some on-the-wire behaviour, most visibly how a client
finds and keeps a device, which unsolicited announcements it believes, and
what a BACnet/SC connection negotiates. Building from source still needs
Rust 1.95. Before moving a v0.15.0 integration, read the
[upgrade guide](https://jscott3201.github.io/rusty-bacnet/project/upgrading/v0-16/),
which groups what changes by area; the migration notes below give the
exact replacements. Conformance remains partial, and this release is not a
full-conformance or BTL certification claim.

- **A high-level client.** `bacnet_ops::Client` replaces `Engine`: `Device`
  handles, pinned to an address or following a device instance, read,
  write, list objects and take inventories, and `Client::watch` keeps
  points under COV or polling. The parts only the `bacnet` tool uses move
  to the new `bacnet-tool` crate (#2560).
- **Devices where they answered.** A device named by its instance is
  reached only where it answered the client's own Who-Is. Unsolicited I-Am
  and Network-Number-Is messages no longer move a device, change its router
  or set the network number, and an answer counts only from the path its
  request took. `bacnet discover` and `bacnet find` ask the local network
  unless told to go wider (#2560, #2588, #2596, #2823, #2824, #2825, #2826,
  #2831, #2839).
- **Typed errors.** Rust errors say what went wrong instead of carrying
  text: a request a stop or lost connection cut off is
  `Error::RequestCutOff`, saying whether it may have gone out, so a write
  isn't repeated blindly; persisted state that can't be loaded or saved is
  `Error::Persistence`, and a call in the wrong state `Error::State`. Python
  raises the new `BacnetStateError` for the wrong state and
  `BacnetLookupError` for a device it can't place (#1833, #2561, #2819).
- **Python, the same way.** `await client.device(target)` gives a `Device`
  handle by address, instance or discovery row, with reads, writes,
  priority arrays, inventories and `Device.watch()` streams; routed
  targets, routing-table queries and I-Am arrivals have their own types
  (#2561, #2603, #2612).
- **Endpoints with full roles.** An endpoint session runs a full
  `BACnetClient` and `BACnetServer` on its one address, Python's
  `endpoint.client()` included, in place of the narrow role handles
  (#2617).
- **Post-quantum BACnet/SC.** Nodes and hubs offer the hybrid
  X25519MLKEM768 key exchange by default, which protects recorded traffic
  against later decryption, and an opt-in policy requires ML-DSA
  certificates. Nodes can pin the hub's key; every side limits a peer's
  certificate chain, hubs and direct listeners cap one source's pending
  handshakes, a hub budgets broadcasts per certificate, and every TLS
  session reports what it negotiated (#2855, #2871, #2872, #2889, #2891,
  #2900, #2914).
- **Server hardening.** Device passwords are compared without leaking
  their length and throttled per source, a policy refusal comes before the
  password check, and each peer's share of segmented responses is capped,
  a direct BACnet/SC peer's by its certificate (#2913, #2915, #2936,
  #2938).
- **A sans-IO device core.** The new `bacnet-device-core` crate answers
  reads, writes, Who-Is and Who-Has and keeps COV subscriptions over an
  `ObjectDatabase`, with or without std; `bacnet-server` runs on it
  (#2178, #2303).
- **Written configuration that survives a restart.** Objects with storage
  keep the reporting settings, Timer and Channel configuration, Load
  Control shed levels and Descriptions a peer writes, saved before the
  write is answered, until the application clears them (#1952, #2243,
  #2331, #2364, #2502).
- **A claimed Protocol_Revision.** A device claims revision 22 (the
  default), 23 or 24; its Device object, PICS and supported lists follow
  the claim, and an object newer than the claim is refused when added.
  Python takes `protocol_revision=` (#2846, #2847).
- **Faster request paths.** ReadPropertyMultiple answers are encoded in
  place and their values decoded as slices of the answer. Event summaries
  read only the objects that can be in their answer, through an index, and
  GetEventInformation reads each Notification Class once per request, so
  on a 4,000-object device with 20 classes it takes about 0.8 milliseconds
  instead of 2.0 (#2918, #2920, #2944).
- **Standard 223 export (experimental).** `bacnet export 223-experimental`,
  an MCP tool and Python write a device's points as a proposed ASHRAE
  Standard 223 point list in Turtle; the draft and the output can change
  (#2436).
- Two crates publish for the first time: `bacnet-device-core`, the sans-IO
  device core, and `bacnet-tool`, the `bacnet` tool's own machinery.

### Migration notes

- **Requests cut off by their link (Rust and Python API, #1833):** a request
  whose retry or later segment a stopped link refused, or a BVLC management
  request whose wait a stop dropped, is `Error::RequestCutOff { sent: true }`:
  don't repeat a write on it blindly. In Python catch `BacnetError` for it
  (the link's refusal raised `BacnetTransportError` before; the BVLC wait was
  already `BacnetError`) and read the message for whether it went out. ([e45a818](https://github.com/jscott3201/rusty-bacnet/commit/e45a818726c2a4dc5b14f36a7eb7bd692a7d01c8))

- **Persisted state (Rust API, #1833):** match `Error::Persistence(e)` where a
  snapshot, saved state or a storage backend failed with `Error::Encoding` or
  `OutOfRange`, and read `e.kind()` and `e.is_damage()`. A custom backend
  builds one with `PersistenceError::new(kind, detail)`; its own failure is
  kind `BackendFailed`. ([fb0b4bb](https://github.com/jscott3201/rusty-bacnet/commit/fb0b4bb3cab5e402b1aa8414f676d781ebf6aa12))

- **Lifecycle errors (Rust and Python API, #1833, #2819):** match
  `Error::State` where you matched `Error::Transport` of kind `NotConnected`
  or `AlreadyExists`. In Python, catch `BacnetStateError` (or `RuntimeError`)
  where a stopped link, a second start (`EEXIST`) or a B/IPv6 foreign device's
  broadcast before its BBMD resolves raised `BacnetTransportError`. A call in
  the wrong state raised a plain `RuntimeError`; now a retry loop on
  `BacnetError` catches it too, so let `BacnetStateError` through. ([e45a818](https://github.com/jscott3201/rusty-bacnet/commit/e45a818726c2a4dc5b14f36a7eb7bd692a7d01c8))

- **Transport I/O and length errors (Rust and Python API, #1833):** match
  `Error::Transport` for a serial port's open, read or write, GPIO, the RS-485
  ioctl, VMAC entropy and the SC direct bind, and `Error::SendTooLong` for an
  NPDU too long for B/IP, MS/TP or Ethernet. In Python, catch `OSError` where
  a serial open raised `RuntimeError`. ([8f7b9dd](https://github.com/jscott3201/rusty-bacnet/commit/8f7b9dd0274b2b56cc95432ecf1f8610dba2d8b5))

- **Transport encode and decode errors (Rust API, #1833):** the BVLL and
  BVLL6 encoders' refusals are `Error::Encode`, with the same text; a
  persisted BDT or B/IP multicast-group file that doesn't decode, and a
  refused BVLC response, are `Error::Decoding`, whose text starts `decoding
  error at offset N: `; an SC direct response too long for its peer is
  `Error::SendTooLong`, with that variant's text. ([63ef9b4](https://github.com/jscott3201/rusty-bacnet/commit/63ef9b4064f1dd65faf56d4c50627926018584a9))

- **Typed errors (Rust API, #1833):** `Error::Encoding` and
  `Error::OutOfRange` are gone, so an arm on either no longer compiles. Match
  the kind: `State(Lifecycle::..)` (`NotRunning`, `Stopping`, `Closed`),
  `InvalidConfig`, `InvalidArgument`, `Unsupported`, `LimitReached`,
  `RequestCutOff`, `SendTooLong`, `Transport`, `Persistence`, and the codecs'
  `Encode`, `Decoding` and `Range`; the text stays, unprefixed. Build one with
  `Error::invalid_config(label)` and its siblings, or `Refusal::text`. ([fb0b4bb](https://github.com/jscott3201/rusty-bacnet/commit/fb0b4bb3cab5e402b1aa8414f676d781ebf6aa12))

- **Log reporting settings (Rust API, #1952):** `LogSnapshot` gains
  `reporting`, a `LogReportingSettings`; a custom `LogPersistence` must store
  it, or a peer's write is answered but lost. A saved write wins over its
  setter: call `clear_written_reporting` first (Python:
  `clear_written_reporting=True`) to apply yours. Version 1 files still load. ([d2e54f2](https://github.com/jscott3201/rusty-bacnet/commit/d2e54f26d8dab88876bbe573b319b89af0455e89))

- **Colour output storage (Rust API, #1956):** `ColorOutputSnapshot` gains
  `default`, and `present_value` becomes an `Option`; a custom
  `ColorOutputPersistence` stores both. Once a peer's default is saved,
  `set_default_color` and `set_default_color_temperature` keep it: call
  `clear_written_default` first (Python: `clear_written_default=True`) to
  apply yours. Old files still load. ([be28d3d](https://github.com/jscott3201/rusty-bacnet/commit/be28d3d1280e3bb1a98092483ad4531a128c2c8e))

- **BACnet/SC hub control-message limit (wire, #2034):** the hub now drops a
  client certificate's network-layer messages beyond a burst of 256 and 32 a
  second, shared by all its connections. For a client that legitimately sends
  more, such as a router fronting many networks, raise the limit with
  `ScHubTlsConfig::with_control_rate_limit` (Python
  `ScHub(control_rate_limit=(burst, per_second))`), and watch
  `control_rate_drops` in the hub's status outcomes. ([a46bdca](https://github.com/jscott3201/rusty-bacnet/commit/a46bdcaba3410ac35ab90727e8d492c71f3d4d77))

- **MCP plan grants (#2159):** run `bacnet mcp authorize --profile NAME` again for a profile with an `[mcp.plan]` authorized before this release: its plan writes are refused (`plan-budget-unavailable`) until the authorization has started a write count. Rust callers building a `PlanGrant` set `authorized_unix` and call `start_budget` on the workspace. ([91d1c2b](https://github.com/jscott3201/rusty-bacnet/commit/91d1c2b42ac5e2cdedfa413484a3b3ec2884fef0))

- **Device instance (Python API, #2171):** `BACnetServer`, `BipEndpoint`,
  `ScEndpoint` and `MstpEndpoint` built with `device_instance=4194303` now
  raise `ValueError` at construction, where a server used to fail at
  `start()`. Use an instance from 0 to 4194302. ([a2075be](https://github.com/jscott3201/rusty-bacnet/commit/a2075bee72c3f0a19b89ad8ffcc27c0fdaafa95e))

- **Reserved instance (Rust API, #2171):** `ObjectDatabase::add` refuses an
  object at instance 4194303, a Device included, and `DeviceIdentity::new`
  returns `Error::Range` for it. Give the object or identity an instance from
  0 to 4194302. ([a2075be](https://github.com/jscott3201/rusty-bacnet/commit/a2075bee72c3f0a19b89ad8ffcc27c0fdaafa95e))

- **Createability (Rust API, #2172):** delete `is_createable` overrides and
  forwarding impls. To ask whether CreateObject builds a type, call
  `ObjectTypeRegistry::creates(object_type)` on the server configuration's
  registry; to make a custom type creatable, register a constructor for it. ([931af80](https://github.com/jscott3201/rusty-bacnet/commit/931af80c99fbccd927d61385c9c9deaa05632714))

- **CreateObject constructors (Rust API, #2173):** exhaustive `ServerConfig`
  literals need `object_types: ObjectTypeRegistry::default()`, or end
  with `..ServerConfig::default()`. ([931af80](https://github.com/jscott3201/rusty-bacnet/commit/931af80c99fbccd927d61385c9c9deaa05632714))

- **Value types (Rust API, #2177):** `standard_array_property` and
  `standard_list_property` are gone; use
  `bacnet_types::datatype::standard_value_type(object_type, property)` and its
  `is_array()` or `is_list()`. Building a `PropertyMetadata` is unchanged; a
  custom object that overrode `is_array_property` or `is_list_property` for a
  vendor property can state it on the row with `with_value_type` instead. ([f2e9bbf](https://github.com/jscott3201/rusty-bacnet/commit/f2e9bbf6b4842b0b296301179880afcec8da91fa))

- **Writability and shapes (Rust API, #2177):** call
  `property_metadata::is_writable_property(&object, p)`, `is_array_property`
  or `is_list_property` instead of the trait methods. An override moves onto
  the rows: the write capability, or a vendor array or list with
  `with_value_type`. `decode_write_property_value` takes the property's
  `Option<ValueType>` in place of the list flag
  ([guide](docs/rust-api.md#migrating-custom-objects-to-016)). ([c921e47](https://github.com/jscott3201/rusty-bacnet/commit/c921e47e6eb0ea101b76e74fbfc433d6ee5bfa89))

- **Device core (Rust API, #2178):** `ReadPropertyMultipleBudget` moved from
  `bacnet_server::server` to `bacnet_device_core::read`; update imports.
  `bacnet_server::handlers::handle_read_property` and `handle_who_has` are
  gone: read through `bacnet_device_core` (`responder::Responder` or the
  staged `read` functions with `NoOverlay`) or the server's `read_local`. ([0fca54a](https://github.com/jscott3201/rusty-bacnet/commit/0fca54a0ec24bc2fe02955fd435b1350af183c6b))

- **Device core RPM and WPM (Rust API, #2178):** for
  `handlers::handle_read_property_multiple`, use `Responder::read` or
  `read::RpmPlan` with a budget. For
  `handlers::handle_write_property_multiple`, use `Responder::write`, or
  `write::write_property_multiple` then `write::end_unmade`. ([d1078b7](https://github.com/jscott3201/rusty-bacnet/commit/d1078b7e076aaf7e264172a2b8b5e5dada94eb4a))

- **Device core writes (Rust API, #2178):**
  `bacnet_server::handlers::handle_write_property` is gone: write through
  `bacnet_device_core` (`responder::Responder::write`, or
  `write::write_property` then `write::end_unmade` for the bare handler's
  behaviour) or the server's `write_local`. ([714df2c](https://github.com/jscott3201/rusty-bacnet/commit/714df2cbf850ffc881cce54f13272942ef87c182))

- **Audit hooks (Rust API, #2179):** a custom Audit Log implements the hidden
  `AuditLog` and lends it from `audit_log()` and `audit_log_mut()`; its
  required `storage()` returns what `audit_log_storage_internal` did, so a
  sink without storage is no longer possible. Callers read
  `audit_log().map(|log| log.storage())`. Reporter settings go through
  `audit_reporter_mut()` and `AuditReporterAuthority::configure`, which a
  wrapper can no longer intercept. ([f8b1e87](https://github.com/jscott3201/rusty-bacnet/commit/f8b1e8729cb2330bba03c6f707d83e4fc58a671d))

- **CovReporting (Rust API, #2179):** lend `cov()` in place of
  `supports_cov() -> true` and move the COV hooks into `impl CovReporting`;
  a property-only object answers `supports_subscribe_cov()` with `false`.
  `cov_reported_properties` returns `None` for the type's Table 13-1 row. A
  custom Life Safety object narrows its own properties. Concrete calls need
  `use bacnet_objects::traits::CovReporting` ([details](docs/rust-api.md#capabilities)). ([93676f2](https://github.com/jscott3201/rusty-bacnet/commit/93676f20fae7478faccfcfe161b576cf87397adb))

- **Creation and deletion (Rust API, #2179):** move a type's
  `creation_only_properties` and `initialize_property` into
  `impl Creatable for MyType` (`CREATION_ONLY_PROPERTIES` and
  `initialize_property`; an empty `impl` when it has none); a CreateObject
  constructor for it is registered by returning `MyType` itself. Replace an
  `is_deleteable() -> false` override with the builder's or
  `ObjectTypeRegistry`'s `keep_from_deletion(type)`
  ([details](docs/rust-api.md#creation-and-deletion)). ([7cba26e](https://github.com/jscott3201/rusty-bacnet/commit/7cba26e78ae639508ad7db55c0bff4a1e935f3be))

- **EnrollmentEval (Rust API, #2179):** `enrollment_eval_state_internal`,
  `set_enrollment_eval_state_internal`, `enrollment_eval_source_internal`,
  `set_enrollment_eval_source_internal` and
  `commit_event_enrollment_reliability_internal` become `eval_state`,
  `set_eval_state`, `eval_source`, `set_eval_source` and `commit_reliability`
  on `EnrollmentEval`, lent by `enrollment_eval()`/`_mut()`. Seed an Event
  Enrollment's Event_State with `set_event_state`; Alert Enrollment has no
  external seeding route. ([8c9a380](https://github.com/jscott3201/rusty-bacnet/commit/8c9a380c4c38444e02d2756205c84b53cf52746c))

- **ReliabilityEval (Rust API, #2179):** move `evaluate_reliability_internal`,
  `reliability_evaluation_inhibited_internal` and `set_reliability_internal`
  into `impl ReliabilityEval` without `_internal`, lent by `reliability_eval()`.
  Calls become `obj.reliability_eval().map(|r| r.set_reliability(..))` and
  `obj.reliability_eval().map(|r| r.evaluate_reliability())`
  ([details](docs/rust-api.md#capabilities)). ([8c9a380](https://github.com/jscott3201/rusty-bacnet/commit/8c9a380c4c38444e02d2756205c84b53cf52746c))

- **EventReporting (Rust API, #2179):** move the intrinsic-reporting hooks
  into `impl EventReporting`, lent by `event_reporting()`/`_mut()`; calls on a
  concrete type need `use bacnet_objects::traits::EventReporting`. Commit,
  inhibit and enrollment-summary hooks drop `_internal`; the correlated hooks
  become `acknowledge_alarm(state, &timestamp)`, and the bits-only
  `acknowledge_alarm` is removed ([details](docs/rust-api.md#capabilities)). ([5054fea](https://github.com/jscott3201/rusty-bacnet/commit/5054feae6cadc919fd6cf61cbf8e54da9ab54b40))

- **File storage (Rust API, #2179):** a custom File object lends its
  `FileStorage` from `file_storage()` and `file_storage_mut()` instead of the
  `_internal` names, with the same bodies; callers rename the same way
  ([details](docs/rust-api.md#capabilities)). ([d73b32d](https://github.com/jscott3201/rusty-bacnet/commit/d73b32dfd1401695f12c31202be4271b444d91c8))

- **LocalInput, LifeSafety (Rust API, #2179):** `set_present_value_internal`
  and its siblings become `impl LocalInput` (lent by `local_input()`);
  `report_access_input_internal` is `LocalInputValue::AccessControl`.
  `apply_life_safety_operation` moves into `impl LifeSafety` (lent by
  `life_safety()`), and `set_life_safety_operation_expected_internal` is
  `LifeSafety::set_life_safety_operation_expected`. For
  `supports_access_event_batch_internal` use `access_events().is_some()`
  ([before and after](docs/rust-api.md#capabilities)). ([2d6f9cf](https://github.com/jscott3201/rusty-bacnet/commit/2d6f9cfae7dae1de1b9aab1b91c226ac4a45e167))

- **Log hooks (Rust API, #2179):** `log_buffer_internal`,
  `log_record_identities_internal` and the three `add_*_record` hooks leave
  `BACnetObject`. Add a record to a built-in Trend Log, Trend Log Multiple or
  Event Log with its own `add_record`; a custom log lends the hidden
  `LogBuffer` from `log_buffer()` and `log_buffer_mut()`. A wrapper around a
  built-in COV Trend Log or Event Log no longer reaches its Enable/window gate
  or its received-notification opt-in. ([d73b32d](https://github.com/jscott3201/rusty-bacnet/commit/d73b32dfd1401695f12c31202be4271b444d91c8))

- **BACnetObject (Rust API, #2179):** the trait is now the core a custom
  object implements plus one accessor per capability.
  [Migrating custom objects to 0.16](docs/rust-api.md#migrating-custom-objects-to-016)
  maps every removed or renamed method of the series to its new home. ([7cba26e](https://github.com/jscott3201/rusty-bacnet/commit/7cba26e78ae639508ad7db55c0bff4a1e935f3be))

- **ScheduleRunner (Rust API, #2179):** move the four Schedule hooks from
  `impl BACnetObject` into `impl ScheduleRunner` unchanged, and lend it from
  `schedule_runner(&mut self)`. `s.tick_schedule(..)` becomes
  `s.schedule_runner().and_then(|r| r.tick_schedule(..))`, and
  `retry_refusals_naming` is reached the same way. On a concrete
  `ScheduleObject`, importing `ScheduleRunner` keeps direct calls
  ([details](docs/rust-api.md#capabilities)). ([f8d93e4](https://github.com/jscott3201/rusty-bacnet/commit/f8d93e471e7e5e211a0e2dc0fa7f175a51d1677f))

- **Timed (Rust API, #2179):** move clock hooks into `impl Timed`, return it
  from `timed()`; one `bind_clocks(&Clocks)` replaces the three binds. Move
  `profile.expire(now)` into `DurableWrites::expire_staged`;
  `durable_writes_internal` is `durable_writes`. `advance_time_internal` and
  `lighting_blink_count_internal` are gone; `MonotonicClock`,
  `DeadlineWaker` and `DurableWrites` are public. `set_monotonic_clock` and
  `set_deadline_waker` drop `_internal`. New: `start_outputs`
  ([Capabilities](docs/rust-api.md#capabilities)). ([f0e8b7a](https://github.com/jscott3201/rusty-bacnet/commit/f0e8b7a29ffe5c5791ad711a881426458843f404))

- **Custom objects (Rust API, #2181):** implement `property_metadata` with a
  row per served property, universal ones included. With
  `use bacnet_objects::property_metadata::{PropertyConformance as C,
  PropertyMetadata as M, PropertyWriteCapability as W};` a row is
  `M::new(PropertyIdentifier::OBJECT_NAME, C::RequiredRead, None, W::ReadOnly)`.
  The rows are the only list an object writes (#2197). ([127e17e](https://github.com/jscott3201/rusty-bacnet/commit/127e17ea6c0dc5c89a03edff517486321680c07a))

- **Watch hub (Rust API, #2185):** `bacnet_ops::watch::WatchOptions` has a new
  `agent` field; a struct literal that lists every field adds `agent: false`
  (or ends with `..WatchOptions::default()`). ([64bb7eb](https://github.com/jscott3201/rusty-bacnet/commit/64bb7eb27f0b27657f4591b2c9a5dfc06efaf097))

- **Timer (wire and Rust API, #2192):** Present_Value reads and takes an
  Unsigned timeout in milliseconds instead of the Enumerated timer state; read
  Timer_State for the state. `TimerObject::start`, `stop`,
  `set_initial_timeout`, `set_update_time` and `set_expiration_time` are gone:
  drive the timer by writing Present_Value, Timer_Running or Timer_State, and
  configure it with `set_pres_value_range` and `set_default_timeout`.
  Initial_Timeout no longer takes writes. ([13442db](https://github.com/jscott3201/rusty-bacnet/commit/13442db938dee45ca9fc2c91fad46fde4c15e75c))

- **Property list (Rust API, #2197):** drop `fn property_list` and
  `fn required_properties` from custom objects; `.property_list()
  .contains(&p)` becomes `has_property(&rows, p)`. The Device's old list
  included Property_List, and `has_property` still answers true for it.
  `property_list_from_metadata` and `required_properties_from_metadata`
  become `property_list(&rows)` and `required_properties(&rows)`. The new
  list omits Object_Identifier, Object_Name and Object_Type; use the rows
  for the old set. ([349f531](https://github.com/jscott3201/rusty-bacnet/commit/349f5311c24fcab0019b6044fa0f941209ce28ef))

- **TUI-attached listener (Rust API, #2203):** `bacnet_mcp::attach::Listener::bind`
  takes a `SessionRuntime`: `Own` runs the sessions on a runtime of the
  listener's own, `Callers` on the caller's (tests on a paused clock). ([ae61fde](https://github.com/jscott3201/rusty-bacnet/commit/ae61fde4fc8992fd0e1bb29211d3a016e405345f))

- **bacnet-objects features (Rust API, #2215):** a no_std build with `alloc` alone no longer lends event reporting or stages durable writes. A no_std host that drives either names the features, `features = ["alloc", "event-reporting", "durable-writes"]`; `std` builds need nothing. ([c4ceb81](https://github.com/jscott3201/rusty-bacnet/commit/c4ceb815e20ccb7fd98452fccb59c36ff41918d8))

- **Audit sink helpers (Rust API, #2228):** `handle_audit_notification(db, sink, request)` becomes `(db, device, sink, request)`: pass the Device your identity names, such as `identity.device_oid()`. A missing Device still refuses the batch with DEVICE / OPERATIONAL_PROBLEM. `handle_confirmed_audit_notification` is removed; call `handle_audit_notification`. ([c61fc80](https://github.com/jscott3201/rusty-bacnet/commit/c61fc80f40c97135a7b88fab12a91366c3253336))

- **ScheduleWrite (Rust API, #2264):** build it with
  `ScheduleWrite::new(value, priority, references)`, adding `.with_retry(true)`
  for a retry and `.with_relinquish(true)` for a NULL that gives up a slot
  your custom `ScheduleRunner` held (owed or removal writes). ([065573e](https://github.com/jscott3201/rusty-bacnet/commit/065573e6a5091ae32b00059fb9db5a7a577bbaa2))

- **Event reporting (Rust API, #2271):** `EventReporting::commit_event_transition`
  on a built-in object with Event_Detection_Enable FALSE now fails with
  `DetectionDisabled`. Binary Output and Multi-state Output start with
  detection off, so turn it on before committing. ([65036ce](https://github.com/jscott3201/rusty-bacnet/commit/65036ce5a0d3289448503d8c08c6db838504bb56))

- **COV table (Rust API, #2303):** import `CovPolicy`, `CovCounters`,
  `CovRecipient`, `CovSubscription`, `CovSubscriptionKey`, `CovSample`,
  `CovObservation` and the other subscription types from
  `bacnet_device_core::cov`; `bacnet_server::server` no longer re-exports
  `CovPolicy` or `CovCounters`. `CovSubscription::expires_at` is a
  `bacnet_time::Instant`; `CovSubscriptionTable::subscribe`,
  `subscribe_multiple` and `remaining_lifetime` are internal, so a host
  keeps a `CovTable` itself. ([b0269c4](https://github.com/jscott3201/rusty-bacnet/commit/b0269c40211e2629eeaa2454e51e8b0d633d49a7))

- **Intrinsic delays (Rust API, #2303):** pass your monotonic `now`
  (`bacnet_objects::event::Instant`, re-exported) to the intrinsic evaluation
  and tick and to the detectors. A custom `EventReporting` keeps its own due
  instant and returns it from `next_due`; a wrapper must forward `next_due`.
  Without one, the server serves a custom reporter's delay at its next
  whole-second sweep, as before. ([377a462](https://github.com/jscott3201/rusty-bacnet/commit/377a4622d71bd48d99dd12bf2a5ff14d23ee6807))

- **Event reporting (Rust API, #2303):** add `bacnet-device-core` (with
  `std`) and import `handle_acknowledge_alarm`, `AcceptedAcknowledgeAlarm`,
  `AcknowledgmentNotificationContext`, `handle_get_event_information`,
  `GetEventInformationBudget` and `ReliabilityChange` from
  `bacnet_device_core::event`, not from `bacnet_server::handlers`,
  `bacnet_server::server` and `bacnet_server::fault_detection`. ([7f52442](https://github.com/jscott3201/rusty-bacnet/commit/7f52442efc3dd808667925fa7b8b067fd9ffd652))

- **Event reporting logs (Rust API, #2303):** `FaultDetector::new` takes no
  argument: its `comm_timeout` was never read. A direct caller of
  `handle_get_event_information` no longer gets a warning logged when an
  object's summary doesn't project; `handle_get_event_information_configured`
  returns that object and the reason as `EventInformationFailure::Projection`. ([7f52442](https://github.com/jscott3201/rusty-bacnet/commit/7f52442efc3dd808667925fa7b8b067fd9ffd652))

- **bip-core node actions (Rust API, #2307):** a `match` on `node::Action` handles `ReleasePrevious { exchange, to, entry }`: send `Action::message()` to `to` and report it with `Node::exchange_sent` or `Node::exchange_failed`, as for `Register`. `NodePort` does this already. ([97f8d43](https://github.com/jscott3201/rusty-bacnet/commit/97f8d437c75ed58830bdd37908973596ea5671ff))

- **bip-core foreign BBMD (Rust API, #2308):** `node::Foreign::bbmd` is `Option<SocketAddrV4>`: `Foreign::new` sets `Some`, so wrap an address you assign in `Some`, and compare with `Some(peer)`. `Link::broadcast` refuses a waiting foreign node's broadcast with `SendRefusal::NoBbmd`; ask `Node::admit_broadcast` first, as before. ([23a0299](https://github.com/jscott3201/rusty-bacnet/commit/23a0299e161f160d9eeac1dede589b7edf7df442))

- **Configured BBMD (Rust API, #2308):** write `ForeignDeviceConfig { bbmd: (ip, port).into(), .. }` where you wrote `bbmd_ip: ip, bbmd_port: port`, or `"host:port".parse()?` for a host name; read the port back with `config.bbmd.port()` and the address with `config.bbmd.address()`. ([23a0299](https://github.com/jscott3201/rusty-bacnet/commit/23a0299e161f160d9eeac1dede589b7edf7df442))

- **SubscribeCOV refusal (wire, #2317):** a client that recognised a refused
  indefinite subscription by SERVICES / OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED
  now gets SERVICES / VALUE_OUT_OF_RANGE; ask again with a finite lifetime. ([239ed1d](https://github.com/jscott3201/rusty-bacnet/commit/239ed1d0b09c7b83aea601e5b6949d43af50196c))

- **Event Enrollment (Rust API, #2319):** `bacnet_server::event_enrollment::encode_out_of_range_params` and its four siblings are gone: they wrote the evaluator's private legacy layout, no standard form. The report types (`EventEnrollmentEvaluationReport` and the rest) keep their `bacnet_server::event_enrollment` paths and are bacnet-device-core's, re-exported; a host without the server takes them from `bacnet_device_core::event::enrollment` (its `event-enrollment` feature, which `std` turns on). ([e1129be](https://github.com/jscott3201/rusty-bacnet/commit/e1129be30cb21eb8c9e7709c9f2a0730defba0f5))

- **Event Enrollment (Rust API, #2319):** `EventEnrollmentReliabilityResult::state_change` is an `EventStateChange`, not an `Option`, since a pass commits a Reliability change only with its transition, and `event_type()` returns the `EventType` itself; drop the `Some(..)` and the unwraps. ([4e1e7ca](https://github.com/jscott3201/rusty-bacnet/commit/4e1e7ca2f4163317ddd5599041616740a210064f))

- **Alert Enrollment (Rust API, #2331):** assign Event_Enable,
  Notification_Class and Event_Detection_Enable through
  `set_event_enable`, `set_notification_class` and
  `set_event_detection_enable` instead of the fields, and read them with
  `read_property`. ([dd78612](https://github.com/jscott3201/rusty-bacnet/commit/dd786122c4eea1c77ef0ea0d2a7dea2720a9e12b))

- **Snapshot formats (Rust API, #2364):** `NotificationClassSnapshot`,
  `ForwarderSnapshot` and `AccessRightsSnapshot` gain a `description` field,
  and the logs keep one too. A file holding one is log schema version 3,
  `RBNNCL02`, `RBNFWD02` or `RBNACR02`, which older builds refuse; files
  without one keep their octets. ([c4b7bf3](https://github.com/jscott3201/rusty-bacnet/commit/c4b7bf3c561e7d97d9845b31ef3382cacd636343))

- **Snapshot formats (Rust API, #2364):** `TagsSnapshot` and
  `ColorOutputSnapshot` gain `description`, and the second is no longer
  `Copy`: clone it. A `TagsPersistence` or `ColorOutputPersistence` backend
  of your own must store and return it. Files holding one are `RBNTAG02` or
  `RBNCLR03`, which older builds refuse. With storage, a Device, lighting
  output or colour object now refuses a written Description past 16 KiB,
  and a saved one wins over `set_description` until
  `clear_written_description`. ([e4d7d04](https://github.com/jscott3201/rusty-bacnet/commit/e4d7d0430757c5ee1f903c20142edcf30482e8a9))

- **Durable log size (#2364):** a durable log's largest Buffer_Size drops
  slightly, to leave room for a Description: Trend Log 828,251, Event Log
  178,426, Trend Log Multiple 15,848. A log configured above the new limit
  but within the old one (for example a Trend Log at 828,300) is now
  refused when it opens; lower its Buffer_Size. ([c4b7bf3](https://github.com/jscott3201/rusty-bacnet/commit/c4b7bf3c561e7d97d9845b31ef3382cacd636343))

- **B/IPv6 configured BBMD (Rust API, #2365):** write `Bip6ForeignDeviceConfig { bbmd: (ip, port).into(), .. }` where you wrote `bbmd_ip: ip, bbmd_port: port`, or `"host:port".parse()?` for a host name; read the port back with `config.bbmd.port()` and the address with `config.bbmd.address()`. ([e0baa82](https://github.com/jscott3201/rusty-bacnet/commit/e0baa8276e4a5b93e9640bc317297ce1d2067ef6))

- **Claimed B/IP port (#2366):** a device or tool that shared its port, say
  47808, with another stack on one host now fails to start. Give each stack
  its own port or address (`share_port_by_address`), or set
  `share_wildcard_port` (CLI `--share-port`) on every stack that shares it;
  unicast then reaches only one of them. Exhaustive `ServerConfig` and
  `ClientConfig` literals need `share_wildcard_port: false`. ([523a355](https://github.com/jscott3201/rusty-bacnet/commit/523a355a5b56fada48bb0637727b69bd38c68abf))

- **B/IP receive time (Rust API, #2373):** drop the `now` argument from
  `Link::receive` calls and from your `Policy::admit_management` impl. A
  policy that needs the time, such as a rate limit, reads its own clock
  there, or keeps the `now` the host passes to the port. `Node::receive` and the ports' `receive` still take `now`. ([12bedaa](https://github.com/jscott3201/rusty-bacnet/commit/12bedaab2a2c43a8a1ad0dabb15fea3fd74e882a))

- **Property value encoders (Rust API, #2376):** `encode_bacnet_property_value`
  and the `encode` methods of `ReadPropertyACK`, `ReadPropertyMultipleACK`,
  `ReadAccessResult`, `ReadResultElement`, `CreateObjectRequest` and
  `CovNotificationRequest` return `Result<(), Error>`: propagate or handle it.
  `ReadPropertyAckRef::encode_to_sink` fails with
  `bacnet_encoding::sink::SinkEncodeError`, whose `Full` holds the old
  `SinkFull`. ([059fe5b](https://github.com/jscott3201/rusty-bacnet/commit/059fe5b99820bfd63bc79aac37120b58bb407759))

- **Property value boundaries (Rust API, #2376):**
  `bacnet_encoding::constructed::PropertyValueBoundary` gains
  `OneOctetContext(u8)`, a one-octet context tag followed by the end of the
  input or a context tag 0. Add an arm to any exhaustive match on it. ([059fe5b](https://github.com/jscott3201/rusty-bacnet/commit/059fe5b99820bfd63bc79aac37120b58bb407759))

- **Claimed B/IPv6 port (#2385):** two B/IPv6 stacks on one host and port no
  longer both start. Give each its own port, or set `share_wildcard_port`
  (Python's keyword, CLI `--share-port`) on each: both then hear the groups,
  but each unicast reaches one. macOS never let two normal nodes share; there
  a normal node and a foreign device on one port now need it on the later one. ([265c965](https://github.com/jscott3201/rusty-bacnet/commit/265c9656e9ffa60cd9f5978095376c1dd299db0a))

- **B/IPv6 foreign-device one-shots (CLI, #2388):** a command run with `--ipv6 --foreign-bbmd` now waits for the BBMD to accept its registration and exits with an error if it refuses or stays silent for 5 seconds. Fix the BBMD's address or its foreign-device policy, or drop `--foreign-bbmd` to run on the local link only. ([ce431ed](https://github.com/jscott3201/rusty-bacnet/commit/ce431ed09bf411e2d27f0b866c152ccf087bad38))

- **Device zone (Rust API, #2395):** `TagsSnapshot` gains `zone`
  (`WrittenZone`) and `ServerConfig` gains `clock_zone_writable`; exhaustive
  struct literals set both. A Device file holding a written half is
  `RBNTAG03`, which older builds refuse. ([adfecbf](https://github.com/jscott3201/rusty-bacnet/commit/adfecbf4484974da95bb35cc2001c5818491fb02))

- **Audit Log snapshot (Rust API, #2407):** `AuditLogSnapshot` gains a
  `description` field; set it to `None` in a struct literal. A slot holding
  one is schema version 4, which older builds refuse; slots without one
  keep their octets. ([adfecbf](https://github.com/jscott3201/rusty-bacnet/commit/adfecbf4484974da95bb35cc2001c5818491fb02))

- **Server (Rust API, #2412):** a `ServerConfig` with `cov_retry_timeout_ms: 0` no longer starts; set it to at least 1, or leave the 3,000 ms default. ([ace368d](https://github.com/jscott3201/rusty-bacnet/commit/ace368da2c6ed2aaeb98cf82f8c7b26355a44bfd))

- **Multi-state alarm values (Rust API, #2415):** `set_alarm_values` on
  `MultiStateInputObject` and `MultiStateValueObject` returns
  `Result<(), Error>`. Set it, with any count it needs, before
  `with_reporting_persistence`; after that call a restored State_Text may
  leave fewer states than the list names, so handle that refusal rather
  than end the start with `?`. A saved list wins without that check. ([6f5187c](https://github.com/jscott3201/rusty-bacnet/commit/6f5187cefac903ced35d97eab84444f6878380dc))

- **Typed names (CLI, TUI, MCP, #2435):** type and expect `enable` for
  `log-enable`, `command` for `command-np`, `restart-autonegotiation` for
  `restart-autoneg`, `kiloohms` and `megaohms` for `kilohms` and `megohms`,
  and `segmented-both`, `segmented-transmit`, `segmented-receive` and
  `no-segmentation` for `both`, `transmit`, `receive` and `none`; the old
  names are refused. The TUI device list keeps its short labels. ([ab6c201](https://github.com/jscott3201/rusty-bacnet/commit/ab6c2017f24f2c3f32dc5a83d93b48f07cc4014b))

- **Enum names (Rust and Python API, #2435):** rename `Segmentation::BOTH`,
  `TRANSMIT`, `RECEIVE`, `NONE` to `SEGMENTED_BOTH`, `SEGMENTED_TRANSMIT`,
  `SEGMENTED_RECEIVE`, `NO_SEGMENTATION`; `KILOHMS` and `MEGOHMS` to
  `KILOOHMS` and `MEGAOHMS`; `RESTART_AUTONEG` to `RESTART_AUTONEGOTIATION`;
  `LOG_ENABLE` to `ENABLE`; `COMMAND_NP` to `COMMAND`. Drop any use of
  `NetworkReachability`. ([ab6c201](https://github.com/jscott3201/rusty-bacnet/commit/ab6c2017f24f2c3f32dc5a83d93b48f07cc4014b))

- **SC disconnect causes (Rust and Python API, #2438):** `PeerClose`
  (`peer_close`) now means a Disconnect-Request only. A WebSocket the hub
  closes or drops is `WebSocketClosed { close_status }` (`websocket_closed`),
  or `WebSocket(Closed)` or `WebSocket(StreamEnded)` (`websocket`). A read
  that ends in a reset, end of file, abort or broken pipe moved from
  `WebSocket(Receive)` to `WebSocket(StreamEnded)`. ([fbe43ed](https://github.com/jscott3201/rusty-bacnet/commit/fbe43ed02650c7a46dec3995ff927cb53cf1b3eb))

- **SC dial error kinds (Rust and Python API, #2438):** match `TcpRefused`
  beside `TcpDial`. A real dial whose upgrade answer lacked or mis-stated the
  subprotocol reported `WebSocketHandshake` (`websocket-handshake`); it now
  reports `HubSubprotocolMissing` or `HubSubprotocol`, and their `Direct`
  counterparts on a direct dial. ([fbe43ed](https://github.com/jscott3201/rusty-bacnet/commit/fbe43ed02650c7a46dec3995ff927cb53cf1b3eb))

- **Local writes (Rust API, #2446):** import `LocalCommandSource` from
  `bacnet_device_core::write::local` (add `bacnet-device-core` to your
  dependencies); `bacnet_server::LocalCommandSource` and the
  `bacnet_server::command_source` module are gone. `write_local` and
  `write_local_encoded` take it as before. ([927a762](https://github.com/jscott3201/rusty-bacnet/commit/927a762963820df4db2a2989f7ef6974c3eb0eac))

- **SC dial error kinds (Rust and Python API, #2463):** match
  `AddressUnreachable` beside `TcpDial`, and `WebSocketHeader`,
  `UpgradeResponseSyntax` and `UpgradeResponseValue` beside
  `WebSocketHandshake`. Dials that reported `tcp-dial` or
  `websocket-handshake` for those faults now report `address-unreachable`,
  `websocket-header`, `upgrade-response-syntax` or `upgrade-response-value`
  (Python's `cause_detail`). ([80468bc](https://github.com/jscott3201/rusty-bacnet/commit/80468bcf7e9ba9059b1262c066121e4905e854df))

- **Load Control (Rust API, #2464):** `LoadControlObject::set_actual_shed_level`
  is gone. Implement `bacnet_objects::load_control::LoadShedder` for the loads
  and install it with `set_shedder`: its `shed` returns a `ShedStatus` with the
  progress and the expected and actual levels, and its `stop` ends shedding.
  Set Shed_Levels and their descriptions with `set_shed_levels`. ([902d59a](https://github.com/jscott3201/rusty-bacnet/commit/902d59af843c9c41709b4b0a563e5ee37c1a16df))

- **Enum spellings (Rust and Python API, #2471):** rename
  `ErrorCode::INVALID_TIME_STAMP` to `INVALID_TIMESTAMP` (Python
  `ErrorCode.INVALID_TIMESTAMP`) and `LifeSafetyMode::PRE_ARMED` to
  `PREARMED`. Output that printed `invalid-time-stamp` or `pre-armed` now
  prints `invalid-timestamp` or `prearmed`. `FromStr` and names typed into the
  CLI, TUI or MCP server ignore separators, so the old spellings still parse
  there. ([50120c5](https://github.com/jscott3201/rusty-bacnet/commit/50120c5e267cff969863129e027aa67d0284adf4))

- **Unknown choices (Rust API, #2474):** a `match` on `NotificationParameters`,
  `LogDatum`, `LogValue`, `LogData` or `EventLogDatum` needs an `Opaque` arm:
  a choice a later revision adds, its octets kept as received, which the
  encoders write back unchanged. Replace `LogDatum::from(value)` or
  `value.into()` with `LogDatum::try_from(value)`, whose error is the opaque
  member value, which has no Trend Log datum. ([4a15f6c](https://github.com/jscott3201/rusty-bacnet/commit/4a15f6c75c6df95e84b1a6534bd9d2fa60085a97))

- **Saved log records (#2474):** a log snapshot an older build saved with a
  record nested one level deeper than a ReadRange-ACK carries now loads
  without that record, logging a warning; such a record made every page
  that carried it fail to decode. The records older than it each take the
  next number up. ([4a15f6c](https://github.com/jscott3201/rusty-bacnet/commit/4a15f6c75c6df95e84b1a6534bd9d2fa60085a97))

- **Audit Log (Rust API, #2483):** a `match` on `BACnetAuditLogDatum` needs
  an `Opaque` arm. An Audit Log snapshot an older build saved with a record
  nested deeper than an AuditLogQuery-ACK carries now loads without that
  record, logging a warning; each older record's sequence number moves up by
  the number of newer records dropped. ([3e71ec5](https://github.com/jscott3201/rusty-bacnet/commit/3e71ec53ce554d76499cc1fa30e160c569d3e351))

- **Event notification counters (Rust and Python API, #2537):** read
  `confirmed_waited_for_invoke_id` where you read `confirmed_no_invoke_id`.
  It counts confirmed notifications that waited for an invoke ID, since none
  is dropped for want of one any more; no counter replaces the old drops. ([d70a1ef](https://github.com/jscott3201/rusty-bacnet/commit/d70a1ef0f4d26f7f6ede6ae03c547269ad8c6ae1))

- Rust `acknowledge_alarm(mac, process, oid, state, source)` becomes `acknowledge_alarm(mac, &AcknowledgeAlarmRequest)` (the old `acknowledge_alarm_request` name); Python adds `timestamp` and `time_of_acknowledgment`. `from_legacy_bool(true/false)` becomes `SUCCESSES_ONLY` / `ALL`. bacnet-ops `hex(bytes)` becomes `octets::hex`, and the colon form `octets::hex_sep(bytes, ":")` (#2559). ([092032b](https://github.com/jscott3201/rusty-bacnet/commit/092032ba532012e984e1301a0ac1cff381a96ccc))

- Drop `AsBip` bounds and imports and call `TransportPort::as_bip`; a transport that wrapped another overrides `data_link`, `bip_transport` and `bip6_transport` to forward to it (#2560). ([2505fb1](https://github.com/jscott3201/rusty-bacnet/commit/2505fb14d913455ec5a602201d67889e67fb9753))

- **bacnet-tool (Rust API, #2560):** depend on `bacnet-tool` and import
  `bacnet_tool::{safety, class, bbmd}` for the old `bacnet_ops` paths;
  frame summaries and field trees stay in `bacnet_ops::decode`.
  Call `bacnet_tool::bbmd::read_bdt(&client, bbmd)` (and `read_fdt`, `bip`,
  `registration_bbmd`) for the `Engine` methods.
  [Moved to bacnet-tool](docs/rust-api.md#moved-to-bacnet-tool) has the
  full table. ([fc09455](https://github.com/jscott3201/rusty-bacnet/commit/fc09455b62fb8c8a4cc2aa69843e49623296f8eb))

- **bacnet discover (CLI, #2560):** add `--global` to reach every network as
  before, or `--dnet N` for one network; on a large routed site keep a range
  on a global Who-Is. ([06e23bf](https://github.com/jscott3201/rusty-bacnet/commit/06e23bf22d93004a984acc350eb841630eee95c6))

- **Discovery table by address (Rust API, #2560):** handle the `Result` from
  `get_device` (`Error::AmbiguousDevice` lists each claimant); call `DeviceTable::find` for `get(instance)` and
  `get(network, mac)`, network 0 local, for `get_by_mac` and
  `get_by_network_address`; read `instance` and `claimants` from
  `DeviceCollisionEvent`; give each device its own address, as one MAC
  holds one. Python: catch `BacnetAmbiguousDeviceError`. ([2b8812a](https://github.com/jscott3201/rusty-bacnet/commit/2b8812a30e55ef8b7f1c48573232453702ab01d7))

- **Discovery rows (Rust API, #2560):** a `DiscoveredDevice` built as a
  struct literal sets `last_announced`: when the device last sent an I-Am,
  or `None` for a row registered by hand. ([7b2de78](https://github.com/jscott3201/rusty-bacnet/commit/7b2de78105b5da2ff2e01524342cda825d16c2f4))

- **bacnet-ops Client (Rust API, #2560):** rename `Engine` to `Client`,
  the `bacnet_ops::engine` paths to `bacnet_ops::client`, and drop the
  `Arc`; read through `client.device(target).await?` instead of passing an
  instance to each read; pass a `DeviceAddress` to the `RequestLimits`
  gates and `Reader`.
  [Engine becomes Client](docs/rust-api.md#engine-becomes-client) has the
  full table. ([7b2de78](https://github.com/jscott3201/rusty-bacnet/commit/7b2de78105b5da2ff2e01524342cda825d16c2f4))

- **ops discovery (Rust API, #2560):** write `engine.who_is(scope, range)` as
  `client.discover(Discover::from(scope).range(low..=high).wait(wait))`, or as
  `bacnet_ops::raw::who_is(client.low_level(), &scope, range)`, which carries
  no rate cap. `WhoIsScope` is `Scope`, and `Scope::Directed` takes a
  `bacnet_ops::Station` where it took a target string:
  `Station::local(&client.station_mac(text).await?)`, or
  `Station::routed(router, network, &mac)` past a router (#2599). ([06e23bf](https://github.com/jscott3201/rusty-bacnet/commit/06e23bf22d93004a984acc350eb841630eee95c6))

- **ops device lookup (Rust API, #2560):** name a device behind a router with
  its network (`5:1234`), or set `with_resolve_scope(ResolveScope::Global)`
  (or a network) on the client, or `.resolve_scope(..)` on its connect
  builder; a miss is `OpsError::UnknownDevice`, whose `asked` field says where
  the Who-Is went. ([06e23bf](https://github.com/jscott3201/rusty-bacnet/commit/06e23bf22d93004a984acc350eb841630eee95c6))

- **bacnet-ops priorities (Rust API, #2560):** `label::priority_label(n)` is
  `Priority::new(n)?.purpose()` and `label::PRIORITIES` is `Priority::COUNT`;
  `parse_value_with_priority` and `parse_value_for_with_priority` return
  `Option<Priority>` (`.get()` for the number); `bacnet_ops::safety::Effect`
  is `bacnet_ops::write::Effect`, its `held_by` an `Option<Priority>`, and it
  gains `Unknown`. ([70ccf8d](https://github.com/jscott3201/rusty-bacnet/commit/70ccf8d7659df92dcc3cf9e153b7cb13e6008e8d))

- **bacnet-ops raw layer (Rust API, #2560):** import `Reader`, `Halt`,
  `RpmFailure`, `rpm_failure`, `rpm_rows`, `unreachable` and `timed_out`
  from `bacnet_ops::raw`; match `ReadVia::Mixed`; `MAX_BATCH` and
  `MAX_BATCH_PROPERTIES` are gone; `DeviceSummary` is only `PartialEq`;
  give `read_event_information` a fetch whose error is `From<PagingFault>`;
  `bip6_vmac` fails with `VmacLookup`. ([11d3974](https://github.com/jscott3201/rusty-bacnet/commit/11d397452fdbccad16afabbf58f2e6f250abab73))

- **bacnet-ops reads (Rust API, #2560):** `engine.read(instance, object,
  wanted)` is `device.read_object(object, wanted)`, a `Result<ObjectRead,
  OpsError>`; `engine.read_property(instance, ..)` is `device.read((object,
  property))`, a `Value` whose `raw` holds the octets; match `OpsError`, with
  `e.unreachable()` and `e.timed_out()`; rename `RowError` to `PropertyError`.
  [Values, readings and
  OpsError](docs/rust-api.md#values-readings-and-opserror) has the table. ([11d3974](https://github.com/jscott3201/rusty-bacnet/commit/11d397452fdbccad16afabbf58f2e6f250abab73))

- **bacnet-ops watch (Rust API, #2560, #2795):** import `Hub`, `Lease`,
  `Snapshot`, `WatchOptions` and the other hub types from `watch::hub`; the
  snapshot's `State` and `Source` are `watch::hub::Phase` and `Source`. Build
  a `watch::Point` with `device.point("ai:1")`: its `device` is a
  `watch::Binding` (`At(address)`, or `Follows` from a following handle), not
  an instance. Match `Why` and `WatchError` with a wildcard arm. Applications
  call `client.watch(points)`. [Watching
  points](docs/rust-api.md#watching-points) has the table. ([6c9572b](https://github.com/jscott3201/rusty-bacnet/commit/6c9572be2d412cdbfefe4b56f9a05de742e40624))

- **Python discovery (#2560):** pass `scope="global"` to `who_is()` or
  `discover()` to reach devices behind routers as before, or a network number
  for one network. ([06e23bf](https://github.com/jscott3201/rusty-bacnet/commit/06e23bf22d93004a984acc350eb841630eee95c6))

- **bacnet-tool writes by address (Rust API, #2560):** give each
  `WriteSpec` the device's `address` beside `device`; read
  `Preview::address`; call `safety::turn(client, rate, &address, instance)`
  (fails with `safety::Unsent`) and `safety::reach` for `find`; pass the
  address and the client's own network number to `plan::undo_preview`.
  Ledger entries gain an optional `address`. Every `Caller` implements
  `may_look`; `revert_refusal` is optional. ([414f7a5](https://github.com/jscott3201/rusty-bacnet/commit/414f7a5f38ee6417f6432c55c5fb3fd9f7e18180))

- **discover (Python API, #2561):** `discover(timeout_ms=3000, low_limit=a, high_limit=b)` is `discover(wait=3.0, low=a, high=b)`. Rows are `Discovered`: use `row.instance`, `row.address`, `row.network` and `row.entry` (the old `DiscoveredDevice`). `who_is_directed(address, ...)` is `who_is(scope=address, ...)`; an MS/TP station is `"mstp:5"`. ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- **Discovery parameters (Python API, #2561):** rename `low_limit=`/`high_limit=` to `low=`/`high=` on `who_is` and the Who-Has calls, and `timeout_ms=3000` to `wait=3.0` (seconds, 0 to 3600) on `who_has_replies` and `discover_routers`. Pass them and `scope` by keyword: `who_has_replies(obj, 1, 9)` is `who_has_replies(obj, low=1, high=9)`. ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- **Lookup errors (Python API, #2561):** `except BacnetError` still catches an unknown device; code that told it apart by message can catch `BacnetLookupError`, which also catches `BacnetAmbiguousDeviceError`. Each of its `candidates`, a `(network, mac)` pair, is a `client.device()` target. ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- **Watch hubs (Rust API, #2561):** `watch::hub::Hub::new` returns `Result<Hub, WatchError>` instead of `Result<Hub, String>`: an invalid `WatchOptions` is `WatchError::Settings(reason)`, a call outside a Tokio runtime `WatchError::NoRuntime` (it panicked), and a client whose 256 ranges are all held by live hubs `WatchError::Hubs`; drop a hub to free one. `Watch::next()` reads a watch without `futures_util::StreamExt`. ([7385cb6](https://github.com/jscott3201/rusty-bacnet/commit/7385cb6e1264f19609827f0e5fc77f609abe6239))

- **Discovery scope (Rust API, #2588):** `who_is(range)` is
  `who_is(Broadcast::Global, range)`, `who_is_network(n, range)` is
  `who_is(Broadcast::Network(n), range)`, `who_has(object, range)` is
  `who_has(Broadcast::Global, object, range)`, and `who_has_replies` takes
  the scope first. A Who-Is or Who-Has encoded by hand for
  `broadcast_unconfirmed` is `Broadcast::Local`. ([c91a65a](https://github.com/jscott3201/rusty-bacnet/commit/c91a65ae557d60ed130b7729c41211cf86b9f7dc))

- **Managed COV (Rust API, #2588):** `CovTarget` is `Station`:
  `CovTarget::local(mac)` is `Station::local(mac)`, `CovTarget::routed(r, n, a)`
  is `Station::routed(r, n, a)` and `CovTarget::of_device(&d)` is
  `Station::from(&d)`. `manage_cov_subscription` and
  `manage_cov_property_subscription` take `&station`; cancel with
  `unsubscribe_cov` or `unsubscribe_cov_property` to the same station in
  place of `unsubscribe_cov_target` and `unsubscribe_cov_property_target`. ([54fec70](https://github.com/jscott3201/rusty-bacnet/commit/54fec70edf9743ae8ac68a0abf42c27375ceafd0))

- **Client by instance (Rust API, #2588):**
  `client.read_property_from_device(i, ..)` is
  `client.read_property(&client.resolve_device(i).await?, ..)`, and likewise
  for each `_from_device` and `_to_device` call. The lookup now comes first,
  so an unknown or contested instance is refused before an invalid
  WritePropertyMultiple, GetEventInformation, GetEnrollmentSummary or write
  priority is. ([54fec70](https://github.com/jscott3201/rusty-bacnet/commit/54fec70edf9743ae8ac68a0abf42c27375ceafd0))

- **Client (Rust API, #2588):** `read_property_routed(router, net, mac, ..)`
  is `read_property(&Station::routed(router, net, mac), ..)`, and
  `confirmed_request_routed` is `confirmed_request` to such a `Station`. A
  call's first argument is now `&impl ToStation`: a slice, array, `Vec` or
  `MacAddr` passes as before; `mac.as_ref()` and a type that only derefs to
  `[u8]` (`Bytes`, `Box<[u8]>`, `Cow<[u8]>`) are written `&mac[..]`. ([4bb6390](https://github.com/jscott3201/rusty-bacnet/commit/4bb6390203157de727e82711c1ee7fe6495fa635))

- **WriteGroup (Rust API, #2588):**
  `write_group(&WriteGroupDestination::LocalBroadcast, &req)` is
  `write_group(Broadcast::Local, &req)`; `RemoteBroadcast(n)` is
  `Broadcast::Network(n)` and `GlobalBroadcast` is `Broadcast::Global`.
  `write_group(&WriteGroupDestination::Device(mac), &req)` is
  `write_group_directed(&mac, &req)`. Network 0 and 65535 are refused as
  before: `Broadcast::Local` and `Broadcast::Global` are those. ([079a601](https://github.com/jscott3201/rusty-bacnet/commit/079a60156bd5d808d0f57ee9afffdab20ecbe45d))

- **MCP (#2589):** follow `next` from `bacnet://devices` for later pages. A saved `bacnet://devices/after/{instance}` URI is refused; the page URI now also carries the network and the MAC in hex. ([51ac4dc](https://github.com/jscott3201/rusty-bacnet/commit/51ac4dc15aae7daad426eab3e25a55b8969e3d82))

- **bacnet find (CLI and TUI, #2596):** add `--global` to search every
  network as before, or `--dnet N` for one network; in the TUI write
  `:find --global NAME`, and quote a name that starts with `--`. ([dea8ae7](https://github.com/jscott3201/rusty-bacnet/commit/dea8ae70f76fa7723e0742a20b5314f54d39df9c))

- **who_has_replies (Rust API, #2596):** `BACnetClient::who_has_replies` can
  now return more than one row per device and object: one heard directly
  and through a router, through two routers, or from two devices sharing an
  instance; the list stops at 4096. Dedupe by device and object for one row
  each. ([dea8ae7](https://github.com/jscott3201/rusty-bacnet/commit/dea8ae70f76fa7723e0742a20b5314f54d39df9c))

- **Python Who-Has (#2596):** pass `scope="global"` to `who_has_by_id()`,
  `who_has_by_name()` or `who_has_replies()` to search behind routers as
  before, or a network number for one network. ([dea8ae7](https://github.com/jscott3201/rusty-bacnet/commit/dea8ae70f76fa7723e0742a20b5314f54d39df9c))

- **Network number controls (Rust API, #2597):** match
  `NumberControl::WhatIs { broadcast }` where you matched
  `NumberControl::WhatIs`. ([b52231c](https://github.com/jscott3201/rusty-bacnet/commit/b52231cfb4a69f1a6fbe0083d43edf9bb9798746))

- **SC TLS material (Rust API, #2600):** match `ScTlsConfigError` variants instead of `Error::Encoding` text from `from_der`, or convert with `?` (into `bacnet_types::error::Error`, or `OpsError::Tls`). Load PEM with `from_pem`/`from_pem_files` instead of `sc_tls::pem`, or decode DER with `rustls::pki_types::pem::PemObject`. Keep one unencrypted key per key file. Python code matching the old SC messages matches the new ones (see [docs/python-api.md](docs/python-api.md)). ([e554a52](https://github.com/jscott3201/rusty-bacnet/commit/e554a52f8cbb0537138099335ddd0bbfe9dc8e08))

- **Router application local scope (Rust API, #2601):** `TransportPort` has a
  new method, `attached_networks`, naming a transport's local networks; a
  wrapper must forward it. ([e1d6e3c](https://github.com/jscott3201/rusty-bacnet/commit/e1d6e3c6c9fc8d6681d75045db90c7fa7a2de5a6))

- **Watch (Rust API, #2603):** `Lifetime::new` returns `Result` and refuses
  more than 28,800 s; `WatchError::Settings` holds a `Refusal`, and
  `WatchOptions::validate` returns `WatchError`; `WatchOptions` gains
  `subscribe`; `Watch::points` returns a `Vec`. Match `Why::PollOnly` and
  `WatchError::Closed`, and expect `None` from a watch whose hub shut down. ([ba0969a](https://github.com/jscott3201/rusty-bacnet/commit/ba0969aebddbdf5c8a7510409a75d5be601fd0b5))

- **Frame decoder (Rust API, #2612):** `bacnet_ops::decode::DecodedApdu::device` is
  replaced by `i_am: Option<Result<IAmRequest, String>>`, the decoded I-Am or why it
  failed: `apdu.i_am.and_then(Result::ok).map(|i_am| i_am.object_identifier.instance_number())`
  gives what `device` held. `FrameSummary.device` is unchanged. ([7e517bc](https://github.com/jscott3201/rusty-bacnet/commit/7e517bcda693d61a4701ceaf19bfd5cbc90d9976))

- **Frame decoder NPDU (Rust API, #2612):** add `dest_address` to any
  `DecodedNpdu` literal. ([d97b759](https://github.com/jscott3201/rusty-bacnet/commit/d97b759a15542efe73f2489ab9fca2e0c34c3d90))

- **Python API:** Breaking: an invalid B/IP `interface` given to `BACnetClient` or `BACnetServer` now raises `ValueError` at construction, where `start()` used to raise `RuntimeError`; catch it there (#2614). ([79166e1](https://github.com/jscott3201/rusty-bacnet/commit/79166e1d35a01dba0595680dacb1d42602e076de))

- **Frame summaries (Rust API, #2614):** read `FrameSummary::link_message`
  where you read `link`. A `FrameSummary` literal or pattern names the new
  `original_source` and `parse_error` fields (or ends in `..`), a `Link`
  literal names `original_source`, and a `match` on `Framing` needs a
  wildcard arm. ([2b0b6e2](https://github.com/jscott3201/rusty-bacnet/commit/2b0b6e20f3096ade362caace07fc10755876c744))

- **Client segmentation (Rust API, #2617):** replace `segmented_response_accepted: false` with
  `segmentation: Segmentation::SEGMENTED_TRANSMIT` (or `NO_SEGMENTATION` to send no segments
  either), and the builders' `.segmented_response_accepted(..)` with `.segmentation(..)`. A struct
  literal names `segmentation` and `apdu_segment_timeout_ms`, or ends with
  `..ClientConfig::default()`. ([72d66e9](https://github.com/jscott3201/rusty-bacnet/commit/72d66e956b1178d70dd812dd5c786c4bbd822a60))

- **Endpoint client (Python API, #2617):** `EndpointClient`'s calls keep
  their names on the `BACnetClient` from `endpoint.client()`; drop
  `write_property`'s `commandability=` and `service_scope()` (table in
  [docs/python-api.md](docs/python-api.md#migration-endpointclient-to-the-endpoints-bacnetclient-2617)).
  With `source_audit_reporter`, a write's `priority` makes it a command at
  that priority for Audit. ([394fd79](https://github.com/jscott3201/rusty-bacnet/commit/394fd7907925881c45a9461171e9d9d61d6ca2bb))

- **Endpoint server (Rust API, #2617):** `server()` borrows the session's
  `BACnetServer` in place of the narrow role's handle, so a call that used
  the handle now reaches the server; for another task, clone what it needs
  from the server, such as `server().database()`, in place of
  `cloned_server_handle()`. Give the session its database and Device
  identity, not the builder. ([5a09b1a](https://github.com/jscott3201/rusty-bacnet/commit/5a09b1a2a9daff080fd9ffd25062313f273c1957))

- **Endpoint server role handle (Rust API, #2617):** use `server()`, which
  borrows the full server, where you used `ServerRoleHandle`, and
  `is_running()` for `is_session_alive()`. For `RESPONDER_SERVICES` and
  `RESPONDER_OPT_IN_SERVICES` read the Device's Protocol_Services_Supported,
  or `bacnet_objects::device::EXECUTED_SERVICES`
  ([table](docs/rust-api.md#the-narrow-server-role-is-gone)). ([1084357](https://github.com/jscott3201/rusty-bacnet/commit/10843571a8057c0687f4a031f8adf78375354987))

- **Endpoint mutation policy (Python API, #2617):** `device_write_policy=f`
  becomes `mutation_policy=f`, asked about every mutation of every object. A
  0.15.0 callable such as `return context.source_network is None` then lets
  every local peer write any writable property (WriteProperty and each
  WritePropertyMultiple element), change the Device's Description, create
  and delete objects, and use the list services, AtomicWriteFile and
  WriteGroup. ([373144f](https://github.com/jscott3201/rusty-bacnet/commit/373144f0546c02e0ae4279c4e2e073c46da4e50d))

- **Endpoint server calls (Python API, #2617):** drop `services=`. Read the
  Device's Protocol_Services_Supported for `service_scope()`, and use
  `status()` or a server call for `is_session_alive()`. `status()` drops
  `responder_declined`: `server_seat_apdus` and `server_seat_full_drops`
  count what the server was handed and what its full queue dropped (table in
  [docs/python-api.md](docs/python-api.md#migration-endpointserver-to-the-endpoints-bacnetserver-2617)). ([373144f](https://github.com/jscott3201/rusty-bacnet/commit/373144f0546c02e0ae4279c4e2e073c46da4e50d))

- **Endpoint mutation policy, the reverse (Python API, #2617):** a renamed
  callable that checked only `property_identifier` now allows that property
  on every object, not only the Device, and denies the COV subscriptions the
  read-only default allows. Check `object_identifier` too, allow what you
  mean to by `context.service`, and deny the rest, or leave
  `mutation_policy` out for the read-only server. ([373144f](https://github.com/jscott3201/rusty-bacnet/commit/373144f0546c02e0ae4279c4e2e073c46da4e50d))

- **Endpoint wire behaviour (Python, #2617):** an endpoint is now
  discoverable: a scanner-style endpoint answers a global Who-Is with its
  I-Am, so it appears in other tools' device lists. A tool that read its
  Protocol_Services_Supported to learn what it may write must try the write:
  the read-only server denies writes it lists. ([373144f](https://github.com/jscott3201/rusty-bacnet/commit/373144f0546c02e0ae4279c4e2e073c46da4e50d))

- **Endpoint invoke IDs (Rust and Python API, #2617):** a client on an
  endpoint session with both roles holds at most 192 confirmed requests at
  once; past that a request fails at once with the invoke-IDs-exhausted
  error, where it could reach 256 while the server was idle. Keep fewer in
  flight, or give a client that needs all 256 a client-only session or a
  link of its own. ([d1708bf](https://github.com/jscott3201/rusty-bacnet/commit/d1708bf2d8203f454121d1654d7c52fb1a1c4dc9))

- **Endpoint server role counters (Rust API, #2617):** a monitor that read
  `PolicyCountersSnapshot::responder_declined` of a session with a server role
  reads `server_seat_counters()` for what the server's seat dropped, and the
  server's own counters (`server()`'s `request_admission_counters()` and the
  rest) for what it refused. ([0162ee1](https://github.com/jscott3201/rusty-bacnet/commit/0162ee10afa817d734bc5c37bd686cacfd76e7c0))

- **Endpoint server role (Rust API, #2617):** compose a server-role session
  with `device(identity)`, or make a node that only asks a
  `SessionRole::ClientOnly` session. In place of `with_device_writes`, give
  `with_server` a builder whose `ServerPolicy` decides writes; move a
  reinitialize handler and password and a `read_work_limit` (as
  `read_property_multiple_budget`) onto that builder
  ([table](docs/rust-api.md#the-narrow-server-role-is-gone)). ([0162ee1](https://github.com/jscott3201/rusty-bacnet/commit/0162ee10afa817d734bc5c37bd686cacfd76e7c0))

- **Endpoint wire behaviour (Rust API, #2617):** an endpoint session with a
  server role is now discoverable: it answers a global Who-Is with its I-Am
  and serves every read. A node that only asks stays silent as a
  `SessionRole::ClientOnly` session. A tool that read Protocol_Services_Supported
  to learn what it may write must try the write: the read-only server denies
  writes it lists. ([0162ee1](https://github.com/jscott3201/rusty-bacnet/commit/0162ee10afa817d734bc5c37bd686cacfd76e7c0))

- **Endpoint stop (Rust API, #2617):** let go of every database guard before
  `EndpointSession::stop()` where storage must be settled when it returns.
  With one held, a task settles the objects once it is free; a runtime shut
  down first drops that task, and storage is put back only as the objects
  drop. After stop, let a runtime turn pass before `Arc::try_unwrap` of the
  database: the server lets go of its handle from a task. ([1084357](https://github.com/jscott3201/rusty-bacnet/commit/10843571a8057c0687f4a031f8adf78375354987))

- **Device identity (Rust API and wire, #2617):** `DeviceIdentity::new` now
  segments both ways. A device that must not (a constrained MS/TP link, a test
  pinned to the old I-Am) calls
  `.with_segmentation(Segmentation::NO_SEGMENTATION)`; a Python endpoint takes
  `segmentation=Segmentation.NO_SEGMENTATION`. An endpoint session no longer
  refuses a segmenting identity or Device. ([72d66e9](https://github.com/jscott3201/rusty-bacnet/commit/72d66e956b1178d70dd812dd5c786c4bbd822a60))

- **Endpoint ingress (Rust API, #2617):** `IngressReceivers` is `#[non_exhaustive]` with a new field.
  Code outside `bacnet-endpoint-core` that destructures it ends the pattern with `..`; it was never
  built outside the crate. ([c0f0ceb](https://github.com/jscott3201/rusty-bacnet/commit/c0f0ceb83b4a8dc64a8233209a6fb14f7805f01c))

- **Endpoint client (Rust API, #2617):** use `session.client()?`, and for
  each destination form and `data_attributes` the client's call in the
  [migration table](docs/rust-api.md#the-narrow-client-role-is-gone):
  `Station::routed`, `Station::routed_via_local_broadcast`,
  `client.with_data_attributes` (#2723). ([3129829](https://github.com/jscott3201/rusty-bacnet/commit/312982962b167e39ebd853ed10a5ea28f72b6236))

- **Endpoint client errors (Rust API, #2617):** a request the session's
  client gives up waiting for fails with an Abort `Error::Remote` whose
  reason is `TSM_TIMEOUT`, where the narrow requester returned
  `Error::Timeout`; a long request is segmented and a segmented answer
  reassembled as the identity allows (both by default), where it refused
  both. ([3129829](https://github.com/jscott3201/rusty-bacnet/commit/312982962b167e39ebd853ed10a5ea28f72b6236))

- **Endpoint full server (Rust API, #2617):** compose the session with
  `device(identity)` before `with_server`. Leave the builder's identity unset,
  or set the session's, and give a database whose Device declares the
  session's largest APDU and APDU timing, or the object model's defaults,
  which the server replaces. Set the timing on `SessionConfig`. ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- **Server config (Rust API, #2617):** a `ServerConfig` written out field by
  field adds `notification_retries: 3` (the value the server always used), or
  ends with `..ServerConfig::default()`. ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- **Python server segmentation (wire, #2617):** `BACnetServer()` now declares and does
  SEGMENTED_BOTH. Pass `segmentation_supported=Segmentation.NO_SEGMENTATION` to keep every request
  and answer to one APDU. With the default, `apdu_segment_timeout_ms=0` now raises ValueError. ([3cde277](https://github.com/jscott3201/rusty-bacnet/commit/3cde277e4bf687443497cb3b8f928a03802d9798))

- **Device-write authorizer (Rust API, #2617):** where you built a
  `DeviceWriteAuthorizer`, decide the same writes in a `ServerPolicy`
  (`FnPolicy::new().mutation(..)`, which sees the same
  `MutationAuthorizationContext`) on the server builder you give the session's
  `with_server`; it is asked about every covered mutation of every object
  ([table](docs/rust-api.md#the-narrow-server-role-is-gone)). ([1864cd6](https://github.com/jscott3201/rusty-bacnet/commit/1864cd6be4b31ce3cb52714c7050202704f7957a))

- **Endpoint timing (Rust and Python, #2617):** `SessionConfig::default()`
  now has `apdu_timeout_ms: 6000, apdu_retries: 3` (was 1000 and 0);
  `BipEndpoint` and `MstpEndpoint` default to `apdu_retries=3` (was 0, the
  timeout stays 6000), and `ScEndpoint` takes the session's. Set the old
  values where a call must fail fast; a seated server and the Device take
  them too. ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- **Endpoint client timing (Rust and Python, #2617):** the session's
  timing also sets how long the next request through the same router to the
  same network waits after a routed request that lost a frame: the timeout
  times (retries + 1), up to 24 s at the new defaults where it was 1 s at the
  old Rust ones. The segment timeout is the identity's. ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- **Transport abort (Rust API, #2617):** `fn abort(&mut self)` becomes
  `fn abort(&self)`: do at once, without waiting or a goodbye, what the
  stop does, fail every later send with `port::stopped()`, and leave the
  aborted tasks for a later stop to join. ([3129829](https://github.com/jscott3201/rusty-bacnet/commit/312982962b167e39ebd853ed10a5ea28f72b6236))

- **Transport stop (Rust API, #2617):** a `TransportPort` implementation changes `fn stop(&mut self)` to `fn stop(&self)`: keep what the stop takes behind a lock only start and stop use, and fail every later send (`bacnet_transport::port::stopped()` gives the error). Callers that held a transport or layer mutably only to stop it can drop the `mut`. Stop an `EndpointSession` once, with its `client()` alive or not: the "drop it, then stop again" error is gone. ([3054b8e](https://github.com/jscott3201/rusty-bacnet/commit/3054b8e4fd92d729ed4abdb6feac138b169531f4))

- **Tagged values (Python API, #2618):** a read with a context tag may be
  `"tagged"` or, holding something `PropertyValue` can't or over 10,000
  elements, still `"application_data"`: accept both, read octets from
  `.octets`, and compare by `.octets`, since a value written as
  `application_data` reads back `tagged` and unequal. A failed typed read
  is `tagged`. CLI JSON scripts read `decoded.fields.data.raw`. ([6bb6b50](https://github.com/jscott3201/rusty-bacnet/commit/6bb6b5069573a1fe5074cf0255d1739856fea1c6))

- **Endpoint full queues (Rust API, #2635):** drop matches on
  `ClassifierExit::PolicyRouteFull`, `PolicyReason::RouteFull` and
  `SessionExit::Ingress` (never produced): a full queue no longer ends the
  session or reaches policy; read its drops from `policy_counters()` or
  `EndpointIngress::full_drop_counters()`. Build a `PolicyCountersSnapshot`
  with `Default` instead of a literal. Set `queue_capacity` to 16 to keep
  the old size. ([d10ae5e](https://github.com/jscott3201/rusty-bacnet/commit/d10ae5e6b46a9b78a6294afafe3343b6d99a5e3a))

- **Endpoint bursts and older peers (#2635):** a request or answer a full
  endpoint queue drops costs its requester one APDU timeout, in full for a
  peer with a long timeout or no retries. Where bursts are expected, raise
  `queue_capacity`, and keep `apdu_retries` above 0. ([d10ae5e](https://github.com/jscott3201/rusty-bacnet/commit/d10ae5e6b46a9b78a6294afafe3343b6d99a5e3a))

- **COV notifications (Rust API, #2654):** the stream's item is a `CovEvent`:
  `let n: ReceivedCOVNotification = rx.recv().await?` becomes `if let
  CovEvent::Object(n) = rx.recv().await? { .. }`, and `CovEvent::Multiple`
  carries a `ReceivedCOVNotificationMultiple`. An ack policy reads
  `event.delivery()` and the other shared fields through methods. ([e0fa3cb](https://github.com/jscott3201/rusty-bacnet/commit/e0fa3cbcb695150987a7c56f903fc2068b50b94a))

- **COV notifications (Python API, #2654):** check `notification.kind`, or
  `isinstance`, before reading a single-object field such as
  `monitored_object_identifier` or `values`: a `CovNotificationMultiple` has
  `objects` instead. ([e0fa3cb](https://github.com/jscott3201/rusty-bacnet/commit/e0fa3cbcb695150987a7c56f903fc2068b50b94a))

- **Routed path limits (Rust API, #2667):** a `configure_routed_path_max_npdu` call with a limit under the APDU minimum plus the routed header now returns `Error::InvalidArgument` instead of failing each later request; pass at least the value the error names. ([bbc8b5c](https://github.com/jscott3201/rusty-bacnet/commit/bbc8b5c803c633aa14a2bacbbdc954615c380a38))

- **Device (Rust API, #2669):** `DeviceObject::set_object_list` and
  `DeviceObject::set_database_revision` are gone: the database keeps both for
  the local Device. Drop list-building code; read the list with
  `ObjectDatabase::object_list`, and keep a saved revision with
  `ObjectDatabase::set_database_revision` once the database is built. ([171799d](https://github.com/jscott3201/rusty-bacnet/commit/171799d3c704bad52968ff9e99ade26080b1b752))

- **Routed path limits (Rust API, #2683):** `BACnetClient::configure_routed_path_max_npdu` and `clear_routed_path_limit` no longer return futures: drop the `.await`. Python calls are unchanged. ([eb05b52](https://github.com/jscott3201/rusty-bacnet/commit/eb05b52ab0898bbb79961b413cbc2850d823aad7))

- **RouterPort (Rust API, #2684):** replace each
  `RouterPort { transport, network_number }` literal with
  `RouterPort::new(transport, network_number)`; the fields stay public. ([2f0c72c](https://github.com/jscott3201/rusty-bacnet/commit/2f0c72c3e230f65819f7e38e8761b950b8121dc3))

- **Python API (#2688).** Handle the error from endpoint `add_*` calls instead of from `start()`; earlier registrations stay in place for startup. Give Analog Input a finite value and use instances 0 through 4194302. ([d97b759](https://github.com/jscott3201/rusty-bacnet/commit/d97b759a15542efe73f2489ab9fca2e0c34c3d90))

- **Breaking (Rust API, #2689):** `BACnetClient::who_is_router_to_network(network)` only broadcasts; send to one router with `who_is_router_to_network_directed(router, network)` or collect with `discover_routers_directed(router, network, wait)`, which refuse an address that names no one station. `bacnet_ops::Client::discover_routers` takes a `RouterDiscovery` (`local()` or `directed(router)`, then `.network(n)`, `.wait(..)`, `.deadline(..)`). ([2c4a9d1](https://github.com/jscott3201/rusty-bacnet/commit/2c4a9d14ed7d96a02ba36259c4fa8cc11c338981))

- **Network Port tables (Python API, #2690):** reads of properties 414 and 415 on a Network Port give `bdt` or `fdt` in place of `tagged` or an empty `list`. Read the entries from `.value`: `{"address", "broadcast_mask"}` mappings for the BDT and `FdtEntry` mappings for the FDT. Compare wire bytes with `.octets`. ([8771c9a](https://github.com/jscott3201/rusty-bacnet/commit/8771c9a26b174642a1996d4b210acbfe23cb994a))

- **B/IP on loopback (Python API, CLI, Rust API, #2691):** With `interface` 127.0.0.1 and the default broadcast address, a local Who-Is (`bacnet -i 127.0.0.1 discover`, `who_is(scope="local")`) used to reach LAN devices by accident and now fails. Pass the loopback subnet's broadcast address: `broadcast_address="127.255.255.255"` in Python, `-b 127.255.255.255` in the CLI, or the `broadcast_address` argument of `BipTransport::new`. See [macOS and Windows](docs/python-api.md#loopback-interfaces-and-broadcasts). ([79166e1](https://github.com/jscott3201/rusty-bacnet/commit/79166e1d35a01dba0595680dacb1d42602e076de))

- **SC reconnect delay (Rust, Python, TUI/CLI profiles, #2708):** lower an
  `ScReconnectConfig.max_delay_ms`, `ScReconnect(max_delay_ms=...)` or profile
  `reconnect_max_delay_ms` above 600,000 to 600,000 or less (the default is
  600,000); a larger value is now refused when the client, endpoint or
  profile is checked. ([fec92d7](https://github.com/jscott3201/rusty-bacnet/commit/fec92d78fb7d8f59c96b37e931a87b3491d7daf6))

- **A station at a broadcast form (Rust and Python, #2709, #2738):** mark it
  one station: `Station::routed(router, network, &[0xFF]).one_station()`, or
  `RoutedTarget(network, b"\xff", router=..., one_station=True)`. ([9075ee3](https://github.com/jscott3201/rusty-bacnet/commit/9075ee31e1323d9d8c2e5524a54170180590e248))

- **Network Port addresses (Python API, #2710):** reads of properties 418 and 407 on a Network Port give `host_n_port` in place of `tagged`. Read the address from `.value` (`"ip:port"`, `"[v6]:port"`, `"name:port"` or `None`) and the wire bytes from `.octets`. ([eaafade](https://github.com/jscott3201/rusty-bacnet/commit/eaafadee389fa0e3665d7c8db321ab3c555e2c0a))

- **Multi-state state count (Rust and Python API, #2711).** Give the multi-state constructors, `set_number_of_states` and the Python `add_multistate_*` builders 1 to `MAX_NUMBER_OF_STATES` (1024) states; more is `Error::Range`, `BacnetError` in Python. ([eaafade](https://github.com/jscott3201/rusty-bacnet/commit/eaafadee389fa0e3665d7c8db321ab3c555e2c0a))

- **Router table queries (Rust API, #2715):** a `control_authorizer` is now
  called for an Initialize-Routing-Table query from another network, whose
  new `ControlAuthContext::class` is `ControlClass::InitQuery`: return `true`
  for those to keep answering them. `ControlPolicy::Hardened` with no
  authorizer leaves them unanswered. Add `class` where `ControlAuthContext`
  is built, and `init_query` where `ControlDecisionCounters` is built or
  destructured. ([8a513c1](https://github.com/jscott3201/rusty-bacnet/commit/8a513c1ecd060e0612da3ff2c4e4063dd6c23e47))

- **Router table updates (wire, #2717):** to keep taking routing-table
  updates that reach the router through another router, start it with
  `RouterOptions::new().remote_table_updates()`, or set
  `Options::remote_table_updates` on a `bacnet-router-core` router; a control
  authorizer then sees them with `source_net` set. The Python `BACnetRouter`
  has no such option and refuses them. ([8a513c1](https://github.com/jscott3201/rusty-bacnet/commit/8a513c1ecd060e0612da3ff2c4e4063dd6c23e47))

- **Acknowledgement kinds (Rust and Python, #2721):** a request answered
  with the wrong kind of acknowledgement for its service is now an error,
  `Error::UnexpectedAck { service, complex }` (Python: `BacnetError`), and
  whether the device carried it out is unknown: treat it as a write of
  unknown outcome, not as a success. For a device that acknowledges writes
  with a Complex-ACK, set `accept_complex_ack_for_simple_services`. A
  service the standard doesn't define still takes either kind. ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- **Network rejects (Rust and Python, #2724):** code that waited for a
  timeout to learn that a routed request's router has no route to the
  network catches `Error::NetworkRejected` (Rust; `bacnet_ops` sorts it as
  `OpsError::Unreachable`, not a timeout) or `BacnetNetworkRejectError`
  (Python, not a `BacnetTimeoutError`) instead. A busy router (reason 2)
  still ends in a timeout. ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- **Device storage (Rust API, #2730):** `ServerConfig` gains
  `device_storage_path` (`None` for none); exhaustive struct literals set it.
  A start refuses one left set, since only the builders build the Device it
  is for. ([0c1095e](https://github.com/jscott3201/rusty-bacnet/commit/0c1095eca2bbb5e8966ef620b51619eb3f2c1248))

- **Recipients at a remote broadcast form (wire, #2732):** a confirmed
  recipient, Device binding or Audit Log parent whose MAC on another network
  is a broadcast or group form gets nothing now; name the station's own MAC,
  or send unconfirmed. A device that is one station at such an address, such
  as ARCNET's 255, takes a routed Device binding marked one station (#2738). ([f74b280](https://github.com/jscott3201/rusty-bacnet/commit/f74b28014639d6ba436590801fe877aff6b1ef31))

- **Routed targets (Rust API, #2738):** a pattern on `Target::RoutedMac { dnet, mac }` adds `one_station` or `..`. Send to a `DeviceAddress` through `Station::from(address)`, not `BACnetAddress`, which drops the mark. ([5034051](https://github.com/jscott3201/rusty-bacnet/commit/5034051822f2227bab3ea4757586018573fb01b2))

- **Python API (#2711, #2748).** Register each object once: every
  `BACnetServer` `add_*` builder raises at the call, `ValueError` for a
  repeated identifier (which used to replace the earlier object) or a
  duplicate name (which `start()` raised), `BacnetError` for instance 4194303
  and `BacnetProtocolError` for a non-finite Analog Input value. There is no
  removal call before start: build the server again to change one. ([3100b05](https://github.com/jscott3201/rusty-bacnet/commit/3100b057a0f5d0aed8e47ef27f0548fd7749cff2))

- **Server builders (Rust API, #2752).** Every server `build()` and `BACnetServer::start`, `start_with_clock` and `start_clockless` return `Result<_, StartError>`. `?` into `bacnet_types::error::Error` still works; a caller whose own error type converts only from `Error` adds `.map_err(Error::from)` (or its own `From<StartError>`). Match on `error()`, or take `into_parts()` for the error and the database to build again. ([63d6e51](https://github.com/jscott3201/rusty-bacnet/commit/63d6e51fddf5e83e00c58a2f3fe669bb5c817776))

- **Endpoint policy counters (Rust API, #2759):**
  `EndpointSession::policy_counters()` is synchronous; drop the `.await`
  after it. ([ac17eae](https://github.com/jscott3201/rusty-bacnet/commit/ac17eaeccac9a6118dcc51b6320dc34fbe3cc6d3))

- **Endpoint builders and start (Rust API, #2766).** `build_session`,
  `build_loopback_session`, `build_hub_session` and `EndpointSession::start`
  return `Result<_, StartError>` (`bacnet_endpoint::StartError`), as the newer
  builders do. `?` into `bacnet_types::error::Error` still works; elsewhere
  add `.map_err(Error::from)`, match on `error()`, or take `into_parts()` for
  the error and the database. ([68c642b](https://github.com/jscott3201/rusty-bacnet/commit/68c642b6bcbe84816bda100f071a07c5c6b3771c))

- **--format (CLI, #2778):** a value other than `table` or `json` used to
  print the default, a table at a terminal and JSON through a pipe; give
  `table` or `json`, or leave the flag out for that default. Drop `--format`
  and `--json` from `tui` and `mcp` command lines. The refusal exits 2 before
  the write guard, so a write with such a format that exited 4 without
  `--allow-write` exits 2. ([8d95df9](https://github.com/jscott3201/rusty-bacnet/commit/8d95df9845b1d8600278ab33da806b4a0529866f))

- **subscribe sender (CLI, #2783):** `source_mac` holds the sender's address
  as its link writes it, the form a target takes: `192.168.1.10:47808` on
  BACnet/IP, `bip6:0x0004D2` on BACnet/IPv6, `mstp:5` on MS/TP, and hex
  octets (`02:00:00:00:00:01`) only on BACnet/SC. A script that split it into
  hex octets reads it as that address instead. ([07f5039](https://github.com/jscott3201/rusty-bacnet/commit/07f50394df4c55ddd2259cca17a420836deff5b6))

- **First contact by instance (Rust, CLI, MCP, #2824):** `device(n)` sends one
  Who-Is and asks each claim, and may fail as `OpsError::NotConfirmed`,
  `Ambiguous` or `TableFull`; match `NotConfirmed { answer, placing, .. }`.
  The desk's `Caller` gains `claim_refusal` and `unsent_text`. MCP refuses as
  `unconfirmed-device`. ([ab2847c](https://github.com/jscott3201/rusty-bacnet/commit/ab2847c343cc2e90bcc80b1586c7ff5f510e6e3d))

- **Server device bindings (wire, #2825):** Device_Address_Binding lists only
  configured bindings and devices that answered the server, and a write from
  a device the server never asked about names its address as the source
  (Value_Source, an Audit record's source device), not a Device. ([ea8d51b](https://github.com/jscott3201/rusty-bacnet/commit/ea8d51b8ebe0cc0f6bc36912ac6c40fccfda0387))

- **Server device bindings (wire, #2825):** a first write or notification to
  a device waits for the end of the server's Who-Is, and nothing binds when
  two stations answer (`device_binding_conflicts`); notifications that waited
  are dropped and counted in `device_recipient_unbound`. A device that moved
  is followed 2 x (retries + 1) x timeout + 60 s after it announces its new
  address: 84 s at the 3 s default timeout, 108 s at 6 s, with 3 retries. ([ea8d51b](https://github.com/jscott3201/rusty-bacnet/commit/ea8d51b8ebe0cc0f6bc36912ac6c40fccfda0387))

- **Server device bindings (#2825):** configure a `DeviceBinding`
  (`add_device_binding` in Python) for a device that only announces itself,
  or whose alarm notifications must not wait for the server's Who-Is. ([ea8d51b](https://github.com/jscott3201/rusty-bacnet/commit/ea8d51b8ebe0cc0f6bc36912ac6c40fccfda0387))

- **Network number (wire, #2826):** a standalone client takes a new number
  when every answer in its question's window (the APDU timeout or 10 s,
  whichever is longer, plus 2 s) names it and a router check, one APDU
  timeout, finds no router routing there: about 18 s at the defaults, and
  #2572's fold waits for it. ([87072a0](https://github.com/jscott3201/rusty-bacnet/commit/87072a0bb51ecbc2fbb0dd2e18be2390dd71e6d2))

- **Renumbered links (#2826):** after a link's number changes, nodes that
  learned the old one and don't follow the router's new announcement,
  standalone clients among them, keep answering with it until they
  restart; until then a client keeps its old number and counts the
  disagreement. Restart them; a server or endpoint with a configured
  Network Port number never answers with a stale one. ([87072a0](https://github.com/jscott3201/rusty-bacnet/commit/87072a0bb51ecbc2fbb0dd2e18be2390dd71e6d2))

- **Relayed local answers (wire, Rust API, #2831):** where a router relays a
  local device's answers back onto the same network, requests sent straight
  to that device time out unless it also answers from its own address. The
  client counts each in `off_path_answer_drops` once it knows its network's
  number; a server's own writes and notifications only log it.
  `CanonicalPeer::routed_alias` is gone; answers match by
  `CanonicalPeer::of_answer`. ([4ade571](https://github.com/jscott3201/rusty-bacnet/commit/4ade571740ab4cdbe54417cbf171db3b86c4cf7c))

- **Server and endpoint routers (wire, #2831):** a remote network's router is
  learned only when one router alone answers two of the node's
  Who-Is-Router-To-Network queries a minute apart: 60 s plus two timeouts
  after the first routed request. A replaced router is taken 60 s plus five
  timeouts after the first unanswered one (75 s at 3 s). Requests go by
  broadcast meanwhile. Answers through another router than the request's
  time out (`off_path_answer_drops`). ([8414667](https://github.com/jscott3201/rusty-bacnet/commit/8414667354cc234c7eaa7e7a3dabfc36e51fcb0e))

- **Network number (#2839):** a server or endpoint with no configured port
  number learns it 15 to 18 s after it hears a Network-Number-Is (a server
  asks only then), and not while no node answers What-Is-Network-Number:
  configure the port. The router check listens 3 s at least; an unasked
  announcement no longer raises the quality. `NetworkNumberOwner` is gone: use
  `bacnet_network::network_number::NumberOwner`. ([918d8cd](https://github.com/jscott3201/rusty-bacnet/commit/918d8cd36081c6ca350d973f0a69955b8711c474))

- **Adapter hook (Rust API, #2846):** `with_object_adapter(..)?` no longer
  compiles, since `AdapterRefused` may hold the object taken out. Check
  first in the callback with `database::check_claim(claim, &wrapper)`. On a
  refusal, unwrap the original and `add` it, or write
  `.map_err(|refused| db.retire_refused(refused).0)?`. Don't drop the
  object: it still holds what it commanded. ([a7ac62e](https://github.com/jscott3201/rusty-bacnet/commit/a7ac62e9604ba613abc948a3e5951df6514e359b))

- **Claimed revision (Rust API, wire, #2846):** a device with Color objects, a
  lighting trim or a colour link builds its identity
  `.with_protocol_revision(ProtocolRevision::R24)`; a database built by hand
  is made with `ObjectDatabase::with_protocol_revision(..)` of the same. At 22
  Protocol_Object_Types_Supported is 63 bits. `PROTOCOL_REVISION` is
  `ProtocolRevision::DEFAULT`. **Python API:** pass `protocol_revision=24` to
  `BACnetServer`. ([a7ac62e](https://github.com/jscott3201/rusty-bacnet/commit/a7ac62e9604ba613abc948a3e5951df6514e359b))

- **Router core link source (Rust API, #2851):** match
  `bacnet_router_core::router::Discard::LinkSourceLength { length }` where you
  matched `SourceTooLong`. It now also comes with `length` 0, for a frame from
  an empty link source, which the router and node used to admit. ([959df6d](https://github.com/jscott3201/rusty-bacnet/commit/959df6d619db0b0079c46eb734f5c2d7a24981f7))

- **BACnet/SC hub name check (Rust API, #2855):** `ScInspectedCertificate` is
  now `#[non_exhaustive]`: read its fields, including the new `spki_sha256`,
  from what inspection returns; only `bacnet-transport` builds one. Nothing
  else changes: the hub name check stays on by default, and no key pin is set. ([7687266](https://github.com/jscott3201/rusty-bacnet/commit/7687266760449726093d3c94bdc70b387e43e027))

- **BACnet/SC session report (Rust API, #2871):** replace
  `ScTlsPeerInfo::protocol_version()` and `cipher_suite()` with
  `session().version()` and `session().cipher_suite()`; their `name()` gives
  the IANA name (`TLS_AES_256_GCM_SHA384`, where the old string was
  `TLS13_AES_256_GCM_SHA384`). `Pics` and `PicsConfig` literals add fields;
  add `?` to `server.generate_pics(..).await`. ([8c6188d](https://github.com/jscott3201/rusty-bacnet/commit/8c6188de9b6961051e11666ec09cbb82bd97b9ed))

- **TUI (#2871, #2890):** the SC screen's "Hub certificates" view is now "Hub
  connection", its footer tab `connection`, and the credentials view names a
  key as the transport does (`ECDSA P-256`, not the CLI's earlier wording). A
  signature algorithm with no name now reads `OID 1.2.3` where the hub view
  showed the bare dotted identifier. Scripts that match the screen text follow
  the new strings; keys and layout are unchanged. ([d20fe02](https://github.com/jscott3201/rusty-bacnet/commit/d20fe0229b22f1eeaf5ce856bb2920072e4a0753))

- **BACnet/SC peer chain limit (Rust and Python API, #2891):**
  `ScHubOutcomeCounts` is `#[non_exhaustive]`: outside `bacnet-transport`,
  read its fields or match it with `..`, not a struct literal. A peer chain
  of more than 4 certificates is now refused; raise the limit with
  `with_peer_chain_limit` where a site needs a longer one. A refused dial's
  `ScUntrustedPeerInfo` (Python `sc_untrusted_peer`) keeps at most limit + 1
  of the certificates; the error still names the true count. ([9f8eb76](https://github.com/jscott3201/rusty-bacnet/commit/9f8eb761fae31d37bec81318c43352d3906c9369))

- **APDU timeout and retries (Rust API, #2896):** set them on the client's
  `ClientConfig` or builder, not on a `TsmConfig`, which is private from
  #2924; `BACnetClient::apdu_timeout` and `apdu_retries` read them. ([377f8b7](https://github.com/jscott3201/rusty-bacnet/commit/377f8b776cfb0ad420301844f7b564d339c06160))

- **BACnet/SC hub broadcast sender budget (wire, #2900):** the budget of 1,024
  then 128 a second now belongs to a client certificate, shared by all its
  connections. For a heavy broadcaster with several connections per
  certificate, raise `ScHubBroadcastRatePolicy`'s `sender_burst` and
  `sender_per_second` (Python `broadcast_sender_burst`,
  `broadcast_sender_per_second`) and watch `sender_exhausted` in
  `ScHub::broadcast_drop_counts()` (Python `broadcast_sender_exhausted` in
  `await ScHub.status()`). ([277c3d2](https://github.com/jscott3201/rusty-bacnet/commit/277c3d261d520244b99bd3aecc0f19ce9b1a1292))

- **Request admission (Rust API, #2913):** `RequestAdmissionPolicy` and
  `RequestAdmissionCounters` stay exhaustive, so a struct literal of either
  needs the new fields; `..RequestAdmissionPolicy::default()` keeps the
  default share of 8. ([9decefe](https://github.com/jscott3201/rusty-bacnet/commit/9decefe00089eea525038538fd6c87b842bb0cd9))

- **BACnet/SC hub admission limits (Rust API, #2914):** give
  `ScHubAdmissionLimits` literals `max_handshakes_per_source` (or
  `..Default::default()`) and `ScHubAdmissionLimits::new` a third argument;
  `DEFAULT_MAX_HANDSHAKES_PER_SOURCE` is 8 and applies once half of
  `max_handshakes` are pending. A direct listener caps 4 per source always
  (`DirectAcceptConfig::with_max_handshakes_per_source`). Raise either where
  many nodes behind one NAT address or in one off-link IPv6 /64 reconnect at
  once. ([dc3ada5](https://github.com/jscott3201/rusty-bacnet/commit/dc3ada504661e4076e7e30deea981a1fce08ecc9))

- **Password throttle (#2915):** a tool or test that sends more than five wrong
  DCC or ReinitializeDevice passwords from one source now sees the right one
  refused too; give such a server a roomier `PasswordThrottle` (Python
  `password_throttle={"per_source": (capacity, refill_interval_ms)}`).
  Exhaustive `ServerConfig` and `DccOutcomeCounters` literals need the new
  fields. ([34c177c](https://github.com/jscott3201/rusty-bacnet/commit/34c177cb5b1c984fb63be700e4862eaf065f33b5))

- **ReadPropertyMultiple values (Rust API, #2918):**
  `ReadResultElement::property_value` is `Option<Bytes>`: build one with
  `Bytes::from(vec)` or `Bytes::from_static`, and call `.to_vec()` where a
  `Vec<u8>` is needed. `ReadPropertyMultipleACK::decode` takes `&Bytes`;
  wrap borrowed octets with `Bytes::copy_from_slice`. ([7a452c5](https://github.com/jscott3201/rusty-bacnet/commit/7a452c5e649c12c45fc43c82048f3d35d3568952))

- **Event summaries (#2920):** a custom `BACnetObject` needs no change; the
  default `event_standing` keeps it read on every request. Override it only if
  the answer follows the object's Event_State and Acked_Transitions after every
  mutable borrow: a wrong `Quiet` or `Silent` hides its alarms. Clients must not
  rely on GetAlarmSummary or GetEnrollmentSummary entry order other than by
  object identifier. ([7722650](https://github.com/jscott3201/rusty-bacnet/commit/7722650711340e9785f7099489aee626f23b19ec))

- **Client TSM (Rust API, #2924):** code that built a `Tsm` itself, or took
  invoke IDs from one, sends its requests through `BACnetClient`'s own
  request methods. They lease each invoke ID from the node's coordinator, as
  they did in 0.15.0, so a running client's behaviour does not change. ([1c9458a](https://github.com/jscott3201/rusty-bacnet/commit/1c9458a0d24375025891e53c7f8b96bbba1ae5ec))

- **COV type names (Rust API, #2924):** rename each `COV` prefix to `Cov`,
  for example `COVNotificationRequest` to `CovNotificationRequest` and
  `COVReference` to `CovReference`; nothing else about the types changed.
  The Python names were already `Cov*`. ([1c9458a](https://github.com/jscott3201/rusty-bacnet/commit/1c9458a0d24375025891e53c7f8b96bbba1ae5ec))

- **Test hooks (Rust API, #2924):** a test that calls
  `ReinitializeContext::run_after_reply_for_test` turns on `bacnet-server`'s
  `test-support` feature in its dev-dependencies. ([1c9458a](https://github.com/jscott3201/rusty-bacnet/commit/1c9458a0d24375025891e53c7f8b96bbba1ae5ec))

- **Server handlers (Rust API, #2924):** send these requests to a running
  `BACnetServer`, which applies its budgets. A test or benchmark that ran a
  handler on an `ObjectDatabase` turns on `bacnet-server`'s `test-support`
  and calls the hidden `handle_*_configured` form of the file, ReadRange,
  GetAlarmSummary or GetEnrollmentSummary handler with a budget. Those are
  test seams: `test-support` is not a stable API and may change in any
  release. ([1c9458a](https://github.com/jscott3201/rusty-bacnet/commit/1c9458a0d24375025891e53c7f8b96bbba1ae5ec))

- **Direct BACnet/SC peer limits (#2936):** direct peers that present one
  certificate now share one per-peer share of the server's request and
  segmented-response limits, whatever their VMACs. Give each node its own
  certificate, or raise `max_confirmed_in_flight_per_peer`,
  `max_unconfirmed_in_flight_per_peer` and `max_segmented_responses_per_peer`
  to cover the group. ([470f62c](https://github.com/jscott3201/rusty-bacnet/commit/470f62cc43ff0b88da853cb84bf2fb6df959a3e7))

- **Policy before password (wire, #2938):** a wrong or missing DCC password
  from a host that DenyAll or the source restriction refuses, and any
  ReinitializeDevice password sent to a server with no `on_reinitialize`
  handler or for an undefined state, now gets SERVICES/SERVICE_REQUEST_DENIED
  rather than SECURITY/PASSWORD_FAILURE. An undefined DCC mode is refused as
  malformed whatever the password. Update tools or tests expecting the old
  answers. ([34c177c](https://github.com/jscott3201/rusty-bacnet/commit/34c177cb5b1c984fb63be700e4862eaf065f33b5))

- **Raw rows (Rust API, #2944):** a `RawRow` value is `Bytes`, not `Vec<u8>`,
  and so are those of `Snapshot::rows` and `Sample::values`: call `.to_vec()`
  where a `Vec<u8>` is needed, and build one with `Bytes::from(vec)`. Only a
  ReadPropertyMultiple value is a slice of the whole answer it came in: copy
  it out with `Bytes::copy_from_slice` before keeping it long. ([6483d39](https://github.com/jscott3201/rusty-bacnet/commit/6483d39629397c5284ca872498b0337b40b6f84d))

- **SC reconnect (Rust, Python, TUI/CLI profiles):** Wrap
  `ScReconnectConfig.max_retries` in `Some(..)`. A count of 0 (Python
  `max_retries=0`, profile `reconnect_max_retries = 0`) now means no
  recovery, where it allowed one failover dial: use 1 to keep that turn. A
  raw `ScTransport` with no connector sends one Connect-Request on a lost
  socket and closes it when that fails, a duplicate-VMAC NAK included, so
  add a connector to keep recovering. ([5db8ea9](https://github.com/jscott3201/rusty-bacnet/commit/5db8ea9f095f7de880650e3665f9a855957e9d37))

### Security

- The inventory's CSV writes a name, description or state text that a spreadsheet would run as a
  formula (it starts with `=`, `+`, `-`, `@`, a tab or a carriage return) behind an apostrophe;
  `CsvOptions::with_exact` and `bacnet inventory --csv-exact` turn the guard off (#2560). ([9fc4489](https://github.com/jscott3201/rusty-bacnet/commit/9fc4489512b5f1cb81601630de07e445a833fcc0))

- Since 0.15.0 the decode tree of a DeviceCommunicationControl or
  ReinitializeDevice request its decoder refused could show numbers read
  from the password's octets: opening-tag labels' tag numbers and
  trailing-octet counts, after a password that claims too few (#2618). ([e91cc68](https://github.com/jscott3201/rusty-bacnet/commit/e91cc6862d3c00d04a9501a48d42e4e7339df22f))

- The frame decode tree (TUI capture, MCP `bacnet_decode`) shows all the
  parameters of a DeviceCommunicationControl or ReinitializeDevice request
  its decoder refuses, or of its first segment, as one hidden leaf with a
  fixed reason: the password shows only in whether the decoder takes it
  (#2618). ([e91cc68](https://github.com/jscott3201/rusty-bacnet/commit/e91cc6862d3c00d04a9501a48d42e4e7339df22f))

- BACnet/SC key loading clears the key file's text and every decoded key on drop, error paths and FIFO reads included, as does the Python PEM inspection for its bytearray copies; the TLS configs keep no copy of the key's PEM or DER (#2621). The PEM decoder's own buffers are not cleared. ([d8a1cda](https://github.com/jscott3201/rusty-bacnet/commit/d8a1cda74b26bed448a18ab344d176da5e687b55))

- The client ignores a Reject-Message-To-Network that comes as a broadcast
  (a global one or one on its link), so one station can't end every
  client's requests to a network through a router at once; too-long
  rejects were open to this before too (#2724). ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- A write through a following handle never moves it: it goes only where the
  handle holds the device, else nowhere. A read moves it only after its old
  address, asked, isn't the device (one missed question counts) and the new
  one names it (#2795, #2823, #2824). ([ccc0851](https://github.com/jscott3201/rusty-bacnet/commit/ccc0851d5372c98ae55a2f18bbae47c6c4087e5f))

- **Wire:** An I-Am the client didn't ask for no longer changes the router
  for an already known routed device; it starts the client's own paced
  check, which moves the device only if two checks a minute apart find the
  old router silent and the same other router alone answering (#2823). ([c548c40](https://github.com/jscott3201/rusty-bacnet/commit/c548c4095f774e2ef8b3aacbbab8aaafa5c0a4db))

- A device named by its instance is reached only where it answered the
  client's own question, after one Who-Is unless a row registered by hand
  claims it; MCP sends none and asks only claims its policy allows. A
  station answering for a device absent, or slower than the wait, still is
  (#2824). ([ab2847c](https://github.com/jscott3201/rusty-bacnet/commit/ab2847c343cc2e90bcc80b1586c7ff5f510e6e3d))

- **Breaking (wire):** an I-Am the server did not ask for no longer binds or
  moves a device. Only an answer to its own Who-Is binds, and a move needs
  two failed reads of the old address a minute apart, the new address alone
  answering the second check's broadcast (#2825). ([ea8d51b](https://github.com/jscott3201/rusty-bacnet/commit/ea8d51b8ebe0cc0f6bc36912ac6c40fccfda0387))

- A station that alone answers the server's Who-Is or identity read for an
  absent, silent or slow device is still bound or kept, and a forged I-Am
  naming a bound address calls off a legitimate move (#2825). ([ea8d51b](https://github.com/jscott3201/rusty-bacnet/commit/ea8d51b8ebe0cc0f6bc36912ac6c40fccfda0387))

- The server's device bindings still take some sources as a frame states
  them: a forwarded B/IP frame's origin, a B/IPv6 virtual address, an
  answer relayed by a routed binding's router, and an address relayed with
  this network's own number (#2825, #2837). ([ea8d51b](https://github.com/jscott3201/rusty-bacnet/commit/ea8d51b8ebe0cc0f6bc36912ac6c40fccfda0387))

- **Breaking (wire):** A Network-Number-Is the client didn't ask for no
  longer sets its network's number, which let one station make routed
  devices local; the client asks, and takes a number only when every
  answer names it and no router on its link routes there (#2826). ([87072a0](https://github.com/jscott3201/rusty-bacnet/commit/87072a0bb51ecbc2fbb0dd2e18be2390dd71e6d2))

- A B/IP or B/IPv6 node no longer takes an answer or confirmed request from
  inside a Forwarded-NPDU, so another station cannot complete a request by
  sending the answer in a forward; counted in `forwarded_not_broadcast`.
  Broadcasts in forwards and B/IPv6 virtual addresses stay unchecked (#2829). ([4ade571](https://github.com/jscott3201/rusty-bacnet/commit/4ade571740ab4cdbe54417cbf171db3b86c4cf7c))

- **Breaking (wire), Breaking (Rust API):** an answer relayed with this
  network's own number as SNET no longer completes a request the client,
  endpoint or server sent straight to the device it names; the client counts
  it in `off_path_answer_drops` (#2831). ([4ade571](https://github.com/jscott3201/rusty-bacnet/commit/4ade571740ab4cdbe54417cbf171db3b86c4cf7c))

- Another station can no longer complete a client request to a routed device
  by sending the answer itself; such answers count in `off_path_answer_drops`.
  Not covered: relays through that router, local-broadcast requests, router
  applications and B/IPv6 (#2831). ([4ade571](https://github.com/jscott3201/rusty-bacnet/commit/4ade571740ab4cdbe54417cbf171db3b86c4cf7c))

- **Breaking (wire):** a request the server or an endpoint sends through a
  router completes only from it, and routers are learned or replaced only
  through the node's own router queries. Not covered: broadcast attempts,
  #2825, a lone answerer of two queries, #2837 (#2831). ([8414667](https://github.com/jscott3201/rusty-bacnet/commit/8414667354cc234c7eaa7e7a3dabfc36e51fcb0e))

- **Breaking (wire):** A Network-Number-Is that a server or an endpoint
  didn't ask for no longer sets its network's number, which let one station
  turn routed devices and recipients into local ones. They ask, and learn
  by the standalone client's rule (#2826), through one owner (#2839). ([918d8cd](https://github.com/jscott3201/rusty-bacnet/commit/918d8cd36081c6ca350d973f0a69955b8711c474))

- Turning the BACnet/SC hub name check off was reviewed for rustls 0.23.47
  and rustls-webpki 0.103.17: rustls checks the name after the chain and
  maps only webpki's name error to its name-mismatch verdicts, so
  accepting those skips no other check. Later releases were not reviewed
  (#2855). ([7687266](https://github.com/jscott3201/rusty-bacnet/commit/7687266760449726093d3c94bdc70b387e43e027))

- A BACnet/SC node can turn its hub name check off (it stays on by
  default) and pin the hub's key: off accepts a hub certificate from a
  trusted CA whatever host it names and warns on each connection, and pins
  are checked on top of every other check (#2855). ([7687266](https://github.com/jscott3201/rusty-bacnet/commit/7687266760449726093d3c94bdc70b387e43e027))

- On x86-64 CPUs with AVX2 but no BMI2 (some virtual machines), a BACnet/SC
  hub, listener or node died with an illegal instruction when a peer chose the
  X25519MLKEM768 key exchange, before any certificate check. aws-lc-rs 1.19
  fixes it, FIPS builds aside: run `cargo update` (#2871). ([80ac7cf](https://github.com/jscott3201/rusty-bacnet/commit/80ac7cfec23c74f00447b160ddec61ed4ed6209d))

- BACnet/SC sessions use a hybrid post-quantum key exchange by default, which
  protects recorded traffic against later decryption. Certificates and
  signatures are classical by default; ML-DSA signatures are opt-in (#2872). A
  policy is never lowered automatically (#2871). ([ffe47a1](https://github.com/jscott3201/rusty-bacnet/commit/ffe47a1e1c2319d0f138291410804bb272108efa))

- **Breaking (wire):** BACnet/SC hubs, nodes and direct listeners refuse a peer
  whose TLS chain holds more than 4 certificates, before checking any of them;
  `with_peer_chain_limit` on either TLS configuration sets 1 to 16, and a hub
  counts each refusal (#2891). ([9f8eb76](https://github.com/jscott3201/rusty-bacnet/commit/9f8eb761fae31d37bec81318c43352d3906c9369))

- The server caps the segmented responses under way to one peer (8 by
  default), so a peer that never acknowledges a segment can't hold every
  segmented sender and have others' replies aborted (#2913). As with the
  other per-peer quotas, spoofed identities can still fill the total of 128. ([9decefe](https://github.com/jscott3201/rusty-bacnet/commit/9decefe00089eea525038538fd6c87b842bb0cd9))

- A BACnet/SC hub and the direct-connection listener cap the connections from
  one source address still connecting (TLS, upgrade, Connect-Request), so one
  host without a certificate can no longer hold every slot: a hub 8 once half
  its handshake slots are held, direct accept 4 always (#2914). ([dc3ada5](https://github.com/jscott3201/rusty-bacnet/commit/dc3ada504661e4076e7e30deea981a1fce08ecc9))

- The server compares DeviceCommunicationControl and ReinitializeDevice
  passwords with the `subtle` crate, over fixed-size buffers, so a
  requester can no longer time the configured password's length (#2915). ([34c177c](https://github.com/jscott3201/rusty-bacnet/commit/34c177cb5b1c984fb63be700e4862eaf065f33b5))

- **Wire:** wrong DeviceCommunicationControl and ReinitializeDevice passwords
  are throttled per source and server-wide: a source out of guesses gets the
  wrong-password error even for the right one until a guess returns. Default:
  5 per source, then one a minute; 50 per server, then one per 6 s (#2915). ([34c177c](https://github.com/jscott3201/rusty-bacnet/commit/34c177cb5b1c984fb63be700e4862eaf065f33b5))

- The server's per-peer request and segmented-response limits count a direct
  BACnet/SC peer by its verified certificate, not its VMAC: taking over or
  changing a VMAC no longer moves or renews a share. A peer that names
  routed sources is still counted by those claims (#2936). ([470f62c](https://github.com/jscott3201/rusty-bacnet/commit/470f62cc43ff0b88da853cb84bf2fb6df959a3e7))

- **Breaking (wire):** a DeviceCommunicationControl request that DenyAll or
  the source restriction refuses, and a ReinitializeDevice request with no
  handler or for an undefined state, is denied before its password is
  compared: nothing about the password leaks and no throttle token is spent
  (#2938). ([34c177c](https://github.com/jscott3201/rusty-bacnet/commit/34c177cb5b1c984fb63be700e4862eaf065f33b5))

- Require heapless 0.9.4 or later for allocation-free codecs and firmware to pick up nine memory-safety fixes. Update rustix to 1.1.6 in the workspace lockfile for its extended-attribute buffer fix. ([b0e735a](https://github.com/jscott3201/rusty-bacnet/commit/b0e735a00b9ee29b0d9c44ddf9402a8cc23c4c59))

- Accept the humantime maintenance warning for the optional Tokio Console benchmark through the December 19, 2026 review. ([b0e735a](https://github.com/jscott3201/rusty-bacnet/commit/b0e735a00b9ee29b0d9c44ddf9402a8cc23c4c59))

- The MCP server (`bacnet-mcp` and the CLI's `mcp` feature) moves to `rmcp` 3.12.1 without its chrono feature, so the unmaintained chrono crate (RUSTSEC-2026-0543) is no longer a dependency. ([2e89e82](https://github.com/jscott3201/rusty-bacnet/commit/2e89e8226f89c2ec0cc9a5f43cfe3d76b874ea4e))

### Added

- **Rust and Python API:** `EndpointSession::report_device_reset_local()`
  records a reset the application makes itself through the session's
  source Audit Reporter, as `BACnetServer`'s does; in Python, the
  endpoint's server records it so, through `await endpoint.server()`
  (#1837, #2617). ([2c53090](https://github.com/jscott3201/rusty-bacnet/commit/2c53090dcf11b70054d7be9ef243d195f9f9dd25))

- **Wire:** A B/IP foreign device's FD_BBMD_Address may name its BBMD by host name, looked up at activation and alongside later registrations; a failed lookup is counted and keeps the last address, and `BipTransport::set_bbmd_resolver` replaces the system resolver (#1852). ([6250e72](https://github.com/jscott3201/rusty-bacnet/commit/6250e72492afb2e21974e5377afc8fc1a3e73780))

- The Ethernet transport has a frame tap: `EthernetTransport::frame_tap()`,
  also reached through `AnyTransport::frame_tap()`, reports every 802.3 frame
  it sends and every one it takes, XID and TEST included (#1856). ([bde9f66](https://github.com/jscott3201/rusty-bacnet/commit/bde9f66d226c7d77a8878b1d99c7e72da24499f2))

- **Python API:** the endpoint object builders take the server builders'
  `tags`, `profile_location`, `profile_name`, `present_value_access` and
  `value_source_tracking` keywords, so endpoint objects serve Tags, the
  profile rows and Value_Source (#1867). ([2c53090](https://github.com/jscott3201/rusty-bacnet/commit/2c53090dcf11b70054d7be9ef243d195f9f9dd25))

- The CLI's `--nat-global-address IP:PORT` (and `nat_global_address` in a B/IP
  profile) lets the TUI's Network screen find and mark our FDT entry when a NAT
  router translated the foreign-device registration; nothing sent changes (#1943). ([06392f0](https://github.com/jscott3201/rusty-bacnet/commit/06392f0950fb95b29759b8e22be4f5d5c7b3d39d))

- `ScEndpoint` reconnects, fails over to a second hub and reports its link
  like `BACnetClient`. In Rust, `ScEndpointBuilder::connect_hub_session`
  dials through the new `ScHubDialer`, shared with the SC client (dial logs
  now come from `bacnet_transport`); `EndpointSession::sc_link` reports it
  (#1946). ([bb7749c](https://github.com/jscott3201/rusty-bacnet/commit/bb7749cf2af5d305ca86040968d10982b5116e5d))

- A counting harness measures callgrind instructions and allocations per request for two commits, in local Docker or the manual Perf counts workflow, with fixed acceptance gates for performance changes (#1978, #1979). ([3a2bd4b](https://github.com/jscott3201/rusty-bacnet/commit/3a2bd4b73d353f43121590df376a5f0deadce7e1))

- `stress-test clients` takes `--requests` (a fixed number of requests per
  client instead of the time window) and, on B/IP, `--max-confirmed-in-flight`,
  and reports the server's peak of live confirmed handlers per step (#1979). ([bee9e15](https://github.com/jscott3201/rusty-bacnet/commit/bee9e152a30770eeebbc7c36e82f508a42a252b6))

- **Python API:** `ScHub(control_rate_limit=(burst, per_second))` sets the
  hub relay's per-certificate limit on network-layer messages, and `ScHub.status()`
  outcomes gain `control_rate_drops` (#2034). ([a46bdca](https://github.com/jscott3201/rusty-bacnet/commit/a46bdcaba3410ac35ab90727e8d492c71f3d4d77))

- `bacnet_objects::snapshot` makes the storage formats public, with `encode`
  and `decode` that need only `alloc` (logs, Audit Log slots, Timer and
  Channel configuration, Notification Class, forwarder, Tags, colour, Access
  Rights), so a flash or EEPROM backend stores the file backends' octets
  (#2047). ([6b36c77](https://github.com/jscott3201/rusty-bacnet/commit/6b36c779ea73fde3349c5f3a0a1acaed52b3f929))

- **Rust API:** A `ServerPolicy` that never blocks can return `true` from
  `decides_inline()` (or use `FnPolicy::inline()`) to be called on the
  request task, skipping the blocking-pool trip each decision otherwise
  takes; Python's `mutation_policy` stays on the pool (#2049). ([02ee332](https://github.com/jscott3201/rusty-bacnet/commit/02ee332c761ea18210dbf385895fe1082d911c53))

- `bacnet mcp serve` now asks hosts older than the 2026-07-28 revision of MCP to confirm a T1 write with the server's own elicitation request, when they declare the capability, instead of refusing it (#2158). ([91d1c2b](https://github.com/jscott3201/rusty-bacnet/commit/91d1c2b42ac5e2cdedfa413484a3b3ec2884fef0))

- `bacnet mcp serve` now notifies subscribers of `bacnet://session` and `bacnet://ledger` when it arms a session, spends a plan grant, records, settles or reverts a write, or a session or plan runs out (#2160). ([91d1c2b](https://github.com/jscott3201/rusty-bacnet/commit/91d1c2b42ac5e2cdedfa413484a3b3ec2884fef0))

- Applications can register a CreateObject constructor per object type
  (Device and Network Port excepted) with the server, making their own
  proprietary types creatable over the network or replacing a built-in
  type's defaults; the PICS reports a registered type as createable (#2173). ([931af80](https://github.com/jscott3201/rusty-bacnet/commit/931af80c99fbccd927d61385c9c9deaa05632714))

- New `bacnet-device-core` crate: a sans-IO request core over an
  `ObjectDatabase` (`no_std` with an allocator, or hosted). Its `Responder`
  lets firmware answer ReadProperty, ReadPropertyMultiple, WriteProperty,
  WritePropertyMultiple, Who-Is and Who-Has; `bacnet-server` runs on it
  (#2178). ([0fca54a](https://github.com/jscott3201/rusty-bacnet/commit/0fca54a0ec24bc2fe02955fd435b1350af183c6b))

- The TUI's agent pane (screen `8`) lists attached agents' MCP calls with their
  outcome and cost, and the writes waiting for you with their ages; disarming
  refuses waiting writes at once, `bacnet://session` reports the TUI's arming,
  and the rate meter shows the agents' share (#2185). ([64bb7eb](https://github.com/jscott3201/rusty-bacnet/commit/64bb7eb27f0b27657f4591b2c9a5dfc06efaf097))

- On Unix, `bacnet tui` lets agents attach read-only to a profile authorized for MCP (`bacnet mcp connect`), profiles authorized earlier included, unless `tui_listener = false`; the `[mcp]` limits apply only while one is attached, and its workspace is kept private (#2185). ([6955584](https://github.com/jscott3201/rusty-bacnet/commit/69555845bf2040a5726f7c5da19c37572050b2c1))

- With `mcp_writes = "elicit"`, agents attached to `bacnet tui` can write and revert: each change opens the TUI's preview dialog under an agent banner, requests queue one at a time, and only a confirmation there sends it; a decline or the 120 s timeout returns `declined` (#2185). ([46bbd5e](https://github.com/jscott3201/rusty-bacnet/commit/46bbd5ed0c988283b3e0fa38c055cf12113ddfde))

- On Windows too, agents attach read-only to a TUI through `bacnet mcp connect`, over a local named pipe only the TUI's user may open, named anew on each TUI run from secrets in the profile's workspace; each end checks the other's user first, and refusals are audited (#2201, #2219, #2237). ([af41f2b](https://github.com/jscott3201/rusty-bacnet/commit/af41f2b924ac0b3127a2fecf86a070220b8d29d0))

- **Python API:** A Timer can serve State_Change_Values,
  List_Of_Object_Property_References and Priority_For_Writing, and the server
  writes each transition's value to the referenced properties as it does a
  Command's; `add_timer` takes them as keywords (#2206). ([c89b112](https://github.com/jscott3201/rusty-bacnet/commit/c89b112d371eb2c450a400c7537b28f72a55d150))

- **Wire:** CreateObject now builds Calendar, Schedule, Notification Class,
  Trend Log, Event Enrollment and Structured View. Each starts empty, takes
  read-only settings such as Object_Name or a Trend Log's Buffer_Size (up to
  10,000) as initial values, and runs once configured, with no restart (#2208). ([94cfb83](https://github.com/jscott3201/rusty-bacnet/commit/94cfb8394d4f982887edbccf5d705846502a13e3))

- `bacnet-device-core`'s `Inbound::with_source` names a request's sender, so
  `Responder` commands a commandable Present_Value for it as the server does;
  a request with no source is still refused (#2209). ([5c9e108](https://github.com/jscott3201/rusty-bacnet/commit/5c9e108e67b2598ca8310d908f15a06afd7f6c78))

- `bacnet-device-core` has a `structured-writes` feature, which `std` turns
  on; a no_std build with `alloc` alone refuses writes of a few structured
  datatypes it decodes itself, which drops about 20 KB of flash from the
  objects image (#2210). ([b0f359c](https://github.com/jscott3201/rusty-bacnet/commit/b0f359c4d4636c08c07165b1378e2fc967c40f96))

- **Breaking (Rust API):** `bacnet-objects` has `event-reporting` and `durable-writes` features, which `std` turns on; a no_std build with `alloc` alone now has both off, which drops about 4.4 to 6 KB of flash from the objects image (#2215). ([c4ceb81](https://github.com/jscott3201/rusty-bacnet/commit/c4ceb815e20ccb7fd98452fccb59c36ff41918d8))

- Timers and Channels built `with_persistence` keep the configuration a peer
  writes (a Timer's Default_Timeout too) across a restart, refusing a write
  they can't save; a saved part wins over its setter until
  `clear_written_config`, and one outside a since-narrowed range is dropped
  (#2243, #2312). ([be28d3d](https://github.com/jscott3201/rusty-bacnet/commit/be28d3d1280e3bb1a98092483ad4531a128c2c8e))

- **Python API:** `BACnetServer.set_program_state_local` (Rust: the same
  method, and the `ProgramState` local input) is how the application reports a
  Program's Program_State now that writes to it are refused (#2258). ([3568913](https://github.com/jscott3201/rusty-bacnet/commit/35689136b92c95bf63788057bacdd885e4984527))

- An application can feed a registered Accumulator its input pulses with `BACnetServer::add_pulses_local`, a new `LocalInputValue::Pulses`: they step Present_Value through Prescale, and the server turns each Limit_Monitoring_Interval's count into Pulse_Rate (#2259). ([e917e22](https://github.com/jscott3201/rusty-bacnet/commit/e917e22bc44fce4c5b9e30897721b3beb2c9f000))

- **Python API:** `BACnetServer.add_pulses_local` feeds an Accumulator its input pulses (#2259). ([e917e22](https://github.com/jscott3201/rusty-bacnet/commit/e917e22bc44fce4c5b9e30897721b3beb2c9f000))

- With `event-reporting`, a bacnet-device-core `Responder` built without a Device clock refuses a Recipient_List write holding a destination that isn't open every day, all day, as it couldn't honour its window; the server, with the system clock, still stores them (#2303). ([744e6db](https://github.com/jscott3201/rusty-bacnet/commit/744e6db048797b1f848b804ebc77ecb5e8f37107))

- `bacnet-device-core`'s `report::Reporter` reports COV for firmware: it
  answers SubscribeCOV and SubscribeCOVProperty, queues notifications in a
  fixed outbox, sends confirmed ones with retries, and lists the Device's
  subscriptions through `ActiveCovOverlay` (#2303). ([32c21b8](https://github.com/jscott3201/rusty-bacnet/commit/32c21b87d9660a8a0bc18d9c3ab5af120661cdbf))

- `bacnet_objects::notification_class::decode_recipient_list` and `bacnet_device_core::write::check_clockless_recipients`, for a host that judges Recipient_List destinations before a class takes them, such as one running AddListElement itself (#2303). ([744e6db](https://github.com/jscott3201/rusty-bacnet/commit/744e6db048797b1f848b804ebc77ecb5e8f37107))

- `bacnet-device-core`'s `Reporter` reports intrinsic events when built with
  `ReportConfig::with_sweep`: event notifications through its outbox and
  confirmed table, AcknowledgeAlarm, GetEventInformation and a local
  `acknowledge_local` (#2303). ([5e2da52](https://github.com/jscott3201/rusty-bacnet/commit/5e2da52a5ebd53a2b9a05b1f0340a83470de5fbe))

- Test-only: CI links a `reporting` firmware image, bacnet-device-core's
  `Reporter` with COV and intrinsic event reporting on bare metal, running a
  control loop through its local writes: about 120 KB of flash over the
  objects image on a Cortex-M3, in a 512 KiB layout (#2303, #2446). ([239ed1d](https://github.com/jscott3201/rusty-bacnet/commit/239ed1d0b09c7b83aea601e5b6949d43af50196c))

- Each release attaches an MCP bundle (`.mcpb`) of the `bacnet` CLI per
  platform, so Claude Desktop installs the read-only MCP server with a
  profile name as its one setting; `bacnet mcp serve` now says where it
  looked for a missing profile (#2304). ([f967728](https://github.com/jscott3201/rusty-bacnet/commit/f967728d4abad38735cf1583b04471a4962e3294))

- `bacnet-bip-core` can release the BBMD a foreign device moves away from: with `Foreign::release_previous`, `Node::retarget` asks it once to delete the device's entry, and counts and reports the answer. The B/IP transport's release runs on it (#2307). ([97f8d43](https://github.com/jscott3201/rusty-bacnet/commit/97f8d437c75ed58830bdd37908973596ea5671ff))

- The B/IP client and endpoint builders take `release_previous_bbmd` and `bbmd_resolver`, which were `BipTransport` setters only (#2307). ([97f8d43](https://github.com/jscott3201/rusty-bacnet/commit/97f8d437c75ed58830bdd37908973596ea5671ff))

- A foreign device's BBMD host-name lookups now show in Python's `foreign_registration()`, the CLI's registration errors and the TUI's status bar and Network screen, with the reason the newest failed and whether the device still waits for the name (`waiting_for_bbmd`) (#2308). ([48e11df](https://github.com/jscott3201/rusty-bacnet/commit/48e11df745ff0aea40c898f7ff8203e70f6896de))

- **Wire:** A B/IPv6 foreign device's FD_BBMD_Address may name its BBMD by host name, looked up on B/IP's policy and counted in `Bip6Transport::bbmd_lookup_counters`; `Bip6Transport::set_bbmd_resolver` replaces the system resolver (#2308). ([97f8d43](https://github.com/jscott3201/rusty-bacnet/commit/97f8d437c75ed58830bdd37908973596ea5671ff))

- A foreign device's configured BBMD may be a host name (`ForeignBbmd`, the CLI's `--foreign-bbmd host[:port]`, Python's `ForeignDevice("host:port")`); one that doesn't resolve still starts, its failure counted and retried every 30 s (#2308). ([23a0299](https://github.com/jscott3201/rusty-bacnet/commit/23a0299e161f160d9eeac1dede589b7edf7df442))

- **Python API:** `add_timer` and `add_channel` take `storage_path`, which
  keeps what a peer writes to their configuration across a restart, and
  `clear_written_config` (#2312). ([b6cd204](https://github.com/jscott3201/rusty-bacnet/commit/b6cd20448e36239f473ba150ce65258e62a54db2))

- bacnet-device-core's `event-enrollment` feature (`alloc` is enough) has Event Enrollment's pass, `event::enrollment::evaluate_event_enrollments_for_delivery`, moved from bacnet-server: it commits in database order, and each delivery carries its committed history for `into_notification()` (#2319). ([e1129be](https://github.com/jscott3201/rusty-bacnet/commit/e1129be30cb21eb8c9e7709c9f2a0730defba0f5))

- bacnet-device-core's `Reporter` runs the Event Enrollment pass with `ReportConfig::with_event_enrollment(period)` and sends what it commits as intrinsic events go, and the firmware link test gains an `enrollment` image with its own size budget (#2319). ([4e1e7ca](https://github.com/jscott3201/rusty-bacnet/commit/4e1e7ca2f4163317ddd5599041616740a210064f))

- `bacnet-device-core`'s `cov-multiple` feature (on with `std`) holds
  SubscribeCOVPropertyMultiple: the service, timestamped histories
  (`cov::timed`) and their capture, the split to the subscriber's APDU size
  and what a fanout reports (`cov::multiple_report`); `bacnet-server` runs on
  it (#2320). ([a045239](https://github.com/jscott3201/rusty-bacnet/commit/a04523982891db791ad1edb4d4bf09ca45accc33))

- With `cov-multiple`, `bacnet-device-core`'s `Reporter` answers
  SubscribeCOVPropertyMultiple and queues its reports as
  `NotifyService::CovMultiple` notifications, with the Max_Notification_Delay
  deadline in `next_deadline` (#2320). ([9e6bb09](https://github.com/jscott3201/rusty-bacnet/commit/9e6bb098106239db36c2094916775ad8502b12ca))

- `bacnet-device-core`'s `clock` module gives firmware a Device clock that
  TimeSynchronization and UTCTimeSynchronization set: the Device serves
  Local_Date and Local_Time from it, and Notification Class recipient
  windows open once it is synchronized, failing closed before (#2321). ([db8e6e4](https://github.com/jscott3201/rusty-bacnet/commit/db8e6e430aeae039cd062d6b2485ae9a2d1ff22e))

- `bacnet_objects::notification_class::in_window` and `always_in_window`
  expose the recipient window test the server selects destinations by,
  which `bacnet-device-core`'s clock judges with too (#2321). ([db8e6e4](https://github.com/jscott3201/rusty-bacnet/commit/db8e6e430aeae039cd062d6b2485ae9a2d1ff22e))

- Every `.mcpb` MCP bundle carries a 512x512 project icon. The release
  workflow can sign the bundles, but signing stays off until the maintainer
  adds a code-signing certificate to the release environment's secrets; until
  then they ship unsigned, as before (#2324). ([78e2bfa](https://github.com/jscott3201/rusty-bacnet/commit/78e2bfaae056a33fd4d19c5731b8843863b42b34))

- Objects built `with_reporting_persistence` keep the event algorithm
  parameters a peer writes: time delays, limits, Deadband, Limit_Enable,
  Alarm_Value(s), the access objects' alarm, fault and masked lists, and an
  Event Enrollment's Event_Parameters and Fault_Parameters, used after a
  restart (#2331). ([39907f6](https://github.com/jscott3201/rusty-bacnet/commit/39907f6f5e4981ed4d40fd3e505399c2198f31ed))

- Analog, binary and multi-state objects, Access Door and Zone, and Event and
  Alert Enrollment built `with_reporting_persistence` keep the reporting
  settings a peer writes, saved before the reply; a saved one wins over its
  setter until `clear_written_reporting` (#2331). **Python API:**
  `storage_path`. ([f423d38](https://github.com/jscott3201/rusty-bacnet/commit/f423d3804f65e38cfc2fccf4bba7d4db67477306))

- **Wire:** A B/IPv6 foreign device can ask the BBMD it moved away from to delete its entry, as B/IP does (`Bip6Transport::set_release_previous_bbmd`, counted in `previous_bbmd_releases`), and `Bip6ClientBuilder` gains `release_previous_bbmd` and `bbmd_resolver` (#2338). ([48e11df](https://github.com/jscott3201/rusty-bacnet/commit/48e11df745ff0aea40c898f7ff8203e70f6896de))

- **Python API:** `BipEndpoint` takes `source_audit_reporter`,
  `audit_recipient` and `audit_device_bindings`, and gains
  `add_audit_reporter`, so its ReinitializeDevice operations and its
  server's `report_device_reset_local()` calls are recorded (#2348). ([f3b6462](https://github.com/jscott3201/rusty-bacnet/commit/f3b6462ef79e6d98fa6218c9c115e543fa8b9382))

- **Rust and Python API:** an endpoint session's source Audit Reporter now works on
  every link, not only IPv4 B/IP: B/IPv6, SC and MS/TP sessions take Device
  bindings in their own link's format, and `ScEndpoint` and `MstpEndpoint` take
  the source Reporter keywords and `add_audit_reporter` (#2357). ([f0dd882](https://github.com/jscott3201/rusty-bacnet/commit/f0dd882c60642d185afbac99591bf834e1690730))

- **Breaking (Rust API):** The three logs, Notification Class,
  Notification Forwarder and Access Rights keep a peer-written Description
  in their own storage files, saved before the reply; a saved one wins
  over `set_description` (#2364). **Python API:** the same `storage_path`. ([c4b7bf3](https://github.com/jscott3201/rusty-bacnet/commit/c4b7bf3c561e7d97d9845b31ef3382cacd636343))

- The objects that keep written reporting settings, and Timers and Channels,
  keep a peer-written Description in the same file, saved before the reply; a
  saved one wins over `set_description` until the object's clear (#2364).
  **Python API:** the same `storage_path`. ([4fe2416](https://github.com/jscott3201/rusty-bacnet/commit/4fe2416c9e93e485154554873920df8c5292985d))

- **Breaking (Rust API):** Device and the two lighting outputs keep a
  peer-written Description in their Tags storage, and the Color objects in
  their output file; an endpoint's Device does too.
  `clear_written_description` drops a saved one (#2364). **Python API:**
  the colour builders' `storage_path`. ([e4d7d04](https://github.com/jscott3201/rusty-bacnet/commit/e4d7d0430757c5ee1f903c20142edcf30482e8a9))

- A B/IPv6 foreign device's configured BBMD may be a host name (Rust, `--ipv6 --foreign-bbmd`, Python): a start on `::` looks it up first, and one on an explicit interface waits for it. `foreign_status()` reports the wait, lookups, releases and refused broadcasts (#2365). ([e0baa82](https://github.com/jscott3201/rusty-bacnet/commit/e0baa8276e4a5b93e9640bc317297ce1d2067ef6))

- **Python API:** `foreign_registration()` on a B/IPv6 owner returns a
  `Bip6ForeignRegistrationStatus`: the BBMD and its host name, the wait for
  it, lookup and release counters, registrations sent, and the BBMD's answer
  under B/IP's `last_outcome`, `last_result` and `refused` keys (#2365,
  #2388). ([e0baa82](https://github.com/jscott3201/rusty-bacnet/commit/e0baa8276e4a5b93e9640bc317297ce1d2067ef6))

- **CLI:** a B/IP profile's `share_port` setting keeps `--share-port` for
  the TUI and `mcp serve`, and `--share-port` with `tui --profile` turns it
  on for one run (#2366). ([523a355](https://github.com/jscott3201/rusty-bacnet/commit/523a355a5b56fada48bb0637727b69bd38c68abf))

- **Rust and Python API:** an endpoint session's source Audit Reporter can bind
  a recipient Device behind a router, by network number and MAC (`"2:0x05"` in
  Python), on every link; records go through the router, which the session
  learns from traffic and router announcements (#2371). ([a4f4a98](https://github.com/jscott3201/rusty-bacnet/commit/a4f4a98a11c486872c8cf09fc53ea9d0af387c18))

- The TUI shows a B/IPv6 foreign device's registration as it shows B/IP's: `FD` in the status bar, a WAITING banner while the BBMD's name doesn't resolve, and the Network panel's counters. Off B/IP that screen offers no table reads (#2378). ([5ccc1c8](https://github.com/jscott3201/rusty-bacnet/commit/5ccc1c8d0c71e53f1b3757a921b553e6e27a5c29))

- `bacnet-device-core`'s `Reporter::remove_for_object` drops a deleted
  object's COV subscriptions, queued and owed reports and confirmed
  notifications, giving their invoke IDs back, so an object created again
  under its identifier reports to nobody (#2384). ([0b9ffa1](https://github.com/jscott3201/rusty-bacnet/commit/0b9ffa19014efb23cd98ef162eabfe3af28525a6))

- A B/IPv6 foreign device records its BBMD's answer to each registration: `foreign_status()` reports it held, refused or unanswered, how long ago, and the refusals so far (#2388). ([ce431ed](https://github.com/jscott3201/rusty-bacnet/commit/ce431ed09bf411e2d27f0b866c152ccf087bad38))

- A host can set the Device clock's zone, for daylight saving or a corrected
  UTC offset, without losing a synchronization: the builders' `clock_zone`,
  `BACnetServer::set_clock_zone` and `clock_zone`, and in the device core
  `set_zone` on `SyncedClock`, `Responder` and `Reporter` (#2395). ([56a61f3](https://github.com/jscott3201/rusty-bacnet/commit/56a61f3f9b979b712f38eec3594495a66377b740))

- **Python API:** `BACnetServer(utc_offset_minutes=..., daylight_savings=...)`
  starts the Device clock in a zone, and `set_clock_zone(utc_offset_minutes,
  daylight_savings)` changes it while the server runs; the clock keeps its
  UTC instant (#2395). ([56a61f3](https://github.com/jscott3201/rusty-bacnet/commit/56a61f3f9b979b712f38eec3594495a66377b740))

- **Breaking (Rust API):** Peers may write the Device's UTC_Offset and
  Daylight_Savings_Status when the host opts in (`clock_zone_writable`;
  `zone-writes` in the device core). A Device with Tags storage keeps each
  half; the newest change, a peer's or the host's, wins (#2395). ([adfecbf](https://github.com/jscott3201/rusty-bacnet/commit/adfecbf4484974da95bb35cc2001c5818491fb02))

- **Python API:** `BACnetServer(clock_zone_writable=True)` lets peers write
  the Device's UTC_Offset and Daylight_Savings_Status; a write moves the
  clock as `set_clock_zone` does and lasts until `stop()` (#2395). ([adfecbf](https://github.com/jscott3201/rusty-bacnet/commit/adfecbf4484974da95bb35cc2001c5818491fb02))

- **Breaking (Rust API):** The Audit Log keeps a peer-written Description in
  its storage, saved before the reply; a saved one wins over
  `set_description` until `clear_written_description` (#2407). **Python
  API:** `add_audit_log`'s `storage_path` keeps it too. ([adfecbf](https://github.com/jscott3201/rusty-bacnet/commit/adfecbf4484974da95bb35cc2001c5818491fb02))

- **Python API:** the analog, binary and multi-state builders take keywords
  for the event algorithm parameters they keep, such as `high_limit`,
  `alarm_value` and `time_delay`. They apply before storage attaches, so a
  peer's saved write still goes over them and they are never saved (#2410). ([7d88c59](https://github.com/jscott3201/rusty-bacnet/commit/7d88c59ec75af834cfcf52908f784fd7b386f2b5))

- A Multi-state Input, Output or Value built `with_reporting_persistence`
  keeps a written State_Text, and so its state count, until
  `clear_written_reporting`, refusing a write leaving over 1,024 labels or a
  label past 512 octets (#2414). **Python API:** `storage_path` covers it. ([6f5187c](https://github.com/jscott3201/rusty-bacnet/commit/6f5187cefac903ced35d97eab84444f6878380dc))

- **Python API:** `add_event_enrollment` takes `object_property_reference`,
  `event_parameters`, `fault_parameters` and `time_delay_normal` keywords.
  The parameter keywords apply before storage attaches, so a peer's saved
  write still goes over them and they are never saved (#2426). ([54bc841](https://github.com/jscott3201/rusty-bacnet/commit/54bc8410e07a55e54bf0bd2194010a5ebc0e1f93))

- `ErrorCode` names the BACnet/SC connection codes 152 to 199 (HTTP,
  WebSocket, TLS, DNS, TCP and IP), so the CLI, TUI, MCP server and Python
  show them by name, and `ScDisconnectCause::error_code()` gives the code for
  a hub connection's failure (#2434). ([deb4c84](https://github.com/jscott3201/rusty-bacnet/commit/deb4c84afaf30cbfdeae1d3a8473a340201bc5d7))

- The enumeration tables name 204 values added after the 2020 edition: 145
  engineering units, 30 error codes (200 to 229), 25 properties (24 BACnet/SC
  Network Port, one schedule), abort reason 12, network type 11 and Network
  Port commands 8 and 9 (#2435). ([9606123](https://github.com/jscott3201/rusty-bacnet/commit/96061238dceeb1ff261cc7d5ae347ed7ae4a3c52))

- Engineering units 47910 and 47918 are named
  `MILLISIEMENS_PER_CENTIMETER` and `ACTIVE_ENERGY_PULSE_VALUE`, with
  the pulse-value name beside the other pulse-value units (#2435). ([ab6c201](https://github.com/jscott3201/rusty-bacnet/commit/ab6c2017f24f2c3f32dc5a83d93b48f07cc4014b))

- **Experimental:** `bacnet export 223-experimental` writes a device's analog,
  binary, multi-state and Integer Value objects as a proposed ASHRAE Standard
  223 point list in Turtle, from `bacnet_ops::export::s223`, reading in
  batches; the draft and output can change
  ([docs](docs/CLI.md#standard-223-export-experimental), #2436, #2445, #2456,
  #2560). ([24fdf31](https://github.com/jscott3201/rusty-bacnet/commit/24fdf3167a728b6b21ccb15a91208bf12c4ce745))

- **Experimental (MCP):** the tool `bacnet_export_223` gives agents a device's
  points, binary objects' texts included, as a proposed ASHRAE Standard 223
  point list in Turtle, paged with a cursor, each page with a summary;
  `write_priority` must be 1 to 16
  ([docs](docs/mcp.md#standard-223-export-experimental), #2436, #2560). ([4c05a32](https://github.com/jscott3201/rusty-bacnet/commit/4c05a32254ce9341aaaa3b7617fd710a311cd297))

- **Python API (experimental):** `BACnetClient.export_223_experimental()`
  reads a device's points, in batches, into an `Inventory223Experimental`,
  whose `to_turtle()` writes the same Standard 223 point list as the CLI; an
  object whose read failed reports `error`
  ([docs](docs/python-api.md#standard-223-export-experimental), #2436, #2560). ([fd7bc3b](https://github.com/jscott3201/rusty-bacnet/commit/fd7bc3bafca59a3fc60bb1e72406ab852c9910ba))

- **Python API:** `ScEvent.cause_code` names an SC failure's error code, and
  a hub that closes the WebSocket with a status reads as cause
  `websocket_closed` with that status in `ScEvent.close_status` (#2438). ([fbe43ed](https://github.com/jscott3201/rusty-bacnet/commit/fbe43ed02650c7a46dec3995ff927cb53cf1b3eb))

- The TUI's SC doctor and timeline, and the error line of a failed
  BACnet/SC dial in the CLI and in `bacnet mcp serve`, name the failure's
  error code (#2438). ([fbe43ed](https://github.com/jscott3201/rusty-bacnet/commit/fbe43ed02650c7a46dec3995ff927cb53cf1b3eb))

- `bacnet_types::points` describes a device's analog, binary and multi-state points as plain data, and `bacnet_objects::points::build_database` builds an object database from such a list; a refusal names the point and the property at fault (#2445). ([420a0d6](https://github.com/jscott3201/rusty-bacnet/commit/420a0d6ad9e174c6574625f5887529662cf29c85))

- Two Rust examples, `point_list_server` and `point_list_endpoint`, build their object databases from a point list ([examples](examples/rust/README.md), #2445). ([1d4fb5f](https://github.com/jscott3201/rusty-bacnet/commit/1d4fb5fb1c99434e61f0962dd5eff4a16970fac7))

- Test-only: CI links a `points` firmware image, whose database the
  point-list builder makes with the nine analog, binary and multi-state
  types: about 50 KB of flash over the objects image on a Cortex-M3, 7 KB
  of it the builder and the rest the ten types it links (#2445, #2456). ([b44e49b](https://github.com/jscott3201/rusty-bacnet/commit/b44e49b97bb40e9f3532eaf43662b2a70ef6777a))

- The Analog Input, Output and Value objects gain `set_cov_increment`, the binary ones `set_active_text` and `set_inactive_text`, and the multi-state ones `set_state_texts`, each checked as a write of the property is (#2445). ([420a0d6](https://github.com/jscott3201/rusty-bacnet/commit/420a0d6ad9e174c6574625f5887529662cf29c85))

- The Integer Value takes the Reliability its application sets while in
  service, and its Status_Flags show the fault (#2446). ([86511b4](https://github.com/jscott3201/rusty-bacnet/commit/86511b44917607a0970d85ca5e2ffdaf19ab1188))

- `bacnet-device-core`'s `write::local::apply` makes the application's own
  change to an object of its device, an input or a write as the local
  Device or one of its objects, under the host's guard; `bacnet-server`'s
  `write_local` family and its `*_local` inputs now make theirs through it
  (#2446). ([927a762](https://github.com/jscott3201/rusty-bacnet/commit/927a762963820df4db2a2989f7ef6974c3eb0eac))

- `BACnetServer::set_reliability_local` sets the Reliability the
  application works out for an object, such as NO_SENSOR, and reports the
  Status_Flags change to COV subscribers; bacnet-device-core's local write
  takes it too (#2446). ([86511b4](https://github.com/jscott3201/rusty-bacnet/commit/86511b44917607a0970d85ca5e2ffdaf19ab1188))

- bacnet-device-core's `Reporter` makes the application's own changes and
  reports them: `update`, `set_reliability`, `command`, `relinquish` and
  `apply_local`, so firmware no longer calls `changed` by hand after each
  one (#2446). ([86511b4](https://github.com/jscott3201/rusty-bacnet/commit/86511b44917607a0970d85ca5e2ffdaf19ab1188))

- `bacnet-types`: the new `qudt` feature adds `bacnet_types::qudt`, the table of BACnet engineering units as QUDT unit and quantity-kind local names, with `qudt_unit` and the reverse `engineering_units_from_qudt`. It is const data with no allocation and no dependency (#2448). ([0c35e91](https://github.com/jscott3201/rusty-bacnet/commit/0c35e91146c1c2e6673c2167995ba471274565ef))

- The point list gains an Integer Value family, `PointKind::Integer`, which `build_database` builds in any Present_Value access; `IntegerValueObject` adds `with_access`, Min_Pres_Value and Max_Pres_Value, and a Description setter (#2456). ([0d1c792](https://github.com/jscott3201/rusty-bacnet/commit/0d1c792f5748de87d428676c47697bd236365a10))

- **Python API:** `BACnetServer.set_reliability_local` lets the application
  report a fault on one of its objects, with Status_Flags and COV following,
  and a new `Reliability` enumeration names the values (#2469). ([ef92185](https://github.com/jscott3201/rusty-bacnet/commit/ef9218532a1958202043e53784b731bd13ecb347))

- Property states in the extended-value choice read `sc-connection-state connected` and `sc-hub-connector-state connected-to-failover` in the CLI, TUI and MCP output (choices 258 and 259). Display only (#2472). ([63b9ffe](https://github.com/jscott3201/rusty-bacnet/commit/63b9ffee401515db82fae9add30ff2f27d59cffb))

- Dates also take a weekday digit or `*` after the date (`2026-11-10 2`), so
  the coming BACnet RDF encoding's date-time string parses, and a calendar
  entry takes a week-n-day as one `month,week,day` text (`11,4,4`); output is
  unchanged ([docs/CLI.md](docs/CLI.md#input-forms), #2473). ([c6cc795](https://github.com/jscott3201/rusty-bacnet/commit/c6cc79587d7328324c853aa67869b58ae3b92472))

- The CLI, the TUI and the MCP server take an object as `type,instance`
  (`analog-input,3`, `128,5`) beside `type:instance`, following the coming
  BACnet RDF encoding, so an identifier copied from an RDF model can be
  typed in; what they print is unchanged (#2473). ([c6cc795](https://github.com/jscott3201/rusty-bacnet/commit/c6cc79587d7328324c853aa67869b58ae3b92472))

- **Wire:** Load Control serves Full_Duty_Baseline and State_Description,
  read-only and listed in Property_List, once the application sets them with
  `set_full_duty_baseline` and `set_state_description`; its `LoadShedder`
  reads the baseline from `ShedRequest` (#2479). ([d4b1728](https://github.com/jscott3201/rusty-bacnet/commit/d4b1728a5dc153f83617f77494e7b4a08c6fa41b))

- **Python API:** `BACnetServer.add_load_control` takes `shed_levels`, `shed`
  and `stop` callables for the loads (a new `ShedRequest` in, how the loads
  stand out), `full_duty_baseline`, `state_description` and
  `agreed_duty_window`, so a Load Control built from Python sheds (#2479). ([d4b1728](https://github.com/jscott3201/rusty-bacnet/commit/d4b1728a5dc153f83617f77494e7b4a08c6fa41b))

- **Wire:** A Load Control built with `LoadControlObject::with_persistence`
  keeps its shed request, Enable and a written Description across a restart,
  decides the request again as the server starts and stops one shed before
  it; a peer's write of these is saved before it is answered (#2479). ([d4b1728](https://github.com/jscott3201/rusty-bacnet/commit/d4b1728a5dc153f83617f77494e7b4a08c6fa41b))

- **Python API:** A running Load Control's Shed_Levels, Full_Duty_Baseline and
  State_Description change through `BACnetServer.set_load_control_*_local`
  (Rust: `set_load_control_*_local`), and `add_load_control` takes
  `storage_path` to keep a request across a restart (#2497). ([1eddd3a](https://github.com/jscott3201/rusty-bacnet/commit/1eddd3a61460ab0e5b978e98665cc87a87677803))

- **Python API:** `add_load_control(clear_written_shed_levels=True)` drops the
  Shed_Levels elements a client wrote from the `storage_path` file before
  `shed_levels` applies (#2502). ([6730d6c](https://github.com/jscott3201/rusty-bacnet/commit/6730d6c2c5376d9ee2060715b52c7edb94dd780b))

- **Wire:** A Load Control with storage keeps the Shed_Levels elements a peer
  wrote across a restart, where they win over the application's start-up
  levels until `set_load_control_shed_levels_local` (Rust:
  `clear_written_shed_levels`) drops them (#2502). **Python API:** the same
  `storage_path`. ([6730d6c](https://github.com/jscott3201/rusty-bacnet/commit/6730d6c2c5376d9ee2060715b52c7edb94dd780b))

- **Rust API:** `WebSocketPort::close` sends the WebSocket close frames the SC
  transport now sends, and `WebSocketPort::awaits_disconnect_ack` turns on its
  wait for a Disconnect-ACK; a custom port that keeps both defaults behaves as
  before (#2520). ([c958470](https://github.com/jscott3201/rusty-bacnet/commit/c958470e913bf1c0787bbb452589308dd0627ae7))

- bacnet-encoding encodes event notifications limited to a mask of event-value forms, linking only those: `encode_event_notification_of`, `encode_notification_parameters_of`, `notification_forms` and `ALL_NOTIFICATION_FORMS` (#2524). ([8357060](https://github.com/jscott3201/rusty-bacnet/commit/8357060aafbf81e849b0fa1e070b66124451c905))

- **Python API:** `event_notification_counters()`, and Rust's
  `EventNotificationCounters`, count notifications dropped at a full send
  lane (`lane_full`, `lanes_entries_full`, `lanes_full`) and COV fanouts that
  stopped waiting for their event notifications (`cov_wait_expired`) (#2537). ([ceea217](https://github.com/jscott3201/rusty-bacnet/commit/ceea217f521a5ad37b28d2d73a0ab5d211d2f4d2))

- The new `bacnet-tool` crate holds the parts of `bacnet-ops` only the
  `bacnet` CLI, TUI and MCP server use (write safety, command classes, the BBMD
  survey), so an application on `bacnet-ops` no longer
  builds them (#2560). ([fc09455](https://github.com/jscott3201/rusty-bacnet/commit/fc09455b62fb8c8a4cc2aa69843e49623296f8eb))

- `BACnetClient` requests reach a station by its `BACnetAddress`, through
  the router its discovery-table row names and sized by that row, so either
  of two devices that claim one instance is reachable (#2560). ([414f7a5](https://github.com/jscott3201/rusty-bacnet/commit/414f7a5f38ee6417f6432c55c5fb3fd9f7e18180))

- `bacnet_ops::DeviceAddress::row` finds the discovery table's row for an
  address, and `localized` writes a station on the client's own network as
  the local one (#2560). ([414f7a5](https://github.com/jscott3201/rusty-bacnet/commit/414f7a5f38ee6417f6432c55c5fb3fd9f7e18180))

- `bacnet_ops::DeviceAddress` and `Device` handles, pinned to an address or
  following an instance: moving when another device takes its address, or
  after a timeout once only another address answered the Who-Is it sent
  (one per `QUIET`). `Client::duplicates` and `events` report both
  (#2560). ([7b2de78](https://github.com/jscott3201/rusty-bacnet/commit/7b2de78105b5da2ff2e01524342cda825d16c2f4))

- `BACnetClient::network_number` gives the number of the client's own
  network once a Network-Number-Is has taught it; `bacnet_ops` handles take
  an address written with it as the local station (#2560). ([7b2de78](https://github.com/jscott3201/rusty-bacnet/commit/7b2de78105b5da2ff2e01524342cda825d16c2f4))

- `bacnet_ops::Client::bip()`, `bip6()`, `sc(..)` (with `sc-tls`) and
  `mstp(..)` (with the new `serial` feature) connect without naming a
  transport type, and `Client::over` wraps a low-level client (#2560). ([06e23bf](https://github.com/jscott3201/rusty-bacnet/commit/06e23bf22d93004a984acc350eb841630eee95c6))

- `bacnet-ops`: `Device::inventory` lists a device's objects as `PointRecord`s (name, units, state
  texts, commandability, values when asked), read in batches and written as JSON or CSV; the CLI
  gains `bacnet inventory <target> [--types] [--values] --format json|csv|table` (#2560). ([9fc4489](https://github.com/jscott3201/rusty-bacnet/commit/9fc4489512b5f1cb81601630de07e445a833fcc0))

- `Device::read_many` in `bacnet-ops` reads many properties in the watch
  hub's batches: a refused property is an error in its own row, and a
  device that stops answering keeps what was read (#2560). ([11d3974](https://github.com/jscott3201/rusty-bacnet/commit/11d397452fdbccad16afabbf58f2e6f250abab73))

- `bacnet-ops` writes: `Device::write`, `relinquish`, `priority_array` and
  `preview_write`, with a checked `Priority` and a `WritePolicy` that
  refuses priorities 1, 2, 5 and 6 unless the caller allows them, sending
  nothing (#2560). ([70ccf8d](https://github.com/jscott3201/rusty-bacnet/commit/70ccf8d7659df92dcc3cf9e153b7cb13e6008e8d))

- `TransportPort::data_link`, `bip_transport` and `bip6_transport` report a transport's data link and reach its B/IP or B/IPv6 transport through any wrapper (#2560). ([2505fb1](https://github.com/jscott3201/rusty-bacnet/commit/2505fb14d913455ec5a602201d67889e67fb9753))

- **Python API:** `await client.device(target)` gives a `Device` handle by
  address, instance or discovery row (a bare `"5"` is instance 5; MS/TP
  station 5 is `"mstp:5"`), with `read`, `read_many`, `read_object`, `write`,
  `preview_write`, `relinquish`, `priority_array`, `objects` and `summary`
  (#2561). ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- **Rust API:** `bacnet_ops::Device::list_objects_whole()` reads a device's whole Object_List or fails naming the element that failed, as an inventory does, where `list_objects` keeps part of a list (#2561). ([3b67146](https://github.com/jscott3201/rusty-bacnet/commit/3b671461ec6472717e3a96301119e248ef4c13e9))

- **Python API:** `Device.inventory()` reads a device's points as `Point` records (names, units, state texts, commandable, values) into an `Inventory` that keeps a partial read, and `Device.points()` hands the same records out as an async iterator, a batch at a time (#2561). ([3b67146](https://github.com/jscott3201/rusty-bacnet/commit/3b671461ec6472717e3a96301119e248ef4c13e9))

- **Python API:** `BacnetPagingError`, a `BacnetError` naming the `service`,
  for a device that breaks the rules of a paged read, so that reading on
  would repeat itself or never end; no call raises it yet (#2561). ([a84ff3f](https://github.com/jscott3201/rusty-bacnet/commit/a84ff3f0617aa24604366c120cbb23e61c8f7361))

- **Python API:** `Device.relinquish(object, priority)` releases one command
  slot and returns the slots read back (`BacnetReadBackError` if that read
  fails: don't resend); `Device.priority_array(object)` reads them as a
  `PriorityView` of `Value`s, or raises `BacnetNoPriorityArrayError` (#2561). ([6eaa008](https://github.com/jscott3201/rusty-bacnet/commit/6eaa0087e0158ca6579fc02000c7f55a06548504))

- **Python API:** `Device.watch()` streams `WatchUpdate`s: COV renewed (up to
  28,800 s), polled where COV is refused or turned off (`"poll-only"`),
  retried after 5 minutes; address handles' points end if the device moves or
  is replaced; `close()`/`stop()` ends it; 256 settings a client (#2561,
  #2603). ([7385cb6](https://github.com/jscott3201/rusty-bacnet/commit/7385cb6e1264f19609827f0e5fc77f609abe6239))

- **Python API:** `Device.write` and `Device.relinquish` refuse priorities 1, 2, 5 and 6 with `BacnetWriteDeniedError` unless `BACnetClient(write_policy=WritePolicy().allow_priorities([...]))` allows them; `write_property` stays unguarded (#2561). ([6eaa008](https://github.com/jscott3201/rusty-bacnet/commit/6eaa0087e0158ca6579fc02000c7f55a06548504))

- **Python API:** `Device.read_many` returns `Readings`: a refused property is
  its `Reading.error` and a device going silent is `stopped`, neither raised.
  A `Value` holds `raw`, compares, hashes, copies and pickles (#2561). ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- **Python API:** `BACnetClient(resolve_scope=...)` says where a `device()` handle made from a bare instance asks for it: this network alone by default, `"global"` or a network number (#2561). ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- `TransportPort::link_returns` counts each time a transport's link comes
  back: BACnet/SC hub reconnects and failovers, and B/IP and B/IPv6 foreign
  devices registering again after a loss. Wrappers must delegate it (#2572). ([8a5eb73](https://github.com/jscott3201/rusty-bacnet/commit/8a5eb7332c071684da6423d52f32fe6588bb5742))

- Binary Input and Binary Output apply a configurable Polarity between
  Present_Value and a named physical side: `set_physical_input_local` takes
  an input's raw state and `physical_output_local` gives an output's drive
  state (#2580). **Python API:** the same, and `polarity=` on both builders. ([a1436e4](https://github.com/jscott3201/rusty-bacnet/commit/a1436e49bf4d8f8295a1ae9412234c8a0fb67989))

- **Rust API:** `Broadcast::answered_from` says whether an answer came from
  where a broadcast to that scope asked, and `who_has_replies` keeps only
  those answers; bacnet-ops' scopes use the same rule (#2588). ([c91a65a](https://github.com/jscott3201/rusty-bacnet/commit/c91a65ae557d60ed130b7729c41211cf86b9f7dc))

- **Python API:** `subscribe_cov_property` and `unsubscribe_cov_property`
  subscribe to and cancel one property's COV notifications, to a `str`
  address or a `RoutedTarget`; `subscribe_cov_property_multiple` takes a
  `RoutedTarget` too (#2588). ([c91a65a](https://github.com/jscott3201/rusty-bacnet/commit/c91a65ae557d60ed130b7729c41211cf86b9f7dc))

- **Python API:** `subscribe_cov` and `unsubscribe_cov` take a
  `RoutedTarget`, with the routing rules of the other routed calls; a routed
  device's notifications name its network and MAC (#2588). ([54fec70](https://github.com/jscott3201/rusty-bacnet/commit/54fec70edf9743ae8ac68a0abf42c27375ceafd0))

- **Rust API:** `VTCloseRequest::validate` and
  `SubscribeCOVPropertyMultipleRequest::validate` make the checks their
  `encode` makes without encoding anything (#2588). ([c91a65a](https://github.com/jscott3201/rusty-bacnet/commit/c91a65ae557d60ed130b7729c41211cf86b9f7dc))

- **Rust API:** `Station::is_source_of` says whether a received COV
  notification came from the station (its network and MAC, whatever router
  relayed it), the rule the managed COV helpers and bacnet-ops' watch match
  by; `ManagedCOVSubscription::station` names the station to cancel to (#2588). ([54fec70](https://github.com/jscott3201/rusty-bacnet/commit/54fec70edf9743ae8ac68a0abf42c27375ceafd0))

- **Rust API:** typed `BACnetClient` calls to any station for
  ConfirmedPrivateTransfer, UnconfirmedPrivateTransfer, the two TextMessage
  services, LifeSafetyOperation, VT-Open, VT-Close, VT-Data and
  SubscribeCOVPropertyMultiple; the Python bindings send through them
  (#2588). ([c91a65a](https://github.com/jscott3201/rusty-bacnet/commit/c91a65ae557d60ed130b7729c41211cf86b9f7dc))

- A point list's binary points take a Polarity, `Binary::with_polarity`, which `build_database` sets on a Binary Input or Output and refuses on a Binary Value, so firmware no longer sets it after the build (#2595). ([b8c0e2c](https://github.com/jscott3201/rusty-bacnet/commit/b8c0e2c23eeb83402a74758376995df7c2268a68))

- **Rust API:** `bacnet_ops::Client::find` sends one Who-Has (`Find`) under
  the rate cap, local unless it names another `Scope`, and returns the
  objects that answered from that scope; `raw::who_has` and
  `raw::who_has_replies` send one with no cap (#2596). ([dea8ae7](https://github.com/jscott3201/rusty-bacnet/commit/dea8ae70f76fa7723e0742a20b5314f54d39df9c))

- Python’s `who_is` and `discover` accept `scope=RoutedTarget(...)`. The Who-Is keeps its station’s network and MAC even without a known router. Rust’s `BACnetClient::localized_device_snapshot()` returns one row per station and the local network number used (#2599). ([2c4a9d1](https://github.com/jscott3201/rusty-bacnet/commit/2c4a9d14ed7d96a02ba36259c4fa8cc11c338981))

- BACnet/SC TLS configurations load PEM: `ScNodeTlsConfig` and `ScHubTlsConfig` gain `from_pem` and `from_pem_files` with a typed `ScTlsConfigError` naming the file at fault. The CLI and Python bindings use them; `bacnet_ops` re-exports them and adds `OpsError::Tls` (#2600). ([e554a52](https://github.com/jscott3201/rusty-bacnet/commit/e554a52f8cbb0537138099335ddd0bbfe9dc8e08))

- **Python API:** `BACnetClient(watch_lifetime=, watch_poll_interval=,
  watch_subscribe=)` set `Device.watch`'s defaults, which gains
  `subscribe=`; `Watch.add()` and `Watch.remove()` change a live watch,
  and watches with equal settings share their subscriptions (#2603). ([ba0969a](https://github.com/jscott3201/rusty-bacnet/commit/ba0969aebddbdf5c8a7510409a75d5be601fd0b5))

- `watch::Why::Replaced { watched, found }` and
  `watch::Why::ForeignSender { sender }` say why a watched point was given
  up or polled, and MCP watch output gives each point's reason as data
  (`why`) beside its note (#2603). ([8229308](https://github.com/jscott3201/rusty-bacnet/commit/8229308cd9e34ee8f05f4b31237742c8dc8b867e))

- `bacnet-ops` watches take `WatchSettings` (lifetime, poll interval,
  subscribe or poll only) from the client's builder or per watch with
  `Client::watch_with`, sharing one hub per settings, and a `WatchControl`
  adds and removes points on a live watch; `Device::watch` is shorthand
  (#2603). ([ba0969a](https://github.com/jscott3201/rusty-bacnet/commit/ba0969aebddbdf5c8a7510409a75d5be601fd0b5))

- **Python API:** `BipEndpoint.read_bdt()` and `read_fdt()` read a BBMD's
  tables through the endpoint's own socket, as `BACnetClient`'s do; in Rust,
  `EndpointSession::bvlc_tables()` hands out a `BvlcTableReader`, whose reads
  a `BvlcGiveUp` can end from elsewhere (#2612). ([04332ff](https://github.com/jscott3201/rusty-bacnet/commit/04332fffa0d9c3dfd647b66b2e763b04dcf3d452))

- **Python API:** `RoutedTarget(network, address, router=None)` names a
  station behind a router where a typed read takes an address; a `str` stays
  a station on the local link (#2612). ([04332ff](https://github.com/jscott3201/rusty-bacnet/commit/04332fffa0d9c3dfd647b66b2e763b04dcf3d452))

- **Python API:** `BACnetClient.i_am_arrivals()` (standalone or on an
  endpoint's link) and `BipEndpoint.i_am_arrivals()` yield one `IAmArrival`
  per I-Am received, repeats and duplicates kept, with arrival time, sender,
  destination, forwarding BBMD and router; Rust has `bacnet_ops::arrival`
  (#2612). ([7e517bc](https://github.com/jscott3201/rusty-bacnet/commit/7e517bcda693d61a4701ceaf19bfd5cbc90d9976))

- **Python API:** pass a routed target to `write_property_multiple` on standalone and shared clients, using an explicit next hop or the learned route (#2612). ([9bf7b9a](https://github.com/jscott3201/rusty-bacnet/commit/9bf7b9a88603ad37abdebd122aa6e8b629a75057))

- **Python API:** `BACnetClient.routing_table(router)`, with `bacnet
  routing-table` and Rust's `BACnetClient::routing_table` (any `ToStation`),
  reads a router's table: Initialize-Routing-Table with no ports, which can't
  update it, to a router here or, by `RoutedTarget`, on another network
  (#2612). ([29b3a94](https://github.com/jscott3201/rusty-bacnet/commit/29b3a94ce2a9ee53ec066bc30574d795871144be))

- **Rust API:** `FrameTapReceiver::close` and `IAmArrivals::close` unsubscribe and return the final overflow count, including a frame a publisher was still counting (#2612). ([d97b759](https://github.com/jscott3201/rusty-bacnet/commit/d97b759a15542efe73f2489ab9fca2e0c34c3d90))

- **Python API:** `atomic_read_file` and `atomic_write_file` take a
  `RoutedTarget`, on a standalone client and an endpoint's, with the routing
  rules of the other typed calls; segmented answers and error detail are as
  for a local read (#2613). ([4868a7c](https://github.com/jscott3201/rusty-bacnet/commit/4868a7cd63336965d10532d3412a79c5a72a2048))

- **Python API:** B/IP clients, servers, endpoints and router ports accept an OS interface name, resolved once to one usable IPv4 address; Rust callers can use `bacnet_transport::bip::resolve_interface_ipv4`. Several addresses are reported for a choice (#2614). ([79166e1](https://github.com/jscott3201/rusty-bacnet/commit/79166e1d35a01dba0595680dacb1d42602e076de))

- **Rust API:** `EndpointSession::frames` subscribes to a B/IP-built session's
  frame tap. `TappedFrame` gains `monotonic_timestamp` and `missed_before`, the
  frames that receiver's full queue dropped just before it, and
  `FrameTapReceiver` gains `poll_recv` (#2614). ([13ec17a](https://github.com/jscott3201/rusty-bacnet/commit/13ec17ab4cc44b0f7d5f944504dd2414ff853bab))

- **Python API:** `decode_frame(frame.octets, frame.link)` decodes an observed
  frame's headers through Rust into a `FrameSummary`, telling a parse failure
  from a protocol refusal and keeping a forwarded message's originating
  address and the routed addresses (#2614). ([2b0b6e2](https://github.com/jscott3201/rusty-bacnet/commit/2b0b6e20f3096ade362caace07fc10755876c744))

- **Python API:** `BipEndpoint.frames()` and `BACnetClient.frames()` (B/IP,
  B/IPv6, SC and MS/TP clients) observe raw frames on the owner's own
  transport, in bounded queues that report each gap, with capture times on
  `time.monotonic()` and the wall clock (#2614). ([13ec17a](https://github.com/jscott3201/rusty-bacnet/commit/13ec17ab4cc44b0f7d5f944504dd2414ff853bab))

- `EndpointSession::client_with(options)` gives the session's `BACnetClient` with startup options, and
  the client has every call a standalone one has on the endpoint's one transport: discovery, segmented
  reads, files, COV and the link's own calls. `bacnet_ops::Client::over` takes it (#2617). ([c0f0ceb](https://github.com/jscott3201/rusty-bacnet/commit/c0f0ceb83b4a8dc64a8233209a6fb14f7805f01c))

- **Rust API:** `DeviceIdentity` implements `PartialEq` and `Eq` (#2617). ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- **Python API:** `BipEndpoint`, `ScEndpoint` and `MstpEndpoint` take a keyword-only
  `apdu_segment_timeout_ms` (default 5000), the Device's APDU_Segment_Timeout that both roles use
  while they segment, as `BACnetServer` does (#2617). ([72d66e9](https://github.com/jscott3201/rusty-bacnet/commit/72d66e956b1178d70dd812dd5c786c4bbd822a60))

- **Python API:** an endpoint's `status()` counts what its client and its
  server were handed and what a full queue dropped: `client_seat_apdus`,
  `client_seat_full_drops`, `client_seat_control_full_drops`,
  `server_seat_apdus` and `server_seat_full_drops` (#2617). ([394fd79](https://github.com/jscott3201/rusty-bacnet/commit/394fd7907925881c45a9461171e9d9d61d6ca2bb))

- **Rust API:** A session with a source Audit Reporter can build a full
  server: its records go through the server's notifications, a
  ReinitializeDevice the server accepts is recorded with its requester, and
  the builder must decide mutations and have no Audit Reporters (#2617). ([5a09b1a](https://github.com/jscott3201/rusty-bacnet/commit/5a09b1a2a9daff080fd9ffd25062313f273c1957))

- An endpoint session with a source Audit Reporter audits its client's reads
  and writes, each owned by the session once admitted; past 64 at once, or 4
  to one station or network, a request waits for a slot.
  `EndpointSession::client` and Python's `endpoint.client()` work audited
  (#2617, #2652). ([7b48464](https://github.com/jscott3201/rusty-bacnet/commit/7b4846427f327dd998cb0f85ea79d214cbefcdd4))

- On an audited endpoint the client's WriteGroup, subscriptions, object and device management,
  alarm acknowledgment and life safety requests are not audited yet, and a raw request of an
  audited service that doesn't decode is refused before it is sent (#2617). ([7b48464](https://github.com/jscott3201/rusty-bacnet/commit/7b4846427f327dd998cb0f85ea79d214cbefcdd4))

- **Rust API:** `OutboundTransactionCoordinator::with_reserves` keeps part of
  the pool for each lease owner and `room` reads what one may lease now;
  `REQUESTER_RESERVE` and `NOTIFICATION_RESERVE` are a two-role node's.
  `ReserveError::Exhausted` now also means an owner is at its share (#2617). ([d1708bf](https://github.com/jscott3201/rusty-bacnet/commit/d1708bf2d8203f454121d1654d7c52fb1a1c4dc9))

- **Breaking (Rust API):** `ServerConfig::notification_retries` (default 3)
  sets how often the server sends a confirmed notification or remote write
  again; a server on an endpoint's seat takes the session's (#2617). ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- **Rust API:** `bacnet_endpoint::session::read_only_server()` is public: the
  read-only server builder, no peer writing, creating or deleting and time
  synchronization off, that a session with a server role runs without
  `with_server`, as the Python endpoints do without `mutation_policy` (#2617). ([373144f](https://github.com/jscott3201/rusty-bacnet/commit/373144f0546c02e0ae4279c4e2e073c46da4e50d))

- **Python API:** `BACnetClient`'s `read_property`, `read_property_multiple`,
  `read_range`, `read_log_page` and `write_property` take a `RoutedTarget`;
  with no `router` they use the route the client learns (#2617). ([394fd79](https://github.com/jscott3201/rusty-bacnet/commit/394fd7907925881c45a9461171e9d9d61d6ca2bb))

- **Rust API:** A `BACnetServer` on an endpoint's seat takes Audit Reporters,
  and follows the network number the session publishes (#2617). ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- **Rust API:** `build_session_wrapped` on the B/IP and MS/TP endpoint
  builders and `connect_hub_session_wrapped` on the SC one build a session
  over a wrapper of the builder's transport, keeping its link calls (#2617). ([394fd79](https://github.com/jscott3201/rusty-bacnet/commit/394fd7907925881c45a9461171e9d9d61d6ca2bb))

- **Python API:** `PropertyValue.read_context` names the object, property and array index a ReadProperty or ReadPropertyMultiple ACK returned, and `decode_property_as(value.octets, datatype, shape)` decodes a vendor property as a declared primitive and shape (#2618). ([8771c9a](https://github.com/jscott3201/rusty-bacnet/commit/8771c9a26b174642a1996d4b210acbfe23cb994a))

- **Rust API:** `bacnet_encoding::tags::tree` reads any value as its tags
  without its datatype: `TagReader` with no allocator, and `decode_tag_tree`
  with `alloc`, bounded in depth and size, its faults typed (#2618). ([6bb6b50](https://github.com/jscott3201/rusty-bacnet/commit/6bb6b5069573a1fe5074cf0255d1739856fea1c6))

- An inventory with values (`bacnet inventory --values`) gives each commandable object's priority in control, named (`8 (operator, manual)`, `relinquish default`): an output's Current_Command_Priority, or what a value object's Priority_Array shows, at no extra request (#2620). ([134f486](https://github.com/jscott3201/rusty-bacnet/commit/134f48657ee58564da60f3fd367a6fea16586da9))

- An inventory with values also reads each object's Event_State and Reliability, by name; the new `details` option (`bacnet inventory --details`) reads its Device_Type and Profile_Name. An object without the ones treated as optional fails nothing (#2620). ([134f486](https://github.com/jscott3201/rusty-bacnet/commit/134f48657ee58564da60f3fd367a6fea16586da9))

- A point record's `flags()` gives the Status_Flags an inventory read with values as the four flags by name; a Status_Flags that isn't a bit string is a problem saying what came, the field left empty as for any value of the wrong type (#2620). ([134f486](https://github.com/jscott3201/rusty-bacnet/commit/134f48657ee58564da60f3fd367a6fea16586da9))

- **Python API:** `decode_frame_tree(octets, link)` decodes a frame offline
  into frozen `FieldNode` trees: named service fields, each with its span in
  the input, and partial fields with diagnostics for malformed input
  (#2633). ([97af213](https://github.com/jscott3201/rusty-bacnet/commit/97af213f5c2b07d45bfcbec241a240dc766f5287))

- **Rust API:** endpoint ingress counts what its full queues drop:
  `IngressDropCounters`, `EndpointIngress::full_drop_counters`,
  `DROP_LOG_INTERVAL`, and `EndpointIngress::with_coordinator`, which puts
  answers to the endpoint's own leases first (#2635). ([d10ae5e](https://github.com/jscott3201/rusty-bacnet/commit/d10ae5e6b46a9b78a6294afafe3343b6d99a5e3a))

- **Python API:** an endpoint's `status()` adds `unconfirmed_full_drops`,
  `confirmed_full_drops`, `answer_full_drops` and `policy_full_drops`, and
  `queue_capacity` defaults to 256 (#2635). ([d10ae5e](https://github.com/jscott3201/rusty-bacnet/commit/d10ae5e6b46a9b78a6294afafe3343b6d99a5e3a))

- **Rust API:** `bacnet_endpoint_core::segmented_request` reassembles segmented
  Confirmed-Requests on the answering side, without I/O, with the full server's limits and
  timers; the full client uses it (#2646). ([3cde277](https://github.com/jscott3201/rusty-bacnet/commit/3cde277e4bf687443497cb3b8f928a03802d9798))

- **Wire:** the client executes ConfirmedCOVNotificationMultiple, which it
  acknowledges where it used to reject it, and UnconfirmedCOVNotificationMultiple,
  on its own, on an endpoint node and behind a router's application split; a
  node's Device lists both (#2654). ([e0fa3cb](https://github.com/jscott3201/rusty-bacnet/commit/e0fa3cbcb695150987a7c56f903fc2068b50b94a))

- **MCP:** the `bacnet://session` resource's `cov` block shows
  `cov_multiple_ignored` beside `lagged` (#2654). ([e0fa3cb](https://github.com/jscott3201/rusty-bacnet/commit/e0fa3cbcb695150987a7c56f903fc2068b50b94a))

- **Rust API:** bacnet-ops' watch hub counts the COV-multiple notifications it
  leaves alone, none of which answers one of its watches, in
  `HubStats::cov_multiple_ignored` (#2654). ([e0fa3cb](https://github.com/jscott3201/rusty-bacnet/commit/e0fa3cbcb695150987a7c56f903fc2068b50b94a))

- MCP: the `bacnet://session` resource lists the routed path size limits, with their source, and the two counts of too-long rejects the client did not believe (#2667). ([eb05b52](https://github.com/jscott3201/rusty-bacnet/commit/eb05b52ab0898bbb79961b413cbc2850d823aad7))

- `bacnet_ops::Client` shows and sets routed path size limits in decoded form (`routed_paths`, `set_routed_path_limit`, `clear_routed_path_limit`), and `Device::routed_path` names the path a device behind a router is reached by (#2667). ([eb05b52](https://github.com/jscott3201/rusty-bacnet/commit/eb05b52ab0898bbb79961b413cbc2850d823aad7))

- `bacnet_ops::raw::routed_paths` and `raw::routed_path_to` give the same routed path views from a bare `BACnetClient`, and `bacnet_ops::client::DEFAULT_ROUTED_PATH_MAX_NPDU` is the default limit of 228 octets (#2667). ([eb05b52](https://github.com/jscott3201/rusty-bacnet/commit/eb05b52ab0898bbb79961b413cbc2850d823aad7))

- **Python API:** `BACnetClient` sets and clears a routed path's size limit, lists the limits with their source (`routed_path_limits()`, also in Rust) and reads both too-long reject counters; the CLI takes `--routed-path-limit ROUTER/NETWORK=MAX_NPDU` and reports routed paths on stderr (#2667). ([bbc8b5c](https://github.com/jscott3201/rusty-bacnet/commit/bbc8b5c803c633aa14a2bacbbdc954615c380a38))

- TUI: `:path-limit ROUTER/NETWORK=SIZE` (and `... clear`) sets a routed path's size limit for the session, and the browser says why a device behind a router may not answer when its router refused a small request as too long (#2667). ([eb05b52](https://github.com/jscott3201/rusty-bacnet/commit/eb05b52ab0898bbb79961b413cbc2850d823aad7))

- **Rust API:** `RouterPort::isolated(true)` and the core's
  `PortConfig::isolated` mark a port; `Counters::isolated_drops` and
  `isolated_refusals`, `Discard::Isolated` and `Event::IsolationRefused`
  report what isolation stopped (#2684). ([2f0c72c](https://github.com/jscott3201/rusty-bacnet/commit/2f0c72c3e230f65819f7e38e8761b950b8121dc3))

- **Wire:** with isolated ports, a message from one for a network behind
  another draws reject reason 1 and no search, and an I-Am-Router or routing
  table update from an isolated port can't move a route the router has
  through another port; such an I-Am-Router isn't relayed (#2684). ([2f0c72c](https://github.com/jscott3201/rusty-bacnet/commit/2f0c72c3e230f65819f7e38e8761b950b8121dc3))

- A router can mark ports as isolated: it carries nothing between two isolated
  ports and hides each from the other in what it announces, answers and
  relays, while both still reach ordinary ports and the router's own
  application (#2684). ([2f0c72c](https://github.com/jscott3201/rusty-bacnet/commit/2f0c72c3e230f65819f7e38e8761b950b8121dc3))

- **Python API:** shared endpoints serve Analog, Binary and Multi-state Inputs, Outputs and Values, with an initial `present_value`. On a commandable point it sets Relinquish_Default and the priority array starts empty (#2688). ([d97b759](https://github.com/jscott3201/rusty-bacnet/commit/d97b759a15542efe73f2489ab9fca2e0c34c3d90))

- **Rust API:** `NetworkPortEntry::object_name` in `bacnet-objects` is public (#2688). ([d97b759](https://github.com/jscott3201/rusty-bacnet/commit/d97b759a15542efe73f2489ab9fca2e0c34c3d90))

- **Router discovery.** Ask one router alone with Python's `discover_routers(router=...)`, the CLI's `whois-router --router ADDRESS` or Rust's `discover_routers_directed`, keeping only its own answers (#2689). ([2c4a9d1](https://github.com/jscott3201/rusty-bacnet/commit/2c4a9d14ed7d96a02ba36259c4fa8cc11c338981))

- **Python API:** whole reads of a Network Port's BBMD_Broadcast_Distribution_Table and BBMD_Foreign_Device_Table are tagged `bdt` and `fdt`, each entry a mapping whose address text matches `read_bdt()` and `read_fdt()` for IPv4. The CLI, TUI and MCP show both tables decoded too (#2690). ([8771c9a](https://github.com/jscott3201/rusty-bacnet/commit/8771c9a26b174642a1996d4b210acbfe23cb994a))

- **Rust API:** `bacnet_transport::bip::LoopbackBroadcastRefused` identifies a broadcast refused on a loopback interface, and `SendCounters::loopback_limited_broadcast` counts them (#2691). ([79166e1](https://github.com/jscott3201/rusty-bacnet/commit/79166e1d35a01dba0595680dacb1d42602e076de))

- TUI/CLI: an SC profile asks for unlimited hub recovery with
  `reconnect_max_retries = "unlimited"`; the connection view shows the rounds
  and `0` as no recovery, and a reconnect value out of range is a profile
  error naming its key (#2708). ([fec92d7](https://github.com/jscott3201/rusty-bacnet/commit/fec92d78fb7d8f59c96b37e931a87b3491d7daf6))

- **Python API:** `RoutedTarget(..., one_station=True)` marks the address
  one station; without it a call to a `RoutedTarget` whose address is a
  broadcast or group on its network, such as `b"\xff"`, raises `BacnetError`
  before anything is sent or looked up (#2709, #2738). ([9075ee3](https://github.com/jscott3201/rusty-bacnet/commit/9075ee31e1323d9d8c2e5524a54170180590e248))

- **Rust API:** `Station::one_station()` marks a remote station's address one
  station, the way past the broadcast forms `bacnet_npdu::RemoteBroadcast`
  names for a station that is at one, such as ARCNET's 255; `Station`'s remote
  variants carry a `one_station` field (#2709, #2738). ([9075ee3](https://github.com/jscott3201/rusty-bacnet/commit/9075ee31e1323d9d8c2e5524a54170180590e248))

- **Rust API:** `bacnet_transport::bbmd_lookup::is_bbmd_host_name` is the host-name rule a typed BBMD target follows (RFC 1123 labels, not digits and dots alone); `ForeignBbmd` parsing and the Python BDT row builder share it (#2710). ([eaafade](https://github.com/jscott3201/rusty-bacnet/commit/eaafadee389fa0e3665d7c8db321ab3c555e2c0a))

- **Python API:** `PropertyValue.bdt(rows)` builds a Network Port's BBMD_Broadcast_Distribution_Table from rows in the form a read gives, encoded with the stack's codec and checked row by row, so a 2020 BBMD's table can be changed with WriteProperty (#2710). ([eaafade](https://github.com/jscott3201/rusty-bacnet/commit/eaafadee389fa0e3665d7c8db321ab3c555e2c0a))

- `bacnet-router-core` asks its host about a routing-table query that
  carries an SNET, as `ControlClass::InitQuery`, so a host can refuse or
  limit answers sent toward another network. A host that allows every class
  answers as before, and a query with no SNET is never asked about (#2715). ([8a513c1](https://github.com/jscott3201/rusty-bacnet/commit/8a513c1ecd060e0612da3ff2c4e4063dd6c23e47))

- **Python API:** `BipRouterPort(..., isolated=True)` keeps a router port
  apart from the router's other isolated ports, as `RouterPort::isolated`
  does in Rust; `port.isolated` reads it back and the repr shows it. The
  default, `False`, routes as before (#2716). ([8a513c1](https://github.com/jscott3201/rusty-bacnet/commit/8a513c1ecd060e0612da3ff2c4e4063dd6c23e47))

- `accept_complex_ack_for_simple_services` (`ClientConfig`, every client
  builder, `SessionConfig`, Python `BACnetClient`; off by default) takes a
  Complex-ACK for a write-like service as success, for a device in the
  field that answers so (#2721). ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- `BACnetClient::with_data_attributes` gives a view whose confirmed
  requests carry those data attributes (BACnet/SC header data options) on
  every frame, retries and segments included, as the endpoint's removed
  requester's reads took them (#2723). ([8a56fbb](https://github.com/jscott3201/rusty-bacnet/commit/8a56fbbecee2cb23ea1fe0ad5b210c9e4749a344))

- **Rust API:** `Station::RoutedViaLocalBroadcast`
  (`Station::routed_via_local_broadcast`) sends a confirmed request to a
  station on another network by one broadcast on the link while no router to
  it is known, as the endpoint's removed requester did (#2723). ([8a56fbb](https://github.com/jscott3201/rusty-bacnet/commit/8a56fbbecee2cb23ea1fe0ad5b210c9e4749a344))

- `bacnet_ops` sorts a router's network reject as `Unreachable`, and a
  following `Device` then looks for its device again; the CLI and TUI show
  the reject decoded, and MCP reads return a `network-reject` error naming
  the router, network and reason (#2724). ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- **Python API:** a request to a `RoutedTarget` that its router refuses raises
  the new `BacnetNetworkRejectError`, with `router` and `reached_device`
  attributes (#2724). ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- A routed request that times out after its router said it was busy ends
  with `Error::RouterBusyTimeout`, still a timeout everywhere, naming the
  router and network; Python timeouts gain `busy_router` and
  `busy_network`, MCP timeouts `router_busy` (#2724). ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- **Python API:** `BACnetRouter` takes the keyword-only router options
  `remote_table_updates`, `next_hop_rejects` and `control_policy`, and
  `await router.counters()` returns the router's counts by name, the
  isolation counts and wire-control decisions among them (#2725). ([e1d6e3c](https://github.com/jscott3201/rusty-bacnet/commit/e1d6e3c6c9fc8d6681d75045db90c7fa7a2de5a6))

- TUI: `:path-limit DEVICE SIZE` (and `DEVICE clear`) sets the limit of the
  routed path to a device of the device table, or `.` for the selected one; a
  device on this network is refused, and the browser's hint offers this form
  first (#2726). ([fec92d7](https://github.com/jscott3201/rusty-bacnet/commit/fec92d78fb7d8f59c96b37e931a87b3491d7daf6))

- The server builders' `device_storage_path` and the endpoint session's
  `with_device_storage_path` keep what peers write to the Device they build,
  a Description and with `clock_zone_writable` the zone, in a file that
  survives a restart (#2730). ([0c1095e](https://github.com/jscott3201/rusty-bacnet/commit/0c1095eca2bbb5e8966ef620b51619eb3f2c1248))

- **Python API:** `BACnetServer`, `BipEndpoint`, `ScEndpoint` and
  `MstpEndpoint` take `device_storage_path`: the Device keeps a written
  Description, and with `clock_zone_writable` a written zone, in that file
  and serves it again after a restart (#2730). ([0c1095e](https://github.com/jscott3201/rusty-bacnet/commit/0c1095eca2bbb5e8966ef620b51619eb3f2c1248))

- **Rust API:** `DeviceBinding::one_station()` and an endpoint session's
  `with_source_audit_routed_one_station_binding` mark a routed binding one
  station, so the server's confirmed notifications, writes and audit records
  reach a device at such an address (#2738). ([9075ee3](https://github.com/jscott3201/rusty-bacnet/commit/9075ee31e1323d9d8c2e5524a54170180590e248))

- **Wire:** an address marked one station takes a confirmed request at the
  one octet `0xFF` (ARCNET's station 255) and at two octets starting `0x00`
  or `0xFF` (a gateway's virtual station), but not `0x0000` or `0xFFFF`; the
  mark only lifts, and refusing an unmarked one names it (#2738). ([9075ee3](https://github.com/jscott3201/rusty-bacnet/commit/9075ee31e1323d9d8c2e5524a54170180590e248))

- **Python API:** an endpoint's `audit_device_bindings` takes a
  `RoutedTarget` with no router as a routed binding, the form that can mark
  its address `one_station=True` so a confirmed Reporter reaches it (#2738). ([9075ee3](https://github.com/jscott3201/rusty-bacnet/commit/9075ee31e1323d9d8c2e5524a54170180590e248))

- **Python API:** an endpoint's routed Device binding text takes `":one-station"` (`"5:0xFF:one-station"`), as `RoutedTarget(..., one_station=True)` does, and `BACnetClient.device()` takes it too (#2738). ([5034051](https://github.com/jscott3201/rusty-bacnet/commit/5034051822f2227bab3ea4757586018573fb01b2))

- The CLI and the MCP tools take `5:0xFF:one-station` or `9:0x0012:one-station`, a routed station whose MAC looks like a broadcast or group address; the write ledger and audit print it back, and the suffix is refused where it lifts nothing (#2738). ([5034051](https://github.com/jscott3201/rusty-bacnet/commit/5034051822f2227bab3ea4757586018573fb01b2))

- `ObjectDatabase::check_addable` gives every refusal `add` would give, without taking the object, for a caller that can't rebuild an object it hands over (#2752). ([63d6e51](https://github.com/jscott3201/rusty-bacnet/commit/63d6e51fddf5e83e00c58a2f3fe669bb5c817776))

- `ObjectDatabase::into_objects` takes every object out in Object_List order without retiring it, to move a database that never served into another (#2752). ([63d6e51](https://github.com/jscott3201/rusty-bacnet/commit/63d6e51fddf5e83e00c58a2f3fe669bb5c817776))

- An inventory with settings (`bacnet inventory --settings`, the 223 export's `point_list_options`) reads a Binary Input's and Output's Polarity, shown as `normal` or `reverse`, so a point list with a REVERSE point round-trips through the export (#2760). ([47e60c5](https://github.com/jscott3201/rusty-bacnet/commit/47e60c521691f4cd66565ff2a63644f04a91a0d0))

- `EndpointSession::can_start` tells a refused start the session can be corrected and retried from one that ended it, and `bacnet_endpoint::StartError` re-exports the error the endpoint builders and start return (#2766). ([68c642b](https://github.com/jscott3201/rusty-bacnet/commit/68c642b6bcbe84816bda100f071a07c5c6b3771c))

- **MCP:** the tool `bacnet_inventory` lists a device's objects as point
  records, the fields `bacnet inventory --json` prints with device text
  enveloped, values, settings and details on request, a page a call, 16
  objects a request ([docs](docs/mcp.md#device-inventory), #2779, #2785). ([3e336cb](https://github.com/jscott3201/rusty-bacnet/commit/3e336cbab321cebde51f570131a13c249e8278a1))

- `bacnet-ops`: `Device::point_records` reads the inventory's records of the objects named, in
  its batches and order; `Device::point_batch` says how many one request reads, and
  `Client::rpm_limit` the smaller request size a device was found to answer (#2785). ([ea9f3d7](https://github.com/jscott3201/rusty-bacnet/commit/ea9f3d728099e928b715a4a573c6ef6506a8e6a3))

- **CLI:** `subscribe --json` and a live `capture --json` mark a gap in
  their stream with a `missed` line counting the notifications or packets
  lost while the command fell behind; stderr notes it in every format
  (#2787). ([e2de6d6](https://github.com/jscott3201/rusty-bacnet/commit/e2de6d6a21807b7f0cfab6592b888d23ca5a3647))

- A watch made through a handle that follows a device instance now follows
  the device to a new address, the same point throughout, once the hub's own
  reads find it there and its old address no longer answers as it; updates
  say where a point is watched now and how often it moved (#2795). ([ccc0851](https://github.com/jscott3201/rusty-bacnet/commit/ccc0851d5372c98ae55a2f18bbae47c6c4087e5f))

- **Python API:** a watch of a handle made from an instance follows its device
  to a new address (`Watch.follows`, `WatchUpdate.instance`,
  `WatchUpdate.moved`: a `WatchMove` with `from_`, `to`, `timestamp`,
  `count`); a write through such a handle not confirmed there raises
  `BacnetLookupError` (#2795). ([ccc0851](https://github.com/jscott3201/rusty-bacnet/commit/ccc0851d5372c98ae55a2f18bbae47c6c4087e5f))

- **Rust API:** `NetworkLayer::enable_network_control_receiver_counting_drops`
  gives the raw control receiver with a count of the controls its queue
  turned away, so a consumer waiting on an answer can tell one may be lost
  (#2823). ([c548c40](https://github.com/jscott3201/rusty-bacnet/commit/c548c4095f774e2ef8b3aacbbab8aaafa5c0a4db))

- **Rust API:** `BACnetClient::device_table_full` says whether the discovery
  table is full (4,096 addresses), when it drops an I-Am from an address it
  holds no row for (#2824). ([ab2847c](https://github.com/jscott3201/rusty-bacnet/commit/ab2847c343cc2e90bcc80b1586c7ff5f510e6e3d))

- **Python API:** `BacnetLookupError.answer` and `answer_instance` say what the
  address asked did (silent, another device, no such Device object, a
  refusal), and MCP refusals list the claimed addresses as `claims`, each
  marked unconfirmed (#2824). ([ab2847c](https://github.com/jscott3201/rusty-bacnet/commit/ab2847c343cc2e90bcc80b1586c7ff5f510e6e3d))

- **Python API:** `BACnetServer::device_binding_conflicts()`, and
  `BACnetServer.device_binding_conflicts()` in Python, count the server's
  Who-Is for a device that two or more stations answered, so none was bound
  or moved to (#2825). ([ea8d51b](https://github.com/jscott3201/rusty-bacnet/commit/ea8d51b8ebe0cc0f6bc36912ac6c40fccfda0387))

- **Rust API, Python API:** `network_number_disagreements` counts the
  network-number answer windows that decided nothing because the answers
  disagreed or may have, on `BACnetClient`, ops `RoutedPaths`, the CLI
  summary, MCP `bacnet://session` and Python (#2826). ([87072a0](https://github.com/jscott3201/rusty-bacnet/commit/87072a0bb51ecbc2fbb0dd2e18be2390dd71e6d2))

- `bacnet_npdu::Npdu::decode_inline`, the same decode always inlined; the
  router core's receive path uses it, so another caller of `Npdu::decode`
  no longer moves the decode of every received frame out of line (#2829). ([4ade571](https://github.com/jscott3201/rusty-bacnet/commit/4ade571740ab4cdbe54417cbf171db3b86c4cf7c))

- `OutboundTransactionCoordinator::route_through` records where a routed
  lease's attempt went, so only an answer from that station completes it, and
  `off_path_answers` counts the rest (#2831). ([8414667](https://github.com/jscott3201/rusty-bacnet/commit/8414667354cc234c7eaa7e7a3dabfc36e51fcb0e))

- **Rust API, Python API:** the routed-path summaries count answers refused
  for the path they came by: `RoutedPaths::off_path_answer_drops` in
  `bacnet-ops`, the CLI summary, MCP `bacnet://session`, and Python
  `BACnetClient.off_path_answer_drops()` (#2831). ([4ade571](https://github.com/jscott3201/rusty-bacnet/commit/4ade571740ab4cdbe54417cbf171db3b86c4cf7c))

- `bacnet-network` gains `router_checks`, the rule the client changes a
  device's router by, and `router_learning`, the server's and endpoint's
  router store and checks driven by the same rule (#2831). ([8414667](https://github.com/jscott3201/rusty-bacnet/commit/8414667354cc234c7eaa7e7a3dabfc36e51fcb0e))

- `ObjectDatabase::is_served` says whether a server or an endpoint serves
  the database, which is when its claimed Protocol_Revision is fixed; and
  `ChannelObject::set_protocol_revision` tells a Channel inside an
  application's own wrapper type the claim (#2846). ([a7ac62e](https://github.com/jscott3201/rusty-bacnet/commit/a7ac62e9604ba613abc948a3e5951df6514e359b))

- **Rust API:** `TransportPort::attached_data_links` names the data links of
  a router's ports on its application port, so a device hosted on a router
  with a BACnet/SC port is held to that link's Protocol_Revision limit; a
  transport wrapper forwards it (#2846). ([a7ac62e](https://github.com/jscott3201/rusty-bacnet/commit/a7ac62e9604ba613abc948a3e5951df6514e359b))

- **Python API:** `BACnetServer` and the three endpoints take a keyword-only
  `protocol_revision` (22, the default, 23 or 24) and have a
  `protocol_revision` property; an `add_*` call for something newer than the
  claim raises `ValueError` naming the revision to claim (#2847). ([a7ac62e](https://github.com/jscott3201/rusty-bacnet/commit/a7ac62e9604ba613abc948a3e5951df6514e359b))

- Test-only: fuzz targets for the NPDU decoder, the router core's
  network-message payloads and its engine, BACnet/SC messages with their
  receive-admission checks, and Ethernet LLC frames, each checked against
  its own reading of the wire layout (#2851). ([959df6d](https://github.com/jscott3201/rusty-bacnet/commit/959df6d619db0b0079c46eb734f5c2d7a24981f7))

- **Rust API:** `ScNodeTlsConfig::with_hub_name_check` and
  `with_hub_key_pins` (`ScHubNameCheck`, `ScHubKeyPins`, `ScKeyPin`), the
  `KeyNotPinned` refusal, `ScTlsSession::peer_name()` and `key_pin()`, and
  the PICS rows for both; `bacnet-ops` re-exports the types (#2855). ([7687266](https://github.com/jscott3201/rusty-bacnet/commit/7687266760449726093d3c94bdc70b387e43e027))

- **CLI:** `--sc-hub-name-check required|off`, a repeatable
  `--sc-hub-key-pin` and the profile keys `hub_name_check` and
  `hub_key_pins`, refused off BACnet/SC as `--sc-key-exchange` is;
  `sc-check` prints each certificate's `spki_sha256` (#2855). ([7687266](https://github.com/jscott3201/rusty-bacnet/commit/7687266760449726093d3c94bdc70b387e43e027))

- **Python API:** `sc_hub_name_check` (`"required"` or `"off"`) and
  `sc_hub_key_pins` on `BACnetClient`, `BACnetServer` and `ScEndpoint`,
  refused off BACnet/SC; the TLS report carries `peer_name` and `key_pin`;
  `ScInspectedCertificate.spki_sha256` gives a certificate's key pin (#2855). ([7687266](https://github.com/jscott3201/rusty-bacnet/commit/7687266760449726093d3c94bdc70b387e43e027))

- **TUI and MCP:** the preview asks to confirm a hub name check turned off,
  the doctor explains a name or pin miss and where to take a pin from, and
  an MCP server takes both settings from its profile, a change to either
  authorized again (#2855). ([7687266](https://github.com/jscott3201/rusty-bacnet/commit/7687266760449726093d3c94bdc70b387e43e027))

- **PICS:** a BACnet/SC device declares, for its node and hub roles, the TLS
  suites, signature schemes and key exchanges it supports beyond the required
  profile, read back from its own TLS configuration
  (`ScNodeTlsConfig::algorithms()`, `PicsConfig::sc_tls`), with each policy (#2871). ([8c6188d](https://github.com/jscott3201/rusty-bacnet/commit/8c6188de9b6961051e11666ec09cbb82bd97b9ed))

- **Rust API:** `ScKeyExchangePolicy` (`PreferHybrid` by default,
  `ClassicalOnly`, `HybridRequired`) with `with_key_exchange_policy` on
  `ScNodeTlsConfig` and `ScHubTlsConfig`. Link and hub status report the
  policy and group, and a refusal is `ScTlsFailure::KeyExchange` (#2871). ([ffe47a1](https://github.com/jscott3201/rusty-bacnet/commit/ffe47a1e1c2319d0f138291410804bb272108efa))

- **Rust API:** `ScTlsSession::key_exchange_fips_fallback()` says a session's `ClassicalOnly` came from a configured `PreferHybrid` that the FIPS guard lowered; `ScTlsReport` carries it as `key_exchange_fips_fallback` beside a note naming the configured policy, on every surface (#2871). ([d20fe02](https://github.com/jscott3201/rusty-bacnet/commit/d20fe0229b22f1eeaf5ce856bb2920072e4a0753))

- **Rust API:** each BACnet/SC TLS connection reports what it negotiated as
  an `ScTlsSession`: group, version, suite and the peer leaf's algorithms
  (not the path above it). A node reads `ScTransport::tls_session()`; a hub
  lists `ScHub::sessions()` and counts hybrid and classical clients (#2871). ([8c6188d](https://github.com/jscott3201/rusty-bacnet/commit/8c6188de9b6961051e11666ec09cbb82bd97b9ed))

- **CLI:** `--sc-key-exchange <prefer-hybrid|classical-only|hybrid-required>` sets the BACnet/SC key-exchange policy, refused off BACnet/SC; `-v` logs what the hub connection negotiated, and a refusal prints a hint. `sc-check` names each algorithm beside its OID, one with no name as `OID x` (#2871). ([d20fe02](https://github.com/jscott3201/rusty-bacnet/commit/d20fe0229b22f1eeaf5ce856bb2920072e4a0753))

- **MCP:** on a BACnet/SC profile `bacnet://session` gains `transport_security`: the hub in use, the key-exchange policy and what the TLS handshake negotiated, under the same names as the CLI and Python. Read-only (#2871). ([d20fe02](https://github.com/jscott3201/rusty-bacnet/commit/d20fe0229b22f1eeaf5ce856bb2920072e4a0753))

- **Rust API:** `bacnet_ops::sc_report` is the one decoded presentation of a
  BACnet/SC TLS session (`ScTlsReport`, `ScLinkReport`, `key_exchange_hint`),
  each with `authentication_policy` and a note, as
  `ScTlsAlgorithms::authentication_policy()` has; `Client::sc_link()` reads
  the link (#2871, #2872). ([d20fe02](https://github.com/jscott3201/rusty-bacnet/commit/d20fe0229b22f1eeaf5ce856bb2920072e4a0753))

- **Python API:** `sc_key_exchange=` on `BACnetClient` and `BACnetServer` (SC only; `None` is `prefer-hybrid`) and on `ScEndpoint`, `key_exchange=` on `ScHub`; a refused dial raises with `sc_key_exchange_failure`, and a refused reconnect's `ScEvent.key_exchange_failure` holds the same cause (#2871). ([d20fe02](https://github.com/jscott3201/rusty-bacnet/commit/d20fe0229b22f1eeaf5ce856bb2920072e4a0753))

- **Python API:** `ScPeerInfo.tls`, the negotiated TLS session with `key_exchange_fips_fallback`, and key-exchange getters; `ScHub.sessions()`; and in `ScHub.status()` the policy, hybrid and classical session counts and `outcomes.key_exchange_refusals` (#2871). ([d20fe02](https://github.com/jscott3201/rusty-bacnet/commit/d20fe0229b22f1eeaf5ce856bb2920072e4a0753))

- **TUI:** an SC profile takes `key_exchange` in its `[sc]` table; the SC screen leads its hub view with the negotiated TLS version, suite, group, handshake, policy and leaf algorithms, the connection view shows the policy, and the doctor explains a key-exchange refusal (#2871). ([d20fe02](https://github.com/jscott3201/rusty-bacnet/commit/d20fe0229b22f1eeaf5ce856bb2920072e4a0753))

- **Rust API:** `ScNodeTlsConfig::own_chain_acceptance` asks the TLS
  library's client and server certificate verifiers, under an authentication
  policy, whether they take the configuration's own chain against its own
  trusted CAs (`ScChainAcceptance`, `ScChainRefusal`) (#2872). ([6c67394](https://github.com/jscott3201/rusty-bacnet/commit/6c673945f3e9e937c4af90fbc07765dc7c946b51))

- **Rust API:** `ScAuthenticationPolicy` (`AnySupported` by default, opt-in
  `MlDsaRequired`) with `with_authentication_policy` on `ScNodeTlsConfig` and
  `ScHubTlsConfig`: ML-DSA-65 and ML-DSA-87 certificates only, with
  `HybridRequired`. A refusal is `ScTlsFailure::Authentication` (#2872). ([9d47727](https://github.com/jscott3201/rusty-bacnet/commit/9d477275c031eb3a1852baa1388a60f1135431c8))

- **CLI:** `--sc-authentication any-supported|ml-dsa-required`, refused where
  it does nothing, or the profile key `authentication` sets the SC
  authentication policy (`connection.authentication_policy` in `sc-check
  --connect` JSON); `ml-dsa-required` needs `--sc-key-exchange
  hybrid-required` (#2872). ([6c67394](https://github.com/jscott3201/rusty-bacnet/commit/6c673945f3e9e937c4af90fbc07765dc7c946b51))

- **MCP:** a profile's `authentication` policy is part of the transport an
  MCP consent covers, `bacnet mcp` refuses `--sc-authentication`, and
  `transport_security` reports `authentication_policy` with its note
  (#2872). ([6c67394](https://github.com/jscott3201/rusty-bacnet/commit/6c673945f3e9e937c4af90fbc07765dc7c946b51))

- **PICS:** the BACnet/SC TLS section has an "Authentication policy" row
  and, under `ml-dsa-required`, says the device signs with and verifies
  ML-DSA alone; under the default it says ML-DSA is verified beside the
  classical schemes (#2872). ([6c67394](https://github.com/jscott3201/rusty-bacnet/commit/6c673945f3e9e937c4af90fbc07765dc7c946b51))

- **Python API:** `sc_authentication=` on `BACnetClient`, `BACnetServer` and
  `ScEndpoint` and `authentication=` on `ScHub`; a bad name or a pairing
  without `"hybrid-required"` raises `ValueError`. Peer info, the `tls` dict
  and hub status report the policy and `authentication_refusals` (#2872). ([6c67394](https://github.com/jscott3201/rusty-bacnet/commit/6c673945f3e9e937c4af90fbc07765dc7c946b51))

- **CLI:** `bacnet sc-check --sc-authentication ml-dsa-required` checks the
  CA file, the chain and the key against the policy, and `docs/sc-check.md`
  has an OpenSSL recipe for an ML-DSA site. The connection doctor has hints
  for an authentication refusal and an oversized hub chain (#2872). ([6c67394](https://github.com/jscott3201/rusty-bacnet/commit/6c673945f3e9e937c4af90fbc07765dc7c946b51))

- **CLI:** with `--sc-authentication`, `bacnet sc-check` has the TLS library
  verify the chain against the CA file under the policy:
  `authentication.accepted` or `authentication.not_accepted`, with its
  reason. After a verdict, the JSON `unassessed` list leaves out
  `certificate_path` (#2872). ([6c67394](https://github.com/jscott3201/rusty-bacnet/commit/6c673945f3e9e937c4af90fbc07765dc7c946b51))

- **TUI:** the BACnet/SC profile editor has an "Auth policy" field, checked
  as the flag is, and the profile preview and the Hub connection view show
  the authentication policy a connection runs under (#2872). ([6c67394](https://github.com/jscott3201/rusty-bacnet/commit/6c673945f3e9e937c4af90fbc07765dc7c946b51))

- **CLI:** `bacnet sc-check` warns (`algorithm.beyond_required_profile`) on an
  identity leaf or CA off P-256 and SHA-256, which a peer with only the
  BACnet/SC required profile cannot verify; before a dial it is a notice. The
  lab recipe in `docs/sc-check.md` adds P-384 and RSA-3072 sites (#2873). ([d287cda](https://github.com/jscott3201/rusty-bacnet/commit/d287cda64b9ace313cf833ceb9c520c1ebc3216b))

- The README explains BACnet/SC's cryptography in plain language, and a new
  website page and a dated implementation note cover its post-quantum key
  exchange: what it protects, what it does not, and how to see what a
  connection negotiated (#2883). ([d7d9cf0](https://github.com/jscott3201/rusty-bacnet/commit/d7d9cf0a36a1cbcaf898222b7b33f92be439a97e))

- `DirectListener::sessions()` lists what each peer a BACnet/SC direct
  listener accepted negotiated, ordered by VMAC and bounded by its
  accepted-peer limit, as `ScHub::sessions()` does for a hub's clients
  (#2887). ([9f8eb76](https://github.com/jscott3201/rusty-bacnet/commit/9f8eb761fae31d37bec81318c43352d3906c9369))

- A BACnet/SC hub counts the WebSocket upgrades it refuses, a request without
  its subprotocol or one that is not a valid upgrade, in
  `ScHubOutcomeCounts::websocket_upgrade_refusals`, apart from timeouts
  (#2888). ([a46bdca](https://github.com/jscott3201/rusty-bacnet/commit/a46bdcaba3410ac35ab90727e8d492c71f3d4d77))

- **Python API:** `ScHub.status()` outcomes gain
  `websocket_upgrade_refusals`, the WebSocket upgrades the hub refused
  (#2888). ([a46bdca](https://github.com/jscott3201/rusty-bacnet/commit/a46bdcaba3410ac35ab90727e8d492c71f3d4d77))

- **CLI:** `bacnet sc-check --connect` dials the hub once after an inventory without errors and reports what TLS negotiated, or the failed phase with the TUI doctor's hint, in text or in the JSON document's new `connection` object (null without it); a failed dial or setup exits 5 (#2889). ([5eedd0f](https://github.com/jscott3201/rusty-bacnet/commit/5eedd0fc879ea87ddfa601857d2817b2062f7f54))

- **CLI:** `--sc-peer-chain-limit <1-16>` and a TUI profile's `peer_chain_limit` set how many certificates the hub may present (default 4), refused off BACnet/SC as `--sc-key-exchange` is; the TUI's connection view shows it and the doctor names both (#2889). ([5eedd0f](https://github.com/jscott3201/rusty-bacnet/commit/5eedd0fc879ea87ddfa601857d2817b2062f7f54))

- **MCP:** an MCP server dials with its BACnet/SC profile's `peer_chain_limit`, a change to which is authorized again; `bacnet mcp` refuses `--sc-peer-chain-limit`, naming the key. `bacnet-ops` re-exports `ScPeerChainLimit` beside the key-exchange types (#2889). ([5eedd0f](https://github.com/jscott3201/rusty-bacnet/commit/5eedd0fc879ea87ddfa601857d2817b2062f7f54))

- **Python API:** a BACnet/SC dial refused for the peer's chain length raises
  `BacnetTransportError` with `sc_peer_chain_refusal`, a dict of `presented`
  and `limit`; a refused reconnect has it as `ScEvent.peer_chain_refusal`
  (#2889). ([a7eaa77](https://github.com/jscott3201/rusty-bacnet/commit/a7eaa7728fece5bcbb77f46bf22ba3841c349e15))

- **Python API:** `BACnetServer.sc_peer_info()` and `ScEndpoint.sc_peer_info()`
  read the BACnet/SC hub connection the server or endpoint dialled, as
  `BACnetClient.sc_peer_info()` does: an `ScPeerInfo`, or `None` while the
  link is down (#2889). ([a7eaa77](https://github.com/jscott3201/rusty-bacnet/commit/a7eaa7728fece5bcbb77f46bf22ba3841c349e15))

- **CLI:** `bacnet sc-check` and the pre-dial check warn
  (`chain.over_default_limit`) on a certificate file of more than 4
  certificates. The TUI's doctor names the count and limit of a hub chain
  over this node's limit, and says a hub's `BadCertificate` refusal may mean
  a chain too long (#2891). ([9f8eb76](https://github.com/jscott3201/rusty-bacnet/commit/9f8eb761fae31d37bec81318c43352d3906c9369))

- **Python API:** `peer_chain_limit=` on `ScHub` and `sc_peer_chain_limit=` on
  `ScEndpoint`, `BACnetClient` and `BACnetServer` (SC only; `None` is 4) set
  the peer chain limit, and `ScHub.status()` outcomes gain
  `peer_chain_refusals` (#2891). ([9f8eb76](https://github.com/jscott3201/rusty-bacnet/commit/9f8eb761fae31d37bec81318c43352d3906c9369))

- **Rust API:** `ScTlsSession::peer_chain_limit()` reports the peer chain
  limit a BACnet/SC connection was made under, kept with the connection, so
  a configuration changed later does not change it (#2902). ([479cc59](https://github.com/jscott3201/rusty-bacnet/commit/479cc59f7a4387eee8812e19ce4abd4f3c6a979a))

- **CLI:** the TUI's Hub connection view and `sc-check --connect` show the
  peer chain limit the connection was made under and the scheme the hub
  signed its handshake with; `sc-check --connect` names the configured
  limit in its heading only when the dial fails (#2902, #2904). ([479cc59](https://github.com/jscott3201/rusty-bacnet/commit/479cc59f7a4387eee8812e19ce4abd4f3c6a979a))

- **MCP:** `transport_security.tls` carries `peer_chain_limit`, the limit the
  hub connection was made under, and `peer_signature_scheme`, the scheme the
  hub signed its handshake with (#2902, #2904). ([479cc59](https://github.com/jscott3201/rusty-bacnet/commit/479cc59f7a4387eee8812e19ce4abd4f3c6a979a))

- **Python API:** the BACnet/SC TLS report, from `sc_peer_info()` and a hub's
  `sessions()`, carries `peer_chain_limit` and `peer_signature_scheme` (#2902,
  #2904). ([479cc59](https://github.com/jscott3201/rusty-bacnet/commit/479cc59f7a4387eee8812e19ce4abd4f3c6a979a))

- **TUI:** the BACnet/SC profile editor has "Key exchange" and "Chain
  limit" fields, checked as `--sc-key-exchange` and `--sc-peer-chain-limit`
  are; a change is authorized again for MCP. The editor shows one help line
  for the focused field, so its error still fits 80x24 (#2903). ([6c67394](https://github.com/jscott3201/rusty-bacnet/commit/6c673945f3e9e937c4af90fbc07765dc7c946b51))

- **Rust API:** `ScTlsSession::peer_signature_scheme()` reports the scheme
  the peer signed its BACnet/SC TLS handshake with, noted on both sides
  once the TLS library has verified that signature; `None` on a resumed
  session (#2904). ([479cc59](https://github.com/jscott3201/rusty-bacnet/commit/479cc59f7a4387eee8812e19ce4abd4f3c6a979a))

- **Python API:** `BACnetServer(max_segmented_responses_per_peer=8)` sets
  each peer's share of segmented responses, and `request_admission_counters()`
  gains `segmented_global_overloaded_total` and
  `segmented_peer_overloaded_total` (#2913). ([9decefe](https://github.com/jscott3201/rusty-bacnet/commit/9decefe00089eea525038538fd6c87b842bb0cd9))

- **Breaking (Rust API):** `RequestAdmissionPolicy` gains
  `max_segmented_responses_per_peer`, and `RequestAdmissionCounters` gains
  `segmented_global_overloaded_total` and `segmented_peer_overloaded_total`,
  the segmented responses refused at the server's cap and at a peer's share
  (#2913). ([9decefe](https://github.com/jscott3201/rusty-bacnet/commit/9decefe00089eea525038538fd6c87b842bb0cd9))

- **Python API:** `ScHub` takes `max_handshakes_per_source` (default 8,
  applied once half of `max_handshakes` are pending), and `status()` reports
  it and counts refusals in `outcomes["source_handshake_accept_drops"]`
  (#2914). ([dc3ada5](https://github.com/jscott3201/rusty-bacnet/commit/dc3ada504661e4076e7e30deea981a1fce08ecc9))

- **Breaking (Rust API):** `ScHubAdmissionLimits` gains
  `max_handshakes_per_source` and `new` takes it third; the direct listener
  sets its own with `DirectAcceptConfig::with_max_handshakes_per_source`, and
  hub refusals count in `source_handshake_accept_drops` (#2914). ([dc3ada5](https://github.com/jscott3201/rusty-bacnet/commit/dc3ada504661e4076e7e30deea981a1fce08ecc9))

- `bacnet control` and `bacnet reinit` take the device password from
  `--password-stdin`, or for `--password` with no value from
  `BACNET_PASSWORD` and else a prompt that doesn't echo, so it needn't sit in
  `ps` or shell history; with no flag none is sent (#2915). ([34c177c](https://github.com/jscott3201/rusty-bacnet/commit/34c177cb5b1c984fb63be700e4862eaf065f33b5))

- `ReadResultElement::encode_reference` and `encode_error` write a
  ReadPropertyMultiple result's property reference and its error, for a
  responder that encodes each value in place (#2918). ([7a452c5](https://github.com/jscott3201/rusty-bacnet/commit/7a452c5e649c12c45fc43c82048f3d35d3568952))

- **Rust API:** `BACnetObject::event_standing` (`EventStanding`) says whether an
  object can be in an event summary; `ObjectDatabase::event_walk` and
  `event_objects` give the objects a summary request reads, and `count_by_type`
  counts a type's objects (#2920). ([7722650](https://github.com/jscott3201/rusty-bacnet/commit/7722650711340e9785f7099489aee626f23b19ec))

- **SC reconnect (Rust and Python API):** `max_retries: None`
  (`ScReconnect(max_retries=None)` in Python) keeps recovering through a long
  hub outage, trying both hubs each round; it needs an initial delay of at
  least one second. ([5db8ea9](https://github.com/jscott3201/rusty-bacnet/commit/5db8ea9f095f7de880650e3665f9a855957e9d37))

### Changed

- **Python API:** a `BACnetClient` BBMD call (`read_bdt`, `write_bdt`,
  `read_fdt`, `delete_fdt_entry`, `register_foreign_device_bvlc`) that a stop
  cuts off after it went out raises `BacnetError` saying the table may have
  changed (#1833, #2612). ([e45a818](https://github.com/jscott3201/rusty-bacnet/commit/e45a818726c2a4dc5b14f36a7eb7bd692a7d01c8))

- **Breaking (Rust and Python API):** a confirmed request that a stop or a
  lost connection ends before an answer is the new `Error::RequestCutOff {
  sent }`, saying whether any may have gone out, where it was
  `Error::Encoding` text (an endpoint's: "endpoint shutdown"); so is Python's
  message (#1833). ([e45a818](https://github.com/jscott3201/rusty-bacnet/commit/e45a818726c2a4dc5b14f36a7eb7bd692a7d01c8))

- A client's source Audit records a request the client's own stop cut off
  after it may have gone out, with its outcome unknown, as it records one
  whose retry DeviceCommunicationControl withheld (#1833). ([e45a818](https://github.com/jscott3201/rusty-bacnet/commit/e45a818726c2a4dc5b14f36a7eb7bd692a7d01c8))

- **Breaking (Rust API):** a router application port's send after its router
  stopped fails with `Error::State` (`Closed`), so
  `OriginateFailure::from_error` returns `None` for it, where it returned
  `Some(OriginateFailure::Stopped)` (#1833). ([e45a818](https://github.com/jscott3201/rusty-bacnet/commit/e45a818726c2a4dc5b14f36a7eb7bd692a7d01c8))

- **Breaking (Rust API):** persisted state that can't be loaded or saved is
  the new `Error::Persistence(PersistenceError)`, an opaque error with a kind,
  in every build, instead of `Error::Encoding` or `OutOfRange` (#1833). ([fb0b4bb](https://github.com/jscott3201/rusty-bacnet/commit/fb0b4bb3cab5e402b1aa8414f676d781ebf6aa12))

- **Breaking (Rust API):** an endpoint send, or a server's audit forwarding,
  that this side's link didn't carry before its deadline is an
  `Error::Transport` of kind `TimedOut`, not `Error::Encoding` text and not
  the timeout that says a device gave no answer (#1833). ([e45a818](https://github.com/jscott3201/rusty-bacnet/commit/e45a818726c2a4dc5b14f36a7eb7bd692a7d01c8))

- **Breaking (Python API):** `BacnetStateError`, a `BacnetError` and a
  `RuntimeError` naming the lifecycle `state`, is raised for every state
  refusal: a stopped transport's send (was `BacnetTransportError`), a call in
  the wrong state (was a plain `RuntimeError`) and the rest (#1833, #2819). ([e45a818](https://github.com/jscott3201/rusty-bacnet/commit/e45a818726c2a4dc5b14f36a7eb7bd692a7d01c8))

- **Breaking (Rust API):** a send on a transport that isn't started or has
  stopped, and a second start, return `Error::State` instead of
  `Error::Transport`: the source Audit no longer counts such a send as
  attempted, and `bacnet-ops` treats it as a local failure, not an
  unreachable device (#1833). ([e45a818](https://github.com/jscott3201/rusty-bacnet/commit/e45a818726c2a4dc5b14f36a7eb7bd692a7d01c8))

- **Breaking (Rust API):** I/O failures the transports reported as
  `Error::Encoding` text (serial open, read and write, GPIO, RS-485 ioctl,
  entropy, an SC direct bind) are `Error::Transport` with the OS
  error kept; an SC dial whose TLS session has no peer certificate is a TLS
  error (#1833). ([8f7b9dd](https://github.com/jscott3201/rusty-bacnet/commit/8f7b9dd0274b2b56cc95432ecf1f8610dba2d8b5))

- **Breaking (Python API):** an MS/TP serial port that fails to open raises
  `BacnetTransportError` (an `OSError`) naming the port, not `RuntimeError`;
  other transport I/O failures raise it instead of `BacnetError`; a send too
  long for the link reads `send refused before transmission: …` (#1833). ([8f7b9dd](https://github.com/jscott3201/rusty-bacnet/commit/8f7b9dd0274b2b56cc95432ecf1f8610dba2d8b5))

- **Breaking (Rust API):** the CLI's option refusals, the Python bindings'
  own refusals and the test transport's injected failures use the typed
  variants; a test transport's scripted send failure is now
  `Error::Transport`, as a link's is, and CLI messages lose their leading
  `encoding error: ` (#1833). ([fb0b4bb](https://github.com/jscott3201/rusty-bacnet/commit/fb0b4bb3cab5e402b1aa8414f676d781ebf6aa12))

- **Breaking (Rust API):** refusals from the transport, network, endpoint,
  object, server and client crates are the new `Error::State`,
  `InvalidConfig`, `InvalidArgument`, `Unsupported`, `LimitReached` (and
  `Range`), by kind, not text; wire replies are unchanged (#1833). ([63ef9b4](https://github.com/jscott3201/rusty-bacnet/commit/63ef9b4064f1dd65faf56d4c50627926018584a9))

- **Python API:** refusals from the transports, endpoints, router, objects,
  server, client and saved state keep their exception types (lifecycle ones
  aside, now `BacnetStateError`), but their messages no longer start with
  `encoding error: `, nor some with `value out of range: ` (#1833). ([63ef9b4](https://github.com/jscott3201/rusty-bacnet/commit/63ef9b4064f1dd65faf56d4c50627926018584a9))

- **Python API:** `ScEndpoint.start()` now gives up a hub dial after
  `sc_connect_timeout_ms` (10 s by default), as `BACnetClient` does; before,
  it waited as long as the OS allowed (#1946). ([bb7749c](https://github.com/jscott3201/rusty-bacnet/commit/bb7749cf2af5d305ca86040968d10982b5116e5d))

- **Breaking (Rust API):** Durable Trend Logs, Trend Log Multiples and Event
  Logs keep the reporting settings a peer writes, saved before the write is
  answered; a saved one wins over its setter until `clear_written_reporting`
  drops it (#1952). ([d2e54f2](https://github.com/jscott3201/rusty-bacnet/commit/d2e54f26d8dab88876bbe573b319b89af0455e89))

- **Breaking (Rust API):** a colour object with storage keeps a written
  default, which wins over `set_default_color*` until `clear_written_default`
  drops it, so a zero default written over the network keeps the last value
  at the next start (#1956). ([be28d3d](https://github.com/jscott3201/rusty-bacnet/commit/be28d3d1280e3bb1a98092483ad4531a128c2c8e))

- A durable object's save thread now ends once the object has saved nothing
  for a while, and the next save starts another, so a device with many
  objects with storage no longer holds an idle thread for each (#1956). ([be28d3d](https://github.com/jscott3201/rusty-bacnet/commit/be28d3d1280e3bb1a98092483ad4531a128c2c8e))

- The client's dispatch loop polls its idle queues only when it has nothing else to do, and the device purge runs as a task of its own: about 760 fewer instructions per ReadProperty round trip in a release-like build (#1978). ([df5da9e](https://github.com/jscott3201/rusty-bacnet/commit/df5da9e6511ec35ed3fd1e1363eccb720a995bd9))

- The client and server copy peer addresses fewer times per request, about 520 fewer instructions per ReadProperty round trip in a release-like build, and the server builds each reply route once (#1978). ([03fb3bb](https://github.com/jscott3201/rusty-bacnet/commit/03fb3bbbf4c685643f4a9f24e36fe44f718d2d10))

- **Breaking (wire):** A BACnet/SC hub limits the network-layer messages each
  client certificate may have relayed, with the transports' limit and default
  (256 then 32 a second), so traffic it used to relay can be dropped; drops are
  silent and counted in `control_rate_drops` (#2034). ([a46bdca](https://github.com/jscott3201/rusty-bacnet/commit/a46bdcaba3410ac35ab90727e8d492c71f3d4d77))

- A damaged Audit Log snapshot slot (past a size or count cap, or holding a
  record that doesn't decode) now fails to load as damaged persisted state,
  and a record that won't encode is refused; Python still raises
  `BacnetError`, with new message text (#2047). ([b0009c1](https://github.com/jscott3201/rusty-bacnet/commit/b0009c1fd2e91c0799808ae4a45d0adc449b4ca4))

- Tags no write would take now fail to load as damaged persisted state, from a
  file or a custom backend. The colour, Notification Class, forwarder and
  Access Rights file backends refuse to save what they couldn't load: an
  out-of-range value, an over-long list or an oversized file (#2047). ([18ce6c5](https://github.com/jscott3201/rusty-bacnet/commit/18ce6c5f8e0ca9c70649f0152ec9cd7a1779e2e2))

- A durable log whose stored snapshot holds an invalid Start_Time, Stop_Time
  or reference now fails to open as damaged persisted state (`BacnetError` in
  Python) rather than VALUE_OUT_OF_RANGE (`BacnetProtocolError`) (#2047). ([6b36c77](https://github.com/jscott3201/rusty-bacnet/commit/6b36c779ea73fde3349c5f3a0a1acaed52b3f929))

- **Breaking (Rust API):** `bacnet_mcp::policy::PlanGrant` gains `authorized_unix`, `start_budget` and `budget_used`, for the write count kept in the workspace (#2159). ([91d1c2b](https://github.com/jscott3201/rusty-bacnet/commit/91d1c2b42ac5e2cdedfa413484a3b3ec2884fef0))

- **CI:** CodeQL code scanning runs from its own workflow and scans the
  library and binary code, leaving tests, benchmarks, examples and fuzz
  crates out (#2166). ([7953850](https://github.com/jscott3201/rusty-bacnet/commit/795385053609ad65afba9a99715abdae4541ca79))

- **Python API:** `BACnetServer`, `BipEndpoint`, `ScEndpoint` and
  `MstpEndpoint` raise `ValueError` at construction for a `device_instance`
  of 4194303 (#2171). ([a2075be](https://github.com/jscott3201/rusty-bacnet/commit/a2075bee72c3f0a19b89ad8ffcc27c0fdaafa95e))

- **Breaking (Rust API):** `ObjectDatabase::add` and `DeviceIdentity::new`
  refuse instance 4194303, which no object may have (#2171). ([a2075be](https://github.com/jscott3201/rusty-bacnet/commit/a2075bee72c3f0a19b89ad8ffcc27c0fdaafa95e))

- **Breaking (Rust API):** `BACnetObject::is_createable` is removed:
  createability belongs to the object type, answered by
  `ObjectTypeRegistry::creates`, and the PICS now lists every createable
  type, with or without an instance (#2172, #2173). ([931af80](https://github.com/jscott3201/rusty-bacnet/commit/931af80c99fbccd927d61385c9c9deaa05632714))

- **Wire:** CreateObject now builds Analog Value and the twelve value types
  from one constructor table that the PICS also reads. Analog Value, Integer
  Value, Positive Integer Value and Large Analog Value take Units at
  creation, as Analog Input and Output already did (#2172). ([931af80](https://github.com/jscott3201/rusty-bacnet/commit/931af80c99fbccd927d61385c9c9deaa05632714))

- **Breaking (Rust API):** `ServerConfig` has a new `object_types`
  field, an `ObjectTypeRegistry` holding the application's CreateObject
  constructors (#2173) and the types it keeps from deletion (#2179). ([931af80](https://github.com/jscott3201/rusty-bacnet/commit/931af80c99fbccd927d61385c9c9deaa05632714))

- **Breaking (Rust API):** each property metadata row now carries the
  property's datatype and shape, from a standard table in `bacnet-types`, and
  the server's list, ReadRange, NULL-write and local-reference handling reads
  it from the rows (#2177). ([f2e9bbf](https://github.com/jscott3201/rusty-bacnet/commit/f2e9bbf6b4842b0b296301179880afcec8da91fa))

- **Breaking (Rust API):** `BACnetObject` loses `is_writable_property`,
  `is_array_property` and `is_list_property`; free functions of the same
  names in `bacnet_objects::property_metadata` answer from the object's
  rows, and WriteProperty decodes a value by its row's value type (#2177). ([c921e47](https://github.com/jscott3201/rusty-bacnet/commit/c921e47e6eb0ea101b76e74fbfc433d6ee5bfa89))

- **Breaking (Rust API):** `bacnet_server::handlers` loses its ReadProperty,
  ReadPropertyMultiple, WriteProperty, WritePropertyMultiple and Who-Has
  handlers, and `ReadPropertyMultipleBudget` moves to
  `bacnet_device_core::read`: the server runs these services on
  `bacnet-device-core` (#2178). ([d1078b7](https://github.com/jscott3201/rusty-bacnet/commit/d1078b7e076aaf7e264172a2b8b5e5dada94eb4a))

- **Breaking (Rust API):** `BACnetObject`'s Audit Log hooks, the public
  `audit_log_storage_internal` and `audit_log_notification_sink_internal`
  among them, move behind a hidden `AuditLog` capability, and the Audit
  policy and Reporter hooks behind hidden accessors (#2179). ([f8b1e87](https://github.com/jscott3201/rusty-bacnet/commit/f8b1e8729cb2330bba03c6f707d83e4fc58a671d))

- `BACnetObject`'s hidden Averaging sample hook moves to a hidden
  `Timed::take_due_sample`, and the Pulse Converter input hooks leave the
  trait: the database counts the built-in Pulse Converter only, so a wrapped
  one is no longer judged or counted (#2179). ([f8b1e87](https://github.com/jscott3201/rusty-bacnet/commit/f8b1e8729cb2330bba03c6f707d83e4fc58a671d))

- A Calendar's state for a given day moves from the hidden
  `calendar_state_internal` hook to a hidden `CalendarState` capability lent
  through `calendar_state()`; its method is now `state_on` (#2179). ([f8d93e4](https://github.com/jscott3201/rusty-bacnet/commit/f8d93e471e7e5e211a0e2dc0fa7f175a51d1677f))

- **Breaking (Rust API):** `BACnetObject`'s COV hooks move to a public
  `CovReporting` capability lent through `cov()`, where `None` means the
  object takes no COV subscription. The unused `set_overridden` hook is
  removed (#2179). ([93676f2](https://github.com/jscott3201/rusty-bacnet/commit/93676f20fae7478faccfcfe161b576cf87397adb))

- **Breaking (Rust API):** `BACnetObject`'s `creation_only_properties`,
  `initialize_property` and `is_deleteable` move to the type: a new
  `Creatable` trait and the CreateObject table answer creation, and
  `ObjectTypeRegistry::deletes` answers deletion (#2179). ([7cba26e](https://github.com/jscott3201/rusty-bacnet/commit/7cba26e78ae639508ad7db55c0bff4a1e935f3be))

- **Breaking (Rust API):** `BACnetObject`'s reliability hooks move to a public
  `ReliabilityEval` capability lent through `reliability_eval()`, the Event
  Enrollment evaluator's hooks to a hidden `EnrollmentEval`, and the unused
  `set_event_state_internal` and `set_acked_transitions_internal` go (#2179). ([8c9a380](https://github.com/jscott3201/rusty-bacnet/commit/8c9a380c4c38444e02d2756205c84b53cf52746c))

- **Breaking (Rust API):** `BACnetObject`'s event-reporting hooks move to an
  `EventReporting` capability lent through `event_reporting()` and
  `event_reporting_mut()`. One `acknowledge_alarm` replaces the plain,
  correlated and detailed acknowledgment hooks (#2179). ([5054fea](https://github.com/jscott3201/rusty-bacnet/commit/5054feae6cadc919fd6cf61cbf8e54da9ab54b40))

- **Breaking (Rust API):** `BACnetObject::file_storage_internal` and
  `file_storage_internal_mut` are renamed `file_storage` and
  `file_storage_mut`; the hidden File configuration accessors drop
  `_internal` the same way (#2179). ([d73b32d](https://github.com/jscott3201/rusty-bacnet/commit/d73b32dfd1401695f12c31202be4271b444d91c8))

- **Breaking (Rust API):** `BACnetObject`'s local-input hooks become one
  `LocalInput` capability, lent through `local_input()` and taking a
  `LocalInputValue`; the Life Safety hooks become a `LifeSafety` capability
  lent through `life_safety()`. `AccessControlInput` is `#[non_exhaustive]`
  (#2179). ([2d6f9cf](https://github.com/jscott3201/rusty-bacnet/commit/2d6f9cfae7dae1de1b9aab1b91c226ac4a45e167))

- **Breaking (Rust API):** `BACnetObject`'s log hooks move behind a hidden
  `LogBuffer` capability lent through `log_buffer()`/`log_buffer_mut()`, and
  the Trend Log collecting and Event Log received-notification checks leave
  the trait; these hooks are not public API yet (#2179). ([d73b32d](https://github.com/jscott3201/rusty-bacnet/commit/d73b32dfd1401695f12c31202be4271b444d91c8))

- **Breaking (Rust API):** `BACnetObject`'s Schedule hooks, `tick_schedule`,
  `take_owed_schedule_writes`, `complete_schedule_write` and
  `retry_refusals_naming`, move to a public `ScheduleRunner` capability lent
  through `schedule_runner()` (#2179). ([f8d93e4](https://github.com/jscott3201/rusty-bacnet/commit/f8d93e471e7e5e211a0e2dc0fa7f175a51d1677f))

- `BACnetObject`'s hidden Staging and Command/Channel run hooks move behind
  two hidden capability accessors, `staging_source()` and
  `command_runner()`/`command_runner_mut()`; these hooks are not public API
  yet (#2179). ([ce6fa2f](https://github.com/jscott3201/rusty-bacnet/commit/ce6fa2f67bf1eff592d52575b7dca998c788e7b0))

- **Breaking (Rust API):** `BACnetObject`'s time and clock hooks move to a
  `Timed` capability that an object lends through `timed()`, and staged-write
  expiry moves to `DurableWrites::expire_staged`, so an object that only
  stages writes is no longer timed (#2179). ([f0e8b7a](https://github.com/jscott3201/rusty-bacnet/commit/f0e8b7a29ffe5c5791ad711a881426458843f404))

- **Breaking (Rust API):** `BACnetObject::property_metadata` is required. Rows
  alone drive the PICS, RPM ALL/REQUIRED/OPTIONAL and result index, the
  indexed-write gate (UNKNOWN_PROPERTY without a row) and the endpoint
  Device-write check; ReadProperty and WriteProperty still reach the object
  (#2181). ([127e17e](https://github.com/jscott3201/rusty-bacnet/commit/127e17ea6c0dc5c89a03edff517486321680c07a))

- The analog Input, Output and Value objects share one core for the
  properties every I/O object has; a firmware image holding all three is
  up to 2.8 KB of flash smaller, and nothing they serve or save changes
  (#2182). ([3743c82](https://github.com/jscott3201/rusty-bacnet/commit/3743c82cfc55787fde13449cfa52f61d0510c743))

- The binary Input, Output and Value objects move onto the I/O core the
  analog objects share; the firmware images holding both families are 344
  to 3,260 bytes of flash smaller, and nothing the objects serve or save
  changes (#2182). ([fe5632d](https://github.com/jscott3201/rusty-bacnet/commit/fe5632d4c2acc1c8c2450d6852631bdf628025fb))

- The multi-state Input, Output and Value objects move onto the I/O core
  the analog and binary objects share; the firmware image holding all nine
  is about 5.1 KB of flash smaller, the others move by under 200 bytes, and
  nothing the objects serve or save changes (#2182). ([ee25cd1](https://github.com/jscott3201/rusty-bacnet/commit/ee25cd10c2310788deb94e6f871e9070f4e3027e))

- `DeviceIdentity` writes the default Device and Network Port names
  (`device-<n>`, `port-<n>`) without `core::fmt`, so a no_std image that
  builds a Device database links no `core::fmt` (#2187). ([5c9e108](https://github.com/jscott3201/rusty-bacnet/commit/5c9e108e67b2598ca8310d908f15a06afd7f6c78))

- Network Port's B/IP, B/IPv6, BBMD, foreign-device, NAT and multicast rows
  keep their table's optional code and carry the condition that makes each
  required; ReadPropertyMultiple and the PICS return the same as before
  (#2191). ([13442db](https://github.com/jscott3201/rusty-bacnet/commit/13442db938dee45ca9fc2c91fad46fde4c15e75c))

- **Breaking (Rust API):** `BACnetObject` loses `property_list` and
  `required_properties`: the metadata rows are an object's only property
  list, and free functions in `bacnet_objects::property_metadata` derive
  Property_List, the required set and presence from them (#2197). ([349f531](https://github.com/jscott3201/rusty-bacnet/commit/349f5311c24fcab0019b6044fa0f941209ce28ef))

- `bacnet mcp serve` now exits with an error when a request's handler
  panics, after answering that request with an internal error, instead of
  leaving the agent waiting and serving on (#2203). ([ae61fde](https://github.com/jscott3201/rusty-bacnet/commit/ae61fde4fc8992fd0e1bb29211d3a016e405345f))

- Log and Audit Log snapshots save and load with fewer allocations and a table-driven checksum, and a log dropped before its first save commits without starting a writer thread (#2233). ([d364e96](https://github.com/jscott3201/rusty-bacnet/commit/d364e96f54b3211f04cd2b28a1c57af36333a075))

- **Breaking (Rust API):** `ScheduleWrite` is `#[non_exhaustive]`, built with
  `ScheduleWrite::new`, and gains a `relinquish` flag marking the NULLs that
  give up slots a Schedule held (#2264). ([065573e](https://github.com/jscott3201/rusty-bacnet/commit/065573e6a5091ae32b00059fb9db5a7a577bbaa2))

- **Wire:** A confirmed COV notification whose sends stall ends half a
  timeout after its retry cycle and holds its subscription off, as one whose
  retries ran out, so a stale retry can't follow a newer report (#2303). ([b0269c4](https://github.com/jscott3201/rusty-bacnet/commit/b0269c40211e2629eeaa2454e51e8b0d633d49a7))

- **Breaking (Rust API):** the COV subscription table, SubscribeCOV and
  SubscribeCOVProperty move into `bacnet-device-core`'s `cov` module, on
  `bacnet-time`, with `cov::evaluate` deciding what a change reports, so
  firmware can keep subscriptions; `bacnet-server` runs on it (#2303). ([b0269c4](https://github.com/jscott3201/rusty-bacnet/commit/b0269c40211e2629eeaa2454e51e8b0d633d49a7))

- **Wire:** A Time_Delay runs from the instant its condition began: a
  transition that a write seeds between the server's one-second sweeps goes
  out when its delay ends (within 100 ms of it), up to a second later than
  before, rather than at the next whole-second sweep (#2303). ([377a462](https://github.com/jscott3201/rusty-bacnet/commit/377a4622d71bd48d99dd12bf2a5ff14d23ee6807))

- **Breaking (Rust API):** `EventReporting`'s intrinsic evaluation and tick,
  and the detectors' `evaluate`, `probe` and `tick`, take a
  `bacnet_time::Instant`, and `next_due` says when a pending transition is due
  (#2303). ([377a462](https://github.com/jscott3201/rusty-bacnet/commit/377a4622d71bd48d99dd12bf2a5ff14d23ee6807))

- **Breaking (Rust API):** `bacnet-device-core` gains an `event-reporting`
  feature, on with `std`, whose `event` module holds intrinsic reporting's
  commit and sweep, distribution, AcknowledgeAlarm, GetEventInformation and
  the fault pass, moved from `bacnet-server`, which runs on them (#2303). ([7f52442](https://github.com/jscott3201/rusty-bacnet/commit/7f52442efc3dd808667925fa7b8b067fd9ffd652))

- **Breaking (Rust API):** `bacnet_bip_core::node::Action` gains `ReleasePrevious`, the request that releases the BBMD a move left (#2307). ([97f8d43](https://github.com/jscott3201/rusty-bacnet/commit/97f8d437c75ed58830bdd37908973596ea5671ff))

- **Breaking (Rust API):** A `bacnet-bip-core` foreign node can start before its BBMD is known: `Foreign::bbmd` is an `Option`, and `Foreign::waiting` (`None`) starts a node that holds broadcasts until a `retarget` names its BBMD (#2308). ([23a0299](https://github.com/jscott3201/rusty-bacnet/commit/23a0299e161f160d9eeac1dede589b7edf7df442))

- **Breaking (Rust API):** `ForeignDeviceConfig`'s `bbmd_ip` and `bbmd_port` become `bbmd: ForeignBbmd`, an address or a host name with its port (#2308). ([23a0299](https://github.com/jscott3201/rusty-bacnet/commit/23a0299e161f160d9eeac1dede589b7edf7df442))

- The counting harness builds like the published binaries, runs with fixed glibc allocator settings, and adds a no-regression check (`--aim none`), call-first attribution and a split of lock cost by caller (#2314). ([a1d54af](https://github.com/jscott3201/rusty-bacnet/commit/a1d54afb8246e2b062d6bd5d408390c6d70ee02b))

- **Breaking (Rust API):** an Event Enrollment Reliability result in `bacnet_server::event_enrollment`'s report always carries its state change, so `EventEnrollmentReliabilityResult::state_change` and `event_type()` are no longer `Option`s (#2319). ([4e1e7ca](https://github.com/jscott3201/rusty-bacnet/commit/4e1e7ca2f4163317ddd5599041616740a210064f))

- **Wire:** COV-multiple contexts due at once go out in key order from a
  start that moves per fanout, where the server used a hash order that
  varied per run. Under a spent notification budget the contexts kept back
  therefore vary, as before (#2320). ([9e6bb09](https://github.com/jscott3201/rusty-bacnet/commit/9e6bb098106239db36c2094916775ad8502b12ca))

- **Wire:** COV follow-ups (after an Ack, a fence or a
  Max_Notification_Delay deadline) go out in one fixed order, by monitored
  object: ordinary and Single notifications, COV-multiple reports, and the
  untimestamped items inside one. Each varied from run to run (#2320). ([9e6bb09](https://github.com/jscott3201/rusty-bacnet/commit/9e6bb098106239db36c2094916775ad8502b12ca))

- **Wire:** a ConfirmedCOVNotificationMultiple acknowledged only after its
  report's deadline no longer retires the timestamped changes it carried:
  they go out again with the next report. A report sent at the
  Max_Notification_Delay deadline lists its items in one fixed order
  (#2320). ([3ea4624](https://github.com/jscott3201/rusty-bacnet/commit/3ea4624a1f72e966122a8270d952caecf52d5bc3))

- **Error text:** a peer's Reject or Abort names its reason (`BACnet abort:
  tsm-timeout`) in CLI and TUI errors, COV and renewal messages, read notes,
  logs and Python's `RouterCleanupFailure.message`; other Python exception text
  is unchanged (#2325). ([c862c98](https://github.com/jscott3201/rusty-bacnet/commit/c862c98fbf112b2a554608e35f95c9f0051571aa))

- **Breaking (Rust API):** `AlertEnrollmentObject`'s `event_enable`,
  `notification_class` and `event_detection_enable` fields are private; set
  them through its setters, which a saved write wins over (#2331). ([dd78612](https://github.com/jscott3201/rusty-bacnet/commit/dd786122c4eea1c77ef0ea0d2a7dea2720a9e12b))

- The server's confirmed-request admission policy is documented under load:
  refusal by Abort or silent drop, when refusals start, and how to size
  `max_confirmed_in_flight`, with the measured curve of clients against
  Aborts (#2333). ([211f1b6](https://github.com/jscott3201/rusty-bacnet/commit/211f1b61661f6de1ebb8bef5779fa30e476d8078))

- Builds without link-time optimization run fewer instructions encoding a ReadProperty request (94 fewer): the `BytesMut` sink's write is inlined. Builds with it are unchanged (#2334). ([37e349b](https://github.com/jscott3201/rusty-bacnet/commit/37e349b4f70649d8b18ff561c11b0274cdd57d76))

- A command written over the network copies its writer's address fewer times, about 500 fewer instructions per WriteProperty in a release-like build (#2342). ([1c9dc10](https://github.com/jscott3201/rusty-bacnet/commit/1c9dc100e084cc8190912da1cf73d1b31dd38e40))

- **Breaking (Rust API):** `Bip6ForeignDeviceConfig`'s `bbmd_ip` and `bbmd_port` become `bbmd: Bip6ForeignBbmd`, a B/IPv6 address or a host name with its port (#2365). ([e0baa82](https://github.com/jscott3201/rusty-bacnet/commit/e0baa8276e4a5b93e9640bc317297ce1d2067ef6))

- **Binding:** on Linux a B/IP multicast node that starts with its group on
  its own port binds its interface address, with listeners for the
  broadcasts it heard before, so it can claim the port beside the group's
  listener (#2366). ([523a355](https://github.com/jscott3201/rusty-bacnet/commit/523a355a5b56fada48bb0637727b69bd38c68abf))

- **Binding:** a B/IP transport claims an explicitly requested UDP port, so
  a second bind of it on the host fails at once with an error naming the
  port; `share_wildcard_port` (builders, Python; CLI `--share-port`) keeps
  the old sharing (#2366). ([523a355](https://github.com/jscott3201/rusty-bacnet/commit/523a355a5b56fada48bb0637727b69bd38c68abf))

- **Breaking (Rust API):** `ServerConfig` and `ClientConfig` have a new
  `share_wildcard_port` field, read by the B/IP builders (#2366). ([523a355](https://github.com/jscott3201/rusty-bacnet/commit/523a355a5b56fada48bb0637727b69bd38c68abf))

- **Rust API:** an endpoint's transaction coordinator matches a direct answer
  to a request routed to a network that has since become its own (new
  `CanonicalPeer::direct_alias`); this applies to every endpoint role, the
  server's notification transactions included (#2371). ([a4f4a98](https://github.com/jscott3201/rusty-bacnet/commit/a4f4a98a11c486872c8cf09fc53ea9d0af387c18))

- **Rust and Python API:** an endpoint session with a source Audit Reporter now
  executes and records a client operation routed to a station on another
  network; before, it returned an error and sent nothing (#2371). ([a4f4a98](https://github.com/jscott3201/rusty-bacnet/commit/a4f4a98a11c486872c8cf09fc53ea9d0af387c18))

- **Breaking (Rust API):** `bacnet_bip_core::node::Link::receive` and
  `Policy::admit_management` no longer take the time, so the B/IP transport
  reads no clock for an ordinary received datagram, about 240 fewer
  instructions per ReadProperty round trip (#2373). ([12bedaa](https://github.com/jscott3201/rusty-bacnet/commit/12bedaab2a2c43a8a1ad0dabb15fea3fd74e882a))

- **Wire:** A legacy-form Event_Parameters value from an older peer with more
  than one possible end is read up to the first instead of refused, and in a
  standalone property value it now ends before a one-octet priority followed
  by the end or the next value (#2376). ([059fe5b](https://github.com/jscott3201/rusty-bacnet/commit/059fe5b99820bfd63bc79aac37120b58bb407759))

- **Binding:** a B/IPv6 transport claims an explicitly requested UDP port,
  as B/IP does, so a second bind of it on the host fails at once with an
  error naming the port; `share_wildcard_port` (transport, client builder,
  Python; CLI `--share-port`) keeps the old sharing (#2385). ([265c965](https://github.com/jscott3201/rusty-bacnet/commit/265c9656e9ffa60cd9f5978095376c1dd299db0a))

- **Breaking (CLI):** on B/IPv6 a one-shot command with `--foreign-bbmd` fails
  when the BBMD refuses or doesn't answer its registration, and the TUI's `FD`
  reads `held`, `refused` or `no answer`, with B/IP's banners (#2388). ([ce431ed](https://github.com/jscott3201/rusty-bacnet/commit/ce431ed09bf411e2d27f0b866c152ccf087bad38))

- **Breaking (Rust API):** Starting a server with `ServerConfig::cov_retry_timeout_ms` of 0 now fails with an error naming the field, instead of giving every confirmed report a deadline at its own start; any non-zero value is accepted (#2412). ([ace368d](https://github.com/jscott3201/rusty-bacnet/commit/ace368da2c6ed2aaeb98cf82f8c7b26355a44bfd))

- **Breaking (Rust API):** `set_alarm_values` on a Multi-state Input or
  Value checks its list as a write does and returns `Result`, refusing a
  zero, a state past Number_Of_States or more than 1,024 entries (#2415). ([6f5187c](https://github.com/jscott3201/rusty-bacnet/commit/6f5187cefac903ced35d97eab84444f6878380dc))

- **Breaking (Rust API):** nine enumeration constants take their 135-2020
  names: the four `Segmentation` values, engineering units 122 and 123,
  properties 133 and 417 and Network Port command 5. The unused
  `NetworkReachability` enumeration is removed (#2435). ([ab6c201](https://github.com/jscott3201/rusty-bacnet/commit/ab6c2017f24f2c3f32dc5a83d93b48f07cc4014b))

- **Breaking (Python API):** the same nine constants are renamed on
  `Segmentation`, `EngineeringUnits`, `PropertyIdentifier` and
  `NetworkPortCommand`, and `.name` returns the new names. The CLI, TUI and
  MCP server print the new kebab-case names and no longer accept the old
  ones (#2435). ([ab6c201](https://github.com/jscott3201/rusty-bacnet/commit/ab6c2017f24f2c3f32dc5a83d93b48f07cc4014b))

- **Breaking (Rust and Python API):** a WebSocket the SC hub closes or drops
  is no longer a peer close: it keeps the close status or reads as an
  abnormal end, and a refused dial and a missing or wrong subprotocol have
  their own kinds, each with its own error code (#2438). ([fbe43ed](https://github.com/jscott3201/rusty-bacnet/commit/fbe43ed02650c7a46dec3995ff927cb53cf1b3eb))

- Update the MCP SDK (`rmcp`) to 3.9.0, which clears three RustSec advisories (RUSTSEC-2026-0457, -0461, -0462). `bacnet-mcp` builds only the stdio server, without the Streamable HTTP or OAuth code they concern, so none was reachable (#2440). ([d013031](https://github.com/jscott3201/rusty-bacnet/commit/d013031f3cdea08f55ad7b9971d06b70570fa3fb))

- **Wire:** An Integer Value's Reliability takes a client's write while it
  is out of service, to simulate a fault, and gets the application's value
  back on the return to service; in service the write is still refused
  (#2446). ([86511b4](https://github.com/jscott3201/rusty-bacnet/commit/86511b44917607a0970d85ca5e2ffdaf19ab1188))

- **Breaking (Rust API):** `LocalCommandSource`, the source a local write
  names, moves from `bacnet-server` to `bacnet-device-core`'s
  `write::local`, which firmware shares (#2446). ([927a762](https://github.com/jscott3201/rusty-bacnet/commit/927a762963820df4db2a2989f7ef6974c3eb0eac))

- **Breaking (Rust and Python API):** an SC dial with no route to the hub, and
  an upgrade answer with a bad WebSocket header, a malformed one or one with an
  unusable status line, get their own error kinds and codes; a NAK's message
  and log line name its error class and code (#2463). ([80468bc](https://github.com/jscott3201/rusty-bacnet/commit/80468bcf7e9ba9059b1262c066121e4905e854df))

- **Wire:** the BACnet/SC hub sends a close frame with a status when it ends a
  connection on purpose: 1001 on a graceful shutdown, else 1000, also after
  refusing a Connect-Request, which it used to drop silently. A malformed one
  gets a close with no status; the direct acceptor sends 1000 too (#2463). ([80468bc](https://github.com/jscott3201/rusty-bacnet/commit/80468bcf7e9ba9059b1262c066121e4905e854df))

- **Breaking (Rust API):** a Load Control's application reports what its
  loads shed through a `LoadShedder` installed with `set_shedder`, which
  replaces `set_actual_shed_level` (#2464). ([902d59a](https://github.com/jscott3201/rusty-bacnet/commit/902d59af843c9c41709b4b0a563e5ee37c1a16df))

- **Breaking (Rust and Python API):** error code 14 and life safety mode 7
  take their 135-2020 spellings, `INVALID_TIMESTAMP` and `PREARMED`; the CLI,
  TUI, MCP server and Python's `.name` show the new names. Wire values are
  unchanged (#2471). ([50120c5](https://github.com/jscott3201/rusty-bacnet/commit/50120c5e267cff969863129e027aa67d0284adf4))

- An extended property state the stack doesn't name prints its tag and value, `extended-value 260 2`, where it printed `extended-value 2` (#2472). ([63b9ffe](https://github.com/jscott3201/rusty-bacnet/commit/63b9ffee401515db82fae9add30ff2f27d59cffb))

- **Breaking (Rust API):** The log record encoders, and so `add_record` and
  log restore, refuse a record nested deeper than a ReadRange-ACK can carry
  and an opaque primitive over 1 MiB; `is_record_too_deep` tells the first
  refusal apart (#2474). ([4a15f6c](https://github.com/jscott3201/rusty-bacnet/commit/4a15f6c75c6df95e84b1a6534bd9d2fa60085a97))

- **Breaking (Rust API):** `NotificationParameters`, `LogDatum`, `LogValue`,
  `LogData` and `EventLogDatum` gain `Opaque(OpaqueChoice)`; `LogDatum`
  converts from a `LogValue` with `try_from` (#2474). ([4a15f6c](https://github.com/jscott3201/rusty-bacnet/commit/4a15f6c75c6df95e84b1a6534bd9d2fa60085a97))

- **Wire:** Event values under tag 7, 12 or 23 and up (20 is still refused),
  and log record choices under a tag their CHOICE doesn't assign, now decode,
  kept as received: the client acknowledges such a confirmed notification,
  not rejects it; the CLI and MCP show tag and hex, Python bytes (#2474). ([4a15f6c](https://github.com/jscott3201/rusty-bacnet/commit/4a15f6c75c6df95e84b1a6534bd9d2fa60085a97))

- The one-shot `writem` ends a write at a comma only before a property and `=`, so values can hold commas (`pv=object:ai,1`, bit and enumeration lists); quote text holding `, property=` (#2482). ([7b325ac](https://github.com/jscott3201/rusty-bacnet/commit/7b325acdd4189824fc150a5da0fe9c2f387a0d19))

- **Breaking (Rust API):** `BACnetAuditLogDatum` gains `Opaque(OpaqueChoice)`,
  and the Audit Log record encoder, and so `add_record`, stored audit
  notifications and log restore, refuse a record nested deeper than an
  AuditLogQuery-ACK carries (#2483). ([3e71ec5](https://github.com/jscott3201/rusty-bacnet/commit/3e71ec53ce554d76499cc1fa30e160c569d3e351))

- **Wire:** An AuditNotification whose stored record would nest deeper than
  an AuditLogQuery-ACK carries is refused with its whole batch; before, it
  was stored and broke every query page that carried it (#2483). ([3e71ec5](https://github.com/jscott3201/rusty-bacnet/commit/3e71ec53ce554d76499cc1fa30e160c569d3e351))

- **Wire:** Event_Parameters under tag 7 or 12, an Audit Log record's datum
  under a tag above 2, and event values in primitive form under an
  unassigned tag now decode, kept as received, so a server stores such an
  Event_Parameters write; the CLI and MCP show tag and hex, Python bytes
  (#2483). ([3e71ec5](https://github.com/jscott3201/rusty-bacnet/commit/3e71ec53ce554d76499cc1fa30e160c569d3e351))

- **Wire:** a BACnet/SC node closes the WebSockets it ends: 1000 on `stop()`
  (after the Disconnect-ACK, waited for up to a second), after any NAK or
  answered Disconnect-Request, no status when a peer stops answering or
  replies wrongly, and 1003 for a text frame on a direct link (#2520). ([c958470](https://github.com/jscott3201/rusty-bacnet/commit/c958470e913bf1c0787bbb452589308dd0627ae7))

- **Wire:** A Time_Delay that a background change starts (a Schedule pass,
  membership work, the operation task) counts from the change itself, so
  its transition can go out up to one sweep period sooner than before
  (#2535). ([252fb6a](https://github.com/jscott3201/rusty-bacnet/commit/252fb6adf9cd24e5384e4eb2e930f7cfe78cb845))

- **Wire:** A timestamped COV-multiple subscription no longer gets a row
  showing an object between a write and the event-state transition it
  causes: that is folded into the newest row the write, or an earlier one
  to the object in the request, queued, on the server and the core's
  `Reporter` (#2535). ([9da8ac2](https://github.com/jscott3201/rusty-bacnet/commit/9da8ac2283b392b47a8d9ed310d970701aca8bad))

- **Wire:** The fault-detection, Schedule and operation tasks' COV fanout
  follows each pass's event notifications in pass order, off their loops and
  within `cov_retry_timeout_ms` of the commit, as the sweep's does; a
  destination that holds its lane delays none of their later passes (#2537). ([252fb6a](https://github.com/jscott3201/rusty-bacnet/commit/252fb6adf9cd24e5384e4eb2e930f7cfe78cb845))

- **Wire:** A change's COV notifications wait, capped at
  `cov_retry_timeout_ms`, until its event notifications are handed to the
  network, a confirmed one's first send included; they used to wait only
  until its worker had started (#2537). ([ceea217](https://github.com/jscott3201/rusty-bacnet/commit/ceea217f521a5ad37b28d2d73a0ab5d211d2f4d2))

- **Rust and Python API:** A Device recipient waiting for its I-Am holds one
  of the 256 lanes and up to 65 of their 1,024 entries, not a queue with a
  1,024 of its own; one dropped with 1,024 waiting counts in
  `lanes_entries_full`, not `device_recipient_unbound` (#2537). ([a3c6a7c](https://github.com/jscott3201/rusty-bacnet/commit/a3c6a7cc5f5c3f6bd1de75661295906abd841de9))

- **Wire:** An unbound Device recipient holds its lane while it is looked
  for, in commit order. A write that made one waits for its I-Am, up to
  `cov_retry_timeout_ms`, before its COV fanout: `write_local` and
  `set_present_value_local` return, and a request frees its admission slot,
  only then (#2537). ([a3c6a7c](https://github.com/jscott3201/rusty-bacnet/commit/a3c6a7cc5f5c3f6bd1de75661295906abd841de9))

- **Wire:** A destination's event notifications go out in commit order,
  whichever task committed them, and a stalled one holds up only its own.
  With Staging plans the SimpleACK now precedes the plans' event and COV
  notifications, and recipient windows are judged at commit (#2537). ([ceea217](https://github.com/jscott3201/rusty-bacnet/commit/ceea217f521a5ad37b28d2d73a0ab5d211d2f4d2))

- **Wire:** A confirmed event notification that finds every invoke ID in use
  waits for one instead of being dropped. Only its destination's lane waits
  (#2537). ([d70a1ef](https://github.com/jscott3201/rusty-bacnet/commit/d70a1ef0f4d26f7f6ede6ae03c547269ad8c6ae1))

- **Wire:** A write whose transition goes to a destination whose lane waits
  for an invoke ID waits up to `cov_retry_timeout_ms` before its COV fanout,
  counted: `write_local` returns, and a request gives up its admission slot
  after its reply, only then (#2537). ([d70a1ef](https://github.com/jscott3201/rusty-bacnet/commit/d70a1ef0f4d26f7f6ede6ae03c547269ad8c6ae1))

- **Wire:** The intrinsic-reporting sweep no longer waits for a pass's event
  notifications: each pass's COV fanout follows them in sweep order, within
  `cov_retry_timeout_ms` of its commit. A pass finding 64 waiting goes at
  once, counted in `cov_wait_expired` if its notifications still wait (#2537). ([a3c6a7c](https://github.com/jscott3201/rusty-bacnet/commit/a3c6a7cc5f5c3f6bd1de75661295906abd841de9))

- **Wire:** An object a later waiting sweep pass also reports may be left to
  that pass, once at most, so its COV report goes within twice
  `cov_retry_timeout_ms` of the commit that wanted it; an earlier pass's
  fanout already reading the object can still report a later state (#2537). ([a3c6a7c](https://github.com/jscott3201/rusty-bacnet/commit/a3c6a7cc5f5c3f6bd1de75661295906abd841de9))

- **Breaking (Rust API):** `EventNotificationCounters::confirmed_no_invoke_id`
  is replaced by `confirmed_waited_for_invoke_id`, the confirmed event
  notifications that waited for an invoke ID. One that can lease none at all,
  which takes a panic, is logged and dropped uncounted (#2537). ([d70a1ef](https://github.com/jscott3201/rusty-bacnet/commit/d70a1ef0f4d26f7f6ede6ae03c547269ad8c6ae1))

- **Breaking (Python API):** `event_notification_counters()` has
  `confirmed_waited_for_invoke_id` in place of `confirmed_no_invoke_id`
  (#2537). ([d70a1ef](https://github.com/jscott3201/rusty-bacnet/commit/d70a1ef0f4d26f7f6ede6ae03c547269ad8c6ae1))

- A firmware image that reports events but never saves is about 4 KB of flash smaller on the Arm targets and 6 KB on riscv32imac: staged saves now need `bacnet-objects`' `durable-writes` feature (#2538). ([1bfbe28](https://github.com/jscott3201/rusty-bacnet/commit/1bfbe287775144df3abe05d86d53c65fc9403e62))

- A WritePropertyMultiple of many Tags or kept Description writes to one
  object stages and makes each write in the time and memory of what it
  changes, not of the object's whole Tags, so a large request holds the
  database lock for milliseconds rather than seconds (#2546). ([0a8d9cb](https://github.com/jscott3201/rusty-bacnet/commit/0a8d9cbc73ceafceabd03c20c433b8af030c56a3))

- The counting harness judges each row without the system allocator's work (its functions, the copy a moving `realloc` makes and its atomic helpers), which moved rows by hundreds of instructions per request on heap layout alone; it reports that work separately, and allocation calls stay gated (#2555). ([c9e35b4](https://github.com/jscott3201/rusty-bacnet/commit/c9e35b499271cc6442b6c06de5a18c4e5cbdf3dd))

- **Breaking (Rust API, Python API):** `acknowledge_alarm_request` is now
  `acknowledge_alarm` on `BACnetClient`, bacnet-ops `Destination` and Python.
  The client's `acknowledge_alarm_request_from_device` is gone: send
  `acknowledge_alarm` to the station `resolve_device` gives (#2559, #2588). ([092032b](https://github.com/jscott3201/rusty-bacnet/commit/092032ba532012e984e1301a0ac1cff381a96ccc))

- After a panic poisoned its lock, the Device clock keeps its clock properties
  and takes zone writes and time synchronization instead of refusing them,
  and the Python server no longer raises `RuntimeError` "lock poisoned"; the
  invoke-ID leases still fail closed (#2559). ([38bb02c](https://github.com/jscott3201/rusty-bacnet/commit/38bb02c02c890d54f0223a201d67885f3112d21e))

- **Breaking (Rust API):** bacnet-ops drops `target::hex` and `safety::hex` for `octets::{hex, hex_sep, hex_upper}`, and adds `target::format_sc_mac` beside `format_mac` (#2559). ([092032b](https://github.com/jscott3201/rusty-bacnet/commit/092032ba532012e984e1301a0ac1cff381a96ccc))

- **Breaking (Rust API):** the `AsBip` trait is gone; `as_bip` is a method on `TransportPort`, and wrappers forward `data_link` and `bip_transport` (#2560). ([2505fb1](https://github.com/jscott3201/rusty-bacnet/commit/2505fb14d913455ec5a602201d67889e67fb9753))

- **Breaking (Rust API):** `bacnet_ops::{safety, class, bbmd}` move to
  `bacnet_tool`, the `Engine` BBMD reads become
  `bacnet_tool::bbmd` functions, `bacnet_ops::destination` moves to the
  CLI, and `rpm_rows`, `timestamp_text` and `alarms::cell` in
  `bacnet_ops` are public (#2560). ([fc09455](https://github.com/jscott3201/rusty-bacnet/commit/fc09455b62fb8c8a4cc2aa69843e49623296f8eb))

- **Breaking (CLI):** `bacnet discover` with no `--dnet`, `--target` or the
  new `--global` sends a local broadcast, which no router passes on, instead
  of a global one; `--dnet` refuses 0 and 65535 (#2560). ([06e23bf](https://github.com/jscott3201/rusty-bacnet/commit/06e23bf22d93004a984acc350eb841630eee95c6))

- `bacnet write` refuses a value whose `@N` differs from `--priority`,
  sending nothing, instead of writing at `--priority`, and refuses a
  `--priority` outside 1 to 16 as it reads its arguments (#2560). ([70ccf8d](https://github.com/jscott3201/rusty-bacnet/commit/70ccf8d7659df92dcc3cf9e153b7cb13e6008e8d))

- **Breaking (Rust API):** `DeviceCollisionEvent` swaps `retained` and
  `incoming` for `instance` and `claimants`, and comes again when the contest
  ends (`is_resolved()`); a second claimant's I-Am is announced as
  `Discovered` (#2560). ([2b8812a](https://github.com/jscott3201/rusty-bacnet/commit/2b8812a30e55ef8b7f1c48573232453702ab01d7))

- **Breaking (Rust API):** `DataLink` is `#[non_exhaustive]`, so a `match` on it needs a wildcard arm (#2560). ([2505fb1](https://github.com/jscott3201/rusty-bacnet/commit/2505fb14d913455ec5a602201d67889e67fb9753))

- **Breaking (Rust API):** `DeviceTable::get(instance)` becomes
  `find(instance)`, `get(network, mac)` replaces `get_by_mac` and
  `get_by_network_address`, and `claiming(instance)` and
  `DiscoveredDevice::address()` are new; `upsert` leaves other addresses'
  rows for the instance (#2560). ([2b8812a](https://github.com/jscott3201/rusty-bacnet/commit/2b8812a30e55ef8b7f1c48573232453702ab01d7))

- **Breaking (Rust API):** the client's discovery table is keyed by address
  (network and MAC): two addresses claiming one instance each keep a row,
  reachable by address, and `get_device` and `resolve_device` refuse that
  instance with the new `Error::AmbiguousDevice` (#2560). ([2b8812a](https://github.com/jscott3201/rusty-bacnet/commit/2b8812a30e55ef8b7f1c48573232453702ab01d7))

- **Breaking (Rust API):** `BACnetClient::get_device` returns
  `Result<Option<DiscoveredDevice>, Error>`, not `Option`; the new
  `BACnetClient::get_device_at(network, mac)` finds a device by address, and
  `discovered_devices()` lists one row per address (#2560). ([2b8812a](https://github.com/jscott3201/rusty-bacnet/commit/2b8812a30e55ef8b7f1c48573232453702ab01d7))

- **Breaking (Rust API):** `DiscoveredDevice::last_announced` is when the
  row's address last sent an I-Am, which answers to requests don't move;
  `Error::UnknownDevice` names a device the client can't place (#2560). ([7b2de78](https://github.com/jscott3201/rusty-bacnet/commit/7b2de78105b5da2ff2e01524342cda825d16c2f4))

- MCP tools that take a device also take the address of one in the
  discovery table; `dnet:instance` names the claim on that network, and two
  networks holding one instance are two devices to the policy and the
  caches. Nothing is sent to resolve a target (#2560). ([414f7a5](https://github.com/jscott3201/rusty-bacnet/commit/414f7a5f38ee6417f6432c55c5fb3fd9f7e18180))

- MCP refuses a tool call, subscription or watch that names a device by an
  instance two addresses claim as `ambiguous-device`, naming the claimants
  (#2560). ([414f7a5](https://github.com/jscott3201/rusty-bacnet/commit/414f7a5f38ee6417f6432c55c5fb3fd9f7e18180))

- A `bacnet_write` confirmation names the device's address and is bound to
  it: a device named by its instance that moves before the confirmation is
  refused as stale (#2560). ([414f7a5](https://github.com/jscott3201/rusty-bacnet/commit/414f7a5f38ee6417f6432c55c5fb3fd9f7e18180))

- **MCP:** `bacnet_read` reports a refused array element
  (`priority-array[8]`) with the same row error as any other refused
  property (#2560). ([11d3974](https://github.com/jscott3201/rusty-bacnet/commit/11d397452fdbccad16afabbf58f2e6f250abab73))

- MCP watches a point at the address its device answers at: `bacnet_watch`
  takes a device named by its address while another claims its instance,
  each row gives the device's `address` (and `uri_ambiguous` when its URI
  names neither), and a subscription stays at the address it began at
  (#2560). ([6c9572b](https://github.com/jscott3201/rusty-bacnet/commit/6c9572be2d412cdbfefe4b56f9a05de742e40624))

- **Breaking (Rust and Python API):** the discovery table holds one device
  per address: an I-Am, `add_device` or `upsert` naming another instance at
  a known address replaces its row, so `get_device` no longer finds the old
  instance, and instances aliased at one MAC no longer coexist (#2560). ([2b8812a](https://github.com/jscott3201/rusty-bacnet/commit/2b8812a30e55ef8b7f1c48573232453702ab01d7))

- **Breaking (Rust API):** `bacnet_ops::Engine` is now `bacnet_ops::Client`
  (cheap to clone; `low_level()` for `client()`) in the module
  `bacnet_ops::client`, once `engine`. Its reads move to `Device` handles,
  and gates, turns and the no-RPM memory key on a device's address (#2560). ([7b2de78](https://github.com/jscott3201/rusty-bacnet/commit/7b2de78105b5da2ff2e01524342cda825d16c2f4))

- **Breaking (Rust API):** `bacnet_ops::Client::discover` takes one `Discover`
  (scope, range, wait), a local broadcast unless it names a network or every
  network, in place of `Engine::who_is`; `Scope` replaces `WhoIsScope`, and
  `raw::who_is` sends one Who-Is with no rate cap (#2560). ([06e23bf](https://github.com/jscott3201/rusty-bacnet/commit/06e23bf22d93004a984acc350eb841630eee95c6))

- **Breaking (Rust API):** a `bacnet_ops` handle made from a bare instance
  no address claims asks this network alone, not every network, unless
  `Client::with_resolve_scope` widens it, and a stalled handle asks again on
  its device's last network (#2560). ([06e23bf](https://github.com/jscott3201/rusty-bacnet/commit/06e23bf22d93004a984acc350eb841630eee95c6))

- **Breaking (Rust API):** `bacnet-ops` names command priorities with
  `Priority`: it replaces `label::priority_label` and `label::PRIORITIES`, the
  value grammar's `@N`, and `Effect::Unchanged`'s `held_by` (#2560). ([70ccf8d](https://github.com/jscott3201/rusty-bacnet/commit/70ccf8d7659df92dcc3cf9e153b7cb13e6008e8d))

- **Breaking (Rust API):** `bacnet-ops` reads return a `Value` (typed data,
  text and the octets sent), `Readings` or an `ObjectRead`, and its calls
  fail with `OpsError`; the raw readers move to `bacnet_ops::raw`, and
  `RowError` is `PropertyError` (#2560). ([11d3974](https://github.com/jscott3201/rusty-bacnet/commit/11d397452fdbccad16afabbf58f2e6f250abab73))

- **Breaking (Rust API):** `bacnet-ops` watches points by address:
  `Client::watch` streams `Update`s, each with one `State` and its reason, for
  `Device::point` points, naming their device by a `watch::Binding`; the hub
  moves to `watch::hub`; only a confirmed move ends a point (#2560, #2795,
  #2812). ([6c9572b](https://github.com/jscott3201/rusty-bacnet/commit/6c9572be2d412cdbfefe4b56f9a05de742e40624))

- **Python API:** `get_device()` and the `_from_device`/`_to_device` methods
  raise the new `BacnetAmbiguousDeviceError` (`instance`, `candidates`) when
  two addresses claim the instance, and `discovered_devices()` lists both
  (#2560). ([2b8812a](https://github.com/jscott3201/rusty-bacnet/commit/2b8812a30e55ef8b7f1c48573232453702ab01d7))

- **Breaking (Python API):** `BACnetClient.who_is()` and `discover()` take
  `scope="local"` (the default), `"global"` or a network number, and with no
  scope send a local broadcast instead of a global one (#2560). ([06e23bf](https://github.com/jscott3201/rusty-bacnet/commit/06e23bf22d93004a984acc350eb841630eee95c6))

- An address whose I-Am names another instance is announced as `Lost` for
  the old instance and then `Discovered` for the new, so device-event
  subscribers (the TUI, MCP's `bacnet://devices`) drop the old one (#2560). ([2b8812a](https://github.com/jscott3201/rusty-bacnet/commit/2b8812a30e55ef8b7f1c48573232453702ab01d7))

- **Breaking (Rust API):** `bacnet_tool::safety` writes go by address:
  `WriteSpec`, `Preview` and ledger entries carry it; `turn` takes the
  address and the instance and refuses another device there (`Unsent`),
  and `reach` replaces `find`. Ledgers without addresses still load
  (#2560). ([7b2de78](https://github.com/jscott3201/rusty-bacnet/commit/7b2de78105b5da2ff2e01524342cda825d16c2f4))

- The TUI's write and device management confirmations name the device's
  address, and `writem` with an instance two addresses claim names them
  (#2560). ([414f7a5](https://github.com/jscott3201/rusty-bacnet/commit/414f7a5f38ee6417f6432c55c5fb3fd9f7e18180))

- The TUI's device table has a row per address: two devices sharing an
  instance are two rows, each browsed, written to and managed at its own
  address, and the duplicate banner names every address claiming an
  instance until only one does (#2560). ([2b8812a](https://github.com/jscott3201/rusty-bacnet/commit/2b8812a30e55ef8b7f1c48573232453702ab01d7))

- The TUI's watch list refuses an instance two devices claim, naming both; an
  unanswered subscription reads `no answer`, not `COV refused`; a full COV
  table is tried again; a row pinned to the address of a device that won't say
  which it is fails once it certainly moved, saying where (#2560, #2795). ([6c9572b](https://github.com/jscott3201/rusty-bacnet/commit/6c9572be2d412cdbfefe4b56f9a05de742e40624))

- **Breaking (Python API):** `discover(scope="local", low=None, high=None, wait=3.0)` returns one `Discovered` for each device that answered that call, no longer every `DiscoveredDevice` in the table, and `who_is_directed` is gone: `scope=` takes a station address (#2561). ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- **Breaking (Python API):** every discovery call takes keyword-only `low=`, `high=`, `scope=` and, where it waits, `wait=` (0 to 3600 seconds): `who_is`, the Who-Has calls and `discover_routers` drop `low_limit`, `high_limit` and `timeout_ms` (#2561). ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- **Rust API:** the target grammar's link refusals (`bacnet_ops::target`) name no CLI flag, so the Python binding and MCP show them as they are; the `bacnet` tool adds `--ipv6` or `--mstp` itself. `target::NEEDS_BIP6` and `NEEDS_MSTP` are the refusals' endings (#2561). ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- A local Who-Is or Who-Has the operating system refuses to send on a B/IP link (no route to the broadcast address, say) now names the broadcast address it was going to; the system error, with its code, stays beneath it (#2561). ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- **Breaking (Python API):** a device that cannot be placed raises the new
  `BacnetLookupError`, a `BacnetError` and a `LookupError`, where the typed
  `_from_device` and `_to_device` calls raised a bare `BacnetError`;
  `BacnetAmbiguousDeviceError` (two claimants) is its subclass (#1833, #2561). ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- **Breaking (Rust API):** `bacnet_ops` hubs on one client never share a range of subscriber process identifiers: `Hub::new` takes the next free range of 256 and returns `WatchError` (`Hubs` when all are held); `Hub::stream` and a cancel-safe `Watch::next` are new (#2561). ([7385cb6](https://github.com/jscott3201/rusty-bacnet/commit/7385cb6e1264f19609827f0e5fc77f609abe6239))

- **Breaking (Rust API):** `who_is` and `who_has` take a `Broadcast` scope
  (`Local`, `Network(n)` or `Global`) and `who_is_network` is gone; new are
  `who_has_directed`, `who_am_i` and `who_am_i_directed`. A network
  broadcast to 0 or 65535 is refused before anything is sent (#2588). ([c91a65a](https://github.com/jscott3201/rusty-bacnet/commit/c91a65ae557d60ed130b7729c41211cf86b9f7dc))

- **Breaking (Rust API):** a request to an empty MAC, by
  `confirmed_request(&[], ..)`, `unconfirmed_request(&[], ..)` or any typed
  call, is refused before anything is sent, with the error an address on
  network 0 with no MAC gets; before, it reached the transport (#2588). ([4bb6390](https://github.com/jscott3201/rusty-bacnet/commit/4bb6390203157de727e82711c1ee7fe6495fa635))

- **Breaking (Rust API):** `BACnetClient`'s by-instance `_from_device` and
  `_to_device` calls are gone: `resolve_device(instance)` returns the
  `Station` the discovery table names, which every typed call takes.
  `CovTarget` folds into `Station`, and the managed COV helpers take any
  station (#2588). ([54fec70](https://github.com/jscott3201/rusty-bacnet/commit/54fec70edf9743ae8ac68a0abf42c27375ceafd0))

- **Breaking (Rust API):** every typed `BACnetClient` call takes the station
  it goes to: a MAC as before, a `BACnetAddress`, or a `Station`, which can
  also name the router. One service description sends each, and the requests
  on the wire are unchanged (#2588). ([4bb6390](https://github.com/jscott3201/rusty-bacnet/commit/4bb6390203157de727e82711c1ee7fe6495fa635))

- **Breaking (Rust API):** `write_group` takes a `Broadcast` scope, and
  `write_group_directed` sends to one station, behind a router too;
  `WriteGroupDestination` is gone (#2588). ([079a601](https://github.com/jscott3201/rusty-bacnet/commit/079a60156bd5d808d0f57ee9afffdab20ecbe45d))

- The counting harness fixes its hash-map keys, so the ReadPropertyMultiple and WriteProperty floors no longer swing with the per-process seed, and an attributed rise passes only through an explicit per-row override (#2591). ([066ece9](https://github.com/jscott3201/rusty-bacnet/commit/066ece9623b150a19c50d06c8004e75bb3afb424))

- **Breaking (CLI):** `bacnet find` and the TUI's `:find` ask this network
  alone by default; `find` takes `--dnet`, `--global` and `--target`, `:find`
  takes `--dnet N` and `--global`, a local miss notes how to widen it, and
  each row now carries the address it answered from (#2596). ([dea8ae7](https://github.com/jscott3201/rusty-bacnet/commit/dea8ae70f76fa7723e0742a20b5314f54d39df9c))

- **Breaking (Rust API):** `BACnetClient::who_has_replies` keeps one answer
  per device, object and source address, so two devices sharing an instance
  both come back, and stops at `MAX_I_HAVE_REPLIES` (4096);
  `collect_answers` is that collector for a caller sending its own Who-Has
  (#2596). ([dea8ae7](https://github.com/jscott3201/rusty-bacnet/commit/dea8ae70f76fa7723e0742a20b5314f54d39df9c))

- **MCP:** the last page of a `bacnet_find_object` search that matched
  nothing carries a `note`: it searched only the devices discovered so far,
  by default this network's, and a discovery can reach further (#2596). ([dea8ae7](https://github.com/jscott3201/rusty-bacnet/commit/dea8ae70f76fa7723e0742a20b5314f54d39df9c))

- **Breaking (Python API):** `who_has_by_id()`, `who_has_by_name()` and
  `who_has_replies()` take `scope=` as `who_is()` does, local by default;
  `who_has_replies()` keeps answers from that scope only, one per device,
  object and source address, so two devices sharing an instance both return
  (#2596). ([dea8ae7](https://github.com/jscott3201/rusty-bacnet/commit/dea8ae70f76fa7723e0742a20b5314f54d39df9c))

- **Wire:** a client, server or endpoint answers a broadcast What-Is-Network-Number
  after a random wait of 0.5 to 10 seconds, and not at all when another
  node's matching Network-Number-Is is heard first; a question sent to the
  node alone is still answered at once (#2597). ([b52231c](https://github.com/jscott3201/rusty-bacnet/commit/b52231cfb4a69f1a6fbe0083d43edf9bb9798746))

- **Breaking (Rust API):** `bacnet_network::network_number::NumberControl::WhatIs`
  carries `broadcast`; `ANSWER_DELAY_MIN` and `ANSWER_DELAY_MAX` give the
  bounds of a node's wait before its Network-Number-Is answer (#2597). ([b52231c](https://github.com/jscott3201/rusty-bacnet/commit/b52231cfb4a69f1a6fbe0083d43edf9bb9798746))

- **Wire:** Placement by address in bacnet-ops, the CLI and Python's `RoutedTarget` sends a Who-Is addressed to the one station, then one Who-Is to its network only if nothing answers, taking only that station's I-Am; one found the second way is asked on its network first from then on (#2599). ([2c4a9d1](https://github.com/jscott3201/rusty-bacnet/commit/2c4a9d14ed7d96a02ba36259c4fa8cc11c338981))

- In bacnet-ops, a lookup by remote address that draws no answer now takes two resolve waits (6 s by default), one per Who-Is; a station known to answer only its network's Who-Is keeps that form after a lost answer (#2599). ([2c4a9d1](https://github.com/jscott3201/rusty-bacnet/commit/2c4a9d14ed7d96a02ba36259c4fa8cc11c338981))

- The CLI's `--sc-ca`, `--sc-cert` and `--sc-key` refusals start with the flag and name the fault, and `bacnet sc-check` reports `multiple_private_keys` or `unsupported_private_key` for a key file a connect would refuse (#2600). ([e554a52](https://github.com/jscott3201/rusty-bacnet/commit/e554a52f8cbb0537138099335ddd0bbfe9dc8e08))

- **Breaking (Rust API):** SC TLS `from_der` returns `ScTlsConfigError`, not `Error::Encoding`; `sc_tls::pem` is private; `ScInputErrorKind` gains `MultiplePrivateKeys` and `UnsupportedPrivateKey`. A key file must hold one key in well-formed PEM, for connects and `bacnet sc-check` alike (#2600). ([e554a52](https://github.com/jscott3201/rusty-bacnet/commit/e554a52f8cbb0537138099335ddd0bbfe9dc8e08))

- **Python API:** SC credential errors name the file at fault in new words (a node's after `TLS config error:`, the hub's in its `BacnetError`). The hub checks the CA file first, and nodes and hub check the CA's certificates one at a time (#2600). ([e554a52](https://github.com/jscott3201/rusty-bacnet/commit/e554a52f8cbb0537138099335ddd0bbfe9dc8e08))

- **Python API:** SC credential files are read up to 1 MiB each, a larger one refused at startup, and `inspect_sc_pem` refuses a key input a connect refuses: two keys, an encrypted or OpenSSH key, or malformed PEM anywhere (#2600). ([e554a52](https://github.com/jscott3201/rusty-bacnet/commit/e554a52f8cbb0537138099335ddd0bbfe9dc8e08))

- **Rust and Python API:** Every local broadcast a stack on a router's
  application sends, such as a hosted server's I-Am or an event notification
  to a local-broadcast recipient, now goes to each attached network,
  isolated ports included; a recipient naming one network reaches it alone
  (#2601). ([e1d6e3c](https://github.com/jscott3201/rusty-bacnet/commit/e1d6e3c6c9fc8d6681d75045db90c7fa7a2de5a6))

- **Breaking (Rust and Python API):** On a router's application, the local
  scope is each of the router's directly attached networks: a default Who-Is,
  Who-Has or `discover()`, and `resolve_scope="local"`, ask every one of them
  and no network beyond (#2601). ([e1d6e3c](https://github.com/jscott3201/rusty-bacnet/commit/e1d6e3c6c9fc8d6681d75045db90c7fa7a2de5a6))

- A client's watch polls as often as its settings ask, down to once a second
  (`WatchSettings::poll_every`, 1 s to an hour); the default stays 10 s
  (#2603). ([ba0969a](https://github.com/jscott3201/rusty-bacnet/commit/ba0969aebddbdf5c8a7510409a75d5be601fd0b5))

- A client's watch renews each subscription early enough for two requests
  with every retry on the client's own timers, which `BACnetClient` now
  reports (`apdu_timeout`, `apdu_retries`): 48 s before a five-minute
  lifetime ends at the default 6 s and three retries, was 60 s (#2603). ([ba0969a](https://github.com/jscott3201/rusty-bacnet/commit/ba0969aebddbdf5c8a7510409a75d5be601fd0b5))

- A watched device's Time_Of_Device_Restart is read when it is first
  subscribed and, at most once a lifetime, when it announces itself or
  sends a restart notification; its points are subscribed again early
  when that time moved. Devices are spread over 10 s (#2603). ([8229308](https://github.com/jscott3201/rusty-bacnet/commit/8229308cd9e34ee8f05f4b31237742c8dc8b867e))

- **Breaking (Rust API):** a watch's COV lifetime is at most 8 hours, a
  watch ends when its hub shuts down instead of reporting its points gone,
  and the client's watch hubs give their ranges back when their last watch
  ends (#2603). ([ba0969a](https://github.com/jscott3201/rusty-bacnet/commit/ba0969aebddbdf5c8a7510409a75d5be601fd0b5))

- **Breaking (Rust API):** `bacnet_ops::decode_npdu_layer` keeps an I-Am's decoded
  parameters (`DecodedApdu::i_am`, replacing `device`) and the SADR, and the frame
  decoder's `Link` the typed origin and source MAC (#2612). ([7e517bc](https://github.com/jscott3201/rusty-bacnet/commit/7e517bcda693d61a4701ceaf19bfd5cbc90d9976))

- **Breaking (Rust API):** `bacnet_ops::decode::DecodedNpdu` gains
  `dest_address`, the destination network and station its NPDU encodes
  (#2612). ([d97b759](https://github.com/jscott3201/rusty-bacnet/commit/d97b759a15542efe73f2489ab9fca2e0c34c3d90))

- **Wire:** a routed routing-table query carries the router's DNET and DADR through a next hop, and routers on bacnet-router-core answer one back toward its SNET and SADR out of the arrival port, in Acks a relay can still carry, instead of to the forwarding router (#2612). ([2c4a9d1](https://github.com/jscott3201/rusty-bacnet/commit/2c4a9d14ed7d96a02ba36259c4fa8cc11c338981))

- **Breaking (MCP):** `bacnet_decode`'s `summary` renames `link` to
  `link_message`, the BVLC function or MS/TP frame type, and adds
  `original_source` and `parse_error` (a header that fails to decode, apart
  from a valid Error, Reject, Abort or NAK); its output schema declares
  every summary key (#2614). ([2b0b6e2](https://github.com/jscott3201/rusty-bacnet/commit/2b0b6e20f3096ade362caace07fc10755876c744))

- **Breaking (Rust API):** `bacnet_ops::decode::frame::FrameSummary` renames
  `link` to `link_message`, adds `original_source`, a forwarded message's
  originating address, and `parse_error`, set only when a header fails to
  decode; `Link` adds `original_source`, and `Framing` is non-exhaustive
  (#2614). ([2b0b6e2](https://github.com/jscott3201/rusty-bacnet/commit/2b0b6e20f3096ade362caace07fc10755876c744))

- **Breaking (Rust API):** The client builders' `segmentation(..)` replaces
  `segmented_response_accepted(..)`, and `apdu_segment_timeout_ms(..)` is new (#2617). ([72d66e9](https://github.com/jscott3201/rusty-bacnet/commit/72d66e956b1178d70dd812dd5c786c4bbd822a60))

- **Breaking (Rust API):** `ClientConfig::segmentation` (default SEGMENTED_BOTH) replaces
  `segmented_response_accepted`: the client takes segmented answers and notifications only while it
  receives segments, and segments long requests only while it transmits. `apdu_segment_timeout_ms` is
  new (#2617). ([72d66e9](https://github.com/jscott3201/rusty-bacnet/commit/72d66e956b1178d70dd812dd5c786c4bbd822a60))

- **Breaking (Python API):** `await endpoint.client()` on `BipEndpoint`,
  `ScEndpoint` and `MstpEndpoint` returns a `BACnetClient` on the endpoint's
  one address, with every call a standalone client has; `EndpointClient` is
  removed (#2617). ([394fd79](https://github.com/jscott3201/rusty-bacnet/commit/394fd7907925881c45a9461171e9d9d61d6ca2bb))

- **Breaking (Rust API):** `EndpointSession::with_server(builder)` has the
  session build, own and stop first a full `BACnetServer` on its address;
  `server()` now borrows that server, and `cloned_server_handle()` is gone
  (#2617). ([8e80472](https://github.com/jscott3201/rusty-bacnet/commit/8e8047285c229ce76ba04da350722a96fec509f2))

- **Breaking (wire, Python API):** The endpoint classes' `segmentation` defaults to `Segmentation.SEGMENTED_BOTH`,
  which the endpoint's server and `client()` both follow, and no value is refused any more (#2617). ([72d66e9](https://github.com/jscott3201/rusty-bacnet/commit/72d66e956b1178d70dd812dd5c786c4bbd822a60))

- **Breaking (Python API):** `await endpoint.server()` on `BipEndpoint`,
  `ScEndpoint` and `MstpEndpoint` returns the `BACnetServer` the endpoint
  runs on its one address, with a standalone server's calls; the endpoint
  starts and stops it. `EndpointServer` is removed (#2617). ([373144f](https://github.com/jscott3201/rusty-bacnet/commit/373144f0546c02e0ae4279c4e2e073c46da4e50d))

- **Breaking (Python API):** the endpoints take `BACnetServer`'s
  `mutation_policy`, `cov_policy` and `time_sync_policy`; without the first
  their server is read-only, without the last it ignores time
  synchronization. `device_write_policy`, `services` and the
  `responder_declined` status key go (#2617). ([373144f](https://github.com/jscott3201/rusty-bacnet/commit/373144f0546c02e0ae4279c4e2e073c46da4e50d))

- **Breaking (wire):** a Python endpoint answers Who-Is, Who-Has and every
  service a standalone server executes, where it rejected all but
  ReadProperty and its opt-in Device WriteProperty and ReinitializeDevice;
  its Device lists that set, with services the read-only server denies
  (#2617). ([373144f](https://github.com/jscott3201/rusty-bacnet/commit/373144f0546c02e0ae4279c4e2e073c46da4e50d))

- **Breaking (wire):** a Python endpoint answers DeviceCommunicationControl,
  and ReinitializeDevice without a handler, with an Error
  (SERVICE_REQUEST_DENIED) where it sent a Reject, and its COV subscribers
  hear a peer's allowed writes; time synchronization stays off unless asked
  for (#2617). ([373144f](https://github.com/jscott3201/rusty-bacnet/commit/373144f0546c02e0ae4279c4e2e073c46da4e50d))

- **Breaking (Rust and Python API):** An endpoint's client and server share
  its 256 invoke IDs by reserves: with both roles the client always finds 128
  and may hold 192 (all 256 before), the server 64 and up to 128. One role
  alone may take all 256 (#2617). ([5a09b1a](https://github.com/jscott3201/rusty-bacnet/commit/5a09b1a2a9daff080fd9ffd25062313f273c1957))

- **Wire:** An endpoint session's server executes AcknowledgeAlarm and the
  three COV subscriptions, and acknowledges ConfirmedEventNotification and
  ConfirmedTextMessage, each of which a 0.15.0 endpoint rejected (#2617). ([0162ee1](https://github.com/jscott3201/rusty-bacnet/commit/0162ee10afa817d734bc5c37bd686cacfd76e7c0))

- **Wire:** On an endpoint session of both roles, the source Audit records'
  target timestamps are the server clock's date and time, not sequence
  numbers (#2617). ([0162ee1](https://github.com/jscott3201/rusty-bacnet/commit/0162ee10afa817d734bc5c37bd686cacfd76e7c0))

- **Breaking (wire):** An endpoint session's server runs its background work
  over the session's database: event detection and intrinsic reporting send
  notifications, Schedules write their targets and Trend Logs log, where a
  0.15.0 endpoint only served those objects' properties (#2617). ([0162ee1](https://github.com/jscott3201/rusty-bacnet/commit/0162ee10afa817d734bc5c37bd686cacfd76e7c0))

- **Rust API:** An endpoint session with a server role counts the requests its
  server is handed in `server_seat_counters`, so `PolicyCountersSnapshot`'s
  `confirmed_full_drops` and `unconfirmed_full_drops` stay 0 there (#2617). ([0162ee1](https://github.com/jscott3201/rusty-bacnet/commit/0162ee10afa817d734bc5c37bd686cacfd76e7c0))

- **Breaking (wire):** An endpoint session given no `with_server` builder is
  read-only: writes, creates, deletes, ReinitializeDevice and
  DeviceCommunicationControl get an Error (SERVICE_REQUEST_DENIED) where
  they got a Reject, and time synchronization is ignored (#2617). ([0162ee1](https://github.com/jscott3201/rusty-bacnet/commit/0162ee10afa817d734bc5c37bd686cacfd76e7c0))

- **Breaking (wire):** An endpoint session with a server role always runs the
  full server: it answers Who-Is, Who-Has and every read service, where it
  rejected all but ReadProperty, and its Device lists the server's services,
  those the read-only server denies included (#2617). ([0162ee1](https://github.com/jscott3201/rusty-bacnet/commit/0162ee10afa817d734bc5c37bd686cacfd76e7c0))

- **Breaking (Rust API):** A session with a server role needs a Device
  identity: its start refuses one without, before the link starts (#2617). ([0162ee1](https://github.com/jscott3201/rusty-bacnet/commit/0162ee10afa817d734bc5c37bd686cacfd76e7c0))

- **Breaking (Rust API):** An endpoint session's stop settles its objects'
  saves as a standalone server's stop does: a database guard held at that
  moment hands the settling to a task, so the stop may return before
  storage is settled
  ([details](docs/rust-api.md#endpoint-shutdown-and-the-object-database),
  #2617). ([1084357](https://github.com/jscott3201/rusty-bacnet/commit/10843571a8057c0687f4a031f8adf78375354987))

- **Breaking (Rust API):** `bacnet_endpoint::identity::client_config` and `apply_to_client_config`
  also give the client the identity's segmentation and segment timeout, as an endpoint session's
  client has them (#2617). ([72d66e9](https://github.com/jscott3201/rusty-bacnet/commit/72d66e956b1178d70dd812dd5c786c4bbd822a60))

- **Breaking (wire):** `DeviceIdentity::new` defaults to SEGMENTED_BOTH, so a
  Rust server or endpoint built from it, and a Python endpoint, announces and
  serves segmentation both ways (#2617). ([72d66e9](https://github.com/jscott3201/rusty-bacnet/commit/72d66e956b1178d70dd812dd5c786c4bbd822a60))

- **Breaking (Rust API):** `bacnet_endpoint_core::endpoint_ingress::IngressReceivers` is
  `#[non_exhaustive]` and has a new field for the client seat (#2617). ([c0f0ceb](https://github.com/jscott3201/rusty-bacnet/commit/c0f0ceb83b4a8dc64a8233209a6fb14f7805f01c))

- **Rust API:** A DeviceCommunicationControl the session's full server accepts
  binds the whole node: the client's requests and
  `broadcast_i_am()` fail with the new `Error::InitiationDisabled { sent }`,
  unless an operator starts a client with `with_node_dcc_override` (#2617). ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- **Rust API:** `EndpointSession::with_server` needs a session identity and
  serves the node's Device: the smaller largest APDU, the session's APDU
  timing and, on a `Both` session, the client's services too; a contradicting
  builder or database is refused (#2617). ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- `bacnet_ops` reads, batches and watches treat a request the node's
  DeviceCommunicationControl stopped as the client's own failure, and the
  `bacnet` tool's write ledger records one stopped before it went out as not
  sent (#2617). ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- **Breaking (wire):** Python `BACnetServer()` segments both ways by default, as the Rust server
  and the endpoints do: its Device states SEGMENTED_BOTH, and it reassembles segmented requests
  and sends long answers in segments (#2617). ([3cde277](https://github.com/jscott3201/rusty-bacnet/commit/3cde277e4bf687443497cb3b8f928a03802d9798))

- **Rust API:** A server's start checks its settings (Audit Reporters and
  their recipient, device bindings, segment timeout, budgets and policies)
  before the Device identity and the database, so a configuration with
  several faults may report a different one first (#2617). ([5a09b1a](https://github.com/jscott3201/rusty-bacnet/commit/5a09b1a2a9daff080fd9ffd25062313f273c1957))

- **Breaking (wire):** An endpoint session segments in both roles and both directions as its Device
  identity says, and its client now follows the identity's Segmentation_Supported, Max_Segments_Accepted
  and APDU_Segment_Timeout rather than settings of its own (#2617). ([72d66e9](https://github.com/jscott3201/rusty-bacnet/commit/72d66e956b1178d70dd812dd5c786c4bbd822a60))

- **Breaking (Rust API, Python API):** Endpoint sessions default to a 6000 ms
  APDU timeout and 3 retries, which time the node's client requests, a seated
  server's confirmed notifications and its Device's APDU_Timeout and
  Number_Of_APDU_Retries (#2617). ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- **Breaking (Rust API):** `TransportPort::abort` takes `&self`, and the new
  `NetworkLayer::abort` ends a shared layer at once, so a dropped
  `EndpointSession` aborts its link even while its `client()` lives: the
  port is let go of and the client's sends fail (#2617). ([3129829](https://github.com/jscott3201/rusty-bacnet/commit/312982962b167e39ebd853ed10a5ea28f72b6236))

- **Breaking (Rust API):** `TransportPort::stop` and `NetworkLayer::stop` take `&self`, so a link stops while others hold it, and every later send fails with a `NotConnected` transport error. `EndpointSession::stop` with a live `client()` now finishes in one call (#2617). ([3054b8e](https://github.com/jscott3201/rusty-bacnet/commit/3054b8e4fd92d729ed4abdb6feac138b169531f4))

- The frame decode tree counts nesting within each service parameter, so a
  value as deep as its decoder takes it keeps its named fields; where a
  named service's tags don't frame it says `tag walk stopped: ...` as why,
  except for DeviceCommunicationControl and ReinitializeDevice (#2618). ([e91cc68](https://github.com/jscott3201/rusty-bacnet/commit/e91cc6862d3c00d04a9501a48d42e4e7339df22f))

- **Python API:** the error a read raises for a value whose framing breaks
  names the innermost tag left open, or the tag at fault, and its offset
  (#2618). ([6bb6b50](https://github.com/jscott3201/rusty-bacnet/commit/6bb6b5069573a1fe5074cf0255d1739856fea1c6))

- **Breaking (Python API):** a read value with a context tag and no typed
  form (a vendor property, a typed read that fails to decode) is `tagged`,
  not one `application_data` blob: `.value` is the tree of its tags as
  `TagNode` records, `.octets` exactly as served (#2618). ([6bb6b50](https://github.com/jscott3201/rusty-bacnet/commit/6bb6b5069573a1fe5074cf0255d1739856fea1c6))

- **Breaking (CLI JSON):** the CLI, TUI and MCP show a value with a context
  tag and no decoded form as its tags, not `[raw ..]`; its JSON `decoded` is
  one `tagged` element, the octets under `fields.data`, where it was a list
  with a `{"raw": ...}` item per context element (#2618). ([6bb6b50](https://github.com/jscott3201/rusty-bacnet/commit/6bb6b5069573a1fe5074cf0255d1739856fea1c6))

- The frame decode tree in the TUI capture screen, MCP `bacnet_decode` and
  Python shows an MS/TP data CRC as `valid` or `mismatch` with its span,
  never its value, and a frame whose CRC fails keeps its Data field
  (#2633). ([97af213](https://github.com/jscott3201/rusty-bacnet/commit/97af213f5c2b07d45bfcbec241a240dc766f5287))

- **Breaking (Rust API):** `SessionConfig::queue_capacity` defaults to 256,
  `PolicyCountersSnapshot` gains four `*_full_drops` counts and is
  non-exhaustive, and `ClassifierExit::PolicyRouteFull`,
  `PolicyReason::RouteFull` and `SessionExit::Ingress` are removed (#2635). ([d10ae5e](https://github.com/jscott3201/rusty-bacnet/commit/d10ae5e6b46a9b78a6294afafe3343b6d99a5e3a))

- Each documentation-site sample stays on the last release until it changes,
  then follows the `dev` branch; its page says which, how to install it and
  where the release's copy is, and the release pins, builds and runs the
  samples against the published crates and wheels (#2648). ([7008452](https://github.com/jscott3201/rusty-bacnet/commit/700845275ac386aea143690deff35e7f8866abfa))

- **Wire:** A routed request the device answered after a retry or in segments
  frees its router and network at once instead of holding them for the APDU
  timeout times the attempts; a stale reason-4 reject it could draw is counted
  in `BACnetClient::too_long_reject_drops()` (#2651). ([0b475c5](https://github.com/jscott3201/rusty-bacnet/commit/0b475c5b5ed111d6589c133d0b8a8833ed536436))

- **Breaking (Rust API):** `BACnetClient::cov_notifications()` yields a
  `CovEvent`, `Object` or `Multiple`, so a SubscribeCOVPropertyMultiple
  subscription's notifications arrive on it in order with the others; the ack
  policy takes a `&CovEvent` (#2654). ([e0fa3cb](https://github.com/jscott3201/rusty-bacnet/commit/e0fa3cbcb695150987a7c56f903fc2068b50b94a))

- **Wire:** the COVNotificationMultiple decoder accepts a timestamp and times
  of change that disagree (the clause asks for both or neither): it decodes
  with the times it carried, a confirmed one is acknowledged, and it is
  published. It was rejected. The encoder stays strict (#2654). ([e0fa3cb](https://github.com/jscott3201/rusty-bacnet/commit/e0fa3cbcb695150987a7c56f903fc2068b50b94a))

- **Breaking (Python API):** `cov_notifications()` also yields
  `CovNotificationMultiple`, with or without a `subscribe_cov_property_multiple`
  subscription (an unsubscribed broadcast); both classes gain `kind`,
  `"object"` or `"multiple"` (#2654). ([e0fa3cb](https://github.com/jscott3201/rusty-bacnet/commit/e0fa3cbcb695150987a7c56f903fc2068b50b94a))

- **Breaking (Rust API):** `configure_routed_path_max_npdu` refuses a limit that leaves no request the 50-octet minimum APDU after the routed header (under 66 on B/IP, 61 on MS/TP) with `Error::InvalidArgument`; such a limit failed every request before (#2667). ([bbc8b5c](https://github.com/jscott3201/rusty-bacnet/commit/bbc8b5c803c633aa14a2bacbbdc954615c380a38))

- **Breaking (Rust API):** `configure_routed_path_max_npdu` and `clear_routed_path_limit` are synchronous and apply at once: they wait neither out the hold a routed request with no answer leaves nor for a request on the path; one waiting out the hold goes sized to the new limit (#2667, #2683). ([eb05b52](https://github.com/jscott3201/rusty-bacnet/commit/eb05b52ab0898bbb79961b413cbc2850d823aad7))

- A no_std router image links port isolation whether or not it marks a port:
  2.5 to 3.0 KB more code on the four checked targets and 8 octets more RAM,
  so its size budgets rose (#2684). ([2f0c72c](https://github.com/jscott3201/rusty-bacnet/commit/2f0c72c3e230f65819f7e38e8761b950b8121dc3))

- **Breaking (Rust API):** `RouterPort` is `#[non_exhaustive]` and built with
  `RouterPort::new(transport, network_number)`, so a later per-port setting
  isn't a breaking change (#2684). ([2f0c72c](https://github.com/jscott3201/rusty-bacnet/commit/2f0c72c3e230f65819f7e38e8761b950b8121dc3))

- **Breaking (Python API):** endpoint `add_*` calls now refuse a duplicate name or identifier, instance 4194303 and a non-finite Analog Input value at the call, not at start (#2688). ([d97b759](https://github.com/jscott3201/rusty-bacnet/commit/d97b759a15542efe73f2489ab9fca2e0c34c3d90))

- **Breaking (Rust API):** `ConstructedElement` gains `BdtEntry` and `FdtEntry` (so `ALL` holds 30), and `split_elements` refuses a value of more than 10,000 elements, the bound the list codecs keep (#2690). ([8771c9a](https://github.com/jscott3201/rusty-bacnet/commit/8771c9a26b174642a1996d4b210acbfe23cb994a))

- **Wire:** A B/IP device on a loopback `interface` whose socket is bound to `0.0.0.0` no longer broadcasts to 255.255.255.255, which the host routed onto the LAN: the send fails, counted, and a BBMD still forwards to its peers and foreign devices. Part of #2691. ([79166e1](https://github.com/jscott3201/rusty-bacnet/commit/79166e1d35a01dba0595680dacb1d42602e076de))

- **Breaking (Rust and Python API):** a BACnet/SC reconnect `max_delay_ms` may
  be at most 600,000 ms (`ScReconnectConfig::MAX_DELAY_MS`, the most Annex
  AB.6.1 lets the reconnect wait grow to) instead of 24 hours; validation
  refuses a larger value (#2708). ([fec92d7](https://github.com/jscott3201/rusty-bacnet/commit/fec92d78fb7d8f59c96b37e931a87b3491d7daf6))

- **Breaking (wire):** a confirmed request to a station on another network
  whose MAC is a broadcast or group there (`0xFF`; two octets beginning
  `0x00` or `0xFF`; `0xFFFFFF`; six beginning `FF:FF:FF:FF`) is refused
  before anything is sent, and so are those bacnet-ops addresses (#2709). ([8a56fbb](https://github.com/jscott3201/rusty-bacnet/commit/8a56fbbecee2cb23ea1fe0ad5b210c9e4749a344))

- **Breaking (Rust API):** `ConstructedElement` gains `HostNPort` (so `ALL` holds 31), which `property_element` names for a Network Port's FD_BBMD_Address and BACnet_IP_Global_Address (#2710). ([eaafade](https://github.com/jscott3201/rusty-bacnet/commit/eaafadee389fa0e3665d7c8db321ab3c555e2c0a))

- **Breaking (Python API):** a Network Port's FD_BBMD_Address and BACnet_IP_Global_Address read as `host_n_port`, the address text a BDT row gives its BBMD, with exact octets; the CLI, TUI and MCP show them that way too (#2710). ([eaafade](https://github.com/jscott3201/rusty-bacnet/commit/eaafadee389fa0e3665d7c8db321ab3c555e2c0a))

- **Breaking (Rust API):** `ControlAuthContext` gains `class`, the
  `ControlClass` the control is decided and counted under, so an authorizer
  can tell a table query from another network (`InitQuery`) from an update
  (`InitMgmt`) directly (#2715). ([8a513c1](https://github.com/jscott3201/rusty-bacnet/commit/8a513c1ecd060e0612da3ff2c4e4063dd6c23e47))

- **Breaking (Rust API):** `BACnetRouter`'s control gate decides
  routing-table queries from another network: `ControlPolicy::Hardened`
  refuses them unless an authorizer allows, an authorizer is asked about
  each, and `ControlDecisionCounters` gains `init_query` (#2715). ([8a513c1](https://github.com/jscott3201/rusty-bacnet/commit/8a513c1ecd060e0612da3ff2c4e4063dd6c23e47))

- **Breaking (wire):** a router drops an Initialize-Routing-Table update
  that carries an SNET, so one from another network, unless
  `RouterOptions::remote_table_updates()` (`Options::remote_table_updates`
  in `bacnet-router-core`) is on. Local updates and table queries are
  unchanged (#2717). ([8a513c1](https://github.com/jscott3201/rusty-bacnet/commit/8a513c1ecd060e0612da3ff2c4e4063dd6c23e47))

- ConfirmedPrivateTransfer takes either acknowledgement on the raw request,
  as vendor devices answer it both ways; the typed call reports a
  Simple-ACK as `Error::UnexpectedAck`, since it carries no vendor or
  service number (#2721). ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- **Wire:** a client's routed confirmed request whose router is the link's
  broadcast or a group address is refused before anything is sent, in Rust
  and Python alike; name the router's own address, or reach the network by
  `Station::routed_via_local_broadcast` (#2722). ([8a56fbb](https://github.com/jscott3201/rusty-bacnet/commit/8a56fbbecee2cb23ea1fe0ad5b210c9e4749a344))

- **Breaking (Rust API):** a routed confirmed request that its router
  refuses at the network layer (no route, an addressing error, other) ends
  at once as the new `Error::NetworkRejected`, naming the router, the
  network and the reason, instead of running to its timeout (#2724). ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- **Breaking (Rust API):** `TsmResponse::NetworkPathTooLong` is replaced by
  `TsmResponse::Failed`, which holds the error a request ends with when its
  router refuses it or the device sends the wrong kind of acknowledgement,
  such as `Error::RoutedPathTooLong` (#2724, #2721). ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- `FileTagsPersistence` errors name the file's path, and a file saved for
  another object names both objects and how to go on: remove or move it, or
  give each object a path of its own (#2730). ([0c1095e](https://github.com/jscott3201/rusty-bacnet/commit/0c1095eca2bbb5e8966ef620b51619eb3f2c1248))

- **Breaking (wire):** the server starts no confirmed notification, write or
  read to a station on another network whose MAC is a broadcast or group form
  there (`0xFF`, `0xFFFFFF`, six octets starting `FF:FF:FF:FF`, LonTalk
  forms); it skips and counts it, and unconfirmed ones still go (#2732). ([f74b280](https://github.com/jscott3201/rusty-bacnet/commit/f74b28014639d6ba436590801fe877aff6b1ef31))

- **Breaking (Rust API):** `Target::RoutedMac` gains `one_station`, `DeviceAddress::marked` builds a marked address, and `DeviceAddress` converts to a marked `Station` (#2738). ([5034051](https://github.com/jscott3201/rusty-bacnet/commit/5034051822f2227bab3ea4757586018573fb01b2))

- **Wire:** At a window above one, the client sends segment zero of a segmented request alone and
  takes the window from its answer. A peer leaving it unanswered (offline, slow, or never answering
  it alone) costs one segment timeout, then gets whole first windows until it answers at once (#2742). ([29c92e4](https://github.com/jscott3201/rusty-bacnet/commit/29c92e43147f5f8059cda465129fe85dec6fd809))

- **Wire:** The full server reassembles segmented requests with the client's receiver: it
  acknowledges segment zero at once at any proposed window, and counts each window from its last
  acknowledgment, positive or negative (#2742). ([29c92e4](https://github.com/jscott3201/rusty-bacnet/commit/29c92e43147f5f8059cda465129fe85dec6fd809))

- **Breaking (Python API):** every `BACnetServer.add_*` builder refuses at the
  call a repeated identifier (once a silent replacement), a duplicate name
  (once a `start()` error) and instance 4194303, and an Analog Input a
  non-finite value (#2711, #2748). ([3100b05](https://github.com/jscott3201/rusty-bacnet/commit/3100b057a0f5d0aed8e47ef27f0548fd7749cff2))

- `ObjectDatabase::release_outputs` calls the new `Timed::release_output`, which lets go of what a start drove and keeps the object's state: a Load Control keeps its request across a refused start (#2752). ([63d6e51](https://github.com/jscott3201/rusty-bacnet/commit/63d6e51fddf5e83e00c58a2f3fe669bb5c817776))

- **Breaking (Rust API):** A refused server `build()` or `BACnetServer::start` returns `StartError`, which hands back the database it took, with a registered Network Port it published put back, so the same objects can start again (#2752). ([63d6e51](https://github.com/jscott3201/rusty-bacnet/commit/63d6e51fddf5e83e00c58a2f3fe669bb5c817776))

- **Breaking (Rust API):** `EndpointSession::policy_counters` is a plain
  method, no longer `async`: it never waits (#2759). ([ac17eae](https://github.com/jscott3201/rusty-bacnet/commit/ac17eaeccac9a6118dcc51b6320dc34fbe3cc6d3))

- **Breaking (Rust API):** the endpoint builders (`build_session`,
  `build_loopback_session`, `build_hub_session` and the rest) and
  `EndpointSession::start` return `StartError`, which hands back the object
  database: a builder's as given, and a start's once a refusal ends the
  session (#2766). ([68c642b](https://github.com/jscott3201/rusty-bacnet/commit/68c642b6bcbe84816bda100f071a07c5c6b3771c))

- An endpoint session's `stop()` returns with its server's handle on the object database let go of, where the server used to let it go a runtime turn later (#2766). ([68c642b](https://github.com/jscott3201/rusty-bacnet/commit/68c642b6bcbe84816bda100f071a07c5c6b3771c))

- A dropped local call that has taken its locks may still make its change. A
  dropped local write lets go of its staged save when its task next runs, not
  in the drop, so `try_read` or `try_write` right after can find the lock still
  queued for (#2772). ([c82e074](https://github.com/jscott3201/rusty-bacnet/commit/c82e07499e57a6898ce0329ec1d2dd6ffc5db0ee))

- **Breaking (CLI):** an unknown `--format`, or one the command doesn't print
  (only `inventory` prints `csv`; `tui` and `mcp` take no `--format` or
  `--json`), is a usage error (status 2) naming the formats it prints, not the
  default output (#2778). ([8d95df9](https://github.com/jscott3201/rusty-bacnet/commit/8d95df9845b1d8600278ab33da806b4a0529866f))

- A dropped `tick_schedules` or `poll_trend_logs` that has taken the database
  may still make its whole pass. If a tick's task is mid-poll on another
  thread as the tick is dropped, one write already under way may still land
  and the next tick may find that Command or Channel busy (#2781). ([f9f354a](https://github.com/jscott3201/rusty-bacnet/commit/f9f354a5c27201fb4c096b6f5fcc0361f2f95d44))

- **CLI:** `subscribe --json` prints JSON Lines throughout: its first object,
  now `type` `subscribed`, is one line, not pretty-printed. `capture` lines
  gain `type` `packet`. A stream that fails once running ends with an `error`
  line (#2783). ([07f5039](https://github.com/jscott3201/rusty-bacnet/commit/07f50394df4c55ddd2259cca17a420836deff5b6))

- **Breaking (CLI):** `subscribe` prints a notification's sender (`source_mac`
  in JSON, `source=` in text) in the link's form, as `discover` prints a
  peer: `192.168.1.10:47808` on BACnet/IP and `mstp:5` on MS/TP, not hex
  octets (#2783). ([07f5039](https://github.com/jscott3201/rusty-bacnet/commit/07f50394df4c55ddd2259cca17a420836deff5b6))

- The TUI's watch rows follow their device instance to a new address once
  the hub's own reads find it there, with a notice; a device that won't say
  which it is is watched at its address, as before (#2795). ([ccc0851](https://github.com/jscott3201/rusty-bacnet/commit/ccc0851d5372c98ae55a2f18bbae47c6c4087e5f))

- **Breaking (Rust API):** placing a device by instance sends a Who-Is and
  asks each claim (about half a second, 3 s routed; a silent claim about 24
  s), may fail as `NotConfirmed` or `TableFull`, and never moves the handles
  already following the device (#2824). ([ab2847c](https://github.com/jscott3201/rusty-bacnet/commit/ab2847c343cc2e90bcc80b1586c7ff5f510e6e3d))

- **Breaking (Rust API):** `ObjectDatabase::with_object_adapter` returns
  `AdapterRefused` on a refusal. An object the callback left that is newer
  than the claimed Protocol_Revision is taken out quietly, commanding no
  output, and handed back in it, so it is never served (#2846). ([a7ac62e](https://github.com/jscott3201/rusty-bacnet/commit/a7ac62e9604ba613abc948a3e5951df6514e359b))

- **Breaking (wire):** a Channel of a device claiming Protocol_Revision 22
  or 23 refuses a write of an xy colour or a colour command to its
  Present_Value; a device claiming 24 takes them as before, and can't
  lower its claim while a Channel holds one (#2846). ([a7ac62e](https://github.com/jscott3201/rusty-bacnet/commit/a7ac62e9604ba613abc948a3e5951df6514e359b))

- **Breaking (Rust API, wire):** the claimed Protocol_Revision is a setting
  on the Device identity (22, the default, 23 or 24). The Device, the PICS
  and both "supported" bit strings follow it, and an object or standard
  property newer than the claim is refused when added, by its identifier
  (#2846). ([a7ac62e](https://github.com/jscott3201/rusty-bacnet/commit/a7ac62e9604ba613abc948a3e5951df6514e359b))

- Every firmware image names the Protocol_Revision its Device claims: the
  objects, points, reporting and enrollment images take
  `objects::CLAIMED_REVISION`, as the device image takes its own (#2847). ([53f1d71](https://github.com/jscott3201/rusty-bacnet/commit/53f1d71d766d33bd135252fcc3c11d92157c85e3))

- **Breaking (Rust API):** the router core's `Discard::SourceTooLong` is now
  `Discard::LinkSourceLength`, as it also covers an empty link source (#2851). ([959df6d](https://github.com/jscott3201/rusty-bacnet/commit/959df6d619db0b0079c46eb734f5c2d7a24981f7))

- **Breaking (Rust API):** `ScInspectedCertificate` gains `spki_sha256`, the
  key pin of each certificate, and is now `#[non_exhaustive]` (#2855). ([7687266](https://github.com/jscott3201/rusty-bacnet/commit/7687266760449726093d3c94bdc70b387e43e027))

- **Dependencies:** BACnet/SC needs aws-lc-rs 1.19 and tokio-rustls 0.26.6;
  rustls moves to 0.23.47 and the other dependencies to their newest
  compatible releases (#2871). ([80ac7cf](https://github.com/jscott3201/rusty-bacnet/commit/80ac7cfec23c74f00447b160ddec61ed4ed6209d))

- **Wire:** BACnet/SC nodes and hubs now offer the hybrid key exchanges
  X25519MLKEM768 and SecP256r1MLKEM768 ahead of the classical groups, so the
  first TLS message grows to about 1.5 kB. Peers without a hybrid connect as
  before; a hub picks the hybrid whenever a client names one (#2871). ([ffe47a1](https://github.com/jscott3201/rusty-bacnet/commit/ffe47a1e1c2319d0f138291410804bb272108efa))

- **Breaking (Rust API):** `ScHubStatus` gains `key_exchange_policy` and
  `key_exchange_fips_fallback`, and `ScHubOutcomeCounts` gains
  `key_exchange_refusals`. Library builds no longer compile TLS 1.2 into
  tokio-rustls; BACnet/SC was already TLS 1.3 only (#2871). ([ffe47a1](https://github.com/jscott3201/rusty-bacnet/commit/ffe47a1e1c2319d0f138291410804bb272108efa))

- **Breaking (Rust API):** `ScTlsPeerInfo` loses the `protocol_version()` and
  `cipher_suite()` strings for a typed `session()`; `ScHubStatus`, `Pics` and
  `PicsConfig` gain fields; `BACnetServer::generate_pics` returns a `Result`
  (#2871). ([8c6188d](https://github.com/jscott3201/rusty-bacnet/commit/8c6188de9b6961051e11666ec09cbb82bd97b9ed))

- **Wire:** The BACnet/SC hub and direct listener move to tokio-tungstenite
  0.30 and refuse a WebSocket upgrade whose Sec-WebSocket-Key is not 16
  octets in base64, so a non-conforming node that 0.29 accepted is now
  refused and logged (#2871). ([80ac7cf](https://github.com/jscott3201/rusty-bacnet/commit/80ac7cfec23c74f00447b160ddec61ed4ed6209d))

- **Breaking (Rust API):** `ScHubStatus` gains `authentication_policy` and is
  now `#[non_exhaustive]`: read its fields, and match it with `..`. A TLS
  handshake message over the library's size limit is the new
  `ScTlsFailure::HandshakeMessageTooLarge` (#2872). ([9d47727](https://github.com/jscott3201/rusty-bacnet/commit/9d477275c031eb3a1852baa1388a60f1135431c8))

- **Wire:** under `prefer-hybrid`, a BACnet/SC direct listener ends on a
  hybrid key exchange whenever the dialling node offers one, wherever it lists
  it, as a hub already did; a node that lists a classical group first takes
  one more round trip (#2887). ([9f8eb76](https://github.com/jscott3201/rusty-bacnet/commit/9f8eb761fae31d37bec81318c43352d3906c9369))

- **Breaking (Rust API):** `ScHubOutcomeCounts` gains `peer_chain_refusals`
  and becomes `#[non_exhaustive]`, so the hub's next counters are not
  breaking changes; `ScCertificateRejection` gains `TooManyCertificates`,
  which names the count and the limit (#2891). ([9f8eb76](https://github.com/jscott3201/rusty-bacnet/commit/9f8eb761fae31d37bec81318c43352d3906c9369))

- A confirmed request reads its APDU timeout, retries and segment timeout from
  the client's configuration rather than under the transaction state
  machine's lock, which it no longer takes for that on every request (#2896). ([377f8b7](https://github.com/jscott3201/rusty-bacnet/commit/377f8b776cfb0ad420301844f7b564d339c06160))

- **Breaking (wire):** A BACnet/SC hub keys each sender's broadcast budget by
  the client's verified certificate, not by the connection, so reconnects,
  parallel connections and clients sharing a certificate spend one budget and
  broadcasts it used to relay can be dropped (#2900). ([277c3d2](https://github.com/jscott3201/rusty-bacnet/commit/277c3d261d520244b99bd3aecc0f19ce9b1a1292))

- A BACnet/SC hub's `handshake_count` (Rust `ScHubStatus`, Python `status()`)
  counts each connection from accept until it registers or ends, as the
  admission check does, and no longer counts a replaced registration while
  its connection closes (#2914). ([dc3ada5](https://github.com/jscott3201/rusty-bacnet/commit/dc3ada504661e4076e7e30deea981a1fce08ecc9))

- **Breaking (Rust API):** the `Debug` output of
  `DeviceCommunicationControlRequest` and `ReinitializeDeviceRequest` shows
  whether a password is present, never its text, so a debug log of a
  decoded request no longer prints it (#2915). ([34c177c](https://github.com/jscott3201/rusty-bacnet/commit/34c177cb5b1c984fb63be700e4862eaf065f33b5))

- **Breaking (Rust API):** `ServerConfig` has a new `password_throttle` field
  and `DccOutcomeCounters` a new `throttled_total`; the server builders take
  `password_throttle`, `BACnetServer::reinit_outcome_counters` counts
  ReinitializeDevice password refusals, and Python has both (#2915). ([34c177c](https://github.com/jscott3201/rusty-bacnet/commit/34c177cb5b1c984fb63be700e4862eaf065f33b5))

- The NPDU, B/IP and MS/TP codecs, the router core and the BACnet/SC and
  Ethernet frame decoders refuse unchecked indexing, `unwrap`, `expect`
  and `panic!` at lint time; the B/IP codec and the two transport decoders
  also refuse arithmetic that can overflow (#2916). ([2beaa15](https://github.com/jscott3201/rusty-bacnet/commit/2beaa15962e24f4cb4ba03fc36090505b8995462))

- A server encodes ReadPropertyMultiple results straight into its reply
  (no four buffers per row), looks each object up once and checks each value
  once, and decodes the request before the database read guard, so a
  malformed one isn't kept waiting by a writer. Clients don't copy the
  values (#2918). ([7a452c5](https://github.com/jscott3201/rusty-bacnet/commit/7a452c5e649c12c45fc43c82048f3d35d3568952))

- **Breaking (Rust API):** A ReadPropertyMultiple result's value is `Bytes`, a
  slice of the ACK it was decoded from, and `ReadPropertyMultipleACK::decode`
  takes `&Bytes` (#2918). ([7a452c5](https://github.com/jscott3201/rusty-bacnet/commit/7a452c5e649c12c45fc43c82048f3d35d3568952))

- GetEventInformation reads each Notification Class once per request, not once per object it summarizes: on a 4,000-object device with 20 classes a request takes about 0.8 milliseconds instead of 2.0. GetAlarmSummary and GetEnrollmentSummary are unchanged (#2920). ([ce6aa01](https://github.com/jscott3201/rusty-bacnet/commit/ce6aa017579006469bbd46e97add93a836a0e2c4))

- GetEventInformation, GetAlarmSummary and GetEnrollmentSummary read only the objects
  that can be in their answer, through an index the object database keeps, not
  every object: far less work on a large device with few alarms (#2920). ([7722650](https://github.com/jscott3201/rusty-bacnet/commit/7722650711340e9785f7099489aee626f23b19ec))

- `max_objects` in the GetEventInformation, GetAlarmSummary and
  GetEnrollmentSummary budgets (4,096) now limits the objects one request reads,
  not the size of the database. GetEventInformation counts every Notification
  Class too (#2920). ([7722650](https://github.com/jscott3201/rusty-bacnet/commit/7722650711340e9785f7099489aee626f23b19ec))

- **Breaking (wire):** an object in NORMAL with nothing to acknowledge no longer
  fails GetEventInformation by naming a missing Notification Class, nor a
  GetEnrollmentSummary whose acknowledgment, event-state, event-type or
  notification-class filter leaves it out (#2920). ([7722650](https://github.com/jscott3201/rusty-bacnet/commit/7722650711340e9785f7099489aee626f23b19ec))

- **Wire:** GetAlarmSummary and GetEnrollmentSummary list their entries in
  object-identifier order; the order used to change from run to run (#2920). ([7722650](https://github.com/jscott3201/rusty-bacnet/commit/7722650711340e9785f7099489aee626f23b19ec))

- **Breaking (Rust API):** the `bacnet_client::tsm` module is private to
  the crate, and `Tsm`, `TsmConfig`, `TsmResponse` and `CompletionOutcome`
  with it; no public client API handed them out. `Tsm`'s own
  per-destination invoke-ID path is gone (#2924). ([1c9458a](https://github.com/jscott3201/rusty-bacnet/commit/1c9458a0d24375025891e53c7f8b96bbba1ae5ec))

- **Breaking (Rust API):** the COV types take the `Cov` case the other 20
  do: `CovNotificationRequest`, `CovNotificationDelivery`, `CovReference`,
  `CovSubscriptionSpecification`, `CovNotificationValue`,
  `CovNotificationItem`, `CovNotificationMultipleRequest` and
  `CovNotificationDecodeError` (#2924). ([1c9458a](https://github.com/jscott3201/rusty-bacnet/commit/1c9458a0d24375025891e53c7f8b96bbba1ae5ec))

- The frame decoder's field tree rounds the Real and Double values it reads
  tag by tag to six significant digits, as its named values already were, in
  the TUI's capture screen, Python's frame tree and the MCP decode tool
  (#2924). ([1c9458a](https://github.com/jscott3201/rusty-bacnet/commit/1c9458a0d24375025891e53c7f8b96bbba1ae5ec))

- **Breaking (Rust API):** `ReinitializeContext::run_after_reply_for_test`,
  a hidden test hook, is built only with `bacnet-server`'s `test-support`
  feature (#2924). ([1c9458a](https://github.com/jscott3201/rusty-bacnet/commit/1c9458a0d24375025891e53c7f8b96bbba1ae5ec))

- **Breaking (Rust API):** `bacnet_server::handlers` no longer exports the
  unconfigured CreateObject, DeleteObject, file, SubscribeCOV, ReadRange,
  event-summary, AuditLogQuery and list-element handlers, which skipped the
  server's budgets. A running server answers these services (#2924). ([1c9458a](https://github.com/jscott3201/rusty-bacnet/commit/1c9458a0d24375025891e53c7f8b96bbba1ae5ec))

- A server no longer makes a malformed ReadProperty request wait behind a
  writer: when a writer holds the database or waits for it, the request is
  decoded before the server waits for the read guard, and one that doesn't
  decode is rejected at once (#2943). ([19f1b20](https://github.com/jscott3201/rusty-bacnet/commit/19f1b2025e7003fa750c52db225c4d1c8fa1495c))

- **Breaking (Rust API):** `bacnet_ops::format::RawRow` holds its value as
  `Bytes`, so a ReadPropertyMultiple value reaches ops, the `bacnet` tool and
  the MCP server as a slice of the received answer, without the copy each
  value took before; the watch hub keeps copies of its own (#2944). ([6483d39](https://github.com/jscott3201/rusty-bacnet/commit/6483d39629397c5284ca872498b0337b40b6f84d))

- **Breaking (Rust API):** BACnet/SC recovery tries the primary, then the
  failover hub, in every reconnect round. `ScReconnectConfig.max_retries` is
  an `Option<u32>`, and `Some(0)` turns recovery off. ([5db8ea9](https://github.com/jscott3201/rusty-bacnet/commit/5db8ea9f095f7de880650e3665f9a855957e9d37))

- **Python API:** `ScReconnect` reconnect rounds try the primary, then
  `sc_failover_hub`; `max_retries=0` now turns recovery off, and
  `max_retries=None` keeps recovering. ([5db8ea9](https://github.com/jscott3201/rusty-bacnet/commit/5db8ea9f095f7de880650e3665f9a855957e9d37))

- **Wire:** after losing its hub, a BACnet/SC node dials the failover hub in
  the first reconnect round, right after a failed primary dial, instead of
  after every primary retry (about 50 minutes with the defaults). ([5db8ea9](https://github.com/jscott3201/rusty-bacnet/commit/5db8ea9f095f7de880650e3665f9a855957e9d37))

### Removed

- **Breaking (Rust API):** `Error::Encoding(String)` and
  `Error::OutOfRange(String)` are gone: every error the stack returns has a
  typed variant, and no variant is text alone (#1833). ([fb0b4bb](https://github.com/jscott3201/rusty-bacnet/commit/fb0b4bb3cab5e402b1aa8414f676d781ebf6aa12))

- **Breaking (Rust API, Python API):** `BACnetSuccessFilter::from_legacy_bool` and the five-argument `acknowledge_alarm`, which made up its timestamps, are removed (#2559). ([092032b](https://github.com/jscott3201/rusty-bacnet/commit/092032ba532012e984e1301a0ac1cff381a96ccc))

- **Breaking (Rust API):** `ServerRoleHandle`, `RESPONDER_SERVICES`,
  `RESPONDER_OPT_IN_SERVICES`, `ResponderOptIn` and
  `PolicyCountersSnapshot::responder_declined` are gone with the endpoint's
  narrow server role (#2617). ([1084357](https://github.com/jscott3201/rusty-bacnet/commit/10843571a8057c0687f4a031f8adf78375354987))

- **Breaking (Rust API):** The endpoint's narrow server settings are gone:
  `with_device_writes`, `with_reinitialize`, `with_reinit_password`,
  `SessionConfig::read_work_limit`, and the builders' `device_writes`,
  `reinitialize`, `reinit_password` and `read_work_limit` (#2617). ([1084357](https://github.com/jscott3201/rusty-bacnet/commit/10843571a8057c0687f4a031f8adf78375354987))

- **Breaking (Rust API):** The endpoint's narrow requester is removed:
  `ClientRoleHandle`, `bacnet_endpoint::roles` with `Commandability`,
  `cloned_client_handle` and the `EndpointApduDestination` re-export.
  `EndpointSession::client()` returns the full `BACnetClient` (#2617). ([3129829](https://github.com/jscott3201/rusty-bacnet/commit/312982962b167e39ebd853ed10a5ea28f72b6236))

- **Breaking (Rust API):** `SegmentationError::EndpointAckTooLong` and
  `EndpointRequestTooLong` are removed with the endpoint requester that
  returned them (#2617). ([3129829](https://github.com/jscott3201/rusty-bacnet/commit/312982962b167e39ebd853ed10a5ea28f72b6236))

- **Breaking (Rust API):** `bacnet_server::mutation::DeviceWriteAuthorizer`
  is gone with the endpoint's narrow server role, its only user (#2617). ([1864cd6](https://github.com/jscott3201/rusty-bacnet/commit/1864cd6be4b31ce3cb52714c7050202704f7957a))

- **Breaking (Rust API):** `DeviceObject::set_object_list` and
  `DeviceObject::set_database_revision`: the database keeps the local
  Device's Object_List and Database_Revision (`ObjectDatabase::object_list`,
  `ObjectDatabase::set_database_revision`) (#2669). ([171799d](https://github.com/jscott3201/rusty-bacnet/commit/171799d3c704bad52968ff9e99ade26080b1b752))

- A client request takes its APDU timeout and retries from the client's
  configuration alone, which `BACnetClient::apdu_timeout` and `apdu_retries`
  read; the transaction state machine's own copies, which it never used, are
  gone with it, before #2924 made it private (#2896). ([377f8b7](https://github.com/jscott3201/rusty-bacnet/commit/377f8b776cfb0ad420301844f7b564d339c06160))

- **Breaking (Rust API):** `bacnet_server::handlers::handle_reinitialize_device`
  is no longer public: it checked the password without the server's password
  throttle. The server's own dispatch is the way in (#2915). ([34c177c](https://github.com/jscott3201/rusty-bacnet/commit/34c177cb5b1c984fb63be700e4862eaf065f33b5))

### Fixed

- MCP reads and searches, a trend's state texts, and the CLI's and TUI's
  name and state-text reads stop when the client's own link fails (a stopped
  transport, say) instead of taking each object for one with no name or
  texts; see `OpsError::failed_locally()` (#1833). ([e45a818](https://github.com/jscott3201/rusty-bacnet/commit/e45a818726c2a4dc5b14f36a7eb7bd692a7d01c8))

- **Breaking (Rust API):** B/IP, MS/TP and Ethernet refuse an NPDU too long for
  the link as `Error::SendTooLong`, so a router routing onto such a link
  answers with reject reason 4 and the high-level client asks again with
  smaller requests instead of ending the read (#1833). ([8f7b9dd](https://github.com/jscott3201/rusty-bacnet/commit/8f7b9dd0274b2b56cc95432ecf1f8610dba2d8b5))

- The MS/TP frame tap times frames as the master node does, so it no longer
  reports a frame the node gave up after a silence longer than T_frame_abort
  or when it started to send (#1856). ([bde9f66](https://github.com/jscott3201/rusty-bacnet/commit/bde9f66d226c7d77a8878b1d99c7e72da24499f2))

- An MCP listen stream refused at its start, because the session already runs
  its maximum, now frees only the watches set aside for it, never those of
  another waiting stream with the same resources (#2157). ([7c1bf0e](https://github.com/jscott3201/rusty-bacnet/commit/7c1bf0eb7cb989c21d53573352fb571e4e55623b))

- Saving the session ledger, a profile or the MCP plan's write count now syncs the workspace directory on Unix, where the filesystem supports it, so a power loss can't undo a save that reported success (#2159). ([91d1c2b](https://github.com/jscott3201/rusty-bacnet/commit/91d1c2b42ac5e2cdedfa413484a3b3ec2884fef0))

- **Breaking (CLI):** a plan grant's write budget now holds across `bacnet mcp serve` restarts: it is counted in the profile workspace before each write, and `bacnet mcp authorize` starts it fresh, so a plan authorized by an earlier release must be authorized again (#2159). ([91d1c2b](https://github.com/jscott3201/rusty-bacnet/commit/91d1c2b42ac5e2cdedfa413484a3b3ec2884fef0))

- The TUI watch list no longer shows a value without its units or state
  texts when the device's first COV notification arrives before the row's
  first read (#2167). ([294dc32](https://github.com/jscott3201/rusty-bacnet/commit/294dc32e914f6da7d34da4d53653a9c37c32606f))

- A point watched through MCP (the watch tools and resources) keeps the value
  of a COV notification that arrives before the point's first read is
  applied, instead of showing the older read until the next change (#2169). ([7c1bf0e](https://github.com/jscott3201/rusty-bacnet/commit/7c1bf0eb7cb989c21d53573352fb571e4e55623b))

- **Wire:** CreateObject tells a type the device supports but doesn't create
  apart from an unsupported one, and refuses the reserved instance 4194303;
  DeleteObject reports an absent object as unknown and asks the object
  whether it may be deleted (#2171). ([a2075be](https://github.com/jscott3201/rusty-bacnet/commit/a2075bee72c3f0a19b89ad8ffcc27c0fdaafa95e))

- **Wire:** Property rows for Trend Log, Trend Log Multiple, Staging,
  Averaging, Timer and Network Port follow their Clause 12 tables, which
  changes what ReadPropertyMultiple REQUIRED and OPTIONAL return for some of
  them and what the PICS marks optional (#2174). ([a2075be](https://github.com/jscott3201/rusty-bacnet/commit/a2075bee72c3f0a19b89ad8ffcc27c0fdaafa95e))

- **Wire:** I-Have names the same Device as I-Am, the one the identity names,
  in the server and in `bacnet-device-core` `Responder` hosts, and Who-Has
  goes unanswered while that Device is missing, even beside a second Device
  of a lower instance (#2186). ([5c9e108](https://github.com/jscott3201/rusty-bacnet/commit/5c9e108e67b2598ca8310d908f15a06afd7f6c78))

- **Breaking (wire):** The Timer object runs the Clause 12.57 state machine:
  Present_Value is the time left in milliseconds, writes to Present_Value,
  Timer_Running and Timer_State start, expire or clear it, and it serves
  Default_Timeout, Last_State_Change and its timeout range (#2192). ([13442db](https://github.com/jscott3201/rusty-bacnet/commit/13442db938dee45ca9fc2c91fad46fde4c15e75c))

- **Wire:** COV_Increment (and Pulse Converter's COV_Period) is now required
  of every object that reports COV, as its table says, so ReadPropertyMultiple
  REQUIRED returns it and the PICS no longer marks it optional (#2193). ([13442db](https://github.com/jscott3201/rusty-bacnet/commit/13442db938dee45ca9fc2c91fad46fde4c15e75c))

- Retrying a new BACnet/SC profile's save in the TUI after only its directory
  sync failed now succeeds: the editor keeps the VMAC and device UUID the
  first attempt wrote, instead of drawing new ones that the saved file refuses
  (#2196). ([ae61fde](https://github.com/jscott3201/rusty-bacnet/commit/ae61fde4fc8992fd0e1bb29211d3a016e405345f))

- A server's Who-Is and Who-Has answers, and an endpoint's I-Am broadcast, no
  longer hold the object database lock while the reply is sent, so a slow link
  can't stall database writes and the reads queued behind them (#2199). ([26aa419](https://github.com/jscott3201/rusty-bacnet/commit/26aa4191d51ad83e912e2e3bf9d203229ca36204))

- A request whose wait for its rate-limit slot is cancelled (a withdrawn TUI
  job, an MCP call cancelled or out of budget) now gives the slot and its
  principal token back, so later requests no longer queue behind slots nobody
  used, and the rate meter doesn't count them (#2202). ([ae61fde](https://github.com/jscott3201/rusty-bacnet/commit/ae61fde4fc8992fd0e1bb29211d3a016e405345f))

- **Breaking (Rust API):** a bug an attached agent's MCP request reaches no
  longer stops the TUI drawing: the sessions run on the listener's own
  threads, and a panic there ends only that agent's session, audited
  (#2203). `Listener::bind` says where sessions run. ([ae61fde](https://github.com/jscott3201/rusty-bacnet/commit/ae61fde4fc8992fd0e1bb29211d3a016e405345f))

- **Wire:** COV and event notifications name the identity's Device, as I-Am does, not a lower Device added after start, which now gets no local event copies; with no Device in the database they name the identity's instance, not Device 0 (#2217). ([bc65000](https://github.com/jscott3201/rusty-bacnet/commit/bc65000a9d29c9fac147719ef2960aed72fbcd24))

- **Wire:** Beside a lower Device added after start, BUFFER_READY buffer references (even while the identity's Device is missing), Value_Source owners, the live COV lists and Device_Address_Binding, reference locality, Audit forwarding and Event Log de-duplication follow the identity's Device (#2227). ([c61fc80](https://github.com/jscott3201/rusty-bacnet/commit/c61fc80f40c97135a7b88fab12a91366c3253336))

- **Breaking (Rust API):** An Audit Log sink takes APDU_Timeout from the identity's Device, not the lowest one; `handle_audit_notification` takes that Device's identifier, and the `handle_confirmed_audit_notification` alias is gone (#2228). ([c61fc80](https://github.com/jscott3201/rusty-bacnet/commit/c61fc80f40c97135a7b88fab12a91366c3253336))

- A B/IP broadcast or multicast listener that fails to bind or join its group
  still names the listener, and now keeps the OS error as the I/O error's
  `source()`, so callers can read its error code (#2231). ([0e662e6](https://github.com/jscott3201/rusty-bacnet/commit/0e662e603ec0dd527f6a5fc8732f57c905e3eccb))

- **Wire:** An event notification of type ACK_NOTIFICATION that carries
  ack-required, from-state or event values is now refused: a confirmed sender
  gets a Reject, and an unconfirmed one is dropped, not logged or forwarded
  (#2247). ([0995b0a](https://github.com/jscott3201/rusty-bacnet/commit/0995b0a9b4fb15ed51d2325ebaf2bb2f533a9d2d))

- `build_database_with_extra` refuses an extra object whose identifier is
  already taken by the Device, a declared Network Port or another extra,
  instead of silently replacing that object (#2250). ([4f258b1](https://github.com/jscott3201/rusty-bacnet/commit/4f258b1618f0735736858d5c4106d3a5d2c3e02b))

- **Python API:** an endpoint whose objects reuse an object identifier now
  fails to start with `ValueError`, as a duplicate object name does (#2250). ([4f258b1](https://github.com/jscott3201/rusty-bacnet/commit/4f258b1618f0735736858d5c4106d3a5d2c3e02b))

- **Wire:** an Accumulator serves Pulse_Rate as an Unsigned count of the pulses in the last Limit_Monitoring_Interval and takes Unsigned writes only while out of service (#2251). ([7794948](https://github.com/jscott3201/rusty-bacnet/commit/779494885c5a4881b1a227e858061bdd2ab9d550))

- **Wire:** a Life Safety Point serves and takes Maintenance_Required as a BACnetMaintenance, which the CLI, MCP and Python name, instead of a BOOLEAN; the application sets it with `set_maintenance_required` (#2252). ([7794948](https://github.com/jscott3201/rusty-bacnet/commit/779494885c5a4881b1a227e858061bdd2ab9d550))

- **Wire:** DeleteObject of a Schedule now relinquishes the priority slots it
  holds on its targets, as removing them from its reference list does, so its
  last command no longer stays behind (#2256). ([bb72bf3](https://github.com/jscott3201/rusty-bacnet/commit/bb72bf3162483b705d1000975227abf80ef24a95))

- **Wire:** Program_State is read-only: network and local writes are refused
  and the PICS lists it read-only. Objects' own writes now refuse an index on a
  non-array, change nothing when refused, and treat a NULL Description alike;
  Staging ends a simulated Reliability with Out_Of_Service (#2258). ([3568913](https://github.com/jscott3201/rusty-bacnet/commit/35689136b92c95bf63788057bacdd885e4984527))

- **Wire:** A Schedule removed by the application's own `ObjectDatabase::remove`,
  or replaced by `add`, now relinquishes its slots, and a Schedule's relinquish
  leaves a slot that another writer has taken since (#2264). ([065573e](https://github.com/jscott3201/rusty-bacnet/commit/065573e6a5091ae32b00059fb9db5a7a577bbaa2))

- **Wire:** Deleting or removing a Staging object now relinquishes the
  priority slots its stage writes filled on its targets, but only slots it
  still holds, as a Schedule does (#2265). ([2872214](https://github.com/jscott3201/rusty-bacnet/commit/287221447cd0cfd03be3f96b7fb60c3d83a68b7b))

- **Wire:** A Command, Channel or Timer deleted while its writes are in
  progress now makes no further write, local or in another device, including
  retries and writes waiting on a device lookup (#2265). ([2872214](https://github.com/jscott3201/rusty-bacnet/commit/287221447cd0cfd03be3f96b7fb60c3d83a68b7b))

- **Wire:** An Accumulator's Present_Value accepts a write while it is out of
  service, up to Max_Pres_Value, and the PICS lists it writable; fed pulses
  count on from the written value once back in service (#2267). ([1d35d46](https://github.com/jscott3201/rusty-bacnet/commit/1d35d46e74c1b7b72355c493f4e591a9269cc5b7))

- **Breaking (Rust API):** every built-in event reporter refuses an event
  transition commit while Event_Detection_Enable is FALSE, NORMAL targets
  included, with the new `EventTransitionCommitError::DetectionDisabled`; the
  server never made such a commit, so the wire is unchanged (#2179, #2271). ([65036ce](https://github.com/jscott3201/rusty-bacnet/commit/65036ce5a0d3289448503d8c08c6db838504bb56))

- Written directly through the object API, a BBMD Network Port's Broadcast
  Distribution Table takes back the list a read returns, and Recipient_List
  and Subscribed_Recipients take their entries as a list of elements too; the
  wire is unchanged (#2272). ([aad6851](https://github.com/jscott3201/rusty-bacnet/commit/aad685177b0972f510a121f289d2d4c174c1b195))

- Built-in objects called directly through `read_property` now refuse an
  array index on a property that isn't an array, as the server does; this
  includes a proprietary property the object lacks. Nothing changes on the
  wire (#2274). ([5bc47aa](https://github.com/jscott3201/rusty-bacnet/commit/5bc47aa9ce97e64721b6841547df29722cc8c8a6))

- **Wire:** Accumulator Reliability is writable out of service and restored
  on return; Max_Pres_Value can't drop below Present_Value. **Rust API:**
  `set_present_value` stores modulo Max_Pres_Value + 1, and the Accumulator
  lends `ReliabilityEval` (`set_reliability`) (#2280). ([b7e5197](https://github.com/jscott3201/rusty-bacnet/commit/b7e51979244841319dd3e1392611b28d5118e453))

- **Wire:** Changing a Staging object's Target_References or
  Priority_For_Writing now relinquishes the priority slots the new
  configuration no longer writes, but only slots it still holds; out of
  service it waits until the object is back in service (#2289). ([0ce5890](https://github.com/jscott3201/rusty-bacnet/commit/0ce5890a7b80898c4df1fce80792f2b2d2561e9e))

- **Wire:** A whole-array write with no elements, or such an array among
  CreateObject's initial values, reaches the object instead of being refused
  as undecodable; the object takes it or answers by its own rules, so a
  read-only array refuses access (#2305). ([9764c9d](https://github.com/jscott3201/rusty-bacnet/commit/9764c9db8c264ab873a9db5b3a4dc14f643c38e3))

- **Breaking (wire):** A SubscribeCOV asking for an indefinite lifetime from a
  server whose COV policy refuses them is answered SERVICES /
  VALUE_OUT_OF_RANGE, the code the standard lists, instead of
  OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED (#2317). ([239ed1d](https://github.com/jscott3201/rusty-bacnet/commit/239ed1d0b09c7b83aea601e5b6949d43af50196c))

- `bacnet` prints a fatal error as its message, not its Debug form: no quotes
  or doubled backslashes, and `transport error: Can't assign requested address
  (os error 49)` instead of `Transport(Os { code: 49, … })`; exit code 1 is
  unchanged (#2325). ([c862c98](https://github.com/jscott3201/rusty-bacnet/commit/c862c98fbf112b2a554608e35f95c9f0051571aa))

- A BACnet/SC direct-discovery request whose caller is cancelled no longer leaves its Address-Resolution waiter behind for the life of the hub connection (#2328). ([75d0354](https://github.com/jscott3201/rusty-bacnet/commit/75d0354dc04fb7fad20c31fae5d35ba327e83209))

- **Wire:** A BACnet/SC node accepts an Address-Resolution answer only from the node it asked, so another node on the hub can't forge one by guessing the message ID; a refusal from the hub itself ends the wait at once and caches nothing (#2332). ([75d0354](https://github.com/jscott3201/rusty-bacnet/commit/75d0354dc04fb7fad20c31fae5d35ba327e83209))

- An endpoint session's source Audit refuses its link's broadcast address at
  any port, in Device bindings and recipient writes, as the server's Device
  bindings do; it refused only the endpoint's own port before (#2348). ([f3b6462](https://github.com/jscott3201/rusty-bacnet/commit/f3b6462ef79e6d98fa6218c9c115e543fa8b9382))

- **Wire:** A router's application port now answers a segmented request through the path its first segment came by, not the last segment's (#2355). ([40eeea7](https://github.com/jscott3201/rusty-bacnet/commit/40eeea7d9f87d1838e26f846d16823af40d4003a))

- **Breaking (Rust API):** Every property value encoder refuses a legacy-form
  Event_Parameters value that wouldn't decode back as itself, so the stack no
  longer sends octets its own decoder misreads or refuses (#2376). ([059fe5b](https://github.com/jscott3201/rusty-bacnet/commit/059fe5b99820bfd63bc79aac37120b58bb407759))

- **Wire:** A failed ConfirmedCOVNotificationMultiple no longer holds off
  a subscription made after it: one that replaced or re-made the context
  while the report was out, or listed its references again inside the
  hold-off. Its timestamped changes could go out up to 12 s late (#2419). ([c82533b](https://github.com/jscott3201/rusty-bacnet/commit/c82533b7abed8da9fe6dffac8b71c9d7793c4215))

- MCP's `bacnet_list_objects` keeps an Object_List read element by element
  for ten minutes after its last progress and, once complete, five minutes
  from then, so a slow read finishes and is reused rather than starting
  over (#2436). ([4c05a32](https://github.com/jscott3201/rusty-bacnet/commit/4c05a32254ce9341aaaa3b7617fd710a311cd297))

- **Wire:** A Load Control shed whose Device clock is set back before its
  Start_Time goes back to pending when the loads are waiting, so its
  Present_Value and SubscribeCOV report change with no write (#2464). ([902d59a](https://github.com/jscott3201/rusty-bacnet/commit/902d59af843c9c41709b4b0a563e5ee37c1a16df))

- **Wire:** While a Load Control's Enable is FALSE, a Start_Time or
  Shed_Duration write is acknowledged but not kept, and Enable TRUE starts
  nothing until the next Start_Time write (#2464). ([902d59a](https://github.com/jscott3201/rusty-bacnet/commit/902d59af843c9c41709b4b0a563e5ee37c1a16df))

- **Wire:** When a Load Control request ends, its level, Start_Time,
  Shed_Duration and Duty_Window return to their idle values; a Start_Time
  written behind the default level, or after its Shed_Duration has run, is
  acknowledged and then reads unspecified (#2464). ([902d59a](https://github.com/jscott3201/rusty-bacnet/commit/902d59af843c9c41709b4b0a563e5ee37c1a16df))

- **Wire:** Load Control serves Duty_Window, Enable, Shed_Levels and
  Shed_Level_Descriptions, so its Property_List grows by four and its
  SubscribeCOV report gains Duty_Window; Shed_Levels refuses a level of 0,
  and Status_Flags is required (#2464). ([902d59a](https://github.com/jscott3201/rusty-bacnet/commit/902d59af843c9c41709b4b0a563e5ee37c1a16df))

- **Wire:** Load Control takes the Start_Time write it refused, and a
  client's shed request runs through pending, compliant and non-compliant on
  the Device clock; a Start_Time with part of its date or time left out is
  refused (#2464). ([902d59a](https://github.com/jscott3201/rusty-bacnet/commit/902d59af843c9c41709b4b0a563e5ee37c1a16df))

- The shared datatype table types Audit Reporter's Audit_Priority_Filter as a plain priority filter (no NULL) and drops a Fault_Values entry BitString Value never had; no wire reply changes (#2465). ([de61af6](https://github.com/jscott3201/rusty-bacnet/commit/de61af67e3cffdf0ec890ccf86690f3ad8a70188))

- Removing a Load Control from its database, or replacing it there, during a
  shed request calls `LoadShedder::stop` through a new
  `Timed::retire(Retirement)` hook, and a server start that fails or is
  cancelled releases what it began with `ObjectDatabase::release_outputs`
  (#2479). ([d4b1728](https://github.com/jscott3201/rusty-bacnet/commit/d4b1728a5dc153f83617f77494e7b4a08c6fa41b))

- A `write_local`, a Command, Channel or Timer run's write, or a
  `purge_audit_log` dropped or aborted during a durable save now releases its
  stage at once, not about 10 s later; `purge_audit_log` now fails with
  `Error::Unsupported` outside a Tokio runtime (#2493). ([d4ccd21](https://github.com/jscott3201/rusty-bacnet/commit/d4ccd2114ffea42956944c09dce18f2a8728341f))

- `stop()` now waits, for at most 5 s, for a local write dropped while the database guard was taken to let go of its stage, so storage holds what each object serves when `stop()` returns, unless the application still holds the database after those 5 s (#2495). ([41200dd](https://github.com/jscott3201/rusty-bacnet/commit/41200dd6dc7e4cdfde82c498a0189368cebb95e9))

- **Python API:** `on_reinitialize` and `mutation_policy` answers are now read under the same refusal as the callable, so user code run while reading them (an awaitable's `close()`) cannot re-enter the bindings (#2498). ([0c71cad](https://github.com/jscott3201/rusty-bacnet/commit/0c71cadf9aaf21ec489b4665d2b38d37ad9cf4ca))

- **Wire:** `BACnetServer` reports a COV change back to the value a
  subscriber last heard made while the previous notification was still to
  go (it sends both), and looks again at a change measured from a
  notification that then went unsent (#2508). ([1a8b9c7](https://github.com/jscott3201/rusty-bacnet/commit/1a8b9c779919eba29d6d892855ce8879e65fa7ef))

- **Rust API:** The B/IP, B/IPv6, BACnet/SC and Ethernet frame taps report a
  sent frame just before the socket writes it, so a reply never shows ahead of
  its request; a frame whose write then fails or is abandoned is now reported
  too, where before it was not (#2519). ([305a47b](https://github.com/jscott3201/rusty-bacnet/commit/305a47bc18a6966a660fee15319bef33d25f9ab1))

- Rules an application sets in an Access Rights object's rule array while a
  peer's element write to that array is being saved are no longer replaced
  by the array the write was worked out on (#2526). ([104f007](https://github.com/jscott3201/rusty-bacnet/commit/104f007717d9335fe7ecbc0cda0c0a3836503007))

- A WritePropertyMultiple with many rule writes to one Access Rights object
  no longer holds a copy of a rule array per write while its save runs, nor
  copies both arrays at each write it makes (#2526). ([104f007](https://github.com/jscott3201/rusty-bacnet/commit/104f007717d9335fe7ecbc0cda0c0a3836503007))

- A WritePropertyMultiple with many Tags element writes to one object no
  longer holds a copy of the tag list per write while its save runs (#2526). ([5566ece](https://github.com/jscott3201/rusty-bacnet/commit/5566ecefb838d717009569b7315ee6622c776acc))

- **Wire:** ReadProperty and ordinary COV no longer show IN_ALARM without
  FAULT after a fault clears, and a read after a write's response sees the new
  Event_State. The EventNotification may now arrive either side of the
  response; with Staging plans it is handed to the network before it (#2530). ([f94e545](https://github.com/jscott3201/rusty-bacnet/commit/f94e545417b4a2b6d66ea8a4385b1b1c2e0cde39))

- A peer WriteProperty, WritePropertyMultiple or Add/RemoveListElement, the
  local write API (and the Command, Channel, Timer and WriteGroup writes made
  through it), Staging target writes and local access authorization commit the
  event-state transition with the write (#2530). ([f94e545](https://github.com/jscott3201/rusty-bacnet/commit/f94e545417b4a2b6d66ea8a4385b1b1c2e0cde39))

- **Wire:** Fault detection, Schedule passes, membership relinquishes and
  the operation task commit the event transition with their change: its
  notification goes out then, not a sweep later, and their COV reports
  carry FAULT and IN_ALARM together, as does the core's fault pass (#2535). ([252fb6a](https://github.com/jscott3201/rusty-bacnet/commit/252fb6adf9cd24e5384e4eb2e930f7cfe78cb845))

- **Wire:** A state that a background pass makes and another writer undoes
  within one sweep period is now notified both ways, its entry and its
  return; before, the sweep's phase decided whether the first transition
  went out at all (#2535). ([252fb6a](https://github.com/jscott3201/rusty-bacnet/commit/252fb6adf9cd24e5384e4eb2e930f7cfe78cb845))

- **Python API:** A `BACnetServer` call no longer waits behind a local write
  that waits for its event notifications, such as one for an unbound Device
  recipient waiting for its I-Am; `stop()` still lets such a write return
  first, within `cov_retry_timeout_ms` (#2537). ([a3c6a7c](https://github.com/jscott3201/rusty-bacnet/commit/a3c6a7cc5f5c3f6bd1de75661295906abd841de9))

- A panic while a task holds one of the stack's internal locks no longer
  makes every later user of that lock panic too: the server, client,
  links, router and tools take it as the panic left it. `bacnet_types::sync`
  has the extension traits they use (#2559). ([38bb02c](https://github.com/jscott3201/rusty-bacnet/commit/38bb02c02c890d54f0223a201d67885f3112d21e))

- One-shot commands reach a routed station named `dnet:0xMAC`, or a device
  named by its address, even when another device claims its instance: every
  service they send goes to the target's address (#2560). ([414f7a5](https://github.com/jscott3201/rusty-bacnet/commit/414f7a5f38ee6417f6432c55c5fb3fd9f7e18180))

- `bacnet_revert` checks the policy at the address where it finds each
  entry's device, so a network the server leaves out is refused, an
  attached revert goes only to the address confirmed, and it never sends a
  Who-Is: an entry it can't place is reported not reverted (#2560). ([414f7a5](https://github.com/jscott3201/rusty-bacnet/commit/414f7a5f38ee6417f6432c55c5fb3fd9f7e18180))

- An I-Am a router relays back from the client's own network lands on the
  device's local row once the network's number is known, and folds away the
  routed row an earlier relay made, so the instance is not left ambiguous
  until the purge (#2560). ([2b8812a](https://github.com/jscott3201/rusty-bacnet/commit/2b8812a30e55ef8b7f1c48573232453702ab01d7))

- A device that keeps answering the client's confirmed requests stays in the
  discovery table without repeating its I-Am; before, the purge dropped it 10
  to 15 minutes after its last I-Am, and calls by its instance failed (#2560). ([2b8812a](https://github.com/jscott3201/rusty-bacnet/commit/2b8812a30e55ef8b7f1c48573232453702ab01d7))

- The TUI and MCP send no write, revert, DCC or reinitialize to an address
  the discovery table now gives another device; one to a local address with
  no row asks the device which it is first. Old ledger entries merge with a
  new write only where their instance is (#2560). ([414f7a5](https://github.com/jscott3201/rusty-bacnet/commit/414f7a5f38ee6417f6432c55c5fb3fd9f7e18180))

- The `bacnet-ops` target grammar and BBMD reads now work on a mixed (`AnyTransport`) or wrapped transport, which used to be treated as another link (#2560). ([2505fb1](https://github.com/jscott3201/rusty-bacnet/commit/2505fb14d913455ec5a602201d67889e67fb9753))

- `Client::discover` (and Python's `discover`) lists only devices the scope asked covers: an I-Am heard during the wait from another network, or from a station a directed Who-Is did not name, is no longer listed (#2561). ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- Confirmed event notifications waiting for an invoke ID get one in the
  order they began to wait, a later one queuing (and counting a wait) even
  with an ID free. Once other server work takes a freed ID first, the next
  the server can lease is kept for the oldest (#2563). ([6a8dc29](https://github.com/jscott3201/rusty-bacnet/commit/6a8dc29f7630ed79cc73329453bfc4f3e56ebacc))

- **Wire:** A confirmed event notification to a Device recipient that waited
  for an invoke ID now reads the binding again: a refreshed one still takes
  it, a moved one gets it at the new address, and a lapsed one is looked for
  with a Who-Is instead of being dropped (#2569). ([6a8dc29](https://github.com/jscott3201/rusty-bacnet/commit/6a8dc29f7630ed79cc73329453bfc4f3e56ebacc))

- **Wire:** The client asks for its network's number once, on first need:
  one What-Is-Network-Number before its first Who-Is, or when it first
  stores a routed device while the number is unknown. Learning the number
  folds a device a router relayed back into its local row (#2572). ([8a5eb73](https://github.com/jscott3201/rusty-bacnet/commit/8a5eb7332c071684da6423d52f32fe6588bb5742))

- A server's `start()` no longer waits for the event notifications of
  Staging plans run at start-up: a silent Device recipient cost it up to
  the APDU timeout each; they now go out in the background, and their COV
  fanout follows them there (#2573). ([6a8dc29](https://github.com/jscott3201/rusty-bacnet/commit/6a8dc29f7630ed79cc73329453bfc4f3e56ebacc))

- **Wire:** A Binary Input coming back into service derives Present_Value
  from the last state the application supplied, when it has supplied one,
  instead of keeping a client's simulated value until the next update
  (#2580). ([a1436e4](https://github.com/jscott3201/rusty-bacnet/commit/a1436e49bf4d8f8295a1ae9412234c8a0fb67989))

- **Wire:** A WritePropertyMultiple that writes a Schedule and one of its
  targets no longer sends a timestamped COV-multiple subscriber a row of the
  target with its old Status_Flags before the settled one (#2582). ([c46d4bc](https://github.com/jscott3201/rusty-bacnet/commit/c46d4bce7d812e5817be15431c072d7e525ea138))

- **Breaking (MCP):** `bacnet://devices` pages by instance and address, so a page boundary between two addresses claiming one instance no longer skips one; the page URI is `bacnet://devices/after/{instance}/{network}/{mac}` (#2589). ([51ac4dc](https://github.com/jscott3201/rusty-bacnet/commit/51ac4dc15aae7daad426eab3e25a55b8969e3d82))

- The client forgets a device's COV refusal when the discovery table loses
  its row or another device announces itself at its address, as it forgets
  the instance read there, instead of keeping it for the client's life
  (#2603). ([8229308](https://github.com/jscott3201/rusty-bacnet/commit/8229308cd9e34ee8f05f4b31237742c8dc8b867e))

- A watched point no longer takes another device's values at its address:
  only the device's answers to the hub's reads set or change its device;
  notifications and I-Ams are values or cues for a paced read. A sender
  that can't be told apart (another answers for it, or none can say) is
  polled (#2603). ([8229308](https://github.com/jscott3201/rusty-bacnet/commit/8229308cd9e34ee8f05f4b31237742c8dc8b867e))

- `BACnetClient::add_device`, and Python's `add_device`, refuse an empty MAC or one longer than 18 octets, as `add_routed_device` does, instead of storing a row whose device-list cursor the MCP server refuses (#2606). ([fb7621b](https://github.com/jscott3201/rusty-bacnet/commit/fb7621b6b34c6caeec6d868b823afa17abae8fbd))

- MCP: `bacnet_discover` pages by device, as `bacnet://devices` does: a later page starts after the last device listed, so a device heard or lost between pages no longer repeats or skips another (#2606). ([fb7621b](https://github.com/jscott3201/rusty-bacnet/commit/fb7621b6b34c6caeec6d868b823afa17abae8fbd))

- A read the client or its link fails before anything was read (no route, a link refusing the send) fails once with that error, where each property showed it as text; after the first rows a bulk read keeps them and ends with it. Seen in the TUI, watches, MCP and the Python reads (#2610). ([9eb036a](https://github.com/jscott3201/rusty-bacnet/commit/9eb036af1b8d0a6a29841f85097c44578cfce856))

- The TUI capture and MCP `bacnet_decode` report a truncated BACnet/SC
  BVLC-Result, an unassigned BVLC function (in the field tree `unassigned`,
  or `withdrawn` for a removed code) or another link's octets as malformed,
  and keep SNET, DNET and broadcast of a routed frame whose APDU fails
  (#2614). ([2b0b6e2](https://github.com/jscott3201/rusty-bacnet/commit/2b0b6e20f3096ade362caace07fc10755876c744))

- **Wire:** A Device object that segments counts Max_Segments_Accepted and APDU_Segment_Timeout as
  required (Table 12-13), in a ReadPropertyMultiple of REQUIRED or OPTIONAL and in the PICS, as a
  server's own Device already did (#2617). ([72d66e9](https://github.com/jscott3201/rusty-bacnet/commit/72d66e956b1178d70dd812dd5c786c4bbd822a60))

- A segmented answer that answers no request of an endpoint session now
  reaches the session's `client()`, which aborts it as an idle client does; the node
  sent nothing back before (#2617). ([569fbac](https://github.com/jscott3201/rusty-bacnet/commit/569fbac89a320669284bfcad1038c94b8c7b697c))

- **Wire:** a server whose time-synchronization policy is off, or accepts no source, no longer lists TimeSynchronization and UTCTimeSynchronization in the Device's Protocol_Services_Supported; one that accepts a source lists both. A Group's ReadRange now serves that list as ReadProperty does (#2617). ([93c187f](https://github.com/jscott3201/rusty-bacnet/commit/93c187f0624924986679886e7a69454cb49582e6))

- The frame decode tree (TUI capture, MCP `bacnet_decode`) marks a closing
  tag that doesn't match, an unclosed one and contents past the end, which
  it took silently, after what it read; a legacy EVENT_PARAMETERS value its
  decoder delimits keeps its named fields (#2618). ([e91cc68](https://github.com/jscott3201/rusty-bacnet/commit/e91cc6862d3c00d04a9501a48d42e4e7339df22f))

- A burst of traffic no longer ends an endpoint session: what a full queue
  can't take is dropped and counted by class, and each queue keeps a reserve
  for confirmed requests and answers to the endpoint's own requests (#2635). ([d10ae5e](https://github.com/jscott3201/rusty-bacnet/commit/d10ae5e6b46a9b78a6294afafe3343b6d99a5e3a))

- An endpoint's answer queue no longer lets a requester's Abort or
  Segment-ACK take the room it keeps for answers to the endpoint's own
  requests (#2640). ([8e80472](https://github.com/jscott3201/rusty-bacnet/commit/8e8047285c229ce76ba04da350722a96fec509f2))

- **Wire:** A client that receives segments reassembles a segmented confirmed request instead of
  aborting it, then answers as it does an unsegmented one; a requester's Abort ends the transfer.
  Beside a server role the client takes only COV notifications this way (#2646). ([3cde277](https://github.com/jscott3201/rusty-bacnet/commit/3cde277e4bf687443497cb3b8f928a03802d9798))

- A message-too-long reject for a segmented routed request now teaches the
  path's limit from the largest segment it sent, not a smaller final one
  (#2651). ([0b475c5](https://github.com/jscott3201/rusty-bacnet/commit/0b475c5b5ed111d6589c133d0b8a8833ed536436))

- One-shot `bacnet` commands need much less of the main thread's stack: each
  command and session is boxed, so a `read` over BACnet/SC needs 288 KiB in a
  debug build on macOS rather than 640 KiB (#2656). ([94c7f9f](https://github.com/jscott3201/rusty-bacnet/commit/94c7f9f33dd35d58d41f8a3bb6be11007e50a9fb))

- An MCP tool call or resource read needs much less stack in a debug build:
  the server boxes the work each request nests, so its deepest tests need
  under 400 KiB on macOS rather than up to 980 KiB, and CI's 1 MiB stack
  step now covers `bacnet-mcp` (#2656). ([d964162](https://github.com/jscott3201/rusty-bacnet/commit/d964162ba9230c3933973e7ee9be4c5764d2a66c))

- Starting a `BACnetRouter` no longer builds its 150 KB of empty storage on
  the caller's stack: a release build asks the allocator for zeroed memory,
  which saves about 216 KiB of stack, and a debug build copies a constant,
  saving about 184 KiB (#2656). ([94c7f9f](https://github.com/jscott3201/rusty-bacnet/commit/94c7f9f33dd35d58d41f8a3bb6be11007e50a9fb))

- **Wire:** A confirmed COV notification that finds no invoke ID free no
  longer waits for the next change: it is looked at again, in the order
  refused, once an ID and an in-flight slot come back (#2661). ([612be08](https://github.com/jscott3201/rusty-bacnet/commit/612be085829246b1481edac71e76d73bde78f75c))

- **Wire:** A reason 4 on a routed request of 228 NPDU octets or fewer (Table 6-1) is dropped and counted in `below_minimum_reject_drops()`; with no configured limit that is every one. A router limiting below 228 now makes requests time out: use `configure_routed_path_max_npdu` (#2665). ([4090ad6](https://github.com/jscott3201/rusty-bacnet/commit/4090ad6b757df827a4b0ff50aeb572f369d22231))

- One-shot CLI commands write their log lines to stderr on every link, so a warning on plain B/IP no longer corrupts `--json` output on stdout (#2667). ([bbc8b5c](https://github.com/jscott3201/rusty-bacnet/commit/bbc8b5c803c633aa14a2bacbbdc954615c380a38))

- **Wire:** The Device's Object_List now lists every object the database
  holds, following CreateObject, DeleteObject and the application's own adds
  and removes; Database_Revision moves with each and with a rename, and
  Trend Logs and Event Enrollments read both as a peer does (#2669). ([171799d](https://github.com/jscott3201/rusty-bacnet/commit/171799d3c704bad52968ff9e99ade26080b1b752))

- **Wire:** A confirmed COV notification held back by its subscriber's
  in-flight limit or the server's pool of 255 now waits, as one refused an
  invoke ID does, and goes with the current value once there is room;
  `notifications_throttled_peer` counts each report held back (#2671). ([c2dc762](https://github.com/jscott3201/rusty-bacnet/commit/c2dc762796650fe12f8be97a3aa2356cf3c6c0a3))

- A router's empty storage is all zero bits whatever the size of its
  duplicate record, as `bacnet-router-core` documents: firmware that keeps a
  record still has the storage in `.bss`, and a program with a
  `BACnetRouter` no longer carries 150 KB of read-only data for it (#2679). ([8a513c1](https://github.com/jscott3201/rusty-bacnet/commit/8a513c1ecd060e0612da3ff2c4e4063dd6c23e47))

- **Breaking (Rust API):** a multi-state object's constructors and `set_number_of_states` refuse more than 1024 states, the cap a peer's write already met, so a huge count no longer aborts the process; the Python builders raise `BacnetError` for it (#2711). ([eaafade](https://github.com/jscott3201/rusty-bacnet/commit/eaafadee389fa0e3665d7c8db321ab3c555e2c0a))

- With duplicate suppression on, a repeated I-Am-Router-To-Network is learned
  on its route's own port, so a station that sent a router's list first there
  no longer keeps the router's copy out. A first sender on another port holds
  the route until the router announces again or it ages out (#2713). ([8a513c1](https://github.com/jscott3201/rusty-bacnet/commit/8a513c1ecd060e0612da3ff2c4e4063dd6c23e47))

- A confirmed request waiting for its turn at a destination
  (`min_request_interval_ms`) ends at once when its client's tasks end (an
  endpoint session's stop or drop), as open requests do, and takes no turn
  (#2720). ([8a56fbb](https://github.com/jscott3201/rusty-bacnet/commit/8a56fbbecee2cb23ea1fe0ad5b210c9e4749a344))

- **Breaking (Rust API):** a confirmed request the device acknowledges with
  the other kind of acknowledgement than its service takes (a Complex-ACK to
  WriteProperty, a Simple-ACK to ReadProperty) fails at once with the new
  `Error::UnexpectedAck` instead of completing as a success (#2721). ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- **Python API:** a write the device acknowledges with a Complex-ACK, or a
  read it acknowledges with a Simple-ACK, raises `BacnetError` naming the
  service and both kinds, where a write used to succeed and a read failed
  to decode (#2721). ([dfba6bc](https://github.com/jscott3201/rusty-bacnet/commit/dfba6bcb26ae6b00fd3c2d38bd525720150cfabc))

- A node with client and server roles publishes a ConfirmedEventNotification that arrives in
  segments to its client's `event_notifications()` once per transmission, as one that arrives
  whole: the server hands the client the whole request, its queued copies held to 4 MiB (#2743). ([cb3d49c](https://github.com/jscott3201/rusty-bacnet/commit/cb3d49c68840315f9acd204b7fab5843d7201bef))

- **Python API:** A `BACnetServer.start()` refused before the objects reach the database (a bad `registered_network_port`, a refused SC dial) keeps its registrations; `start()` on a running server raises (#2748). ([3100b05](https://github.com/jscott3201/rusty-bacnet/commit/3100b057a0f5d0aed8e47ef27f0548fd7749cff2))

- **Wire:** A confirmed request over 64 KiB is now followed by the server's duplicate detection by a
  digest of its data, so a copy of it sent again while it executes is not run a second time and its
  repeated segments are acknowledged again (#2751). ([29c92e4](https://github.com/jscott3201/rusty-bacnet/commit/29c92e43147f5f8059cda465129fe85dec6fd809))

- **Wire:** The full server acknowledges again a segment that a requester repeats while its
  reassembled request still executes, instead of answering it with an Abort that could reach the
  requester before the answer (#2751). ([29c92e4](https://github.com/jscott3201/rusty-bacnet/commit/29c92e43147f5f8059cda465129fe85dec6fd809))

- **Python API:** A `BACnetServer.start()` refused by the Rust server, such as a port already in use, keeps its registrations, Audit recipient and forwarder counters for the next start (#2752). ([63d6e51](https://github.com/jscott3201/rusty-bacnet/commit/63d6e51fddf5e83e00c58a2f3fe669bb5c817776))

- A source-audited request no longer waits for the node's database in its
  caller's task, so a caller parked in `select!`, `join!` or
  `buffer_unordered` no longer holds the database or a slot and stalls the
  node's other requests (#2755). ([616209b](https://github.com/jscott3201/rusty-bacnet/commit/616209bb14b6f8f85fc41b98baa221972c78d0a6))

- A call left unpolled while it waits its turn no longer holds up others: a
  client's routed path, routing-table query or network number question, and
  an endpoint's database and counters. Routed requests keep their order when
  polled; on a multi-thread runtime a slow one can be passed (#2759). ([ac17eae](https://github.com/jscott3201/rusty-bacnet/commit/ac17eaeccac9a6118dcc51b6320dc34fbe3cc6d3))

- **Wire:** The full server ends a segmented answer as it takes the requester's final Segment-ACK
  or Abort, so a request that reuses the invoke ID right behind it is new: it is no longer
  discarded as a duplicate of the answered request, or acknowledged as a repeat of it (#2767). ([ab333e9](https://github.com/jscott3201/rusty-bacnet/commit/ab333e9910b51b0ebaaab37e25bc1972e62f7d24))

- **Wire:** A different request under the invoke ID of a segmented answer still being sent gets
  one Abort and is not executed; once every segment is out and only the final Segment-ACK is due,
  it is served instead. The same request sent again is still dropped (#2770). ([42bf88c](https://github.com/jscott3201/rusty-bacnet/commit/42bf88cd7e8addfef357ab08ac10e49b2d696a25))

- A server's local reads and writes, `generate_pics`, `remove_peer_subscriptions`
  and an endpoint's `broadcast_i_am` no longer wait for a lock in their caller's
  task, so a call left unpolled holds up no request; one dropped before its
  turn changes nothing (#2772). ([c82e074](https://github.com/jscott3201/rusty-bacnet/commit/c82e07499e57a6898ce0329ec1d2dd6ffc5db0ee))

- `tick_schedules`, `poll_trend_logs` and a server's start-up Staging writes no
  longer wait for the database in their caller's task, so a tick or start left
  unpolled holds up no request; a tick dropped before its turn makes no pass
  (#2781). ([f9f354a](https://github.com/jscott3201/rusty-bacnet/commit/f9f354a5c27201fb4c096b6f5fcc0361f2f95d44))

- **CLI:** a closed stdout (`| head -1`) stops `subscribe` and `capture`
  quietly with status 0, a finite subscription cancelled, where they panicked
  with status 101; `capture` stops on SIGTERM and SIGHUP as on Ctrl+C, with
  its summary, instead of being killed (#2783). ([07f5039](https://github.com/jscott3201/rusty-bacnet/commit/07f50394df4c55ddd2259cca17a420836deff5b6))

- A segmented request to a peer that never acknowledges now ends with a
  timeout at the largest retry setting (255) too, where its retry count
  overflowed (#2809). ([2dcf730](https://github.com/jscott3201/rusty-bacnet/commit/2dcf730d423c4fffd874b011445b0bf4eb2edb01))

- **Python API:** `BACnetRouter.counters()` reads every count as of one
  moment, so a policy denial under `"control"` no longer shows without its
  `denied`; in Rust, `BACnetRouter::counters_and_decisions()` reads the two
  together the same way (#2843). ([1f7400b](https://github.com/jscott3201/rusty-bacnet/commit/1f7400b636150c5334421d3af1206252a4efa436))

- The router core and the network layer drop a frame whose link-layer
  source is empty, as they drop one over 18 octets, instead of answering
  it with a unicast to no node (#2851). ([959df6d](https://github.com/jscott3201/rusty-bacnet/commit/959df6d619db0b0079c46eb734f5c2d7a24981f7))

- **Wire:** the Ethernet transport's answer to an LLC TEST command echoes
  only the information field its length field covers, not the frame's
  padding, and a frame shorter than its length field is not answered: the
  public `ethernet::check_llc_control` now returns `None` for it (#2851). ([959df6d](https://github.com/jscott3201/rusty-bacnet/commit/959df6d619db0b0079c46eb734f5c2d7a24981f7))

- `Router::originate` refuses a DADR longer than 18 octets with
  `OriginateError::Unwritable` before it reads the routing table. Onto a
  directly attached network such a request was accepted and sent as a
  unicast to no node (#2851). ([959df6d](https://github.com/jscott3201/rusty-bacnet/commit/959df6d619db0b0079c46eb734f5c2d7a24981f7))

- A send through a router's application port while the router stops fails
  as stopped (`BacnetStateError` in Python), not as a full queue to retry.
  **Rust API:** a caller matching `OriginateFailure::QueueFull` for a closing
  queue now gets `OriginateFailure::Stopped` (#2865). ([1f7400b](https://github.com/jscott3201/rusty-bacnet/commit/1f7400b636150c5334421d3af1206252a4efa436))

- A server that no request reaches no longer grows by about 184 bytes with
  every local write (`set_present_value_local`, `write_local` and the other
  `*_local` calls), which kept each write's finished task until a datagram
  arrived (#2867). ([cd60863](https://github.com/jscott3201/rusty-bacnet/commit/cd60863d2e4787c5249e670c282f2c65b92adb5e))

- The terminal UI's BACnet/SC Hub connection view no longer says TLS verified
  the hub's whole chain: it verified the leaf, and the certificates after it
  are listed as the hub sent them, labelled `sent` instead of `issuer` (#2883). ([d7d9cf0](https://github.com/jscott3201/rusty-bacnet/commit/d7d9cf0a36a1cbcaf898222b7b33f92be439a97e))

## [0.15.0] - 2026-10-29

### Release highlights

This pre-1.0 release readies the APIs for 1.0, decodes what the stack used
to hand back as octets, adds local access control and an experimental MCP
server, and rebuilds the website. It breaks Rust, Python and CLI APIs and
changes some on-the-wire behaviour, most visibly how a peer's refusal
reaches your code, what `bacnet read` and `bacnet alarms` print, and how
long BACnet/SC links stay up when idle. Building from source needs Rust 1.95.
Before moving a v0.14.0 integration, read the
[upgrade guide](https://jscott3201.github.io/rusty-bacnet/project/upgrading/v0-15/),
which groups what changes by area; the migration notes below give the exact
replacements. Conformance remains partial, and this release is not a
full-conformance or BTL certification claim.

- **APIs ready for 1.0.** A peer's Error, Reject or Abort is one
  `RemoteError` from the wire to the API, in Rust and in typed Python
  `IntEnum`s. `AnyTransport` drops its serial-port parameter, a router's
  `stop()` reports whether cleanup finished, server policies run off the
  request path, and `bacnet-objects` builds without std (#1615, #1815,
  #1816, #2002, #2032, #2039).
- **Decoded data.** The CLI prints values as the terminal UI does:
  enumerations and bits by name, binary and multi-state states with the
  object's own text, schedules and timestamps rendered, and a typed
  `decoded` field in JSON. Alarms, alarm and enrollment summaries, Event_Parameters,
  Event Log records, created objects and Python's file replies come back
  decoded instead of as octets, and CLI writes take values the way reads print them
  (#2073, #2075, #2077, #2078, #2080, #2090, #2132).
- **MCP server (experimental).** `bacnet mcp serve --stdio` lets an AI agent
  host discover devices, read points, trend logs, alarms and BBMD tables,
  decode frames, and watch points through resources and shared COV
  subscriptions, only on a profile a person authorized. Writes stay off
  unless the profile opts in, and then go through the terminal UI's safety
  tiers, revert ledger and audit log. The prebuilt CLI downloads include
  `bacnet mcp serve`; a source build enables the CLI's `mcp` cargo feature
  (#2066, #2067, #2068).
- **Local access control.** Pure helpers evaluate local access
  authorization and accompaniment with an explicit check order and ordered
  event intents, record grant and denial events, and let Python configure
  credential rights and inspect each decision. Physical actions stay with
  the application (#1569, #1570, #1571, #1572).
- **Routing and the router's own application.** The CLI and the Rust client
  reach routed devices for alarms, logs, files, object management, device
  control and time sync, and a `BACnetClient` or `BACnetServer`, from Rust or
  Python, can run on a router's own application (#1786, #1808, #2071).
- **BACnet/SC links that stay up.** Idle nodes and direct connections send
  and answer heartbeats on time, a direct listener keeps an idle link for
  360 seconds, and a hub retires a silent connector only after 360 seconds
  without traffic (#2124, #2127, #2133, #2141).
- **A rebuilt website.** Guides are grouped by task, with a start path for
  each audience, Rust, Python and CLI tabs, and samples CI runs. Generated
  pages cover every CLI command, the Python module, the Rust crates,
  capability tables and a sample PICS (#1496, #1989).
- Two crates publish for the first time: `bacnet-ops`, the operations core
  the CLI, terminal UI and MCP server share, and `bacnet-mcp`.

### Migration notes

- **Rust toolchain (D8, #1011):** Upgrade Rust and Cargo to 1.95 or newer before
  building 0.15 from source. Consumers can keep their own Rust edition. The
  minimum compiler increases only in minor releases, to a stable Rust
  release at least about six months old. ([06722c5](https://github.com/jscott3201/rusty-bacnet/commit/06722c58efcc15f4f1438102259ad71d09651789))

- **bacnet-objects features (Rust API, #1615):** with `default-features = false`, pick `features = ["std"]` on hosted targets. `["alloc"]` is the no_std build: no `File*Persistence` backends, saves inline under the caller's guard, no wall-clock expiry of staged writes and no tracing. Defaults are unchanged. ([40cc3f8](https://github.com/jscott3201/rusty-bacnet/commit/40cc3f8b650f28dee655c4280c4db52eb9307970))

- **Managed COV targets (Rust API, #1790):** `manage_cov_subscription` and
  `manage_cov_property_subscription` take a `CovTarget` in place of the
  destination MAC: `CovTarget::local(mac)`, `CovTarget::routed(router_mac,
  network, address)` or `CovTarget::of_device(&device)`. Cancel with
  `unsubscribe_cov_target` or `unsubscribe_cov_property_target` at the same
  target. ([15f9417](https://github.com/jscott3201/rusty-bacnet/commit/15f94170a6eed66f3aac1f65349fb580e8eb91f7))

- **Router origination (Rust API, #1809):** `OriginateError::ReservedNetwork`
  now means DNET 0 only. A request for DNET 0xFFFF with an empty DADR is sent
  on every port instead of refused, and one with a DADR is refused as the new
  `OriginateError::GlobalWithDadr`. Replace a per-network remote broadcast
  workaround with one global request. ([d7df2c9](https://github.com/jscott3201/rusty-bacnet/commit/d7df2c954f04732d5dddef8f9c30c2acc5eca22c))

- **Remote errors (Rust API, #1815):** `Error::Protocol`, `Error::Reject` and
  `Error::Abort` are now `Error::Remote(RemoteError::Error { class, code })`,
  `RemoteError::Reject { reason }` and `RemoteError::Abort { reason }`; build
  them with `Error::protocol(class, code)`, `Error::reject` and `Error::abort`.
  The old three-argument `Error::protocol` is `Error::with_detail`. The
  server's `Refusal` is `RemoteError`, and `TsmResponse::{Error, Reject,
  Abort}` are `TsmResponse::Remote { error, detail }`. ([aa4e08f](https://github.com/jscott3201/rusty-bacnet/commit/aa4e08f124e23695d5c0ce6e621410e26dbcd896))

- **Python enums (#1816):** `ErrorClass` and `ErrorCode` members are now ints,
  so `str()` gives the number (`repr()` still names it) and an `(ErrorClass,
  ErrorCode)` argument also takes plain ints. A value without a name is a
  pseudo-member whose `name` is None; a number outside the field raises
  `ValueError` instead of `OverflowError`. ([aa4e08f](https://github.com/jscott3201/rusty-bacnet/commit/aa4e08f124e23695d5c0ce6e621410e26dbcd896))

- **BBMD helpers (Rust API, #1841):** match `BvlcExchangeError::Refused(ExchangeRefusal::..)` (re-exported from `bacnet_transport::bip`) instead of the text of a `Transport(Error::Encoding(..))` for a request refused before sending. ([897fe68](https://github.com/jscott3201/rusty-bacnet/commit/897fe6898ed44b4cc34fb7d57725585b3bd1ec17))

- **MS/TP monitor (Rust API, #1854):** Await `MstpMonitor::start`, pass `MonitorRead`, and retain a mutable monitor for `stop`. Use `DropOnClose` only for synchronous in-memory owners. Open/start errors now use `MonitorAdmissionError`; check `release_confirmed()` before retrying. Resume cancelled stops before reopening; Drop or failed stop does not confirm release. ([a73a4e1](https://github.com/jscott3201/rusty-bacnet/commit/a73a4e1de959eed40a6f22553a034b41f1c1643e))

- **NetworkPortEntry (Rust API, #1940):** The entry has a new `ipv6` field (zeros except on a B/IPv6 entry). Build entries with `NetworkPortEntry::bip`, `bip6` or `sc`, or add `ipv6: [0; 16]` to a struct literal. ([3de6873](https://github.com/jscott3201/rusty-bacnet/commit/3de68730900ee9260db5cb5b1ef1f31c2148ef37))

- **B/IPv6 foreign device (Rust API, #1941):** `Bip6Transport::start` now fails with `InvalidInput` when the `Bip6ForeignDeviceConfig` names an unspecified, multicast, link-local, IPv4-mapped or IPv4-compatible BBMD, port 0 or TTL 0. Such a registration never worked reliably; call `Bip6ForeignDeviceConfig::check` first to report it, and give a unicast BBMD address. ([7180be1](https://github.com/jscott3201/rusty-bacnet/commit/7180be1a1cec03a607335bfd5a5f5982b3658763))

- **Transport provenance (Rust API, #1965):** `TransportProvenance` now holds
  the verified leaf certificate, so it is `Clone` but no longer `Copy`, and its
  methods take `&self`; clone it where a copy was implied. `ScHubAdmissionInput`,
  which carries one, is no longer `Copy` either. ([d5696e1](https://github.com/jscott3201/rusty-bacnet/commit/d5696e1337c73631a282df3f99a4ee2bf030e83e))

- **Router (Rust API, #2002):** Handle the result of `router.stop().await`, now `Result<(), RouterStopError>`. Only success guarantees completed cleanup. Repeated calls replay the same result; inspect `failures()` for original transport errors. Cancellation or Drop alone does not guarantee endpoint reuse. ([0b15966](https://github.com/jscott3201/rusty-bacnet/commit/0b15966b17fb889e36f4f6cd8742afaa8c65bca8))

- **ServerPolicy (Rust API, #2032):** `authorize_mutation` and the
  DeviceCommunicationControl, LifeSafetyOperation and AuditNotification
  methods run on a Tokio blocking-pool thread, so thread-locals set on the
  request's thread don't carry over. A WritePropertyMultiple policy sees the
  database as it was before the request, not after its earlier elements. A
  policy that never returns keeps its thread after `stop()` and keeps the
  process from exiting. ([ae1d2b6](https://github.com/jscott3201/rusty-bacnet/commit/ae1d2b6e2ac425a47cf24f5c8010faec6c3598d4))

- **AnyTransport (Rust API, #2039):** Write `AnyTransport` for `AnyTransport<S>`, and `build_any()` or `build_any_with_events()` without a turbofish; `BACnetClient` and `BACnetServer` alone now name the `AnyTransport` forms. `NoSerial` is gone. Build the MS/TP variant with `MstpTransport::new(port, config).into()`, or name its type as `MstpTransport<BoxedSerial>`. ([53a65d4](https://github.com/jscott3201/rusty-bacnet/commit/53a65d442344e5da6f199e7f14cfaebe0a8a3b2a))

- **Registered B/IPv6 port (Rust API, #2057):** build the `Bip6Transport` with
  `Some(instance)` of the Device the server serves; a different instance or
  `None` (a random VMAC) now fails at start. ([b59ffc1](https://github.com/jscott3201/rusty-bacnet/commit/b59ffc15f79254e6e8a7a5588a324ab43160884d))

- **DCC and ReinitializeDevice passwords (#2060, #2094):** keep a configured
  `dcc_password` or `reinit_password` to 20 characters, and pass `None`
  instead of an empty string; either now fails at start (in Python, at
  construction) instead of refusing every request. The request encoders,
  Python client calls and the CLI's `--password ""` refuse an empty password
  too. ([b59ffc1](https://github.com/jscott3201/rusty-bacnet/commit/b59ffc15f79254e6e8a7a5588a324ab43160884d))

- **decode_log_records (Python API, #2073):** a notification's
  `event_values` is a dict whose `kind` names the event type, or `None`, not
  the encoded `bytes`; read its members by name, as docs/python-api.md lists
  them. ([ab03154](https://github.com/jscott3201/rusty-bacnet/commit/ab0315425214f99b3832bff9a7e3e3465688a0e4))

- **Alarms (#2077):** scripts reading `bacnet alarms` JSON take `summaries`
  and `more_events` instead of the hex `message`. Python callers of
  `get_event_information` read `result["summaries"]` instead of decoding
  bytes, and page with the last summary's `object_id` while
  `result["more_events"]` is true. Rust callers drop the
  `GetEventInformationAck::decode` call; an undecodable ACK is now the call's
  error. ([a3c0cb8](https://github.com/jscott3201/rusty-bacnet/commit/a3c0cb838165a6bafe83ddf8ef6d5cb6d3e71406))

- **CLI value output (#2078):** scripts that matched `enumerated(N)`,
  `bits(...)`, `ANALOG_INPUT:1` inside a value, or `[raw: ...]` in the
  `value` text should read the new `decoded` field instead (shapes in
  [the CLI reference](docs/CLI.md#value-output)); `value` stays a string,
  and undecoded octets now print as `[raw 0e 0f]`. ([93cd936](https://github.com/jscott3201/rusty-bacnet/commit/93cd936941f895a4f02e05abb5783031beeffae4))

- **Decoded returns (#2080):** `create_object` returns an object identifier,
  and the CLI prints `Created TYPE:instance`. Python
  `atomic_read_file`/`atomic_write_file` return dicts. Bit strings,
  `result_flags` and a log `bitstring` datum included, are `BitString`:
  `bits[i]` and iteration give bools, so read `.unused_bits` and `.data` where
  you unpacked a tuple, and compare `.bits`, not a tuple. ([6fbeb0b](https://github.com/jscott3201/rusty-bacnet/commit/6fbeb0b95e29c74de518ce1db31a582f07237644))

- **Event_Parameters (Rust and Python API, #2090):** match
  `BACnetEventParameter::None` instead of `Opaque { tag: 20, .. }`, and the new
  variants instead of `Opaque` for tags 3, 8, 10, 11, 13 to 18, 21 and 22; the
  legacy flat value `[tag, OctetString]` for those tags no longer decodes.
  `Datum::Constructed` has a `fields` member. In Python those algorithms read
  as their own `kind`, not `other`. ([ab03154](https://github.com/jscott3201/rusty-bacnet/commit/ab0315425214f99b3832bff9a7e3e3465688a0e4))

- **PICS (Rust API, #2125, #2137):** Remove `protocol_version`,
  `protocol_revision`, `vendor_name`, `model_name`, `firmware_revision` and
  `application_software_version` from your `PicsConfig` and set them on the
  Device object; `generate_pics` reads them from it, printing them empty
  without one. The vendor ID is the Device's Vendor_Identifier.
  `bacnet_types::PROTOCOL_VERSION` and `PROTOCOL_REVISION` hold the bundled
  values. ([a0b6719](https://github.com/jscott3201/rusty-bacnet/commit/a0b67190d6f635ec8a6379cda11eff34b68dde46))

### Security

- `ServerPolicy` can now decide DeviceCommunicationControl by the requester's
  verified certificate principal, asked after the password and source checks
  and before the disable rate limit is charged. The default still allows, and a
  panic denies (#1964). ([d5696e1](https://github.com/jscott3201/rusty-bacnet/commit/d5696e1337c73631a282df3f99a4ee2bf030e83e))

- **Breaking (Rust API):** With `sc-tls`, server policy contexts expose the
  verified leaf certificate behind a direct BACnet/SC principal, with its subject
  and Subject Alternative Names, so rules by name survive certificate renewal
  (#1965). ([d5696e1](https://github.com/jscott3201/rusty-bacnet/commit/d5696e1337c73631a282df3f99a4ee2bf030e83e))

- The workspace now requires tokio 1.53.3 or later, which fixes
  RUSTSEC-2026-0386 (`AsyncFd` I/O safety), and registers its serial and
  Ethernet descriptors through tokio's new unsafe `AsyncFd::register` with
  their safety argued in `bacnet_transport::sys` (#2046). ([2c088e5](https://github.com/jscott3201/rusty-bacnet/commit/2c088e5c9418cbfd3377e9e288872c205f84cee3))

- Captures mask DeviceCommunicationControl and ReinitializeDevice passwords in
  every frame they keep, through the end of the request and in segmented
  requests, including received and damaged frames, failing closed when a frame
  can't be read cleanly (#2062, #2074, #2084). ([6531f5d](https://github.com/jscott3201/rusty-bacnet/commit/6531f5dd535eac21b6fd2fc55bdbcc34e11feed8))

- The CLI and TUI drop escape sequences, bidirectional overrides and other
  invisible format characters from device names, values and messages in table
  output, so a device string can't reorder, hide or break rows; JSON keeps the
  exact text (#2122, #2144). ([16f60f0](https://github.com/jscott3201/rusty-bacnet/commit/16f60f05d5dc9975b096e95cde03e3b520b822fe))

### Added

- A website page of capability tables generated from the code: object types, services by surface and data links by artifact. Public lists back it: `bacnet_objects::catalogue`, `SENT_SERVICES`, the endpoint responder's services, and the PICS `INITIATED_SERVICES` and `service_display_name` (#1496). ([6eeb9b6](https://github.com/jscott3201/rusty-bacnet/commit/6eeb9b69892b46e6f9f8e4fadd9d47ae35db7516))

- A generated sample PICS on the website for one named reference configuration, with a banner saying it describes that configuration only, and a task page on generating a PICS for your own device from Rust (#1496). ([767e996](https://github.com/jscott3201/rusty-bacnet/commit/767e996302781d8911f7b2e0cf7d4d5a2ac55658))

- Local access authorization atomically records terminal grant or denial events
  and retains their COV states. Nonterminal results preserve diagnostics without
  publication; callers own retries and replay handling (#1569). ([77840d6](https://github.com/jscott3201/rusty-bacnet/commit/77840d6a0b6ae659336568a725124a3c10eeb56f))

- Python can configure credential rights and exemptions, then inspect local rights-stage decisions with rule provenance and unresolved references, without recording events or granting physical access (#1570). ([a8ce4cb](https://github.com/jscott3201/rusty-bacnet/commit/a8ce4cb937a7517e7e8780602d1152ab383fea10))

- A pure local accompaniment evaluator with explicit timing, bounded companion
  chains and ordered event intents; applications keep control of authorization
  and event publication (#1571). ([b296894](https://github.com/jscott3201/rusty-bacnet/commit/b2968943acd8798f7823c1f1f68317a94e152266))

- A pure local access authorization helper with explicit check order,
  operational evidence, credential and companion prerequisites, and ordered
  event intents; event publication and physical actions stay with the
  application (#1572). ([2d82e9a](https://github.com/jscott3201/rusty-bacnet/commit/2d82e9a949bb57702f4672705a46b19345bb3d59))

- **Breaking (Rust API):** `bacnet-objects` builds without std (`default-features = false, features = ["alloc"]`) on targets with a global allocator and atomic compare-and-swap; the file backends stay behind the default `std` feature, and saves run on the caller's thread (#1615). ([40cc3f8](https://github.com/jscott3201/rusty-bacnet/commit/40cc3f8b650f28dee655c4280c4db52eb9307970))

- CLI `alarms`, `read-range`, `file-read`, `file-write`, `create-object`,
  `delete-object`, `ack-alarm`, `control`, `reinit` and `time-sync` reach
  routed devices by network and instance or network and MAC, with their
  existing write guards, and the Rust client gains matching from-device
  methods (#1786). ([7a6e415](https://github.com/jscott3201/rusty-bacnet/commit/7a6e41524d86d8abf4791ca93a450e92ccbe9595))

- The TUI's command bar sends DeviceCommunicationControl (`:dcc`) and
  ReinitializeDevice (`:reinit`) to the selected device, in an armed session
  on a `dangerous = true` profile, with a masked password kept out of every
  file and log and a T3 confirmation (#1799). ([1269c26](https://github.com/jscott3201/rusty-bacnet/commit/1269c26659590d52f208718b6a42cd0fdb71e775))

- `StartedRouter::into_application_port` makes the router's own application a
  transport for a `BACnetClient`, and `into_application_ports` splits it
  between a `BACnetServer` and a client; the ports follow the router ports'
  NPDU limits as they change (#1808, #2069, #2070, #2087). ([e23aae6](https://github.com/jscott3201/rusty-bacnet/commit/e23aae64e7fe6626c74d7b65b1a37e64b9ed4182))

- **Rust API:** `Router::originate` and `BACnetRouter::originate` send a global
  broadcast from the router's own application, such as a Who-Is for every
  network, on every port from the selected source address (#1809). ([d7df2c9](https://github.com/jscott3201/rusty-bacnet/commit/d7df2c954f04732d5dddef8f9c30c2acc5eca22c))

- B/IP passive TUI discovery listens for router announcements and I-Haves; `:find` searches bounded overheard observations locally, with no BACnet transmissions or foreign registration. Other transports and multicast are explicitly unsupported (#1850). ([7ac4da4](https://github.com/jscott3201/rusty-bacnet/commit/7ac4da411eadbd12a4e2a6f7bd55af726c9c2010))

- A B/IP foreign device moved to another BBMD through its Network Port can ask the old BBMD to delete its entry at once (`BipTransport::set_release_previous_bbmd`, off by default); a NAK or silence is counted and never fails the move (#1852). ([897fe68](https://github.com/jscott3201/rusty-bacnet/commit/897fe6898ed44b4cc34fb7d57725585b3bd1ec17))

- **Python API:** Own a multi-network B/IP router, inspect actual bound ports and routes, and await joined cleanup through explicit lifecycle or an async context (#1858). ([61bbcde](https://github.com/jscott3201/rusty-bacnet/commit/61bbcde135d58b43179c285a8b514e892cbc31c1))

- The TUI monitor can scan six MS/TP baud rates with per-rate evidence, explicit cancellation and qualified suggestions. Completion or cancellation restores the original rate; scanning never joins the trunk or changes a profile (#1873). ([ef67010](https://github.com/jscott3201/rusty-bacnet/commit/ef670106db43683b850df1c4b475ab609f1e2a68))

- **Breaking (Rust API):** The shared endpoint registers a B/IPv6 Network Port: `DeviceIdentity::with_bip6_port` declares it, and an `EndpointSession` composed over a `Bip6Transport` checks, publishes and serves it in NORMAL or FOREIGN mode. `NetworkPortEntry` gains an `ipv6` field (#1940). ([3de6873](https://github.com/jscott3201/rusty-bacnet/commit/3de68730900ee9260db5cb5b1ef1f31c2148ef37))

- **Python API:** `foreign_device=` works with `transport="ipv6"` on `BACnetClient` and `BACnetServer`: `ForeignDevice` takes a B/IPv6 BBMD as `"ip"` or `"[ip]:port"`, and a registered Network Port reports foreign mode. The Rust B/IPv6 client builder gains `foreign_device(..)` (#1941). ([7180be1](https://github.com/jscott3201/rusty-bacnet/commit/7180be1a1cec03a607335bfd5a5f5982b3658763))

- A B/IP multicast group activated through the Network Port can be kept across a restart with `BipTransport::set_multicast_persist_path`; a start prefers the saved group over the configured one, and a failed save is logged and counted (#1954). ([897fe68](https://github.com/jscott3201/rusty-bacnet/commit/897fe6898ed44b4cc34fb7d57725585b3bd1ec17))

- **Python API:** `BACnetServer(mutation_policy=...)` also takes a callable
  that gets a redacted `MutationContext` and decides each covered mutation;
  exceptions and non-bool answers deny (#1966). ([a333900](https://github.com/jscott3201/rusty-bacnet/commit/a33390091dbcd33ee75dd4212cbb5b84be5fa077))

- **Python API:** `BACnetClient` and `BACnetServer` take
  `sc_control_rate_limit=(burst, per_second)` for the BACnet/SC
  control-message rate limit; Rust SC clients get
  `ScClientBuilder::control_rate_limit` (#1969). ([a333900](https://github.com/jscott3201/rusty-bacnet/commit/a33390091dbcd33ee75dd4212cbb5b84be5fa077))

- The website gains generated references: every `bacnet` command and option from
  the CLI's definitions, the Python module from its type stub, and a map of
  the Rust crates with their features and docs.rs links (#1989). ([e6d50ab](https://github.com/jscott3201/rusty-bacnet/commit/e6d50ab106161ea98b6428bcefa14142dbb85e11))

- New website guides: BACnet/IP across subnets, a BBMD behind NAT, B/IP
  multicast and BACnet/IPv6; MS/TP timing on Linux; performance; restricting
  writes with `ServerPolicy`; and serving objects and routing between
  networks, with Rust and Python programs CI runs (#1989). ([aeda6e3](https://github.com/jscott3201/rusty-bacnet/commit/aeda6e3c9c5102f770bc76e83384d2ae9b87f110))

- **Python API:** `ScCertificateMetadata.subject_alt_names` gives a
  certificate's DNS, URI, email and IP names as written, and a
  `MutationContext` has `certificate` accessors, `None` until Python hosts
  direct BACnet/SC (#2022). ([a333900](https://github.com/jscott3201/rusty-bacnet/commit/a33390091dbcd33ee75dd4212cbb5b84be5fa077))

- `remote_error()` on `ErrorPdu`, `RejectPdu` and `AbortPdu` reads a refusal
  PDU as a `RemoteError`, and the client and server use it instead of mapping
  each PDU by hand; `Apdu::remote_error()` does the same for any APDU (#2026). ([15f9417](https://github.com/jscott3201/rusty-bacnet/commit/15f94170a6eed66f3aac1f65349fb580e8eb91f7))

- **Python API:** `BipEndpoint`, `ScEndpoint` and `MstpEndpoint` take
  `device_write_policy`, a callable that decides writes to the local Device with
  the `MutationContext` and fail-closed rules of `mutation_policy` (#2033). ([ae1d2b6](https://github.com/jscott3201/rusty-bacnet/commit/ae1d2b6e2ac425a47cf24f5c8010faec6c3598d4))

- New `bacnet-ops` crate: the UI-free operations core the `bacnet` CLI, its TUI and the MCP server share, with a read engine over `BACnetClient`; the MCP design is in `docs/design/mcp.md` (#2065). ([794d70d](https://github.com/jscott3201/rusty-bacnet/commit/794d70d0dbd2cfffd673d8926e7e7ef992009c8e))

- New `bacnet-mcp` crate and `bacnet mcp serve --stdio` (CLI feature `mcp`,
  experimental): an MCP server for agent hosts on an authorized profile to
  discover, read and find objects, map networks, read trend, event and audit
  logs and alarms and decode frames, with device text enveloped (#2066,
  #2103). ([b1a25d0](https://github.com/jscott3201/rusty-bacnet/commit/b1a25d0755864381eddfae91093d5df21e42c133))

- `bacnet mcp serve` offers paged resources for devices, points, alarms and
  the session, with subscriptions (on older protocol revisions too) sharing
  one finite COV subscription per point or polling, up to 4 listen streams,
  and a `bacnet_watch` tool for hosts without them (#2067, #2114, #2116,
  #2150). ([6351b05](https://github.com/jscott3201/rusty-bacnet/commit/6351b052c08ceaefe4540987311aa6f544303848))

- `bacnet mcp serve` can write when a profile opts in (`mcp_writes`):
  `bacnet_write` and `bacnet_revert` use the TUI's tiers, ledger and audit
  log, now shared in `bacnet-ops`. The client may confirm only low-priority
  writes; a plan grant covers others (#2068). ([1ab3c61](https://github.com/jscott3201/rusty-bacnet/commit/1ab3c61190a58e8cde3df7585173d81aff9687e5))

- The B/IP, B/IPv6 and BACnet/SC client builders gain `build_into`, which starts
  the client over any transport type their link converts into (#2071). ([22affcb](https://github.com/jscott3201/rusty-bacnet/commit/22affcbdaef515192fbe98edac8148788a81eee6))

- **Python API:** A `BACnetClient`, and with `application="client_and_server"` a
  `BACnetServer`, can run on a `BACnetRouter`'s own application entity, built with
  `transport="router", router=router` (#2071). ([22affcb](https://github.com/jscott3201/rusty-bacnet/commit/22affcbdaef515192fbe98edac8148788a81eee6))

- The TUI capture tree and the MCP `bacnet_decode` tool name the fields of
  ReadProperty, ReadPropertyMultiple, WriteProperty, COV and event
  notifications and GetEventInformation, with property values decoded; other
  services and damaged frames still show their tags (#2074). ([051e083](https://github.com/jscott3201/rusty-bacnet/commit/051e083c02878c96f7a06c433e0123561476e382))

- The CLI's `write` and the TUI's write form take Weekly_Schedule days, Exception_Schedule events, Date_List entries and Recipient_List destinations as JSON in the Python constructors' shapes, refusing unknown fields (#2075). ([7e9064a](https://github.com/jscott3201/rusty-bacnet/commit/7e9064a35bbaf015c1230234c3f776661fdac1db))

- The CLI's `write`, `writem` and `ack-alarm` and the TUI's writes take values as reads print them: enumerations and bit strings by name, dates, times, date-times and timestamps, with the valid names listed for a mistyped one (#2075). ([7e9064a](https://github.com/jscott3201/rusty-bacnet/commit/7e9064a35bbaf015c1230234c3f776661fdac1db))

- `bacnet alarm-summary` and `bacnet enrollment-summary` (with filters), the
  `get_alarm_summary` and `get_enrollment_summary` client calls, and a shared
  alarm renderer in `bacnet_ops::format::alarms` (#2077). ([a3c0cb8](https://github.com/jscott3201/rusty-bacnet/commit/a3c0cb838165a6bafe83ddf8ef6d5cb6d3e71406))

- The TUI browser decodes every constructed value its element table knows,
  including Recipient_List, Event_Parameters, Active_COV_Subscriptions,
  Device_Address_Binding and a Command's actions, instead of showing raw
  octets (#2079). ([93cd936](https://github.com/jscott3201/rusty-bacnet/commit/93cd936941f895a4f02e05abb5783031beeffae4))

- **Python API:** enum classes and read enumerated values have a `name`, and
  `enum_name(property, value)` names a raw number, both through the stack's
  property-to-enumeration table (#2080). ([6fbeb0b](https://github.com/jscott3201/rusty-bacnet/commit/6fbeb0b95e29c74de518ce1db31a582f07237644))

- **Breaking (Rust API):** `BACnetEventParameter` models every algorithm of
  the standard, `none` included, so Event_Parameters show by field name in the
  CLI and terminal UI, with a `fields` object in JSON, and read as typed
  mappings in Python (#2090). ([ab03154](https://github.com/jscott3201/rusty-bacnet/commit/ab0315425214f99b3832bff9a7e3e3465688a0e4))

- `bacnet read-range` and the MCP `bacnet_read_trend` tool name a Trend Log's
  logged enumerations, bit strings and binary or multi-state states, using the
  monitored object's own state texts, at the cost of an extra read; values
  print as before when it fails (#2091, #2122). ([9af79eb](https://github.com/jscott3201/rusty-bacnet/commit/9af79eb15aab2783226b41604fdf949fa6d7c3b5))

- `bacnet_network_map` takes `bbmd: true` to read the BDT and FDT of the BBMDs in reach, read-only, and report one-way entries, mismatched masks, foreign devices near expiry and BBMDs that did not answer (#2102). ([0bde8b0](https://github.com/jscott3201/rusty-bacnet/commit/0bde8b0b9becf107e85f106d167a92009c8a87ea))

- The TUI's Network screen marks foreign devices near expiry, lists the BDT
  entries a survey didn't follow with the BBMD that listed them and why, and
  counts BBMDs past the matrix grid's limit (#2130). ([400c18b](https://github.com/jscott3201/rusty-bacnet/commit/400c18b8bfb3032b6bddb75e7ac6af991773b309))

- **Python API:** `ScHub` takes `probe_liveness_bound_ms` (default 360000), the
  silence after an unanswered hub probe before the connector is retired (#2141). ([479b202](https://github.com/jscott3201/rusty-bacnet/commit/479b20292300b92236dfcd9df6c3accb4d7da7b1))

- New `bacnet_types::text` module (no_std, no alloc): the one table of hidden
  characters and the line-break check that the CLI, the TUI, the MCP
  envelopes and the PICS use to clean device text (#2148). ([6c9189d](https://github.com/jscott3201/rusty-bacnet/commit/6c9189d812ffa0db43355016d8a65fc95ce03f5a))

### Changed

- **Breaking (toolchain):** The 0.15 development workspace uses Rust edition
  2024 and raises the minimum compiler to Rust 1.95 (D8). Atomic updates use
  the stable replacement API without changing their ordering or overflow
  behavior (#1011). ([06722c5](https://github.com/jscott3201/rusty-bacnet/commit/06722c58efcc15f4f1438102259ad71d09651789))

- `bacnet_types::bip_port` builds with the `alloc` feature on targets with atomic compare-and-swap, not only with `std`, so a no_std device can lend its B/IP state to the Network Port object (#1615). ([40cc3f8](https://github.com/jscott3201/rusty-bacnet/commit/40cc3f8b650f28dee655c4280c4db52eb9307970))

- The Audit Reporter status and association locks and the device's EventSequence carry on after a panic poisoned them instead of panicking on every later call; a panic inside an EventSequence transaction closure now leaves the number unconsumed (#1615). ([40cc3f8](https://github.com/jscott3201/rusty-bacnet/commit/40cc3f8b650f28dee655c4280c4db52eb9307970))

- **Breaking (Rust API):** The managed COV helpers take a `CovTarget` and
  match notifications by source network and address, and new
  `unsubscribe_cov_target` calls cancel at one; the TUI watch list subscribes
  to routed rows instead of polling them (#1790). ([15f9417](https://github.com/jscott3201/rusty-bacnet/commit/15f94170a6eed66f3aac1f65349fb580e8eb91f7))

- The TUI keeps one confirmed request outstanding per device across the
  browser, the watch list, writes and COV renewals, and renews two request
  budgets early to cover the wait; managed COV subscriptions take an
  optional renewal gate for this (#1791). ([15f9417](https://github.com/jscott3201/rusty-bacnet/commit/15f94170a6eed66f3aac1f65349fb580e8eb91f7))

- The router's opt-in duplicate suppression also drops repeats of relayed
  I-Am-Router, Router-Busy and Router-Available messages and of a
  Who-Is-Router passed on for an unknown network, which otherwise circulate
  for good around a loop of routers (#1810, #2020). ([d7df2c9](https://github.com/jscott3201/rusty-bacnet/commit/d7df2c954f04732d5dddef8f9c30c2acc5eca22c))

- **Breaking (CLI):** In the TUI audit log a reject or abort outcome's `reason`
  is now a string, the reason's name (or its decimal number when unnamed)
  instead of a number; the result view also names reasons (#1814). ([aa4e08f](https://github.com/jscott3201/rusty-bacnet/commit/aa4e08f124e23695d5c0ce6e621410e26dbcd896))

- **Breaking (Rust API):** A peer's Error, Reject or Abort PDU is one
  `RemoteError` from the wire to the API: `Error::Remote`, the client's
  `TsmResponse::Remote` and the server's `CovAckResult::Error` all hold it
  (#1815). ([aa4e08f](https://github.com/jscott3201/rusty-bacnet/commit/aa4e08f124e23695d5c0ce6e621410e26dbcd896))

- **Python API:** `EngineeringUnits`, `ErrorClass`, `ErrorCode`, `RejectReason`
  and `AbortReason` are `IntEnum` classes: `units=` takes a member or an int,
  and raised errors' `error_class`, `error_code` and `reason` are members that
  equal the wire integers (#1816). ([aa4e08f](https://github.com/jscott3201/rusty-bacnet/commit/aa4e08f124e23695d5c0ce6e621410e26dbcd896))

- **Breaking (Rust API):** a BBMD helper the B/IP transport refuses before sending (the same request in flight, or no free exchange slot) fails with `BvlcExchangeError::Refused` carrying the reason, in place of an encoding error (#1841). ([897fe68](https://github.com/jscott3201/rusty-bacnet/commit/897fe6898ed44b4cc34fb7d57725585b3bd1ec17))

- The router core's admission check builds one arrival record per frame, which
  trims the firmware router image, and the hosted router hands its own network
  controls over without decoding the frame a second time (#1844). ([d7df2c9](https://github.com/jscott3201/rusty-bacnet/commit/d7df2c954f04732d5dddef8f9c30c2acc5eca22c))

- `bacnet-bip-core` exposes `Link::listener_keeps`, the node's broadcast-listener verdict, and the B/IP transport's frame tap uses it, so a foreign device's listener no longer taps a Forwarded-NPDU its node refuses (#1856). ([897fe68](https://github.com/jscott3201/rusty-bacnet/commit/897fe6898ed44b4cc34fb7d57725585b3bd1ec17))

- **Breaking (Rust API):** `Bip6Transport::start` refuses a foreign-device registration whose BBMD isn't an IPv6 unicast host (link-local, IPv4-mapped and the like); `Bip6ForeignDeviceConfig::check` runs the same test (#1941). ([7180be1](https://github.com/jscott3201/rusty-bacnet/commit/7180be1a1cec03a607335bfd5a5f5982b3658763))

- **Wire:** a BBMD that serves a B/IP multicast group takes writes to BACnet_IP_Multicast_Address, and a ReinitializeDevice activates the new group together with the BDT written beside it, both or neither (#1963). ([897fe68](https://github.com/jscott3201/rusty-bacnet/commit/897fe6898ed44b4cc34fb7d57725585b3bd1ec17))

- The website groups its guides by task, with a start path per audience,
  synced CLI, Python and Rust tabs, and separate integration and contributor
  docs; its first-read and shared-endpoint samples run in CI. Old URLs and
  section links still lead to the new pages (#1989). ([2af3a92](https://github.com/jscott3201/rusty-bacnet/commit/2af3a9265db6f1d3e0f1353f028109c31adf0c94))

- **Python API:** a trend log failure datum, a router cleanup failure and an
  SC `nak` connection event give `ErrorClass`, `ErrorCode`, `RejectReason`
  and `AbortReason` members that still equal the wire integers (#2025). ([a333900](https://github.com/jscott3201/rusty-bacnet/commit/a33390091dbcd33ee75dd4212cbb5b84be5fa077))

- **Breaking (Rust API):** `ServerPolicy` decisions for received requests,
  a Python `mutation_policy` callable included, run on the blocking pool with
  no lock held, every WritePropertyMultiple element decided first, so a
  blocking policy no longer stalls other clients or `stop()` (#2032). ([ae1d2b6](https://github.com/jscott3201/rusty-bacnet/commit/ae1d2b6e2ac425a47cf24f5c8010faec6c3598d4))

- **Breaking (Rust API):** `AnyTransport` drops its serial-port type
  parameter: the MS/TP variant boxes its port. `BACnetClient`, `BACnetServer`,
  `RouterPort` and `EndpointSession` default to `AnyTransport`, and
  `build_any()` takes no type parameter (#2039, #2043). ([53a65d4](https://github.com/jscott3201/rusty-bacnet/commit/53a65d442344e5da6f199e7f14cfaebe0a8a3b2a))

- **Breaking (Rust API):** A server or endpoint refuses to start a registered
  B/IPv6 Network Port whose transport VMAC isn't the served Device's
  instance, so the port never publishes another Device's VMAC (#2057). ([b59ffc1](https://github.com/jscott3201/rusty-bacnet/commit/b59ffc15f79254e6e8a7a5588a324ab43160884d))

- **Breaking (Rust API, Python API):** A server or endpoint refuses a
  configured DCC or ReinitializeDevice password that is empty or over 20
  characters: at start in Rust, with ValueError at construction in Python. An
  empty password from a peer counts as none (#2060, #2094). ([b59ffc1](https://github.com/jscott3201/rusty-bacnet/commit/b59ffc15f79254e6e8a7a5588a324ab43160884d))

- The TUI's browser and watch list show a property the device couldn't give in kebab case (`unknown-property`, `rejected: unrecognized-service`), and a profile in use names the front end and process holding it (#2065). ([794d70d](https://github.com/jscott3201/rusty-bacnet/commit/794d70d0dbd2cfffd673d8926e7e7ef992009c8e))

- **Breaking (Python API):** `decode_log_records` returns a notification's
  `event_values` as a mapping keyed by member name, with the event type as
  `kind`, instead of the encoded `bytes` (#2073). ([ab03154](https://github.com/jscott3201/rusty-bacnet/commit/ab0315425214f99b3832bff9a7e3e3465688a0e4))

- **Breaking (CLI output):** `bacnet read-range` of an Event Log ends each
  notification's datum with its event values, named for its event type, and
  adds them as typed `event_values` to the record's JSON (#2073). ([ab03154](https://github.com/jscott3201/rusty-bacnet/commit/ab0315425214f99b3832bff9a7e3e3465688a0e4))

- `bacnet write` sends a number as the property's type: ENUMERATED for an enumeration, REAL, Double, INTEGER or Unsigned for an analog or integer value. Bare dates and times now parse, and `date:`/`time:` refuse out-of-range fields instead of wrapping (#2075). ([7e9064a](https://github.com/jscott3201/rusty-bacnet/commit/7e9064a35bbaf015c1230234c3f776661fdac1db))

- **Breaking (CLI output):** `bacnet alarms` prints a decoded table, or JSON, of each
  object's event state, transitions, timestamps, notify type and priorities, and
  follows the device's pages up to `--max`, instead of hex (#2077). ([a3c0cb8](https://github.com/jscott3201/rusty-bacnet/commit/a3c0cb838165a6bafe83ddf8ef6d5cb6d3e71406))

- **Breaking (Rust API, Python API):** `get_event_information` returns the
  decoded acknowledgment instead of raw octets: a `GetEventInformationAck` in
  Rust, and `{"summaries": [...], "more_events": ...}` with named states,
  `BitString` transitions and timestamps in Python (#2077). ([a3c0cb8](https://github.com/jscott3201/rusty-bacnet/commit/a3c0cb838165a6bafe83ddf8ef6d5cb6d3e71406))

- **Breaking (CLI output):** `read`, `readm`, `read-range` and `subscribe`
  show values decoded as the TUI does: enumerations and bits by name,
  schedules, timestamps and recipients rendered, and lists whole. JSON adds
  each value's typed form under `decoded` (#2078). ([93cd936](https://github.com/jscott3201/rusty-bacnet/commit/93cd936941f895a4f02e05abb5783031beeffae4))

- **Breaking (Rust API, Python API):** `create_object` returns the created
  object's identifier, decoded by the new `CreateObjectAck`, in Rust and
  Python, and the CLI's `create-object` prints it instead of the
  acknowledgment's hex (#2080). ([6fbeb0b](https://github.com/jscott3201/rusty-bacnet/commit/6fbeb0b95e29c74de518ce1db31a582f07237644))

- **Breaking (Python API):** `atomic_read_file` and `atomic_write_file`
  return their decoded acknowledgments as dicts, and bit strings read,
  summarized, logged or in `result_flags` come back as a `BitString` with
  `bits` and, where the type is known, named set bits (#2080). ([6fbeb0b](https://github.com/jscott3201/rusty-bacnet/commit/6fbeb0b95e29c74de518ce1db31a582f07237644))

- **Breaking (wire):** An Event Enrollment refuses an Event_Parameters write
  whose command-failure, access-event or other newly decoded algorithm doesn't
  follow the standard's form, which it used to keep as opaque octets (#2090). ([ab03154](https://github.com/jscott3201/rusty-bacnet/commit/ab0315425214f99b3832bff9a7e3e3465688a0e4))

- A server keeps the Max_APDU_Length_Accepted it resolved at start when its
  transport's receive capacity later falls; replies still fit each route. The
  Rust API guide now says so (#2093). ([d833ce7](https://github.com/jscott3201/rusty-bacnet/commit/d833ce7388d7c4b24f9fe4b63e2854338a1afbc9))

- The README is now a short landing page, with a loopback quickstart, a tour of the Rust server, Python COV, the terminal UI and the MCP server, and links into the website; PR CI runs or checks each of its code blocks (#2105). ([42d1cdb](https://github.com/jscott3201/rusty-bacnet/commit/42d1cdb03019e773fb7f80968780f572f9fba4f2))

- **Wire:** The MCP watch hub polls a device's points together in batched ReadPropertyMultiple requests, backs off per device, rereads a point before retrying its subscription; the TUI asks a too-large batch again a row at a time by RPM rather than ReadProperty (#2115). ([b5fcb5a](https://github.com/jscott3201/rusty-bacnet/commit/b5fcb5a40cb5e6f6785b93140244526d78478674))

- **Breaking (CLI output):** `bacnet read` and `readm` show a binary or
  multi-state state with the object's text, `2 (Low)`, for one extra read an
  object. JSON `value` changes for such states (`inactive` becomes
  `inactive (Inactive)`); scripts should use `decoded` (#2132). ([d17eed3](https://github.com/jscott3201/rusty-bacnet/commit/d17eed3df9008d9c969fbb578433c9c5de4f78dc))

### Fixed

- TUI watch rows now retry COV after an initial read or subscription times out, using the existing bounded backoff while polling. Removing a row or quitting preserves cancellation of a possible subscription across queued and in-flight retries (#1792). ([5b6f541](https://github.com/jscott3201/rusty-bacnet/commit/5b6f541322cac7b346e8fdb749689b0c5c4b2239))

- **Breaking (Rust API):** Passive MS/TP serial monitoring uses native read-only access and awaited release. Failed cleanup blocks CLI replacement, cancelled stops retain progress, and Unix preserves inherited hangup policy (#1854). ([a73a4e1](https://github.com/jscott3201/rusty-bacnet/commit/a73a4e1de959eed40a6f22553a034b41f1c1643e))

- Client stress benchmarks now report typed request failures and invalidate incomplete runs instead of silently omitting failed clients or steps. Repeated comparisons retain reproducible inputs and separate successful latency from failure timing (#1979). ([03d9254](https://github.com/jscott3201/rusty-bacnet/commit/03d9254aa0485d75c8fa3217ff04aff6c7779de4))

- **Breaking (Rust API):** Router shutdown awaits transport cleanup and reports failures. Cancelled startup and shutdown retain cleanup ownership; dropping a router initiates cleanup (#2002). ([0b15966](https://github.com/jscott3201/rusty-bacnet/commit/0b15966b17fb889e36f4f6cd8742afaa8c65bca8))

- **Wire:** A router drops a global broadcast or Who-Is-Router whose source
  address is its own, since only a loop brings its own message back, so its
  application no longer receives its own broadcast; counted in
  `own_source_drops` (#2021). ([e0d88ef](https://github.com/jscott3201/rusty-bacnet/commit/e0d88efbd55ca2fe010f33a660fd9be081b17b2c))

- **Python API:** A client call or entry queued behind a pending `async with`
  entry now fails with "client closing" as soon as `stop()` is called, instead
  of waiting for that entry to finish (#2030). ([ae1d2b6](https://github.com/jscott3201/rusty-bacnet/commit/ae1d2b6e2ac425a47cf24f5c8010faec6c3598d4))

- **Wire:** DeviceCommunicationControl and ReinitializeDevice count the
  20-character password limit in characters, not octets, so a server accepts a
  valid non-ASCII password longer than 20 octets (#2060). ([b59ffc1](https://github.com/jscott3201/rusty-bacnet/commit/b59ffc15f79254e6e8a7a5588a324ab43160884d))

- DCC and ReinitializeDevice requests with a password over 20 characters
  fail before sending: `encode` now returns an error, the CLI `control` and
  `reinit` refuse it at parse time, and the Python client raises ValueError
  (#2085). ([b63b8ff](https://github.com/jscott3201/rusty-bacnet/commit/b63b8ffaeba6360a5a117b162c64ee335ee44c55))

- **Wire:** a server rejects a DCC or ReinitializeDevice password over 20
  characters with PARAMETER_OUT_OF_RANGE. DCC used to answer with an Error
  (SERVICES, OTHER) and ReinitializeDevice with INVALID_DATA_ENCODING (#2085). ([b63b8ff](https://github.com/jscott3201/rusty-bacnet/commit/b63b8ffaeba6360a5a117b162c64ee335ee44c55))

- The client's advertised max-APDU and its request segment size rise again
  when the transport's limit grows after start, such as a router port or an
  SC hub failover publishing a larger one, still capped by the configured
  maximum (#2086). ([b63b8ff](https://github.com/jscott3201/rusty-bacnet/commit/b63b8ffaeba6360a5a117b162c64ee335ee44c55))

- **Wire, Python API:** A DateTime Value or DateTime Pattern Value now sends
  each set Priority_Array slot as one date-time element, so a whole read gives
  16 slots; the CLI, TUI and Python show that slot as its date and time
  (#2098). ([d833ce7](https://github.com/jscott3201/rusty-bacnet/commit/d833ce7388d7c4b24f9fe4b63e2854338a1afbc9))

- An idle BACnet/SC device no longer drops a hub that answers its heartbeats,
  sends a heartbeat every interval instead of every second one, and drops an
  unanswered link one timeout after the last frame received, sooner than
  before (#2124). ([773c402](https://github.com/jscott3201/rusty-bacnet/commit/773c4025e116b27b5d875921faee6290dfd9d565))

- **Breaking (Rust API):** A generated PICS takes Protocol_Version,
  Protocol_Revision and its vendor block from the Device it describes, so it
  no longer claims revision 24 or prints stale details; `PicsConfig` loses
  those six fields (#2125, #2137). ([a0b6719](https://github.com/jscott3201/rusty-bacnet/commit/a0b67190d6f635ec8a6379cda11eff34b68dde46))

- **Wire:** BACnet/SC direct connections now take part in heartbeats: an
  accepted connection answers Heartbeat-Request, and a dialed one sends a
  heartbeat when nothing has been received for the interval and closes the
  link when it goes unanswered (#2127). ([b6dfd08](https://github.com/jscott3201/rusty-bacnet/commit/b6dfd08737f7937087b7d1a02e3c38f9f1214108))

- **Wire:** A direct BACnet/SC listener keeps an accepted link for 360 seconds
  without traffic instead of 60, and counts what it sends as traffic, covering
  every fixed heartbeat period Annex AB.6.3 allows; raise it with
  `with_idle_timeout` for initiators set above 300 seconds (#2133). ([f0cde1c](https://github.com/jscott3201/rusty-bacnet/commit/f0cde1c6433091d16263acf24940585d5b027bf1))

- `DirectListener::start` rejects an idle timeout of zero or over a day, and a
  connect timeout of zero or over 300 seconds, instead of closing every link,
  refusing every peer or panicking (#2133). ([f0cde1c](https://github.com/jscott3201/rusty-bacnet/commit/f0cde1c6433091d16263acf24940585d5b027bf1))

- **Wire:** The SC hub no longer retires a connector just for not answering its
  probes; it waits until nothing has arrived since the probe for 360 seconds
  (`ScHubProbePolicy::with_liveness_bound`), so a dead connector now lingers
  about 8 minutes instead of 65–95 seconds (#2141). ([479b202](https://github.com/jscott3201/rusty-bacnet/commit/479b20292300b92236dfcd9df6c3accb4d7da7b1))

## [0.14.0] - 2026-10-21

### Release highlights

This pre-1.0 release ships the terminal UI and a performance and security
pass. It breaks Rust, Python and CLI APIs and changes some on-the-wire
behaviour, most visibly what the CLI does with no command, which commands
may write, and how a BACnet/SC node admits traffic. Before moving a v0.13.0
integration, read the
[upgrade guide](https://jscott3201.github.io/rusty-bacnet/project/upgrading/),
which groups what changes by area; the migration notes below give the exact
replacements. Conformance remains partial, and this release is not a
full-conformance or BTL certification claim.

- **The TUI is the CLI.** Plain `bacnet` on a terminal opens a full-screen
  terminal UI with saved B/IP, BACnet/SC and MS/TP profiles, a device
  browser, a watch list, guarded write sessions with a revert ledger, and
  Network, SC, MS/TP and Capture diagnostics with pcap export. The shell is
  gone, and one-shot commands that change a device need `--allow-write`
  (and `--yes` for DCC and reinitialize).
- **Faster requests.** A B/IP ReadProperty round trip costs less at every
  step from transport to handler: the last cut alone took 13% of the
  instructions (47,610 to 41,454) and half the bytes allocated, and one
  client gets about 36% more requests a second than on 0.13.0, with a third
  lower median latency, on the same machine.
- **Security.** One `ServerPolicy` makes every server authorization
  decision, and policies and a hardened router's control authorizer see the
  verified certificate principal of a direct BACnet/SC peer (#518, #524). SC
  nodes rate-limit network-layer messages per source, the CLI and TUI lint
  their BACnet/SC credentials before dialing, and `bacnet sc-check` inspects
  them offline.
- **NAT and multicast.** A BBMD can run behind a NAT router at a configured
  global address, and B/IP nodes and BBMDs can use an IPv4 multicast group,
  from Rust, Python and the CLI, with the matching Network Port rows (#940,
  #941).
- **MS/TP real time.** On Linux the MS/TP transport's dedicated thread can
  run under `SCHED_FIFO` pinned to chosen CPUs, timer lateness is kept in a
  histogram, and a receive-only monitor maps a trunk without transmitting
  (#501, #958, #1897).
- **Quieter logs.** Warnings a peer can set off once per packet or
  connection log at most once per 10 seconds with a count, and Python
  applications receive the stack's logs through `logging` (#1724, #1950).
- A new `no_std` crate, `bacnet-npdu`, holds the network-layer vocabulary
  that every crate now shares, and the codec crates build without an
  allocator, with errors that format no text until displayed.

### Migration notes

- **MS/TP execution mode (Rust API, #501):** `MstpExecutionMode::DedicatedThread`
  now carries an `MstpThreadConfig`, and the enum is `Clone` but no longer
  `Copy`. Write `MstpExecutionMode::dedicated_thread()` for the old behaviour,
  and clone a mode you use more than once. ([7260f31](https://github.com/jscott3201/rusty-bacnet/commit/7260f313ea013749cdcb7be40062d8ef3c83dc24))

- **SC admission (Rust API, #518):** `ScNpduAdmissionPolicy`, `ScNpduDropCounts`
  and the new `ScControlRateLimit` are `#[non_exhaustive]`; construct them via
  `Default` or the builders. An SC node now drops a source's network-layer
  messages beyond 256 at once or 32 a second; a site with a router fronting many
  networks raises it with `with_control_rate_limit()`. ([0476eb5](https://github.com/jscott3201/rusty-bacnet/commit/0476eb52a86d5b4e6e73618ce88c9b73cd605f23))

- **Server policy (Rust API, #524):** the four `*_authorizer` fields and setters,
  and the `LifeSafetyOperationAuthorizer`, `AuditNotificationAuthorizer` and
  `UnconfirmedAuditNotificationAuthorizer` aliases, are gone: implement
  `ServerPolicy` or chain `FnPolicy` closures. `.policy(..)` replaces any earlier
  policy, so merge them into one. `MutationAuthorizer` is now
  `mutation::DeviceWriteAuthorizer`. See
  [Server authorization policy](docs/mutation-policy.md). ([546f017](https://github.com/jscott3201/rusty-bacnet/commit/546f017e703382e00f2e7ec1d7b7597d591d4503))

- **Typed errors and units (Rust API, #915):** `Error::Protocol`,
  `Error::Structured` and `TsmResponse::Error` hold `ErrorClass`/`ErrorCode`,
  and `Error::protocol` takes them; `Reject`/`Abort` hold `RejectReason`/
  `AbortReason`. Match on the constants, or use `from_raw`/`to_raw`. Pass
  `EngineeringUnits` to the analog, accumulator, pulse converter and loop
  constructors and to `StagingConfig::units`. ([f729a45](https://github.com/jscott3201/rusty-bacnet/commit/f729a457dc9afc433d2b857ee2d6dd1284fe0de4))

- **BBMD options and NAT (Rust API, #940, #1668):** a `BbmdOptions` literal
  naming every field adds `nat: None` and `alone_on_subnet: false`, or ends
  with `..BbmdOptions::default()`; a `match` on `DataLinkSupport` adds a
  wildcard arm; build `Tables` with `Tables::new`;
  `BbmdState::local_address()` returns a `SocketAddrV4` (was
  `([u8; 4], u16)`), and the new `own_address()` gives the BDT's own address. ([7b81a3f](https://github.com/jscott3201/rusty-bacnet/commit/7b81a3f167931793827f40a337c9abe7ccc605d9))

- **B/IP multicast (Rust API, #941):** build a `BipPort` with
  `BipPort::new(endpoint, mode)` in place of a struct literal, and add a
  group view with `.with_multicast(...)`. ([305283f](https://github.com/jscott3201/rusty-bacnet/commit/305283f7b6a8aa7d896ef7243ba0ddb7c4f1c3e9))

- **BACnet/SC CLI (#968):** an expired or not-yet-valid operational
  certificate, or a key that does not match it, is now refused before the dial
  with a "SC credential check refused the dial" error instead of failing at the
  hub; renew or fix the files. In the TUI, a profile with check warnings
  connects only after `y` accepts them. See
  [Before a dial](docs/sc-check.md#before-a-dial). ([9f18cc3](https://github.com/jscott3201/rusty-bacnet/commit/9f18cc3b39cd5365183fa9f332ce2e6ad1e30061))

- **CLI write guard (#972):** add `--allow-write` to scripts that run `write`,
  `create-object`, `delete-object`, `file-write`, `ack-alarm`, `time-sync` or
  `unregister`, and `--allow-write --yes` for `control` (`dcc`) or `reinit`.
  A refusal exits with status 4. An indefinite `subscribe` needs
  `--lifetime 0 --allow-write`. See [the write guard](docs/CLI.md#write-guard). ([f0b530d](https://github.com/jscott3201/rusty-bacnet/commit/f0b530d4f7a18008d3227c032ec8d6d499f68abe))

- **CLI (#974):** `bacnet shell` is gone: open the TUI (`bacnet` or `bacnet
  tui`) or use the one-shot commands, with `--json` for scripts and screen
  readers. A script that piped commands into the shell calls one one-shot per
  command instead (default targets become explicit). For `devices`, use
  `discover` (or `discover --json`) or the TUI's device list.
  `--no-default-features` builds the CLI without the TUI. ([b98aac9](https://github.com/jscott3201/rusty-bacnet/commit/b98aac93d39b1313ff5492a91f29f7335293be41))

- **Typed single reads (Python API, #1499, #1888):** compare these reads by
  `.tag` and `.value` (a shed level is `{"kind", "value"}`, a factor
  `(format_type, format_class, value)`, Event_Algorithm_Inhibit_Ref an
  `object_property_reference` mapping of `object_identifier`,
  `property_identifier` and `property_array_index`); the new `.octets` gives
  the octets. See [typed constructed values](docs/python-api.md#typed-constructed-values). ([09c332c](https://github.com/jscott3201/rusty-bacnet/commit/09c332ce7fe817c0cadf44148dfb10f06eb3118c))

- **Decoding errors (Rust API, #1646, #1776):** match
  `Error::Decoding(DecodeError)`, not the `{ offset, kind, message }`
  variant; `Error::decode_fault()` reads its offset and kind. `decoding`,
  `decoding_kind`, `invalid_tag`, `missing`, `trailing`, `out_of_range`,
  `overflow` and `tagged::misplaced_tag` take a `&'static str`; for numbers
  or context, build a `DecodeError`. `decode_ctx_fixed` takes a `Fixed`, and
  the WPM cursor error holds `error: DecodeError`, not `message`. ([fca2389](https://github.com/jscott3201/rusty-bacnet/commit/fca238953b304bc79ffb0bec231939acd7eec465))

- **Router port numbers (Rust API, #1698):** give every `RouterPort` and
  core `PortConfig` a network number from 1 to 65534. For 0 or 0xFFFF,
  `BACnetRouter::start` now fails before starting any transport, and
  `Router::new` returns the new `ConfigError::ReservedNetwork`. ([71f238d](https://github.com/jscott3201/rusty-bacnet/commit/71f238da8f30878b07abdbaf36116c6c7564fcbd))

- **Network layer replies (Rust API, #1699):** a `ReceivedApdu` built by hand
  sets the new `router_response: None` (a router fills it in only for a
  Confirmed-Request it delivers locally); keep `response_route()` for router
  deliveries. The `*_on_issuance` callbacks must own their captures
  (`Send + 'static`), since a router queue may hold them until the send. ([b24829e](https://github.com/jscott3201/rusty-bacnet/commit/b24829eeea1c014465279febb9a90d71f3286cab))

- **NetworkLayer buffering (#1713):** the raw receiver has no 256-APDU queue
  of its own, so the transport's queue is the only buffer: 256 NPDUs on most
  links, 64 on MS/TP (before, 64 + 256). Read overload drops from the
  transport's counters. ([ed71a48](https://github.com/jscott3201/rusty-bacnet/commit/ed71a48addbc185cf68c3a02ce10b3bd18848ea5))

- **NetworkLayer (Rust API, #1713):** `NetworkLayer::start` returns
  `bacnet_network::layer::ApduReceiver` (`recv`, `poll_recv`, `try_recv`,
  `close`, `is_closed`) instead of `mpsc::Receiver<ReceivedApdu>`: `recv_many`,
  `poll_recv_many`, `blocking_recv`, `len`, `is_empty`, `capacity` and
  wrapping it in `ReceiverStream` are gone. Keep polling it while you need
  network controls, or use `start_with_admission`; `stop` ends its stream. ([ed71a48](https://github.com/jscott3201/rusty-bacnet/commit/ed71a48addbc185cf68c3a02ce10b3bd18848ea5))

- **Late send refusals (Rust API, #1716):** to return a length rejection for
  a send refused after queueing, a router-core adapter keeps each send's
  `reject_origin`, passes it to `Router::refused_later` and drains the
  resulting actions. A custom transport returns the new `Error::SendTooLong`
  for a length refusal only before it queues or writes any bytes. ([a47b0ae](https://github.com/jscott3201/rusty-bacnet/commit/a47b0aed2157e639d0083348e74ed427b8282f5b))

- **Device identity (#1720):** Use `DeviceIdentity`, `ServerConfig.device`,
  `DeviceConfig.identity` and `.device(...)` instead of separate identity fields
  or endpoint `.identity(...)`/`.with_identity(...)`. Without a database, full
  servers generate a Device from their configured/default identity; endpoints
  require explicit `.device(...)`. Supplied Devices must match the resolved
  identity. See [migration](docs/rust-api.md#local-receive-capacity-and-outgoing-limits). ([b146ed1](https://github.com/jscott3201/rusty-bacnet/commit/b146ed1e637e3975d891423547be2226e46713ac))

- **Router groups (Rust API, #1721):** use glue port configurations or
  `PortConfig::new(network, mac, limits, groups)` instead of struct literals.
  Move `Host::group` implementations to a `GroupClassifier` and pass it as
  the `G` parameter of `Storage` and `Router`, after `N`. The B/IP and MS/TP
  group helper functions and methods are removed; call
  `config.groups.classify(mac)`. ([5ce7592](https://github.com/jscott3201/rusty-bacnet/commit/5ce759270441155b6e784e2626419eb3503365bf))

- **AnyTransport (Rust API, #1725):** Add a `_` arm to matches outside
  `bacnet-transport`. Keep arms for the transports the caller supports and choose
  an appropriate fallback for other transports. Existing variants remain
  directly constructible. ([7e3450c](https://github.com/jscott3201/rusty-bacnet/commit/7e3450c9b04c2b9f70b5acbb836ca140c0ac2128))

- **BBMD port (Rust API, #1766):** `BbmdPort` runs the BBMD's `Link`, not a
  `Node`, so a BVLC-Result or table ACK reaching it is `Ingress::Handled`
  and no longer counts in `NodeCounters::unmatched_responses`; a BBMD that
  runs exchanges of its own drives a `Node` beside the port. ([d930e28](https://github.com/jscott3201/rusty-bacnet/commit/d930e28ee895bb5f7f98fa9e1a2e50004ad6fd98))

- **B/IP port driver (Rust API, #1766):** use `bacnet_bip_core::port`:
  `NodePort::new(node, held)`, `BbmdPort::new(link, tables, targets, rows)`,
  with `HeldBroadcast`, `Datagrams` (refusing with `SendRefusal::SocketFull`
  or `SocketError`), `Ingress` and `PortError` there; route through
  `bacnet_router_core::bip::BipPort` (`config`, `arrived`, `send`).
  `Ingress::Management` and `BbmdPort::on_deadline` are gone; management
  requests are `ForBbmd::Management(Request)`. ([d930e28](https://github.com/jscott3201/rusty-bacnet/commit/d930e28ee895bb5f7f98fa9e1a2e50004ad6fd98))

- **Router core (Rust API, #1767):** `router::Counters` fields are `u32`
  counts since the last `Router::take_counters()`; add them to your own
  totals. `Options::route_cap` is an `Option<u16>` (`None` fills the table),
  and `Options::default()` is `STANDARD`. `bacnet_network::router::Counters`
  is now its own `u64` type, not a re-export. ([d930e28](https://github.com/jscott3201/rusty-bacnet/commit/d930e28ee895bb5f7f98fa9e1a2e50004ad6fd98))

- **bacnet-time versioning (#1768):** a direct dependency on `bacnet-time`
  names that crate's own version, 0.13.1 in this release, not the release's:
  later releases may leave it where it is. The other crates already name the
  one they need. ([9a1ee25](https://github.com/jscott3201/rusty-bacnet/commit/9a1ee25c2be326718adb04da3d791adcc2e0fc4e))

- **MS/TP core (Rust API, #1769):** build the core with
  `MasterCore::new(config, &mut storage, now)` over a `StandardStorage` or
  `ExtendedStorage` (`from_parts` keeps the old arguments); rename
  `HeaplessQueues` to `FixedQueues`; the `on_*` line inputs,
  `on_transmit_complete` and `on_transmit_aborted` return `()`, so drop
  `?`/`unwrap` and watch `adapter_errors`; match `ConfigError`,
  `TransmitError` or `RequestError` where you matched `CoreError`. ([561a5a4](https://github.com/jscott3201/rusty-bacnet/commit/561a5a46aaf5dcaafaaac1c94bc7b072b0073859))

- **MS/TP transmit (Rust API, #1769):** match
  `Action::Transmit { id, header, length }`; right before enabling the line
  driver call `on_transmit_started(id, now)`, send the octets in its
  `Ok(frame)`, and send nothing on `Err` (a deferred frame comes back as a
  new `Transmit` action). Stop copying the frame at the poll. ([561a5a4](https://github.com/jscott3201/rusty-bacnet/commit/561a5a46aaf5dcaafaaac1c94bc7b072b0073859))

- **Router MS/TP port (Rust API, #1769):** build it with
  `MstpPort::new(port, core)`, take its `PortConfig` from its `port_config`
  method (`MstpPort::config` is now the free `mstp::port_config`), poll
  `poll_action()` (NPDUs arrive as `PortAction::Arrived`), call `release`
  and `send` on the port, and reach the core through `core_mut()`. ([561a5a4](https://github.com/jscott3201/rusty-bacnet/commit/561a5a46aaf5dcaafaaac1c94bc7b072b0073859))

- **NPDU decode errors (Rust API, #1770):** `NpduDecodeError` no longer
  converts from `bacnet_types::Error` or reports a `source()`; its
  `Malformed` case becomes `Error::Decoding`, and an empty or one-octet
  buffer is `Decoding` with kind `Missing` where it was `BufferTooShort`. ([62a5baf](https://github.com/jscott3201/rusty-bacnet/commit/62a5baf1dbe0fa014b1bc9948d76a86b4a9d9807))

- **More network-layer renames (Rust API, #1770):** `BACNET_PROTOCOL_VERSION`
  is `bacnet_npdu::VERSION`, `NpduAddressField` is
  `bacnet_npdu::AddressField`, router-core's `Limits::MIN` is
  `router::MIN_PORT_LIMIT`, and `bacnet_mstp_core::{NetworkPriority,
  PriorityError}` are under `bacnet_mstp_core::npdu`. bacnet-encoding
  re-exports the crate as `bacnet_encoding::npdu::view`. ([62a5baf](https://github.com/jscott3201/rusty-bacnet/commit/62a5baf1dbe0fa014b1bc9948d76a86b4a9d9807))

- **Network-layer types (Rust API, #1770):** import `NetworkMessageType`,
  `RejectMessageReason`, `NetworkPriority` (now `Normal`, `Urgent`,
  `CriticalEquipment`, `LifeSafety`), `NpduLimits` and `MAX_MAC_LEN` from
  `bacnet_npdu`. Router core: `MessageType`, `RejectReason`, `Limits`,
  `Npdu::parse` and `write` become `NetworkMessageType`,
  `RejectMessageReason`, `NpduLimits`, `decode` and `encode_into`. ([62a5baf](https://github.com/jscott3201/rusty-bacnet/commit/62a5baf1dbe0fa014b1bc9948d76a86b4a9d9807))

- **Owned NPDU (Rust API, #1770):** `bacnet_encoding::npdu::Npdu` drops
  `is_network_message` (call `is_network_message()`), its `message_type` is
  an `Option<NetworkMessageType>` and `NpduDecodeError::Malformed` carries a
  `bacnet_npdu::Malformed`; `ControlAuthContext::message_type` is a
  `NetworkMessageType`, and `router_table` no longer re-exports `Mac` or
  `RejectReason`. ([62a5baf](https://github.com/jscott3201/rusty-bacnet/commit/62a5baf1dbe0fa014b1bc9948d76a86b4a9d9807))

- **Reject payload (Rust API, #1794):** `RejectMessageToNetwork` and
  `decode_reject_message_to_network` leave `bacnet_encoding::npdu`, and
  router-core's `message::Reject` is gone: use
  `bacnet_npdu::RejectMessageToNetwork`, whose `decode` (was `parse`) returns
  a `RejectLengthError` and whose `dnet` field is now `network`. ([d89ce35](https://github.com/jscott3201/rusty-bacnet/commit/d89ce350037e2bae3ef3fd07add35a9135ec3748))

- **Encoding and range errors (Rust API, #1646, #1776, #1777, #1802):** match
  `Error::Encode(EncodeError)`, not `Error::Encoding`, for codec encoder
  refusals, and `Error::Range`, not `Error::Encoding` or `Error::OutOfRange`,
  for range checks: the APDU and NPDU encoders and validators,
  `ObjectIdentifier::new`, `DeviceInstanceRange`, an over-long NPDU address
  and oversized lighting, color and elevator command members.
  `Error::Segmentation` holds a `SegmentationError` enum. ([28262cb](https://github.com/jscott3201/rusty-bacnet/commit/28262cb7745816848f9efa447eb61c63ce3f06fe))

- **Log record failures (Rust API, #1814):** `LogDatum::Failure` and
  `LogValue::Failure` hold `error_class: ErrorClass` and
  `error_code: ErrorCode` instead of `u32`s. Build them from the constants
  (`ErrorClass::PROPERTY`) or `from_raw`, and read the numbers with
  `to_raw`. Decoding a record whose failure class or code is wider than 16
  bits now fails instead of keeping the value. ([a25f68d](https://github.com/jscott3201/rusty-bacnet/commit/a25f68dc99e14845174cc87708c41832cfc0553c))

- **BVLC management errors (Rust API, #1822):** `read_bdt`, `read_fdt`,
  `write_bdt`, `delete_fdt_entry` and `register_foreign_device_bvlc` return
  `Result<_, BvlcExchangeError>`. Match `Nak(code)` (or call `nak()`) instead
  of the `"BVLC-Result: …"` encoding-error text, and `NoReply` instead of
  `Error::Timeout`; other errors arrive as `Transport(Error)`. The last three
  return `Ok(())` on success instead of a result code, and a NAK as `Err`. ([0af6ec6](https://github.com/jscott3201/rusty-bacnet/commit/0af6ec681d2d6fc5de8b34b4a644af08559be116))

- **Network Port foreign mode (Rust API, #1825):** build
  `BipPortMode::Foreign { bbmd, subscription_lifetime }` as
  `BipPortMode::fixed_foreign(bbmd, subscription_lifetime)`, or lend your own
  `ForeignRegistration`; read the values with `registration.bbmd()` and
  `registration.subscription_lifetime()`. ([06a380c](https://github.com/jscott3201/rusty-bacnet/commit/06a380cdaf2faa524d4d4dd169c3715b2193df86))

- **SC dial timeouts (Rust API, #1839):** a hub dial that times out is now
  `Error::Transport` carrying `ScConnectError::DialTimeout { timeout, stage }`
  (read it with `ScConnectError::from_io_error`), not `Error::Timeout`; a
  missing Connect-Accept is still `Error::Timeout`. Python still raises
  `BacnetTimeoutError` for both. ([2135122](https://github.com/jscott3201/rusty-bacnet/commit/21351229af03c18476ec4cc7435043e5bb3b0709))

- **Lighting outputs (Rust API, #1866):** `write_property` refuses
  Present_Value and Value_Source writes on Lighting Output and Binary
  Lighting Output, and Lighting_Command writes on Lighting Output. Call
  `write_property_from` with a `CommandOrigin`, as for the other commandable
  objects; in a server, `BACnetServer::write_local` with a
  `LocalCommandSource`. `LightingOutputObject::set_lighting_command` still
  takes an application command, with source NONE. ([12a6109](https://github.com/jscott3201/rusty-bacnet/commit/12a610922ac914143630259eb61343e3e18c6d82))

- **Event Enrollment Event_Type (#1868):** set Event_Parameters to choose the
  algorithm; Event_Type follows them. The `event_type` argument of
  `EventEnrollmentObject::new` and Python's `add_event_enrollment(event_type=)`
  now only name the algorithm of legacy octet-string parameters. An
  enrollment whose parameters are never set reads Event_Type NONE. ([12a6109](https://github.com/jscott3201/rusty-bacnet/commit/12a610922ac914143630259eb61343e3e18c6d82))

- **MS/TP counters (Rust API, #1897):** read `MstpCounters::late_deadlines`
  where you read `deadline_misses`, in `bacnet_mstp_core` and
  `bacnet_transport::mstp`. `bacnet_mstp_core::LATE_DEADLINE` is gone: set
  `MstpCoreConfig::late_deadline` instead (`DEFAULT_LATE_DEADLINE`, 1 ms). The
  Tokio transport counts from 5 ms (`HOST_LATE_DEADLINE`). ([07ca68e](https://github.com/jscott3201/rusty-bacnet/commit/07ca68e8657471fbdb3b70103a6fa15d2e588fb3))

- **CLI output (#1916):** a script reading `discover --json` takes the routed
  station from `station` (was `remote_mac`), and one reading `subscribe --json`
  takes it from `routed_source` (was `source_address`). Both hold `NET:0xHEX`,
  network included. The `discover` (`whois`) table's `Remote MAC` column is
  now `Station`. ([d6c84ee](https://github.com/jscott3201/rusty-bacnet/commit/d6c84ee6ed992eb4d7cd759612bbe507640fe517))

- **DeviceConfig (Rust API):** `DeviceConfig` has two new fields, `backup_and_restore` and
  `backup_failure_timeout`. Code that builds a `DeviceConfig` with a struct
  literal adds `..DeviceConfig::default()`. ([488f7ec](https://github.com/jscott3201/rusty-bacnet/commit/488f7ecf41123bf8f1c30b24a368199d904c1dbc))

### Security

- **Dependencies:** `Cargo.lock` takes `rustls-webpki` 0.103.16, which fixes
  RUSTSEC-2026-0382: certificate verification could accept a distrusted
  intermediate. It affects BACnet/SC TLS in the release binaries and wheels.
  Library users should run `cargo update -p rustls-webpki` (#1987).

- **Breaking (Rust API):** A hardened router's control authorizer sees the
  sending direct BACnet/SC peer's certificate principal for unicast controls (SC
  broadcasts arrive hub-relayed, with none), and SC nodes rate-limit
  network-layer messages per certificate or VMAC (#518). ([0476eb5](https://github.com/jscott3201/rusty-bacnet/commit/0476eb52a86d5b4e6e73618ce88c9b73cd605f23))

- **Breaking (Rust API):** One `ServerPolicy` now makes the server's
  authorization decisions, with documented defaults, and each context carries
  the verified direct BACnet/SC certificate principal (`ScPrincipal`); hub-relayed
  and non-SC requests carry none (#524). ([546f017](https://github.com/jscott3201/rusty-bacnet/commit/546f017e703382e00f2e7ec1d7b7597d591d4503))

- Rust and Python BACnet/SC consumers now require Rustls 0.23.46 or later,
  incorporating upstream security fixes while preserving the existing TLS
  verification policy and session resumption (#1737). ([616196c](https://github.com/jscott3201/rusty-bacnet/commit/616196cba929df0356555b42d38c26d3482d5fb7))

### Added

- **Rust API:** On Linux the MS/TP transport's dedicated thread can
  run under `SCHED_FIFO` and be pinned to CPUs (`MstpThreadConfig`, CLI
  `--mstp-rt-priority` and `--mstp-cpus`); `start` fails if either can't be
  applied, and `execution_status()` reports the outcome (#501). ([7260f31](https://github.com/jscott3201/rusty-bacnet/commit/7260f313ea013749cdcb7be40062d8ef3c83dc24))

- **Python API:** `sc_npdu_drop_counts()` adds `control_rate_drops`, the
  network-layer messages an SC node dropped over their source's rate limit (#518). ([0476eb5](https://github.com/jscott3201/rusty-bacnet/commit/0476eb52a86d5b4e6e73618ce88c9b73cd605f23))

- The BACnet enumeration types have a `name()` method that returns a value's
  constant name, or `None` for a value without one (#915). ([f729a45](https://github.com/jscott3201/rusty-bacnet/commit/f729a457dc9afc433d2b857ee2d6dd1284fe0de4))

- A BBMD can run behind a NAT router that port-forwards its B/IP port, at a
  configured global address (`BbmdOptions::nat`, `NatTraversal`; in
  `bacnet-bip-core`, `Tables::set_nat` and `bbmd::Nat`), with two-hop BDT
  rules and the global origin in the Forwarded-NPDUs it builds (#940). ([7b81a3f](https://github.com/jscott3201/rusty-bacnet/commit/7b81a3f167931793827f40a337c9abe7ccc605d9))

- **Wire:** an IPv4 BBMD's Network Port serves BACnet_IP_NAT_Traversal and
  BACnet_IP_Global_Address, writable in any order and activated together
  with the BDT; an activated setting is saved with the persisted BDT (#940). ([7b81a3f](https://github.com/jscott3201/rusty-bacnet/commit/7b81a3f167931793827f40a337c9abe7ccc605d9))

- The PICS draft can claim the B/IP NAT traversal data-link option
  (`DataLinkSupport::BipV4NatTraversal`) (#940). ([7b81a3f](https://github.com/jscott3201/rusty-bacnet/commit/7b81a3f167931793827f40a337c9abe7ccc605d9))

- **Python API:** `Bbmd(nat_global_address="ip:port",
  nat_private_ranges=[...])` runs a BBMD behind a NAT router (#940). ([7b81a3f](https://github.com/jscott3201/rusty-bacnet/commit/7b81a3f167931793827f40a337c9abe7ccc605d9))

- A B/IP BBMD can serve a multicast group (Annex J.8.3): with `.multicast(...)`
  in BBMD mode it forwards the group's broadcasts to its BDT peers and
  foreign devices and theirs to the group; its own BDT row must be two-hop,
  and its Network Port lists the group read-only (#941). ([d7fa8bb](https://github.com/jscott3201/rusty-bacnet/commit/d7fa8bbdefc8b9ed54ab554b0e1f4cc283941ff8))

- A B/IP node can join an IPv4 multicast group on an explicit interface
  (Annex J.8): its broadcasts go to the group and it takes broadcasts only
  from the group (`BipTransport::set_multicast`, `.multicast(...)` on the
  client, server and endpoint builders, #941). ([305283f](https://github.com/jscott3201/rusty-bacnet/commit/305283f7b6a8aa7d896ef7243ba0ddb7c4f1c3e9))

- The CLI takes `--bip-multicast GROUP`, `--bip-multicast-ttl` and
  `--bip-multicast-port`; TUI profiles keep the group, TTL and port, and
  the profile editor and summary show the group (#941). ([305283f](https://github.com/jscott3201/rusty-bacnet/commit/305283f7b6a8aa7d896ef7243ba0ddb7c4f1c3e9))

- Every registered NORMAL B/IP Network Port on an explicit interface now
  lists BACnet_IP_Multicast_Address (0.0.0.0 while off), writable with
  ReinitializeDevice activation, which moves the running node to the new
  group, and read-only without a handler (#941). ([305283f](https://github.com/jscott3201/rusty-bacnet/commit/305283f7b6a8aa7d896ef7243ba0ddb7c4f1c3e9))

- **Python API:** `BACnetClient`, `BACnetServer` and `BipEndpoint` take
  `multicast=Multicast(group, ttl=1, port=None)` to join a B/IP multicast
  group, and with `bbmd=Bbmd(...)` serve it as its BBMD (#941). ([305283f](https://github.com/jscott3201/rusty-bacnet/commit/305283f7b6a8aa7d896ef7243ba0ddb7c4f1c3e9))

- A manual Docker check of two BBMD sites and two foreign devices behind
  iptables NAT routers, `examples/docker/nat/run.sh`, runnable from the
  `NAT topology` workflow (#942). ([7b81a3f](https://github.com/jscott3201/rusty-bacnet/commit/7b81a3f167931793827f40a337c9abe7ccc605d9))

- B/IP, B/IPv6, BACnet/SC and MS/TP transports have a bounded, lossy frame
  tap, `frame_tap()`, that shows every link-layer frame sent and received,
  control traffic included, with no copying while nobody subscribes
  ([docs](docs/rust-api.md#frame-tap), #957). ([1f6fa88](https://github.com/jscott3201/rusty-bacnet/commit/1f6fa884c444e912a2f200f4bac30c9b765b3b38))

- `EndpointSession::mstp_diagnostics` returns the MS/TP transport counters of
  a session that `MstpEndpointBuilder` built (#958). ([1e41deb](https://github.com/jscott3201/rusty-bacnet/commit/1e41debefdfd945e3f7666c7f44089c97caa693f))

- `mstp::monitor::MstpMonitor` listens to an MS/TP trunk without ever
  transmitting and publishes per-station statistics (frame counts, CRC
  errors, token rotation and hold times, lost tokens, inferred Max_Master)
  and a lossy frame stream; `mstp_serial::ReceiveOnlyPort` opens its port
  (#958, #970). ([1e41deb](https://github.com/jscott3201/rusty-bacnet/commit/1e41debefdfd945e3f7666c7f44089c97caa693f))

- BACnet/SC hub-connector observability: `connection_events()` reports
  connects, disconnect causes, reconnects, failover and primary restore
  attempts, `connection_status()` gives the active hub, hub VMAC and
  heartbeat timing, and `ScClientBuilder::failover_hub_url` sets a failover
  hub (#959, #1828). ([a3479d4](https://github.com/jscott3201/rusty-bacnet/commit/a3479d4fca1423d87d3fc5c54936f1c0d07bd387))

- **CLI:** `find` prints the objects that answer its Who-Has, and
  `whois-router` (now with `--dnet` and `--wait`) lists the routers that
  answer with the networks they reach; both print a JSON array with `--json`
  (#960). ([603c082](https://github.com/jscott3201/rusty-bacnet/commit/603c082ceb6f2edb1075178503bea014a4bf329c))

- `BACnetClient` hands received I-Haves to `i_have_events()` subscribers, and
  `who_has_replies` sends a Who-Has and collects its answers over a wait (#960). ([603c082](https://github.com/jscott3201/rusty-bacnet/commit/603c082ceb6f2edb1075178503bea014a4bf329c))

- `BACnetClient` sends Who-Is-Router-To-Network and What-Is-Network-Number,
  lists routers with `discover_routers`, and reports I-Am-Router-To-Network,
  Network-Number-Is and Reject-Message-To-Network through `network_reports()`
  (#960). ([603c082](https://github.com/jscott3201/rusty-bacnet/commit/603c082ceb6f2edb1075178503bea014a4bf329c))

- `NetworkLayer::send_network_message` sends Who-Is-Router-To-Network and
  What-Is-Network-Number, and `ReceivedNetworkReport::parse` reads the reports
  a non-routing node acts on; `bacnet_router_core::table::is_reserved` is
  public (#960). ([603c082](https://github.com/jscott3201/rusty-bacnet/commit/603c082ceb6f2edb1075178503bea014a4bf329c))

- **TUI:** `:find NAME` lists the devices whose I-Have answers a Who-Has
  below the device table, and the Network screen's new Networks tab maps the
  routers heard to the networks they reach, flagging a network number two
  routers claim (#960). ([603c082](https://github.com/jscott3201/rusty-bacnet/commit/603c082ceb6f2edb1075178503bea014a4bf329c))

- `bacnet tui` keeps named B/IP and BACnet/SC profiles (hub URLs, credential
  paths but never their contents, a UUID made once), with saved
  first-use authorization and connect, disconnect and retry; it refuses a
  missing credential file before sending anything. Flags-only runs save
  nothing (#962). ([fffd440](https://github.com/jscott3201/rusty-bacnet/commit/fffd440c430b089485ca45c4f9b0fdb9711eaa53))

- `bacnet` read, readm, write and subscribe reach routed devices as
  `dnet:instance` or `dnet:0xMAC`, and every target takes a BACnet/SC VMAC as
  hex octets, which device tables now print on SC (#963). ([70fc320](https://github.com/jscott3201/rusty-bacnet/commit/70fc320b96b9713bb14108f526923fe17562d5da))

- `bacnet tui` opens a read-only device browser on Enter: the device card,
  the Object_List grouped by type, an object's properties with text status
  badges, and its priority array with the slot in control marked, beside the
  properties on wide terminals (#963, #1787). ([70fc320](https://github.com/jscott3201/rusty-bacnet/commit/70fc320b96b9713bb14108f526923fe17562d5da))

- `bacnet tui` can write: time-boxed write sessions armed with `W` (profiles
  default to `writes = "session"`), a preview of every write with
  confirmation tiers, a ledger that reverts every change, array
  elements too, and survives a crash, an exit guard, an audit log, and
  `--passive` (#964, #1801). ([ab81faf](https://github.com/jscott3201/rusty-bacnet/commit/ab81fafb28d79484f410b15b6c39f86aba743d68))

- `BACnetClient::manage_cov_property_subscription` renews a SubscribeCOVProperty
  subscription before its lifetime ends, as `manage_cov_subscription` does for
  SubscribeCOV (#965). ([4b8fe77](https://github.com/jscott3201/rusty-bacnet/commit/4b8fe7752281f8188d541b6de46c9f352d4fa6c7))

- `bacnet tui` has a watch list: COV with finite, renewed lifetimes that are
  cancelled on remove and exit, rate-capped polling when a device refuses
  COV, routed devices as `NET:INSTANCE`, sparklines, a footprint counter and
  an optional CSV log (#965, #1891). ([4b8fe77](https://github.com/jscott3201/rusty-bacnet/commit/4b8fe7752281f8188d541b6de46c9f352d4fa6c7))

- `bacnet tui` has a Network screen for BACnet/IP: foreign-device status with
  a renewal countdown and banners for a refusal, a silent BBMD or a lapsed
  lease, the BBMD's BDT and FDT with our own entry marked, and a BDT
  consistency matrix that surveys four BBMDs at once (#966, #1823, #1889). ([dd5f68c](https://github.com/jscott3201/rusty-bacnet/commit/dd5f68cd01d6eeeae393bcf4f7707cdf385b6b3d))

- `bacnet tui` has an SC screen: hub-connector status with failover and
  heartbeat, the hub's certificate chain, VMAC and UUID, an event timeline
  from the first connect, and a connection doctor that names the failing
  dial phase with a fix (#967, #1890). ([a6dcb23](https://github.com/jscott3201/rusty-bacnet/commit/a6dcb234d11afe96feca6ce14f92bac9e6050545))

- `bacnet sc-check` inspects local SC credential files offline with complete
  human/JSON reports, explicit local diagnostic severities and exit statuses,
  reproducible inspection time, and fallible output. It requires `sc-tls` (#968). ([edeb409](https://github.com/jscott3201/rusty-bacnet/commit/edeb40922b9a727a5e3b225a8e94e29c169206e2))

- Rust and Python can inspect bounded local SC PEM inputs offline, reporting
  certificate fingerprints, dates, SAN/KU/EKU findings, key consistency and
  advisory Unix key-file mode bits. Existing SC adapters share PEM decoding
  while retaining TLS policy and startup error ordering (#968). ([1e2ca94](https://github.com/jscott3201/rusty-bacnet/commit/1e2ca949527a0e262981173cb9206f71a9b919d6))

- BACnet/SC dials lint this node's certificate, key and CA file first: hard
  failures stop the dial before any socket, and warnings (expiry within 30 days,
  no direct issuer in the CA file) need `y` in the TUI. The SC screen gains a
  My credentials view (#968). ([9f18cc3](https://github.com/jscott3201/rusty-bacnet/commit/9f18cc3b39cd5365183fa9f332ce2e6ad1e30061))

- **CLI:** MS/TP: `--mstp PORT` and `--mstp-mac` join an RS-485 trunk as a
  master station, `mstp:N` names a station, and `bacnet mstp-ports` lists the
  ports. The TUI asks before joining and adds MS/TP profiles and a station
  screen. In the Linux release binary; elsewhere build with `serial` (#969). ([366412a](https://github.com/jscott3201/rusty-bacnet/commit/366412a8aa757aa75fa77f38e4ef8b9236303ab4))

- **Rust API:** `MstpDiagnostics::node_state` reports an MS/TP station's
  master state, next station and sole-master flag (#969). ([366412a](https://github.com/jscott3201/rusty-bacnet/commit/366412a8aa757aa75fa77f38e4ef8b9236303ab4))

- `bacnet tui --mstp-monitor PORT` listens to an MS/TP trunk without
  transmitting: stations, the token ring, Max_Master findings and error
  counters, and a wizard that proposes a free MAC and joins after the same
  confirmation as `--mstp` (#970). ([23b6048](https://github.com/jscott3201/rusty-bacnet/commit/23b60488c8f870951a1408e80d6ffea46778e9d3))

- The TUI has a Capture screen (`7`): live frames from the stack's own
  traffic or the MS/TP monitor, a decode tree with a hex view, filters and
  pause over a bounded ring with an exact dropped count, and pcap export
  (`e`, `E`); `tui --capture-device` adds a libpcap capture (#971). ([89b4902](https://github.com/jscott3201/rusty-bacnet/commit/89b4902b0b061ea99584954a5e1997a6ecdc4652))

- A Terminal UI section on the website: a guide to every `bacnet tui` screen,
  from profiles and discovery to guarded writes and the B/IP, BACnet/SC and
  MS/TP diagnostics, with a key reference and Terminal screenshots that a
  script regenerates (#975). ([7e7a1e7](https://github.com/jscott3201/rusty-bacnet/commit/7e7a1e75e34b6356f19f3798127e25b43cb7d8c4))

- Client builders can return one shared type for B/IP, B/IPv6 and BACnet/SC,
  retaining their configured options and SC reconnect policy. Existing concrete
  builds remain available; SC rejects invalid segment windows before dialing
  (#1014). ([45f29c9](https://github.com/jscott3201/rusty-bacnet/commit/45f29c91fa7c690f5d8a5023216f24b63300d463))

- **Python API:** `add_trend_log` takes keyword settings as
  `add_trend_log_multiple` does, plus its reference, `"cov"` logging and the
  two COV properties (#1480). ([a25f68d](https://github.com/jscott3201/rusty-bacnet/commit/a25f68dc99e14845174cc87708c41832cfc0553c))

- **Wire:** A Trend Log logs by COV a property of its own device: Logging_Type
  takes COV, Log_Interval switches between polled and COV logging, and it
  serves Client_COV_Increment and COV_Resubscription_Interval (#1480). ([a25f68d](https://github.com/jscott3201/rusty-bacnet/commit/a25f68dc99e14845174cc87708c41832cfc0553c))

- **Python API:** `add_global_group(members=)`, `add_schedule(weekly_schedule=,
  exception_schedule=, effective_period=)` and `add_calendar(date_list=)` take
  the forms their typed reads give, and `PropertyValue.octets` gives a value's
  octets (#1499). ([09c332c](https://github.com/jscott3201/rusty-bacnet/commit/09c332ce7fe817c0cadf44148dfb10f06eb3118c))

- **Wire:** Event Enrollment serves Event_Message_Texts, Event_Message_Texts_Config
  and the Event_Algorithm_Inhibit pair. The inhibit pauses its event algorithm
  but not fault detection, and a configured text goes out, as written, in the
  enrollment's notifications (#1507). ([46d7ed0](https://github.com/jscott3201/rusty-bacnet/commit/46d7ed011c600c622263a7c2dabd6b95a1d397c3))

- **Wire:** Color and Color Temperature outputs are driven to their default at
  the server's start; a zero default keeps the stored Present_Value
  (`with_output_persistence`). Objects run without a server now read
  In_Progress NOT_CONTROLLED, not IDLE, until `start_output` or a write (#1526). ([d38cb02](https://github.com/jscott3201/rusty-bacnet/commit/d38cb02fd4fc0a2e1d7b6b377dd866ff0da2eef2))

- **Python API:** `add_color` and `add_color_temperature` take
  `default_color` or `default_color_temperature`, and a `storage_path` that
  keeps Present_Value across restarts (#1526). ([d38cb02](https://github.com/jscott3201/rusty-bacnet/commit/d38cb02fd4fc0a2e1d7b6b377dd866ff0da2eef2))

- Trend Log, Trend Log Multiple and Event Log can keep themselves in storage
  (`with_persistence`, `FileLogPersistence`): they commit every 100 records or
  a minute and at stop, and reopen with their records, numbering and
  BUFFER_READY counts plus a LOG_INTERRUPTED record (#1541). ([6b354c5](https://github.com/jscott3201/rusty-bacnet/commit/6b354c518ebf2342a30cd4ff6161b6969fcb66d0))

- **Python API:** `add_trend_log`, `add_trend_log_multiple` and
  `add_event_log` take a `storage_path` keyword that keeps the log across
  restarts, as `add_audit_log` does (#1541). ([6b354c5](https://github.com/jscott3201/rusty-bacnet/commit/6b354c518ebf2342a30cd4ff6161b6969fcb66d0))

- **Python API:** lighting outputs take trims and colour links, `add_color`
  and `add_color_temperature` add the colour objects, `lighting_color` reports
  an output's colour, and the point builders take `tags`, profile keywords
  and Value_Source tracking (#1554). ([09c332c](https://github.com/jscott3201/rusty-bacnet/commit/09c332ce7fe817c0cadf44148dfb10f06eb3118c))

- An accepted ReinitializeDevice request writes a DEVICE_RESET,
  DEVICE_BACKUP or DEVICE_RESTORE Audit record on the server and on endpoint
  sessions, and `BACnetServer::report_device_reset_local` records a reset the
  application makes for its own reasons (#1564). ([1e59e67](https://github.com/jscott3201/rusty-bacnet/commit/1e59e67db0afe5cef754f7fc51e86178ba8b544b))

- A ReinitializeDevice handler can register its restart with
  `ReinitializeContext::after_reply`, which the server and endpoint sessions
  run once the SimpleACK has been handed to the transport, and never for a
  request answered with an Error (#1565). ([1e59e67](https://github.com/jscott3201/rusty-bacnet/commit/1e59e67db0afe5cef754f7fc51e86178ba8b544b))

- **Python API:** `BACnetServer` and the endpoints take `on_reinitialize`
  and `after_reinitialize` to carry out ReinitializeDevice, which also makes a
  BBMD port's rows writable; endpoints take `reinit_password`, and
  `report_device_reset_local()` records an application reset (#1566). ([1e59e67](https://github.com/jscott3201/rusty-bacnet/commit/1e59e67db0afe5cef754f7fc51e86178ba8b544b))

- `BbmdTables` gains `check_broadcast_distribution_table` and `activate`, with
  `BbmdChanges`, for a transport to check and apply written BBMD settings;
  both refuse by default (#1578). ([0e84c56](https://github.com/jscott3201/rusty-bacnet/commit/0e84c564dd4fc9b6ce9d63841db1005350bb0ce3))

- **Wire:** A registered BBMD's Network Port takes writes to
  BBMD_Broadcast_Distribution_Table and BBMD_Accept_FD_Registrations: checked
  against the BDT policy, pending with Changes_Pending set, and put into effect
  by ReinitializeDevice ACTIVATE_CHANGES or WARMSTART (#1578). ([0e84c56](https://github.com/jscott3201/rusty-bacnet/commit/0e84c564dd4fc9b6ce9d63841db1005350bb0ce3))

- A B/IPv6 transport registers its Network Port as B/IP's does (`NetworkPortObject::new_bip6`, `TransportPort::bip6_port`): BACnet_IPv6_Mode and the IPv6 rows, writable foreign-device rows that move a running registration, and BBMD rows for a transport that lends them (#1579). ([9cc10a2](https://github.com/jscott3201/rusty-bacnet/commit/9cc10a2146d758faae84b213350a73bea8234e0c))

- **Python API:** `BACnetServer.add_bip6_network_port` adds a B/IPv6 Network Port, and `registered_network_port` now works with `transport="ipv6"` (#1579). ([9cc10a2](https://github.com/jscott3201/rusty-bacnet/commit/9cc10a2146d758faae84b213350a73bea8234e0c))

- `bacnet-types`, `bacnet-encoding` and `bacnet-services` build without an
  allocator: Who-Is, I-Am and ReadProperty encode into caller storage and
  decode in place, and tags, scalars, timestamps and references encode whole
  or not at all into slices, `heapless`, `Vec` or `BytesMut` sinks (#1614). ([fca2389](https://github.com/jscott3201/rusty-bacnet/commit/fca238953b304bc79ffb0bec231939acd7eec465))

- Test-only: the MS/TP bus simulator models buffered host adapters, delayed
  self-echo, inter-octet gaps, driver hold after the stop bit, receiver
  contention, each master's baud and clock error, and an application
  callback that answers delivered NPDUs (#1628, #1772, #1796). ([02313b1](https://github.com/jscott3201/rusty-bacnet/commit/02313b14b1a641a865eacae371cfda53ea841026))

- A BBMD alone on its subnet, as behind a NAT router, can skip the local
  rebroadcast of forwarded and distributed broadcasts:
  `BbmdOptions::alone_on_subnet`, `LocalSubnet::alone` in `bacnet-bip-core`,
  and **Python API:** `Bbmd(alone_on_subnet=True)`. Off by default (#1668). ([0e84c56](https://github.com/jscott3201/rusty-bacnet/commit/0e84c564dd4fc9b6ce9d63841db1005350bb0ce3))

- Routers can announce Router-Busy for a port whose egress queue stays full, reject what that queue then refuses with reason 2, and announce Router-Available once it drains: off by default, turned on with `RouterOptions::congestion` or the core's `Options::congestion` (#1697). ([72ab468](https://github.com/jscott3201/rusty-bacnet/commit/72ab46864f2846d09a5f3280a3148f3c24a7485d))

- Two opt-in router hardening options: rejects that change a learned route only from its next router (`next_hop_rejects`), and suppression of a global broadcast repeated within 1 s (`duplicates`). Ignored flow control and dropped repeats are counted (#1698). ([72ab468](https://github.com/jscott3201/rusty-bacnet/commit/72ab46864f2846d09a5f3280a3148f3c24a7485d))

- A router's own application can send requests to other networks through the routing engine, with an explicit source address: `BACnetRouter::originate`, and `Router::originate` in `bacnet-router-core` (#1699). ([72ab468](https://github.com/jscott3201/rusty-bacnet/commit/72ab46864f2846d09a5f3280a3148f3c24a7485d))

- `bacnet_types::map_hash`: a cheap multiply-and-rotate hasher for maps
  that remote input can't grow, which the client's TSM and the server's
  request admission now use (#1713). ([4a098fc](https://github.com/jscott3201/rusty-bacnet/commit/4a098fccbc4da1fb4dbba05efe609dc1a108b044))

- Python SC clients and servers can set the queued NPDU quota per origin and
  read snapshots of the drop counters; the Rust SC client builder also takes
  the quota (#1718). ([2e0e595](https://github.com/jscott3201/rusty-bacnet/commit/2e0e5955a484a9a12b81f080a97922e6456aa556))

- Python SC clients accept frozen ScReconnect settings and reuse their TLS
  policy and identity after connection loss. Client close drains active
  operations and retains joined shutdown when its waiter is cancelled (#1722). ([80710a3](https://github.com/jscott3201/rusty-bacnet/commit/80710a384d828c0c478af7f51b99e646da54d1fc))

- **Python API:** the stack's log events now reach Python's `logging` under
  `rusty_bacnet.<crate>` loggers (with a `NullHandler`, so nothing prints
  until the app configures logging); levels are read at import and at each
  start, and `refresh_logging()` rereads them (#1724). ([d30ad68](https://github.com/jscott3201/rusty-bacnet/commit/d30ad682d6e2e92abd10da546457db3927fe0bb5))

- Rust SC transports and Python clients expose owned active-Hub certificate
  snapshots with exact leaf fingerprints, connection provenance and bounded
  subject/issuer/validity metadata. Observation uses the existing connection
  without changing TLS acceptance (#1735). ([2c0bc07](https://github.com/jscott3201/rusty-bacnet/commit/2c0bc079ed695b00a5544e5597d3e64efb41a34d))

- Failed outbound SC TLS handshakes expose owned, explicitly untrusted peer
  certificates through Rust connect errors and Python transport exceptions.
  Capture uses the actual attempt and preserves normal certificate verification,
  rejection details and TLS resumption (#1735). ([ada647c](https://github.com/jscott3201/rusty-bacnet/commit/ada647c8009b0e4ab532dc0129e56df2802fb99b))

- `bacnet-time` 0.13.1 adds `earliest`, which merges optional deadlines
  without letting an unset one win as `Option::min` does, and a `std`
  feature with `HostClock`, which maps a host's `std::time::Instant` onto the
  cores' timeline and back. The hosted transports and router use both (#1768). ([9a1ee25](https://github.com/jscott3201/rusty-bacnet/commit/9a1ee25c2be326718adb04da3d791adcc2e0fc4e))

- The MS/TP core counts broken internal invariants in `internal_errors`,
  which the Tokio transport totals (#1769). ([561a5a4](https://github.com/jscott3201/rusty-bacnet/commit/561a5a46aaf5dcaafaaac1c94bc7b072b0073859))

- A new `no_std` crate, `bacnet-npdu`, holds the network-layer vocabulary
  once: the borrowed NPDU view and encoder, network message types, reject
  reasons, the network priority and NPDU limits (#1770). ([62a5baf](https://github.com/jscott3201/rusty-bacnet/commit/62a5baf1dbe0fa014b1bc9948d76a86b4a9d9807))

- The allocation-free `ApduHeader` also reads and writes an Error's header
  and a whole Reject or Abort, so firmware without a heap can refuse a
  request it doesn't serve (#1771). ([4ff79e2](https://github.com/jscott3201/rusty-bacnet/commit/4ff79e25f3166efd1ec398bffff6d6b292d8d9b6))

- Host-runnable examples for the portable cores: `bacnet-mstp-core`'s
  `node` (two master nodes on a simulated line) and `bacnet-router-core`'s
  `bip_mstp_router` (a B/IP-MS/TP router and BBMD in a firmware-style main
  loop) (#1771). ([4ff79e2](https://github.com/jscott3201/rusty-bacnet/commit/4ff79e25f3166efd1ec398bffff6d6b292d8d9b6))

- Test-only: CI links a `device` firmware image, an MS/TP device with no
  allocator that answers Who-Is and ReadProperty, for Cortex-M0/M3/M4F and
  RV32IMC within flash, RAM and stack budgets, and runs its scenario
  natively; the other images' stack budgets were measured again (#1771,
  #1774). ([4ff79e2](https://github.com/jscott3201/rusty-bacnet/commit/4ff79e25f3166efd1ec398bffff6d6b292d8d9b6))

- A "Run on a microcontroller" page on the website: the crates each embedded
  product needs, the shared clock, measured flash and RAM, adapter rules and
  what still needs an allocator; and Rust API notes for `bacnet-time`,
  `bacnet-npdu` and the two codecs (#1771). ([4ff79e2](https://github.com/jscott3201/rusty-bacnet/commit/4ff79e25f3166efd1ec398bffff6d6b292d8d9b6))

- `bacnet-router-core` gains `node::Node`, a non-routing node's receive
  rules, sharing the router engine's admission checks and adding
  `Discard::NotRouted`; `NetworkLayer` runs on it, with drop totals in
  `NetworkLayer::counters()`, `malformed` and `routed_drops` included (#1795). ([dbe342f](https://github.com/jscott3201/rusty-bacnet/commit/dbe342f949c1ff7840b80fe8c10967906cd42737))

- **CLI:** the TUI command bar takes quotes and backslash escapes, and a
  routed station as the device table shows it (`:watch 2:0x05 ai:1`); it
  says when no device is at that station or when `:watch NET:N` names the
  wrong network (#1800, #1914, #1917). ([d6c84ee](https://github.com/jscott3201/rusty-bacnet/commit/d6c84ee6ed992eb4d7cd759612bbe507640fe517))

- bip-core's `Node::retarget` and `NodePort::retarget` move a running foreign
  device to another BBMD or time-to-live, restarting its registration (#1825). ([06a380c](https://github.com/jscott3201/rusty-bacnet/commit/06a380cdaf2faa524d4d4dd169c3715b2193df86))

- `BbmdTables` and `ForeignRegistration` gain `can_change`, false by default:
  a Network Port lists its pending-activation rows writable, and takes writes
  to them, only when its transport's view can apply them; override it together
  with `activate` and the check (#1825). ([06a380c](https://github.com/jscott3201/rusty-bacnet/commit/06a380cdaf2faa524d4d4dd169c3715b2193df86))

- **Wire:** A registered foreign device's Network Port takes writes to
  FD_BBMD_Address and FD_Subscription_Lifetime, pending until ReinitializeDevice
  ACTIVATE_CHANGES or WARMSTART, which moves its next registration to the new
  BBMD and time-to-live (#1825). ([06a380c](https://github.com/jscott3201/rusty-bacnet/commit/06a380cdaf2faa524d4d4dd169c3715b2193df86))

- A BDT activated through the Network Port object is saved to the BBMD's
  persisted-BDT file, so a restart keeps it; a failed save is logged and
  counted (`BipTransport::bdt_persist_failures`) and leaves the new BDT in use
  (#1826). ([06a380c](https://github.com/jscott3201/rusty-bacnet/commit/06a380cdaf2faa524d4d4dd169c3715b2193df86))

- **Python API:** An SC `BACnetClient` takes `sc_failover_hub` and
  `sc_connect_timeout_ms`, and reports its hub link through
  `connection_events()`, an async iterator whose first call starts with the
  first `connected`, and `connection_status()` (#1829, #1839, #1908). ([b9364d2](https://github.com/jscott3201/rusty-bacnet/commit/b9364d28e9ffeb3a4a3c2c423930641b89edda17))

- TUI SC profiles can set the reconnect backoff, the connect timeout or
  `reconnect = false`; new `--sc-failover-url`, `--sc-reconnect` and
  `--sc-connect-timeout` flags give flags-only runs the same (#1831). ([c9c9033](https://github.com/jscott3201/rusty-bacnet/commit/c9c9033855d05a54459e7b93e073c79356c6285c))

- **Python API:** `BACnetClient` reads and writes a BBMD's tables, deletes an
  FDT entry and registers once as a foreign device; a NAK raises
  `BacnetBvlcNakError` with its result code, apart from `BacnetTimeoutError`
  for no reply (#1841). ([b9364d2](https://github.com/jscott3201/rusty-bacnet/commit/b9364d28e9ffeb3a4a3c2c423930641b89edda17))

- **Python API:** `ScPemInspection` reports `direct_issuer` and
  `direct_issuer_index`: whether a peer-trust CA signed the identity leaf
  directly, and which one (#1846). ([b9364d2](https://github.com/jscott3201/rusty-bacnet/commit/b9364d28e9ffeb3a4a3c2c423930641b89edda17))

- **Python API:** `BACnetClient` collects Who-Has answers with
  `who_has_replies()` and routers with `discover_routers()`, and follows
  received I-Haves and network reports through `i_have_events()` and
  `network_reports()`, async iterators that never hold up the client (#1850). ([b9364d2](https://github.com/jscott3201/rusty-bacnet/commit/b9364d28e9ffeb3a4a3c2c423930641b89edda17))

- On a TUI profile session, each confirmed MS/TP trunk join is now written to
  the profile's audit log with the port, station and baud rate (#1862). ([c9c9033](https://github.com/jscott3201/rusty-bacnet/commit/c9c9033855d05a54459e7b93e073c79356c6285c))

- **Wire:** Alert Enrollment serves Event_Message_Texts,
  Event_Message_Texts_Config, Event_Algorithm_Inhibit_Ref and
  Event_Algorithm_Inhibit, the optional rows its property table lists, through
  the same shared options as Event Enrollment (#1865). ([12a6109](https://github.com/jscott3201/rusty-bacnet/commit/12a610922ac914143630259eb61343e3e18c6d82))

- **Wire:** Lighting Output and Binary Lighting Output serve Value_Source,
  Value_Source_Array and Last_Command_Time, and a Value_Source COV
  subscriber on either hears the commandable report (#1866). ([12a6109](https://github.com/jscott3201/rusty-bacnet/commit/12a610922ac914143630259eb61343e3e18c6d82))

- **CLI:** `find` takes the object name as a plain word,
  `bacnet find "Zone Temp"`, as well as with `--name`; giving both is a usage
  error (#1872). ([d6c84ee](https://github.com/jscott3201/rusty-bacnet/commit/d6c84ee6ed992eb4d7cd759612bbe507640fe517))

- **Rust API:** `bacnet_encoding::constructed::property_element` names the
  constructed element each (object type, property) value is made of, and
  `split_elements` splits a value into those elements (#1888). ([1233dc1](https://github.com/jscott3201/rusty-bacnet/commit/1233dc1eeadc00360ff935ff96cac5ae37a9ab52))

- **CLI (TUI):** the browser, watch list and write previews decode
  timestamps, schedules and references, name states, use kebab case with
  unit symbols (`72.5 °F`) and show six-digit floats; previews and the watch
  CSV keep exact values (#1888). ([1233dc1](https://github.com/jscott3201/rusty-bacnet/commit/1233dc1eeadc00360ff935ff96cac5ae37a9ab52))

- **Rust API:** `ScClientBuilder::build_with_events` and
  `build_any_with_events` build a BACnet/SC client, concrete or
  transport-erased, with a hub-connector event receiver that already holds
  the first `Connected` (#1890, #1909). ([37d6db1](https://github.com/jscott3201/rusty-bacnet/commit/37d6db1593d91792d5b44539a1c94eb2910f31f4))

- `bacnet mstp-ports` and the TUI's join dialog list USB serial adapters
  first, once each, by their `/dev/serial/by-id` name on Linux and as
  call-out (`/dev/cu.*`) devices on macOS; `mstp_serial::available_port_infos`
  reports each port's kind (#1893, #1928). ([07ca68e](https://github.com/jscott3201/rusty-bacnet/commit/07ca68e8657471fbdb3b70103a6fa15d2e588fb3))

- The TUI's status bar numbers the screens that apply to the session, `1` and
  `2` switch between the devices and a kept browser, help lists the global and
  the screen's keys and scrolls, and the command bar shows the syntax being
  typed (#1895). ([3f3ab65](https://github.com/jscott3201/rusty-bacnet/commit/3f3ab65d7797389d4011a34292d5673b5d6bc278))

- `bacnet tui` shows device and object names, reading only the rows on
  screen within `--max-rate` in batches sized to the device's Max_APDU, and
  keeps up to 4,096 per device address; `/` matches names and `s` sorts the
  device table by them (#1896, #1929, #1930, #1931). ([2df806d](https://github.com/jscott3201/rusty-bacnet/commit/2df806d3333cfe8f1a336a7aadbf7c17da533410))

- `bacnet_transport::warn_throttled!` logs a warning through a `WarnThrottle`:
  at most once per interval with the count since the last one, and at debug
  level otherwise (#1950). ([53d4601](https://github.com/jscott3201/rusty-bacnet/commit/53d4601a5a17a75c9a02f7b2203ab7fae75cc46c))

- **Breaking (Rust API):** The Device gains setters for Object_List (through
  `DeviceAuthority`), System_Status and Database_Revision, and serves the
  backup and restore properties when `DeviceConfig::backup_and_restore` is set. ([488f7ec](https://github.com/jscott3201/rusty-bacnet/commit/488f7ecf41123bf8f1c30b24a368199d904c1dbc))

### Changed

- **Breaking (Rust API):** Protocol errors, rejects and aborts carry the typed
  error class, code and reason in `Error` and the client's `TsmResponse`, and
  the analog, accumulator, pulse converter, loop and staging objects take
  `EngineeringUnits`. The wire and the Python API are unchanged (#915). ([f729a45](https://github.com/jscott3201/rusty-bacnet/commit/f729a457dc9afc433d2b857ee2d6dd1284fe0de4))

- **Breaking (Rust API):** `BbmdOptions` gains `nat` and `alone_on_subnet`,
  `DataLinkSupport` is `#[non_exhaustive]` with `BipV4NatTraversal`,
  `bip_core::bbmd::Tables` gains a private field, and
  `BbmdState::local_address` returns the socket's `SocketAddrV4` even behind
  NAT (#940, #1668). ([7b81a3f](https://github.com/jscott3201/rusty-bacnet/commit/7b81a3f167931793827f40a337c9abe7ccc605d9))

- **Breaking (Rust API):** `bacnet_transport::port::BipPort` is
  `#[non_exhaustive]` with `BipPort::new`, and gains a `multicast` field,
  the group view a Network Port serves (#941). ([305283f](https://github.com/jscott3201/rusty-bacnet/commit/305283f7b6a8aa7d896ef7243ba0ddb7c4f1c3e9))

- **Wire:** `BACnetClient::who_has` sends its Who-Has as a global broadcast,
  as `who_is` does, so `find` and `:find` reach devices behind routers (#960). ([603c082](https://github.com/jscott3201/rusty-bacnet/commit/603c082ceb6f2edb1075178503bea014a4bf329c))

- **Python API:** an SC hub host that does not resolve now reads "WebSocket
  host lookup for HOST failed" rather than a TCP dial failure, in `--sc`
  output and `BacnetTransportError`; a name with no addresses gets errno
  ENOENT rather than EINVAL (#967). ([a6dcb23](https://github.com/jscott3201/rusty-bacnet/commit/a6dcb234d11afe96feca6ce14f92bac9e6050545))

- **Rust API:** BACnet/SC connect errors carry the TLS library's reason
  (`ScConnectError::tls_failure`), and a host that does not resolve reports
  `ScWebSocketErrorKind::HostLookup` (#967). ([a6dcb23](https://github.com/jscott3201/rusty-bacnet/commit/a6dcb234d11afe96feca6ce14f92bac9e6050545))

- **Breaking (CLI):** commands that change a device need `--allow-write`,
  and DCC and reinitialize also `--yes` or a typed confirmation; a refusal
  exits with status 4 and sends nothing. `subscribe` defaults to 300
  seconds, renewed and cancelled on exit (#972). ([f0b530d](https://github.com/jscott3201/rusty-bacnet/commit/f0b530d4f7a18008d3227c032ec8d6d499f68abe))

- The published `bacnet` CLIs and Python wheels are built with whole-program
  LTO in a new `dist` profile, so they are about a third smaller (the macOS
  arm64 CLI from 18.9 to 12.4 MB); panic backtraces keep their function names
  (#973). ([d1ddddd](https://github.com/jscott3201/rusty-bacnet/commit/d1ddddd655e511ac29db0014fd22d2a363078c1e))

- **Breaking (CLI):** Plain `bacnet` on a terminal opens the TUI, now a default
  feature; elsewhere, or with `--no-tui` or `BACNET_NO_TUI`, it prints the
  usage and exits 2 (#974). ([b98aac9](https://github.com/jscott3201/rusty-bacnet/commit/b98aac93d39b1313ff5492a91f29f7335293be41))

- **CI:** A merge to `dev` that could have been a fast-forward to a PR head
  whose runs passed `CI OK` and `Native OK` skips re-running the same jobs,
  unless it changes a cache-key input (#1466). ([f9025d9](https://github.com/jscott3201/rusty-bacnet/commit/f9025d9b12b6ca2cf6974d94d240fd1f6b2d171d))

- **Breaking (Python API):** shed levels, Event_Parameters, authentication
  factors, Access_Event_Time, Last_Restore_Time, Subordinate_List and
  Event_Algorithm_Inhibit_Ref read typed instead of as `application_data`
  (#1499, #1888). ([09c332c](https://github.com/jscott3201/rusty-bacnet/commit/09c332ce7fe817c0cadf44148dfb10f06eb3118c))

- A B/IP transport sharing its port by address hands up broadcasts and
  unicast in the order the kernel received them on Linux, macOS and the BSDs,
  so a unicast that depends on a broadcast just before it is handled after it
  (#1546). ([3f2da73](https://github.com/jscott3201/rusty-bacnet/commit/3f2da73be27ca8a25e5202a2101946fd511b1e37))

- Some codec error messages read differently (#1646, #1776, #1777, #1803):
  a context is followed by a colon, nested faults name their label, encoder
  range checks begin `value out of range:`, invalid UTF-8 says how many
  octets were valid, and an unknown BACnet/SC BVLC-Result code prints in
  upper case. ([fca2389](https://github.com/jscott3201/rusty-bacnet/commit/fca238953b304bc79ffb0bec231939acd7eec465))

- **Breaking (Rust API):** Codec errors carry static labels, formatted
  only on display: `Error::Decoding` holds a `DecodeError`, encoders refuse
  with `Error::Encode` or `Error::Range`, and `Error::Segmentation` holds a
  `SegmentationError`, so firmware links no formatting (#1646, #1776,
  #1777, #1802). ([fca2389](https://github.com/jscott3201/rusty-bacnet/commit/fca238953b304bc79ffb0bec231939acd7eec465))

- **Breaking (Rust API):** `BACnetRouter::start` and the router core's
  `Router::new` refuse a port on network 0 or 0xFFFF, which they used to run
  with no direct route; number each port from 1 to 65534 (#1698). ([71f238d](https://github.com/jscott3201/rusty-bacnet/commit/71f238da8f30878b07abdbaf36116c6c7564fcbd))

- `bacnet-router-core`'s `Storage`, `Router` and `RouterIn` take a trailing const parameter `B`, defaulting to 32: the global broadcasts kept for duplicate suppression, 0 for none (#1698). ([72ab468](https://github.com/jscott3201/rusty-bacnet/commit/72ab46864f2846d09a5f3280a3148f3c24a7485d))

- A BACnet/SC node queues up to 256 received NPDUs, 32 from any one peer
  (was 64 and 4), so concurrent requests to one device no longer stall until
  the APDU timeout, and dropped NPDUs log a throttled warning (#1712). For
  the old guard, call `with_npdu_per_origin_limit(4)`. ([b786e07](https://github.com/jscott3201/rusty-bacnet/commit/b786e071e67c72bed0098f4b6086884d9b7a139d))

- **Breaking (Rust API):** `NetworkLayer::start` returns an `ApduReceiver`
  that decodes the transport's NPDUs as it is polled, with no dispatch task
  or second queue in between; network controls flow only while it is
  polled, and the transport's queue bounds overload (#1713). ([ed71a48](https://github.com/jscott3201/rusty-bacnet/commit/ed71a48addbc185cf68c3a02ce10b3bd18848ea5))

- `LoopbackTransport` drops a frame that finds the peer's queue full, as a
  real data link does, and counts it in the peer's `receive_drops()`, instead
  of making the sender wait (#1713). ([ed71a48](https://github.com/jscott3201/rusty-bacnet/commit/ed71a48addbc185cf68c3a02ce10b3bd18848ea5))

- Requests cost less (#1713, #1727, #1728, #1729): the server runs and reaps
  request handlers more cheaply and encodes each reply once, and no task sits
  between transport and application. One B/IP ReadProperty client gets about
  36% more requests a second than on 0.13.0 ([Benchmarks](Benchmarks.md)). ([ed71a48](https://github.com/jscott3201/rusty-bacnet/commit/ed71a48addbc185cf68c3a02ce10b3bd18848ea5))

- The benchmark harness measures what its scenarios name: `stress-test`
  summarises every step, connects every client before the clock starts, adds
  B/IPv6 and SC clients and COV and BBMD capacity, and renames
  `whois` to `device-scan`; Docker gains Who-Is and a working foreign
  device (#1714, #1817). ([59d2089](https://github.com/jscott3201/rusty-bacnet/commit/59d2089cfd001ae82c45acc2bef2f503b72d78da))

- **Breaking (Rust API):** Servers and endpoints share one Device identity
  (#1720). Startup resolves receive capacity before generating a Device, so a
  default MS/TP server declares 480. Runtime announcements and served identity
  fields remain coherent after database replacement. ([b146ed1](https://github.com/jscott3201/rusty-bacnet/commit/b146ed1e637e3975d891423547be2226e46713ac))

- The types, encoding, services, transport, network and endpoint crates'
  docs.rs pages open with their READMEs, each with a runnable quickstart,
  its feature profiles and its allocator or host needs, and crate guides
  cover object set-up, a client's Who-Is and a server's ReadProperty (#1723). ([8c14ff5](https://github.com/jscott3201/rusty-bacnet/commit/8c14ff56c0f731b45cc5eac0ed78b19a977cc316))

- **Breaking (Rust API):** `AnyTransport` now requires a fallback in downstream
  matches, allowing callers to handle additional transport variants enabled by
  dependency features (#1725). ([7e3450c](https://github.com/jscott3201/rusty-bacnet/commit/7e3450c9b04c2b9f70b5acbb836ca140c0ac2128))

- **Breaking (Rust API):** The B/IP port driver moves from
  `bacnet_router_core::bip` into `bacnet_bip_core::port` (`NodePort`,
  `BbmdPort`), and `Tables::serve` answers BBMD management requests, so a
  BBMD port answers them itself, Delete-FDT-Entry included (#1766). ([d930e28](https://github.com/jscott3201/rusty-bacnet/commit/d930e28ee895bb5f7f98fa9e1a2e50004ad6fd98))

- **Breaking (Rust API):** `bacnet-router-core` drains its counters like the
  link cores (`take_counters()` of `u32`s, `counters()` to look), re-exports
  `bip_core`/`mstp_core`, and adds `RouterIn` and `Options::STANDARD`;
  `BACnetRouter` keeps its `u64` totals (#1767). ([d930e28](https://github.com/jscott3201/rusty-bacnet/commit/d930e28ee895bb5f7f98fa9e1a2e50004ad6fd98))

- `bacnet-time` versions on its own from this release: it takes a new
  version only when its own API changes, so its number can differ from the
  other crates' (#1768). ([9a1ee25](https://github.com/jscott3201/rusty-bacnet/commit/9a1ee25c2be326718adb04da3d791adcc2e0fc4e))

- **Breaking (Rust API):** `bacnet-mstp-core` takes its buffers as one
  `Storage` bundle (`StandardStorage`, `ExtendedStorage`), `HeaplessQueues`
  is now `FixedQueues`, line inputs return nothing, and `CoreError` splits
  into per-call errors (#1769). ([561a5a4](https://github.com/jscott3201/rusty-bacnet/commit/561a5a46aaf5dcaafaaac1c94bc7b072b0073859))

- **Breaking (Rust API):** an MS/TP core's frame octets now come only from a
  confirmed `on_transmit_started`, so a refused start has nothing to send;
  `Action::Transmit` names the frame by header and length (#1769). ([561a5a4](https://github.com/jscott3201/rusty-bacnet/commit/561a5a46aaf5dcaafaaac1c94bc7b072b0073859))

- **Breaking (Rust API):** `bacnet-router-core`'s `MstpPort` owns its master
  core, as the B/IP `NodePort` owns its node, and refuses one without
  extended frames (#1769). ([561a5a4](https://github.com/jscott3201/rusty-bacnet/commit/561a5a46aaf5dcaafaaac1c94bc7b072b0073859))

- **Breaking (Rust API):** every crate speaks `bacnet-npdu`'s types, with
  the duplicates gone, and `bacnet-encoding`'s owned `Npdu` decodes and
  encodes through its view; `NetworkPriority` is a closed enum and the
  router's control authorizer sees a typed message type (#1770, #915). ([62a5baf](https://github.com/jscott3201/rusty-bacnet/commit/62a5baf1dbe0fa014b1bc9948d76a86b4a9d9807))

- **Wire:** The hosted BBMD answers Register-Foreign-Device, Read-BDT,
  Read-FDT and Delete-FDT-Entry through `bacnet-bip-core`'s `Tables::serve`.
  A Delete-FDT-Entry naming a registration past its time-to-live and grace
  period now gets the NAK, since that entry no longer exists (#1773). ([0e84c56](https://github.com/jscott3201/rusty-bacnet/commit/0e84c564dd4fc9b6ce9d63841db1005350bb0ce3))

- `FdtCounters::registrations_expired` now also counts the lapsed
  registrations purged before a refused no-policy registration, a Read-FDT
  or a Delete-FDT-Entry (#1773). ([0e84c56](https://github.com/jscott3201/rusty-bacnet/commit/0e84c564dd4fc9b6ce9d63841db1005350bb0ce3))

- Two refusals keep the inner fault's kind (#1776): the weekly and exception
  schedule decoders no longer report every entry fault as `InvalidEncoding`,
  and a ReadRange log record's range error converts to `OutOfRange`. ([28e6316](https://github.com/jscott3201/rusty-bacnet/commit/28e63162c202a81740d051b5908df8f827652153))

- `CharacterStringRef::decode` refuses what the owned path refuses: a DBCS
  string without its code page and malformed UCS-2 or UCS-4. Both run one
  shared check, and the owned validator now reports its faults at offsets
  in the data with the view's wording (#1778). ([28e6316](https://github.com/jscott3201/rusty-bacnet/commit/28e63162c202a81740d051b5908df8f827652153))

- **Breaking (Rust API):** a Reject-Message-To-Network's reason and network
  are read and written in one place, `bacnet_npdu::RejectMessageToNetwork`,
  which the router core, network layer and client share (#1794). ([d89ce35](https://github.com/jscott3201/rusty-bacnet/commit/d89ce350037e2bae3ef3fd07add35a9135ec3748))

- **Breaking (Rust API):** A log record's failure holds `ErrorClass` and
  `ErrorCode`, and a decoded failure wider than 16 bits is refused, as an
  Error PDU's is (#1814). ([a25f68d](https://github.com/jscott3201/rusty-bacnet/commit/a25f68dc99e14845174cc87708c41832cfc0553c))

- The non-router network layer reads a Network-Number-Is through the router
  core's `message::NetworkNumberIs` view, the one parser of that payload;
  data of any length but three octets is still refused (#1818). ([dbe342f](https://github.com/jscott3201/rusty-bacnet/commit/dbe342f949c1ff7840b80fe8c10967906cd42737))

- **CLI:** `register` and `unregister` print "… accepted" on success, without
  the result code, in JSON mode too; a NAK fails the command with exit 1
  (#1822). ([0af6ec6](https://github.com/jscott3201/rusty-bacnet/commit/0af6ec681d2d6fc5de8b34b4a644af08559be116))

- **Breaking (Rust API):** The B/IP BBMD helpers on `BipTransport` and
  `BACnetClient` fail with a typed `BvlcExchangeError` that names a NAK, no
  reply and a local failure apart, and a refused registration, FDT delete
  or BDT write is now an error rather than an `Ok` code (#1822). ([0af6ec6](https://github.com/jscott3201/rusty-bacnet/commit/0af6ec681d2d6fc5de8b34b4a644af08559be116))

- **Breaking (Rust API):** `BipPortMode::Foreign` lends a live
  `ForeignRegistration` view instead of a fixed BBMD and lifetime, and
  `ConfigError` gains `NotForeign` (#1825). ([06a380c](https://github.com/jscott3201/rusty-bacnet/commit/06a380cdaf2faa524d4d4dd169c3715b2193df86))

- **Python API:** With `on_reinitialize` set, a Python foreign device's
  FD_BBMD_Address and FD_Subscription_Lifetime accept writes, applied by
  ACTIVATE_CHANGES or WARMSTART, where they answered WRITE_ACCESS_DENIED
  (#1825). ([06a380c](https://github.com/jscott3201/rusty-bacnet/commit/06a380cdaf2faa524d4d4dd169c3715b2193df86))

- **Breaking (Rust API):** A BACnet/SC dial that runs out of time fails with
  `ScConnectError::DialTimeout`, naming the stalled step, inside
  `Error::Transport` rather than `Error::Timeout`, and a refused WebSocket
  upgrade keeps its HTTP status (#1839). ([2135122](https://github.com/jscott3201/rusty-bacnet/commit/21351229af03c18476ec4cc7435043e5bb3b0709))

- **Python API:** `CovNotificationIterator` counts notifications lost to lag
  in a new `missed` instead of printing to stderr, and ends with "COV
  notifications ended: the client stopped" instead of "channel closed"
  (#1858). ([2135122](https://github.com/jscott3201/rusty-bacnet/commit/21351229af03c18476ec4cc7435043e5bb3b0709))

- **Python API:** event iterators complete concurrent reads one at a time.
  A read held up behind an item whose event loop stopped raises one
  `RuntimeWarning` after 5 seconds, and `missed` also counts items dropped on
  their way to a read, as when that loop is closed (#1858). ([2135122](https://github.com/jscott3201/rusty-bacnet/commit/21351229af03c18476ec4cc7435043e5bb3b0709))

- **Breaking (Rust API):** Lighting Output and Binary Lighting Output take
  Present_Value and Lighting_Command writes only through `write_property_from`,
  which names the writer their Value_Source records (#1866). ([12a6109](https://github.com/jscott3201/rusty-bacnet/commit/12a610922ac914143630259eb61343e3e18c6d82))

- **Breaking (wire):** Event Enrollment's Event_Type follows Event_Parameters;
  the type given to `EventEnrollmentObject::new` (and Python's
  `add_event_enrollment`) now applies only to legacy octet-string parameters
  (#1868). ([12a6109](https://github.com/jscott3201/rusty-bacnet/commit/12a610922ac914143630259eb61343e3e18c6d82))

- Every crate without unsafe code forbids it, bacnet-encoding's tests too;
  each remaining unsafe block needs a safety comment, and
  `bacnet-transport`'s OS calls sit in one private `sys` module behind safe
  wrappers. The Windows UDP control-message parser can no longer wrap
  (#1880, #1881, #1923). ([98fe664](https://github.com/jscott3201/rusty-bacnet/commit/98fe66455bd83ba2e7f3fc0863aea9786a0d142c))

- B/IP and B/IPv6 packet info, receive stamps and the B/IPv6 send go through
  nix's safe socket API on Linux, macOS and the BSDs; other Unix targets keep
  libc. nix trusts the kernel's message lengths (#1882). ([1e7f97a](https://github.com/jscott3201/rusty-bacnet/commit/1e7f97a27a7b0fc36026141eaa66888d12c8afc5))

- The Linux Ethernet transport's AF_PACKET socket goes through socket2 and
  nix with no unsafe code, is close-on-exec, and drops frames queued before
  its bind. A missing interface, or one without a 6-octet MAC (tun,
  WireGuard), fails start with a clear error (#1883). ([88ff4f2](https://github.com/jscott3201/rusty-bacnet/commit/88ff4f2c61ede647878c792be2252a319bdd5f32))

- The TUI's device table shows a routed device as its station in target
  syntax (`2:0x05`), with the router in a Via column when it fits, and sizes
  its columns to their content; the Who-Has panel names the object and sits
  beside the table from 160 columns (#1892, #1915). ([bada8d3](https://github.com/jscott3201/rusty-bacnet/commit/bada8d30a8a4d2273c0c481c961e42e96bb80300))

- The TUI's footer and status bar fit 80 columns by priority and always keep
  `? help` and `q quit`; from 160 columns a long notice shows in full. Help
  reads each screen's key table, so it always matches what the keys do
  (#1894, #1926, #1927). ([3f3ab65](https://github.com/jscott3201/rusty-bacnet/commit/3f3ab65d7797389d4011a34292d5673b5d6bc278))

- **Breaking (Rust API):** MS/TP sorts timer lateness into a fixed histogram
  with its maximum, and `deadline_misses` becomes `late_deadlines`, counted
  from the new `MstpCoreConfig::late_deadline` (1 ms by default, 5 ms in the
  Tokio transport). The TUI shows both (#1897). ([07ca68e](https://github.com/jscott3201/rusty-bacnet/commit/07ca68e8657471fbdb3b70103a6fa15d2e588fb3))

- **Breaking (CLI):** `discover` and `subscribe` print a routed device's
  station in the target syntax, `2:0x05`, so it can be pasted back as a
  target; the JSON keys are now `station` and `routed_source`, and the
  `Remote MAC` table column is now `Station` (#1916). ([d6c84ee](https://github.com/jscott3201/rusty-bacnet/commit/d6c84ee6ed992eb4d7cd759612bbe507640fe517))

- Warnings a peer can set off once per packet or connection (dropped inbound
  NPDUs, undecodable or refused requests and segments, bad SC direct and hub
  connections, a full Ethernet NPDU channel) warn at most once per 10
  seconds with a count; the rest log at debug (#1724, #1950). ([53d4601](https://github.com/jscott3201/rusty-bacnet/commit/53d4601a5a17a75c9a02f7b2203ab7fae75cc46c))

### Removed

- **Breaking (CLI):** `bacnet shell`, its rustyline editor and the
  `devices` command, whose device table only the shell filled, are removed.
  The shell's `writem` is a one-shot command (#974). ([b98aac9](https://github.com/jscott3201/rusty-bacnet/commit/b98aac93d39b1313ff5492a91f29f7335293be41))

### Fixed

- `bacnet capture` filters on the `-p` port rather than always 47808 (#971). ([390f18f](https://github.com/jscott3201/rusty-bacnet/commit/390f18fc5f251f2b7d617848ffe3695808cc406a))

- **Wire:** A Value_Source COV subscription on a Color or Color Temperature
  object that tracks its source now reports Present_Value changes too, and
  each notification carries Present_Value with Value_Source (#1582). ([46d7ed0](https://github.com/jscott3201/rusty-bacnet/commit/46d7ed011c600c622263a7c2dabd6b95a1d397c3))

- `BACnetRouter` follows a BACnet/SC port's NPDU limit through failover and
  reconnect, published by the new `TransportPort::max_npdu_changes()`, and
  counts a send the transport later refuses as too long in
  `egress_too_long` (#1696). ([71f238d](https://github.com/jscott3201/rusty-bacnet/commit/71f238da8f30878b07abdbaf36116c6c7564fcbd))

- Routers send queued traffic in network-priority order, keeping arrival order within each priority while retaining each port's existing queue bound (#1697). ([875aad9](https://github.com/jscott3201/rusty-bacnet/commit/875aad955fd9315787cec2a4d27ecb8a9e9f914f))

- At the 256-route cap, an Initialize-Routing-Table-Ack refreshes the
  networks the router's table holds, as an I-Am-Router-To-Network does; a
  network it doesn't hold is still refused and counted (#1698). ([71f238d](https://github.com/jscott3201/rusty-bacnet/commit/71f238da8f30878b07abdbaf36116c6c7564fcbd))

- Router-local replies now identify the addressed endpoint while returning through the captured ingress port and peer. Segmented responses, cached APDU replay, MS/TP handoff and direct BACnet/SC replies preserve that context and its owner lifetimes (#1699). ([b24829e](https://github.com/jscott3201/rusty-bacnet/commit/b24829eeea1c014465279febb9a90d71f3286cab))

- Routers return a length rejection to an eligible sender when BACnet/SC
  reports a definite length refusal for a queued transmission, including
  frame attributes and direct-peer limits. Rejected replies never trigger
  another reply (#1716). ([a47b0ae](https://github.com/jscott3201/rusty-bacnet/commit/a47b0aed2157e639d0083348e74ed427b8282f5b))

- **Breaking (Rust API):** portable router ports now supply their group-address
  rules, so B/IP and MS/TP group forwarding works with the default host.
  Custom links keep their own classification rules (#1721). ([5ce7592](https://github.com/jscott3201/rusty-bacnet/commit/5ce759270441155b6e784e2626419eb3503365bf))

- The Rust examples in `examples/rust` compile and run again, as Cargo
  examples that CI builds, and the Rust and Python API guides' database-lock
  and engineering-units snippets are corrected (#1723). ([a74e40a](https://github.com/jscott3201/rusty-bacnet/commit/a74e40a91c353d8620f85be92323196ff5c94622))

- **Wire:** the non-router `NetworkLayer` drops a network message whose DNET
  names one network instead of handing it to its control receiver, as it
  already did for APDUs (Clause 6.5.2.2, #1795). ([dbe342f](https://github.com/jscott3201/rusty-bacnet/commit/dbe342f949c1ff7840b80fe8c10967906cd42737))

- A B/IP foreign device whose broadcast address is its own address, as in
  loopback tests, now takes the Forwarded-NPDUs its BBMD sends it instead of
  dropping them as untrusted broadcasts (#1851). ([a9a0cb3](https://github.com/jscott3201/rusty-bacnet/commit/a9a0cb3038be6ac04e91a1be1861512d986ff501))

- **Python API:** SC event, COV, I-Have and network-report iterators no longer
  lose an item when a read is cancelled mid-delivery, as a timed-out
  `wait_for` does: it comes back on the next read, ahead of later items and
  of the end of the iteration (#1858). ([2135122](https://github.com/jscott3201/rusty-bacnet/commit/21351229af03c18476ec4cc7435043e5bb3b0709))

- **Wire:** An Event Enrollment whose Event_Parameters were never set serves
  the `none` alternative, which Python reads as `{"kind": "none"}`. Any
  enrollment with a monitored reference lists and acknowledges its faults,
  and `none` returns an offnormal one to NORMAL (#1868). ([12a6109](https://github.com/jscott3201/rusty-bacnet/commit/12a610922ac914143630259eb61343e3e18c6d82))

- The B/IP local-address lookup and the B/IPv6 interface lookup share one
  `getifaddrs` walk, which reads illumos's 64-bit interface flags, so
  `bacnet-transport` builds for illumos (#1884). ([9f8f41d](https://github.com/jscott3201/rusty-bacnet/commit/9f8f41dc87c6b50a72faf7e81f9a40d8f4ed1fc7))

- The Ethernet transport counts and logs XID and TEST replies that fail to
  go out, exposed as `EthernetTransport::reply_send_failures`, and a send
  that puts only part of a frame on the wire is now an error (#1918). ([5c07f8e](https://github.com/jscott3201/rusty-bacnet/commit/5c07f8ea376b99ae4c8fbf38de5b7b55fc025bc1))

## [0.13.0] - 2026-10-13

### Release highlights

This pre-1.0 release puts `no_std` first. It breaks Rust, Python and CLI
APIs and changes some on-the-wire behaviour, most visibly MS/TP timing,
BACnet/IPv6 addressing and what a router sends. Before moving a v0.12.0
integration, read the
[upgrade guide](https://jscott3201.github.io/rusty-bacnet/project/upgrading/),
which groups what changes by area; the migration notes below give the exact
replacements. Conformance remains partial, and this release is not a
full-conformance or BTL certification claim.

- Six crates publish for the first time, all `no_std` with no allocator:
  `bacnet-time`, `bacnet-mstp-codec`, `bacnet-bip-codec`,
  `bacnet-mstp-core`, `bacnet-bip-core` and `bacnet-router-core`; the three
  cores run on time the caller supplies. The Tokio MS/TP and B/IP transports
  and `BACnetRouter` now run on them, and CI links bare-metal images built
  on them for Cortex-M and RISC-V within flash and RAM budgets.
  `bacnet-types`, `bacnet-encoding` and `bacnet-services` build as `no_std`
  with an allocator through a new `alloc` feature.
- Before that first publish, an API pass gave the six crates common rules:
  `#[non_exhaustive]` errors, counters and snapshots, one naming scheme, wire
  codes as newtypes with named constants, `Debug` on every public type, and
  a README and docs.rs page for each.
- `BACnetRouter` runs on the router core and follows Clause 6 more closely:
  each port sends Network-Number-Is at startup, an NPDU too long for the port
  it would leave by draws reject reason 4, an NPDU for another router or a
  global broadcast that arrives with a hop count of 1 isn't passed on, an
  APDU for the router's own MAC on any of its networks is delivered locally,
  and a reject for a reason other than 1 or 2 no longer removes a learned
  route.
- MS/TP runs on the master core. Extended frames carry NPDUs of up to 1497
  octets, turned on for every MS/TP port a router routes, and host timing
  suits USB adapters: the longest usage and reply waits Clause 9 allows by
  default, a transmit pad for ports that can't drain, and echo handling.
- B/IP runs on the node engine. One `BipMode` picks normal, foreign-device
  or BBMD mode on every Rust builder, Python's B/IP owners take `bbmd=` and
  `foreign_device=`, and the CLI can run as a foreign device; a foreign
  device manages its own registration, a BBMD's tables and forwarding live
  in the core with its two-hop rebroadcast rule corrected, and a registered
  Network Port reports the mode.
- BACnet/IPv6 names a peer by its 3-octet VMAC instead of its address, in
  Rust, Python and the CLI, so stored addresses need rewriting and a router
  must be upgraded together with the nodes it serves.
- The terminal UI (`bacnet tui`) stays behind the opt-in `tui` feature until
  0.14.0.

### Migration notes

- **B/IP modes (Rust API, CLI, #938):** on `BipEndpointBuilder`,
  `register_as_foreign_device(config)` becomes
  `.mode(BipMode::Foreign(config))`, and `enable_bbmd` with the BBMD setters
  becomes `.mode(BipMode::Bbmd(BbmdOptions { .. }))`; the client and server
  builders take the same `mode`. A `ForeignDeviceConfig` literal adds
  `renewal_interval: None`. The CLI's `register` and `discover --bbmd` take
  the global `--ttl`. ([8042aef](https://github.com/jscott3201/rusty-bacnet/commit/8042aef046537d61cc4f46136b0d1d5747632cec))

- **B/IP registration (Rust API, #939):** a custom `TransportPort` that
  overrode `normal_bip_endpoint` overrides `bip_port` instead, returning a
  `BipPort` with the endpoint and a `BipPortMode`; a wrapper delegates it.
  Lock `bbmd_state()` with `.lock()` rather than `.lock().await`, never
  across an await; it returns a `LockResult`, so `unwrap()` it or take
  `into_inner` on poison. Drop `.await` from `fdt_counters()`.
  `ObjectDatabase::publish_bip_port_internal` takes the mode as a fifth
  argument. ([303ef1d](https://github.com/jscott3201/rusty-bacnet/commit/303ef1db1bd3b612594bde3f0a1213ddbc76741d))

- **Access Point (Rust API, #1132):** replace
  `set_access_event(event, tag, time, credential)` with
  `set_access_event(AccessEventReport { time: Some(time), credential,
  ..AccessEventReport::new(event, tag) })`; the report's
  `authentication_factor` sets Access_Event_Authentication_Factor. A wrapper
  that forwards `BACnetObject` methods forwards `report_access_input_internal`
  too. ([56c6b0d](https://github.com/jscott3201/rusty-bacnet/commit/56c6b0de6f1687ce5e9e14c28c56837723984a3c))

- **ReinitializeDevice (Rust API, #1138):** exhaustive `ServerConfig` literals
  need `on_reinitialize: None`. Callers of `handle_reinitialize_device` get the
  decoded `ReinitializedState` back in place of `()`. ([1eb630f](https://github.com/jscott3201/rusty-bacnet/commit/1eb630fe74cbc21c1b2cad11e9366a2350cd812d))

- **Access Point (Rust API, #1325):**
  `set_number_of_authentication_policies` no longer refuses a count below
  Active_Authentication_Policy: it drops the active policy to 0, and the
  point reports CONFIGURATION_ERROR until a client writes a usable policy.
  Code that relied on the refusal should compare the count with the active
  policy first. ([56c6b0d](https://github.com/jscott3201/rusty-bacnet/commit/56c6b0de6f1687ce5e9e14c28c56837723984a3c))

- **Channel values (Rust API, #1474):** give `MemberDatatype::of` the
  member's object type first, and match its new `ColorCommand` and `XyColor`.
  Replace `is_lighting_command_channel_value(octets)` with
  `constructed_channel_value(octets) == Some(ConstructedChannelValue::LightingCommand)`. ([f2f3ac9](https://github.com/jscott3201/rusty-bacnet/commit/f2f3ac93137b712ecfc032ef06f50037db5f6b81))

- **Color and Color Temperature rows (wire, #1474):** Status_Flags,
  Event_State, Reliability and Out_Of_Service now answer UNKNOWN_PROPERTY, so
  a client that read or wrote them should stop, and a whole-object COV report
  carries Present_Value alone. Default_Fade_Time starts at 100 ms and refuses
  a value outside 100 to 86,400,000 ms. ([f2f3ac9](https://github.com/jscott3201/rusty-bacnet/commit/f2f3ac93137b712ecfc032ef06f50037db5f6b81))

- **Color objects (Rust API, #1474):** call
  `ColorObject::set_present_value(BACnetXyColor::new(x, y))`, and handle the
  `Result` it and `ColorTemperatureObject`'s `set_present_value` and
  `set_min_max` return: a value outside the object's range is refused. ([f2f3ac9](https://github.com/jscott3201/rusty-bacnet/commit/f2f3ac93137b712ecfc032ef06f50037db5f6b81))

- **Endpoint ingress (Rust API, #1504):** `PolicyReason` has a new
  `GroupSource` variant; an exhaustive `match` on it needs an arm for it. ([248c82f](https://github.com/jscott3201/rusty-bacnet/commit/248c82fde8decd15a47fb5e90dd5bc14627a125c))

- **Life Safety rearm (Rust API, #1520):** await `set_life_safety_operation_expected_local` inside a
  Tokio runtime, like the other local writes (#1367). Polled by another executor, it now fails with
  `Error::Encoding` before anything changes. ([9872f34](https://github.com/jscott3201/rusty-bacnet/commit/9872f3408e534639604d0452de86b9f764acd91f))

- **Endpoint ReadRange (Rust API, #1531):** `EndpointReadRequest::Range`
  takes a `ReadRangeValidation`, and `EndpointReadAck::Range` and
  `into_range` carry a `ReadRangeReply`. ([5eb9e32](https://github.com/jscott3201/rusty-bacnet/commit/5eb9e32cc9f5c09b7de733708310a5a47a245292))

- **ReadRange (Rust API, #1531):** a ReadRange answer that breaks a rule fails
  with `Error::ReadRangeViolation(rule)`, not `Error::Decoding`; match it where
  you match `Error` exhaustively. Strict now also refuses pages it accepted,
  such as bacnet-stack 1.6.1's backward By-Position and By-Time pages (FIRST_ITEM
  with MORE_ITEMS); read such devices with `ReadRangeValidation::Lenient`. ([5eb9e32](https://github.com/jscott3201/rusty-bacnet/commit/5eb9e32cc9f5c09b7de733708310a5a47a245292))

- **ClientConfig and Error (Rust API, #1535, #1530):** a `ClientConfig`
  literal needs `min_request_interval_ms` (or `..ClientConfig::default()`),
  and an exhaustive match on `Error` needs an arm for `LogNotAdvancing`. ([5eb9e32](https://github.com/jscott3201/rusty-bacnet/commit/5eb9e32cc9f5c09b7de733708310a5a47a245292))

- **Log buffers (Rust API, #1536):** a custom `LogBufferRecords` implements
  `record_identity(index)`, the identity `log_record_identities_internal`
  lists at that index, and overrides `record_position` and `timestamp_order`
  when it can answer them without walking its records. A custom
  `AuditLogStorage` keeps its sequence numbers consecutive from the oldest
  record. ([f8ad451](https://github.com/jscott3201/rusty-bacnet/commit/f8ad4517a8e16be58536802b6fe3b192e7950800))

- **Share port by address (Rust API, #1538):** exhaustive `ServerConfig` and
  `ClientConfig` literals need `share_port_by_address: false`. ([248c82f](https://github.com/jscott3201/rusty-bacnet/commit/248c82fde8decd15a47fb5e90dd5bc14627a125c))

- **SessionConfig (Rust API, #1542):** a `SessionConfig` literal needs
  `min_request_interval_ms` (or `..SessionConfig::default()`). ([4cbe830](https://github.com/jscott3201/rusty-bacnet/commit/4cbe8305cf16e1ca0fbab21ea61e5276df5aef21))

- **Segmentation (Rust/Python API, #1593):** Add `DeviceConfig::apdu_segment_timeout` to full literals and match it and segmentation mode to `ServerConfig`. Narrow endpoints require `NONE`. Python full servers add `segmentation_supported` and `apdu_segment_timeout_ms`; defaults remain unsegmented. See [server timing](docs/server-segmentation.md). ([a321f74](https://github.com/jscott3201/rusty-bacnet/commit/a321f746cc5a5979a1779655d7e54e88b35dcb48))

- **BVLL (Rust API, #1604):** import `BvlcFunction` and `BvlcResultCode`
  from `bacnet_transport::bvll` or `bacnet_bip_codec`; `SECURE_BVLL` is gone.
  `encode_bvll` takes a `&Bvll` (`encode_bvll_forwarded` is
  `Bvll::ForwardedNpdu`). `BVLC_TYPE_BACNET_IP`, `BVLL_HEADER_LENGTH`,
  `FORWARDED_ADDR_LENGTH` and `bbmd::BDT_ENTRY_SIZE`/`FDT_ENTRY_SIZE` become
  `BVLC_TYPE_BIP`, `HEADER_LENGTH`, `BIP_ADDRESS_LENGTH` and
  `BDT_ENTRY_LENGTH`/`FDT_ENTRY_LENGTH` in `bvll`. ([bdac34b](https://github.com/jscott3201/rusty-bacnet/commit/bdac34b5d468c8a6e4fc9b287be5c4e2cc34bf1d))

- **BvllMessage (Rust API, #1604):** `payload` is now everything after the
  header, so a Forwarded-NPDU's starts with the 6-octet origin: code that
  read the NPDU from `.payload` still compiles but gets 6 extra octets; use
  `npdu()`. `originating_ip`/`originating_port` become `origin()`.
  `decode_bvll` refuses a datagram whose Length field isn't its length. ([bdac34b](https://github.com/jscott3201/rusty-bacnet/commit/bdac34b5d468c8a6e4fc9b287be5c4e2cc34bf1d))

- **no_std crates (Rust API, #1604):** a dependency on `bacnet-types`,
  `bacnet-encoding` or `bacnet-services` with `default-features = false` must
  now turn on `alloc` (no_std) or `std`; with neither, the crate refuses to
  build. `serde` on `bacnet-types` turns on `alloc`. `bacnet_types::bip_port`
  and `Error::Transport` need `std`, and a `match` on
  `bacnet_types::error::Error` needs a wildcard arm. ([5bee59d](https://github.com/jscott3201/rusty-bacnet/commit/5bee59dd215f623d5990deb343e528d9218ce6a9))

- **MS/TP diagnostics (Rust API, #1608):** for the removed snapshot fields
  read `mac.npdus_delivered` and `mac.frames_received` (`der_rx`, `dner_rx`,
  `reply_postponed_rx`), `mac.parser_errors` (`invalid_frame_discards`) and
  `mac.frame_aborts` (`stale_partial_resets`). `wait_for_reply_timeouts` no
  longer counts waits an invalid frame ended, and `serial_write_errors` also
  counts drain errors; either aborts the frame. ([3d76be6](https://github.com/jscott3201/rusty-bacnet/commit/3d76be6c22a41d6fee4c8328f1f5b7d34457139f))

- **MS/TP transport (Rust API, #1608, #1611, #1654, #1655):** a full
  `MstpConfig` literal adds `extended_frames`, `usage_timeout`,
  `reply_timeout` and `transmit_latency_pad`, or ends with
  `..MstpConfig::default()`. `start()` and the new `validate()` refuse
  `max_info_frames` 0, baud rates below 2667, timeouts outside 20-35 ms
  (usage) or 255-300 ms (reply), and a pad over 15 ms. 0.12 waited 20 ms
  after a token, 10 after a poll, 255 for a reply. Declare an echoing
  adapter: `with_echo(Echo::full())`. ([3d76be6](https://github.com/jscott3201/rusty-bacnet/commit/3d76be6c22a41d6fee4c8328f1f5b7d34457139f))

- **MS/TP routing (Rust API, #1611):** a `TransportPort` wrapper forwards
  the new `prepare_for_routing`, which `BACnetRouter` calls to turn on
  extended frames on each MS/TP port it routes, so a router's MS/TP ports
  now declare an APDU limit of 1476. ([30da0ea](https://github.com/jscott3201/rusty-bacnet/commit/30da0ea31da2ee73bc022bc425659a00aaa6610a))

- **B/IPv6 BVLL (Rust API, #1621):** import `Bvlc6Function` and
  `Bvlc6ResultCode` from `bacnet_transport::bip6` or `bacnet_bip_codec::ipv6`;
  the transport's enum variants become constants (`ForwardedNpdu` is
  `FORWARDED_NPDU`) and `from_byte`/`to_byte` become `from_raw`/`to_raw`.
  `Bip6Vmac` is a newtype: `Bip6Vmac::new([..])` and `octets()`. ([814d328](https://github.com/jscott3201/rusty-bacnet/commit/814d328fd605846042db6198c90b9cf6e082a7b8))

- **B/IPv6 frames (Rust API, #1621):** `Bvlc6Frame`, `decode_bvlc6`,
  `encode_bvlc6` and the per-message `encode_*` helpers become `Bvll6` values
  with `decode_bvll6`/`encode_bvll6`; a Forwarded-NPDU's address and NPDU
  come from `origin()`/`npdu()`, not `decode_forwarded_npdu_payload`.
  `BVLC6_TYPE` is `BVLC_TYPE_BIP6`, and the two header-length constants are
  gone. ([814d328](https://github.com/jscott3201/rusty-bacnet/commit/814d328fd605846042db6198c90b9cf6e082a7b8))

- **B/IP foreign devices (Rust API, #1622):** In foreign-device mode,
  `register_foreign_device_bvlc`, `delete_fdt_entry` and `write_bdt` to the
  transport's own BBMD fail, since the transport manages that registration.
  Send them from a transport in normal mode, as the CLI does. A foreign
  device's BBMD must be a unicast address with a nonzero port, other than the
  transport's own. ([8a5bd45](https://github.com/jscott3201/rusty-bacnet/commit/8a5bd4584deba17a50ee5efde0d6e1530dd6effa))

- **B/IP modes (Rust API, #1622):** A `BipTransport` can't call both
  `enable_bbmd` and `register_as_foreign_device`: `start()` fails. Run the
  BBMD and the foreign device on separate transports (another port or
  interface), or drop the one you don't need. ([8a5bd45](https://github.com/jscott3201/rusty-bacnet/commit/8a5bd4584deba17a50ee5efde0d6e1530dd6effa))

- **BbmdState (Rust API, #1623, #1669):** `bdt()` and `fdt()` return
  `Vec`s. Replace `encode_bdt(&mut buf)` with
  `bbmd::encode_bdt_entries(&state.bdt(), &mut buf)`, and `encode_fdt` by
  appending each `fdt_wire_entries()` row's `to_octets()`. In place of
  `forwarding_targets`, `fdt_forwarding_targets`, their `_at` forms and
  `is_registered_foreign_device`, build `bacnet_bip_core::bbmd` tables from
  the rows and ask those. `forwarded_npdu_needs_local_broadcast` goes by
  this BBMD's own BDT row. ([7ac93a6](https://github.com/jscott3201/rusty-bacnet/commit/7ac93a65a14b8f45e59bfac01652936f6b7129f1))

- **B/IPv6 MAC (Rust API, wire, #1637):** Pass a peer's 3-octet VMAC wherever
  an 18-octet B/IPv6 MAC went: sends, client requests, recipient lists,
  bindings and stored COV subscriptions. Find a VMAC from an address with
  `Bip6Transport::resolve_virtual_address`, and read this node's address with
  `local_address()`. Upgrade a router together with the B/IPv6 nodes it serves. ([b412923](https://github.com/jscott3201/rusty-bacnet/commit/b41292375d9432f7ab05296a3abb7cea2cb0b439))

- **MS/TP serial ports (Rust API, #1656):** a custom `SerialPort::read` must
  wait until at least one octet has arrived and return `Ok(0)` only at end of
  file, never to mean "nothing yet" (on a timeout, say). The transport now
  takes three `Ok(0)` reads in a row as the port gone and stops, as it does
  at a read error. ([c195838](https://github.com/jscott3201/rusty-bacnet/commit/c195838818232ab70aa312c0c2a6ef34194445fb))

- **Router egress limits (wire, #1665):** `BACnetRouter` now refuses, with
  reject reason 4, an NPDU longer than its egress port's
  `TransportPort::max_npdu()`, read when the port starts; the default is
  1,497 octets. A custom transport that carries more, or less, must override
  it, and a wrapper around an MS/TP or BACnet/SC transport must delegate it.
  A BACnet/SC port keeps the limit read at start through a failover (#1696). ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

- **B/IPv6 VMACs from device instances (Python API, CLI, #1671):** An ipv6
  `BACnetServer`'s VMAC is its device instance, so `start()` fails when
  another node on its link and port uses that instance. A client without
  `ipv6_device_instance` (Python) or `--device-instance` (CLI) picks a random
  VMAC, which needs a multicast-capable link at start: give it an instance on
  Linux loopback or any link without multicast. ([f13f8ca](https://github.com/jscott3201/rusty-bacnet/commit/f13f8ca797dd45ec834a8fa40ae7aa0183198ccf))

- **B/IPv6 addresses (Python API, CLI, #1671):** Replace `'[ip]:port'` address
  strings with `bip6:<device instance>`, `bip6:0x<6 hex digits>` or the result
  of `await client.resolve_vmac('[ip]:port')`. An ipv6 server's
  `local_address()` now returns `bip6:0x…`. `DiscoveredDevice.mac_address`
  and COV `source_mac`/`source_address` are 3 octets on B/IPv6. Rewrite stored
  18-octet B/IPv6 recipients as the peer's VMAC, and replace
  `encode_bip6_mac`/`decode_bip6_mac` with `Bip6Address`. ([f13f8ca](https://github.com/jscott3201/rusty-bacnet/commit/f13f8ca797dd45ec834a8fa40ae7aa0183198ccf))

- **Group addresses (Rust API, #1677):** B/IP `send_unicast` to a group
  address fails: broadcast instead. `NetworkLayer::send_apdu` does so for an
  Unconfirmed-Request when the transport gives `group_destinations()`, which
  a custom transport implements. The router drops a network message for a
  group DADR. ([2706c76](https://github.com/jscott3201/rusty-bacnet/commit/2706c76a3dc61afe27080ab4eb5cced7148d8084))

- **Router table (Rust API, #1679):** drop the `.lock().await` after
  `router.table()`, and don't hold the guard across an await or call
  `table()` again while it lives. `RouteEntry`, `ReachabilityStatus`,
  `ConvergenceMode` and `RoutingClaimSnapshot` are `Route`, `Reachability`,
  `Convergence` and `ClaimCounters` (`claim_counters()`). Calls that take a
  time take `router.now()`. `add_learned` and `add_direct` return `bool`,
  refusing a new network once the table holds 256 routes (`ROUTE_CAP`). ([9e6c4d4](https://github.com/jscott3201/rusty-bacnet/commit/9e6c4d415970921e671363a3c36129c8dae1afdf))

- **Router startup (wire, #1679):** Each `BACnetRouter` port now sends one
  more message at startup, a Network-Number-Is, ahead of its
  I-Am-Router-To-Network. A test or tool that reads a port's first message
  as the I-Am-Router should skip it, and devices on the port learn its
  network number from it. ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

- **BACnet/SC connection (Rust API, #1679):** Rename
  `ScConnection::hub_max_apdu_length` to `hub_max_npdu_length`; its value is
  unchanged. ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

- **MS/TP frames (Rust API, #1608, #1684):** `bacnet_transport::mstp_frame`
  is gone: use `bacnet_transport::mstp::codec`, the `bacnet-mstp-codec`
  crate. `FrameType`'s variants are constants (`Token` is `TOKEN`,
  `Unknown(raw)` is `from_raw(raw)`), so a `match` needs a `_` arm.
  `MstpFrame` and `encode_frame` become `Frame::new(..).encode_into`,
  `decode_frame_stream` a `StreamDecoder`, and the CRC functions move to
  `codec::crc`, without the `*_accumulate_all` functions and `*_RESIDUAL`
  constants. ([dc50aed](https://github.com/jscott3201/rusty-bacnet/commit/dc50aedc2a673eb835c0295d2adbfa9f564e0675))

- **Router routes (Rust API, #1684):** read a `Route` through `port()`,
  `is_direct()`, `next_hop()` and its other getters; `lookup` returns a
  copy, ports are `PortId`s and MACs `Mac`s. `lookup_mut` is gone: change a
  route with `add_learned`, `add_direct`, `mark_busy`, `mark_available`,
  `mark_unreachable` and `touch`. The `_at` and flap-detection helpers,
  `purge_stale`, `expire_pending_at` and the listings changed too: see
  [moving a router table](docs/rust-api.md#moving-a-router-table-from-012). ([6fa08e9](https://github.com/jscott3201/rusty-bacnet/commit/6fa08e926ceb3b3a5802df090a41efce1d0d7e0a))

### Added

- **Rust API:** `BipTransport::bvlc_client_snapshot()` reports the
  transport's own BVLC requests and its foreign registration: the lease
  its BBMD's successes prove, the next attempt, lapses, held broadcasts.
  `ForeignDeviceConfig::renewal_interval` sets the renewal, half the TTL by
  default (#1013). ([a2d84a9](https://github.com/jscott3201/rusty-bacnet/commit/a2d84a987fe1cfc35011ef2d61934532b561c105))

- **Rust and Python API, CLI:** the B/IP client and server builders take
  `.mode(BipMode::..)` and report the foreign registration; Python's B/IP
  owners take `bbmd=` and `foreign_device=`, and the CLI `--foreign-bbmd`,
  `--ttl` and `--renewal` (#938). ([8042aef](https://github.com/jscott3201/rusty-bacnet/commit/8042aef046537d61cc4f46136b0d1d5747632cec))

- **Wire:** A registered Network Port now follows its B/IP transport's mode:
  a BBMD serves its live BDT, FDT and Accept-FD-Registrations, and a foreign
  device its BBMD address and subscription lifetime, all read-only for now
  (#939). ([303ef1d](https://github.com/jscott3201/rusty-bacnet/commit/303ef1db1bd3b612594bde3f0a1213ddbc76741d))

- **Rust API:** `BACnetHostAddress`, `BACnetHostNPort`, `BACnetBDTEntry` and
  `BACnetFDTEntry` in `bacnet_types::constructed`, with strict codecs in
  `bacnet_encoding::constructed` (#939). ([303ef1d](https://github.com/jscott3201/rusty-bacnet/commit/303ef1db1bd3b612594bde3f0a1213ddbc76741d))

- **Rust API:** `BACnetServer` gains `report_access_event_local`,
  `report_credential_read_local` and `report_door_state_local`, which take an
  access event, a reader's read or a door's hardware state as one local write
  that COV and event reporting follow, with each object's out-of-service rule
  (#1132). ([56c6b0d](https://github.com/jscott3201/rusty-bacnet/commit/56c6b0de6f1687ce5e9e14c28c56837723984a3c))

- **Python API:** `BACnetServer.report_access_event_local`,
  `report_credential_read_local` and `report_door_state_local` report an
  Access Point's events, a Credential Data Input's reads and an Access Door's
  hardware state to a running server (#1132). ([56c6b0d](https://github.com/jscott3201/rusty-bacnet/commit/56c6b0de6f1687ce5e9e14c28c56837723984a3c))

- ReinitializeDevice, which restarts a device or steps it through backup and
  restore, can be carried out by an application handler on `BACnetServer` and
  endpoint sessions; without one it is still refused (#1138). ([1eb630f](https://github.com/jscott3201/rusty-bacnet/commit/1eb630fe74cbc21c1b2cad11e9366a2350cd812d))

- **Wire:** Access Point serves Authentication_Policy_List and
  Authentication_Policy_Names once the application sets them with
  `AccessPointObject::set_authentication_policies`, and bacnet-types gains
  `BACnetAuthenticationPolicy` with its codec (#1325). ([56c6b0d](https://github.com/jscott3201/rusty-bacnet/commit/56c6b0de6f1687ce5e9e14c28c56837723984a3c))

- **Python API:** `add_access_point` takes `authentication_policies` as
  `(name, policy)` pairs, and a read of Authentication_Policy_List gives each
  policy in the form that keyword takes (#1325). ([56c6b0d](https://github.com/jscott3201/rusty-bacnet/commit/56c6b0de6f1687ce5e9e14c28c56837723984a3c))

- **Rust API:** `bacnet_objects::access_control::evaluate_access_rights`
  checks an Access Credential against its assigned Access Rights at an
  Access Point and reports the grant, exemption or denial with its
  Access_Event, without writing anything (#1331). ([abf50e5](https://github.com/jscott3201/rusty-bacnet/commit/abf50e5fcb0d560842370e1443149bad277b9c54))

- **Wire:** Access Credential serves Authorization_Exemptions once the
  application sets it with
  `AccessCredentialObject::set_authorization_exemptions` (#1331). ([abf50e5](https://github.com/jscott3201/rusty-bacnet/commit/abf50e5fcb0d560842370e1443149bad277b9c54))

- **Wire:** A Channel's Present_Value and WriteGroup take the addendum's xy
  colour and colour command values, and a Channel passes each only to a
  member of its own datatype (#1474). ([f2f3ac9](https://github.com/jscott3201/rusty-bacnet/commit/f2f3ac93137b712ecfc032ef06f50037db5f6b81))

- **Wire:** Color and Color Temperature carry out their Color_Command fades,
  ramps, steps and STOP, sampling Tracking_Value for COV as it moves, and a
  Present_Value write moves as their Transition says (#1474). ([f2f3ac9](https://github.com/jscott3201/rusty-bacnet/commit/f2f3ac93137b712ecfc032ef06f50037db5f6b81))

- **Rust API:** `ColorOperationInProgress` and `ColorTransition` in
  bacnet-types, and `ConstructedChannelValue` with
  `constructed_channel_value` in `bacnet_encoding::constructed` (#1474). ([f2f3ac9](https://github.com/jscott3201/rusty-bacnet/commit/f2f3ac93137b712ecfc032ef06f50037db5f6b81))

- **Python API:** `BACnetClient.write_group` sends an xy colour or colour
  command channel value, given as its framed octets (#1474). ([f2f3ac9](https://github.com/jscott3201/rusty-bacnet/commit/f2f3ac93137b712ecfc032ef06f50037db5f6b81))

- **Rust API:** `bacnet_server::server::drop_database_off_runtime` lets go of
  a handle on the object database, dropping it on Tokio's blocking pool when
  it is the last, so durable objects' final saves don't hold a runtime worker
  (#1513). ([ba8245e](https://github.com/jscott3201/rusty-bacnet/commit/ba8245e1fc12b2c4141d05c9c3fd87a16ea93690))

- Color and Color Temperature serve the optional Audit_Level and
  Auditable_Operations rows once `set_audit_policy` provisions them, and
  their writes are audited by that policy; the other optional rows are
  documented as absent (#1525). ([d94bd2e](https://github.com/jscott3201/rusty-bacnet/commit/d94bd2ecefcacbc1fc801acb993b63ce40a78fb9))

- Both lighting output types take Color_Reference,
  Color_Override and Override_Color_Reference (Addendum 135-2020ca part 4),
  and `ObjectDatabase::lighting_color` follows them to the colour an output
  shows (#1527). ([d94bd2e](https://github.com/jscott3201/rusty-bacnet/commit/d94bd2ecefcacbc1fc801acb993b63ce40a78fb9))

- Lighting Output takes High_End_Trim, Low_End_Trim and Trim_Fade_Time
  (Addendum 135-2020ca part 5): Tracking_Value is held between the trims,
  In_Progress reads the new TRIM_ACTIVE meanwhile, and a trim change fades in
  over Trim_Fade_Time (#1528). ([d94bd2e](https://github.com/jscott3201/rusty-bacnet/commit/d94bd2ecefcacbc1fc801acb993b63ce40a78fb9))

- **Rust API:** `read_log_page` on the client and endpoint client pages a
  log's records from the oldest, a sequence number, a position or a time,
  across the sequence wrap, reporting gaps and returning a checkpoint cursor;
  a device whose pages stop advancing fails with `Error::LogNotAdvancing`
  (#1530). ([5eb9e32](https://github.com/jscott3201/rusty-bacnet/commit/5eb9e32cc9f5c09b7de733708310a5a47a245292))

- **Python API:** `read_log_page` pages a log by cursor, `decode_log_records`
  types records, `read_range(validation="lenient")` keeps a page that breaks a
  rule (strict raises `BacnetReadRangeViolationError`), and
  `BACnetClient(min_request_interval_ms=...)` paces requests (#1530, #1534,
  #1531, #1535). ([5eb9e32](https://github.com/jscott3201/rusty-bacnet/commit/5eb9e32cc9f5c09b7de733708310a5a47a245292))

- **Breaking (Rust API):** `read_range_with` and `ReadRangeValidation::Lenient`
  keep a ReadRange page that breaks a rule, listing the rules it broke; a
  strict refusal is now `Error::ReadRangeViolation` naming the rule, and also
  catches contradictory result flags and a count overrun (#1531). ([5eb9e32](https://github.com/jscott3201/rusty-bacnet/commit/5eb9e32cc9f5c09b7de733708310a5a47a245292))

- **CLI:** `read-range` takes `--position`, `--sequence` or `--time` with
  `--count`, shows result flags, first sequence number and broken rules
  (`--strict` refuses), and pages a log with `--all`, printing what it read
  before an error; `--min-interval-ms` paces requests (#1532). ([5eb9e32](https://github.com/jscott3201/rusty-bacnet/commit/5eb9e32cc9f5c09b7de733708310a5a47a245292))

- **Python API:** `read_range` takes `range_type="time"` with a
  `reference_time`, a naive `datetime` in the device's local time or a BACnet
  date and time pair, on the client and the endpoint (#1533). ([5eb9e32](https://github.com/jscott3201/rusty-bacnet/commit/5eb9e32cc9f5c09b7de733708310a5a47a245292))

- **Rust API:** `ReadRangeAck` decodes its item data as Trend Log, Event Log,
  Trend Log Multiple or Audit Log records, or names the offset of the first
  record that fails, keeping the ones before it (#1534). ([5eb9e32](https://github.com/jscott3201/rusty-bacnet/commit/5eb9e32cc9f5c09b7de733708310a5a47a245292))

- **Breaking (Rust API):** `BACnetClient` builders and `ClientConfig` take
  `min_request_interval_ms` (default 0, at most an hour): a request to a
  destination waits that long after the latest one sent there finished, so a
  slow device keeps room for its other clients (#1535). ([5eb9e32](https://github.com/jscott3201/rusty-bacnet/commit/5eb9e32cc9f5c09b7de733708310a5a47a245292))

- **Python API:** `add_trend_log`, `add_trend_log_multiple` and
  `add_event_log` take a keyword-only `total_record_count` that seeds the
  log's count, so its records can be numbered across the Unsigned32 wrap
  (#1537). ([f8ad451](https://github.com/jscott3201/rusty-bacnet/commit/f8ad4517a8e16be58536802b6fe3b192e7950800))

- Trend Log, Trend Log Multiple and Event Log objects restore their records
  and Total_Record_Count before start-up with a validated
  `restore_log_buffer`, which can also seed the count alone, and mark the
  restart with a LOG_INTERRUPTED record from `record_interruption` (#1537). ([f8ad451](https://github.com/jscott3201/rusty-bacnet/commit/f8ad4517a8e16be58536802b6fe3b192e7950800))

- **Rust API:** `BipTransport::check_bind` binds and releases the sockets
  `start()` would. A Python `BipEndpoint` sharing its port by address checks
  with it before starting (#1538). ([248c82f](https://github.com/jscott3201/rusty-bacnet/commit/248c82fde8decd15a47fb5e90dd5bc14627a125c))

- **Rust and Python API:** a device sharing its port by address fails to start
  unless its broadcast address is its subnet broadcast or 255.255.255.255, and
  keeps only the broadcasts that arrived on its own interface (#1538). ([248c82f](https://github.com/jscott3201/rusty-bacnet/commit/248c82fde8decd15a47fb5e90dd5bc14627a125c))

- **Rust and Python API:** `share_port_by_address` lets a B/IP device bind its
  interface address, so devices on one host share a port. It then sends from
  that address, gets broadcasts and unicast in no fixed order, and on Windows
  claims the address ([details](docs/rust-api.md#sharing-a-port-by-address), #1538). ([248c82f](https://github.com/jscott3201/rusty-bacnet/commit/248c82fde8decd15a47fb5e90dd5bc14627a125c))

- **Breaking (Rust API):** the endpoint client paces confirmed requests to each
  device as `BACnetClient` does, through `SessionConfig::min_request_interval_ms`
  and the endpoint builders' `min_request_interval_ms` (default 0, at most an
  hour) (#1542). ([4cbe830](https://github.com/jscott3201/rusty-bacnet/commit/4cbe8305cf16e1ca0fbab21ea61e5276df5aef21))

- **Python API:** `BipEndpoint`, `ScEndpoint` and `MstpEndpoint` take a
  keyword-only `min_request_interval_ms`, validated and applied to their
  `EndpointClient` as `BACnetClient`'s keyword is (#1542). ([4cbe830](https://github.com/jscott3201/rusty-bacnet/commit/4cbe8305cf16e1ca0fbab21ea61e5276df5aef21))

- Color, Color Temperature and the noncommandable Analog, Binary and
  Multi-state Values serve Value_Source once `set_value_source_tracking`
  turns it on: the last writer of Present_Value. A Value's COV report of it
  carries Present_Value and Status_Flags and follows the value's criterion
  (#1552, #1582). ([ea578d5](https://github.com/jscott3201/rusty-bacnet/commit/ea578d5fd468637b19a0527238d5622aca8d158b))

- **Rust API:** `BACnetObject::set_present_value_from_internal` hands an
  application Present_Value update the local Device it comes from, which
  `set_present_value_local` now passes; object decorators should forward it
  (#1552). ([ea578d5](https://github.com/jscott3201/rusty-bacnet/commit/ea578d5fd468637b19a0527238d5622aca8d158b))

- **Rust API:** `BACnetNameValue` in `bacnet_types::constructed`, a tag's
  name and at most one primitive value, so a date and a time are two tags,
  with `encode_name_value` and `decode_name_value` in
  `bacnet_encoding::constructed` (#1553, #1583). ([ea578d5](https://github.com/jscott3201/rusty-bacnet/commit/ea578d5fd468637b19a0527238d5622aca8d158b))

- Color, Color Temperature, Lighting Output and Binary Lighting Output serve
  Tags, Profile_Location and Profile_Name once `set_profile` provisions them;
  Tags takes array writes and the profile rows are read-only (#1553). ([ea578d5](https://github.com/jscott3201/rusty-bacnet/commit/ea578d5fd468637b19a0527238d5622aca8d158b))

- Color, Color Temperature, Lighting Output and Binary Lighting Output support
  optional Tags persistence, including indexed writes and saved-empty overrides.
  Failed saves leave served Tags unchanged; clones retain data without storage
  ownership. Attached snapshots are limited to 1 MiB (#1583). ([b3e7e19](https://github.com/jscott3201/rusty-bacnet/commit/b3e7e191872a909d88acd76f3cee7b4b86e661c2))

- Device objects support optional Tags and profile text with opt-in Tags persistence.
  Full-server reads retain live Device views; endpoint responders keep their existing
  Device write allowlist and refuse Tags writes (#1584). ([6b4169d](https://github.com/jscott3201/rusty-bacnet/commit/6b4169de89d0fae7257814c64100b7ae84b92147))

- Analog, Binary and Multi-state Input objects support optional Tags and profile
  rows with shared opt-in Tags persistence. Profile writes remain independent of
  Out_Of_Service while Present_Value simulation ownership is preserved (#1584). ([0a16278](https://github.com/jscott3201/rusty-bacnet/commit/0a16278ad2d465f2fb8ccb96d1c8a7b8ddbd7be0))

- Analog, Binary and Multi-state Output objects support optional Tags and profile
  rows with shared opt-in Tags persistence. Profile writes preserve command
  priorities, source tracking, feedback and event behavior (#1584). ([a9295bd](https://github.com/jscott3201/rusty-bacnet/commit/a9295bdc3917b5abca2d34a3c5e4bb17372f0b2c))

- Rust clients can decode Tags reads as whole arrays, elements or counts.
  Python returns named typed values and the CLI displays names and values,
  preserving semantic tags, valued NULL and existing raw fallbacks (#1584). ([5e82605](https://github.com/jscott3201/rusty-bacnet/commit/5e826055ed65f994794036052e4cc0d541fe00af))

- Analog, Binary and Multi-state Value objects accept optional Tags and profile
  rows in every Present_Value mode, with shared opt-in Tags persistence across
  reconstruction and mode-independent metadata and PICS (#1584). ([0a08074](https://github.com/jscott3201/rusty-bacnet/commit/0a08074c738ef2a5784bd7943f6a63ec39490bce))

- New `bacnet-bip-codec` crate: an allocation-free `no_std` codec for every
  B/IP (Annex J) and B/IPv6 (Annex U) BVLL message, with typed addresses,
  VMACs and BDT/FDT views; `alloc`, `bytes` and `heapless` add encode sinks.
  The B/IP and B/IPv6 transports parse and encode BVLL with it (#1604,
  #1621). ([bdac34b](https://github.com/jscott3201/rusty-bacnet/commit/bdac34b5d468c8a6e4fc9b287be5c4e2cc34bf1d))

- New `bacnet-mstp-codec` crate: an allocation-free `no_std` codec for
  standard and extended MS/TP frames, with a stream decoder; `alloc`,
  `bytes` and `heapless` add sinks, `crc32k-table` a faster CRC-32K. The
  MS/TP transport re-exports it (`mstp::codec`). By Andrew Rodgers, ACE IoT
  Solutions (#1604). ([8d0a29f](https://github.com/jscott3201/rusty-bacnet/commit/8d0a29f10c667567155a800fd2260227aaaebac2))

- New `bacnet-mstp-core` crate: a sans-IO `no_std` MS/TP master node
  (Clause 9) on caller-supplied time, with bounded queues, typed actions for
  an adapter and optional extended frames; `alloc` adds heap-backed queues.
  The MS/TP transport runs on it. By Andrew Rodgers (ACE IoT Solutions)
  (#1605). ([4aeb3db](https://github.com/jscott3201/rusty-bacnet/commit/4aeb3dbb127713c142848c8adb9f5022e4e55d2c))

- Test-only: `bacnet-mstp-sim`, an unpublished crate that runs
  `bacnet-mstp-core` masters on a simulated RS-485 bus in virtual time, with
  Clause 9 token-ring scenarios, masters with and without extended frames
  on one bus, and randomized fault runs as tests (#1605, #1611). ([e746c89](https://github.com/jscott3201/rusty-bacnet/commit/e746c89ef947ce0df30a136ec5e3ce0fd79d326d))

- Test-only: fuzz targets for the MS/TP and B/IP codecs (every decoder and
  encode sink) and the MS/TP master core, checked against token custody,
  frame and poll limits and the adapter contract after every step, run by
  a workflow on codec PRs and twice a week on a pinned nightly (#1610,
  #1640). ([6faa8e3](https://github.com/jscott3201/rusty-bacnet/commit/6faa8e3de5ebe8932ad5fcf3a7be72debe710239))

- **Wire:** `MstpConfig::extended_frames` (off by default) lets the MS/TP
  transport send and take NPDUs of up to 1497 octets, APDUs of 1476, in
  extended frames, and `BACnetRouter` turns it on for every MS/TP port it
  routes, as Clause 9.3 requires of routers (#1611). ([30da0ea](https://github.com/jscott3201/rusty-bacnet/commit/30da0ea31da2ee73bc022bc425659a00aaa6610a))

- **Python API:** `BACnetClient` and `BACnetServer` take
  `mstp_extended_frames` (default False) to send and take MS/TP NPDUs of up
  to 1497 octets in extended frames (#1611). ([30da0ea](https://github.com/jscott3201/rusty-bacnet/commit/30da0ea31da2ee73bc022bc425659a00aaa6610a))

- Test-only: CI runs the `no_std` crates' tests and doctests with `alloc` and
  without `std`, checks those builds at the MSRV, and lints `bacnet-encoding`,
  `bacnet-services` and the codecs' `bytes` feature on ARMv6-M too (#1613). ([da229d0](https://github.com/jscott3201/rusty-bacnet/commit/da229d0505446a8056f254abee2baf62f5a03abb))

- New `bacnet-bip-core` crate (no features): B/IP (Annex J) as `no_std`
  decisions on caller-supplied time with no allocator: a node engine for
  normal, foreign-device and BBMD modes, registration included, and a BBMD's
  tables and forwarding in caller-sized arrays. The B/IP transport runs on
  it (#1623). ([7ac93a6](https://github.com/jscott3201/rusty-bacnet/commit/7ac93a65a14b8f45e59bfac01652936f6b7129f1))

- `BipTransport::receive_counters()` counts the datagrams the B/IP receive
  path drops, by reason: bad headers and payloads, unknown functions,
  destination mismatches, rate-limited and unanswerable requests, untrusted
  forwards, own echoes, a full or closed NPDU channel and socket errors
  (#1622, #1624). ([3bfe3ff](https://github.com/jscott3201/rusty-bacnet/commit/3bfe3ff5e7a7b802104f7cb2687350c0769374b8))

- Test-only: CI links bare-metal images (MS/TP, standard and extended; the
  B/IP codec, a foreign device and a BBMD; a B/IP-MS/TP router; the alloc
  crates) for Cortex-M0/M3/M4F and RV32IMC, checks flash and RAM against
  budgets, and runs each scenario natively (#1626, #1635, #1660, #1664,
  #1667, #1679). ([f0f6cef](https://github.com/jscott3201/rusty-bacnet/commit/f0f6cef0338807472522f888db9a28a3b2bd79a8))

- **Wire:** A B/IPv6 unicast to an unknown VMAC sends Address-Resolution
  (multicast, or to the BBMD as a foreign device) and waits up to 3 s, or queues
  on a router port; `Bip6Transport::resolve_virtual_address` finds a VMAC from
  an IPv6 address (#1637). ([b412923](https://github.com/jscott3201/rusty-bacnet/commit/b41292375d9432f7ab05296a3abb7cea2cb0b439))

- **Rust API:** `BACnetServer::transport()`,
  `bip6::vmac_from_device_instance`, and
  `Bip6Transport::resolution_counters()`, which counts address resolution
  as `Bip6ResolutionCounters` (#1637). ([b412923](https://github.com/jscott3201/rusty-bacnet/commit/b41292375d9432f7ab05296a3abb7cea2cb0b439))

- `Bip6Transport::receive_counters()` counts the datagrams the B/IPv6 receive
  path drops, by reason, frames from its own VMAC and from a source no reply
  could reach included, and the replies its quotas hold back, as
  `BipTransport::receive_counters()` does for B/IP (#1637, #1643). ([4a97626](https://github.com/jscott3201/rusty-bacnet/commit/4a97626191a7709438a70880372fb974e8cbebef))

- Test-only: a manual check, never run by CI, runs the firmware images
  under QEMU on Cortex-M0, M3 and M4F and RV32 boards, compares each
  scenario's summary with its host test's, and fails when an image's stack
  peak outgrows its budget (#1651, #1660). ([930b124](https://github.com/jscott3201/rusty-bacnet/commit/930b124e75c5d4d82764584e8e086a9761964b6e))

- **Python API:** `BACnetClient` and `BACnetServer` take `mstp_echo`
  (default False) and `mstp_echo_grace_ms` to declare an MS/TP adapter that
  returns what it sends, so the station drops its own echo (#1653). ([c195838](https://github.com/jscott3201/rusty-bacnet/commit/c195838818232ab70aa312c0c2a6ef34194445fb))

- **Python API:** `BACnetClient`, `BACnetServer` and `MstpEndpoint` take the
  keyword-only `mstp_transmit_latency_pad_ms`, `mstp_usage_timeout_ms` and
  `mstp_reply_timeout_ms`, and `MstpEndpointBuilder` the matching setters, for
  slower USB adapters and drivers (#1654, #1655). ([24ffae0](https://github.com/jscott3201/rusty-bacnet/commit/24ffae06a245bdf7dfdd4335c67eb9f3bb92df99))

- **MS/TP endpoint:** `MstpEndpointBuilder::extended_frames` turns on
  extended frames for an endpoint's link and lets its identity advertise a
  Max_APDU_Length_Accepted of up to 1476 instead of 480; the default is
  unchanged (#1663). ([24ffae0](https://github.com/jscott3201/rusty-bacnet/commit/24ffae06a245bdf7dfdd4335c67eb9f3bb92df99))

- **Python API:** `MstpEndpoint` takes the keyword-only
  `mstp_extended_frames`, which lifts its `max_apdu` bound to 1476, and
  `mstp_echo` and `mstp_echo_grace_ms`, with the same rules as on
  `BACnetClient` and `BACnetServer` (#1663). ([24ffae0](https://github.com/jscott3201/rusty-bacnet/commit/24ffae06a245bdf7dfdd4335c67eb9f3bb92df99))

- `TransportPort::max_npdu()` reports the longest NPDU a link sends, unicast
  and broadcast, as `NpduLimits`: 1,497 octets each way by default, 501 on
  MS/TP without extended frames, and on BACnet/SC what its hub connection
  carries with no data options (#1665). ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

- **Rust API:** `bip6::parse_vmac_text` and `format_vmac_text` read and write
  a B/IPv6 VMAC as `bip6:1234` or `bip6:0x0004D2`, the text the CLI and the
  Python bindings take (#1671). ([f13f8ca](https://github.com/jscott3201/rusty-bacnet/commit/f13f8ca797dd45ec834a8fa40ae7aa0183198ccf))

- **Python API:** `BACnetClient(ipv6_device_instance=N)` gives an ipv6 client
  the VMAC of device instance N, a stable address peers can name as
  `bip6:N`, and lets it start on a link without multicast (#1671). ([f13f8ca](https://github.com/jscott3201/rusty-bacnet/commit/f13f8ca797dd45ec834a8fa40ae7aa0183198ccf))

- New `bacnet-router-core` crate: a `no_std` BACnet router (Clause 6) with
  no allocator, a sans-IO engine on injected time and caller storage with
  NPDU views and writers, network-layer messages, a routing table and route
  discovery; its `bip` and `mstp` features add ports over the other cores
  (#1679). ([f9d45aa](https://github.com/jscott3201/rusty-bacnet/commit/f9d45aa1cdaf07770b3a06f2341a084e5e6c0a42))

- `BACnetRouter::counters()` returns the router engine's counts, such as
  `write_failures`, and `bacnet_network::router` re-exports their `Counters`
  type. Reading them, like the four drop counts, takes no lock (#1679). ([9e6c4d4](https://github.com/jscott3201/rusty-bacnet/commit/9e6c4d415970921e671363a3c36129c8dae1afdf))

- New `bacnet-time` crate: the monotonic `Instant` and `Duration`, in
  nanoseconds, that the MS/TP, B/IP and router cores share, for one firmware
  clock. `no_std`, with no features, allocator or dependencies, saturating
  arithmetic and no 64-bit division. Like each new crate, it needs Rust 1.93
  (#1681). ([e842fa2](https://github.com/jscott3201/rusty-bacnet/commit/e842fa28dc6aabc54bb15bbcd305f3c8f49ef264))

### Changed

- **Breaking (Rust API):** `BipEndpointBuilder` takes one `BipMode` (normal,
  foreign device or BBMD) through `.mode(..)` in place of
  `register_as_foreign_device`, `enable_bbmd` and the BBMD setters (#938). ([8042aef](https://github.com/jscott3201/rusty-bacnet/commit/8042aef046537d61cc4f46136b0d1d5747632cec))

- **Breaking (Rust API):** `TransportPort::normal_bip_endpoint` is now
  `bip_port`, which reports the B/IP mode too; `BipTransport::bbmd_state`
  hands out a `std::sync::Mutex`, and `fdt_counters` no longer awaits (#939). ([303ef1d](https://github.com/jscott3201/rusty-bacnet/commit/303ef1db1bd3b612594bde3f0a1213ddbc76741d))

- **Breaking (wire):** Access Point serves Access_Event_Authentication_Factor,
  the UNDEFINED factor until an event carries one, so its COV report carries
  it too (#1132). ([56c6b0d](https://github.com/jscott3201/rusty-bacnet/commit/56c6b0de6f1687ce5e9e14c28c56837723984a3c))

- **Breaking (Rust API):** `AccessPointObject::set_access_event` takes an
  `AccessEventReport`, which adds the authentication factor and lets the time
  default to the Device clock's, and `BACnetObject` gains
  `report_access_input_internal` (#1132). ([56c6b0d](https://github.com/jscott3201/rusty-bacnet/commit/56c6b0de6f1687ce5e9e14c28c56837723984a3c))

- **Breaking (Rust API):** `ServerConfig` has a new `on_reinitialize` field,
  and `handle_reinitialize_device` returns the requested state instead of
  `()` (#1138). ([1eb630f](https://github.com/jscott3201/rusty-bacnet/commit/1eb630fe74cbc21c1b2cad11e9366a2350cd812d))

- **Breaking (wire):** An Access Point's Active_Authentication_Policy can
  read 0, with Reliability CONFIGURATION_ERROR, when no usable policy is in
  effect or its policy list holds an invalid one, and its Reliability takes
  simulated writes while out of service (#1325). ([56c6b0d](https://github.com/jscott3201/rusty-bacnet/commit/56c6b0de6f1687ce5e9e14c28c56837723984a3c))

- `BACnetServer::stop()`'s docs say that a request already running when it
  begins can still make its write, unanswered, and that storage then keeps
  what the object serves (#1457). ([ba8245e](https://github.com/jscott3201/rusty-bacnet/commit/ba8245e1fc12b2c4141d05c9c3fd87a16ea93690))

- **Breaking (Rust API):** `MemberDatatype::of` takes the member's object
  type, `MemberDatatype` gains `ColorCommand` and `XyColor`, and
  `constructed_channel_value` replaces `is_lighting_command_channel_value`
  (#1474). ([f2f3ac9](https://github.com/jscott3201/rusty-bacnet/commit/f2f3ac93137b712ecfc032ef06f50037db5f6b81))

- **Breaking (Rust API):** `ColorObject::set_present_value` takes a
  `BACnetXyColor`, and the colour objects' `set_present_value` and
  `set_min_max` check their values and return `Result` (#1474). ([f2f3ac9](https://github.com/jscott3201/rusty-bacnet/commit/f2f3ac93137b712ecfc032ef06f50037db5f6b81))

- **Breaking (Rust API):** The endpoint ingress hands a confirmed request from
  a group source MAC to policy as the new `PolicyReason::GroupSource` (#1504). ([248c82f](https://github.com/jscott3201/rusty-bacnet/commit/248c82fde8decd15a47fb5e90dd5bc14627a125c))

- **Wire:** While a Lighting Output or Color Temperature fade or ramp runs, a
  Tracking_Value subscriber whose COV increment is finer than the object's
  sample step now hears each of its own steps, at most one per 100 ms
  (#1510). ([d94bd2e](https://github.com/jscott3201/rusty-bacnet/commit/d94bd2ecefcacbc1fc801acb993b63ce40a78fb9))

- A running server shares one copy of its configuration with request dispatch, local writes, Command
  and Channel runs and its background tasks, rather than copying it for each local write (#1521). ([9872f34](https://github.com/jscott3201/rusty-bacnet/commit/9872f3408e534639604d0452de86b9f764acd91f))

- **Breaking (Rust API):** `LogBufferRecords` requires `record_identity` and
  provides `record_position` and `timestamp_order`, which ReadRange now
  selects a log's records by (#1536). ([f8ad451](https://github.com/jscott3201/rusty-bacnet/commit/f8ad4517a8e16be58536802b6fe3b192e7950800))

- ReadRange of a log builds identities only for the records it returns, and
  By Sequence Number and By Time find their window in a Trend Log, Event Log
  or Trend Log Multiple without walking it while its timestamps run in order
  (#1536). ([f8ad451](https://github.com/jscott3201/rusty-bacnet/commit/f8ad4517a8e16be58536802b6fe3b192e7950800))

- **Breaking (Rust API):** `ServerConfig` and `ClientConfig` have a new
  `share_port_by_address` field, read by the B/IP builders (#1538). ([248c82f](https://github.com/jscott3201/rusty-bacnet/commit/248c82fde8decd15a47fb5e90dd5bc14627a125c))

- Test-only: the BACnet/SC rejection-deadline, recovery, redial, failover,
  primary-restore and connect lifecycle tests run on tokio's paused clock,
  so a stalled runner can no longer fire a test's deadline before the
  transport's own timer (#1547, #1549). ([f8b1a94](https://github.com/jscott3201/rusty-bacnet/commit/f8b1a94b3c608dc5dfdf917e258502c7d177f8c0))

- The server's discovery and time-synchronization rate limits, discovery
  coalescing windows, binding freshness, COV subscription lifetimes, Life
  Safety operation replay and the confirmed-event repeat window use
  tokio's clock, so paused tests step them; production is unchanged
  (#1548, #1550, #1556). ([f8b1a94](https://github.com/jscott3201/rusty-bacnet/commit/f8b1a94b3c608dc5dfdf917e258502c7d177f8c0))

- **Wire:** a WriteProperty of Tags reaches the object as its raw elements, so
  an object without Tags now answers that it has no such property for any
  value, an empty array included (#1553). ([ea578d5](https://github.com/jscott3201/rusty-bacnet/commit/ea578d5fd468637b19a0527238d5622aca8d158b))

- The full server now answers matching Who-Has requests while message initiation is disabled, using the existing discovery rate limits and routing. Independent discovery announcements remain restricted (#1590). ([f344fa6](https://github.com/jscott3201/rusty-bacnet/commit/f344fa6f8daf5269a205f2282e390107a8aaafbb))

- **Breaking (Rust API):** `BvlcFunction` and `BvlcResultCode` move from
  `bacnet-types` to `bacnet-bip-codec`, and `bacnet_transport::bvll` builds
  and reads messages as the codec's typed `Bvll` values (#1604). ([bdac34b](https://github.com/jscott3201/rusty-bacnet/commit/bdac34b5d468c8a6e4fc9b287be5c4e2cc34bf1d))

- **CLI:** the packet decoder shows BVLC function 0x0C as `12` instead of
  `SECURE_BVLL`, and reports a capture whose BVLC Length disagrees with its
  UDP payload as a decode error (#1604). ([bdac34b](https://github.com/jscott3201/rusty-bacnet/commit/bdac34b5d468c8a6e4fc9b287be5c4e2cc34bf1d))

- **Wire:** the B/IP transport drops a datagram whose BVLC Length field is
  not its length instead of reading the shorter message, and a BBMD NAKs a
  Read-BDT or Read-FDT that carries a payload instead of answering it (#1604). ([bdac34b](https://github.com/jscott3201/rusty-bacnet/commit/bdac34b5d468c8a6e4fc9b287be5c4e2cc34bf1d))

- **Breaking (Rust API):** `bacnet_types::error::Error` is
  `#[non_exhaustive]`: its `std` feature adds a variant, and any crate in a
  build can turn that on (#1604). ([5bee59d](https://github.com/jscott3201/rusty-bacnet/commit/5bee59dd215f623d5990deb343e528d9218ce6a9))

- **Breaking (Rust API):** `bacnet-types`, `bacnet-encoding` and
  `bacnet-services` build as `no_std` with an allocator on bare-metal targets,
  through a new `alloc` feature; `std` stays the default. Based on work by
  Andrew Rodgers (ACE IoT Solutions) (#1604). ([5bee59d](https://github.com/jscott3201/rusty-bacnet/commit/5bee59dd215f623d5990deb343e528d9218ce6a9))

- **Breaking (Rust API):** `MasterNode`, `MasterState` and the `mstp_frame`
  codec are removed; MS/TP frames come from `bacnet_transport::mstp::codec`,
  `SerialPort` gains `echo()`, and `MstpDiagnosticsSnapshot` carries the
  master core's counts, totalled, as `mac` (#1608). ([3d76be6](https://github.com/jscott3201/rusty-bacnet/commit/3d76be6c22a41d6fee4c8328f1f5b7d34457139f))

- **Breaking (Rust API):** `MstpConfig` gains the `extended_frames` field,
  and `TransportPort` the `prepare_for_routing` hook that `BACnetRouter`
  calls before it starts each port (#1611). ([30da0ea](https://github.com/jscott3201/rusty-bacnet/commit/30da0ea31da2ee73bc022bc425659a00aaa6610a))

- **Breaking (Rust API):** `Bvlc6Function` and `Bvlc6ResultCode` move from
  `bacnet-types` to `bacnet-bip-codec`, and `bacnet_transport::bip6` builds
  and reads messages as the codec's typed `Bvll6` values (#1621). ([814d328](https://github.com/jscott3201/rusty-bacnet/commit/814d328fd605846042db6198c90b9cf6e082a7b8))

- **Breaking (wire):** A B/IP foreign device takes a Forwarded-NPDU only from
  its configured BBMD by unicast, as B/IPv6 does, and drops any other,
  counting it in `receive_counters()`; normal mode is unchanged (#1622). ([2706c76](https://github.com/jscott3201/rusty-bacnet/commit/2706c76a3dc61afe27080ab4eb5cced7148d8084))

- **Wire:** A B/IP foreign device holds up to 16 broadcasts until its first
  registration attempt after a start is answered or times out, then sends
  them in order, or drops them if the BBMD refuses it; a broadcast past that
  hold fails with an error (#1622). ([2706c76](https://github.com/jscott3201/rusty-bacnet/commit/2706c76a3dc61afe27080ab4eb5cced7148d8084))

- **Breaking (Rust API):** The B/IP transport runs on the `bacnet-bip-core`
  node engine. A foreign device now refuses manual Register, Delete-FDT-Entry
  and Write-BDT requests to its own BBMD, and `start()` refuses a BBMD
  address no device could register with (#1622). ([8a5bd45](https://github.com/jscott3201/rusty-bacnet/commit/8a5bd4584deba17a50ee5efde0d6e1530dd6effa))

- **Breaking (Rust API):** A `BipTransport` set up both as a BBMD and as a
  foreign device now fails `start()` instead of mixing the two modes (#1622). ([8a5bd45](https://github.com/jscott3201/rusty-bacnet/commit/8a5bd4584deba17a50ee5efde0d6e1530dd6effa))

- A B/IP transport's own management requests (`read_bdt` and the other BBMD
  helpers, and a foreign device's registration) run side by side, one per
  peer and operation, instead of one at a time; only the same request to the
  same peer, or a second one a success answers, is busy (#1622). ([2706c76](https://github.com/jscott3201/rusty-bacnet/commit/2706c76a3dc61afe27080ab4eb5cced7148d8084))

- **Wire:** A B/IP foreign device retries a lost registration sooner,
  backing off from the response wait up to the renewal interval, renews into
  the lease a success proved, registers again early when its BBMD NAKs a
  Distribute-Broadcast-To-Network, and logs each lapse once (#1622). ([2706c76](https://github.com/jscott3201/rusty-bacnet/commit/2706c76a3dc61afe27080ab4eb5cced7148d8084))

- **Breaking (wire):** A B/IP transport refuses to send an NPDU longer than
  1497 octets (Table 6-1) with an error, counted in the new
  `BipTransport::send_counters()`; it used to send any length. A BBMD still
  forwards what it receives as it came (#1622). ([2706c76](https://github.com/jscott3201/rusty-bacnet/commit/2706c76a3dc61afe27080ab4eb5cced7148d8084))

- **Breaking (Rust API):** `bbmd::BbmdState` keeps its tables in
  `bacnet-bip-core`: `bdt()` and `fdt()` return copies of the rows,
  `encode_bdt()`, `encode_fdt()` and the forwarding helpers are gone, and
  `forwarded_npdu_needs_local_broadcast` follows the corrected J.4.5 rule
  (#1623, #1669). ([7ac93a6](https://github.com/jscott3201/rusty-bacnet/commit/7ac93a65a14b8f45e59bfac01652936f6b7129f1))

- A B/IP BBMD asks the host for its own subnet's mask at start. Without one
  (a NAT global address, or an OS with no lookup) a forward from a peer on
  its own subnet is still rebroadcast (#1623). ([7ac93a6](https://github.com/jscott3201/rusty-bacnet/commit/7ac93a65a14b8f45e59bfac01652936f6b7129f1))

- B/IP logs an undecodable BVLL header or a malformed BVLC response at debug
  instead of warn, and warns about a full NPDU channel at most once every
  10 seconds with the number dropped; `receive_counters()` counts each
  (#1624). ([3bfe3ff](https://github.com/jscott3201/rusty-bacnet/commit/3bfe3ff5e7a7b802104f7cb2687350c0769374b8))

- Test-only: the BACnet/SC hub and TLS tests connect again when the OS hands
  an outbound loopback connect a source port that is still in use, as it did
  on Windows CI, instead of failing (#1629). ([ad52d69](https://github.com/jscott3201/rusty-bacnet/commit/ad52d696f28dbe9e5a5ba74c7e1fb76ac3a3ef79))

- **Breaking (Rust API, wire):** A B/IPv6 transport's MAC is now the node's
  3-octet VMAC (Annex U): `local_mac()`, received source MACs, `send_unicast`
  and routed SADR/DADR use it (#1637). ([b412923](https://github.com/jscott3201/rusty-bacnet/commit/b41292375d9432f7ab05296a3abb7cea2cb0b439))

- B/IPv6 logs an undecodable frame at debug; its full NPDU channel, VMAC
  collision warning and BVLC-Result NAK error, and a B/IP BBMD's full fan-out
  queue and failed forwarding sends, log at most once per 10 s with a count;
  a stopped fan-out worker logs at debug (#1643). ([4a97626](https://github.com/jscott3201/rusty-bacnet/commit/4a97626191a7709438a70880372fb974e8cbebef))

- **Rust API:** Service decoders no longer format and allocate a context label
  for each member of a decode that succeeds; a label is built only when an
  error names it, with the same text, and `decode_app_primitive` takes its
  label as any `impl Display` rather than a `&str` (#1645). ([ef42c6e](https://github.com/jscott3201/rusty-bacnet/commit/ef42c6eb07a65bc2d6d3c1861f59f31c3a2a0e44))

- **MS/TP transport:** every host port now waits the longest T_usage_timeout
  (35 ms) and T_reply_timeout (300 ms) Clause 9.5.3 allows, set by
  `MstpConfig::usage_timeout` and `reply_timeout`, so a successor, poll
  answer or reply that a USB adapter delivers late is not missed (#1655). ([24ffae0](https://github.com/jscott3201/rusty-bacnet/commit/24ffae06a245bdf7dfdd4335c67eb9f3bb92df99))

- **Breaking (Rust API):** The MS/TP transport takes three `Ok(0)` serial
  reads in a row as the port's end of file and stops as at a read error, so
  a custom `SerialPort` must wait for data instead of returning `Ok(0)`; an
  expired late-answer channel now goes at its expiry (#1656). ([c195838](https://github.com/jscott3201/rusty-bacnet/commit/c195838818232ab70aa312c0c2a6ef34194445fb))

- **Breaking (CLI):** On `--ipv6`, targets take `bip6:<device instance>` or
  `bip6:0x<6 hex digits>`; an `[ip]` or `[ip]:port` target is first resolved
  to the VMAC of the node there, and addresses print as `bip6:0x…`, which the
  CLI reads back (#1671). ([f13f8ca](https://github.com/jscott3201/rusty-bacnet/commit/f13f8ca797dd45ec834a8fa40ae7aa0183198ccf))

- **Breaking (Python API):** B/IPv6 peers are named by VMAC: addresses take
  `bip6:<device instance>` or `bip6:0x<6 hex digits>` and refuse `[ip]:port`,
  which `BACnetClient.resolve_vmac` turns into a VMAC. An ipv6 `BACnetServer`'s
  VMAC is its device instance, as `local_address()` shows (#1671). ([f13f8ca](https://github.com/jscott3201/rusty-bacnet/commit/f13f8ca797dd45ec834a8fa40ae7aa0183198ccf))

- `BACnetRouter` warns about a port's failed sends at most once every 10 s,
  with the count since the last warning, instead of once per frame;
  `bacnet_transport::warn_throttle::WarnThrottle` is public (#1672). ([b412923](https://github.com/jscott3201/rusty-bacnet/commit/b41292375d9432f7ab05296a3abb7cea2cb0b439))

- **Breaking (wire):** B/IP `send_unicast` to one of the link's group
  addresses fails instead of sending a datagram its receivers drop;
  `NetworkLayer::send_apdu` and `BACnetRouter` send an Unconfirmed-Request for
  one at the link's own UDP port as its local broadcast instead (#1677). ([2706c76](https://github.com/jscott3201/rusty-bacnet/commit/2706c76a3dc61afe27080ab4eb5cced7148d8084))

- **Wire:** `NetworkLayer::send_apdu` sends an Unconfirmed-Request for a group
  destination as the link's local broadcast on every transport that gives a
  group rule, so on Ethernet one for a multicast MAC now goes to the all-ones
  broadcast (#1677). ([2706c76](https://github.com/jscott3201/rusty-bacnet/commit/2706c76a3dc61afe27080ab4eb5cced7148d8084))

- `BACnetRouter` also delivers to its own application an Unconfirmed-Request it
  sends on as a group DADR's local broadcast, as it does a DLEN 0 broadcast
  for the network the request came from (#1677). ([2706c76](https://github.com/jscott3201/rusty-bacnet/commit/2706c76a3dc61afe27080ab4eb5cced7148d8084))

- A router's control authorizer now runs under the router's engine lock,
  one call at a time, where it could run concurrently before. One that
  keeps to its contract (no blocking, no calls into the router) sees no
  difference (#1679). ([9e6c4d4](https://github.com/jscott3201/rusty-bacnet/commit/9e6c4d415970921e671363a3c36129c8dae1afdf))

- **Breaking (Rust API):** `BACnetRouter` runs on the `bacnet-router-core`
  engine. `router_table` re-exports the core's table, with getters on
  `Route`, and `table()` returns a sync `RouterTableGuard` on the live
  table, on `now()`'s clock. A broadcast's relay now queues before its
  local copy (#1679). ([9e6c4d4](https://github.com/jscott3201/rusty-bacnet/commit/9e6c4d415970921e671363a3c36129c8dae1afdf))

- A router's table keeps at most 1,024 reject hold-down records, one per
  network and arrival port, where it kept any number before; a full pool
  gives up its oldest record and counts it in the claim counters'
  `hold_evicted` (#1679). ([9e6c4d4](https://github.com/jscott3201/rusty-bacnet/commit/9e6c4d415970921e671363a3c36129c8dae1afdf))

- **Wire:** `BACnetRouter` stores an I-Could-Be-Router offer only below its
  256-route cap, as it does learned routes, where it stored one past the
  cap before; one the cap turns away counts in `learned_cap_ignored`
  (#1679). ([9e6c4d4](https://github.com/jscott3201/rusty-bacnet/commit/9e6c4d415970921e671363a3c36129c8dae1afdf))

- **Wire:** `BACnetRouter` doesn't pass on a global broadcast whose rewrite
  is longer than 65,556 octets, the largest BVLC message plus the source a
  router adds; it is dropped, logged and counted in `write_failures`. Other
  NPDUs meet their port's limit first (#1665, #1679). ([9e6c4d4](https://github.com/jscott3201/rusty-bacnet/commit/9e6c4d415970921e671363a3c36129c8dae1afdf))

- **Breaking (Rust API):** `BACnetRouter::start` refuses a router without
  ports, with more than 255, or with a port whose own MAC is longer than 18
  octets, which it started before (#1679). ([9e6c4d4](https://github.com/jscott3201/rusty-bacnet/commit/9e6c4d415970921e671363a3c36129c8dae1afdf))

- `BACnetRouter`'s routing table, route search and aging run on Tokio time
  from the router's start instead of the wall clock, so paused-time tests
  drive them, and the aging sweep runs at the engine's own deadlines
  (#1679). ([9e6c4d4](https://github.com/jscott3201/rusty-bacnet/commit/9e6c4d415970921e671363a3c36129c8dae1afdf))

- **Breaking (Rust API):** `ScConnection::hub_max_apdu_length` is now
  `hub_max_npdu_length`, naming what it holds: the hub's Max-NPDU-Length from
  its Connect-Accept (#1679). ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

### Removed

- **Breaking (Rust API):** `bacnet_transport::bip6::encode_bip6_mac` and
  `decode_bip6_mac`: a B/IPv6 address is no longer a MAC, so build and read
  one with `Bip6Address` (#1671). ([f13f8ca](https://github.com/jscott3201/rusty-bacnet/commit/f13f8ca797dd45ec834a8fa40ae7aa0183198ccf))

### Fixed

- Access Point refuses an access event that is neither a named
  BACnetAccessEvent nor a proprietary one from 512 to 65535, through
  `set_access_event`, `report_access_event_local` and Python (#1132). ([56c6b0d](https://github.com/jscott3201/rusty-bacnet/commit/56c6b0de6f1687ce5e9e14c28c56837723984a3c))

- **Wire:** Access User serves Global_Identifier, the required row clients
  write to name a user across devices, and `AccessUserObject` gains
  `set_global_identifier` (#1463). ([56c6b0d](https://github.com/jscott3201/rusty-bacnet/commit/56c6b0de6f1687ce5e9e14c28c56837723984a3c))

- **Breaking (wire):** Color and Color Temperature serve the rows of the
  addendum's tables: Color's Present_Value is writable, Color Temperature
  clamps a written value, the defaults check their ranges, and Status_Flags,
  Event_State, Reliability and Out_Of_Service are gone (#1474). ([f2f3ac9](https://github.com/jscott3201/rusty-bacnet/commit/f2f3ac93137b712ecfc032ef06f50037db5f6b81))

- Python reads return typed single references for Trend Log, Averaging, Event Enrollment, Access Point, Lift and Escalator, preserving optional fields, unset identifiers, exact wire bytes and existing malformed-value fallbacks. ([74fca30](https://github.com/jscott3201/rusty-bacnet/commit/74fca307156ffa7e2583afcab8b0b7e8d1ec501b))

- **Wire:** B/IP drops a datagram whose UDP source is a group address before
  handling its BVLC function, so a BBMD neither registers nor forwards from
  one, and counts it in the new `BipTransport::group_source_drops()` (#1504). ([248c82f](https://github.com/jscott3201/rusty-bacnet/commit/248c82fde8decd15a47fb5e90dd5bc14627a125c))

- **Wire:** The server, client and endpoint ignore a confirmed request whose
  link-layer source is a group address, so no reply or confirmed COV
  notification goes to a group. The server and client count it in the new
  `group_source_request_drops()` (#1504). ([248c82f](https://github.com/jscott3201/rusty-bacnet/commit/248c82fde8decd15a47fb5e90dd5bc14627a125c))

- **Wire:** `BACnetRouter` passes on to a group DADR on a directly
  connected port only an Unconfirmed-Request, and for a B/IP group only at
  the link's own UDP port; it drops anything else, network messages and
  relayed rejects included, counting it in the new `group_dadr_drops()`
  (#1504, #1677). ([248c82f](https://github.com/jscott3201/rusty-bacnet/commit/248c82fde8decd15a47fb5e90dd5bc14627a125c))

- The tasks a `stop()` leaves to settle staged writes and end runs once the
  application lets go of the database now drop it off the runtime when they
  hold its last handle, as a dropped server's own hand-off does (#1513). ([ba8245e](https://github.com/jscott3201/rusty-bacnet/commit/ba8245e1fc12b2c4141d05c9c3fd87a16ea93690))

- **Breaking (Rust API):** `set_life_safety_operation_expected_local` must run inside a Tokio runtime,
  failing and changing nothing outside one; once Operation_Expected changes, its COV notifications go
  out even if the caller is dropped (#1520). ([9872f34](https://github.com/jscott3201/rusty-bacnet/commit/9872f3408e534639604d0452de86b9f764acd91f))

- BACnet/SC: after a failed attempt to return to the primary hub, the next
  attempt waits a full restore interval, and a failover after a long spell on
  the primary no longer sets off a burst of attempts (#1555). ([c87f2c5](https://github.com/jscott3201/rusty-bacnet/commit/c87f2c55a1ef6c66aac6ee7ea92c622619c50ee0))

- A server dropped while a DeviceCommunicationControl request or the DCC
  timer's expiry held the timer's slot now cancels the timer before letting
  go of the database, so with Audit reporting the timer no longer keeps the
  objects alive until it runs out (#1560). ([ba8245e](https://github.com/jscott3201/rusty-bacnet/commit/ba8245e1fc12b2c4141d05c9c3fd87a16ea93690))

- Every endpoint session holder of the object database (the session, the
  server role's responder, the source Audit runtime and the Number task) now
  lets go of it off the runtime, so whichever goes last, durable objects'
  final saves don't hold a Tokio worker (#1561). ([4cbe830](https://github.com/jscott3201/rusty-bacnet/commit/4cbe8305cf16e1ca0fbab21ea61e5276df5aef21))

- **Wire:** Accepted WARMSTART and COLDSTART requests end DISABLE_INITIATION immediately, cancel its expiry timer and resume queued COV notifications, even if the reply later fails (#1567). ([7d4f2fb](https://github.com/jscott3201/rusty-bacnet/commit/7d4f2fb1a008b32c19a6f87abf07be6dbf72f171))

- BACnet/SC: primary restore dials and Connect handshakes no longer block
  traffic or heartbeat processing on the active failover hub. Stop, drop and
  loss of that connection cancel the pending restore; completed candidates
  cannot replace a connection that has started shutting down (#1575). ([e820fc7](https://github.com/jscott3201/rusty-bacnet/commit/e820fc7cbc10c20afc4f60e1daeac08330459ae0))

- Server reassembly and synchronized Device clocks share the runtime clock,
  making paused-time tests independent of runner stalls (#1576). ([b5474df](https://github.com/jscott3201/rusty-bacnet/commit/b5474df7658809a4788510a2c73bdf665f527101))

- Endpoint shutdown waits for queued durable saves and abandoned-write corrections before completing, including after cancellation and retry (#1581). Completion reports finished attempts, not storage success. ([047a681](https://github.com/jscott3201/rusty-bacnet/commit/047a681f0ffc805af0396c971111546dd3fd3761))

- **Wire:** Full servers share a configurable segment timeout with their Device declaration, reclaim quiet requests, and report local no-progress expiry. Narrow endpoints reject unsupported segmentation declarations (#1593). ([a321f74](https://github.com/jscott3201/rusty-bacnet/commit/a321f746cc5a5979a1779655d7e54e88b35dcb48))

- **Wire:** The MS/TP transport runs the Clause 9 master core: maintenance
  polls every 50 token passes, the wait states' handling of unexpected
  and invalid frames, turnaround before each frame, per-station generation
  slots, delivered broadcast requests, and dropped frames skipped whole
  (#1608, #1609). ([3d76be6](https://github.com/jscott3201/rusty-bacnet/commit/3d76be6c22a41d6fee4c8328f1f5b7d34457139f))

- **Wire:** A B/IP node no longer sends a NAK to a source no reply can
  reach (the unspecified address, port 0 or its own address), as B/IPv6
  already did (#1622). ([8a5bd45](https://github.com/jscott3201/rusty-bacnet/commit/8a5bd4584deba17a50ee5efde0d6e1530dd6effa))

- **Wire:** a BBMD rebroadcasts a peer's Forwarded-NPDU on its subnet when
  its own BDT row is two-hop and the datagram came by unicast, as Annex J.4.5
  says, not by the sender's row; never for a peer on its own subnet at its own
  port (#1623). ([7ac93a6](https://github.com/jscott3201/rusty-bacnet/commit/7ac93a65a14b8f45e59bfac01652936f6b7129f1))

- **Wire:** A B/IPv6 node now NAKs the three requests only a BBMD serves
  (foreign-device registration, FDT entry deletion and broadcast
  distribution), and answers a BBMD's Forwarded-Address-Resolution for its
  VMAC, so address resolution across BBMDs reaches it. Both are rate-limited
  (#1632). ([2f0772c](https://github.com/jscott3201/rusty-bacnet/commit/2f0772c3122f172b2c73e992ecac829d00b2d9a0))

- A full B/IPv6 VMAC table evicts the peer heard from least recently instead
  of ignoring new peers and never learns this node's own VMAC; frames from
  another node using that VMAC, and NPDUs from a source no reply could reach,
  are dropped and counted (#1637). ([b412923](https://github.com/jscott3201/rusty-bacnet/commit/b41292375d9432f7ab05296a3abb7cea2cb0b439))

- **Wire:** A B/IPv6 node now NAKs a malformed foreign-device registration,
  FDT entry deletion or broadcast distribution as it does a well-formed one,
  under the same rules and rate limit, as B/IP does (#1638). ([4a97626](https://github.com/jscott3201/rusty-bacnet/commit/4a97626191a7709438a70880372fb974e8cbebef))

- **Wire:** MS/TP: with a successor above Max_Master, a station's
  maintenance polls end before they reach its own address instead of
  polling itself, and when that successor fails, the search for a new one
  starts from the address after it, modulo Max_Master + 1, not from 0
  (#1640). ([f27b4de](https://github.com/jscott3201/rusty-bacnet/commit/f27b4de4d6d45ac857ebf66c332c1f261f9a1966))

- **MS/TP transport:** a port with no drain, such as `TokioSerialPort` on
  Windows, no longer reports a frame finished before its last octet can have
  left: its wire time now counts `MstpConfig::transmit_latency_pad` on top,
  4 ms by default on Windows for a USB adapter (#1654). ([24ffae0](https://github.com/jscott3201/rusty-bacnet/commit/24ffae06a245bdf7dfdd4335c67eb9f3bb92df99))

- The MS/TP examples in `docs/rust-api.md` build `MstpTransport` from an
  `MstpConfig`, and the `serial` rustdoc build on macOS and the `ethernet`
  clippy build on aarch64 Linux are warning-free (#1657). ([c195838](https://github.com/jscott3201/rusty-bacnet/commit/c195838818232ab70aa312c0c2a6ef34194445fb))

- **Wire:** `BACnetRouter` answers an NPDU too long for the port it would
  leave by with reject reason 4 to its source, counted in `egress_too_long`.
  That port's send used to fail it, with a warning, and the source heard
  nothing. A global broadcast skips such a port, with no reject (#1665). ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

- **Wire:** `BACnetRouter` no longer passes on, with a hop count of 0, an
  NPDU for another router or a global broadcast that arrives with 1; it
  counts it in `hop_count_drops`, still taking the broadcast itself. Delivery
  onto an attached network is unchanged (#1679). ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

- **Wire:** `BACnetRouter` delivers an APDU addressed to its own MAC on any
  of its networks to its local receiver. One for its address on another of
  its networks used to go out on that network's wire, to the router itself
  (#1679). ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

- **Wire:** `BACnetRouter` answers an unscoped Who-Is-Router-To-Network
  without the networks it holds as unreachable, keeping busy ones, and lists
  the rest in ascending order (#1679). ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

- **Wire:** `BACnetRouter` no longer removes a learned route when a reject
  with a reason other than 1 or 2 arrives for its network, so a reason-4
  reject can't erase a good route; the claim counters' new `reject_kept`
  counts it, and the reject is still passed on (#1679). ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

- **Wire:** At startup `BACnetRouter` broadcasts a Network-Number-Is on each
  port, giving the port's configured network number, before its
  I-Am-Router-To-Network; a one-port router now sends that one message
  (#1679). ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

- **Wire:** `BACnetRouter` sends nothing for any Who-Is-Router-To-Network
  naming a network it reaches through the port the request came in on, which
  the router on that network answers; it used to relay it to its other ports
  (#1679). ([050a027](https://github.com/jscott3201/rusty-bacnet/commit/050a02770f27079161901e5774cfd7730bf90499))

## [0.12.0] - 2026-10-05

### Release highlights

This pre-1.0 release breaks Rust, Python and CLI APIs and changes some
on-the-wire behaviour. Before moving a v0.11.0 integration, read the
[upgrade guide](https://jscott3201.github.io/rusty-bacnet/project/upgrading/),
which groups what changes by area; the migration notes below give the exact
replacements. Conformance remains partial, and this release is not a
full-conformance or BTL certification claim.

- Objects do more of their own work: Command and Channel run their actions
  and member writes, in other devices too; the server executes WriteGroup;
  Lighting Output carries out fades, ramps, steps and warnings; Trend Log
  Multiple polls its members; and the Notification Forwarder is new.
- Event notifications reach a Device recipient the server holds no binding
  for through a targeted Who-Is, and the Device serves the bindings it holds
  in Device_Address_Binding.
- Access control, life safety, Schedule and log objects serve many more of
  their standard properties. Notification Class, Notification Forwarder and
  Access Rights can keep what peers write across a restart, saved off the
  database lock.
- Python reads constructed values typed, and its value and enumeration
  classes copy and pickle.
- Releases are built natively for Linux (x86_64, aarch64), macOS (arm64,
  Intel) and Windows. The Linux CLI needs glibc 2.17 and no libpcap, wheels
  cover CPython 3.11 to 3.14, and `bacnet-endpoint` and `bacnet-cli` are new
  on crates.io; see the
  [installation page](https://jscott3201.github.io/rusty-bacnet/start/installation/).
- The terminal UI (`bacnet tui`) stays behind the opt-in `tui` feature until
  0.13.0.

### Migration notes

- **Audit queries (#345):** Rust callers pass
  `BACnetSuccessFilter::{ALL, SUCCESSES_ONLY, FAILURES_ONLY}` and
  `Option<u64>` cursors. Python callers pass `successful_actions_only` as 0, 1
  or 2 instead of a bool: 1 for the old `True` and 0 for the old `False`.

- **SC TLS (Rust API, #513):** build hub TLS with `ScHubTlsConfig::from_der`
  for `ScHub::start`, and node TLS with `ScNodeTlsConfig` for
  `TlsWebSocket::connect` and the builders' `tls_config`, from owned CA, chain
  and key DER. See the [hub](docs/rust-api.md#bacnetsc-hub) and
  [node](docs/rust-api.md#strict-local-node-tls-configuration) migration
  notes.

- **SC device UUID (#517):** pass a nonzero 16-byte UUID to the `ScHub`
  startup APIs, `ScServerBuilder::device_uuid` and
  `ScTransport::with_device_uuid`, or `sc_device_uuid` and `device_uuid` in
  Python. Generate it before deployment, store it durably and reuse it; see
  the [Python](docs/python-api.md#sc-device-uuid-migration) and
  [Rust](docs/rust-api.md#sc-device-uuid-migration) migration notes.

- **DCC policy (Rust API, #522):** exhaustive `ServerConfig` literals need
  `dcc_disable_rate_limit: None` and `dcc_source_restriction: None`.

- **Custom transports (Rust API, #693):** implement
  `local_receive_apdu_capacity()`, the largest APDU the link accepts, and
  rename `max_apdu_length()` to `egress_apdu_limit()`; a wrapping transport
  delegates both. A `ReceivedNpdu` literal sets
  `provenance: TransportProvenance::unverified()` and `direct_response: None`.
  See [local receive capacity](docs/rust-api.md#local-receive-capacity-and-outgoing-limits). ([df016bb](https://github.com/jscott3201/rusty-bacnet/commit/df016bb551d99c88bd42b96cb6bca8ec75651045))

- **ObjectDatabase (Rust API, #728):** `ObjectDatabase::remove` returns
  `Result`.

- **Intrinsic reporting (Rust API, #746):** custom objects implement the
  evaluate and tick proposal hooks and `commit_event_transition_internal`
  instead of using `impl_intrinsic_reporting!` and
  `intrinsic_reporting_requires_atomic_commit`.

- **LifeSafetyOperation (Rust API, #752):** custom objects return
  `LifeSafetyOperationOutcome` from `apply_life_safety_operation`, listing the
  properties they changed for COV, and drop the `_detailed` hook.

- **Command sources (#824):** Rust local writes take a `LocalCommandSource`,
  and Python local writes the keyword `source_object`. `write_property_from`
  carries a network source, and the unsourced Analog Value setter is gone.

- **ObjectIdentifier (#847):** replace `ObjectIdentifier::new_unchecked` with
  `new` or `new_addressable`. Python raises `ValueError` for an oversized
  object type.

- **Builders (Rust API, #873):** replace `BACnetClient::builder()` and
  `BACnetServer::builder()` with `bip_builder()`.

- **Colour property identifiers (#887, Rust and Python API):** the
  `PropertyIdentifier` constants `DEFAULT_COLOR`, `DEFAULT_COLOR_TEMPERATURE` and
  `COLOR_COMMAND` keep their names but change value, to 4194330, 4194331 and 4194334
  (in Python, `PropertyIdentifier.COLOR_COMMAND.to_raw()` was 508). Use the
  constants, not 508 to 510, which name Network Port properties. ([97baf49](https://github.com/jscott3201/rusty-bacnet/commit/97baf4921afafc2ae9018a0dd68706de4e879bcd))

- **Parameter structs (Rust API, #902):** build
  `AnyTransport::Bip(Box::new(..))`, pass a `CovPropertySubscription` to
  `subscribe_cov_property` and a `RoutedTarget` to
  `send_apdu_routed_with_data_attributes`.

- **VT, WriteGroup and device identity services (#912):** `VTOpenRequest`
  needs a local session ID and a `VTClass`, WriteGroup takes `u16` channels
  and a `NonZeroU32` group number, and `WhoAmIRequest` the vendor ID, model
  name and serial number. Python's `vt_open`, `write_group` and `who_am_i`
  take the same. ([5ffc8a1](https://github.com/jscott3201/rusty-bacnet/commit/5ffc8a1a00c718762246839cba088b8c813d7f6e))

- **Typed alarm values (#914, #930, #932):** replace raw integers with the
  `bacnet-types` enumerations (`EventState`, `Reliability`, `LifeSafetyState`
  and so on) and bit strings (`StatusFlags`, `EventTransitionBits`,
  `DaysOfWeek`), and the objects' `LimitEnable` with
  `bacnet_types::bitstring::LimitEnable`. Python's `acknowledge_alarm`,
  `add_event_enrollment` and `get_enrollment_summary` take enum values. ([ca35afc](https://github.com/jscott3201/rusty-bacnet/commit/ca35afcde79727fce0176fc562e280d93134904d))

- **Wildcard BBMD (#952, #937):** a B/IP BBMD bound to `0.0.0.0` fails
  `start()` unless exactly one BDT row names a local address at the bound port
  or the default-route address is usable, and a loaded persisted BDT decides
  alone. Bind the interface address to avoid this; see the
  [BBMD section](docs/rust-api.md#bbmd).

- **Transport accessors (Rust API, #956):** add an
  `Error::UnsupportedTransport` arm to exhaustive matches. Read SC link state
  with `connection_state_changes()` instead of `ScTransport::connection()`,
  and MS/TP counts with `diagnostics()` instead of `node_state()`. ([5e9e676](https://github.com/jscott3201/rusty-bacnet/commit/5e9e6763b3224ff7dfc2e19ad7a6c9a132587a3a))

- **Schedule codecs (Rust API, #996):** import the calendar and schedule
  codecs from `bacnet_encoding::constructed`; `bacnet_services::schedule` and
  `BACnetDateRange::encode` and `decode` are gone. ([107e9fa](https://github.com/jscott3201/rusty-bacnet/commit/107e9fa5fe54d0c990083ac264b833b06672833f))

- **Python panics (#1002):** a Rust panic in an async method now raises PyO3's
  `PanicException` instead of `pyo3_async_runtimes.RustPanic`. It derives from
  `BaseException`, so `except Exception` no longer catches it. ([52bfdeb](https://github.com/jscott3201/rusty-bacnet/commit/52bfdeb3b6a76c2b953ff8bbfe7a7155ceb76dad))

- **Calendar and Schedule (Rust API, #1029, #845):** Calendar's
  `set_present_value` is gone and `add_date_entry` returns `Result`.
  `BACnetTimeValue::value` is a primitive `PropertyValue`. `tick_schedule`
  takes the date, the time and a Calendar resolver, not the weekday, hour and
  minute, and returns `Option<ScheduleWrite>`, whose `references` keep their
  array index, not a value with `(ObjectIdentifier, u32)` pairs. The Schedule
  setters and the `bacnet-encoding` schedule encoders return `Result`. ([5dc2537](https://github.com/jscott3201/rusty-bacnet/commit/5dc2537d6cd70588f76f74e85bfd459c94cf1f55))

- **Structured errors (Rust API, #1047, #1048):** `Error` gains
  `Structured { class, code, detail }`, and `TsmResponse::Error` gains
  `detail`. Some list-write refusals now return `Error::Structured` where they
  returned `Error::Protocol`, so match both for the class and code. ([0f43456](https://github.com/jscott3201/rusty-bacnet/commit/0f43456afa2ae49d066aa2875d2db1524e0e4966))

- **Access Credential and Access Door (Rust API, #1073, #979):**
  Credential_Status is read-only now; raise disable reasons with
  `add_disable_reason`. Set Assigned_Access_Rights and Authentication_Factors
  with `set_assigned_access_rights` and `set_authentication_factors`, and
  build `BACnetAssignedAccessRights` with a `BACnetDeviceObjectReference`.
  `AccessDoorObject::set_relinquish_default` takes a `DoorValue`. ([42e4528](https://github.com/jscott3201/rusty-bacnet/commit/42e45288181d8fa383c5b41fce6de387bdb034a1))

- **Schedule references (Rust API, #1088):**
  `ScheduleObject::add_object_property_reference` returns `Result`. A wrapper
  that forwards every trait method needs the new `take_owed_schedule_writes`
  and `complete_schedule_write` hooks. ([7762130](https://github.com/jscott3201/rusty-bacnet/commit/77621307d247d88a91dcb0478a844ffd54bcf880))

- `RangeSpec` reference index and sequence, `ReadRangeAck::first_sequence_number`
  and `LogRecordIdentity::sequence_number` are now `u64`; widen any code that
  builds or matches them (#1092). ([e49a6f3](https://github.com/jscott3201/rusty-bacnet/commit/e49a6f35072009ee10dd2333a262039b41225c02))

- **Recipient_List (Rust API, #1098, #1125):** read the list with
  `recipient_list()`, since the field is private, and handle the `Result` from
  `add_destination`. A local write takes only the framed BACnetLIST in
  `PropertyValue::ApplicationData`; write empty application data to clear it. ([2caee31](https://github.com/jscott3201/rusty-bacnet/commit/2caee311979e4311fd7f87d4e09bee815dee50ac))

- **Global Group (Rust API, #1107):** `GlobalGroupObject::present_value` is a
  `Vec<AccessResult>` holding, by member position, the value or error each
  member's read produced. ([0980c10](https://github.com/jscott3201/rusty-bacnet/commit/0980c10774260915fc65845d99e8fa05b07fee5f))

- **`BACnetObject::cov_increment` returns `Option<f64>` (#1111):** an object
  that overrides it changes the signature and returns
  `Some(f64::from(increment))`; `CovSubscriptionTable::should_notify` takes
  an `Option<f64>` increment too. ([d81bcfa](https://github.com/jscott3201/rusty-bacnet/commit/d81bcfa04d6669bb474a8b0503e83ceecfcccee5))

- `BACnetShedLevel` percent and level hold `u64`, and
  `LoadControlObject::set_requested_shed_level` and `set_actual_shed_level`
  return `Result` (#1133). ([0debbca](https://github.com/jscott3201/rusty-bacnet/commit/0debbcadb03353f5b065c76b9207f97219248d33))

- **Group (Rust API, #1134):** `GroupObject::add_member` takes a
  `ReadAccessSpecification` and returns `Result`. `PropertyReference` and
  `ReadAccessSpecification` moved to `bacnet_types::constructed`, with their
  codecs in `bacnet_encoding::constructed`; update imports. ([9217089](https://github.com/jscott3201/rusty-bacnet/commit/9217089a8c6dd561c5dcb096738f3d58a8fb42c1))

- **Structured View and Command (Rust API, #1135):**
  `StructuredViewObject::subordinate_list` holds `BACnetDeviceObjectReference`
  values (an `ObjectIdentifier` still converts), and
  `CommandObject::set_action` takes `Vec<BACnetActionList>` and returns
  `Result`. ([b7f1209](https://github.com/jscott3201/rusty-bacnet/commit/b7f12093227a886113ca8d63eb6f488a65e185cb))

- **Reference setters (Rust API, #1182, #1234):** the Life Safety `add_member`
  and `add_zone_member` take a `BACnetDeviceObjectReference` (an
  `ObjectIdentifier` converts), and they, `set_log_device_object_property` and
  `add_property_reference` return `Result`; handle it. A single reference now
  reads as `PropertyValue::ApplicationData`, and the Trend Log Multiple array
  and Life Safety lists as a `List` of them. ([11c55eb](https://github.com/jscott3201/rusty-bacnet/commit/11c55eb65924f8de11ace8c20cf57f330dfbb451))

- `TrendLogMultipleObject::add_record` and `records()` use
  `BACnetLogMultipleRecord` (one `LogValue` per member) instead of
  `BACnetLogRecord`; object wrappers forward the new
  `BACnetObject::add_trend_multiple_record` hook (#1203). ([eb86197](https://github.com/jscott3201/rusty-bacnet/commit/eb8619781f2917baa381a61d65fd671dc76bf987))

- **Breaking:** `BACnetRouter::start` takes a `RouterOptions` and returns a
  `StartedRouter` (#1220). Replace `start(ports)` with
  `start(ports, RouterOptions::new())` and take `router` and `apdus` from the
  result. ([ff7ba6b](https://github.com/jscott3201/rusty-bacnet/commit/ff7ba6b9ad49359a00b46453334c83a8fd7dafb0))

- **ReceivedApdu (Rust API, #1225):** `bacnet_network::layer::ReceivedApdu` has a new
  `global_broadcast` field. Code that builds one with a struct literal adds
  `global_broadcast: false`, or `true` for an NPDU sent to DNET 65535. ([fafc1dd](https://github.com/jscott3201/rusty-bacnet/commit/fafc1ddf07b6f4171f219274d1e2b5ae5c08c529))

- `EventLogObject` stores `BACnetEventLogRecord`; log statuses are `LogStatus`, Trend Log
  `status_flags` is `Option<StatusFlags>`, and INTEGER/ENUMERATED log values are `i64`/`u64`.
  Read records through `records()` or ReadRange; wrappers forward `log_buffer_internal`, whose
  `encode_record` returns nothing (#1233, #1237). ([e1d1d0d](https://github.com/jscott3201/rusty-bacnet/commit/e1d1d0d35367438d4da43b1e6bf76e0240cf95af))

- 0.11.0 Audit Log snapshots are converted automatically on first load and saved as schema v3.
  The Python `log_status` int keeps 1 = log-disabled, 2 = buffer-purged, 4 = log-interrupted
  (#1233). ([e1d1d0d](https://github.com/jscott3201/rusty-bacnet/commit/e1d1d0d35367438d4da43b1e6bf76e0240cf95af))

- **Trend Log Multiple (Rust API, #1235):** `set_logging_type` takes a
  `LoggingType` and returns `Result`; handle the VALUE_OUT_OF_RANGE a COV
  value now gets. `TrendLogObject::set_logging_type` takes a `LoggingType`
  too. Object wrappers forward the new
  `BACnetObject::refresh_log_window_internal` hook. ([72c1770](https://github.com/jscott3201/rusty-bacnet/commit/72c17700434f51678eab44474bc41bbbe4e5f7e6))

- **Audit Log persistence (Rust API, #1270):** custom Audit Log persistence
  runs on a plain `std` thread with no Tokio context, and a panic there fails
  the save. ([1d3eb21](https://github.com/jscott3201/rusty-bacnet/commit/1d3eb211c7700a20b59320ddf968c4fe8c269744))

- **Server (wire, #1257):** the server no longer answers a confirmed request sent by broadcast or
  multicast. A client that relied on that must address the device directly, by unicast or a routed
  DNET/DADR. ([76b2b84](https://github.com/jscott3201/rusty-bacnet/commit/76b2b84f0d75ce1d0d2b7a17713c10dbfaf5a945))

- **Lighting Output Lighting_Command (#1263):** a read returns
  `PropertyValue::ApplicationData` (Python `application_data`) holding the encoded
  command, and a write takes that encoding instead of an octet string. Build it with
  `bacnet_encoding::constructed::encode_lighting_command`, or set it with
  `LightingOutputObject::set_lighting_command`. A new object reads operation NONE,
  which can't be written back. ([91ce62a](https://github.com/jscott3201/rusty-bacnet/commit/91ce62a13f533db07b8a6c5586c2facf75edeb03))

- **Event notification codecs (Rust API, #1276):** `EventNotificationRequest`,
  `NotificationParameters` and `BACnetPropertyValue` lose their `encode` and
  `decode` methods; call `encode_event_notification`,
  `decode_event_notification`, `encode_notification_parameters`,
  `decode_notification_parameters`, `encode_bacnet_property_value` or
  `decode_bacnet_property_value` in `bacnet_encoding::constructed`. Build an
  Event Log notification record from the typed request, not its bytes. ([ea05d58](https://github.com/jscott3201/rusty-bacnet/commit/ea05d5890885085fd54f7e3e3f6a0d186434fda2))

- **Structured View (Rust API, #1285):**
  `StructuredViewObject::add_subordinate` returns `Result`, and the Structured
  View subordinate fields are private: replace them with `set_subordinates`
  and read them with `subordinates()`. ([9cd82bc](https://github.com/jscott3201/rusty-bacnet/commit/9cd82bc9c4126d5fa0953099a9fa5fdd898e52c2))

- **Python reads and local writes (#1296, #1297):** a whole array or list (such
  as Object_List or Priority_Array) is a `list` even with one element, a
  constructed value is `application_data` bytes unless it is one of the typed
  reads listed under #1310, #1344 and #1345, and an empty value is
  `PropertyValue.list([])`. `BACnetServer.read_property` and
  `write_property_local` raise `BacnetProtocolError` as network requests do: a
  missing object is UNKNOWN_OBJECT, not `RuntimeError`. ([ce572cf](https://github.com/jscott3201/rusty-bacnet/commit/ce572cf812e35750d255bfc885eb5ebdfe364548))

- **Device reference setters (Rust API, #1308):**
  `EventEnrollmentObject::set_object_property_reference` returns `Result`;
  `GlobalGroupObject::group_members` is private, so set it with
  `set_group_members` or `add_group_member` (both `Result`) and read it with
  `group_members()`. ([7ade5e3](https://github.com/jscott3201/rusty-bacnet/commit/7ade5e36df847e9d7909ff6d4b9d7615824cd0f4))

- **Python typed reads (#1310):** Recipient_List, List_Of_Group_Members,
  Group Present_Value, Action, Door_Members, Access_Doors, Target_References,
  Supported_Formats and Stages read as typed elements in the typed write's
  form. A 0.11.0 local read gave the stored form (`application_data` octets
  for Recipient_List, a flat list for the others) and a client read only the
  first application-tagged value; compare against the typed form. Writing
  back is unchanged. ([e04ef28](https://github.com/jscott3201/rusty-bacnet/commit/e04ef2883cafe4f8b1a3958a3b5395928723a183))

- **Loop and Pulse Converter references (#1312):** a read returns
  `PropertyValue::ApplicationData` (Python `application_data`) holding the encoded
  reference, and a write takes that encoding; decode it with
  `bacnet_encoding::constructed::decode_object_property_reference`, or
  `decode_setpoint_reference` for Setpoint_Reference. Clear a reference by writing
  one to instance 4194303, or Setpoint_Reference with the empty value; Null changes
  nothing, and an empty [0] frame or unframed members are refused. ([808e0c2](https://github.com/jscott3201/rusty-bacnet/commit/808e0c2903b79898c17009d9f583c1986c248fe0))

- **Access Rights (Rust API, #1316):** `BACnetAccessRule` takes the Clause 21
  shape: the specifiers are `AccessRuleTimeRangeSpecifier` and
  `AccessRuleLocationSpecifier`, and the time range is a
  `BACnetDeviceObjectPropertyReference`. `BACnetAccessRule::new` builds one
  from optional references. ([2323bf7](https://github.com/jscott3201/rusty-bacnet/commit/2323bf7cfd07a888ebf64c1272cec84657c1e642))

- Code that matched `CovAckResult::Error` matches `CovAckResult::Error(_)`, or binds the `Refusal` to read what the peer answered (#1323). ([0863c0f](https://github.com/jscott3201/rusty-bacnet/commit/0863c0f590582684016b70b3ff1f89442509b2a5))

- **Event_Algorithm_Inhibit (Rust API, #1329):** `BACnetObject` gains the
  hidden hooks `event_algorithm_inhibit_reference_internal` and
  `follow_event_algorithm_inhibit_internal`, and `ObjectDatabase` gains
  `follow_event_algorithm_inhibit`, which the bundled server calls before it
  evaluates an object. A wrapper object that forwards its hooks forwards
  both; a custom intrinsic reporter can serve the rows by answering them. ([d63feb9](https://github.com/jscott3201/rusty-bacnet/commit/d63feb908613f0550d858a19bef70a25ebc67796))

- **Confirmed answers (Rust API, #1342):** `bacnet_server::server::CovAckResult`
  has a `Data(Bytes)` variant, the service data of a ComplexAck answering a
  read the server sent, and is no longer `Copy`; add an arm for it where you
  match the enum, and clone where you copied it. ([cbe62f3](https://github.com/jscott3201/rusty-bacnet/commit/cbe62f311b478671b7cafadb789affb2fbf238c9))

- **Python typed access reads (#1344):** compare reads of Entry_Points,
  Exit_Points and Credentials with `ObjectIdentifier` or `(device, object)`
  values tagged `device_object_reference`, not 0.11.0's plain object
  identifiers; writing a read value back is unchanged. ([b352d84](https://github.com/jscott3201/rusty-bacnet/commit/b352d8488073935271ce2b62a9f21029b6c211f5))

- **Python typed constructed reads (#1345):** reads of the properties in
  [the typed constructed values table](docs/python-api.md#typed-constructed-values)
  return the forms it gives (mappings, tuples, `BACnetTimeStamp`) instead of
  0.11.0's octets or flat lists, so a read that gave
  `PropertyValue.application_data` no longer equals it; writing a read value
  back sends the same octets. ([b352d84](https://github.com/jscott3201/rusty-bacnet/commit/b352d8488073935271ce2b62a9f21029b6c211f5))

- **Trend Log (Rust API, #1354):** `TrendLogObject::set_logging_type`
  returns `Result`; handle the OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED a COV
  value gets until COV acquisition lands (#1480). To stop a polled Trend Log,
  clear Enable or make it TRIGGERED: writing its Log_Interval from nonzero to
  zero is refused the same way. ([1be8248](https://github.com/jscott3201/rusty-bacnet/commit/1be824832f0d675a17f3f3cf9846eb230287c57b))

- **Python integer range errors (#1360):** any integer argument outside the
  type of the field it fills raises `OverflowError`, as a parameter, a tuple
  member or a mapping value; catch it where you caught `ValueError` or
  `BacnetProtocolError` for, say, `BACnetTimeStamp.sequence_number(65536)`, a
  Destination `process_identifier` past 2**32 - 1, a channel number past
  65535 or a mapping's negative array index. Values that fit but BACnet
  refuses still raise `ValueError` or `BacnetProtocolError`. ([b352d84](https://github.com/jscott3201/rusty-bacnet/commit/b352d8488073935271ce2b62a9f21029b6c211f5))

- **Local writes (Rust API, #1367):** await `write_local`, `write_local_encoded` and the `*_local`
  setters inside a Tokio runtime. Polled by another executor, they now fail with `Error::Encoding`
  before anything is written. ([aef70c4](https://github.com/jscott3201/rusty-bacnet/commit/aef70c43149af99d5c3dcc3d36d5ccc3313f7eb1))

- **bacnet-encoding (Rust API, #1374):** `tags::decode_optional_context` is
  removed. Peek with `constructed::tagged::next_is_context`, then read the
  member with `decode_ctx_primitive` or a typed reader, or wrap one in
  `decode_optional_ctx`. ([d682790](https://github.com/jscott3201/rusty-bacnet/commit/d68279070d0a21da717d84f10db7854b59a2f10b))

- **Color and Color Temperature Color_Command (#1386):** a read returns
  `PropertyValue::ApplicationData` holding the encoded command, and a write takes
  that encoding instead of an octet string. Build it with
  `bacnet_encoding::constructed::encode_color_command`, or set it with
  `set_color_command` on `ColorObject` or `ColorTemperatureObject`. A new object
  reads operation NONE, which can't be written back. ([97baf49](https://github.com/jscott3201/rusty-bacnet/commit/97baf4921afafc2ae9018a0dd68706de4e879bcd))

- **I-Am announcements under DCC (Rust API, #1388):**
  `BACnetServer::broadcast_i_am()` and `IAmBroadcaster::broadcast_i_am()`
  return `Error::Protocol` with `SERVICES` / `COMMUNICATION_DISABLED` while a
  remote DeviceCommunicationControl restricts initiation. An announce loop
  that unwraps the result must treat that error as a skipped announcement. ([cd9c650](https://github.com/jscott3201/rusty-bacnet/commit/cd9c650d1042f0aeb9501c94785e821a545a1dc3))

- **DCC state (Rust API, #1399):** `BACnetServer::comm_state()` returns
  `bacnet_server::server::DccState`. Compare with `DccState::Enable` or
  `DccState::DisableInitiation`, call `initiation_restricted()`, or take
  `EnableDisable::from(state).to_raw()` where the old 0 or 2 is needed; that
  is a `u32`, where the old getter returned a `u8`. ([e9472a8](https://github.com/jscott3201/rusty-bacnet/commit/e9472a845f846dbb32285fdfbbc8e352d59dcac5))

- **Server drop (Rust API, #1270, #1409):** durable saves now finish on a writer thread, so storage
  may still change after a `BACnetServer` dropped without `stop()` is gone. Call `stop().await`
  before dropping a server and building another on the same storage. ([9a24975](https://github.com/jscott3201/rusty-bacnet/commit/9a24975c693bb99f132fedcf73fe8474cbbb8263))

- **Unset references (wire and Python API, #1417):** Controlled_Variable_Reference,
  Manipulated_Variable_Reference, Input_Reference, a Trend Log's
  Log_DeviceObjectProperty and Object_Property_Reference no longer read NULL
  while unset. Treat a reference whose object or Device instance is 4194303 as
  unset, and clear one by writing such a reference, not NULL; clear
  Fault_Parameters with its context-tagged `none` choice. ([5555911](https://github.com/jscott3201/rusty-bacnet/commit/55559112ff4daadbb7570f8c29d3839ab53750a2))

- **DCC handler (Rust API, #1430):**
  `bacnet_server::handlers::handle_device_communication_control` is removed.
  Let a `BACnetServer` answer DeviceCommunicationControl under its `DccPolicy`
  and `dcc_password`, and read the state with `BACnetServer::comm_state()`, a
  `DccState`. A custom dispatcher decodes the request with
  `bacnet_services::device_mgmt::DeviceCommunicationControlRequest::decode`
  and applies its own checks. ([eeb9dd9](https://github.com/jscott3201/rusty-bacnet/commit/eeb9dd9c7fe2f666423d82a378a42592352367f1))

- **DCC state (Python API, #1431):** compare `await server.comm_state()` with
  `EnableDisable.ENABLE` or `EnableDisable.DISABLE_INITIATION`. The result
  never equals 0 or 2 and is truthy in both states, so
  `if await server.comm_state():` no longer tells them apart. Call
  `.to_raw()` where the number is needed. ([eeb9dd9](https://github.com/jscott3201/rusty-bacnet/commit/eeb9dd9c7fe2f666423d82a378a42592352367f1))

- **Multi-state objects (Rust API, #1443):** Number_Of_States rows carry the
  new `PropertyWriteCapability::Through(STATE_TEXT)`, which doesn't count as
  writable; the PICS row carries `PropertySupport::written_through`. ([d63feb9](https://github.com/jscott3201/rusty-bacnet/commit/d63feb908613f0550d858a19bef70a25ebc67796))

- **Decoding errors (Rust API, #1446):** add `..` to patterns on
  `Error::Decoding { offset, message }`, or bind `kind`, and build one with
  `Error::decoding` or a kind's constructor (`invalid_tag`, `missing`,
  `trailing`, `out_of_range`, `overflow`) rather than a struct literal. Match
  `kind: DecodingKind::InvalidTag` where you matched `Error::InvalidTag`, and
  turn a request's decode error into its Reject with
  `Error::into_request_reject`. ([d54b143](https://github.com/jscott3201/rusty-bacnet/commit/d54b143114dbc71de28731df2362893a34824393))

- **Answer matching (Rust API, #1465):** `CanonicalPeer::from_source` takes the
  known local network number as a third argument (`None` keeps the old
  matching). ([520abe7](https://github.com/jscott3201/rusty-bacnet/commit/520abe781edc7613dfb2a38e0c8a20e2b31d6cdd))

- **Broadcast sends (Rust API, #1479):** send a remote network's broadcast
  with `NetworkLayer::broadcast_to_network`, not
  `send_apdu_routed_via_local_broadcast` with an empty `dest_mac`. Send a
  confirmed request, an acknowledgement, an Error, a Reject or an Abort to
  one device: the broadcast sends and a routed send with no DADR refuse it,
  and so do confirmed requests from `BACnetClient`, the endpoint and Python
  to any group address, all before anything is sent. ([5906270](https://github.com/jscott3201/rusty-bacnet/commit/5906270d083661dee9943b7c7302a5875533e1dd))

- **Who-Is and Who-Has ranges (Rust API, #1483):** `WhoIsRequest::range(low,
  high)` is gone. Write `range: None` or
  `range: Some(DeviceInstanceRange::new(low, high)?)` in `WhoIsRequest` and
  `WhoHasRequest`, and pass that one value to `BACnetClient::who_is`,
  `who_is_directed`, `who_is_network` and `who_has`. `single(n)` and
  `from_limits` return a `Result`; `device(oid)` cannot fail. Python callers
  pass both limits or neither. ([5906270](https://github.com/jscott3201/rusty-bacnet/commit/5906270d083661dee9943b7c7302a5875533e1dd))

- **Property metadata (Rust API, #1485):**
  `PropertyPresenceCondition::IntrinsicReporting` is split into
  `IntrinsicReportingRequired`, which `PropertyMetadata::is_required` counts,
  and `IntrinsicReportingOptional`; a custom object's rows pick the one its
  table's footnotes give. ([d63feb9](https://github.com/jscott3201/rusty-bacnet/commit/d63feb908613f0550d858a19bef70a25ebc67796))

- **Accumulator Scale and Prescale (#1487):** a client decoding the old
  application-tagged Scale or Prescale decodes the context-tagged forms
  instead. In Python, Scale's tag is `"scale"`, not `"real"`, and Prescale
  reads as `(5, 100)`, not `[5, 100]`. In Rust, `read_property` returns
  `PropertyValue::ApplicationData`, not a `List`; decode it with
  `bacnet_encoding::constructed::{decode_scale, decode_prescale}`. ([b352d84](https://github.com/jscott3201/rusty-bacnet/commit/b352d8488073935271ce2b62a9f21029b6c211f5))

- **Device bindings (Rust and Python API, #1493):** a binding at a multicast
  address, 255.255.255.255 or the broadcast IP at another port, as the
  device's own address or its router's, now stops `build()` and `start()`.
  Bind each device, or its router, at its unicast address. ([df0f8b8](https://github.com/jscott3201/rusty-bacnet/commit/df0f8b878577ae71b68ce52ea860bf7be1deeb33))

- **Dates (Python API, #1501):** a `"date"` value's `.value` gives the full
  year, so drop any `+ 1900` applied to it; an unspecified year still reads
  as 255, `rusty_bacnet.UNSPECIFIED`. `PropertyValue.date` takes 1900 to 2154
  or 255. `time_synchronization` and `utc_time_synchronization` need a real
  date with its own weekday and a time with no field unspecified. ([17404bb](https://github.com/jscott3201/rusty-bacnet/commit/17404bb55178e00727f2431bc2ccbc44a87599ad))

- **DCC password (Rust and Python API):** a password alone no longer enables
  DeviceCommunicationControl. Select `RequirePassword` (`"require_password"`)
  with a password, or the **insecure** `LegacyPermissive` mode; exhaustive
  `ServerConfig` literals need `dcc_policy`. See
  [DCC policy](docs/dcc-policy.md).

- **Request encoders (Rust API, #771, #780, #793, #798, #805, #808):** the
  ReadRange, ReadPropertyMultiple, WriteProperty, WritePropertyMultiple,
  AddListElement, RemoveListElement, SubscribeCOV and
  SubscribeCOVPropertyMultiple request encoders return `Result`; handle the
  error where you call one directly.

- **Request admission (Rust and Python API):** exhaustive `ServerConfig`
  literals and patterns need the new fields; see
  [request admission](docs/request-admission.md).

### Security

- One event notification is forwarded to at most 64 destinations across all
  Notification Forwarders, and a retransmitted ConfirmedEventNotification is
  not forwarded again (#1259). ([76b2b84](https://github.com/jscott3201/rusty-bacnet/commit/76b2b84f0d75ce1d0d2b7a17713c10dbfaf5a945))

### Added

- **Rust and Python API:** an SC hub can bind verified leaf certificate
  SHA-256 identities to provisioned UUID and VMAC groups (#800).

- Standalone clients passively learn and answer local Network Number controls
  on transports that opt in (#879). ([a8194c1](https://github.com/jscott3201/rusty-bacnet/commit/a8194c1425cd192d59cee2ff010a296ff26ad6df))

- **Python and Rust API:** `rusty_bacnet.list_serial_ports()` and
  `bacnet_transport::mstp_serial::available_ports()` list the serial ports the
  OS reports, for MS/TP (#951).

- **Rust API:** `BACnetClient::transport()` borrows a built client's
  transport, so SC link state, B/IP counters and BBMD state, and MS/TP
  diagnostics are reachable after `build()` (#956). ([5e9e676](https://github.com/jscott3201/rusty-bacnet/commit/5e9e6763b3224ff7dfc2e19ad7a6c9a132587a3a))

- `bacnet tui` opens a read-only, full-screen terminal UI with a live device
  table and a Who-Is form, behind the opt-in `tui` feature (`--features tui`). Release builds leave it
  out until the terminal UI ships (#961, part of #975). ([6d866b6](https://github.com/jscott3201/rusty-bacnet/commit/6d866b683f92c23fd06a0ed0d2ab4e5e17f4ccc8))

- Staging objects support COV with a COV_Increment, reporting Present_Value,
  Status_Flags and Present_Stage, and the new `cov_reported_properties` hook
  lists what a report carries (#988). ([943b8fa](https://github.com/jscott3201/rusty-bacnet/commit/943b8fabc2cdc5d358a5ce4799cc797c5e214c5e))

- Python `add_elevator_group` takes an optional `machine_room_id`, which must name a Positive Integer Value object (#1023). ([9270394](https://github.com/jscott3201/rusty-bacnet/commit/9270394fed9218eaf5122140e3a624e1a633e1e6))

- **Wire and Rust API:** the application can set Energy_Meter_Ref on an
  Escalator and on a Lift, which gains the optional property. While a
  reference is set, Energy_Meter reads 0.0 (#1036). ([c88f61a](https://github.com/jscott3201/rusty-bacnet/commit/c88f61afece69424171fc35e970b7aefaf6703d8))

- Notification Forwarder Subscribed_Recipients: a `SubscribedRecipients` store with minute
  lifetimes for an application's forwarder, edited by AddListElement and RemoveListElement
  by recipient and process identifier (#1049). ([0bfcfd9](https://github.com/jscott3201/rusty-bacnet/commit/0bfcfd97fa2bb488959e03e9a28f28c0e3a4eda0))

- **Breaking (wire):** the Lift serves nine more optional Table 12-77 rows,
  among them its landing and car calls, door commands, car mode and drive
  status, set by the application and writable while out of service (#1052). ([bfeba23](https://github.com/jscott3201/rusty-bacnet/commit/bfeba23626e30614e99929c6e8a52f0e072286fc))

- **Wire:** a Schedule's Present_Value is writable while Out_Of_Service is
  TRUE, and each written value goes on to the references at
  Priority_For_Writing (#1055). ([122b629](https://github.com/jscott3201/rusty-bacnet/commit/122b6295263ed98daa8f360d5a3c81a1a8b3bcc5))

- **Wire:** a Schedule accepts writes of Weekly_Schedule, Exception_Schedule
  and Effective_Period and applies them at once, and reports
  CONFIGURATION_ERROR while its values mix datatypes (#1057, #1056). ([5e884c5](https://github.com/jscott3201/rusty-bacnet/commit/5e884c58d099ec9a910f1d8df23c985594217f88))

- A running server's application can update a Loop's Controlled_Variable_Value
  through `set_controlled_variable_value_local`, in Rust and Python, with COV
  for property subscribers (#1063). ([f04e5e1](https://github.com/jscott3201/rusty-bacnet/commit/f04e5e1434bcf0f4400ba35cf5b939816d9d986b))

- **Rust API:** the new `CovCounters::untimed_references_oversized`
  counts untimestamped COV-multiple references left out of a report for being
  too large for one notification (#1066). ([3b8fd74](https://github.com/jscott3201/rusty-bacnet/commit/3b8fd74240b9ab8219afe4a72016f211edb5d7d6))

- **Breaking (wire, Rust API):** a running server's application can feed an
  Averaging object samples with `add_averaging_sample_local`, and the object
  takes SubscribeCOVProperty. `AveragingObject::add_sample` returns `Result`
  (#1083). ([417f798](https://github.com/jscott3201/rusty-bacnet/commit/417f7985b8ca6b785cc7ae5a17aa61a88136c03a))

- **Python API:** `BACnetServer.cov_counters()` returns every Rust
  `CovCounters` field in a dict, typed by a new `CovCounters` TypedDict
  (#1084). ([97d084c](https://github.com/jscott3201/rusty-bacnet/commit/97d084cdb9406e0b78d83d8bfce486d95a3cfbe1))

- **Breaking (wire, Rust API):** a Schedule's
  List_Of_Object_Property_References and Priority_For_Writing are
  network-writable, and a target that refuses the schedule's datatype faults
  the Schedule (#1088, #1086). ([7762130](https://github.com/jscott3201/rusty-bacnet/commit/77621307d247d88a91dcb0478a844ffd54bcf880))

- **Breaking (wire, Rust and Python API):** the Averaging object serves
  Window_Interval and Window_Samples and computes its statistics over a
  sliding window instead of every sample since creation (#1092).

- **Breaking (wire, Rust API):** Life Safety Point and Zone gain
  Accepted_Modes, which bounds Mode writes, the Zone gains Tracking_Value, and
  Global Group gains Event_State and Member_Status_Flags (#1092).

- **Breaking (wire, Rust API):** Integer, Positive Integer and Large Analog
  Value gain Units, the Pulse Converter gains its count rows and derives
  Present_Value from Count, and the lighting objects gain their required rows
  (#1092).

- **Rust API:** Python servers take a `cov_policy` dict, and the new
  `CovPolicy::validate` refuses zero caps or budgets and unreachable reserved
  peers, so a Rust server configured with them doesn't start (#1100). ([4535b22](https://github.com/jscott3201/rusty-bacnet/commit/4535b222d513c705c3080ee57297e3cb3d014aa1))

- **Wire:** a Life Safety Point or Zone accepts Tracking_Value and Reliability
  writes while Out_Of_Service is TRUE, and both objects implement
  `set_reliability_internal` (#1108). ([e2ff2d0](https://github.com/jscott3201/rusty-bacnet/commit/e2ff2d0f10d34a79f4bae2804de7ba6696c15f06))

- **Breaking (wire):** The 12 commandable value types serve
  Current_Command_Priority, Integer, Positive Integer and Large Analog Value
  serve a writable COV_Increment that gates their COV notifications, and
  Lighting Output's Default_Fade_Time is writable from 100 to 86,400,000 ms
  (#1111). ([d81bcfa](https://github.com/jscott3201/rusty-bacnet/commit/d81bcfa04d6669bb474a8b0503e83ceecfcccee5))

- **Wire:** AddListElement and RemoveListElement edit a Schedule's
  List_Of_Object_Property_References, and a member naming this server's own
  Device is taken as a local reference (#1121, #1122). ([0c655f6](https://github.com/jscott3201/rusty-bacnet/commit/0c655f61bb445d67d2c99c5b941283a1c13f7878))

- **Breaking (Rust API):** a running server's application can set a Life
  Safety Point or Zone's Present_Value and Tracking_Value through
  `set_present_value_local` and the new `set_tracking_value_local` (#1123). ([27a7ada](https://github.com/jscott3201/rusty-bacnet/commit/27a7ada1b7b75906b0b531948ba24a6d56aa88d2))

- **Wire:** a Staging Target_References element naming this server's own
  Device is accepted as a local reference, as a Schedule's is (#1136). ([2edc489](https://github.com/jscott3201/rusty-bacnet/commit/2edc48980ef4108e590d6235026708d820b414c3))

- `event_notification_counters()` has a count per cause, including
  device_recipient_unbound, recipient_unroutable,
  confirmed_broadcast_recipient, unconfirmed_send_failed, apdu_too_large,
  received_not_forwarded, forwarding_cap_dropped, received_not_logged (#1142,
  #1160, #1196, #1225, #1259, #1346). ([9220fce](https://github.com/jscott3201/rusty-bacnet/commit/9220fce7d794debaa632a6f80ea35939d984015a))

- **Breaking (Rust API):** a running server samples an Averaging object's
  Object_Property_Reference itself, once per Window_Interval / Window_Samples
  seconds; application samples still count (#1144). ([37db5e0](https://github.com/jscott3201/rusty-bacnet/commit/37db5e075083766a4d738ecd200181a29dfb16d6))

- **Wire:** Access Door serves Alarm_Values, Fault_Values and Masked_Alarm_Values and
  reports CHANGE_OF_STATE on Door_Alarm_State, with fault values as
  MULTI_STATE_FAULT, to its Notification Class recipients (#1149). ([a81304f](https://github.com/jscott3201/rusty-bacnet/commit/a81304f82c9a7d51a0d8b8f5d325ba698d6f5e33))

- **Breaking (wire):** writing a Command object's Present_Value runs the
  Action list it selects through the local write path, tracking In_Process and
  All_Writes_Successful; a number past the Action size is refused (#1150). ([c6decbd](https://github.com/jscott3201/rusty-bacnet/commit/c6decbd5edd9034f52595a66754607e4ef730883))

- **Channel object (wire):** Channel (type 53) is back, with its three arrays,
  Last_Priority and Write_Status. A running server passes each Present_Value
  write to the local members, coerced per Table 12-63, at the written priority
  (#1151). ([36d8b72](https://github.com/jscott3201/rusty-bacnet/commit/36d8b7227baafbc1629420e642d16c248aeefe8c))

- **WriteGroup (wire):** the server executes inbound WriteGroup on its Channels
  and declares it, Channels serve Allow_Group_Delay_Inhibit, and
  `BACnetClient::write_group` (Python too) sends to a device or a broadcast
  (#1151). ([50273a5](https://github.com/jscott3201/rusty-bacnet/commit/50273a5236cb5ed52f9d4354ced13f80e94f6fbf))

- **Router control receiver (#1175):**
  `RouterOptions::network_control_receiver` adds a `ReceivedNetworkControl`
  receiver for rejects addressed to the router itself, which still update the
  routing table and are no longer relayed. ([5c1afb3](https://github.com/jscott3201/rusty-bacnet/commit/5c1afb3f1dc2e9a65b25866709c67799f0f34046))

- Python `add_command` takes keyword-only `action` (lists of `ActionCommand` mappings) and `action_text`, so a Python server's Command runs its lists (#1179). ([4c20f13](https://github.com/jscott3201/rusty-bacnet/commit/4c20f135e523b39e53e1dba60f6181545998a259))

- **Breaking (wire):** A Command action naming another device is written there as a confirmed WriteProperty, addressed from the server's device bindings (#1180). ([2a8495a](https://github.com/jscott3201/rusty-bacnet/commit/2a8495a32cb03363e7f8712697e215ee526d2f7e))

- **Breaking (wire):** Trend Log Multiple objects are polled, one value per
  member in each record, and Log_Buffer serves each record framed as
  BACnetLogMultipleRecord (#1203). ([eb86197](https://github.com/jscott3201/rusty-bacnet/commit/eb8619781f2917baa381a61d65fd671dc76bf987))

- `SessionConfig::read_work_limit` and the endpoint builders' `read_work_limit`
  set the shared endpoint's ReadProperty work limit, which a Group's
  Present_Value read is charged to (default 256) (#1215). ([7ad513c](https://github.com/jscott3201/rusty-bacnet/commit/7ad513c5e8ca1dac9df0c386bc7a6a4e1ba5d047))

- **Breaking (wire):** The Notification Forwarder (type 51) returns and forwards received and local event
  notifications to its Recipient_List and Subscribed_Recipients, which can persist across restarts; the
  server now executes ConfirmedEventNotification and UnconfirmedEventNotification (#1225). ([fafc1dd](https://github.com/jscott3201/rusty-bacnet/commit/fafc1ddf07b6f4171f219274d1e2b5ae5c08c529))

- **Breaking (wire):** Lighting Output serves a writable COV_Increment that gates its COV notifications (#1227). ([0d45e79](https://github.com/jscott3201/rusty-bacnet/commit/0d45e792eb1df42ea8bc5bdd71678ed7339c358c))

- **Python API:** `add_trend_log_multiple` takes the members, Log_Interval,
  Logging_Type, Start_Time / Stop_Time window and alignment as keyword
  arguments, so a Python server can run a polled or triggered log (#1235). ([72c1770](https://github.com/jscott3201/rusty-bacnet/commit/72c17700434f51678eab44474bc41bbbe4e5f7e6))

- **Wire:** Trend Log Multiple serves Start_Time, Stop_Time, Align_Intervals,
  Interval_Offset and Trigger, and the server logs inside that window, at
  clock-aligned times and once per Trigger (#1235). ([72c1770](https://github.com/jscott3201/rusty-bacnet/commit/72c17700434f51678eab44474bc41bbbe4e5f7e6))

- **Wire:** Audit Log Buffer_Size takes writes while logging is off, keeping the
  newest records that fit, and `BACnetServer::purge_audit_log` (also in Python)
  lets the application purge a log, leaving a BUFFER_PURGED record (#1238). ([3acf048](https://github.com/jscott3201/rusty-bacnet/commit/3acf0488d3bf760ad00eaefca008d73c857e4c43))

- **Tracked router control receiver (#1242):**
  `RouterOptions::network_control_receiver_with_admission` returns the
  router's network-control receiver as an `AdmissionReceiver`, whose counters
  report its queue depth, high-water mark and drops. ([85f3d2e](https://github.com/jscott3201/rusty-bacnet/commit/85f3d2e24ad1951ff442a8d3ff057956bea3e3a9))

- **Loopback unicast destinations (#1243):**
  `LoopbackTransport::record_unicast_destinations` reports the MAC each
  unicast was sent to, in the order the peer receives the frames, so tests
  can check where a unicast went. ([85f3d2e](https://github.com/jscott3201/rusty-bacnet/commit/85f3d2e24ad1951ff442a8d3ff057956bea3e3a9))

- Python `BipEndpoint`, `ScEndpoint` and `MstpEndpoint` take a keyword-only
  `read_work_limit` (default 256, zero refused) and gain `add_group` (#1250). ([53f39c1](https://github.com/jscott3201/rusty-bacnet/commit/53f39c1cc1d4ac511cd8227cc80ddc7687d67c48))

- **Rust API:** A Notification Forwarder built with persistence keeps a written
  Recipient_List across a restart too, and it wins over configured destinations (#1256). ([1d3eb21](https://github.com/jscott3201/rusty-bacnet/commit/1d3eb211c7700a20b59320ddf968c4fe8c269744))

- Python `add_notification_forwarder` takes keyword-only `recipients` and `port_filter`
  to seed Recipient_List and Port_Filter, and `BACnetServer.forwarder_save_counters()`
  reports failed Subscribed_Recipients saves (#1260). ([6ef5fe4](https://github.com/jscott3201/rusty-bacnet/commit/6ef5fe452a3a29dbee8759b69ddc7238cfdc9187))

- **Python API:** `BACnetServer.add_channel` registers a Channel with its
  members, execution delays, control groups and Allow_Group_Delay_Inhibit.
  Its members, and `add_trend_log_multiple`'s, are `(object, property)`
  tuples or mappings (#1262). ([c59f965](https://github.com/jscott3201/rusty-bacnet/commit/c59f9656afd3e21e794daa1eca040cfa9428a19d))

- **Wire:** A Channel member in another device is written there as a confirmed WriteProperty, and the Channel serves Reliability, naming why a FAILED distribution failed (#1264). ([0863c0f](https://github.com/jscott3201/rusty-bacnet/commit/0863c0f590582684016b70b3ff1f89442509b2a5))

- `bacnet read-range` decodes Trend Log, Event Log, Trend Log Multiple and
  Audit Log records instead of printing hex; its JSON for a log buffer lists
  them under `records` instead of `items` (#1274). ([ea05d58](https://github.com/jscott3201/rusty-bacnet/commit/ea05d5890885085fd54f7e3e3f6a0d186434fda2))

- A server with a valid Device clock records the device's own event notifications
  in each Event Log, except BUFFER_READY reports on an Event Log's buffer and
  reports from a local Event Enrollment that watches a local Event Log (#1275). ([019a20b](https://github.com/jscott3201/rusty-bacnet/commit/019a20b6688f7095c9526549da7dcbb8d07c6e44))

- **Wire and Rust API:** Access Point serves Authentication_Status, DISABLED
  while out of service, and Access_Event_Credential, which `set_access_event`
  takes with each event (#1284). ([9cd82bc](https://github.com/jscott3201/rusty-bacnet/commit/9cd82bc9c4126d5fa0953099a9fa5fdd898e52c2))

- **Wire:** Access Zone serves Occupancy_State, Event_State and its
  occupancy-counting properties, with Adjust_Value writable (#1284). ([9cd82bc](https://github.com/jscott3201/rusty-bacnet/commit/9cd82bc9c4126d5fa0953099a9fa5fdd898e52c2))

- Python `BACnetServer.add_group` takes `members`, checked as the endpoint `add_group`
  checks them, so a Python server serves a Group's Present_Value (#1286). ([6ef5fe4](https://github.com/jscott3201/rusty-bacnet/commit/6ef5fe452a3a29dbee8759b69ddc7238cfdc9187))

- **Loopback data attributes (#1289):** `LoopbackTransport::carry_data_attributes`
  hands the peer the data attributes each frame is sent with, so tests can
  check the attributes a router sends back. By default they are still dropped. ([a48c931](https://github.com/jscott3201/rusty-bacnet/commit/a48c931e7e209e30959d1ddb8ac88586a2db9a95))

- Python `BACnetServer` takes a keyword-only `time_sync_policy` dict for the time-sync
  allowlist, step cap, rate limits and coalescing, and
  [time sync policy](docs/time-sync-policy.md) documents the policy (#1292). ([6ef5fe4](https://github.com/jscott3201/rusty-bacnet/commit/6ef5fe452a3a29dbee8759b69ddc7238cfdc9187))

- **Rust API:** `BACnetServer::write_local_encoded` writes a local property from
  its encoded value through the WriteProperty handler's decoding (#1296). ([ce572cf](https://github.com/jscott3201/rusty-bacnet/commit/ce572cf812e35750d255bfc885eb5ebdfe364548))

- `NetworkLayer::local_network_number` is a lock-free handle to the local network number for
  stacks and adapters built directly on `NetworkLayer`; the full server and client fill their own
  layers internally (#1298). ([5e66d84](https://github.com/jscott3201/rusty-bacnet/commit/5e66d84a1278aa6fd8795cc2487653d77334fad7))

- **Wire:** Access Zone reports CHANGE_OF_STATE on Occupancy_State, with its
  event properties and Alarm_Values, to its Notification Class recipients
  (#1305). ([bbf4acb](https://github.com/jscott3201/rusty-bacnet/commit/bbf4acb25aa4100df6fd1c289ff56cc71473376a))

- **Wire:** Access Point serves Active_Authentication_Policy,
  Number_Of_Authentication_Policies, Authorization_Mode and
  Priority_For_Writing; clients can write the policy in effect and the mode
  (#1307). ([ecc1af4](https://github.com/jscott3201/rusty-bacnet/commit/ecc1af46d41a04c886f5909d7866b62e0592e7d8))

- **Python API:** an `ActionCommand` for `add_command` accepts
  `write_successful` and ignores it, so the mappings a read of Action returns
  can be given back (#1310). ([e04ef28](https://github.com/jscott3201/rusty-bacnet/commit/e04ef2883cafe4f8b1a3958a3b5395928723a183))

- A Notification Class can keep a written Recipient_List across a restart:
  `NotificationClass::with_persistence` with `FileNotificationClassPersistence`, or
  `storage_path` on Python's `add_notification_class` (#1315). ([aaba646](https://github.com/jscott3201/rusty-bacnet/commit/aaba646b05bd788928cf10603482511899d5ba4a))

- **Rust and Python API:** Access Rights serves positive and negative access
  rules, set with `set_positive_access_rules`, `set_negative_access_rules` or
  `add_access_rights`, read in Python as `AccessRule` mappings. **Breaking
  (Rust API):** `BACnetAccessRule` takes its Clause 21 shape (#1316, #1344). ([2323bf7](https://github.com/jscott3201/rusty-bacnet/commit/2323bf7cfd07a888ebf64c1272cec84657c1e642))

- **Wire:** Target Audit reporting records each Channel write of an inbound
  WriteGroup as a WRITE of its Present_Value from the requester. A Channel's
  Present_Value counts as commandable, so its WriteProperty records carry the
  priority and drop at priorities Audit_Priority_Filter disables (#1318). ([cbe62f3](https://github.com/jscott3201/rusty-bacnet/commit/cbe62f311b478671b7cafadb789affb2fbf238c9))

- **Wire:** A Command action or Channel member in a device with no fresh binding sends one Who-Is for it, globally or where its last I-Am came from, and waits the APDU timeout for the I-Am; at most one a minute per device, none while DCC restricts initiation (#1322). ([83cfadb](https://github.com/jscott3201/rusty-bacnet/commit/83cfadb9ff9e434be27946a29b590c2ebaa39c4b))

- **Wire, Python API:** every object that reports intrinsically serves
  Event_Message_Texts_Config, whose texts replace the server's Message Text,
  and Event_Algorithm_Inhibit with its _Ref, which suspends the event
  algorithm but not fault reporting and can follow a local property (#1329). ([d63feb9](https://github.com/jscott3201/rusty-bacnet/commit/d63feb908613f0550d858a19bef70a25ebc67796))

- **Wire and Rust API:** Access Rights takes WriteProperty and
  WritePropertyMultiple of Positive_Access_Rules and Negative_Access_Rules,
  whole, by index or resized at index 0, with the setters' checks; either
  array holds at most `MAX_ACCESS_RULES` (1024) rules (#1330). ([997733d](https://github.com/jscott3201/rusty-bacnet/commit/997733d52de1a6ef06d3698c179b2115044b9bc4))

- **Wire, Rust and Python API:** Access Rights serves its required Enable row
  (property 133), TRUE by default and writable, set with `set_enable` or the
  `add_access_rights` `enable` keyword in Python (#1332). ([997733d](https://github.com/jscott3201/rusty-bacnet/commit/997733d52de1a6ef06d3698c179b2115044b9bc4))

- **Wire, Rust and Python API:** an Event Log can record the event
  notifications the server receives, opted in with
  `EventLogObject::set_log_received_notifications` or
  `add_event_log(log_received_notifications=True)`; each source is held to
  5 records a second (#1346). ([d3529d5](https://github.com/jscott3201/rusty-bacnet/commit/d3529d5154f715f4d99a641555949bd17a0b6b58))

- **Wire:** Event Log, Trend Log and Trend Log Multiple serve the intrinsic
  reporting rows and send a BUFFER_READY notification to their Notification
  Class each time Notification_Threshold more records are collected; no Event
  Log records a report on an Event Log's buffer (#1347). ([d3529d5](https://github.com/jscott3201/rusty-bacnet/commit/d3529d5154f715f4d99a641555949bd17a0b6b58))

- **Wire:** Trend Log and Event Log serve writable Start_Time and Stop_Time
  and keep records only inside that window, logging each opening and
  closing; the server's poller now looks at Event Log windows too (#1353). ([1be8248](https://github.com/jscott3201/rusty-bacnet/commit/1be824832f0d675a17f3f3cf9846eb230287c57b))

- **Wire:** Trend Log serves Trigger, Align_Intervals and Interval_Offset and
  takes Logging_Type writes, so the server polls it at clock-aligned times or
  once per Trigger (#1354). ([1be8248](https://github.com/jscott3201/rusty-bacnet/commit/1be824832f0d675a17f3f3cf9846eb230287c57b))

- **Python API:** `BACnetClient.write_group` takes a `PropertyValue` as a
  change-list value and encodes it, beside encoded `bytes` or `bytearray`; a
  list of ints is no longer taken as the encoded octets (#1359). ([cbe62f3](https://github.com/jscott3201/rusty-bacnet/commit/cbe62f311b478671b7cafadb789affb2fbf238c9))

- **Python API:** `add_notification_class` takes keyword-only `recipients=`
  to seed a Notification Class's Recipient_List, with the checks and
  saved-list precedence of `add_notification_forwarder`'s (#1364). ([b352d84](https://github.com/jscott3201/rusty-bacnet/commit/b352d8488073935271ce2b62a9f21029b6c211f5))

- **Wire:** an event notification to a Device recipient with no fresh binding sends one Who-Is and
  waits, behind the ones already waiting for that device, up to the APDU timeout (a minute at most)
  for the I-Am; at most 1,024 wait, none under DCC, a silent device counted once (#1368). ([aef70c4](https://github.com/jscott3201/rusty-bacnet/commit/aef70c43149af99d5c3dcc3d36d5ccc3313f7eb1))

- **Wire:** the Device's Device_Address_Binding lists the server's configured bindings and I-Am
  observations under ten minutes old, on every read path; a value the application stored is replaced
  by that list, and by an empty one on the endpoint (#1369). ([aef70c4](https://github.com/jscott3201/rusty-bacnet/commit/aef70c43149af99d5c3dcc3d36d5ccc3313f7eb1))

- **Python API:** a read of the Device's Device_Address_Binding comes back typed, one
  `"address_binding"` element per binding: a mapping of `device_identifier`, `network_number` and
  `mac_address` (#1369). ([aef70c4](https://github.com/jscott3201/rusty-bacnet/commit/aef70c43149af99d5c3dcc3d36d5ccc3313f7eb1))

- **Rust API:** `bacnet_encoding::constructed::tagged` adds `decode_app_fixed`,
  `decode_app_object_id` and `next_is_application` (#1374, #1375). ([d682790](https://github.com/jscott3201/rusty-bacnet/commit/d68279070d0a21da717d84f10db7854b59a2f10b))

- **Rust API:** `constructed::tagged` makes `expect_opening`, `expect_closing`,
  `decode_optional_ctx`, `decode_ctx_character_string`,
  `decode_ctx_bit_string`, `decode_ctx_octet_string`, `decode_app_bit_string`
  and `decode_app_character_string` public (#1374). ([d682790](https://github.com/jscott3201/rusty-bacnet/commit/d68279070d0a21da717d84f10db7854b59a2f10b))

- **Breaking (wire):** Lighting Output carries out its lighting commands:
  fades and ramps move Tracking_Value, steps and STOP act on the priority
  array, and the warn commands (also Present_Value -1.0 to -3.0) act at once,
  or blink and hold for Egress_Time when Blink_Warn_Enable is TRUE (#1384). ([b9ad662](https://github.com/jscott3201/rusty-bacnet/commit/b9ad6626f88014b09126ec57860110a6667fbbc9))

- **Rust API:** `BACnetColorCommand`, `BACnetXyColor` and `ColorOperation` in
  bacnet-types, their codecs in `bacnet_encoding::constructed`, and
  `set_color_command` and `color_command` on both colour objects (#1386). ([97baf49](https://github.com/jscott3201/rusty-bacnet/commit/97baf4921afafc2ae9018a0dd68706de4e879bcd))

- **Wire:** With target Audit configured, the server reports each DeviceCommunicationControl change
  it carries out, and a timed disable running out, as DEVICE_DISABLE_COMM or DEVICE_ENABLE_COMM
  records (#1387). ([b07dc35](https://github.com/jscott3201/rusty-bacnet/commit/b07dc359cf5d2d0c43317b31462910b7d14e225d))

- Access Rights can keep the rule arrays and Enable that peers write across a restart:
  `AccessRightsObject::with_persistence` with `FileAccessRightsPersistence`, or `storage_path`
  on Python's `add_access_rights` (#1392). ([7b7905b](https://github.com/jscott3201/rusty-bacnet/commit/7b7905ba09cf6b1bb469b0eb11af58b4d2b7a293))

- **Wire, Rust and Python API:** Access Rights serves its optional
  Accompaniment row once the application sets it (`set_accompaniment`, or
  `accompaniment` on `add_access_rights`); peers can write it,
  `with_persistence` keeps what they write, and Python reads it in the
  keyword's form (#1393, #1344). ([b32ee3b](https://github.com/jscott3201/rusty-bacnet/commit/b32ee3bbdf78c47c3cea545d4192261f1f734191))

- **Wire, Rust and Python API:** Access User serves Members and Member_Of;
  `set_credentials`, `set_members` and `set_member_of`, or the matching
  `add_access_user` keywords, fill its three lists, and Python reads them in
  the keywords' forms (#1394, #1344). ([7cd802c](https://github.com/jscott3201/rusty-bacnet/commit/7cd802cb427216243a764e67f1b136e533a931ac))

- **Rust API:** `bacnet_encoding::constructed` adds
  `decode_object_property_reference_at` and `decode_setpoint_reference_at`,
  which decode a reference at an offset and return the offset past it (#1414). ([d54b143](https://github.com/jscott3201/rusty-bacnet/commit/d54b143114dbc71de28731df2362893a34824393))

- **Python API:** `add_access_zone` takes `alarm_values`, the Access Zone's
  starting Alarm_Values, with the checks a write gets, so NORMAL is refused
  (#1421). ([b32ee3b](https://github.com/jscott3201/rusty-bacnet/commit/b32ee3bbdf78c47c3cea545d4192261f1f734191))

- **Wire and Rust API:** CreateObject sets Units on Analog Input and Output,
  which stay read-only to WriteProperty, and Number_Of_States and State_Text
  on the multi-state objects; `pics::ObjectTypeSupport` gains
  `creation_only_properties`, so struct literals need it (#1429). ([fe20bc5](https://github.com/jscott3201/rusty-bacnet/commit/fe20bc58092d5e07ad4d7e6b7796f60696472854))

- **Python API:** the enum classes (`ObjectType`, `EnableDisable`,
  `ErrorCode` and the rest) belong to the `rusty_bacnet` module and support
  `copy.copy`, `copy.deepcopy` and `pickle` (#1456). ([b352d84](https://github.com/jscott3201/rusty-bacnet/commit/b352d8488073935271ce2b62a9f21029b6c211f5))

- `CONTRIBUTING.md`, issue forms for bug reports and feature requests, and a
  pull request template explain how to report a problem and propose a change
  on GitHub (#1472). ([78fd518](https://github.com/jscott3201/rusty-bacnet/commit/78fd51855e00cf82c1b14154acfc6014a23c67ce))

- `TransportPort::is_group_destination` and `group_destinations` say whether a
  MAC reaches a group of nodes, such as any B/IP broadcast or multicast
  address at any port or any IPv6 multicast group, beside the link's own
  broadcast MAC (#1479). ([5906270](https://github.com/jscott3201/rusty-bacnet/commit/5906270d083661dee9943b7c7302a5875533e1dd))

- **Python API:** `ObjectIdentifier`, `PropertyValue` (typed constructed
  reads included) and `BACnetTimeStamp` support `copy.copy`,
  `copy.deepcopy` and `pickle`, and every exported class belongs to the
  `rusty_bacnet` module (#1500). ([17404bb](https://github.com/jscott3201/rusty-bacnet/commit/17404bb55178e00727f2431bc2ccbc44a87599ad))

### Changed

- **Breaking (Rust and Python API):** AuditLogQuery's success filter is the
  three-state `BACnetSuccessFilter`, so failures-only now filters, and the
  start sequence number is an Unsigned64 cursor (#345).

- **Rust and Python API:** a server can run 1 to 64 target Audit Reporters
  that send bounded notifications for inbound writes, list edits, file writes
  and object creation and deletion, plus summaries of dropped records; the
  lowest instance is elected and all share one admission budget (#345, #782).

- **Python API:** `BACnetServer.configure_audit_notification_sink` lets a
  standalone server take Audit notifications into a file-backed Audit Log
  under an explicit policy; see the
  [receiver configuration](docs/python-api.md#inbound-audit-notification-sink)
  (#345).

- **Python API:** a standalone B/IP server binds Device addresses with
  `add_device_binding` and forwards its Audit Log to a parent with
  `configure_audit_log_parent`; see
  [parent forwarding](docs/python-api.md#direct-audit-log-parent-forwarding)
  (#345).

- **Breaking (CLI):** `bacnet --sc` requires `--sc-ca` with explicit site CA
  certificates and no longer loads the system roots; see the
  [CLI migration](docs/CLI.md#transport-variants) (#513).

- **Breaking (Rust API):** `ScHub::start` and its variants take an
  `ScHubTlsConfig` instead of a `TlsAcceptor`, enforcing explicit CA trust,
  client verification and TLS 1.3, and the server-auth-only SC benchmarks are
  retired (#513).

- `ScHubTlsConfig::from_der` builds hub TLS from loaded CA, chain and key DER
  with mandatory client verification and TLS 1.3 only, and Python hub startup
  uses it (#513).

- **Breaking (Rust API):** `TlsWebSocket::connect` and the SC client and
  server builders' `tls_config` take an opaque `ScNodeTlsConfig` built from
  CA, chain and key DER instead of a rustls `ClientConfig` (#513).

- The mTLS benchmark hub launcher and the CLI and server SC test fixtures
  build their TLS through `ScHubTlsConfig` (#513).

- **Breaking (Python API):** `BACnetClient` and `BACnetServer` with
  `transport="sc"` require `sc_ca_cert`, `sc_client_cert` and `sc_client_key`,
  with no fallback to the system roots; see
  [SC configuration](docs/python-api.md#bacnetsc-secure-connect) (#513).

- **Breaking (Python API):** `ScHub` requires an explicit `ca_cert` and always
  verifies clients over TLS 1.3, with no one-way TLS default; see
  [ScHub](docs/python-api.md#schub) (#513).

- **Breaking (CLI):** `bacnet-sc-hub` requires `--ca`, `--cert` and `--key`,
  and `bacnet-device --transport=sc` its SC credentials and identity, for
  mutual TLS 1.3; see the [Docker recipe](examples/docker/README.md) (#513).

- **Breaking (Rust and Python API):** every SC hub startup API requires a
  nonzero hosting device UUID (`device_uuid` in Python, `--device-uuid` for
  `bacnet-sc-hub`) and refuses reserved hub VMACs (#517).

- **Breaking (Rust API):** `ScTransport::start` requires a nonzero UUID set
  with `with_device_uuid`, and refuses reserved local VMACs (#517).

- **Wire:** an initiating SC node silently discards a Connect-Accept with an
  all-zero peer UUID, so it can't complete the handshake (#517).

- **Wire:** an SC hub refuses a Connect-Request carrying an all-zero Device
  UUID before it registers the peer (#517).

- **Breaking (Rust and Python API):** `ScServerBuilder` requires
  `device_uuid`, and Python SC clients and servers the keyword
  `sc_device_uuid`; provision one UUID per device and keep it for life (#517).

- **Wire:** an accepting SC hub silently discards an unsolicited
  Connect-Accept or Disconnect-ACK without touching its state (#519).

- **Wire:** an SC Connect-Request or Connect-Accept that advertises a zero
  Max-BVLC or Max-NPDU is refused (#519).

- **Wire:** SC nodes and hubs discard an empty Encapsulated-NPDU, answering an
  eligible unicast with a NAK (#519).

- **Wire:** an SC hub relays registered unicast Address-Resolution requests
  and ACKs between nodes (#519).

- **Wire:** an SC hub relays registered, addressed messages of unknown
  function and returns their results (#519).

- **Wire:** an unsupported Must Understand option on a received SC NPDU no
  longer refreshes node activity or clears a pending heartbeat (#519).

- **Wire:** an established SC node rejects a BVLC function it doesn't know
  before refreshing activity, with a NAK for an eligible unicast (#519).

- An SC node's rejection NAKs must go out within the remaining heartbeat
  budget; a node that misses it retires the socket and recovers only through a
  fresh connection (#519).

- The server bounds request admission with configurable global and per-peer
  quotas, keeps a reserve for DCC ENABLE, and joins its request work on stop;
  see the
  [acceptance matrix](docs/request-admission.md#bounded-acceptance-and-evidence)
  (#521).

- **Rust and Python API:** an optional, default-off token bucket limits DCC
  DISABLE_INITIATION requests per server (`dcc_disable_rate_limit`); see
  [DCC policy](docs/dcc-policy.md) (#522).

- **Rust and Python API:** with `RequirePassword`, DCC can also be limited to
  an exact list of claimed source addresses, which remain spoofable; see
  [DCC policy](docs/dcc-policy.md) (#522).

- **Breaking (Rust API):** a custom `TransportPort` must provide
  `local_receive_apdu_capacity()`, `max_apdu_length()` is renamed
  `egress_apdu_limit()` with no alias, and `ReceivedNpdu` gains `provenance`
  and `direct_response` (#693). ([df016bb](https://github.com/jscott3201/rusty-bacnet/commit/df016bb551d99c88bd42b96cb6bca8ec75651045))

- `MstpTransport::diagnostics()` exposes redacted, counts-only MS/TP host
  diagnostics, and a [bench method](docs/mstp-qualification.md) describes how
  to qualify a host (#707, #502).

- Direct B/IP endpoint client sessions can report their ReadProperty requests
  as bounded source audit records to the Device's recipient; see
  [endpoint source READ](docs/rust-api.md#bounded-endpoint-source-read-reporting)
  (#727, #345).

- **Rust API:** endpoint source auditing sends to the built-in Device's
  recipient; see the [Device audit recipient](docs/device-audit-recipient.md)
  contract (#728).

- **Rust and Python API:** the Audit recipient lives on the built-in Device,
  and Python sets it with `configure_audit_recipient` (#728).

- Endpoint source READ audit records lost to resource exhaustion are
  summarized in one bounded AUDITING_FAILURE count (#732, #345).

- **Wire:** an SC node without a live matching direct listener answers
  Address-Resolution with a NAK instead of a URI ACK (#733).

- **Breaking (Rust API):** custom objects report intrinsic events through one
  proposal and commit contract, and
  `intrinsic_reporting_requires_atomic_commit` and the
  `impl_intrinsic_reporting!` macro are gone (#746).

- Tests run with cargo-nextest 0.9.145 or later in CI, the release gate and
  `scripts/ci/local-macos.sh`, plus `cargo test --doc` for doctests (#751). ([56249e6](https://github.com/jscott3201/rusty-bacnet/commit/56249e66f6c29e8e41031f7f2defc2db55827219))

- **Breaking (Rust API):** `BACnetObject::apply_life_safety_operation` returns
  a `LifeSafetyOperationOutcome` listing the exact property changes, replacing
  the `_detailed` hook (#752).

- **Rust and Python API:** SC hub admission sees the current UUID and VMAC
  registration, and Python can opt into
  `admission_policy="deny_uuid_replacement"` to keep an incumbent (#767,
  #476).

- **Python API:** `BACnetServer` takes `mutation_policy="deny_all"` to refuse
  the ten network mutation services while reads and trusted local writes still
  work; the default stays permissive (#768).

- **Rust and Python API:** `ScHubProbePolicy` configures the SC hub's probe
  timing on a monotonic clock, and Python exposes the hub's relay send budget
  and broadcast-rate policy (#769, #476).

- **Rust and Python API:** SC hub status adds per-start counters of its
  replacement and removal decisions (#770, #476).

- **Rust and Python API:** the endpoint client sends ReadRange through the
  shared request path and records one source Audit READ per attempt; ReadRange
  request encoding returns `Result` (#771, #345).

- **Rust and Python API:** one SC hub relay send budget, five seconds unless
  configured, bounds every unicast, broadcast and forwarded-result relay, so a
  blocked destination no longer holds up the source's reader (#762, #774,
  #476).

- **Wire:** an SC hub answers a peer's WebSocket Close with its own Close and
  reclaims the peer's slot (#776).

- Standalone and endpoint clients share ReadProperty ACK validation, so an ACK
  for another object, property or index is a decoding error (#784, #345).

- **Wire:** a ReadPropertyMultiple response includes a property array index
  only for declared arrays (#789).

- **Rust and Python API:** WritePropertyMultiple request encoding returns
  `Result` and validates every write first, refusing empty lists, special
  property selectors and invalid priorities (#793).

- **Rust and Python API:** AddListElement and RemoveListElement request
  encoding returns `Result` and refuses index zero, empty elements and
  malformed framing (#798).

- **Breaking (Rust API):** the `BACnetClient::builder()` and
  `BACnetServer::builder()` aliases are gone (#873).

- **Breaking (Rust API):** `bacnet_server::schedule::tick_schedules` drops its
  unused UTC-offset argument (#889).

- **Breaking (Rust API):** `AnyTransport::Bip` holds a `Box<BipTransport>`,
  like `Sc`, and `From<BipTransport>` still converts (#902).

- `clippy::print_stdout` and `clippy::print_stderr` are denied across the
  workspace, and library crates report through `tracing` (#902).

- Every public item is documented and `missing_docs` is denied. CI treats
  clippy and rustdoc warnings as errors for every feature set, the PyO3 crate
  and each published crate on its own (#902, #906).

- **Breaking (Rust API):** long parameter lists become structs, such as
  `CovPropertySubscription` for `subscribe_cov_property` and `RoutedTarget`
  for routed sends (#902).

- **Rust API:** `ClientRoleHandle::write_property` takes a
  `WritePropertyRequest`, and `NetworkLayer::send_response_apdu_on_issuance`
  an `IssuedApdu` (#902).

- CI builds the Python bindings with maturin and runs their test suite on
  every PR, and Cargo Deny checks their dependencies (#903). ([e1ca5a6](https://github.com/jscott3201/rusty-bacnet/commit/e1ca5a6096f132509ae9acde8d4e9dd2d43b5ad4))

- **Breaking (Rust and Python API):** alarm and event service types use the
  `bacnet-types` enumerations and bit strings instead of raw integers, with
  the wire encoding unchanged (#914). ([ca35afc](https://github.com/jscott3201/rusty-bacnet/commit/ca35afcde79727fce0176fc562e280d93134904d))

- **Breaking (Rust API):** the `bacnet-objects` event detectors and enrollment
  objects hold typed transitions, notify types and reliabilities, and the
  duplicate `bacnet_objects::event::LimitEnable` is gone (#914). ([ca35afc](https://github.com/jscott3201/rusty-bacnet/commit/ca35afcde79727fce0176fc562e280d93134904d))

- Optional dependencies are no longer published as implicit features; enable
  the documented `ipv6`, `sc-tls`, `serial`, `serial-gpio`, `ethernet`,
  `pcap`, `std` or `serde` feature instead (#917). ([85e402c](https://github.com/jscott3201/rusty-bacnet/commit/85e402ce205890a92963e104fa97e1c33a1026bd))

- The workspace no longer turns on pyo3's `extension-module` feature, so
  `cargo nextest run -p rusty-bacnet` links libpython and runs the crate's
  tests (#919). ([e40ea24](https://github.com/jscott3201/rusty-bacnet/commit/e40ea249a7b608478eab2a325c20f9a31a13be4e))

- **Breaking (Rust and Python API):** GetEnrollmentSummary's acknowledgment
  filter is an `AcknowledgmentFilter`, and every stored Event_State and
  Event_Type is typed (#930). ([e67cd5c](https://github.com/jscott3201/rusty-bacnet/commit/e67cd5cbd2c3dded0df9b19edf9de241e6d192c4))

- **Breaking (Rust API):** Notification Class recipients use typed bit strings
  (`DaysOfWeek`, `EventTransitionBits`), and `pack_octet` and `unpack_octet`
  are no longer public (#930). ([e67cd5c](https://github.com/jscott3201/rusty-bacnet/commit/e67cd5cbd2c3dded0df9b19edf9de241e6d192c4))

- **Breaking (Rust API):** objects store Reliability as a typed enumeration,
  and Life Safety Point and Zone, the access-control objects and Elevator
  Group store their enumerated fields typed too; the wire values and the
  Python API are unchanged (#932). ([339a02a](https://github.com/jscott3201/rusty-bacnet/commit/339a02a068df641867ccee41f6076fa6ce7fea7e))

- The pinned development, CI and release toolchain moves to Rust 1.99.0; the
  MSRV stays 1.93 (#936). ([d9b0f91](https://github.com/jscott3201/rusty-bacnet/commit/d9b0f9125b939c61ea4e0f6749ab7e17f51d19ab))

- Releases are built on GitHub's runners, each wheel and CLI binary natively
  on its own platform (Linux x86_64 and arm64, macOS Apple Silicon and Intel,
  Windows), and run there before anything is published (#943, #944, #1472). ([dfc317a](https://github.com/jscott3201/rusty-bacnet/commit/dfc317a071f8abfa8a0182874cc65fd830a8e211))

- `tokio-tungstenite` is built without TLS features, so nothing loads the
  system root certificates and the native-certs crates leave the lockfile
  (#944). ([dfc317a](https://github.com/jscott3201/rusty-bacnet/commit/dfc317a071f8abfa8a0182874cc65fd830a8e211))

- The test suites, clippy and rustdoc also run natively on macOS and Windows,
  in parallel test and lint jobs on GitHub-hosted runners (#950). ([7abb5e4](https://github.com/jscott3201/rusty-bacnet/commit/7abb5e451793bca30c923e2244e6bba93efea336))

- **Breaking (Rust API):** `Error` gains `UnsupportedTransport`, the client
  BBMD helpers work on any transport that implements `AsBip`, and
  `ScTransport::connection()` and `MstpTransport::node_state()` are private
  (#956). ([5e9e676](https://github.com/jscott3201/rusty-bacnet/commit/5e9e6763b3224ff7dfc2e19ad7a6c9a132587a3a))

- The workspace uses Cargo's `resolver = "3"`, so lock file updates prefer
  dependency versions that support the MSRV (#961). ([6d866b6](https://github.com/jscott3201/rusty-bacnet/commit/6d866b683f92c23fd06a0ed0d2ab4e5e17f4ccc8))

- CI's per-crate default-features check also covers the Windows and macOS
  targets, and the native Windows job stops the Compatibility Appraiser that
  upset test timing (#981, #1003). ([b28c16f](https://github.com/jscott3201/rusty-bacnet/commit/b28c16ffba4dc8a8672c1a31ccda0c8f15869c02))

- A COV-multiple context keeps up to about four notifications of timestamped
  changes, under a memory ceiling; overflow drops the oldest, never a
  reference's newest or partly sent one, counted in
  `CovCounters::timed_changes_dropped` and warned once per cause (#1039,
  #1163, #1197, #1287, #1357). ([a8450ee](https://github.com/jscott3201/rusty-bacnet/commit/a8450ee759a7ba9bcbec6826fff63596c9dc8cdf))

- Test-only: the endpoint Device-write, benchmark hub-restart and BBMD tests
  no longer fail when another socket takes their port (#1068). ([6bf9a0e](https://github.com/jscott3201/rusty-bacnet/commit/6bf9a0ecbcf51dd36d30fe8b39927c9903df83d3))

- Test-only: the BBMD restart and port-release tests rerun on fresh ports when
  another socket takes the port between the stop and the bind (#1070). ([499dd0c](https://github.com/jscott3201/rusty-bacnet/commit/499dd0c803eb2e075ad7c2ecf429153cf35297c8))

- Test-only: the SC hub shutdown and B/IP restart tests rerun on fresh ports
  the same way, through test-only `port_ownership` helpers shared in
  `bacnet-transport` (#1070, #1095). ([499dd0c](https://github.com/jscott3201/rusty-bacnet/commit/499dd0c803eb2e075ad7c2ecf429153cf35297c8))

- The Python and Rust API docs give Network Port snapshots, the SC heartbeat
  and identity settings and the Audit Reporter their own headings (#1071). ([499dd0c](https://github.com/jscott3201/rusty-bacnet/commit/499dd0c803eb2e075ad7c2ecf429153cf35297c8))

- **Breaking (wire, Rust API):** Access Credential and Access Door serve every
  required row of their tables. Credential_Status is derived from
  Reason_For_Disable, a door command outside the four BACnetDoorValue values
  is refused, and a pulse unlock relinquishes after its pulse time (#1073,
  #979). ([42e4528](https://github.com/jscott3201/rusty-bacnet/commit/42e45288181d8fa383c5b41fce6de387bdb034a1))

- The running server's Device read view forwards every read-only
  `BACnetObject` query to the object it wraps, and a test fails when one isn't
  forwarded (#1076). ([436dd01](https://github.com/jscott3201/rusty-bacnet/commit/436dd01dd5ff577d5cccf2a15e0ca91639969a94))

- **Breaking (wire):** Audit Log serves Log_Buffer through ReadRange by position, sequence or time, and
  ReadProperty answers it with READ_ACCESS_DENIED. ReadRange references and First Sequence Number are
  `u64` (#1092). ([e49a6f3](https://github.com/jscott3201/rusty-bacnet/commit/e49a6f35072009ee10dd2333a262039b41225c02))

- **Breaking (Python API):** a transport I/O failure raises
  `BacnetTransportError`, a subclass of both `BacnetError` and `OSError` that
  carries `errno`, and the message loses its `transport error:` prefix
  (#1120). ([b9ae0e2](https://github.com/jscott3201/rusty-bacnet/commit/b9ae0e2ef2b38111252b47cddaf550d520522de2))

- **Wire and Rust API:** Access Door keeps Door_Alarm_State to NORMAL and its
  alarm and fault values, outside its masked values, refusing other states from
  the application and from clients (#1149). ([a81304f](https://github.com/jscott3201/rusty-bacnet/commit/a81304f82c9a7d51a0d8b8f5d325ba698d6f5e33))

- **DCC source restriction entry length:** `DccSourceRestriction` and the
  Python `dcc_source_restriction` keyword refuse an entry longer than
  `BACnetAddress::MAX_MAC_LEN` (18 octets), which could never match a source
  (#1157). ([0696eb8](https://github.com/jscott3201/rusty-bacnet/commit/0696eb861cae65a1c4a855bdb0ddbcc4c48aa3fb))

- Reading a Group's Present_Value charges every member row to the request's
  ReadPropertyMultiple work limit, so a request that would pass it is aborted
  with OUT_OF_RESOURCES (#1172). ([15a787f](https://github.com/jscott3201/rusty-bacnet/commit/15a787fb2dc82d3811ce3d6a8070304a7f444d36))

- Changelog entries are one or two high-level sentences naming the issue,
  which `changelog.py check` enforces, and `assemble` links each entry to its
  GitHub commit (#1188). ([942c31f](https://github.com/jscott3201/rusty-bacnet/commit/942c31fe510373660b07bdf1b0f40ceb216ae4d4))

- **Rust and Python API:** `CovPolicy` and the Python `cov_policy` keyword
  refuse a reserved peer or recipient MAC longer than 18 octets, which could
  never match a subscriber (#1199). ([981024a](https://github.com/jscott3201/rusty-bacnet/commit/981024a31d3bcb15fcb5d84136a4fb4c2d16e546))

- With several Devices in the database, Audit Reporters, Audit Log receipt and
  forwarding, endpoint Device writes and the standalone PICS treat the lowest
  as this device, as wildcard reads already do, where they used to refuse or
  pick any one ([details](docs/rust-api.md#databases-with-several-devices), #1204). ([0897982](https://github.com/jscott3201/rusty-bacnet/commit/089798289ead647e370c92189dd2af85a1f05c18))

- **Breaking (wire, Rust API):** Trend Log Multiple refuses COV logging, over
  the wire and through `set_logging_type`, which returns `Result`; both trend
  objects' `set_logging_type` take a `LoggingType`, and a log with a
  proprietary Logging_Type is no longer polled (#1235). ([72c1770](https://github.com/jscott3201/rusty-bacnet/commit/72c17700434f51678eab44474bc41bbbe4e5f7e6))

- **Wire:** an Audit Log Log_Enable write whose commit fails is refused with a
  device error instead of a generic one, as Buffer_Size writes are (#1238). ([3acf048](https://github.com/jscott3201/rusty-bacnet/commit/3acf0488d3bf760ad00eaefca008d73c857e4c43))

- **Rust and Python API:** `AuditLogObject::new` and Python `add_audit_log` reopen
  a log with the Buffer_Size it stored, which a peer may have written, instead of
  failing when `buffer_size` differs; a warning names both sizes (#1238). ([3acf048](https://github.com/jscott3201/rusty-bacnet/commit/3acf0488d3bf760ad00eaefca008d73c857e4c43))

- **Rust API:** `GroupObject::add_member` returns a `GroupMemberRefusal`
  naming the rule a member breaks (#1250). ([53f39c1](https://github.com/jscott3201/rusty-bacnet/commit/53f39c1cc1d4ac511cd8227cc80ddc7687d67c48))

- **Breaking (Rust API):** `BACnetLightingCommand` takes a `LightingOperation` and a
  `u8` priority, gains a codec in `bacnet_encoding::constructed`, and Lighting Output
  gains `set_lighting_command` and `lighting_command` (#1263). ([91ce62a](https://github.com/jscott3201/rusty-bacnet/commit/91ce62a13f533db07b8a6c5586c2facf75edeb03))

- **Rust API:** `TimeSyncSourceRestriction` refuses an entry longer than 18
  octets, which could never match a source (#1266). ([cf0d55a](https://github.com/jscott3201/rusty-bacnet/commit/cf0d55ae8c5788195aaee9fe3dac00566c6c2aaa))

- **Breaking (Rust API):** routed confirmed requests and the routed-path limit
  methods refuse a router MAC, local source MAC or DADR longer than 18 octets
  before the path is reserved, instead of failing later (#1267). ([cf0d55a](https://github.com/jscott3201/rusty-bacnet/commit/cf0d55ae8c5788195aaee9fe3dac00566c6c2aaa))

- Durable saves run on a writer thread of their own, so a slow disk no longer holds the object
  database lock; a list that can't be saved is still refused, an Audit notification is acknowledged
  only once durable, and `stop()` waits for queued saves (#1270, #1363). ([1d3eb21](https://github.com/jscott3201/rusty-bacnet/commit/1d3eb211c7700a20b59320ddf968c4fe8c269744))

- **Breaking (Rust API):** `EventLogDatum::Notification` holds a typed
  `EventNotificationRequest`, now in bacnet-types with its codec in
  bacnet-encoding. `decode_event_log_record` refuses a notification that isn't
  a valid request, but drops an unreadable message text (#1276). ([ea05d58](https://github.com/jscott3201/rusty-bacnet/commit/ea05d5890885085fd54f7e3e3f6a0d186434fda2))

- **Breaking (Rust API):** routed confirmed requests, `add_routed_device` and
  the endpoint requester refuse DNET 0, DNET 65535 and an empty DADR before any
  path or transaction state is taken, instead of sending a request no single
  device can answer (#1278). ([0618115](https://github.com/jscott3201/rusty-bacnet/commit/06181155fd7b7ca7992651dc2b1495692d8b034b))

- B/IP and B/IPv6 also take an Original-Unicast-NPDU's group-delivery flag from the address it was
  sent to (#1301). ([ccec56f](https://github.com/jscott3201/rusty-bacnet/commit/ccec56fc3d243a73b286c2333ae11179171300c2))

- **Rust API:** the ReadAccessSpecification, BACnetChannelValue, audit
  notification and formal Error body decoders report contents cut short as
  `Error::BufferTooShort` and a fixed-size field of the wrong length as
  `Error::Decoding`; Python error messages change, peer replies don't (#1303). ([c8830e3](https://github.com/jscott3201/rusty-bacnet/commit/c8830e320963a18028d798f8a26f896f01567ac9))

- **Rust API:** `bacnet_encoding::constructed::tagged` is public, and the
  service decoders read their parameters with it in place of their own
  helpers, so a member read through it that is cut short is
  `Error::BufferTooShort`; Python error messages change, peer replies don't
  (#1304). ([c5ab51e](https://github.com/jscott3201/rusty-bacnet/commit/c5ab51eb677d00887d549c27e8975e36b91829aa))

- **Breaking (Python API):** Recipient_List, a Group's members and
  Present_Value, a Command's Action and the other constructed lists the
  binding writes read as typed values. In 0.11.0 a local read gave the stored
  octets or flat list, and a client read only the first application-tagged
  value (#1310). ([e04ef28](https://github.com/jscott3201/rusty-bacnet/commit/e04ef2883cafe4f8b1a3958a3b5395928723a183))

- **Breaking (Rust API):** the Loop and Pulse Converter references read as
  `PropertyValue::ApplicationData`, and `decode_setpoint_reference` takes an empty value
  as no reference and refuses an empty frame (#1312). ([808e0c2](https://github.com/jscott3201/rusty-bacnet/commit/808e0c2903b79898c17009d9f583c1986c248fe0))

- **Breaking (wire):** device reference properties share one decode: anything after a single reference, a Trend Log's included, is INVALID_DATA_ENCODING, and a Staging target of another datatype INVALID_DATA_TYPE (#1313). ([7ade5e3](https://github.com/jscott3201/rusty-bacnet/commit/7ade5e36df847e9d7909ff6d4b9d7615824cd0f4))

- A Schedule's written reference list is decoded whole and held to its cap before any member's Device check, so a malformed member or the cap wins over an earlier member's refusal (#1313). ([7ade5e3](https://github.com/jscott3201/rusty-bacnet/commit/7ade5e36df847e9d7909ff6d4b9d7615824cd0f4))

- `NetworkLayer` sends that name a destination network refuse network 0 with an error saying so,
  before encoding or sending anything (#1314). ([ccec56f](https://github.com/jscott3201/rusty-bacnet/commit/ccec56fc3d243a73b286c2333ae11179171300c2))

- **Rust API:** The mutation authorizer decides each Channel write of an
  inbound WriteGroup; `DenyAll` denies them, and the decisions are counted
  (#1319). ([cbe62f3](https://github.com/jscott3201/rusty-bacnet/commit/cbe62f311b478671b7cafadb789affb2fbf238c9))

- **Breaking (Rust API):** `CovAckResult::Error` carries the refusing answer as a `Refusal`: the Error class and code, or the Reject or Abort reason (#1323). ([0863c0f](https://github.com/jscott3201/rusty-bacnet/commit/0863c0f590582684016b70b3ff1f89442509b2a5))

- **Rust API:** decoders report contents cut short as `Error::BufferTooShort`
  inside constructed frames, Error PDUs and timestamps too, and check a
  fixed-size application value's length before its contents. Python error
  messages change; peer replies don't (#1333). ([d54b143](https://github.com/jscott3201/rusty-bacnet/commit/d54b143114dbc71de28731df2362893a34824393))

- `NetworkLayer` routed and on-issuance sends refuse destination network 0xFFFF paired with a
  device address, naming the error, before encoding or sending anything (#1340). ([6d08557](https://github.com/jscott3201/rusty-bacnet/commit/6d08557f5bcffb5da3b43d5b96fca9ea8e58cc73))

- **Wire, Breaking (Rust API):** A Channel reads a remote member's datatype and
  coerces its value to it, so a remote Binary Output takes REAL 1.0 as ACTIVE;
  an unanswered read fails the member unsent, a refused one sends the value as
  written. `CovAckResult` gains `Data` (#1342). ([cbe62f3](https://github.com/jscott3201/rusty-bacnet/commit/cbe62f311b478671b7cafadb789affb2fbf238c9))

- **Breaking (Python API):** Access Zone Entry_Points and Exit_Points and
  Access User Credentials read as `device_object_reference` values, an
  `ObjectIdentifier` or a `(device, object)` pair, where a 0.11.0 local read
  gave plain object identifiers (#1344). ([b352d84](https://github.com/jscott3201/rusty-bacnet/commit/b352d8488073935271ce2b62a9f21029b6c211f5))

- **Breaking (Python API):** Date_List, schedules, timestamps, Value_Source
  and the other constructed properties in
  [the Python API guide](docs/python-api.md#typed-constructed-values) read as
  typed values. In 0.11.0 a local read gave the stored octets or flat list,
  and a client read only the first application-tagged value (#1345). ([b352d84](https://github.com/jscott3201/rusty-bacnet/commit/b352d8488073935271ce2b62a9f21029b6c211f5))

- **Breaking (wire, Rust API):** Trend Log refuses COV logging until the
  stack can do it (#1480), whether asked through Logging_Type or by writing a
  polled log's Log_Interval to zero; `TrendLogObject::set_logging_type`
  returns `Result` (#1354). ([1be8248](https://github.com/jscott3201/rusty-bacnet/commit/1be824832f0d675a17f3f3cf9846eb230287c57b))

- **Wire:** Once the client knows its network's number, `confirmed_request_routed` to that number
  ignores `router_mac` and sends the request straight to the DADR (#1358). ([f0c8d74](https://github.com/jscott3201/rusty-bacnet/commit/f0c8d74ce75c5cb897a613e53de97e7af83f544d))

- **Breaking (Python API):** an integer argument outside the type of the field
  it fills raises `OverflowError` everywhere, as a mapping value or tuple
  member as well as a parameter, instead of `ValueError` or
  `BacnetProtocolError` on some paths (#1360). ([b352d84](https://github.com/jscott3201/rusty-bacnet/commit/b352d8488073935271ce2b62a9f21029b6c211f5))

- **Breaking (Rust API):** the bacnet-services decoders that still read tags
  inline use `bacnet_encoding::constructed::tagged`, so a member they read
  that is cut short is `Error::BufferTooShort`; `tags::decode_optional_context`
  is removed. Peer replies don't change (#1374). ([d682790](https://github.com/jscott3201/rusty-bacnet/commit/d68279070d0a21da717d84f10db7854b59a2f10b))

- `NetworkLayer` routed and on-issuance sends refuse destination network 0xFFFF
  with no device address too, pointing to `broadcast_global_apdu`, since a
  unicast global broadcast reaches only one router (#1380). ([520abe7](https://github.com/jscott3201/rusty-bacnet/commit/520abe781edc7613dfb2a38e0c8a20e2b31d6cdd))

- **Breaking (Rust API):** A value written directly to a Loop or Pulse
  Converter reference is decoded like a device reference, so a malformed list
  gets the same refusal code and an empty list clears Setpoint_Reference;
  WriteProperty answers are unchanged (#1395). ([8174d11](https://github.com/jscott3201/rusty-bacnet/commit/8174d1172eaf150a7d5a187578f1ce5703b1aa77))

- **Breaking (Rust API):** `BACnetServer::comm_state()` returns the new
  `DccState` (`Enable` or `DisableInitiation`) instead of a raw `u8`, since the
  server refuses DISABLE; the unreachable DISABLE request drops are gone
  (#1399). ([e9472a8](https://github.com/jscott3201/rusty-bacnet/commit/e9472a845f846dbb32285fdfbbc8e352d59dcac5))

- **Breaking (Rust API):** durable saves finish on a writer thread, so a `BACnetServer` dropped
  without `stop()` returns before storage settles, and in async code it hands its object database
  to the blocking pool rather than block a Tokio worker (#1270, #1409). ([9a24975](https://github.com/jscott3201/rusty-bacnet/commit/9a24975c693bb99f132fedcf73fe8474cbbb8263))

- **Wire:** an Accumulator without a configured Prescale no longer reads it as
  NULL; the property is absent until the application sets one (#1417). ([5555911](https://github.com/jscott3201/rusty-bacnet/commit/55559112ff4daadbb7570f8c29d3839ab53750a2))

- **Breaking (wire):** an unset Loop, Pulse Converter, Trend Log, Averaging or
  Event Enrollment reference reads as a reference to instance 4194303, which
  clears one when written, and a NULL written to it, or to Fault_Parameters,
  succeeds and changes nothing (#1417). ([5555911](https://github.com/jscott3201/rusty-bacnet/commit/55559112ff4daadbb7570f8c29d3839ab53750a2))

- **Python API:** reading an unset reference property returns
  `application_data` naming instance 4194303 instead of null, and
  `write_property_local` of null on one leaves it as it is (#1417). ([5555911](https://github.com/jscott3201/rusty-bacnet/commit/55559112ff4daadbb7570f8c29d3839ab53750a2))

- **Breaking (Rust API):** `BACnetServer::write_local` returns `Err` for an
  array index on a property that isn't an array or that the object doesn't
  have, where it used to write the property (#1426). ([be29d40](https://github.com/jscott3201/rusty-bacnet/commit/be29d40796389a10b85e418044307490bf0c2948))

- **Rust API:** `NotificationClass` and `AccessRightsObject` stay `UnwindSafe` and
  `RefUnwindSafe` when built with persistence (#1428). ([3bb57d6](https://github.com/jscott3201/rusty-bacnet/commit/3bb57d6f1eb518ed6c2b8010c33934d909a7133a))

- **Wire:** Multi-state Input and Value refuse an Alarm_Values entry past
  Number_Of_States with VALUE_OUT_OF_RANGE naming the element, over
  WriteProperty, the list services and CreateObject, instead of storing it
  (#1429). ([fe20bc5](https://github.com/jscott3201/rusty-bacnet/commit/fe20bc58092d5e07ad4d7e6b7796f60696472854))

- **Breaking (Python API):** `BACnetServer.comm_state()` returns
  `EnableDisable.ENABLE` or `EnableDisable.DISABLE_INITIATION` instead of 0 or 2
  (#1431). ([eeb9dd9](https://github.com/jscott3201/rusty-bacnet/commit/eeb9dd9c7fe2f666423d82a378a42592352367f1))

- **Rust API:** `ScheduleWrite` has a public `retry` field, set
  when a Schedule offers its value again only to the references that refused
  it (#1436). ([c223214](https://github.com/jscott3201/rusty-bacnet/commit/c2232141aa2e42d2ec0d641a7542fde6d443ad46))

- A Schedule whose reference was refused because the object it names didn't
  exist offers that object its value as soon as it is created, by CreateObject
  or a local `ObjectDatabase::add`, instead of at the next 60-second pass
  (#1440). ([5555911](https://github.com/jscott3201/rusty-bacnet/commit/55559112ff4daadbb7570f8c29d3839ab53750a2))

- **Breaking (wire, Rust API):** State_Text written whole on a multi-state
  object, by WriteProperty, WritePropertyMultiple or a CreateObject without
  Number_Of_States, or its size at index 0, sets Number_Of_States, refusing
  a shrink that would strand a state the object holds (#1443). ([d63feb9](https://github.com/jscott3201/rusty-bacnet/commit/d63feb908613f0550d858a19bef70a25ebc67796))

- **Breaking (Rust API):** `Error::Decoding` carries a `DecodingKind`,
  `Error::InvalidTag` is gone, and server handlers return a request's decode
  error as its `Error::Reject`. AtomicReadFile-ACK count, stream and trailing
  faults are decoding errors, not `Error::Reject` (#1446). ([d54b143](https://github.com/jscott3201/rusty-bacnet/commit/d54b143114dbc71de28731df2362893a34824393))

- **Python API:** an AtomicReadFile-ACK with more or fewer records than its
  count, or octets after its data, raises `BacnetError`, where it raised
  `BacnetRejectError` as if the device had rejected the request (#1446). ([d54b143](https://github.com/jscott3201/rusty-bacnet/commit/d54b143114dbc71de28731df2362893a34824393))

- The samples in `examples/rust/samples` are workspace members outside the
  default build. They share the workspace's `Cargo.lock` instead of keeping
  their own, which could go stale, and CI lints and tests them with the rest
  of the workspace (#1406, #1450). ([78fd518](https://github.com/jscott3201/rusty-bacnet/commit/78fd51855e00cf82c1b14154acfc6014a23c67ce))

- **Wire:** A DCC or time-sync allowlist entry routed through the server's known network number
  also admits that station's direct requests, and time sync's per-source budget counts a station's
  direct and relayed requests as one source (#1458). ([b07dc35](https://github.com/jscott3201/rusty-bacnet/commit/b07dc359cf5d2d0c43317b31462910b7d14e225d))

- **Python API:** `configure_audit_recipient` accepts an Address on network 0 or on one numbered
  1 to 65534, so a server can report to a logger named by its own network's number (#1460). ([b07dc35](https://github.com/jscott3201/rusty-bacnet/commit/b07dc359cf5d2d0c43317b31462910b7d14e225d))

- Issues, pull requests and CI moved from a private Forgejo to GitHub, keeping
  every issue number (#1472). Linux CI runs on GitHub-hosted runners, a PR
  merges only when its `CI OK` and `Native OK` checks pass, and runs on dev
  prune superseded Actions caches (#1471). ([06ff246](https://github.com/jscott3201/rusty-bacnet/commit/06ff2463aa83328f31afdc0004db4360540a4bf6))

- **Breaking (Rust API):** `NetworkLayer` broadcasts only an
  Unconfirmed-Request, naming any other PDU type it refuses, as does a routed
  send with no DADR; `send_apdu_routed_via_local_broadcast` refuses an empty
  DADR. A confirmed call to a broadcast or group address fails in Rust and
  Python (#1479). ([5906270](https://github.com/jscott3201/rusty-bacnet/commit/5906270d083661dee9943b7c7302a5875533e1dd))

- **Breaking (Rust API):** `WhoIsRequest` and `WhoHasRequest` hold one
  `range: Option<DeviceInstanceRange>`, which the client's `who_is`,
  `who_is_directed`, `who_is_network` and `who_has` take as one argument, so
  a request can't carry one limit, or send one past instance 4194303 (#1483). ([5906270](https://github.com/jscott3201/rusty-bacnet/commit/5906270d083661dee9943b7c7302a5875533e1dd))

- The server drops a Who-Is or Who-Has that doesn't decode before spawning a
  task for it, and counts it in the new `DiscoveryCounters::malformed_dropped`
  (#1483). ([5906270](https://github.com/jscott3201/rusty-bacnet/commit/5906270d083661dee9943b7c7302a5875533e1dd))

- **Rust API:** `DiscoveryCounters` is `#[non_exhaustive]`, so
  counters can be added without a break (#1493). ([df0f8b8](https://github.com/jscott3201/rusty-bacnet/commit/df0f8b878577ae71b68ce52ea860bf7be1deeb33))

- **Breaking (Rust API):** Building a `BACnetServer` fails when a
  `DeviceBinding`, as the device's own MAC or its router's, is any group
  address of the link, such as a multicast address or the broadcast IP at
  another port, not only its broadcast; the error names the device (#1493). ([df0f8b8](https://github.com/jscott3201/rusty-bacnet/commit/df0f8b878577ae71b68ce52ea860bf7be1deeb33))

- **Python API:** `BACnetServer.start()` raises `BacnetError`, naming the
  device and the address, when `add_device_binding` gave a multicast address,
  255.255.255.255 or the broadcast IP at another port (#1493). ([df0f8b8](https://github.com/jscott3201/rusty-bacnet/commit/df0f8b878577ae71b68ce52ea860bf7be1deeb33))

- **Breaking (Python API):** a `PropertyValue` date reads with the full year
  (2026, not 126) and an unspecified year as 255 (`UNSPECIFIED`); and
  `time_synchronization` and `utc_time_synchronization` take only a
  specific date and time, raising `ValueError` otherwise (#1501). ([17404bb](https://github.com/jscott3201/rusty-bacnet/commit/17404bb55178e00727f2431bc2ccbc44a87599ad))

- RPM, GetAlarmSummary, GetEnrollmentSummary, AtomicReadFile, ReadRange,
  GetEventInformation and AtomicWriteFile get local payload and response
  budgets; see the
  [service budget index](docs/request-admission.md#delivered-service-budgets).

- **Breaking (Rust and Python API):** a configured server's DCC authorization
  defaults to deny all, even with the right password, until a `DccPolicy` mode
  (Python: `dcc_policy`) is chosen.

- **Wire:** B/IPv6 with `::` or no interface picks one usable link and
  address, keeps its traffic on that link, and fails startup when the choice
  is ambiguous; it used to ask the routing table for an address and fall back
  to `::1`. ([3bdf951](https://github.com/jscott3201/rusty-bacnet/commit/3bdf9510caa0dcdca4df8d163cbf0693da196ad4))

- **Rust and Python API:** multi-device RP, RPM and WP batch limits take
  `Option<NonZeroUsize>` in Rust, and Python refuses zero with `ValueError`;
  `None` still means 32.

- The tracked repository-local `.codex/` configuration and agent profiles are
  removed.

- **Rust API:** `BACnetObject::configure_audit_reporter_internal` takes all
  five Reporter settings at once.

- **Rust and Python API:** WriteProperty request encoding returns `Result` and
  refuses priorities outside 1 to 16 before anything is sent.

### Removed

- **Breaking (Rust API):** `bacnet_server::handlers::handle_device_communication_control`
  is gone; no server called it, and it stored the DCC state as a raw integer under
  the permissive rules (#1430). ([eeb9dd9](https://github.com/jscott3201/rusty-bacnet/commit/eeb9dd9c7fe2f666423d82a378a42592352367f1))

- The conformance ledger, its generated pages (the support summary and the
  draft PICS and BIBBs) and their tooling are removed while conformance
  reporting is reworked for the docs website, whose
  [support page](https://jscott3201.github.io/rusty-bacnet/project/support/#whats-supported)
  summarizes what is supported. ([4b8a17a](https://github.com/jscott3201/rusty-bacnet/commit/4b8a17a99c11dd6704eac73f5b764d7d6fbc0c16))

### Fixed

- **Rust and Python API:** endpoint clients send ReadPropertyMultiple through
  the shared read path, with ordered ACK correlation and one source READ
  record per reference; RPM request encoding returns `Result` (#780).

- Target Audit Reporters can carry an optional Maximum_Send_Delay and Send_Now
  pair that batches ordinary records; see
  [delayed target Audit reporting](docs/delayed-target-audit.md) (#783).

- **Python API:** RP, RPM and WP batch results carry a zero-based
  `request_index`, and their item errors are typed `BacnetError` instances
  instead of strings (#788).

- **Breaking (Rust API):** single-property COV subscribe methods take a
  `NonZeroU32` lifetime, and the server refuses a zero lifetime with
  VALUE_OUT_OF_RANGE (#802).

- **Wire and Rust API:** SubscribeCOV request encoding returns `Result` and
  refuses a lifetime without a confirmed-notification mode, and the server
  refuses that shape too (#805).

- **Rust and Python API:** `SubscribeCOVPropertyMultipleRequest::encode`
  returns `Result` and validates the whole request first, and Python validates
  every entry before it sends anything (#808).

- **Wire:** an Analog or Binary Value Audit policy change reserves its
  notification before committing, and is refused with SERVICE_REQUEST_DENIED
  when it can't (#809).

- **Breaking (Rust API):** COV compares a typed sample with validated
  Status_Flags, so a status-only change passes the threshold and a late
  unconfirmed send can't replace a newer one; `last_notified_observation`
  replaces `last_notified_value` and its setter (#810, #817, #826, #833,
  #840).

- **Rust API:** COV subscription identity distinguishes exact endpoints,
  subscription families, array indexes and confirmed forms, and table lookup
  and cancellation take typed keys (#812).

- **Breaking (Rust API):** Event Enrollment evaluation reports through one
  `evaluate_event_enrollments_report`, which now includes reliability results;
  the duplicate detailed API is gone (#815).

- **Wire:** a finite COV notification no longer rounds a remaining lifetime
  under one second down to zero, which means indefinite (#819).

- **Wire:** specialized commandable Value_Source COV for AO, AV, BO, BV, MSO
  and MSV: reports carry Value_Source, Last_Command_Time and
  Current_Command_Priority with Present_Value and Status_Flags (#823).

- **Rust API:** the typed ValueSource codec prerequisite for #824:
  `BACnetValueSource::Object` carries a `BACnetDeviceObjectReference`, encoded
  by `encode_value_source` and `decode_value_source` (#824).

- **Breaking (Rust and Python API):** a six-family command-source producer
  tracks the source of each command on Analog, Binary and Multi-state Outputs
  and Values, and local writes name their source (#824).

- With several Device objects in the database, wildcard Device reads, COV
  lists, discovery and notifications consistently pick the lowest instance
  (#832).

- **Wire:** COV-multiple contexts match the original client whichever router
  it came through (#833).

- The served Device's service bits, COV lists, Property_List and RPM rows come
  from the server that runs them, and writes to these fields are refused
  (#834).

- **Wire:** a ReadPropertyMultiple response to a wildcard Device request names
  the concrete Device in each result (#835).

- PICS property rows combine every configured instance of an object type and
  sort by property ID (#838).

- **Wire:** ordinary COV subscriptions match the original recipient across
  routers (#840).

- **Breaking (wire):** Priority_Array is read-only on every commandable
  object; command or relinquish through Present_Value with a priority (#842).

- **Breaking (Rust and Python API):** `ObjectIdentifier` validates its object
  type and instance at construction, and `new_unchecked` is gone (#847).

- **Rust and Python API:** direct B/IP endpoints send WriteProperty through
  the shared requester with source Audit WRITE records, and callers state
  `Commandability` (Python: `commandability=`) (#852).

- Present but empty Audit Target_Value and Current_Value fields stay distinct
  from absent values and from NULL (#853).

- **Wire:** timestamped COV-multiple reports carry each change's commit time
  and keep it until delivered, honouring Max_Notification_Delay. An oversized
  report splits in capture order, value by value if need be; a value no
  notification can carry is dropped (#856, #986, #1008, #1090).

- **Python API:** the remaining 104 native methods that return futures are
  typed `def -> Awaitable[T]` instead of as coroutines (#858).

- Python B/IP, SC and MS/TP endpoint startup and close go through one owner,
  so close joins startup and a second start can't open a second transport
  (#861).

- **Rust API:** an explicitly registered NORMAL B/IP Network Port follows its
  actual bind and resolves wildcard reads (#863).

- NORMAL B/IP full servers and endpoints discover and learn their local
  Network Number, taking configured provenance only from explicit registration
  (#875, #863).

- **Python API:** the remaining 43 native futures that produce nothing now
  return `None` instead of an empty tuple (#865).

- **Breaking (Rust and Python API):** raw Network Port construction is
  replaced by a configured, unbound IPV4/NORMAL snapshot; Python uses
  `add_bip_network_port` (#867).

- **Wire:** a write of a property a built-in object doesn't have returns
  UNKNOWN_PROPERTY instead of a write-access error (#870).

- A full server's shutdown retires I-Am admission, joins admitted sends and
  stops its own transport, so a retained broadcaster handle no longer keeps
  the socket alive (#872).

- Full servers and shared endpoints on every other built-in link answer and
  learn local Network Number controls, each starting UNKNOWN (#879). ([a8194c1](https://github.com/jscott3201/rusty-bacnet/commit/a8194c1425cd192d59cee2ff010a296ff26ad6df))

- **Breaking (wire, Rust and Python API):** Default_Color, Default_Color_Temperature
  and Color_Command use their standard property identifiers 4194330, 4194331 and
  4194334 instead of 508 to 510, which name Network Port properties (#887). ([97baf49](https://github.com/jscott3201/rusty-bacnet/commit/97baf4921afafc2ae9018a0dd68706de4e879bcd))

- **Breaking (Rust API):** An Event Enrollment reference may name a property
  identifier above 4194303, where ASHRAE assigns some, such as Default_Color
  (#887). ([97baf49](https://github.com/jscott3201/rusty-bacnet/commit/97baf4921afafc2ae9018a0dd68706de4e879bcd))

- Changes committed by background tasks, such as alarm confirmations,
  reliability changes and schedule writes, reach COV subscribers at once
  (#889).

- **Wire:** COV criteria report only an actual change, so binary, multi-state
  and zero-increment subscribers no longer get repeats of the same value
  (#889).

- B/IP and B/IPv6 transports bound to port 0 no longer set `SO_REUSEADDR`,
  which on Linux could let two sockets share an ephemeral port and lose
  replies (#892).

- **Wire:** a confirmed COV notification advances the subscriber's baseline
  only once acknowledged, and a failed one is reported again after a hold-off
  (#896, #923). ([3598b86](https://github.com/jscott3201/rusty-bacnet/commit/3598b8644648ccbdbf6c97453594acb5e0a1a771))

- BACnet/SC connections disable Nagle's algorithm, so a small message no
  longer waits on the peer's delayed ACK; the transport tests run more than
  twice as fast on Linux CI (#900). ([1b99550](https://github.com/jscott3201/rusty-bacnet/commit/1b9955044bfb2876af3e6994283555169d43b6b8))

- **Breaking (wire, Rust and Python API):** the Who-Am-I, You-Are, VT and
  WriteGroup codecs encode as the Clause 21 grammar does, so conformant peers
  can decode them, and their request types change to match (#912). ([5ffc8a1](https://github.com/jscott3201/rusty-bacnet/commit/5ffc8a1a00c718762246839cba088b8c813d7f6e))

- **Breaking (Rust API):** the PICS generator's `CharacterSet` offers exactly
  Annex A's six character sets with their Annex A labels: `DbcsMs` and `Ansi`
  are gone, and `DbcsIbm` and `Jisx0208` become `IbmMicrosoftDbcs` and
  `JisX0208` (#913). ([83b3639](https://github.com/jscott3201/rusty-bacnet/commit/83b3639eeb2af753950a9913c5a38838865994d8))

- **Wire:** a B/IP BBMD forwards its own broadcasts to its BDT peers and
  foreign devices, takes its own address from its BDT when bound to `0.0.0.0`,
  and no longer rebroadcasts a broadcast Forwarded-NPDU locally (#937, #952). ([873fd0c](https://github.com/jscott3201/rusty-bacnet/commit/873fd0cc97b25f0d137ffa30fb27698e39f3be8a))

- The `bacnet` CLI no longer overflows the main thread's stack on Windows
  (#950). ([7abb5e4](https://github.com/jscott3201/rusty-bacnet/commit/7abb5e451793bca30c923e2244e6bba93efea336))

- A BACnet/SC dial to a host name with several addresses races them, Happy
  Eyeballs style, instead of trying each in turn (#950). ([7abb5e4](https://github.com/jscott3201/rusty-bacnet/commit/7abb5e451793bca30c923e2244e6bba93efea336))

- A peer that the SC hub or a direct-connection listener refuses during the
  TLS handshake can now read the alert that says why, instead of seeing a
  connection reset (#950). ([7abb5e4](https://github.com/jscott3201/rusty-bacnet/commit/7abb5e451793bca30c923e2244e6bba93efea336))

- On Windows, a B/IP or B/IPv6 transport on an ephemeral port sets
  SO_EXCLUSIVEADDRUSE, so another socket can't take its unicast (#950). ([7abb5e4](https://github.com/jscott3201/rusty-bacnet/commit/7abb5e451793bca30c923e2244e6bba93efea336))

- On Windows, a B/IP transport bound to `0.0.0.0` lists the host's IPv4
  addresses and accepts only unicast addressed to one of them, as on Linux and
  macOS (#952).

- Starting a server, client or SC connection, and running the CLI, take much
  less stack in a debug build, and the native jobs now test with 1 MiB thread
  stacks (#953). ([943cc20](https://github.com/jscott3201/rusty-bacnet/commit/943cc2071b05b7942c63d4cb9849db564bf3a353))

- **Wire:** Loop, Schedule and both Trend Log object types compute
  Status_Flags from their state instead of always reading all FALSE, and a
  Loop's flag changes reach COV subscribers (#978). ([d5f0be7](https://github.com/jscott3201/rusty-bacnet/commit/d5f0be714354749fd13483501e553bbdd8c2498e))

- **Breaking (wire):** the Access Credential no longer serves Present_Value,
  which its table doesn't define; read Credential_Status instead (#979). ([badb67c](https://github.com/jscott3201/rusty-bacnet/commit/badb67cce780470d1b952503642ac2f1561bd288))

- **Breaking (wire, Rust API):** the Elevator Group's Landing_Call_Control and
  Landing_Calls carry BACnetLandingCallStatus values, and the unused
  `BACnetAssignedLandingCalls` is removed (#980). ([c3bce1f](https://github.com/jscott3201/rusty-bacnet/commit/c3bce1f0bef2887d82760f2c6d48b89fbed83042))

- **Breaking (wire):** Calendar no longer serves Status_Flags, Event_State or
  Out_Of_Service, which its table doesn't define (#984). ([cc2fc21](https://github.com/jscott3201/rusty-bacnet/commit/cc2fc21bb61138b998cf5ccf507dedf899148970))

- **Wire:** a Loop's SubscribeCOV report carries Setpoint and
  Controlled_Variable_Value, the Loop gains Controlled_Variable_Value and
  COV_Increment, and its Present_Value is writable while out of service
  (#985). ([943b8fa](https://github.com/jscott3201/rusty-bacnet/commit/943b8fabc2cdc5d358a5ce4799cc797c5e214c5e))

- **Breaking (wire):** neither Trend Log object type serves Out_Of_Service any
  longer, as their tables don't define it (#985). ([943b8fa](https://github.com/jscott3201/rusty-bacnet/commit/943b8fabc2cdc5d358a5ce4799cc797c5e214c5e))

- **Wire:** a field subscribed with timestamps no longer goes out without a
  Time_Of_Change in a timestamped COV-multiple report (#987). ([e31f7c3](https://github.com/jscott3201/rusty-bacnet/commit/e31f7c34597704b402dffa4e5044900280df93bd))

- The Python B/IP endpoint tests bind port 0 and read the bound port back
  instead of probing for a free one (#993). ([52bfdeb](https://github.com/jscott3201/rusty-bacnet/commit/52bfdeb3b6a76c2b953ff8bbfe7a7155ceb76dad))

- **Breaking (wire, Rust API):** Calendar's Date_List and the Schedule's
  calendar entries, special events, daily schedules and Effective_Period use
  their Clause 21 encodings, and Date_List is network-writable (#996). ([107e9fa](https://github.com/jscott3201/rusty-bacnet/commit/107e9fa5fe54d0c990083ac264b833b06672833f))

- **Breaking (wire):** the Elevator Group drops Status_Flags, Out_Of_Service
  and Reliability, gains the required Machine_Room_ID, and refuses a Group_ID
  above 255 (#997). ([63682c3](https://github.com/jscott3201/rusty-bacnet/commit/63682c3cdfb0f8a61dcc3cc46dc77a6589844551))

- **Wire:** the Lift's Car_Moving_Direction accepts every
  BACnetLiftCarDirection value, and a new Lift reads STOPPED (#998). ([63682c3](https://github.com/jscott3201/rusty-bacnet/commit/63682c3cdfb0f8a61dcc3cc46dc77a6589844551))

- **Wire:** AddListElement and RemoveListElement answer PROPERTY_IS_NOT_A_LIST
  when the target isn't a BACnetLIST, decided by the new
  `BACnetObject::is_list_property` (#999). ([22c6df8](https://github.com/jscott3201/rusty-bacnet/commit/22c6df893438fb5455e6726c408a436d2e48730a))

- **Breaking (Python API):** a Python process no longer crashes at exit while
  a Tokio thread completes an awaited future. The bindings bridge Tokio to
  asyncio themselves instead of through `pyo3-async-runtimes` (#1002). ([52bfdeb](https://github.com/jscott3201/rusty-bacnet/commit/52bfdeb3b6a76c2b953ff8bbfe7a7155ceb76dad))

- **Breaking (wire, Rust API):** the Lift object serves its Table 12-77 rows
  in the table's datatypes, gains the required rows it lacked, and drops
  Tracking_Value and Floor_Number (#1021). ([8b92c95](https://github.com/jscott3201/rusty-bacnet/commit/8b92c95831394b7d8e19bb683967a724c289875c))

- **Breaking (wire):** the Escalator gains the required Elevator_Group,
  Group_ID and Installation_ID rows, and its Energy_Meter_Ref becomes a
  BACnetDeviceObjectReference (#1022). ([8b92c95](https://github.com/jscott3201/rusty-bacnet/commit/8b92c95831394b7d8e19bb683967a724c289875c))

- **Breaking (wire):** ReadRange reads only BACnetLIST properties and answers
  PROPERTY_IS_NOT_A_LIST for anything else; Recipient_List and
  List_Of_Object_Property_References now page by element (#1025). ([77a0a81](https://github.com/jscott3201/rusty-bacnet/commit/77a0a8179e490b3ba49d7140ed8040cb48e0f667))

- **Breaking (wire, Rust API):** AddListElement and RemoveListElement answer
  every error with a ChangeList-Error carrying the first failed element
  number, which the client returns as `Error::Structured` and Python as
  `first_failed_element_number` (#1026). ([d697b35](https://github.com/jscott3201/rusty-bacnet/commit/d697b35ad304bb2c5eb3c0455054932a4d3119a1))

- **Breaking (wire):** AddListElement leaves an element that is already
  present alone, and RemoveListElement refuses the whole request when an
  element is missing or of another datatype (#1027). ([d697b35](https://github.com/jscott3201/rusty-bacnet/commit/d697b35ad304bb2c5eb3c0455054932a4d3119a1))

- **Breaking (wire, Rust API):** Calendar's Present_Value follows the device's
  local date, and a Schedule evaluates in Clause 12.24.4 order within its
  Effective_Period, writing typed values at Priority_For_Writing to each
  target's array index (#1029, #1028, #845). ([5dc2537](https://github.com/jscott3201/rusty-bacnet/commit/5dc2537d6cd70588f76f74e85bfd459c94cf1f55))

- **Breaking (wire):** an array-index read of the Elevator Group's
  Group_Members answers as a BACnetARRAY: index 0 is the member count, and an
  index past the end fails with INVALID_ARRAY_INDEX (#1034). ([c88f61a](https://github.com/jscott3201/rusty-bacnet/commit/c88f61afece69424171fc35e970b7aefaf6703d8))

- The Lift's Car_Door_Status and Landing_Door_Status accept writes while
  Out_Of_Service is TRUE, so a test tool can simulate the car; the door count
  stays the application's (#1035). ([c88f61a](https://github.com/jscott3201/rusty-bacnet/commit/c88f61afece69424171fc35e970b7aefaf6703d8))

- **Wire:** untimestamped COV-multiple values too large for one notification,
  such as the initial report of a large SubscribeCOVPropertyMultiple, now go
  out in several notifications that each fit (#1038). ([ccb3bad](https://github.com/jscott3201/rusty-bacnet/commit/ccb3bad0f31b7c630e080525d83b6517e023de01))

- The SC hub handshake-deadline tests run on Tokio's paused clock, and the
  B/IP BBMD and B/IPv6 VMAC-collision tests retry with a fresh port when
  another socket takes theirs (#1042, #1032). ([9d4baf4](https://github.com/jscott3201/rusty-bacnet/commit/9d4baf4b1146ec70f5958285cf1d1b7ddc64abc4))

- ReadRange on the Device's Active_COV_Subscriptions and
  Active_COV_Multiple_Subscriptions pages the live subscriptions instead of
  answering OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED (#1046). ([ec9b5a3](https://github.com/jscott3201/rusty-bacnet/commit/ec9b5a304c97b11d43467976637c0a5138c8f4d2))

- **Breaking (Rust API):** the client decodes every Clause 21 structured error
  body, so a CreateObject, SubscribeCOVPropertyMultiple,
  ConfirmedPrivateTransfer or VTClose error returns its fields instead of
  timing out (#1047). ([0f43456](https://github.com/jscott3201/rusty-bacnet/commit/0f43456afa2ae49d066aa2875d2db1524e0e4966))

- **Python API:** `BacnetProtocolError` gains the structured error fields
  `first_failed_write_attempt`, `first_failed_subscription`, `vendor_id`,
  `service_number`, `error_parameters` and `vt_session_identifiers` (#1047). ([0f43456](https://github.com/jscott3201/rusty-bacnet/commit/0f43456afa2ae49d066aa2875d2db1524e0e4966))

- **Breaking (wire):** the server answers CreateObject and
  SubscribeCOVPropertyMultiple errors with their Clause 21 error bodies
  instead of a plain class and code (#1047). ([0f43456](https://github.com/jscott3201/rusty-bacnet/commit/0f43456afa2ae49d066aa2875d2db1524e0e4966))

- **Wire:** when an object refuses an AddListElement that adds several
  elements, the ChangeList-Error names the refused element (#1048). ([436dd01](https://github.com/jscott3201/rusty-bacnet/commit/436dd01dd5ff577d5cccf2a15e0ca91639969a94))

- **Breaking (wire, Rust API):** SubscribeCOVPropertyMultiple processes its
  references in order and stops at the first failure, keeping the ones before
  it; the subscription caps are checked per reference too (#1058, #1059). ([73a3b28](https://github.com/jscott3201/rusty-bacnet/commit/73a3b28ada3d2729431d0dcb7804a8ca3d417677))

- **Wire:** SubscribeCOV covers every Table 13-1 object type the stack builds,
  adding Access Point, Credential Data Input and Load Control, and each report
  carries the values its row names (#1061). ([9a2a7b7](https://github.com/jscott3201/rusty-bacnet/commit/9a2a7b72ef4945b3ed6593753f714585a0d75753))

- **Breaking (wire):** the Loop serves the required rows it left out:
  Controlled_Variable_Units, Action, Priority_For_Writing and the three
  gain-constant units. Python's `add_loop` takes them as keywords (#1062). ([f04e5e1](https://github.com/jscott3201/rusty-bacnet/commit/f04e5e1434bcf0f4400ba35cf5b939816d9d986b))

- **Breaking (wire):** fourteen object types drop properties their Clause 12
  tables don't define, such as Out_Of_Service on Command and Notification
  Class; reading one now fails with UNKNOWN_PROPERTY (#1064). ([8a748c2](https://github.com/jscott3201/rusty-bacnet/commit/8a748c258277400eff1029183fbffbff57cbd321))

- **Breaking (wire, Rust API):** a special event priority outside 1 to 16 now
  gets VALUE_OUT_OF_RANGE instead of INVALID_DATA_ENCODING, and
  `BACnetSpecialEvent::event_priority` is a `u64` (#1087). ([122b629](https://github.com/jscott3201/rusty-bacnet/commit/122b6295263ed98daa8f360d5a3c81a1a8b3bcc5))

- **Breaking (wire, Rust API):** a Notification Class Recipient_List holds at
  most 32 destinations, and `NotificationClass::add_destination` returns
  `Result` (#1098). ([2caee31](https://github.com/jscott3201/rusty-bacnet/commit/2caee311979e4311fd7f87d4e09bee815dee50ac))

- **Breaking (wire, Rust API):** a configured recipient's MAC is at most 18
  octets, routing holds every Notification Class to the 32-destination cap,
  and the flat Recipient_List form from before #152 is gone (#1098, #1124,
  #1125). ([2caee31](https://github.com/jscott3201/rusty-bacnet/commit/2caee311979e4311fd7f87d4e09bee815dee50ac))

- **Breaking (wire):** a SubscribeCOVPropertyMultiple reference that asks for
  timestamps while the Device has no valid clock is refused on its own, in
  request order, instead of refusing the whole request (#1102). ([6a8c79a](https://github.com/jscott3201/rusty-bacnet/commit/6a8c79a18934f40e828a40902e58eb3beaa1e810))

- **Breaking (Rust API):** every SC hub start method returns
  `Error::Transport` with the OS's `io::Error` when its bind fails, instead of
  `Error::Encoding` with the error's text (#1104). ([6a8c79a](https://github.com/jscott3201/rusty-bacnet/commit/6a8c79a18934f40e828a40902e58eb3beaa1e810))

- **Breaking (wire, Rust API):** the Global Group's Group_Members and
  Present_Value go out in their Clause 21 forms, and an indexed read of its
  arrays returns one element (#1107). ([0980c10](https://github.com/jscott3201/rusty-bacnet/commit/0980c10774260915fc65845d99e8fa05b07fee5f))

- **Breaking (wire):** an Access Door accepts Door_Status, Lock_Status and
  Door_Alarm_State writes while Out_Of_Service is TRUE, so a client can
  simulate the door (#1131). ([533aad0](https://github.com/jscott3201/rusty-bacnet/commit/533aad09c2831da43a0db8274cb43d3087989d15))

- **Breaking (wire, Rust API):** Load Control shed levels, Access Point
  Access_Event_Time and Credential Data Input Update_Time and Present_Value use
  their standard datatypes, and Requested_Shed_Level accepts the standard
  write form (#1133). ([0debbca](https://github.com/jscott3201/rusty-bacnet/commit/0debbcadb03353f5b065c76b9207f97219248d33))

- **Breaking (wire, Rust API):** the Group object serves List_Of_Group_Members
  and Present_Value in their Table 12-17 datatypes, and rebuilds Present_Value
  from the members on every read (#1134). ([9217089](https://github.com/jscott3201/rusty-bacnet/commit/9217089a8c6dd561c5dcb096738f3d58a8fb42c1))

- **Breaking (wire, Rust API):** an indexed read of Subordinate_List,
  Subordinate_Annotations or Action returns one element, and Subordinate_List
  and Action elements go out in their Clause 21 forms (#1135). ([b7f1209](https://github.com/jscott3201/rusty-bacnet/commit/b7f12093227a886113ca8d63eb6f488a65e185cb))

- **Breaking (wire, Rust API):** the network layer drops and counts an NPDU
  whose DLEN or SLEN exceeds 18 octets, a router rejects one naming a DNET
  with reason 6, and `decode_npdu` returns `NpduDecodeError` (#1141). ([fe9175b](https://github.com/jscott3201/rusty-bacnet/commit/fe9175b409b011af1c95e9b02f58d3e0f001b824))

- **Wire:** an Access Door works out Secured_Status from its command, alarm,
  door and lock state on every read instead of always reading SECURED (#1148). ([03161a6](https://github.com/jscott3201/rusty-bacnet/commit/03161a636b181815c61996ab717a176855bb1875))

- **Wire:** AddListElement and RemoveListElement report a COV change the edit makes,
  as WriteProperty does, even when no event transition follows (#1149). ([a81304f](https://github.com/jscott3201/rusty-bacnet/commit/a81304f82c9a7d51a0d8b8f5d325ba698d6f5e33))

- Command and Channel runs that write back into their own object, directly or
  through others, stop after one round (#1151). ([36d8b72](https://github.com/jscott3201/rusty-bacnet/commit/36d8b7227baafbc1629420e642d16c248aeefe8c))

- **Wire:** an Averaging Object_Property_Reference naming this device is
  accepted and stored as a local reference; one naming another device is
  refused with OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED (#1153). ([db640e5](https://github.com/jscott3201/rusty-bacnet/commit/db640e5887b2f89cf381af9522de5ffef8379473))

- **Wire:** a recipient's Abort, which carries the server flag, now ends a
  confirmed notification this device sent, and an Abort with the flag clear no
  longer does (#1155). ([b8309cb](https://github.com/jscott3201/rusty-bacnet/commit/b8309cb9216be951f8e5cadb6b7a7eec0deffd2c))

- **Breaking `BACnetAddress` MAC bound (wire, Rust API):** every recipient,
  ValueSource and AuditLogQuery address codec now refuses a MAC longer than
  `BACnetAddress::MAX_MAC_LEN` (18 octets) in both directions, and the
  recipient encoders return `Result` (#1156). ([0696eb8](https://github.com/jscott3201/rusty-bacnet/commit/0696eb861cae65a1c4a855bdb0ddbcc4c48aa3fb))

- **Breaking (wire):** router rejects go back to whoever first sent
  the refused NPDU, using its SNET/SADR, and a received reject is relayed by
  its DNET/DADR (#1158). ([83cb97e](https://github.com/jscott3201/rusty-bacnet/commit/83cb97e51059fa6961561e7cbd5832d0a8d4428d))

- **Breaking (wire):** Credential Data Input takes Present_Value and Reliability
  writes while out of service, checked against its declared formats, and still
  refuses them in service (#1168). ([3498938](https://github.com/jscott3201/rusty-bacnet/commit/349893897dee41017d160c9683e7593828754c1e))

- **Breaking (wire):** Credential Data Input Supported_Formats and
  Supported_Format_Classes, Access Door Door_Members and Access Point
  Access_Doors are served as arrays in their Clause 21 element forms, with new
  setters (#1169). ([3498938](https://github.com/jscott3201/rusty-bacnet/commit/349893897dee41017d160c9683e7593828754c1e))

- A Group member that names the Device's Active_COV_Subscriptions or
  Active_COV_Multiple_Subscriptions now reads the live subscription list
  instead of an empty one (#1171). ([15a787f](https://github.com/jscott3201/rusty-bacnet/commit/15a787fb2dc82d3811ce3d6a8070304a7f444d36))

- **Router rejects for a node on the arrival link (wire):** when a refused
  NPDU's SNET is the arrival port's own network, `BACnetRouter` now sends the
  reject as a local unicast to its SADR instead of addressing it with a DNET
  that a non-router discards (#1174). ([5c1afb3](https://github.com/jscott3201/rusty-bacnet/commit/5c1afb3f1dc2e9a65b25866709c67799f0f34046))

- Away from the bundled server, `tick_schedules` runs the Command lists it starts, and the bare write handlers end the runs they can't make as unsuccessful, so In_Process doesn't stay TRUE (#1178). ([4c20f13](https://github.com/jscott3201/rusty-bacnet/commit/4c20f135e523b39e53e1dba60f6181545998a259))

- **Breaking (wire):** Averaging and Event Enrollment Object_Property_Reference
  and Life Safety Member_Of and Zone_Members are served as context-tagged
  device references, Life Safety Zone gains Member_Of, and Averaging refuses
  the old flat form (#1182). ([11c55eb](https://github.com/jscott3201/rusty-bacnet/commit/11c55eb65924f8de11ace8c20cf57f330dfbb451))

- **Trend Log polling (wire):** a Log_DeviceObjectProperty naming another
  device logs a failure record instead of a same-numbered local object's
  value, and a failed local read logs its error instead of a null value
  (#1183). ([4cbc93b](https://github.com/jscott3201/rusty-bacnet/commit/4cbc93b72a153302b35407a7aea5a9e3d7af4a05))

- **Event Enrollment references:** a FLOATING_LIMIT setpoint reference naming
  this device is read and reported, and with several Devices every enrollment
  reference treats the lowest one as this device (#1184). ([4cbc93b](https://github.com/jscott3201/rusty-bacnet/commit/4cbc93b72a153302b35407a7aea5a9e3d7af4a05))

- **Breaking (custom transports):** `NetworkLayer` and `BACnetRouter` drop a
  frame whose link-layer source MAC is longer than 18 octets and count it in
  `address_length_drops()`; no built-in transport reports one (#1198). ([981024a](https://github.com/jscott3201/rusty-bacnet/commit/981024a31d3bcb15fcb5d84136a4fb4c2d16e546))

- **Breaking (wire, Rust API):** `YouAreRequest` refuses a device MAC address
  longer than 18 octets on decode and encode (#1200). ([981024a](https://github.com/jscott3201/rusty-bacnet/commit/981024a31d3bcb15fcb5d84136a4fb4c2d16e546))

- **Trend Log indexed references (wire):** the poller logs the array element a
  Log_DeviceObjectProperty index names, and a failure for an index past the end
  or on a property that is not an array (#1205). ([eb86197](https://github.com/jscott3201/rusty-bacnet/commit/eb8619781f2917baa381a61d65fd671dc76bf987))

- **Router rejects for a looped NPDU (wire):** when a refused NPDU's SNET is
  another of the router's networks, the reject goes out that port as a local
  unicast to the SADR; when its SNET/SADR is the router itself, none is sent
  (#1219). ([ff7ba6b](https://github.com/jscott3201/rusty-bacnet/commit/ff7ba6b9ad49359a00b46453334c83a8fd7dafb0))

- **Breaking (wire):** ReadRange serves Trend Log and Event Log records framed as BACnetLogRecord and
  BACnetEventLogRecord, with encoders and decoders in `bacnet_encoding::constructed` (#1233). ([e1d1d0d](https://github.com/jscott3201/rusty-bacnet/commit/e1d1d0d35367438d4da43b1e6bf76e0240cf95af))

- **Breaking:** Log objects refuse a record that would not encode when it is added, and the
  pollers log an any-value over 256 octets as PROPERTY / VALUE_TOO_LONG, so every stored record
  can be served (#1233, #1236). ([e1d1d0d](https://github.com/jscott3201/rusty-bacnet/commit/e1d1d0d35367438d4da43b1e6bf76e0240cf95af))

- **Breaking (wire):** Log records (Trend, Event, Trend Log Multiple and Audit Log) send and read
  BACnetLogStatus bit 0 first, so log-disabled goes out as `05 80`, not as log-interrupted (#1233). ([e1d1d0d](https://github.com/jscott3201/rusty-bacnet/commit/e1d1d0d35367438d4da43b1e6bf76e0240cf95af))

- **Breaking (wire):** Trend Log and Trend Log Multiple serve and accept
  Log_DeviceObjectProperty as a context-tagged reference, Trend Log Multiple's
  as an indexable array, and a written change purges the log (#1234). ([11c55eb](https://github.com/jscott3201/rusty-bacnet/commit/11c55eb65924f8de11ace8c20cf57f330dfbb451))

- **Breaking (wire):** The trend pollers (Trend Log Multiple too) log a CharacterString, Double,
  array or other unlisted datatype as an any-value carrying its encoding instead of NULL (#1236). ([e1d1d0d](https://github.com/jscott3201/rusty-bacnet/commit/e1d1d0d35367438d4da43b1e6bf76e0240cf95af))

- **Breaking (wire):** Trend Log, Trend Log Multiple and Event Log answer ReadProperty and RPM of
  Log_Buffer with READ_ACCESS_DENIED; ReadRange still reads it (#1237). ([e1d1d0d](https://github.com/jscott3201/rusty-bacnet/commit/e1d1d0d35367438d4da43b1e6bf76e0240cf95af))

- **Breaking (wire):** Access Zone takes Occupancy_Count and Reliability writes
  while out of service and serves its own values again on the return to service
  (#1247). ([af88659](https://github.com/jscott3201/rusty-bacnet/commit/af88659febed76ebbf8cd63ece71bf0d68e760c4))

- **Breaking (wire):** Access Point records an OUT_OF_SERVICE or
  OUT_OF_SERVICE_RELINQUISHED access event, with a new tag and time, each time
  Out_Of_Service changes (#1248). ([af88659](https://github.com/jscott3201/rusty-bacnet/commit/af88659febed76ebbf8cd63ece71bf0d68e760c4))

- **Rust API:** Credential Data Input keeps Present_Value to a
  declared format, and Python can now declare formats and set Door_Members and
  Access_Doors (#1249). ([af88659](https://github.com/jscott3201/rusty-bacnet/commit/af88659febed76ebbf8cd63ece71bf0d68e760c4))

- `BACnetServer::stop()` ends each Command or Channel run it cancels, or that never started, where it stood, with its unmade writes unsuccessful, so none stays In_Process or IN_PROGRESS (#1252). ([2a8495a](https://github.com/jscott3201/rusty-bacnet/commit/2a8495a32cb03363e7f8712697e215ee526d2f7e))

- **Breaking (wire):** The server ignores a confirmed request sent by broadcast or multicast,
  whatever the service, instead of executing and answering it, so the Notification Forwarder never
  forwards one (#1257). ([76b2b84](https://github.com/jscott3201/rusty-bacnet/commit/76b2b84f0d75ce1d0d2b7a17713c10dbfaf5a945))

- **Breaking (wire):** Lighting Output serves and takes Lighting_Command as a
  BACnetLightingCommand checked against its operation, refusing the old octet string,
  and takes the lighting commands a Channel or WriteGroup passes to it (#1263). ([91ce62a](https://github.com/jscott3201/rusty-bacnet/commit/91ce62a13f533db07b8a6c5586c2facf75edeb03))

- The Notification Forwarder's file backend synchronizes its directory after each rename, and the
  Audit Log's when it creates a slot, so a completed save survives a power loss (not on Windows)
  (#1270). ([1d3eb21](https://github.com/jscott3201/rusty-bacnet/commit/1d3eb211c7700a20b59320ddf968c4fe8c269744))

- **Breaking (Rust API):** Setters and write paths that store device object
  references, Channel members included, refuse a device identifier that isn't
  a Device object; Python raises `ValueError` (#1285). ([9cd82bc](https://github.com/jscott3201/rusty-bacnet/commit/9cd82bc9c4126d5fa0953099a9fa5fdd898e52c2))

- **Breaking (wire):** the array and list classification covers every array of
  the 2020 object tables, Lift and Network Port included. An indexed read of an
  array an object lacks answers UNKNOWN_PROPERTY, and Access Rights serves its
  rule arrays as empty arrays (#1296). ([ce572cf](https://github.com/jscott3201/rusty-bacnet/commit/ce572cf812e35750d255bfc885eb5ebdfe364548))

- **Breaking (Python API):** read results keep every element of a value. A whole
  array or list reads as a `list` at any length, several values as a `list`, and
  context-tagged or otherwise unrepresentable content as `application_data`
  octets; only broken framing raises (#1296). ([ce572cf](https://github.com/jscott3201/rusty-bacnet/commit/ce572cf812e35750d255bfc885eb5ebdfe364548))

- **Breaking (Python API):** `BACnetServer.read_property` reads through the
  server's ReadProperty evaluator and `write_property_local` decodes its value
  as a network WriteProperty does, so local reads and writes match network ones
  and what one reads writes back (#1297). ([ce572cf](https://github.com/jscott3201/rusty-bacnet/commit/ce572cf812e35750d255bfc885eb5ebdfe364548))

- **Breaking (wire):** Notification Class notifications and forwarded copies to a recipient
  naming the local network's number go as local traffic with no DNET, so non-routing nodes
  there receive them (#1299). ([5e66d84](https://github.com/jscott3201/rusty-bacnet/commit/5e66d84a1278aa6fd8795cc2487653d77334fad7))

- An AddListElement or RemoveListElement that moves an object into or out of
  alarm, such as an Alarm_Values edit, starts the transition at once, as
  WriteProperty does, instead of at the next periodic tick (#1305). ([bbf4acb](https://github.com/jscott3201/rusty-bacnet/commit/bbf4acb25aa4100df6fd1c289ff56cc71473376a))

- **Wire:** Access Zone serves Entry_Points and Exit_Points as lists of
  device object references to Access Points, set through new setters and
  Python keyword arguments (#1306). ([bbf4acb](https://github.com/jscott3201/rusty-bacnet/commit/bbf4acb25aa4100df6fd1c289ff56cc71473376a))

- **Breaking (wire, Rust API):** Schedule references, Global Group members, Command actions and the Event Enrollment reference refuse a non-Device device identifier with VALUE_OUT_OF_RANGE, and Python `add_command` raises ValueError (#1308). ([7ade5e3](https://github.com/jscott3201/rusty-bacnet/commit/7ade5e36df847e9d7909ff6d4b9d7615824cd0f4))

- **Breaking (wire):** the Loop's three references and Pulse Converter Input_Reference
  are served and written in their context-tagged forms, refusing the old flat list, and
  Averaging treats a reference that doesn't open with tag [0] as the wrong datatype (#1312). ([808e0c2](https://github.com/jscott3201/rusty-bacnet/commit/808e0c2903b79898c17009d9f583c1986c248fe0))

- A `write_local` dropped after its write committed, by a timeout or a
  `select!`, ends the Command or Channel run it started as if none of its
  writes were made (#1324). ([b7c351b](https://github.com/jscott3201/rusty-bacnet/commit/b7c351b2ec8fa5ddbb8fbb4d9d57a3f911b6714b))

- **Wire:** a confirmed COV or event notification outstanding when DeviceCommunicationControl
  disables initiation is no longer retried; it ends at its next retry and frees its invoke ID (#1327). ([74849ac](https://github.com/jscott3201/rusty-bacnet/commit/74849ac85e43e2ad193fd950f670f3858de135f5))

- **Wire:** WriteProperty and WritePropertyMultiple hand a list property to the
  object as a list at every length, so an empty value clears Alarm_Values; an
  empty write to a read-only or unserved list is now WRITE_ACCESS_DENIED or
  UNKNOWN_PROPERTY, not INVALID_DATA_ENCODING (#1328). ([cc8e7c0](https://github.com/jscott3201/rusty-bacnet/commit/cc8e7c01f528f3a8de45cbf205f8d4a8bea119d0))

- **Wire:** a Pulse Converter reports a configuration fault while its
  Input_Reference names a property it can't count from, re-checked as objects
  come and go, takes a simulated Reliability out of service, and a running
  server counts that property's increases into Count (#1341). ([5555911](https://github.com/jscott3201/rusty-bacnet/commit/55559112ff4daadbb7570f8c29d3839ab53750a2))

- A Channel writes each member when its own Execution_Delay is up, so a member
  in another device that waits for its answer doesn't delay the others; runs
  send each device one request at a time and at most 32 in all, and Reliability
  names the first failure to finish (#1343). ([cbe62f3](https://github.com/jscott3201/rusty-bacnet/commit/cbe62f311b478671b7cafadb789affb2fbf238c9))

- **Wire:** Command and Channel writes in another device, Audit notifications and forwarded
  Audit copies, and client requests and network broadcasts that name the local network's
  number go as local traffic with no DNET, so non-routing nodes there receive them (#1358). ([f0c8d74](https://github.com/jscott3201/rusty-bacnet/commit/f0c8d74ce75c5cb897a613e53de97e7af83f544d))

- **Wire:** A confirmed Audit notification whose Audit Log commit fails is refused with DEVICE /
  OPERATIONAL_PROBLEM instead of SERVICES / OTHER (#1366). ([b07dc35](https://github.com/jscott3201/rusty-bacnet/commit/b07dc359cf5d2d0c43317b31462910b7d14e225d))

- **Breaking (Rust API):** local writes (`write_local`, `set_present_value_local` and the like) must
  run inside a Tokio runtime, failing and writing nothing outside one; once committed, their COV, event,
  Schedule and Staging work finishes even if the caller is dropped (#1367). ([aef70c4](https://github.com/jscott3201/rusty-bacnet/commit/aef70c43149af99d5c3dcc3d36d5ccc3313f7eb1))

- **Python API:** a local write such as `write_property_local` or `set_present_value_local` whose
  asyncio task is cancelled after the write committed still sends its COV and event notifications
  and runs the Command or Channel it started (#1367). ([aef70c4](https://github.com/jscott3201/rusty-bacnet/commit/aef70c43149af99d5c3dcc3d36d5ccc3313f7eb1))

- **Wire:** audit notifications and Audit Log forwards keep going out while DCC disables initiation,
  as Clause 16.1 allows, and writes that owe an audit record get a SimpleACK there instead of
  SERVICE_REQUEST_DENIED (#1370). ([34165da](https://github.com/jscott3201/rusty-bacnet/commit/34165da9eeaa9dfa0d0d440122ef2f489e3904c2))

- **Wire:** a confirmed event notification whose Device recipient's observed binding expires before a
  retry now ends at that retry and frees its invoke ID, counted in `device_recipient_unbound` (#1371). ([aef70c4](https://github.com/jscott3201/rusty-bacnet/commit/aef70c43149af99d5c3dcc3d36d5ccc3313f7eb1))

- **Breaking (wire, Rust API):** a DeleteObject request whose object
  identifier is under any tag but its application tag is refused with
  SERVICES / OTHER instead of deleting the object; I-Have decoding refuses
  such members too (#1374). ([d682790](https://github.com/jscott3201/rusty-bacnet/commit/d68279070d0a21da717d84f10db7854b59a2f10b))

- **Breaking (wire, Rust API):** AtomicReadFile and AtomicWriteFile requests
  with a member under any tag but its application tag are refused with
  SERVICES / OTHER instead of being served (#1375). ([d682790](https://github.com/jscott3201/rusty-bacnet/commit/d68279070d0a21da717d84f10db7854b59a2f10b))

- **Wire:** `NetworkLayer` and `BACnetRouter` drop an inbound NPDU whose DNET
  0xFFFF also carries a DADR and count it in `global_broadcast_dadr_drops()`;
  the router no longer passes such an NPDU on to its other networks (#1379). ([520abe7](https://github.com/jscott3201/rusty-bacnet/commit/520abe781edc7613dfb2a38e0c8a20e2b31d6cdd))

- **Wire:** Lighting Output refuses a Lighting_Command_Default_Priority of 6,
  the priority kept for Minimum On/Off (#1384). ([b9ad662](https://github.com/jscott3201/rusty-bacnet/commit/b9ad6626f88014b09126ec57860110a6667fbbc9))

- **Wire:** Lighting Output stores a Present_Value or Relinquish_Default level
  above 0.0 and below 1.0 as 1.0, and -0.0 as 0.0. Tracking_Value, which
  always read 0.0, now follows Present_Value on every write (#1385). ([432a832](https://github.com/jscott3201/rusty-bacnet/commit/432a832dc68e81f6cb3f6395a0d1c7140fdd633b))

- **Breaking (wire):** Color and Color Temperature serve and take Color_Command as
  a BACnetColorCommand checked against the operations each object allows, refusing
  the old octet string (#1386). ([97baf49](https://github.com/jscott3201/rusty-bacnet/commit/97baf4921afafc2ae9018a0dd68706de4e879bcd))

- **Breaking (wire, Rust API):** While DeviceCommunicationControl's
  DISABLE_INITIATION is in force, the server no longer answers Who-Has with
  I-Have, and `broadcast_i_am()` sends nothing and returns an error; Who-Is
  still gets its I-Am (#1388). ([cd9c650](https://github.com/jscott3201/rusty-bacnet/commit/cd9c650d1042f0aeb9501c94785e821a545a1dc3))

- **Wire:** CreateObject decodes each initial value as WriteProperty does: a
  list such as Alarm_Values arrives as a list at any length, a scalar with a
  trailing element is INVALID_DATA_TYPE instead of keeping the first, and an
  index on a non-array is PROPERTY_IS_NOT_AN_ARRAY (#1389). ([a00da01](https://github.com/jscott3201/rusty-bacnet/commit/a00da01e6b4481e11f8b7b82b67822c5dda2bf05))

- **Wire:** Access User Credentials reads as a list of device
  object references instead of bare object identifiers, so it can name a
  credential held by another device (#1394). ([7cd802c](https://github.com/jscott3201/rusty-bacnet/commit/7cd802cb427216243a764e67f1b136e533a931ac))

- **Wire:** a NULL to a non-commandable property with no NULL in its datatype
  now succeeds unchanged over WP, WPM and local writes, not INVALID_DATA_TYPE.
  A Value_Source correction by a non-owner is WRITE_ACCESS_DENIED even when
  its value is malformed (#1396). ([32bc642](https://github.com/jscott3201/rusty-bacnet/commit/32bc64274fa26b0da548472b72694b4094e5db62))

- **Wire and Rust API:** Access Zone refuses NORMAL in Alarm_Values, as
  the Access Door does in its alarm lists, since alarming on NORMAL would put a
  zone in alarm while its count sits inside its limits (#1401). ([5b86027](https://github.com/jscott3201/rusty-bacnet/commit/5b86027bd48101bfac12038bf32dce517e6e8801))

- **Wire:** The shared endpoint publishes its network's number, so its routed reads naming that
  number, and source Audit records to an address on that network, go as local traffic with no DNET,
  which non-routing peers receive (#1403). ([8534bb1](https://github.com/jscott3201/rusty-bacnet/commit/8534bb121b08a748d140347cb0d02efa37db3e88))

- **Wire:** A request from a Device bound through the server's own network number, direct or
  relayed with that number as its SNET, is tied to that Device, so its Audit records and
  Value_Source name the Device instead of its address (#1404). ([8c06f00](https://github.com/jscott3201/rusty-bacnet/commit/8c06f00daab5ac67a34f8b11addf1bec71f7e37c))

- **Breaking (wire, Rust and Python API):** service decoders, `IHaveRequest`,
  `AtomicWriteFileAck` and `PrivateTransferAck` included, refuse trailing
  octets: the server refuses or drops such requests, the client ignores such an
  I-Am, and `confirmed_private_transfer` raises `BacnetError` (#1411). ([4ec1404](https://github.com/jscott3201/rusty-bacnet/commit/4ec14048e8ef00eed8506f3c9e745c1be46e776e))

- **Wire:** a NULL to a non-commandable property with no NULL in its datatype
  now succeeds unchanged as a CreateObject initial value and as a Schedule's
  target write, not INVALID_DATA_TYPE (#1416). ([a00da01](https://github.com/jscott3201/rusty-bacnet/commit/a00da01e6b4481e11f8b7b82b67822c5dda2bf05))

- **Wire:** `write_local`, Command and Channel local writes and Schedule
  target writes refuse an array index as WriteProperty does
  (PROPERTY_IS_NOT_AN_ARRAY, or UNKNOWN_PROPERTY) instead of writing the
  whole property; a Schedule's NULL to such a reference now fails (#1426). ([be29d40](https://github.com/jscott3201/rusty-bacnet/commit/be29d40796389a10b85e418044307490bf0c2948))

- **Breaking (wire):** a Schedule reference naming a missing object or property, or an
  array index the property can't take, sets the Schedule's Reliability to
  CONFIGURATION_ERROR until a write to it succeeds or it leaves the list
  (#1433). ([be29d40](https://github.com/jscott3201/rusty-bacnet/commit/be29d40796389a10b85e418044307490bf0c2948))

- **Wire:** an Object_Name already in use is refused with the PROPERTY error
  class instead of OBJECT, over WriteProperty, WritePropertyMultiple,
  CreateObject, local writes and `ObjectDatabase::add` (#1434). ([b687282](https://github.com/jscott3201/rusty-bacnet/commit/b687282bf2972e8ee875f54582cdd61f8b5259c1))

- **Wire:** a Schedule offers its value again, each pass, to the references that
  refused it, so CONFIGURATION_ERROR clears and the target gets the value once
  the cause is gone, such as a missing object being created (#1436). ([c223214](https://github.com/jscott3201/rusty-bacnet/commit/c2232141aa2e42d2ec0d641a7542fde6d443ad46))

- **Wire:** CreateObject no longer fails when another object holds the default
  name of the new one. That name is now the type and instance (`BINARY_VALUE-2`,
  not `ObjectType::BINARY_VALUE-2`), with the first free ` (n)` added when it
  is taken (#1437). ([fe20bc5](https://github.com/jscott3201/rusty-bacnet/commit/fe20bc58092d5e07ad4d7e6b7796f60696472854))

- **Breaking (wire):** a confirmed request the server can't decode now draws
  a Reject naming the fault, for every service, where some drew an Error, and
  some it already rejected get a different reason. The client rejects
  malformed notifications the same way (#1446). ([d54b143](https://github.com/jscott3201/rusty-bacnet/commit/d54b143114dbc71de28731df2362893a34824393))

- **Breaking (wire):** a Who-Is carrying only one of its two limits is
  malformed: `WhoIsRequest::decode` refuses it and the server drops it, where
  it used to answer as if the request named every device (#1447). ([d54b143](https://github.com/jscott3201/rusty-bacnet/commit/d54b143114dbc71de28731df2362893a34824393))

- **Wire:** The server's target Audit takes an Address recipient naming its own network number as
  local, sending to its MAC with no DNET; one whose network the number does not name, unknown or
  different, starts unresolved and resolves once it does (#1460). ([b07dc35](https://github.com/jscott3201/rusty-bacnet/commit/b07dc359cf5d2d0c43317b31462910b7d14e225d))

- **Wire:** A target Audit recipient change away from an Address the network number does not name
  goes ahead: the new recipient gets the record and an unconfirmed global broadcast replaces the old
  one's copy, and Reporter health follows each change of number (#1460). ([b07dc35](https://github.com/jscott3201/rusty-bacnet/commit/b07dc359cf5d2d0c43317b31462910b7d14e225d))

- **Wire:** An endpoint source Audit recipient Address whose network the session's number does not
  name, unknown or different, starts unresolved; a change away from it goes to the new recipient
  and by unconfirmed global broadcast (#1461). ([b07dc35](https://github.com/jscott3201/rusty-bacnet/commit/b07dc359cf5d2d0c43317b31462910b7d14e225d))

- **Wire:** Once the local network number is known, the client, the shared
  endpoint and the server complete a request whose answer a router relays back
  with that number as its SNET and the station as its SADR, instead of timing
  out (#1465). ([520abe7](https://github.com/jscott3201/rusty-bacnet/commit/520abe781edc7613dfb2a38e0c8a20e2b31d6cdd))

- **Wire:** a Trend Log classes Start_Time, Stop_Time, Log_Interval and
  Log_DeviceObjectProperty as required, so ReadPropertyMultiple with
  REQUIRED returns them and the PICS lists them as required (#1481). ([d3529d5](https://github.com/jscott3201/rusty-bacnet/commit/d3529d5154f715f4d99a641555949bd17a0b6b58))

- **Python API:** `who_is`, `discover`, `who_is_directed`, `who_has_by_id`
  and `who_has_by_name` raise `ValueError` for only one of `low_limit` and
  `high_limit`, a low limit above the high one, or a limit past 4194303, where
  one limit used to send a request for every device (#1483). ([5906270](https://github.com/jscott3201/rusty-bacnet/commit/5906270d083661dee9943b7c7302a5875533e1dd))

- **Breaking (wire):** a Who-Has carrying only one of its two limits, or a
  low limit above the high one, is malformed: `WhoHasRequest::decode` refuses
  it and the server drops it unanswered, as it does such a Who-Is (#1483). ([5906270](https://github.com/jscott3201/rusty-bacnet/commit/5906270d083661dee9943b7c7302a5875533e1dd))

- **Breaking (wire, Rust API):** every object that reports intrinsically
  classes the event rows its table requires for that as required, so
  ReadPropertyMultiple with REQUIRED returns them and the PICS lists them as
  required; the rows the tables only permit stay optional (#1485). ([d63feb9](https://github.com/jscott3201/rusty-bacnet/commit/d63feb908613f0550d858a19bef70a25ebc67796))

- **Breaking (wire, Python API, Rust API):** an Accumulator serves Scale and
  Prescale in their context-tagged Clause 21 forms, Python reads them as a
  float or int and a `(multiplier, modulo_divide)` pair that
  `add_accumulator` now takes, and Rust reads them as `ApplicationData`
  (#1487). ([b352d84](https://github.com/jscott3201/rusty-bacnet/commit/b352d8488073935271ce2b62a9f21029b6c211f5))

- **Wire:** `BACnetRouter` neither forwards nor delivers a remote or global
  broadcast whose APDU isn't an Unconfirmed-Request, and `NetworkLayer` doesn't
  deliver one; both count it in the new `broadcast_pdu_type_drops()` (#1491). ([df0f8b8](https://github.com/jscott3201/rusty-bacnet/commit/df0f8b878577ae71b68ce52ea860bf7be1deeb33))

- **Wire:** Linux Ethernet drops a frame whose source MAC is a group address
  before answering an XID or TEST command or decoding it, and counts it in the
  new `EthernetTransport::group_source_drops()` (#1492). ([df0f8b8](https://github.com/jscott3201/rusty-bacnet/commit/df0f8b878577ae71b68ce52ea860bf7be1deeb33))

- **Wire:** Ethernet counts every multicast MAC, not only the all-ones
  broadcast, as a group destination, so a confirmed request to one is refused;
  `ethernet::is_group_mac` tells them apart (#1493). ([df0f8b8](https://github.com/jscott3201/rusty-bacnet/commit/df0f8b878577ae71b68ce52ea860bf7be1deeb33))

- **Wire:** B/IP drops a Forwarded-NPDU whose originating address is a group
  address, so a forged I-Am can't bind a device to a group. B/IP and B/IPv6,
  which already dropped multicast origins, count such drops in the new
  `forwarded_group_origin_drops()` (#1493). ([df0f8b8](https://github.com/jscott3201/rusty-bacnet/commit/df0f8b878577ae71b68ce52ea860bf7be1deeb33))

- **Wire:** The confirmed requests the server starts (events, Channel, Command,
  audit) never go to a group address such as a multicast one, and an I-Am from
  one binds nothing. A confirmed event recipient there counts in
  `confirmed_broadcast_recipient`; an unconfirmed one is still sent (#1493). ([df0f8b8](https://github.com/jscott3201/rusty-bacnet/commit/df0f8b878577ae71b68ce52ea860bf7be1deeb33))

- **Python API:** `PropertyValue.list` raises `ValueError` past 32 levels of
  nesting, pickles included, instead of crashing the process on a deep list,
  and `PropertyValue.real(0.0)` and `real(-0.0)`, equal already, now hash
  alike, as do `double` zeros (#1506). ([c4dc262](https://github.com/jscott3201/rusty-bacnet/commit/c4dc26269fdd21d184475bf3edb52e6df16b2be1))

- Analog and Binary Values carry independently optional Audit policy
  properties, set at creation in Rust and Python, which filter target Audit
  records.

## [0.11.0] - 2026-09-06

### Release highlights

This pre-1.0 release breaks Rust, Python and CLI APIs. Conformance remains
partial: the [conformance ledger](docs/conformance/bacnet-135-2020.json)
records the supported boundaries and the gaps, and this release is not a
full-conformance or BTL certification claim.

- Native BACnet/SC bounds its handshake, control sends, WebSocket resources
  and connection retirement, and validates heartbeats; WebSocket reader work
  continues in #525.
- Routed requests, peer APDU limits and segmented transactions follow the
  peer's identity and advertised capabilities.
- Intrinsic event history, exact BACnetTimeStamps, AcknowledgeAlarm
  correlation and ACK notifications keep committed transition state.
- Typed Rust and Python Audit clients join durable Audit Log storage, queries,
  notification receipt and duplicate detection; Audit Reporting BIBBs remain
  unclaimed.
- Python gains MS/TP configuration and local input Present_Value updates, File
  objects gain bounded resizing, logs gain exact ReadRange, and Staging gains
  explicit configuration.

### Migration notes

- Replace the stage-count `StagingObject::new` argument with a
  `StagingConfig`; see the [Rust example](docs/rust-api.md#building-control-7).
- Custom `AuditLogPersistence` implementations keep
  `AuditLogSnapshot::completed_receipts` in the same atomic commit as the
  records; the file backend writes schema v2 and reads v1 (see the
  [snapshot migration](docs/rust-api.md#audit-services)).
- CLI `ack-alarm` / `ack` need exact `--timestamp` and `--ack-time` values,
  and Python callers should use `acknowledge_alarm_request`, since the
  five-argument `acknowledge_alarm` is deprecated.
- GetEnrollmentSummary's `RecipientProcess::device` becomes
  `recipient: BACnetRecipient`, and the Audit request models and the raw
  Python `audit_log_query` signature changed; prefer the typed helpers.
- The Rust `AlertEnrollmentObject::new` and Python `add_alert_enrollment` take
  an explicit initial alert source (#291).
- A default `ServerConfig` advertises NO_SEGMENTATION and now refuses
  segmented traffic; set `segmentation_supported` to `BOTH` to accept it
  (#381).
- Drop uses of the withdrawn WASM crate, the Notification Forwarder and
  Channel constructors, and bundled-server WriteGroup execution.

### Added

- Application-owned `Present_Value` updates for in-service Analog, Binary and
  Multi-state Inputs through the server's `set_present_value_local`, in Rust
  and Python (#503, #510).
- Correlated AcknowledgeAlarm validation, lossless request construction
  (Python `acknowledge_alarm_request`), and ACK_NOTIFICATION delivery to the
  current Notification Class recipients (#132, #170, #175).
- Exact-delta Life Safety COV: Point and Zone subscriptions report only real
  Present_Value and Status_Flags changes (#177).
- Opt-in, application-owned execution of RESET, RESET_ALARM and RESET_FAULT on
  Life Safety Point and Zone objects (#177).
- Pre-start Python management of File objects: access method, payload copies
  and growth caps (#420).
- Bounded File_Size and Record_Count writes resize stream and record File
  objects (#417).
- The Event Log and both Trend Log object types give each record a stable
  sequence number and serve exact ReadRange By Position, By Sequence and By
  Time selection (#134, #339).
- BACnetLogStatus lifecycle records for the Event Log and both Trend Log
  object types (#189).
- Multi-state Input, Output and Value evaluate and recover their configuration
  Reliability, with a Rust `set_number_of_states` (#226).
- Optional `Reliability_Evaluation_Inhibit` on Analog, Binary and Multi-state
  Input, Output and Value objects (#232).
- Executable `PropertyMetadata` rows and the `BACnetObject::property_metadata`
  hook, starting with Time Value and Binary Input: the property-metadata core
  (#261).
- `bacnet_objects::file::FileStorage`, the channel AtomicReadFile and
  AtomicWriteFile use to reach a File object's contents, with growth caps for
  network writes (#397).
- `Time_Delay_Normal` on the nine intrinsic-reporting object types and on
  Event Enrollment (#225, #163).
- Enumeration parity with Clause 21: `LifeSafetyState` gains its tail, and new
  types such as `EscalatorOperationDirection`, `BinaryLightingPV`,
  `DoorValue`, `ProgramError` and `RestartReason` resolve by property (#253,
  #284).
- `BACnetClient::add_routed_device` registers a known routed peer, so requests
  follow its advertised limits (#372).
- Structured property values are writable: Multi-state Input Alarm_Values
  lists, DateTime Value Present_Value and Priority_Array entries, and
  Relinquish_Default on DateTime Value and DateTime Pattern Value (#182).
- Loop and Pulse Converter reference properties accept their Clause 21 wire
  forms through a strict `BACnetObjectPropertyReference` codec, and an empty
  setpoint reference clears the Loop's Setpoint_Reference (#182).
- Relinquish_Default is network-writable on the commandable object types, with
  a validated local `set_relinquish_default` (#270).
- Binary and Multi-state Input, Output and Value objects model
  Event_Time_Stamps and Event_Message_Texts (#235, #230, #258).
- `BackupAndRestoreState` and `Reliability` gain their missing named tail
  values (#246, #241).
- **Breaking (Rust API):** `FaultDetector` can no longer be built with a
  struct literal; use `FaultDetector::new(comm_timeout)`.
- **Rust API:** `BACnetObject::set_reliability_internal` is the trusted route
  for evaluated Reliability, separate from network writes; custom analog
  objects override it to keep fault detection working.
- Event_Detection_Enable on the seven other intrinsic-reporting types and
  Event Enrollment (default TRUE) and on Binary and Multi-state Output
  (default FALSE); writing FALSE holds the object at its initial event state,
  and the summary services skip it.
- `BACnetObject::is_writable_property`, `is_createable` and `is_deleteable`
  give PICS generation and dispatch one source of truth.
- `BACnetServer::write_local` is the server-owned local write, firing the same
  COV and event notifications as a network write.
- `BACnetObject::tick_intrinsic_reporting` and a 1-second server task advance
  Time_Delay countdowns.
- `BACnetObject::set_event_state_internal` persists an algorithmically derived
  Event_State, such as an Event Enrollment's.
- `ServerConfig::enable_event_enrollment` and `event_enrollment_interval_secs`
  configure Event Enrollment evaluation apart from fault detection.
- **Breaking (Rust API):** `evaluate_intrinsic_reporting` and
  `tick_intrinsic_reporting` return a `TransitionOutcome` that separates a
  transition from whether its notification may be sent.
- Binary Output and Multi-state Output gain Feedback_Value for the
  COMMAND_FAILURE algorithm.
- The event-property macros split into generic and analog halves, so Binary
  and Multi-state Outputs can be commissioned; Acked_Transitions stays
  read-only.
- `impl_intrinsic_reporting!` gains gated forms that take an
  Event_Detection_Enable field, and no ungated form remains.

### Changed

- **Breaking (CLI):** `ack-alarm` (and its `ack` alias) requires exact
  `--timestamp` and `--ack-time` values, and the five-argument Python
  `acknowledge_alarm` is deprecated with a warning.
- **Breaking (Rust API):** GetEnrollmentSummary's `RecipientProcess::device`
  becomes `recipient: BACnetRecipient`, and the service projects only
  object-owned event state with strict filters.
- **Breaking (wire):** WritePropertyMultiple follows ordered processing:
  writes before the first failure stay committed, and the error names the
  failed property (#242).
- `FileObject::set_data` and `set_records` update File_Size and Record_Count
  only for the selected access method (#397).
- The `bacnet-cli` argument definitions move into an `args` module to stay
  under the file-size cap (#213).
- The MSRV gate covers only the publishable crates, which lets `sysinfo` move
  to 0.39, and every other dependency is brought current; the MSRV stays 1.93.
- CI splits into a fast tier for PRs to dev and a heavy tier (cross-OS tests,
  MSRV, audit and deny) for main and tags.
- **Breaking (Python API):** `write_property_local` raises
  `BacnetProtocolError` for UNKNOWN_OBJECT and DUPLICATE_NAME instead of
  `RuntimeError`.
- The pinned development and CI toolchain moves to Rust 1.97.1; the MSRV stays
  1.93.

### Removed

- **Breaking:** the placeholder Notification Forwarder object and Python
  `add_notification_forwarder` are withdrawn (#188).
- **Breaking:** the placeholder Channel object, Python `add_channel` and
  inbound WriteGroup handling are withdrawn (#248).
- **Breaking (Rust API):** the uncalled `bacnet_server::intrinsic_reporting`
  module is removed (#237, #204).
- **Breaking:** the non-standard Alarm_Values and Fault_Values on Multi-state
  Output, and Fault_Values on Multi-state Input and Value with
  `set_fault_values`, are removed (#228).
- **Breaking (Rust API):** `bacnet_types::enums::LiftCarDoorStatus`, which
  matched no production, is removed (#245).
- **Breaking (Rust API):** the ungated three-ident arm of
  `impl_intrinsic_reporting!` is removed.
- The `bacnet-wasm` crate, its docs and its CI jobs are removed.
- The BACnet/SC WASM conformance evidence is withdrawn, narrowing those claims
  to native only.

### Fixed

- The deprecated GetAlarmSummary server selects only active ALARM candidates,
  and returns OPERATIONAL_PROBLEM instead of made-up defaults for unreadable
  fields (#172).
- GetEventInformation projects each event-initiating object as one strict
  snapshot, keeps all three BACnetTimeStamp choices, and takes priorities from
  one Notification Class (#128, #206).
- Binary Lighting Output treats WARN, WARN_OFF, WARN_RELINQUISH and STOP as
  operations rather than stored values, and its Relinquish_Default takes only
  OFF or ON (#283).
- In-service network writes to a Pulse Converter's Present_Value are refused;
  out-of-service simulation writes still work (#280).
- **Breaking (wire, Rust and Python API):** Alert Enrollment serves its
  bounded Table 12-61 property model, with a read-only Present_Value naming
  the latest alert source, and its constructors take an initial source (#291).
- Exact duplicate Confirmed-Request messages are discarded before decoding,
  under bounded, process-local tracking (#177).
- `bacnet file-read` decodes AtomicReadFile ACKs strictly and writes the
  payload instead of the raw ACK, and `atomic_read_file_decoded` validates the
  reply (#419).
- File payload changes stamp Modification_Date from the database clock and
  clear Archive (#416).
- Reliability evaluation belongs to each object through an opt-in hook; Analog
  Input and Value can opt into FAULT_OUT_OF_RANGE limits, and Min_Pres_Value
  and Max_Pres_Value no longer act as fault limits.
- **Breaking (Rust API):** NotificationParameters codecs are corrected for
  complex event values, AccessEvent credentials, the omitted choice and
  ChangeOfTimer fields, and `NoneParams` is gone (#351).
- Device `Active_COV_Subscriptions` reads return every field of each
  BACnetCOVSubscription (#183).
- Escalator Power_Mode, Operation_Direction, Escalator_Mode, Energy_Meter,
  Fault_Signals and Passenger_Alarm accept validated writes in and out of
  service (#401).
- `AtomicWriteFileRequest::decode` requires exactly Record Count records
  (#418).
- AtomicReadFile and AtomicWriteFile reach the File object's stored contents,
  with correct start, append and end-of-file handling (#397).
- AtomicReadFile and AtomicWriteFile refuse a non-File object with
  INCONSISTENT_OBJECT_TYPE, and AtomicWriteFile on a read-only File answers
  SERVICES / FILE_ACCESS_DENIED (#398, #399).
- Confirmed client requests stop the request timer once segment zero of a
  segmented ComplexACK arrives, and a receive segment timeout reclaims its
  state promptly (#379, #380).
- Devices configured for segmented transmit advertise Max_Segments_Accepted 1
  (#379).
- Server segmented transactions identify a routed peer by its SNET/SADR, so
  its segments may arrive through another router (#384).
- Segmented receivers use the corrected modulo-256 duplicate-in-window rule
  (#383).
- The client refuses locally to segment a request to a peer that advertises it
  can't receive segments (#371).
- DeviceTable no longer confuses a router with the routed peers behind it, and
  duplicate address matches pick the freshest row (#372).
- The Escalator stores Operation_Direction and Escalator_Mode as typed
  enumerations and accepts every named and proprietary value (#284, #400).
- The server enforces a File object's File_Access_Method for AtomicReadFile
  and AtomicWriteFile (#287).
- **Breaking (Rust and Python API):** Audit notification and AuditLogQuery
  wire models follow the Clause 21 productions, typed Python helpers decode
  queries, and Audit Log objects add durable storage, queries and authorized
  receipt (#345, #511, #458, #463, #466, #512, #535).
- **Breaking (Rust and Python API):** COV-multiple wire models match their
  productions, with mandatory booleans, cardinality checks and typed
  timestamps, and Python's `subscribe_cov_property_multiple` requires
  `issue_confirmed_notifications` (#342).
- **Breaking (Rust and Python API):** GetEnrollmentSummary uses its own Event
  State Filter values and full Unsigned Notification Class fields, and Python
  takes `EnrollmentSummaryEventStateFilter` (#358, #176).
- Test-only server dispatch constants compile only for tests (#359).
- **Rust API:** client-mode responders reject unhandled confirmed requests,
  B/IP and B/IPv6 read each datagram's real destination, and B/IPv6 VMAC
  handling follows Annex U; `ReceivedNpdu` and `ReceivedApdu` gain group
  fields (#374).
- Confirmed-Request `max-segments-accepted` rounds down to a valid rung
  instead of claiming more than 64 (#365).
- Confirmed event notifications reach remote-network recipients, correlating
  the routed acknowledgment and learning the router (#375).
- Server segmented request reassembly stops at 256 segments with a
  BUFFER_OVERFLOW Abort instead of wrapping (#364).
- A client reassembly session ends with its transaction (#367).
- A stale SegmentAck no longer kills a healthy segmented request, and negative
  acks continue after the last accepted segment (#368).
- **Breaking (wire):** the server honours its segmentation advertisement both
  ways, so a default server (NO_SEGMENTATION) refuses segmented traffic until
  `segmentation_supported` is set (#381, #377).
- Event notifications carry the network priority their event priority maps to
  (#187).
- Notifications to a remote-network unicast recipient go out as a routed local
  broadcast instead of being skipped (#186).
- A recipient spelled with the link's literal broadcast MAC resolves as a
  broadcast, through the new `TransportPort::is_broadcast_mac` (#360).
- Replies to a routed peer, such as SegmentACKs and Aborts, carry the
  request's source back as their destination (#366).
- Routed confirmed requests honour the routed peer's advertised Max APDU
  Length Accepted (#362).
- Alert Enrollment exposes Event_State and Acked_Transitions and resets them
  when Event_Detection_Enable goes FALSE (#205).
- Object snapshot hooks stay as an object-local surface, but
  WritePropertyMultiple now keeps successful prefix writes instead of
  restoring them (#209, #289).
- The Event Enrollment evaluator honours Time_Delay and Time_Delay_Normal
  (#163).
- Event Enrollment same-state transitions store the specific state and
  maintain Acked_Transitions, and CHANGE_OF_STATE re-indicates between alarm
  values (#166).
- Event Enrollment CHANGE_OF_VALUE compares against a detection baseline
  instead of the absolute value (#137).
- Event Enrollment algorithms recover from an Event_State the current
  algorithm can't reach, and CHANGE_OF_BITSTRING no longer reports OFFNORMAL
  on a prefix match.
- Event Enrollment alarms can be acknowledged, and a detection-disabled
  enrollment refuses with NO_ALARM_CONFIGURED.
- WriteProperty and WritePropertyMultiple decode the whole property value,
  refusing partial or empty payloads with INVALID_DATA_ENCODING (#182).
- Pulse Converter and Averaging PICS writability matches what their write
  paths accept (#182).
- Reliability write validation derives from `Reliability::ALL_NAMED`, so new
  named values are accepted without a second edit (#252).
- Indexed reads of the analog types' Event_Time_Stamps and Event_Message_Texts
  return one element (#235).
- The Device's Protocol_Services_Supported comes from the services the server
  actually executes (#192).
- **Breaking (wire):** bit strings of up to eight bits encode most significant
  bit first, which reverses Event_Enable, Acked_Transitions and the
  Recipient_List day and transition masks for peers still on the old bytes
  (#203).
- **Breaking (wire):** `FileAccessMethod`'s values were swapped; RECORD_ACCESS
  is now 0 and STREAM_ACCESS 1, so a stored raw File_Access_Method value needs
  remapping (#273).
- **Breaking (Rust API):** `DoorAlarmState::LOCK_FAULT` is renamed
  `LOCK_DOWN`, with its value unchanged (#274).
- **Breaking (Rust API):** the invented `StagingState` enumeration is removed;
  Present_Stage is an Unsigned index into Stages (#275).
- The Averaging Object_Property_Reference write is strict about its members
  and refuses references to other devices (#182).
- Loop and Schedule refuse in-service Reliability writes and validate
  out-of-service ones, and Trend Log refuses them entirely (#240).
- **Breaking (wire):** Notify_Type writes must name a defined value, and
  Event_Enable and Limit_Enable writes need their canonical encoding (#255).
- CHANGE_OF_STATE alarm parameters are reachable over BACnet: Binary Input and
  Value serve Alarm_Value, and Multi-state Alarm_Values is edited with the
  list services (#228).
- Binary Input, Binary Value, Multi-state Input and Multi-state Value expose
  writable Event_Enable, Notification_Class, Notify_Type and Time_Delay, so
  their notifications can be commissioned (#229).
- A refused Out_Of_Service write changes nothing.
- **Breaking (Rust API):** a change from one fault Reliability to another
  re-enters FAULT and notifies, and the detectors gain a public
  `fault_reliability` field (#217).
- The server's fault detector no longer overwrites the Reliability of an
  out-of-service analog object.
- Binary Output and Multi-state Output apply the COMMAND_FAILURE event
  algorithm, opt-in through Event_Detection_Enable (#222).
- **Breaking (Rust API):** a notification takes its Event Type from the
  algorithm the object runs, and `TransitionOutcome` gains `event_type`
  (#210).
- Every Event_State-to-transition-bit decision goes through one classifier,
  `EventTransition::for_target_state`, which fixes a latent inversion.
- **Breaking (Rust API):** Reliability drives Event_State, so FAULT and
  TO_FAULT transitions become reachable, and the detectors take a
  `reliability` argument (#167, #200).
- FAULT transitions report Event Type CHANGE_OF_RELIABILITY.
- PICS writable-property flags for the nine core input, output and value types
  mirror their write paths, and the createable and deleteable flags match what
  CreateObject and DeleteObject accept.
- Object_Name writes go through the name index, refusing duplicates with
  DUPLICATE_NAME and freeing the old name.
- Local writes fire the same COV and event notifications as network writes,
  through `BACnetServer::write_local`.
- A commandable Present_Value write in a WritePropertyMultiple prefix keeps
  its priority slot if a later write fails.
- The intrinsic detectors honour Time_Delay, splitting evaluation into a
  per-write `probe` and a periodic `tick`.
- Multi-state constructors refuse zero states.
- EventNotification takes each transition's Priority and Ack_Required from the
  referenced Notification Class (ASHRAE 135-2020 Clause 12.21).
- Notification Class recipient day bits and time windows follow one
  convention, with overnight windows and the device's local time (ASHRAE
  135-2020 Clause 12.21 / Clause 21.6).
- **Breaking (wire):** a Recipient_List address recipient keeps its network
  number (ASHRAE 135-2020 Clause 12.21 / Clause 21.6).
- **Breaking (Rust API):** Event Enrollment's Event_Parameters is a structured
  `BACnetEventParameter` (ASHRAE 135-2020 Clause 12.12 (Event_Parameters) /
  Clause 21.6 (BACnetEventParameter)) that the evaluator uses; older raw
  values still evaluate.
- Event Enrollment's Event_State is read-only over the network, with a
  separate internal lifecycle path.
- Event Enrollment evaluation has its own configuration, apart from the
  fault-detection switch.
- The release gate waits on every Tier 1 CI job, the file-size cap and MSRV
  included.
- Event_Enable gates only notification distribution, so a suppressed
  transition still updates Event_State.

## [0.10.1]

### Added

- `BACnetClient::device_events()` reports device discovery, updates and loss,
  alongside the `discovered_devices()` snapshot.
- Client builder setters for APDU retries, accepted segments,
  segmented-response acceptance and proposed window size.
- `BACnetClient` COV and COV-property subscribe and unsubscribe helpers that
  route through discovered devices, plus a managed finite subscription that
  renews before expiry.
- COV notifications carry source metadata and delivery kind, with a
  configurable confirmed-notification ACK policy.
- `ScTransport::connection_state_changes()` lets BACnet/SC consumers await
  link-state changes without polling.
- Typed BACnet/SC connect errors (`ScConnectError`) keep BVLC-Result NAK
  details and tell dial, TLS, handshake and subprotocol failures apart.
- `ScClientBuilder::device_uuid(...)` and the CLI `--sc-vmac` /
  `--sc-device-uuid` options provision a stable SC identity.
- `generate_random48_vmac()` and `is_valid_random48_vmac()` mint and validate
  Random-48 VMACs.

### Fixed

- `ScClientBuilder` and the SC CLI fail fast on missing or reserved SC
  identity instead of connecting with an all-zero VMAC.
- Negotiated SC hub Max-NPDU and BVLC limits reach
  `ScTransport::max_apdu_length()` and client segmentation, exposed by
  `transport_max_apdu_length()`.
- SC handshake timeouts return `Error::Timeout`, and malformed BVLC-Result
  failures typed `ScConnectError` values.
- SC reconnect, failover and primary restore re-dial the WebSocket instead of
  reusing a torn-down one.
- Dropping a client or SC transport aborts its receive tasks and closes its
  sockets, while graceful shutdown still sends Disconnect-Request.
- The device table purges stale entries on its own interval, without `Instant`
  underflow on fresh Windows runners.
- The server sends the initial COV notification after accepting a
  subscription.
- SubscribeCOVPropertyMultiple encodes its lifetime and max-delay fields in
  standard order, validates them, and expires server-side subscriptions.
- `bacnet-client` property method rustdoc describes the right methods.
- `ObjectIdentifier` documents wildcard instances and gains an
  addressable-object constructor that refuses the wildcard.
- The client's COV notification channel capacity is configurable, still 64 by
  default.

## [0.10.0]

### BACnet/SC - Connection Resilience (ASHRAE 135-2020 Annex AB.6.2, AB.6.3)

- A `NODE_DUPLICATE_VMAC` NAK reseeds a Random-48 VMAC and reconnects, and a
  hub lets a device with a known UUID reclaim its stale session.
- Failover follows mid-life reconnect exhaustion, and the primary hub is
  probed and restored afterwards.
- Heartbeats go out only on an idle link and must correlate to the outstanding
  request.
- Fatal NAKs, receive errors and reconnect exhaustion tear the transport down
  to `Disconnected`.

### BACnet/SC - Protocol Conformance (Annex AB.2, AB.3)

- BVLC-Result payloads are parsed, and malformed option chains rejected.
- SC data options are encoded, exposed as `ReceivedNpdu::data_attributes`, and
  unsupported must-understand options rejected.
- The hub checks the exact ConnectRequest length, enforces Max-BVLC-Length and
  stamps originating VMACs itself.
- TLS 1.3 is enforced, and `ErrorCode` gains constants 139 to 151,
  `NODE_DUPLICATE_VMAC` among them.

### BACnet/IP - Annex J

- The BIP socket binds `INADDR_ANY` so subnet and limited broadcasts arrive on
  Linux.
- Forwarded-NPDU rebroadcast loops and Original-Broadcast echoes are
  suppressed.
- BBMD forwarding failures NAK, FDT entries expire on a timer, the BDT
  persists across restart, and management ACKs and ACLs are corrected.

### WASM (browser bindings)

- BACnet/SC heartbeats, disconnect handling and data attributes in the WASM
  layer.

### Server

- `BACnetServer::i_am_broadcaster()` / `broadcast_i_am()` and
  `BipServerBuilder::vendor_id(u16)` for host-driven I-Am.

### Dependencies

- `pyo3` 0.29, resolving audit advisories.

## [0.9.0]

### Spec Compliance - Codec Strictness (ASHRAE 135-2020 Clauses 20.1.2.7, 20.1.2.8, 20.1.6.x)

- Codecs validate ConfirmedRequest max-APDU and SegmentACK window fields,
  refuse BVLL lengths past 16 bits, and reject wrong-length primitives and
  trailing bytes (Findings 4, 6, 7).

### Spec Compliance - Confirmed Notification TSM (ASHRAE 135-2020 Clause 5)

- Confirmed EventNotifications use the server TSM with timeouts and retries,
  keyed by peer and invoke ID (Finding 8).

### Spec Compliance - Segmentation (ASHRAE 135-2020 Clauses 5, 20.1.2.4, 20.1.2.5, 20.1.6.x)

- `split_payload` refuses more than 256 segments, and segmented ComplexACKs
  stay within the segment count the client accepts (Findings 1, 2).
- Server segmented receive validates the window, ACKs at window boundaries and
  NAKs gaps, and NAK retransmission resumes at the next segment (Findings 3,
  5).
- Routed confirmed requests segment when they exceed the local APDU limit,
  with responses matched by their routed key (Finding 9).

### Performance

- Notification sends freeze their payload buffers instead of copying them
  (Finding 10).

### Changed

- **API break:** APDU, BVLL and BVLC encoders and `split_payload` return
  `Result`.
- **Behavior change:** primitive decoders reject malformed encodings with
  trailing bytes.

### Engineering — CI guardrails

- Workspace lints are centralized (`unsafe_code` denied outside documented FFI
  sites), the toolchain is pinned, and CI adds `cargo audit`, a secret scan,
  the file-size cap and `--locked`.

### Engineering — Modularity (700 LOC cap)

- 34 source files split into modules so every file is under the 700-line cap,
  now enforced strictly, with import paths unchanged.

### Workspace reorganization

- **`bacnet-gateway`** moved to
  [`jscott3201/rusty-bacnet-mcp`](https://github.com/jscott3201/rusty-bacnet-mcp)
  and **`bacnet-btl`** to
  [`jscott3201/rusty-bacnet-btl-harness`](https://github.com/jscott3201/rusty-bacnet-btl-harness),
  leaving this workspace to the protocol stack.

### Removed (from this workspace)

- The `bacnet-btl` and `bacnet-gateway` crates, their docs and the BTL Docker
  assets.

### Notes

- Library APIs changed from 0.8.1 where noted above; the Python and WASM
  bindings and the CLI are unchanged.

## [0.8.1]

### Security

- `rustls-webpki` 0.103.13 and `rand` 0.10.1 and 0.9.4 address
  [RUSTSEC](https://rustsec.org/) advisories, including
  [RUSTSEC-2026-0097](https://rustsec.org/advisories/RUSTSEC-2026-0097).

### Fixed

- **bacnet-gateway** uses the configured BIP port for its client transport
  instead of an ephemeral one.
- **bacnet-client** gates its `Ipv6Addr` import behind `ipv6`, and
  **bacnet-gateway** drops an unused import.

### Documentation

- **Benchmarks.md** is refreshed with a clean run of all nine Criterion
  suites.

## [0.8.0]

### Spec Compliance — BBMD & Router (ASHRAE 135-2020 Annex J, Clause 6)

A review of the BBMD and router found 22 spec compliance issues, all fixed.

#### Router — Congestion & Reachability (Clause 6.6.3)

- Routers refuse traffic to busy (reason 2) or unreachable (reason 1)
  networks, Router-Busy clears after 30 s, busy and available messages are
  re-broadcast, and unknown messages are rejected (reason 3).
- `RouterTable` gains busy, available and unreachable marking with timestamped
  auto-clear.

#### Router — Route Management (Clause 6.6.3.2/3)

- I-Am-Router-To-Network is always re-broadcast, route updates from other
  ports are accepted with flap detection, and active routes are refreshed on
  use.

#### Router — Network Messages (Clause 6.4)

- Initialize-Routing-Table-Ack and Network-Number-Is get handlers, and
  security messages are no longer rejected.

#### BBMD (Annex J)

- The BBMD includes itself in its BDT, non-BBMD Forwarded-NPDUs use the
  originating address, Distribute-Broadcast-To-Network and short registrations
  NAK, and the BDT can persist to a file.

#### TSM (Clause 5.4)

- A drop guard frees the invoke ID when a confirmed request's task is
  cancelled.

### Spec Compliance — Transport Layer (ASHRAE 135-2020 Clauses 7-9, Annexes J, U, AB)

A review of all five transports found 34 spec compliance issues: 31 fixed and 3 deferred.

#### MS/TP — State Machine (Clause 9.5)

- MS/TP uses the right token-loss timeout and per-station offset, finishes on
  a reply, validates the reply source, handles ReplyPostponed, and discards
  frames after an inter-byte gap.

#### BACnet/IPv6 — VMAC & Address Resolution (Annex U)

- Virtual-Address-Resolution frames have the right sizes, unicast uses a
  learned VMAC table, and B/IPv6 adds address resolution, a configurable
  multicast scope and foreign-device registration.

#### BACnet/SC — Client (Annex AB)

- Heartbeat-ACKs omit VMACs, BVLC-Results parse their result code,
  Connect-Accept message IDs are checked, `stop()` sends Disconnect-Request,
  and the hub's Device UUID is stored.

#### BACnet/SC — Hub (Annex AB)

- The hub requires a full ConnectRequest, NAKs early and unknown messages,
  relays broadcasts in parallel, enforces each client's max NPDU, and probes
  idle clients with heartbeats.

#### BACnet/SC — TLS (Annex AB.7.4)

- Every TLS client configuration requires TLS 1.3.

#### Ethernet — LLC Commands (Clause 7.1)

- XID and TEST commands are handled, the BPF filter admits them, and transient
  receive errors no longer stop the loop.

#### BIP — Foreign Device (Annex J)

- Foreign-device registration and broadcast NAKs are logged as errors.

#### Cross-Cutting Transport Improvements

- A second `start()` returns an error instead of leaking, "not started" is
  `Error::Transport(NotConnected)` everywhere, receive loops no longer stall
  on slow consumers, `stop()` clears state, and `bip6` sits behind the `ipv6`
  feature.

### Spec Compliance — Stack-Wide (ASHRAE 135-2020 Clauses 5, 6, 12, 13, 15, 16, 20)

A review of the other layers found 43 spec compliance issues; every critical, high and medium one is fixed.

#### Encoding & APDU (Clause 20)

- SegmentAck window sizes clamp to 1 to 127, and reserved max-APDU values log
  a warning.

#### Types & Enums (Clause 21)

- LifeSafetyOperation values are reordered, and LifeSafetyMode OEO values, a
  DaysOfWeek type and 11 BACnetPropertyStates variants are added.

#### Services (Clauses 13-16)

- TextMessage tags and the ReinitializeDevice password size are corrected,
  EventNotification gains `message_text`, and GetEnrollmentSummary gains its
  enrollment filter.

#### Objects (Clause 12)

- The nine event-capable types compute IN_ALARM, Value_Source tracking fields
  are added, and the trait gains `set_overridden()`.

#### Client (Clause 5.4)

- Segmented response reassembly acknowledges per window, handles duplicates
  and NAKs correctly and aborts when segmented responses aren't accepted, and
  the device table purges stale entries.

#### Server

- COV `ack_required`, DCC DISABLE, COV-property cancellation, RPM device
  wildcards, GetEnrollmentSummary priorities, Event_Enable reads and schedule
  times are corrected.

#### Network (Clause 6)

- Routers deliver remote broadcasts locally, pass network messages through,
  forward proprietary messages and report the real port in
  Init-Routing-Table-Ack.

### Python Bindings Improvements

- Rewritten type stubs, time synchronization, directed Who-Is, auto-routing
  reads and writes, `add_device()`, `discover()`, more `PropertyValue`
  constructors, structured error attributes, and DCC and reinitialize
  passwords.

### Added

- **New crate: `bacnet-gateway`**, an HTTP REST and MCP server for BACnet
  networks.
- `LoopbackTransport` for in-process composition, RS-485 GPIO direction
  control, concurrent multi-device client batches, client auto-routing and
  concurrent server dispatch.
- Architecture documentation and expanded API guides.

### Changed

- Dependencies are updated, resolving aws-lc-sys and rustls-webpki security
  advisories.

### Removed

- The Java/Kotlin bindings and their CI jobs.

## [0.7.2]

### Added

- **New crate: `bacnet-gateway`**, an HTTP REST API and MCP server with
  discovery, property access, local object management, a BACnet knowledge base
  and bearer-token authentication.
- `LoopbackTransport` and `AnyTransport::Loopback` for in-process composition.

## [0.7.1]

### Fixed

- The maturin wheel build works again without the invalid `python-source`
  setting.

## [0.7.0]

### Spec Compliance (ASHRAE 135-2020)

A seven-area compliance review brought more than 55 fixes across the stack.

#### BACnet/SC (Annex AB)

- SC control flags, Connect payloads (now with the Device UUID),
  control-message VMACs, BVLC-Result NAKs, header options and the broadcast
  VMAC follow Annex AB; the hub rewrites unicast VMACs, non-binary WebSocket
  frames close with 1003, and reconnects back off from 10 to 600 s.

#### BACnet/IPv6 (Annex U)

- B/IPv6 function and result codes, the Original-Unicast and Forwarded-NPDU
  headers and the FDT grace period are corrected, and the receive buffer grows
  to 2048 bytes.

#### Network Layer (Clause 6)

- I-Am-Router-To-Network is broadcast, final-hop delivery strips DNET, invalid
  SNETs and misaddressed messages are refused, and reject reasons are
  corrected.
- Routers re-broadcast I-Am-Router, forward Who-Is-Router, track reachability
  through Router-Busy and Router-Available, relay rejects and answer table
  queries.

#### Object Model (Clause 12)

- Property_List leaves out the four standard properties, Status_Flags is
  computed, and Object_Name is writable everywhere.
- Device gains Device_Address_Binding and Max_Segments_Accepted, commandable
  objects gain Current_Command_Priority and Value_Source tracking, and new
  detectors and event properties cover the binary, multi-state and analog
  objects.

#### Services (Clauses 13-16)

- SubscribeCOV lifetime 0 means indefinite and requires COV support,
  TextMessage, AcknowledgeAlarm, DCC, ReadRange and WriteGroup follow their
  clauses, RPM reports per-property encode errors, and COV subscriptions are
  keyed by property.

#### MS/TP (Clause 9)

- MS/TP fixes T_slot, initialization, token passing, Poll-For-Master, reply
  timeouts and NO_TOKEN arbitration, and adds EventCount and T_turnaround.

#### APDU Encoding (Clauses 5, 20)

- Window sizes clamp to 1 to 127, 256 segments are allowed, character set
  names are corrected, and the TSM gains an APDU_Segment_Timeout.

### BTL Compliance Test Harness

#### Test Harness

- **New crate `bacnet-btl`**: a BTL Test Plan 26.1 harness with 3808 tests
  across 13 sections, self-test, external-device and serve modes over BIP or
  SC, and Docker topologies.

#### Stack Compliance Fixes Found by BTL Tests (~40 fixes)

- Missing Device, Schedule, Lighting, Staging and event properties, wildcard
  Device reads, COV support on 11 more object types, commandable pattern
  values, and the new Color and Color Temperature objects.

### Code Review Fixes

#### Critical

- A segmented-send panic, silent u16 and u32 truncation in encoders, and a
  server dispatch `expect()` are fixed.

#### Security

- The I-Am-Router broadcast loop, routing-table bounds and reserved networks,
  BDT size panics, and SC hub pre-handshake limits and reserved VMACs are
  handled.

#### Concurrency

- TLS WebSocket lock ordering is fixed, SC hub broadcast relay is bounded, and
  COV delivery uses oneshot channels instead of polling.

#### Correctness

- COV subscription keys, DeleteObject COV cleanup, event invoke IDs,
  day-of-week numbering and SubscribeCOVProperty content are corrected, with
  added bounds checks and overflow guards.

### New Server Handlers

- GetAlarmSummary, GetEnrollmentSummary, Confirmed and Unconfirmed
  TextMessage, LifeSafetyOperation, WriteGroup and
  SubscribeCOVPropertyMultiple handlers, wired into dispatch.

### Python Bindings

- `rusty_bacnet.pyi` type stubs and a `py.typed` marker for IDEs and type
  checkers.

### Other

- Trend Log polling state moves into the server, LoopbackSerial buffers excess
  bytes, and Init-Routing-Table ACKs encode only `count` entries.

## [0.6.4]

### Changed

- BIP and confirmed-request internals are refactored, BBMD state is created at
  `start()` with the bound address, and `register_foreign_device` is renamed
  `register_foreign_device_bvlc`.

### Added

- `bvlc_request` refuses concurrent management requests, and the
  Forwarded-NPDU source MAC difference between BBMD and foreign-device modes
  is documented.

## [0.6.3]

### Added

- Interactive shell session state (`target`, `status`), BBMD auto-renewal, the
  remaining commands (`ack-alarm`, `time-sync`, `create-object`,
  `delete-object`, `read-range`), `discover --bbmd`, colored output and
  discovery progress.

### Changed

- Shell output helpers are deduplicated, dead code removed, and the BIP shell
  separated for BBMD commands.

### Fixed

- Repeated interactive `discover --target` finds devices again, and an unused
  import is gone.

## [0.6.2]

### Added

- CLI `discover --target`, `--bbmd` and `--dnet`, backed by
  `who_is_directed()`, `who_is_network()` and
  `NetworkLayer::broadcast_to_network()`, also in the shell.

### Fixed

- Backspace in the interactive shell deletes characters visually.

## [0.6.1]

### Added

- `bacnet capture` for live packet capture and pcap analysis with a BACnet
  frame decoder, behind the `pcap` feature; pre-built CLI binaries for Linux,
  macOS and Windows; and `docs/CLI.md`.

### Fixed

- Stale `nicegates` org references are replaced with `jscott3201`.

## [0.6.0]

### Added

- BBMD client API on `BipTransport` and `BACnetClient` (`read_bdt`,
  `write_bdt`, `read_fdt`, `delete_fdt_entry`, `register_foreign_device`),
  with working CLI `bdt`, `fdt`, `register` and `unregister` commands and
  table or JSON output.
- BACnet/IPv6 CLI support (`--ipv6`, `--ipv6-interface`, `--device-instance`,
  bracketed targets) and `Bip6ClientBuilder`.

### Changed

- BBMD management commands are limited to the BIP transport.

## [0.5.5]

### Fixed

- The Java/Kotlin Gradle publish URL points at the right GitHub org.

## [0.5.4]

### Fixed

- The WASM npm package has the `repository` field npm provenance needs.

## [0.5.3]

### Fixed

- Clippy's `io_other_error` in the Ethernet transport and `inherent_to_string`
  in the WASM bindings (Rust 1.93).

### Changed

- CHANGELOG entries for patch releases unblock the release pipeline.

## [0.5.2]

### Fixed

- Clippy's `io_other_error`: the Ethernet transport uses
  `std::io::Error::other()`.

## [0.5.1]

### Added

- Kotlin examples and a JMH benchmark suite, with results in Benchmarks.md.

### Fixed

- `Display` for `JsObjectIdentifier`, UniFFI's Tokio runtime on async blocks,
  and the benchmarks crate version.

### Changed

- CLAUDE.md covers the Java/Kotlin build.

## [0.5.0]

### Added

- **Java/Kotlin bindings:** the `bacnet-java` crate through UniFFI 0.31, with
  an async client, server object builders and COV streams, published as a
  multi-platform JAR to GitHub Packages.
- CI builds the native libraries on five platforms and publishes the JAR on
  release tags.

## [0.4.0]

### Added

- **WASM/JavaScript support:** the `bacnet-wasm` crate, a BACnet/SC thin
  client for browsers with service codecs and TypeScript definitions.
- CI checks the WASM build and publishes the npm package on release tags.

## [0.3.0]

### Fixed

- CI builds aarch64 Linux wheels on a native ARM64 runner instead of
  cross-compiling.

## [0.2.0]

### Changed

- Client-server integration tests move to `bacnet-integration-tests`, breaking
  the circular dev-dependency that blocked publishing.

### Fixed

- CI builds aarch64 Linux wheels under QEMU without sccache, and publishes
  crates in a simpler order.

## [0.1.5]

### Fixed

- CI publishes the server and client in the right order and builds aarch64
  Linux wheels.

## [0.1.4]

### Fixed

- Every workspace dependency declaration carries a version, so the crates
  publish.

## [0.1.3]

### Fixed

- Cargo Deny allows MPL-2.0 for `serialport`, and an Ethernet test imports
  `TransportPort`.

## [0.1.0]

Initial release of the Rusty BACnet protocol stack implementing ASHRAE 135-2020.

### Protocol Stack

- Application, network and transport layers with full BACnet encoding, two-way
  APDU segmentation and NPDU routing with hop counts.

### Transports

- BACnet/IP with BBMD, BACnet/IPv6, BACnet/SC with its hub, MS/TP and Ethernet
  (the last two Linux only).

### Services (24 modules)

- Property access, object management, discovery, COV, file access, alarm and
  event, device management and list operations, plus PrivateTransfer,
  ReadRange, TextMessage, VirtualTerminal, WriteGroup, LifeSafety and Audit.

### Object Types (62)

- The standard object types, from the analog, binary and multi-state families
  through access control, elevator, life safety, lighting, scheduling,
  trending and audit to the twelve value types.

### Client

- An async Tokio client with a transaction state machine, 31 service methods,
  segmentation, discovery with a device cache, retries, and `bip_builder()`,
  `sc_builder()` and `generic_builder()`.

### Server

- An async server dispatching 17 services over 62 object types, with COV,
  intrinsic reporting, event enrollment, fault detection, schedules, trend
  logging, DCC and PICS generation.

### Network Layer

- Routing with RouterTable, a multi-port BACnetRouter, priority queuing and
  hop-count loop prevention.

### Python Bindings (PyO3)

- An async API with `BACnetClient`, `BACnetServer` and `PyScHub`, typed enums,
  COV iteration and BIP, IPv6 and SC transports, published to PyPI as
  `rusty-bacnet`.

### Testing & Quality

- 1,682 tests, CI on Linux, macOS and Windows, zero-warning Clippy and
  `cargo-deny`.

### Benchmarks

- Nine Criterion suites, four Python mixed-mode benchmarks and a Docker
  benchmark environment.

### Examples

- Rust and Python examples for BIP, IPv6, SC, COV and device management, plus
  a Docker Compose deployment.
