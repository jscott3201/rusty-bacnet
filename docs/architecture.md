# Architecture Guide

This document explains how the rusty-bacnet crates fit together, how data flows through the stack, and how the major subsystems work.

## Crate layout and selected dependencies

This layout groups responsibilities; it is not a complete Cargo dependency graph.
The arrows below mean “depends on.” Lower-level dependencies and feature edges
are omitted; each crate's `Cargo.toml` is the exact dependency authority.

```text
Foundations
  bacnet-time           Instant and Duration in nanoseconds, the portable cores' shared
                        time (no_std; no allocator, no deps)
  bacnet-npdu           The network-layer vocabulary: a borrowed NPDU view and encoder,
                        message types, reject reasons, priority, NPDU limits (no_std;
                        no allocator, no deps)
  bacnet-types          Enums, primitives, error types (no I/O; no_std + alloc)
  bacnet-encoding       ASN.1 tags, APDU/NPDU codecs, value encoding (no_std + alloc)
  bacnet-services       Service request/response structures (no_std + alloc)
  bacnet-mstp-codec     MS/TP frame codec (no_std; by default no allocator, no deps)
  bacnet-mstp-core      MS/TP master state machine (no_std; by default no allocator)
  bacnet-bip-codec      B/IP and B/IPv6 BVLL codec (no_std; by default no allocator, no deps)
  bacnet-bip-core       B/IP behaviour: a sans-IO node engine, BBMD tables and forwarding
                        (no_std; no allocator); `alloc` adds a B/IPv6 node's neighbour state
  bacnet-router-core    Router behaviour (Clause 6): a sans-IO routing engine over
                        bacnet-npdu's view, network-layer messages, the routing table and route
                        discovery; B/IP and MS/TP port glue behind features (no_std; no
                        allocator)
  bacnet-sc-codec       BACnet/SC BVLC message codec
                        (no_std + alloc; on bacnet-types and bytes)
  bacnet-transport      Data-link transports and framing (B/IP, B/IPv6 BVLL via bacnet-bip-codec;
                        the B/IP node and BBMD via bacnet-bip-core; BACnet/SC messages via
                        bacnet-sc-codec)
  bacnet-network        Network layer, BACnetRouter, RouterTable
  bacnet-objects        BACnetObject, ObjectDatabase, object implementations
                        (no_std + alloc where atomics allow, #1615)
  bacnet-device-core    Sans-IO request core over a borrowed ObjectDatabase: the read
                        and write paths, discovery, the COV subscription table, COV
                        evaluation, the COV-multiple service, capture, histories
                        and report decisions, intrinsic event reporting
                        (commit, sweep, distribution, AcknowledgeAlarm,
                        GetEventInformation, the fault pass), and the reply map
                        the server runs on,
                        and a Responder, a COV and event Reporter and a
                        TimeSynchronization-set Device clock for firmware
                        (no_std + alloc where atomics allow, #2178, #2303, #2321,
                        #2320)

Runtime and application roles
  bacnet-endpoint-core  The shared runtime under a node: lifecycle, ingress, egress,
                        coordination
  bacnet-client         Async requester, transactions, discovery
  bacnet-server         Full server dispatch, COV, events, scheduling
  bacnet-endpoint       Public shared owner composing bounded sibling roles

Operations core (UI-free, for the front ends)
  bacnet-ops-core       Frame decode, value formatting, the object, property
                        and value grammar, labels: no I/O, no Tokio; builds
                        for wasm32 (on the codec crates, bacnet-encoding and
                        bacnet-services)
  bacnet-ops            Target grammar, request limits, high-level client over
                        bacnet-client, watch hub; re-exports bacnet-ops-core
                        at its own paths
  bacnet-tool           The tool's own layer over bacnet-ops: write-safety core
                        (plan, ledger, audit), command classes, BBMD survey
                        (#2560)
  bacnet-mcp            MCP server over the bacnet-ops client; read-only unless
                        a profile offers writes (rmcp SDK; the CLI's `mcp` feature)

Selected direct dependencies
  bacnet-server   -> bacnet-device-core, bacnet-objects, bacnet-network
  bacnet-endpoint -> bacnet-client, bacnet-server, bacnet-endpoint-core,
                     bacnet-network, bacnet-objects
  bacnet-ops     -> bacnet-ops-core, bacnet-client, bacnet-transport
  bacnet-tool    -> bacnet-ops, bacnet-client, bacnet-npdu
  bacnet-mcp     -> bacnet-ops, bacnet-tool, bacnet-client, rmcp
  bacnet-cli     -> bacnet-ops, bacnet-tool, bacnet-client, bacnet-mcp (with `mcp`)  (CLI application)
  rusty-bacnet   -> bacnet-client, bacnet-server, bacnet-endpoint
                                              (PyO3 bindings)
```

`bacnet-client`, `bacnet-server` and `bacnet-endpoint` are all workspace
`default-members`, along with the foundational crates, endpoint-core, `bacnet-ops-core`, `bacnet-ops`, `bacnet-tool`,
integration tests and the MS/TP bus simulator. The CLI
(`bacnet-cli`), the MCP server (`bacnet-mcp`), PyO3 binding (`rusty-bacnet`)
and benchmarks (`bacnet-benchmarks`) are excluded from default builds: the
CLI, the MCP server and the benchmarks pull in heavier application
dependencies, and the Python
extension needs its native Python build context. They remain workspace
members and can be selected explicitly. So does the unpublished firmware link
test, `firmware/link`, which links the MS/TP stack (`bacnet-mstp-codec`,
`bacnet-mstp-core`, with and without extended frames), the B/IP and B/IPv6
codec (`bacnet-bip-codec`), the B/IP node and BBMD (`bacnet-bip-core`) and
a router between a BBMD's B/IP port and an MS/TP port
(`bacnet-router-core`) into bare-metal images without an allocator, and the
APDU stack into one with an allocator, and checks their size
([CI](ci.md#firmware-link-test)).

## Packet Flow

### Inbound (receiving a BACnet request)

```
Physical network (UDP socket / WebSocket / serial port)
    |
    v
TransportPort::start() -> mpsc::Receiver<ReceivedNpdu>
    |  Decodes data-link framing (BVLL for BIP and BIP6, BVLC-SC for SC, MS/TP frames)
    |  Extracts NPDU bytes + source MAC + raw link-layer group provenance + attributes
    v
NetworkLayer::start() -> ApduReceiver
    |  Decodes each NPDU when the receiver is polled, in the consumer's task (#1713)
    |  Decodes NPDU header (version, control, DNET/DADR/SNET/SADR)
    |  Local network controls -> owner control intake -> bounded Number worker
    |  Other raw controls retain their consumer (for example client Reject correlation)
    |  Filters: drops messages not for this device (wrong DNET)
    |  Extracts APDU bytes + source addressing + raw/effective group facts + attributes
    v
Optional EndpointIngress classifier / Client dispatch task / Server dispatch task
    |  Decodes APDU header (PDU type, service choice, invoke ID)
    |  Routes to appropriate handler
    v
Service handler (ReadProperty, ReadPropertyMultiple, WriteProperty, WritePropertyMultiple,
    |  Who-Is and Who-Has through bacnet-device-core)
    |  Decodes service request from APDU payload
    |  Reads/writes ObjectDatabase
    |  Encodes response
    v
NetworkLayer::send_apdu() -> TransportPort::send_unicast()
    |  Encodes NPDU header + APDU payload
    |  Sends via transport
    v
Physical network
```

### Multi-network routing

When `BACnetRouter` is used (multi-transport gateway):

```
Transport A (BIP, network 1)  ─┐
Transport B (SC, network 2)   ─┤──> BACnetRouter
Transport C (MS/TP, network 3) ─┤      |
Loopback (local client/server) ─┘      |
                                        v
                          bacnet-router-core engine (table,
                          rules, rewrite, rejects, discovery)
                                        |
                                  Forward NPDU to correct transport
```

The router receives NPDUs from all transports, checks the destination network number in the NPDU header, and forwards to the appropriate transport. Messages for the local device (DNET matches a loopback port) are delivered to the client/server.

The router retains transport ownership through startup rollback and shutdown.
`stop().await` interrupts sends and awaits router workers plus every transport's
async cleanup. It returns `Result<(), RouterStopError>`; repeated calls share the
same settled result and preserve original errors by reference, without retrying.
Cancelling a stop wait leaves the cleanup owner running. Cancelled startup and
router Drop initiate cleanup while the runtime remains alive, but do not promise
completed cleanup or immediate endpoint reuse. An awaited startup failure settles
all attempted rollback stops and returns the original start error; secondary
cleanup failures are logged with their network number.

`bacnet-router-core` is the router's portable half (#1679); it has been published since 0.13.0. It is `no_std` and needs no allocator: a borrowed view of an NPDU's control information, which a property test holds equal to `bacnet-encoding`'s decoder, and a writer into caller storage; views and writers for the network-layer messages; the routing table in caller-sized arrays, with the convergence modes, busy and unreachable marks, the reject hold-down and aging; bounded route discovery; and the sans-IO `Router` engine over them, all on `bacnet-time`'s `Instant`. The engine takes each frame a port receives, with the time, returns what it means for the router's own application, and has the caller poll the sends it calls for from one output scratch; the hooks of a `Host` authorize protected network messages and observe events. A port is data to it (a network number, the router's MAC there, its group classifier and the longest NPDU it carries), so any link plugs in the same way. It follows the clause throughout, where the hosted router once departed from it too. `BACnetRouter` runs on it: its Tokio tasks hand each port's frames to the engine under one lock, drain the sends it asks for onto the port queues, and keep the local queues, the control gate, data attributes and the send warnings hosted; its `RouterTable` is the engine's table. For firmware, its `bip` and `mstp` features add the glue that joins a `bacnet-bip-core` node, in any of its three modes, and a `bacnet-mstp-core` master to the engine, with no allocator: each port hands the router what its link delivers and carries out the sends the router polls.

Data attributes are carried on `ReceivedNpdu` and `ReceivedApdu`, and attribute-aware send helpers are available on `TransportPort` and `NetworkLayer`. `ReceivedApdu.link_layer_group` preserves whether the incoming data-link destination was a group address, while `ReceivedApdu.is_group` describes the effective BACnet network destination; a routed unicast can therefore have `link_layer_group == true` and `is_group == false`. `ReceivedApdu.global_broadcast` marks an NPDU addressed to the global broadcast network (DNET 65535), which `is_group` alone does not tell apart from a local or one-network broadcast. BACnet/SC maps every inbound Annex AB Data Option to these attributes and maps outbound attributes back to SC Data Options. Unknown Data Options do not block NPDU delivery. For received Encapsulated-NPDUs, an unsupported Must Understand Destination Option returns a BVLC-Result NAK with the original option marker to the unicast source through the hub and drops broadcast without a result. This message-level NAK does not close the source connection. A Destination Option without Must Understand does not block delivery. The current `DataAttribute.must_understand` field stores the Data Option bit-6 value, but Addendum 135-2020cf Every Segment behavior is not implemented. The router preserves inbound data attributes when forwarding unicast or broadcast NPDUs across attribute-capable transports, while data links that do not support attributes expose an empty list on receive and ignore attributes on send.

## Transport Abstraction

All transports implement the `TransportPort` trait:

```rust
pub trait TransportPort: Send + Sync {
    fn start(&mut self) -> impl Future<Output = Result<mpsc::Receiver<ReceivedNpdu>, Error>> + Send;
    fn stop(&self) -> impl Future<Output = Result<(), Error>> + Send; // through a shared reference; later sends fail (#2617)
    fn abort(&self); // at once, for Drop paths: no waiting, nothing graceful; later sends fail (#2617)
    fn send_unicast(&self, npdu: &[u8], mac: &[u8]) -> impl Future<Output = Result<(), Error>> + Send;
    fn send_broadcast(&self, npdu: &[u8]) -> impl Future<Output = Result<(), Error>> + Send;
    fn local_mac(&self) -> &[u8];
    fn local_receive_apdu_capacity(&self) -> u16; // stable local declaration
    fn egress_apdu_limit(&self) -> u16; // current outgoing path limit
    fn supports_local_nonrouter_number_controls(&self) -> bool; // opt-in, default false
    fn bip_port(&self) -> Option<BipPort>; // registration metadata: endpoint and B/IP mode
    fn bip6_port(&self) -> Option<Bip6Port>; // the B/IPv6 counterpart: endpoint, VMAC, group, mode
    fn max_npdu(&self) -> NpduLimits; // longest NPDU sent, unicast and broadcast; default 1497
    fn max_npdu_changes(&self) -> Option<watch::Receiver<NpduLimits>>; // SC: its hub's limit; default None
    fn link_returns(&self) -> Option<watch::Receiver<u64>>; // SC hub reconnects, B/IP(v6) foreign re-registration; default None
    fn prepare_for_routing(&mut self); // BACnetRouter calls it before start; MS/TP turns on extended frames
    fn data_link(&self) -> Option<DataLink>; // which link this is; a wrapper forwards it
    fn closed_on_purpose(&self) -> bool; // whether its owner closed the link, not a failure (#3160); default false
    // ...and more defaulted methods: sends with data attributes, group and
    // broadcast addresses, a router port's networks and links, a BACnet/SC
    // port's status, and access to a wrapped B/IP or B/IPv6 transport.
}
```

A transport that wraps another forwards every defaulted method, or the stack
sees the default in place of the inner link's answer.

`TransportPort` owns data-link framing and link-specific controls. `NetworkLayer` owns NPDU addressing and APDU delivery forms. The `bacnet-endpoint-core` runtime can own one network lifecycle and expose bounded ingress and network-service egress to application-role adapters; those role handles cannot start or stop the network or transport. The public `bacnet-endpoint` crate composes sibling client and server roles on it: a node with a Device runs a full `bacnet-server` server on its seat, with the policies of the builder it is given (#2617). One `Node` owns one B/IP, B/IPv6, SC or MS/TP transport; this is not a multi-link router. See [endpoint scope](rust-api.md#bacnet-endpoint).

Local nonrouter Number controls take a separate bounded path: one serial state owner per standalone client, full server or shared endpoint consumes eligible parsed controls without blocking independent APDU dispatch. Raw network controls remain available for other consumers, including routed Reject correlation. A client or unregistered owner starts UNKNOWN on an opted-in transport; the standalone client asks once, on first need (before its first Who-Is, or when it first stores a routed row), and again when the link reports coming back while the number is still unknown (#2572). Only an explicitly registered B/IP receiving-port object, in any B/IP mode, supplies configured number authority; an unrelated database declaration cannot supply it. The capability is separate from registration metadata and from multiport/router behavior. See [Number controls and lifecycle](rust-api.md#local-network-number-controls).

MAC address format varies by transport:
- **BIP**: 6 bytes (4-byte IPv4 + 2-byte port, big-endian)
- **BIP6**: 3 bytes (the node's VMAC, Annex U.1.3); the transport maps VMACs to
  IPv6 addresses and ports itself, resolving unknown ones (U.5)
- **MS/TP**: 1 byte (station address 0-254)
- **BACnet/SC**: 6 bytes (VMAC)
- **Ethernet**: 6 bytes (IEEE 802 MAC)
- **Loopback**: arbitrary (synthetic, e.g., `[0x00, 0x01]`)

`AnyTransport` is a type-erased enum wrapping all transport types, enabling mixed-transport routing (e.g., BIP + MS/TP + Loopback on the same router). Its MS/TP variant runs over a `BoxedSerial`, so the enum carries no serial-port type parameter, and `BACnetClient` and `BACnetServer` take it as their default transport type.

The transports' OS calls that still need `unsafe` (Winsock, `GetAdaptersAddresses`, `getifaddrs`, the libc `recvmsg`/`sendmsg` fallbacks for targets nix doesn't cover, and the RS-485 ioctl) sit in one private module, `bacnet-transport`'s `sys`, behind safe wrappers. It is the only place in the crate allowed to use `unsafe`, and the crate's `unsafe_stays_in_sys` test fails on unsafe code anywhere else (#1923).

### RS-485 Direction Control (MS/TP)

RS-485 is half-duplex — the transceiver's DE/RE pin must be toggled between transmit and receive. The stack supports three modes:

```
                              ┌──────────────────────────┐
USB RS-485 Adapter ──────────>│  TokioSerialPort         │  Auto-direction
(FTDI, CH340, etc.)           │  (no config needed)      │  (hardware handles DE/RE)
                              └──────────────────────────┘

UART + RTS → DE/RE ──────────>│  TokioSerialPort         │  Kernel RS-485
(DE wired to UART RTS pin)    │  .enable_kernel_rs485()  │  (TIOCSRS485 ioctl)
                              └──────────────────────────┘

UART + GPIO → DE/RE ─────────>│  GpioDirectionPort<S>    │  GPIO direction
(Pi hat, GPIO pin for DE)     │  wraps any SerialPort    │  (gpiocdev, serial-gpio feature)
                              └──────────────────────────┘
```

`GpioDirectionPort` wraps a `SerialPort` with transmit-complete `drain()` support and controls a GPIO pin through the Linux character device API (`/dev/gpiochipN`). It asserts DE before writing, waits for drain, then applies any configured transceiver guard interval before returning to RX. Where the drain fails, the inner port has none, or a write or drain hangs past its time limit (the frame's wire time plus 104 ms), DE goes off by the frame's wire time or at the limit instead, and a port dropped with a frame pending (a stop, an abort, a panic) turns DE off in its `Drop`, so no exit leaves the driver on. Unix `TokioSerialPort` drains through the native serial backend on a blocking worker while retaining exclusive ownership of the stream. Hardware auto-direction and kernel RS-485 add no userspace direction changes; the transport still drains every frame, to learn when it ended.

### The MS/TP transport and the portable core

`MstpTransport` keeps the serial I/O layer above and runs the master node state machine of `bacnet-mstp-core`, with frames from `bacnet-mstp-codec` (re-exported as `bacnet_transport::mstp::codec`). There is no second state machine or codec in the transport. Its task owns the core and the boxed `Storage` bundle the core borrows (receive buffer, queue handle and action buffers), and acts as the core's adapter:

- **Input.** Every octet a serial read returns goes to `on_octet`, stamped with the time of that read, so the core's own stream decoder (the one the simulator and fuzzers exercise) assembles every frame. A host stamp can only be late, which can only defer this station's sends. T_frame_abort is 100 ms, the most Clause 9.5.3 allows, so a frame whose tail a USB adapter holds back still completes. A read that returns no octets is the port's end of file (`SerialPort::read`): three in a row end the task as a read error does, counted in `serial_read_errors`.
- **Deadlines.** Tokio time is mapped exactly onto the core's nanosecond timeline (`bacnet-time`'s `Instant`) from the moment the transport started. The task sleeps until the earliest of `next_deadline`, the echo hunt's timer and the first expiry in the deferred reply set, and stamps `on_deadline` with the time it woke, so late service shows in the core's lateness histogram (`deadline_lateness`) and, from 5 ms (`HOST_LATE_DEADLINE`: Tokio's timer alone wakes up to 2 ms late), in `late_deadlines`.
- **Sending.** Octets already waiting are fed to the core right before `on_transmit_started`, which hands over the frame's octets only when it confirms the start; the task writes them straight from the core's frame buffer. It is complete when the port's `drain` returns, and never before its time on the wire at the baud rate (a port without a drain is timed by that alone). Each frame, including this station's own consecutive frames, waits T_turnaround after the last activity.
- **Echo.** `SerialPort::echo` says whether the port hears its own frames. With `Echo::Full { grace }` (`Echo::full()` gives 40 ms, room for USB receive latency; zero is refused at start) the transport hunts for the frame it sent in what it reads. Octets that could begin the echo are held back and dropped once the whole frame has matched; an octet that does not fit passes on to the core with as few of the held octets as it takes, so a stray octet before the echo (a peer's pad octet) passes on and the echo behind it is still dropped, and a peer's frame that only starts like the echo passes on whole. The frame is reported complete at the first octet that passes on, when the echo has matched, or at the end of the grace, always before the core is fed anything read after it. The hunt then goes on: an echo under way is still matched as it continues, one not begun is looked for during one more grace (ended by a timer), and the hunt stops at the next confirmed start (octets held in the probe pass on before the station tries to start) or, while an echo under way is still being matched, after T_frame_abort of silence. Held octets that waited longer than T_frame_abort are dropped as a stale fragment. Mismatches, missing echoes and dropped fragments are counted. The filter is `bacnet-mstp-core`'s `EchoFilter`, on the task's clock, and the simulator runs the same one (#2933).
- **Queues.** The core's unicast and broadcast queues (256 NPDUs each) are shared with the send calls behind a short-held mutex, so a full queue or an oversized NPDU is refused at once. NPDUs go out by network priority.
- **Replies.** A Data Expecting Reply for this station goes up with a one-use reply channel; an answer through it goes to `complete_request`. When the core stops waiting it sends Reply Postponed, and the channel is kept in a deferred set: an answer that comes later is queued as an ordinary NPDU to the requester and goes out with the next token (Clause 9.5.6.9). The set holds eight channels, dropping the oldest past that. Each expires at its request's arrival plus the queue's maximum age, when the task wakes to drop it, and an answer queued before then keeps that expiry in the queue; drops and expiries are counted.
- **Counters.** The core keeps no totals: after each event the task takes its counters (`take_counters`), the queues' with them, and adds them to `MstpDiagnostics`' `u64` totals, and a send call takes its queue's. Both take while the totals are locked, so the queue depth shown is the newest.

These host-side guarantees are not physical UART timing qualification.

`MstpTransport::with_execution_mode(MstpExecutionMode::dedicated_thread())` opts into
an OS thread with a current-thread Tokio runtime for the MAC loop. The default
`Tokio` mode retains the application-runtime spawn path. Both modes run the same
core, adapter and 64-entry NPDU receive channel. Serial wrappers retain their existing drain
boundary; native blocking drain jobs use the isolated runtime's blocking pool
when called from the dedicated loop. No per-frame bridge or second MAC machine
is introduced. Already-open async serial resources still depend on their original
reactor, which must remain running.

`stop()` cancels the MAC task, waits for isolated runtime teardown and outstanding
blocking work; the core and its queues go with the task, and later sends are refused.
`abort()` and drop request teardown without waiting. Cancellation cannot interrupt
a blocking syscall or undo bytes already accepted by a driver; a stuck backend
can delay shutdown. Fast or efficient execution is not guaranteed or measured
deterministic timing. Neither execution mode qualifies real hardware timing.

On Linux, `MstpExecutionMode::DedicatedThread(MstpThreadConfig)` can also put
that thread under `SCHED_FIFO` and pin it to CPUs (#501). The thread applies
both to itself before its runtime exists, so the blocking-pool threads it
starts inherit them, and reads each back; `start` fails, keeping the serial
port, when either can't be applied or reads back different. Other platforms
refuse the settings. `MstpTransport::execution_status()` and the diagnostics
handle report the outcome. The [Rust API guide](rust-api.md#real-time-scheduling-and-cpu-affinity-linux)
covers privileges and deployment (PREEMPT_RT, threaded IRQs, memory locking);
on-wire hardware qualification is #502.

### The B/IP BBMD and the portable core

A `BipTransport` in BBMD mode keeps its tables in a `BbmdState`, which runs
the BBMD of `bacnet-bip-core`: a `bacnet_bip_core::bbmd::Tables<128, 128>`
holding the BDT and the FDT in fixed arrays, and the decisions over them.
The core decides; the transport does the I/O and keeps the host's policy:

- **In the core** (`no_std`, no allocator, no clock): BDT validation and
  canonical form, the BBMD's own row, foreign-device registration (the
  time-to-live limits, the per-address quota, reserved capacity), expiry
  after the time-to-live plus the 30-second grace period, and where each
  broadcast goes (Annex J.4.5): an Original-Broadcast-NPDU to each peer's
  distribution address (its address ORed with its inverted mask) and the
  foreign devices; a peer's Forwarded-NPDU to the foreign devices and, when
  it came to this BBMD alone, the local subnet (its own BDT row is two-hop,
  it arrived by unicast, and its sender isn't on this subnet at this BBMD's
  UDP port); a
  registered foreign device's Distribute-Broadcast-To-Network to the local
  subnet, the peers and the other foreign devices, or its NAK; the BBMD's own
  broadcasts. Each decision writes its destinations into storage the caller
  passes. The answers to the four management requests a BBMD serves
  (Register-Foreign-Device, Read-BDT, Read-FDT, Delete-FDT-Entry) come from
  `Tables::serve` too.
- **In the transport**: the foreign-device policy, source list and
  registration rate limit and the Delete-FDT-Entry list, which reach the
  core through its `bbmd::Rules` trait (a refused registration doesn't use up
  the rate limit), the FDT and fan-out counters, BDT persistence, the
  management rate limiter (applied to a table ACK after `serve` built it),
  the fan-out queue and its budgets, and the sockets.

At start the transport asks the host for the mask of the subnet the BBMD's
own address is on, for the last of those conditions; where the host doesn't
report one, a forward from the BBMD's own subnet is rebroadcast.

A BBMD that is the only device of its B/IP network on its subnet, as a BBMD
behind a NAT router usually is (Annex J.7.5), can say so
(`BbmdOptions::alone_on_subnet`, `LocalSubnet::alone` in the core). It then
skips the local rebroadcast of a peer's Forwarded-NPDU, as Annex J.4.5
permits, and also of a foreign device's Distribute-Broadcast-To-Network. The
clause grants the skip for the Forwarded-NPDU only; extending it is harmless,
since nothing else on the subnet would receive the broadcast and the BBMD's
own application still gets the message. Peers and foreign devices get both
as before. It is
off by default: any other device of the network on that subnet would stop
hearing remote broadcasts.

Behind a NAT router (Annex J.7.5, #940) the core runs the BBMD under its
global address (`Tables::set_nat`, with a `bbmd::Nat`): its BDT must name
that address as the own row and be two-hop only, and the Forwarded-NPDUs it
builds carry that address as their origin, except a foreign device's
Distribute-Broadcast-To-Network from a public registration source, which
keeps its own. The host keeps the socket's private address for the node's
link, its echo filter and its subnet.

`BbmdState` maps `std::time::Instant` onto the core's nanosecond clock
(`bacnet-time`'s `Instant`, which `bacnet-mstp-core` takes too) with a
centred `bacnet_time::HostClock`: the state's creation sits at the middle
of the range, so every instant maps exactly both ways. Each decision takes
the state's lock once, copies its destinations out, and releases it before anything is sent; no await happens
under the lock. A purge task removes lapsed registrations every second, and
each decision skips them either way. Firmware can drive the same
`bacnet_bip_core::bbmd::Tables` directly, sized to fit.

### The B/IP node engine

`bacnet_bip_core::node` is a sans-IO B/IP node in normal, foreign-device and
BBMD mode, in two layers:

- **`Link`**, the fixed configuration (own address, subnet, mode, datagram
  budget), makes pure decisions. `Link::receive` applies the receive rules in
  a fixed order (truncation, group source, broadcast listener, header,
  destination, the host's rate limit, payload), drops own echoes and group
  origins, and answers each BBMD-only request with its own NAK
  (`BvlcFunction::nak`). In BBMD mode it hands the BBMD's share of the
  other five to the caller for `bbmd::Tables` instead; Write-BDT is refused
  in every mode. `Link::unicast` and
  `Link::broadcast` say what to send, refusing NPDUs over the budget (by
  default Table 6-1's 1497 octets), and a unicast to one of the link's group
  addresses (#1677).
- **`Node<X>`** holds what changes: up to `X` management exchanges, matched by
  peer and operation with a local generation since a BVLC-Result has no
  invoke ID; a foreign device's registration (backoff after a loss, capped at
  the renewal interval; a lease anchored at the earliest send its success
  could answer, ending at the time-to-live without the BBMD's grace period,
  which holds while every result arrives within an answer window of at least
  one response timeout; manual requests that could change that registration
  are refused); broadcasts held until the first registration attempt
  resolves; and the timers. Callers poll its actions after every call.

The engine has no buffers: deliveries borrow the datagram, and every send is
a `Bvll` the caller encodes. A node that is not a BBMD links no BBMD code.

The Tokio `BipTransport` runs on it (#1622):

- **The link decides without a lock.** The receive loop builds a `Datagram`
  for each read (its source, what its destination was for this node, which
  socket read it) and acts on what `Link::receive` returns: an NPDU handed
  up, a NAK, a response matched under the node's lock, the BBMD's share for
  `BbmdState`, or a drop counted in `receive_counters()`. The send paths ask
  `Link::unicast` and `Link::broadcast`; only a foreign device's broadcast
  takes the node's lock.
- **The node sits behind a std mutex**, which a response, a foreign
  device's broadcast, a management request and the timer take, never across
  an await. After each call its actions are drained under that lock: a
  request that timed out fails at once, and a registration attempt (or the
  broadcasts held for one) waits for one driver task, which makes every such
  send and sleeps until the node's next deadline. Its counts are added to
  the transport's `bvlc_client_snapshot()`, which survives a restart.
- **Two clocks, which never meet.** The node runs on Tokio time from the
  start, so paused-time tests drive it; the BBMD keeps its std clock. No time
  on one is compared with a time on the other.
- **Settings.** It runs with eight exchange slots, shared by the management
  helpers and registration; `Retry::Backoff`; up to 16 broadcasts held until
  the first registration attempt after a start resolves; in foreign mode,
  Forwarded-NPDUs taken only from the configured BBMD by unicast; and the
  default datagram budget, NPDUs up to 1497 octets (#1622). The link refuses
  a unicast to a group address, so `NetworkLayer::send_apdu` and a router
  send an Unconfirmed-Request for one at the link's own UDP port as its
  local broadcast; a router drops anything else for a group DADR, network
  messages and relayed rejects included (#1677).

### Testing MS/TP without hardware

`bacnet-mstp-sim`, a test-only crate that is not published, puts several
`bacnet-mstp-core` masters on a simulated RS-485 line and runs them in
virtual time: ten-bit characters at the configured baud rate, collisions,
noise, power loss and slow adapters, with Clause 9 invariants checked after
every event. Its scenarios cover ring formation, rotation, replies, joins and
leaves, token loss and noise, plus randomized fault runs. The crate
documentation describes the model and what it leaves out, such as electrical
effects and propagation delay. The simulator feeds each core octet by octet
from virtual time; the host `MstpTransport` drives the same core from chunked
reads, and its own tests (Clause 9 regressions for #1608 among them) run it
against a scripted peer in paused Tokio time.

## Object Model

Every BACnet object implements the `BACnetObject` trait:

```rust
pub trait BACnetObject: Send + Sync {
    fn object_identifier(&self) -> ObjectIdentifier;
    fn object_name(&self) -> &str;
    fn read_property(&self, property: PropertyIdentifier, array_index: Option<u32>) -> Result<PropertyValue, Error>;
    fn write_property(&mut self, property: PropertyIdentifier, array_index: Option<u32>, value: PropertyValue, priority: Option<u8>) -> Result<(), Error>;
    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]>;
    // ... plus defaulted methods and one accessor per optional behaviour
    // (COV, event reporting, schedules, logs, files), each `None` by default
}
```

The metadata rows are the object's only property list: Property_List, the
required properties and property presence all derive from them, through the
free functions in `bacnet_objects::property_metadata` (#2197).

`ObjectDatabase` stores `Box<dyn BACnetObject>` keyed by `ObjectIdentifier`, with secondary indexes by name (for WhoHas) and by type (for efficient enumeration).

## Concurrency Model

The stack runs on a Tokio multi-threaded runtime.

**Lock ordering** (server): always lock `db` (ObjectDatabase) before `cov_table` (COV subscriptions). The COV fanouts read an object under the database guard and take the table's write guard before releasing it: the Single fanout runs `bacnet-device-core`'s `cov::evaluate` there, which decides each notification and issues its completion ticket, and both guards drop before any send (#2303); no path holds the table guard and then waits for the database. The COV-multiple timestamped histories (`bacnet-device-core`'s `cov::timed`, #2320) sit behind a mutex of the server's that is taken last, after either guard or alone, and only for a synchronous section: the claims and send turns that settle themselves when dropped take nothing else. A capture reads its objects before it takes that mutex and holds it only to queue what it read; SubscribeCOVPropertyMultiple holds it for the whole of its synchronous service call (`cov::subscribe_cov_property_multiple`), under the database and table guards, and drops no claim or send turn inside. The Multiple fanout runs the core's `cov::multiple_report` steps the same way: `Reading::gather` under the database and table guards with that mutex held for the one synchronous call, then `Gathered::split` under the database guard with it held again; neither drops a guard of the store, and the fanout guards the turn and every part's claim before it awaits a send. A confirmed report begins under the table guard alone, with the mutex taken last for the step that also settles its claims. With target Audit configured, a DeviceCommunicationControl change and its timer's expiry take the DCC timer slot first and `db` second, to report the change under the slot (#1387); nothing takes the slot while holding `db`. Violating either order risks deadlock.

**Resource exhaustion caps**:
- COV subscriptions: 1,024 max
- BBMD tables: 128 BDT rows and 128 FDT entries
- Objects per database: 10,000
- Router table entries: 256
- Segment receivers: 128 (prevents DoS from abandoned segmented transfers)
- Segmented response senders: 128, at most 8 of them for one peer by default (`max_segmented_responses_per_peer`)
- COV in-flight: 255 (matches u8 invoke ID range)
- MS/TP frame buffer: 511 bytes (one standard frame), or 1,516 with extended frames on
- MS/TP queues: 256 pending unicast and 256 pending broadcast NPDUs

**Client APDU retry**: 3 retries by default, invoke ID reused across retries, cleaned up on final timeout.

## Server Engine

The `BACnetServer` spawns several background tasks:

| Task | Purpose | Interval |
|------|---------|----------|
| Dispatch | Receives APDUs, routes to service handlers | Event-driven |
| COV purge | Removes expired COV subscriptions, and ends confirmed reports past their deadline whose worker never reported (#2303) | 30s |
| Fault detection | Runs each object's reliability evaluation through `bacnet-device-core`'s `event::fault_pass`, logging a hook's failure once until it changes (#2303) | 10s |
| Intrinsic reporting | Commits the transitions whose Time_Delay has ended through `bacnet-device-core`'s `event::sweep`, then sends what `event::distribute_event` builds once the guard is dropped; it also wakes at `event::next_due`, no sooner than 100 ms after its last sweep, so a delay ends on time (#2303). It isn't told about writes: it never sleeps past the next one-second sweep, a write's delay ends at least a second later, and the write path and the sweep share the database lock | 1s, and at each due instant |
| Event enrollment | Evaluates Event Enrollment objects against their monitored properties | 10s |
| Trend log | Records data samples for trend log objects | Per-object interval |
| Schedule tick | Evaluates Schedule objects (exceptions by period and priority, weekly schedule, Schedule_Default, within Effective_Period) against one Device clock frame and Calendar states, and writes changes at Priority_For_Writing; a write that commits to a Schedule runs its pass at once, which also sends on a Present_Value written while out of service and relinquishes slots a change of references or priority left behind; each target's result feeds the Schedule's Reliability | 60s |

The server handles 20+ services including ReadProperty, WriteProperty, ReadPropertyMultiple, WritePropertyMultiple, SubscribeCOV, CreateObject, DeleteObject, DeviceCommunicationControl, GetEventInformation, GetAlarmSummary, LifeSafetyOperation, AtomicReadFile, AtomicWriteFile, TimeSynchronization, and more.

ReinitializeDevice (Clause 16.4) is how a peer asks a device to restart, to
apply changes, or to step through a Clause 19 backup or restore. The server
decodes it and checks the password, then passes a `ReinitializeContext` (the
requested state, the requester's source and provenance, the invoke ID) to the
handler set with `on_reinitialize`, which carries it out with the object
database write-locked; an error the handler returns is sent in place of the
SimpleACK. Without a handler, or for a state Clause 16.4 does not define, the
request is refused with `SERVICES / SERVICE_REQUEST_DENIED` before its password
is compared (#2938). Malformed-request errors keep their precedence. Once the handler accepts
ACTIVATE_CHANGES or WARMSTART, the server activates the values written to
Network Port objects under the same lock (a BBMD's BDT and registration
setting, #1578); a refusal from the transport becomes the reply. The SimpleACK leaves only
after the handler returns, so a handler registers any restart with
`ReinitializeContext::after_reply`, which runs once the SimpleACK has been
handed to the transport and never for a request answered with an Error
(#1565), and hands slow work to a task. An accepted reset, backup or restore
step is audited as Table 19-5 maps it (#1564). The mutation policy doesn't cover this
service; the handler restricts sources through its context. A handler panic
or a returned Reject is answered `SERVICES / OTHER`, since by then the request
can no longer be rejected (Clause 20.1.8). Endpoint nodes run the same
handler through their full server (#2617).
