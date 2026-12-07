# Design: rules for sans-IO cores

Status: the rules every new I/O-free core follows, and code moved into one
(#2995); a review of such a change holds it to them. BACnet references are
clause numbers in ANSI/ASHRAE 135-2020, paraphrased.

A *core* is a crate, or a module of one, that holds protocol state and makes
protocol decisions but does no I/O: no socket, serial port, file, task,
lock or clock of its own. Four exist: `bacnet-mstp-core` (the MS/TP master),
`bacnet-bip-core` (the B/IP node and BBMD), `bacnet-router-core` (the
router, and the receive side of a node that doesn't route) and
`bacnet-device-core` (the server's responder and reporter). The same core
runs in firmware (`firmware/link`), under the hosted Tokio crates, and in a
simulator with a virtual clock (`bacnet-mstp-sim` drives real
`MasterCore`s). The code that drives one, its *adapter*, owns everything
else: sockets, serial ports, TLS, files, tasks, one timer set from the
core's next deadline, locks, queues to the application, the clock, the
random source, wide totals of the core's counters, and logging.

Section 1 lists what the four cores already do; each rule names a type or
function that shows it. Section 2 settles the questions on which existing
code differs. Section 3 is the shape of a new crate, and section 4 the CI
it adds.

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

4. **Inputs cannot fail.** What the line did goes in through `on_*` and
   `receive` calls that return no error (`MasterCore::on_octet`,
   `Router::receive`). An input that breaks the core's contract is ignored
   and counted (`MstpCounters::adapter_errors`). Only constructors and the
   host's own requests return errors (`MasterCore::new`,
   `Router::originate`).
5. **Effects are pulled.** After each call the host polls `poll_action()`
   until it returns `Action::Idle`, and carries out each action
   (`MasterCore::poll_action`, `node::Node::poll_action`,
   `Router::poll_action`). An action that needs a completion carries an id
   the host reports back: `TransmitId` to `MasterCore::on_transmit_complete`,
   `ExchangeId` to `node::Node::exchange_sent`.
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
   static in `.bss`. A core is a concrete type: its generics are sizes and
   the caller's own storage or policy types, never a clock, a socket or an
   executor.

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
    through a host trait whose methods have defaults (`router::Host`, with
    `authorize` and `observe`; `bip_core::node::Policy`). The adapter turns
    counters and observed events into `tracing`. `bacnet-device-core`
    states the same for itself: no I/O, clock, locks or async.
12. **Random values are inputs.** No core today needs one, and none has a
    random source in its graph. A core that does (a VMAC, an answer delay,
    redial jitter) takes the value as an argument or asks for it with an
    action, so no core depends on `getrandom` and no library has to choose
    its backend on wasm.
13. **No 64-bit division and no formatting on a protocol path.** A 32-bit
    target has no instruction that divides a 64-bit value, so one division
    links a routine of about 1 KB; `bacnet-time` converts units by shifts
    instead (its crate docs, "No 64-bit division"). Errors carry static
    labels and numbers and build their text only when displayed, as
    `bacnet-types`' decoder errors do (#1646). The firmware
    budgets count `fmt_functions` and `div64_functions`, both 0 for every
    image, and `memmove_functions` (`firmware/link/size-budget.toml`).
14. **TLS stays outside.** A core for a secure link takes and gives octets.
    What the TLS layer established (the handshake kind, the key-exchange
    group, the peer's identity) comes in as plain values, as
    `bacnet_transport`'s `sc/tls_session.rs`, `sc/key_exchange.rs` and
    `sc/authentication.rs` already hold it, with no TLS library type. The
    certificate checks stay the TLS library's.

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
| Time type | `bacnet_time::Instant` | `std::time::Instant` in `bacnet-endpoint-core`'s `segmented_request.rs`; `tokio::time::Instant` in `bacnet-transport`'s `bip6/vmac_table.rs` and `bacnet-network`'s `network_number.rs`; `std::time::Instant`, read from Tokio's clock, in `bacnet-client`'s `discovery.rs` |
| How effects leave | `poll_action()`; a return value when one call yields at most one effect, as `Router::receive` returns its `Received` | a sink the core pushes into (`bip_core::port::Datagrams`); a `Vec` returned (`segmented_request`'s `expire`); an outbox (`Reporter::pop`) |
| Deadline call | `on_deadline(now)`, then `poll_action()` | `Router::on_deadline(now, host)`; `bip_core::port::NodePort::on_deadline(now, out)`; `Reporter::on_deadline(db, ids, now)` beside `Reporter::on_cov_deadline` |
| Errors | a small enum at the core's edge; the adapter maps it onto `bacnet_types::Error` | `bacnet-device-core` returns `bacnet_types::Error` |
| Addresses | take `&[u8]`; keep and return `bacnet_npdu::Mac`, as `router::Frame` and the routing table do | `MacAddr` in the hosted stack; `BACnetAddress` in `bacnet-device-core` |
| Invoke IDs | borrowed from the host through a trait, as `device_core::report::InvokeIds` does; the host's one pool hands them out in turn | a pool with leases in `bacnet-endpoint-core`'s `coordinator.rs` |
| A confirmed request's timeout and retries (Clause 5.3.1) | one implementation; a new core adds no copy of its own | three: `bacnet-client`'s `client/request_wait.rs`, `bacnet-server`'s `server/notification_attempts.rs`, `bacnet-device-core`'s `report/confirmed.rs` |

## 3. Crate shape

| Question | Rule |
|---|---|
| Features | No `std` feature unless the core needs a capability only std has. `#![no_std]` always, with `extern crate alloc` where the floor is `alloc`; the adapter adds what std offers. `bacnet-mstp-core`, `bacnet-bip-core` and `bacnet-router-core` have no `std` feature, so a hosted and a firmware build compile the same lines; `bacnet-time`'s `std` adds only `HostClock` |
| Allocation floor | Chosen per crate and stated in its crate docs (the MS/TP, B/IP and router cores need no allocator; `bacnet-device-core` needs one). An `alloc` core also says which calls allocate, since the instruction counts gate allocation calls on the request path. A core firmware wants without a heap keeps const-generic tables |
| Collections | Without an allocator: sorted arrays and small linear tables (`router_core::table`, sorted by network number). With one: `BTreeMap` or `Vec` off the request path. On the request path keep what the hosted code uses, a hash map with `bacnet_types::map_hash::BuildMapHasher` (`hashbrown`'s in a `no_std` core), whose fixed state keeps runs and instruction counts repeatable |
| Maps a peer can grow | Never with `BuildMapHasher`, as its docs say. Bound the table and key it by something the peer can't choose freely, or use a `BTreeMap` |
| Time | `bacnet-time` only (rules 1 to 3) |
| Randomness | The host's (rule 12). Invoke IDs need none |
| Logging | None: counters, and an `observe` hook where the hosted code logs. `scripts/ci/check-no-std.sh` fails a graph that holds `tracing` |
| `bytes` | Allowed in an `alloc` core, as `bacnet-device-core` uses it. On ARMv6-M it takes compare-and-swap from `portable-atomic`, whose backend only the final firmware chooses: a core never brings in `portable-atomic` or `critical-section`, nor turns on `bytes`' `extra-platforms` |
| Atomics | A core that needs `alloc::sync::Arc` needs compare-and-swap, so it can't build for ARMv6-M; say so with a `compile_error!`, as `bacnet-device-core` does |

## 4. CI each new core adds

- A line per feature set in `scripts/ci/check-no-std.sh`'s `checks` (and
  the crate in `cas_only` if it needs compare-and-swap), and the same lines
  in `scripts/ci/check-wasm.sh`'s.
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
