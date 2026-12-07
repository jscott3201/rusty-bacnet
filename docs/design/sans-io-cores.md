# Design: rules for sans-IO cores

Status: the rules every new I/O-free core follows, and code moved into one
(#2995); a review of such a change holds it to them. BACnet references are
clause numbers in ANSI/ASHRAE 135-2020, paraphrased.

A *core* is a crate, or a module of one, that holds protocol state and makes
protocol decisions but does no I/O: no socket, serial port, file, task,
lock or clock of its own. Four exist: `bacnet-mstp-core` (the MS/TP master),
`bacnet-bip-core` (the B/IP node and BBMD, and a B/IPv6 node's neighbour
state: section 6), `bacnet-router-core` (the router, and the receive side
of a node that doesn't route) and
`bacnet-device-core` (the server's responder and reporter). The same core
runs in firmware (`firmware/link`), under the hosted Tokio crates, and in a
simulator with a virtual clock (`bacnet-mstp-sim` drives real
`MasterCore`s). The code that drives one, its *adapter*, owns everything
else: sockets, serial ports, TLS, files, tasks, one timer set from the
core's next deadline, locks, queues to the application, the clock, the
random source, wide totals of the core's counters, and logging.

Section 1 states the rules. Most are what the link and network cores
already do, and name a type or function there that shows it. Rule 15 is
shown by `bacnet-device-core` alone, and rule 17 by the cutovers already
made. Rule 14, marked *forward*, has no precedent in a core yet: it says
where its model comes from. Section 2 lists where existing
code, `bacnet-device-core` included, still breaks a rule or settles a
question another way, and which shape a new core takes. Section 3 is the
shape of a new crate, and section 4 the CI it adds.

## 1. Rules

### Time

1. **Time is an argument.** Every call that depends on time takes
   `now: bacnet_time::Instant`. A core with timers reports
   `next_deadline(&self) -> Option<Instant>` and takes
   `on_deadline(&mut self, now)` (`MasterCore::next_deadline` and
   `on_deadline` in `bacnet-mstp-core`; `node::Node::next_deadline` and
   `on_deadline` in `bacnet-bip-core`). Merge deadlines with
   `bacnet_time::earliest`, never `Option::min`, which orders `None` first
   (`MasterCore::next_deadline`, `report::Reporter::next_deadline`).
2. **Time never runs backwards.** A `now` earlier than the latest one the
   core has seen is taken as that latest one, so a clock that steps back
   holds the timers still instead of failing (`MasterCore`, and
   `Router::clock` in `bacnet-router-core`; both crates test it in
   `tests/clock_rule.rs`).
3. **One time type.** Every core takes `bacnet-time`'s `Instant` and
   `Duration`, and the three link and network cores re-export them, so one
   firmware loop feeds an MS/TP port, a B/IP port and a router the same
   `now`. Wall-clock time is data the host sets, never a `SystemTime` the
   core reads: `bacnet_device_core::clock::SyncedClock` is the model. Where
   code below the core must read the time inside a call (the Device's
   Local_Time), the host lends a reader (`clock::MonotonicNow`).

### Inputs and effects

4. **Inputs cannot fail.** What the line did, and the deadlines, go in
   through `on_*` and `receive` calls that return no error
   (`MasterCore::on_octet`, `MasterCore::on_deadline`, `Router::receive`).
   An input that breaks the core's contract is ignored and counted
   (`MstpCounters::adapter_errors`). Errors come back from three kinds of
   call only: constructors (`MasterCore::new`, `Router::new`); the host's
   own requests (`Router::originate`, `MasterCore::complete_request`); and
   a call where the host asks leave to act and must hear no, as
   `MasterCore::on_transmit_started` refuses with a `TransmitError` a start
   that would break the line's timing, or that names a frame no longer
   waiting, and returns the frame's octets only when it allows it.
5. **Effects are pulled.** After each call the host polls `poll_action()`
   until it returns `Action::Idle`, and carries out each action
   (`MasterCore::poll_action`, `node::Node::poll_action`,
   `Router::poll_action`). An action that needs a completion carries an id
   the host reports back: `TransmitId` to `MasterCore::on_transmit_started`
   and then `on_transmit_complete`, `ExchangeId` to
   `node::Node::exchange_sent`.
6. **Buffers are the caller's.** Frames come in as borrowed slices, and what
   the core finds in them borrows from them (`router::Received<'f>`,
   `bip_core::node::Received<'d>`). An encoder offers `encoded_len` and
   `encode_into` and refuses a buffer that is too small before writing an
   octet (`bacnet_npdu::Npdu::encode_into`,
   `bacnet_bip_codec::Bvll::encode_into`).
7. **Storage is the caller's where it can be.** Tables and buffers are
   arrays sized by const generics in a storage value the caller owns and
   lends to the core (`bacnet_mstp_core::Storage` for `MasterCore::new`,
   `bacnet_router_core::Storage` for `Router::new`). Its `new` is a
   `const fn` whose result is all zero bits, so firmware keeps it in a
   static in `.bss`. The router's is all zero with its default `Groups`
   rule; a custom rule's storage is when its `GroupClassifier::NONE` is. A
   core is a concrete type: its generics are sizes and the caller's own
   storage or policy types, never a clock, a socket or an executor.

### Errors, configuration and counters

8. **Errors are small `Copy` enums, one per call, `#[non_exhaustive]`**
   (`bacnet_mstp_core::TransmitError`, `RequestError` and `ConfigError`;
   `router::OriginateError`). The enums a host acts on case by case
   (`Action`, `Received`) stay exhaustive, so a new case doesn't compile
   unhandled.
9. **Configuration starts from a `const`.** The caller copies one and sets
   the fields it changes (`MstpCoreConfig::STANDARD`,
   `router::Options::STANDARD` and `HOSTED`), or, where some values have
   no default, from a `const fn new` that takes just those
   (`bip_core::node::Link::new`). Configuration types are
   `#[non_exhaustive]`.
10. **Counters are drained `u32`s.** `take_counters()` returns the counts
    since the last take and starts again from zero; each saturates between
    takes, and the host adds them to totals as wide as it needs
    (`MasterCore::take_counters`, `Router::take_counters`,
    `node::Node::take_counters` in both crates). `counters()` looks without
    taking.

### What stays outside

11. **No log call, clock, random source or lock.** Policy and observation go
    through a host trait whose methods have defaults: `router::Host`, with
    `authorize` and `observe`, is the model. `bip_core::node::Policy` has
    the same shape but passes no time, so a host's rate limit there reads
    its own clock, and only the four management requests pay for the read
    (#2373). The adapter turns counters and observed events into `tracing`.
    `bacnet-device-core` states the same for itself: no I/O, clock, locks
    or async.
12. **Random values are inputs.** No core has a random source in its
    graph. A core that needs a random value (a VMAC, an answer delay, redial
    jitter) takes it as an argument or asks for it with an action, so no
    core depends on `getrandom` and no library has to choose its backend on
    wasm (`bip_core::bip6::random_vmac` takes the octets the hosted
    transport drew).
13. **No 64-bit division and no formatting on a protocol path.** A 32-bit
    target has no instruction that divides a 64-bit value, so one division
    links a routine of about 1 KB; `bacnet-time` converts units by shifts
    instead (its crate docs, "No 64-bit division"). Errors carry static
    labels and numbers and build their text only when displayed, as
    `bacnet-types`' decoder errors do (#1646). The firmware
    budgets count `fmt_functions` and `div64_functions`, both 0 for every
    image, and `memmove_functions` (`firmware/link/size-budget.toml`).
14. **TLS stays outside** (*forward*). A core for a secure link takes and
    gives octets. What the TLS layer established (the handshake kind, the
    key-exchange group, the peer's identity) comes in as plain values, as
    `bacnet-transport`'s `sc/tls_session.rs`, `sc/key_exchange.rs` and
    `sc/authentication.rs` already hold it outside any core, with no TLS
    library type. The certificate checks stay the TLS library's.

### Above the links

15. **Two layers.** A core that a hosted crate locks or awaits around offers
    staged functions and small state objects, which the hosted crate calls
    under its own locks between its awaits, and a facade that strings them
    together for a host with nothing to await. In `bacnet-device-core`,
    `bacnet-server` runs the staged `read`, `write` and `discovery`
    functions, and firmware runs `responder::Responder` and
    `report::Reporter` ([device-core.md](device-core.md) section 4.1). The
    hosted crate never goes through the facade: that would put a lock and a
    queue on every request.

### Tests and cutover

16. **Tests step time by hand.** Plain `#[test]`s that pass each `now`,
    with no runtime; property tests against a model
    (`bacnet-mstp-core/src/queue/model_tests.rs`,
    `bacnet-router-core/tests/table.rs`); a `firmware/link` image with
    size-budget rows for each core firmware links; and, at the cutover, a
    parity test against the hosted code it replaces
    (`bacnet-server/src/server/device_core_parity_tests.rs`).
17. **Cutover.** Code moves into a core as it stood, in commits of its own.
    The hosted crate then runs on the core, and the old copy goes in the
    same PR series. The Tokio MS/TP and B/IP transports, the router and the
    network layer's receive side, and the server's reads, writes and
    discovery each run on their core, with no second copy left.

## 2. Where existing code differs

Code outside the four cores, and in places `bacnet-device-core`, does some
of this another way. A new core follows the rule in this table; code moved
into a core is reshaped to it in a commit after the move.

| Topic | Rule | Elsewhere today |
|---|---|---|
| A `now` earlier than the latest seen | taken as the latest (rule 2) | `device_core::report::Reporter` stores each `now` as given (`self.last = now` in `handle`, `changed`, `reply`, `delivered`, `pop`, `acknowledge_local` and its deadline pass), and its expiry and timeout pass takes it as given |
| Counters | drained `u32`s with `take_counters()` (rule 10) | `device_core::report::ReporterCounters` holds `u64` totals since the reporter was built, of which `Reporter::counters()` returns a clone; there is no `take_counters`, and the COV counts inside are `cov::CovCounters`, also `u64` totals |
| Time type | `bacnet_time::Instant` | `std::time::Instant` in `bacnet-endpoint-core`'s `segmented_request.rs`; `tokio::time::Instant` in `bacnet-network`'s `network_number.rs`; `std::time::Instant`, read from Tokio's clock, in `bacnet-client`'s `discovery.rs` |
| How effects leave | `poll_action()`; a return value when one call yields at most one effect, as `Router::receive` returns its `Received` | a sink the core pushes into (`bip_core::port::Datagrams`); a `Vec` returned (`segmented_request`'s `expire`); an outbox (`Reporter::pop`); `bip_core::bip6::Neighbours::poll` returns the requests to send and the queued NPDUs ready to go as `Vec`s in a `Due`, and only the ends of waits come through `poll_action()` (section 6) |
| Deadline call | `on_deadline(now)`, then `poll_action()` | `Router::on_deadline(now, host)`; `bip_core::port::NodePort::on_deadline(now, out)`; `Reporter::on_deadline(db, ids, now)` beside `Reporter::on_cov_deadline`; `bip6::Neighbours::poll(now)`, whose `Due::next` is the next deadline, with no `next_deadline()` to ask between polls |
| Errors | a small enum at the core's edge; the adapter maps it onto `bacnet_types::Error` | `bacnet-device-core` returns `bacnet_types::Error`, and so do `bacnet-sc-codec`'s two decoders |
| Buffers | the caller's: a borrowed view in, `encoded_len` and `encode_into` out (rule 6) | `bacnet-sc-codec` moved out of `bacnet-transport` as it stood (step S1 of #2995): `ScMessage` owns its payload (`Bytes`) and its options (`Vec`), `decode_sc_message` copies into them, and `encode_sc_message` grows a `BytesMut`. A borrowed view is a later reshape, if firmware asks for one |
| An encoder refuses what it can't state | before writing an octet (rule 6) | `bacnet_sc_codec::encode_sc_message` returns nothing, so it can't refuse header option data longer than the 65,535 octets its length field states: a debug build asserts, and a release build writes the capped length before all of the data. Nothing in the workspace builds such an option (the hosted stack only sends options the decoder read, which the same field bounds), and the function has about 70 call sites outside tests, so the move left it. It gets a fallible encoder with the borrowed view, or with S2 |
| Receive-admission checks | a named outcome per call (rule 8's enums) | `bacnet_sc_codec::admission`, hidden and not a stable API, is `bacnet-transport`'s crate-private checks as they stood: `validate_control` and `validate_connect_request` return `Result<(), Option<Bytes>>` for admit, discard in silence, or refuse with a NAK, and take the decoded message and its wire octets as a pair the caller must keep matched; `is_valid_wss_uri` sits among them. Planned with the SC node core (S2 of #2995): an outcome enum that names the three cases (admit, discard, refuse with the header marker and error code); a decode that returns the first Must-Understand marker with the message, so the pair can't mismatch; and the URI check moved out of the module |
| Addresses | take `&[u8]`; keep and return `bacnet_npdu::Mac`, as `router::Frame` and the routing table do | `MacAddr` in the hosted stack; `BACnetAddress` in `bacnet-device-core` |
| Invoke IDs | one pool, planned for `bacnet-apdu-core` (step A1 of #2995), with a trait as its interface. Until it lands, a core borrows IDs from the host through a trait, as `device_core::report::InvokeIds` does, and keeps no pool of its own | a pool with leases in `bacnet-endpoint-core`'s `coordinator.rs`; the `InvokeIds` trait the host lends to `bacnet-device-core` |
| A confirmed request's timeout and retries (Clause 5.3.1) | one state object, planned for `bacnet-apdu-core` (step A2 of #2995). Until it lands, a core that sends confirmed requests keeps its attempts in a small state object stepped by `on_deadline` (deadline, retries left, whether to resend), as `bacnet-device-core`'s `report/confirmed.rs` table does, so that step can replace it; it copies neither hosted loop | three: `bacnet-client`'s `client/request_wait.rs`, `bacnet-server`'s `server/notification_attempts.rs`, `bacnet-device-core`'s `report/confirmed.rs` |

## 3. Crate shape

| Question | Rule |
|---|---|
| Features | No `std` feature unless the core needs a capability only std has. `#![no_std]` always, with `extern crate alloc` where the floor is `alloc` (a crate whose unit tests want the std prelude writes `#![cfg_attr(not(test), no_std)]`, as `bacnet-sc-codec` does, and `bacnet-types` and `bacnet-device-core` with their `std` feature off: only the test build has std); the adapter adds what std offers. `bacnet-mstp-core`, `bacnet-bip-core` and `bacnet-router-core` have no `std` feature, so a hosted and a firmware build compile the same lines; `bacnet-time`'s `std` adds only `HostClock`. `bacnet-device-core` is the exception: its default `std` feature turns on std in the crates it builds on (`bacnet-objects` among them) and all its optional capabilities, and firmware builds it with `alloc` in place of `std`. A new core follows the first three |
| Allocation floor | Chosen per crate and stated in its crate docs (the MS/TP, B/IP and router cores need no allocator; `bacnet-device-core` needs one). A module that needs one in a crate that otherwise doesn't sits behind an `alloc` feature, off by default, so the crate's floor and its firmware images stay as they were: `bacnet-bip-core`'s `bip6`. An `alloc` core also says which calls allocate, since the instruction counts gate allocation calls on the request path. A core firmware wants without a heap keeps const-generic tables |
| Collections | Without an allocator: sorted arrays and small linear tables (`router_core::table`, sorted by network number). With one: `BTreeMap` or `Vec` off the request path. On the request path, code moved from a hosted crate keeps its structure and hasher. Two hosted maps hash with `bacnet_types::map_hash::BuildMapHasher`, the cheap fixed hasher for maps whose entries the program bounds: the client's transaction table (`bacnet-client`'s `tsm.rs`; only peers it sent requests to) and the server's admission table (`bacnet-server`'s `request_admission.rs`; one entry per running request, capped by its in-flight limit). Its fixed state also keeps runs and instruction counts repeatable. A `no_std` core that takes one over uses `hashbrown`'s map with the same hasher (`map_hash` needs no std). No core uses it yet, and `bacnet-objects` uses std's map, or without std `hashbrown`'s with its default hasher |
| Maps a peer can grow | Never with `BuildMapHasher`, as its docs say. Bound the table and key it by something the peer can't choose freely, or use a `BTreeMap`, as `bip_core::bip6` does for its table of peers, keyed by the VMACs and addresses they claim |
| Time | `bacnet-time` only (rules 1 to 3) |
| Randomness | The host's (rule 12). Invoke IDs need none |
| Logging | None: counters, and an `observe` hook where the hosted code logs. `scripts/ci/check-no-std.sh` fails a graph that holds `tracing` |
| `bytes` | Allowed in an `alloc` core, as `bacnet-device-core` uses it. On ARMv6-M it takes compare-and-swap from `portable-atomic`, whose backend only the final firmware chooses: a core never brings in `portable-atomic` or `critical-section`, nor turns on `bytes`' `extra-platforms` |
| Atomics | A core that needs `alloc::sync::Arc` needs compare-and-swap, so it can't build for ARMv6-M; say so with a `compile_error!`, as `bacnet-device-core` does |

## 4. CI each new core adds

- A line per feature set in `scripts/ci/check-no-std.sh`'s `checks` (and
  the crate in `cas_only` if it needs compare-and-swap), and the same lines
  in `scripts/ci/check-wasm.sh`'s. That script fails while `check-no-std.sh`
  has a line it lacks, and while a published crate is neither in its
  `checks` nor in its `not_yet` list, where a crate that can't build for
  wasm32 yet is named with the reason.
- `scripts/ci/check-default-features.sh` finds a published crate by
  itself; a feature-off build it should lint or document gets a line there.
- Tests with `alloc` and without `std` in CI's Test job, beside those of
  `bacnet-types`, `bacnet-encoding`, `bacnet-services`, `bacnet-objects`
  and `bacnet-device-core`, for a core whose floor is `alloc`.
- A `firmware/link` image with rows in `size-budget.toml` and
  `stack-budget.toml` for a core firmware links (`docs/ci.md`, "Firmware
  link test").
- `perf-counts.yml` (`aim=none` when the change is not an optimization)
  for a change on the request path.
- A fuzz target for the core's `receive` or message call. Fuzz crates are
  their own workspaces, so neither `CI OK` nor `Native OK` builds them; run
  `scripts/ci/fuzz.sh check` and `build`.

## 5. `bacnet-ops-core`: the I/O-free part of the high-level client

`bacnet-ops-core` (step O1 of #2995) is not a core in the sense above: it
holds no protocol state and has no timers. It is the code of `bacnet-ops`
that needs no client: the frame decode, the value formatter, the object,
property and value grammar, labels and quoting, and of `write` the command
priority and the analysis of what a write does. `bacnet-ops` re-exports each
module at its old path. Its graph has no Tokio, transport or client, which
`scripts/ci/check-wasm.sh` holds by building it for
`wasm32-unknown-unknown`. It moved as it stood, with these seams:

- **Errors.** `Priority`'s constructors return the crate's own
  `error::ParseError`, since `OpsError` carries the client's errors and
  stays in `bacnet-ops`, which converts one into its `Parse`. `PagingFault`
  moved down with the formatter's alarm pager.
- **Link refusals.** The decode reads B/IP and B/IPv6 through
  `bacnet-bip-codec` and words a refusal as the transport's mapper does
  (the codec's text after the offset of the field at fault). The codec has
  no dependencies, so the mapper has no home below the transport;
  `bacnet-ops` tests the two wordings against each other
  (`codec_text_parity_tests.rs`).
- **Async without a runtime.** Two readers page through a device's answers
  by awaiting a closure the caller gives. They name no executor; their
  tests, which run under Tokio, stay in `bacnet-ops`, so the crate has no
  Tokio even among its dev-dependencies.
- **Shared helpers.** Three helpers that were crate-private in `bacnet-ops`
  have callers in both crates now, so they are public, documented API
  of this crate: `format::{unit_symbol, is_binary, is_multistate}`. The
  crate has no hidden item but the `test-support` frame builders. Helpers
  only the client uses stayed crate-private in `bacnet-ops`.

Later steps, none planned in detail:

- **`no_std` with an allocator.** Not cheap today: about sixty files take
  `String`, `Vec` and `format!` from the std prelude, the alarm pager keeps
  a `HashSet`, and `bacnet-types`, `bacnet-encoding` and `bacnet-services`
  are built with `std` here. Nothing asks for it: the crate's hosts are a
  browser and the hosted client, not firmware.
- **The target grammar** (`bacnet_ops::target`). Its text forms are pure,
  but it reads a B/IPv6 VMAC with the transport's `parse_vmac_text`, whose
  refusal text is the transport's `Error`, and half the file is generic
  over `TransportPort`. Moving the grammar needs that parser below the
  transport first (it fits `bacnet-types`' `bip6_vmac`), then a split of the
  file. Only `target::routed_station` moved, which the decode needs.
- **Building a write's value** (`write::IntoWriteValue`, `WriteValue`).
  Pure in substance, but its trait returns `OpsError` and takes
  `reading::PropertyRef`, whose own parsing returns `OpsError`. A package
  that builds requests as well as decoding them would want both moved onto
  `ParseError`.

## 6. `bacnet_bip_core::bip6`: a B/IPv6 node's neighbour state

Step N1 of #2995 moved the B/IPv6 neighbour state out of `bacnet-transport`
into `bacnet-bip-core`'s `bip6` module (Annex U.5): the table of the peers'
VMACs and addresses with its bounds and eviction, the resolutions of the
VMACs it lacks, the reverse lookups, the checks of quiet peers and of
contested bindings, and the negative cache. `Neighbours` is the whole of it.
The hosted resolver (`bacnet-transport`'s `bip6/resolver.rs`) is its host:
the lock, the driver task and its timer, the socket, the totals and the
refusal text. The node's receive rules (`bip6/receive.rs`), the start-up
collision probe and foreign-device registration are still the transport's;
they move when a portable B/IPv6 node is asked for.

The state moved as it stood, with these seams:

- **Waits are ids.** The state held a oneshot sender per waiting send and
  lookup. It now hands out a `ResolutionId` with each wait
  (`Route::Wait`, `VirtualRoute::Wait`) and names it again in an `Action`
  (`Resolved`, `VirtualResolved`, `Failed`) from `poll_action()` when the
  wait ends (rule 5). The host keeps the sender under the id, beside the
  state and under the same lock, and drains the actions before it lets the
  lock go, so a waiter is told at the same point as before. A stop names
  nobody: `clear` drops every id and the host drops every sender, which is
  how a waiting send learned of a stop already.
- **A wait that gave up.** The state used to see a dropped receiver through
  its sender, and freed that wait's place when the next send to the same
  VMAC came. It keeps that timing through a `waiting` predicate the host
  passes to `route` and `resolve_virtual`: the state asks about the ids it
  holds for that VMAC, and drops those the host says nothing waits under.
  An `abandon(id)` call would free the place sooner; that is a behaviour
  change, left for a later step.
- **Time.** `tokio::time::Instant` became `bacnet_time::Instant` (rules 1 and
  3), and the state takes a `now` earlier than its latest as the latest
  (rule 2), which it did not need under Tokio's clock. The host maps Tokio's
  clock with a `bacnet_time::HostClock` read from `tokio::time::Instant`, so
  paused-time tests drive the schedule, and maps the next deadline back for
  the driver's timer; both ways are exact. The clock is centred
  (`HostClock::centred`), because the transport's tests on real sockets move
  the table's recorded times minutes into the past.
- **Counters.** The state took the transport's atomic totals by reference.
  It now keeps drained `u32` counts (`take_counters`, rule 10), which the
  host adds to those totals under the lock. The requests sent and the
  probe's counts were always the host's.
- **Random octets.** `bip6::random_vmac(octets)` shapes a Random Device
  Instance VMAC from octets the host drew (rule 12); the transport's
  `generate_random_vmac` draws them.
- **Storage.** The module needs an allocator (4,096 peers in ordered maps,
  owned copies of queued NPDUs), so it sits behind the crate's `alloc`
  feature, which `bacnet-transport`'s `ipv6` turns on. With the feature off
  the crate is what it was, and no firmware image changes. The hash maps
  became `BTreeMap`s: std's map is not there without std, and the keys are
  the peers' to choose. A queued NPDU is a `Box<[u8]>`, not a `Bytes`, so
  the module adds no dependency.

- **A test aid.** `Neighbours::backdate`, which moves the table's recorded
  times into the past, exists only with the crate's `test-support` feature,
  which `bacnet-transport` turns on from its dev-dependencies alone.

Where it still differs from section 1, by rule 17's "as it stood": the
requests to send and the next deadline come back from `poll(now)` in a
`Due` (see section 2), not through `poll_action()`, `next_deadline()` and
`on_deadline()`; and `Failure`, `Limit` and `Closed` are exhaustive, since
the host words a refusal for each case.
