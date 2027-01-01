# Rusty BACnet benchmarks

This page reports what rusty-bacnet does on one machine: the 0.14.0
development branch after the round-trip performance pass of
[#1713](https://github.com/jscott3201/rusty-bacnet/issues/1713), measured on
2026-10-21, with an A/B comparison against 0.13.0 on the same machine
([section 1.1](#11-what-changed-since-0130)). It covers how fast it encodes
and decodes, how long a request takes on each
transport, how many requests a server answers, what routing costs, how close
MS/TP gets to the wire, and how small the embedded builds are. It also says
how each number was measured, so you can repeat it, and where the numbers are
weak. [Section 10.1](#101-repeated-comparison-for-1979) adds a separate repeated
comparison against the 0.15.0 development stack, measured later the same day.
The earlier tables remain historical measurements; they are not pooled with
that new dataset.

## Contents

1. [Summary](#1-summary)
2. [Test environment](#2-test-environment)
3. [Encoding and the portable codecs](#3-encoding-and-the-portable-codecs)
4. [Transports](#4-transports)
5. [Routing](#5-routing)
6. [Scale and stress](#6-scale-and-stress)
7. [Docker cross-network results](#7-docker-cross-network-results)
8. [Embedded footprint](#8-embedded-footprint)
9. [Python bindings](#9-python-bindings)
10. [Guidance for future work](#10-guidance-for-future-work)
11. [How to reproduce](#11-how-to-reproduce)

## 1. Summary

These are the figures most projects ask about. Every one comes from a single
run on an Apple M5 laptop over the loopback interface, so treat them as what
the stack itself costs, not as what a building network will show: a real
network adds its own delay, and a real field bus is far slower than the
host.

- **Request latency on IP transports.** One ReadProperty round trip, client
  to server and back, takes a median of 29 microseconds over BACnet/IP
  (B/IP, BACnet over UDP and IPv4), 25 microseconds over BACnet/IPv6
  (B/IPv6), and 48 microseconds over BACnet Secure Connect (BACnet/SC,
  BACnet over Transport Layer Security (TLS) WebSockets through a hub)
  with mutual TLS
  ([section 4](#4-transports)).
- **Server throughput.** One B/IP server answered about 82,000
  ReadProperty requests per second from 10 concurrent clients, and 65,000
  to 71,000 requests per second from 25 to 50 clients. Over B/IPv6 it
  reached 101,000, and over BACnet/SC 93,000 with 50 clients. A weighted
  mix of reads, writes, ReadPropertyMultiple, change-of-value (COV)
  subscriptions and Who-Is reached 85,400 operations per second with no
  errors ([section 6](#6-scale-and-stress)).
- **Database size does not slow reads.** ReadProperty latency stayed at a
  median of 24 microseconds from 100 to 10,000 objects; resident memory
  grew by about 1.3 kilobytes per Analog Input object
  ([section 6.2](#62-object-database-size)).
- **Routing.** A request routed through `BACnetRouter` from one B/IP
  network to another took a median of 43 microseconds against 22 direct,
  so the router hop adds about 21 microseconds on loopback. Under load the
  routed path delivered 57,000 requests per second, 88% of the direct
  path's rate at 50 clients ([section 5](#5-routing)).
- **MS/TP efficiency.** Over a simulated RS-485 line, MS/TP (BACnet's
  Master-Slave/Token-Passing serial link) reached 90% to 100% of the wire
  limit for large replies at every baud rate from 9,600 to 115,200. For a
  small reply the fixed host overhead of about 7 milliseconds per request
  matters more: 93% of the wire limit at 9,600 baud, 52% at 115,200
  ([section 4.4](#44-mstp)).
- **Embedded footprint.** Without an allocator, the MS/TP master node links
  into 17.9 kilobytes of flash and 5.5 kilobytes of static RAM on a
  Cortex-M3, the B/IP codec into 10.9 kilobytes of flash, and a two-port
  B/IP-to-MS/TP router into 43.0 kilobytes of flash and 15.6 kilobytes of
  RAM ([section 8](#8-embedded-footprint)).
- **Python.** A request through the Python package takes 70 to 100
  microseconds, and one Python client reaches about 34,000 requests per
  second with 10 in flight and 36,000 with 16 ([section 9](#9-python-bindings)).
- **Resource limits by design.** A server accepts 64 COV subscriptions per
  subscriber by default, 16 confirmed requests in flight per client, a
  ReadPropertyMultiple answer of at most 256 results, and a BBMD (the B/IP
  broadcast relay) admits 16 registrations per source address per second.
  Some stress steps go past these limits on purpose; each place is noted
  where it shows.

### 1.1 What changed since 0.13.0

Since 0.13.0 the performance pass of
[#1713](https://github.com/jscott3201/rusty-bacnet/issues/1713) cut the cost
of a request round trip in several steps. The last of them, measured here,
did three things:

- The server's per-request handler state shrank from 3,248 to 976 bytes,
  small enough for the memory allocator's fast path.
- A received request carries its reply authority in one pointer each
  instead of 88 bytes inline.
- The network layer no longer runs a task between the transport and the
  application: the receiver decodes each packet as it is read.

Counted with callgrind (an instruction-counting profiler) on Linux, a B/IP
ReadProperty round trip with client and server in one process went from
47,610 to 41,454 instructions on one thread (13% fewer) and from 48,711 to
42,775 on the multi-threaded runtime, with 22 heap allocations instead of 23
and 2,316 bytes allocated instead of 4,588. Those counts compare the
development branch just before this last step with it applied.

**A/B against 0.13.0.** Each pair below ran back to back on this machine,
alternating between the two builds. The 0.13.0 build ran with the
benchmark harness of its own report (commit `deaeb745`); the new build ran
with the current harness, which connects every client before a step's
clock starts and keeps one latency record per client
([#1714](https://github.com/jscott3201/rusty-bacnet/issues/1714)). Both
count one client's requests the same way.

| Measure | 0.13.0 | This edition | Change |
| --- | --- | --- | --- |
| One stress client, ReadProperty (requests per second, two runs) | 29,289 and 29,432 | 40,294 and 39,666 | about 36% more |
| One stress client, median latency (microseconds) | 33 | 22 to 23 | about a third less |
| Routed B/IP to B/IP, 1 client (requests per second) | 17,693 | 22,755 | 29% more |
| Routed B/IP to B/IP, 5 clients (requests per second) | 44,866 | 46,457 | 4% more |
| Routed B/IP to B/IP, 10 clients (requests per second) | 50,004 | 52,928 | 6% more |
| Routed B/IP to B/IP, 25 clients (requests per second) | 56,110 | 57,317 | 2% more |
| Routed B/IP to B/IP, 50 clients (requests per second) | 54,812 | 57,605 | 5% more |
| Routed B/IP to MS/TP at 115,200 baud, 1 client (requests per second) | 66 | 66 | the same: the serial line sets the rate |
| Routed B/IP to MS/TP at 115,200 baud, 5 clients (requests per second) | 67 | 66 | the same |

Against the 0.13.0 edition of this page, measured on 2026-10-13 on the same
machine, the Criterion suites show the same direction: a B/IP ReadProperty
round trip from 35.5 to 28.7 microseconds, B/IPv6 from 31.1 to 24.6, and
BACnet/SC from 54.0 to 48.2; sequential B/IP ReadProperty from 29,300 to
38,600 requests per second. Decoding a ReadProperty request fell from 19.9
to 5.0 nanoseconds ([#1729](https://github.com/jscott3201/rusty-bacnet/issues/1729)).
The router hop gained least: its own ports still hand packets between
tasks, which this pass did not change.

## 2. Test environment

| Item | Value |
| --- | --- |
| Machine | MacBook Pro (Mac17,2), Apple M5, 10 cores (4 performance, 6 efficiency), 16 gigabytes of memory |
| Operating system | macOS 27.2 (build 26B5112a) |
| Rust | rustc 1.99.0 (b940084d7 2026-09-28), release builds; Criterion suites use the `bench` profile |
| TLS provider | rustls with aws-lc-rs |
| Commit | Branch `perf/round-trip-cuts`: `dev` at `f056aba2` with #1713's last cuts (commits `c5c780cb` to `85ee9cea`) and this report's harness fixes. The 0.13.0 A/B: tag `v0.13.0` with the harness of commit `deaeb745` |
| Docker | Not re-run for this edition: [section 7](#7-docker-cross-network-results) is the 0.13.0 run, on Docker Desktop 29.8.2 |
| Python | CPython 3.13.15, the `rusty-bacnet` package built with `maturin develop --release` |
| Date | 2026-10-21 (sections 6.6 and 7: 2026-10-13; section 6.8: 2026-12-11) |

How the numbers were taken:

- Every suite ran by itself, one after another, on an otherwise idle
  machine. Running two suites at once makes both numbers wrong.
- All network traffic stays on the loopback interface (127.0.0.1 or ::1).
  Loopback has no wire delay and almost no loss, so it flatters every
  network figure: it shows the cost of the stack, not of a network.
- Criterion figures are the median of Criterion's estimate over its default
  100 samples, after its warm-up. The stress figures are a single run of
  each step, usually 10 seconds long; they vary by a few percent between
  runs.
- A laptop changes its clock speed with temperature and load. The
  efficiency cores also take some threads. Expect a server-class machine to
  give steadier numbers, not necessarily faster ones.
- The 0.13.0 edition of this page was measured on this machine on
  2026-10-13 with the same compiler and macOS 27.2 (build 26B5091g);
  [section 1.1](#11-what-changed-since-0130) compares the two. The edition
  before it measured 0.8.0 on a machine of the same model under macOS 26.4
  and Rust 1.94, which is not comparable.

## 3. Encoding and the portable codecs

These benchmarks run no input or output: they measure the processor time
of one operation. The times are on the M5; a microcontroller runs the same
code tens to hundreds of times slower.

### 3.1 Application and network layer encoding

Suite `encoding`. The NPDU is the network protocol data unit, the APDU the
application protocol data unit.

| Operation | Median time (nanoseconds) |
| --- | --- |
| Encode a ReadProperty request (service parameters only) | 24.1 |
| Decode a ReadProperty request | 5.0 |
| Encode an NPDU carrying 100 bytes | 16.5 |
| Decode an NPDU carrying 100 bytes | 15.6 |
| Encode a confirmed-request APDU header | 18.4 |
| Decode a confirmed-request APDU header | 10.3 |
| Encode a whole ReadProperty request: service, APDU and NPDU | 82.1 |

A complete request takes about 80 nanoseconds to build, so encoding is a
fraction of a percent of the 29-microsecond round trip in
[section 4](#4-transports). Decoding a ReadProperty request is four times
faster than in 0.13.0 (19.9 nanoseconds then). Decoding an NPDU (11.2
nanoseconds then) and building a whole request (68.7 then) were slower in
that historical comparison. The repeated comparison in
[section 10.1](#101-repeated-comparison-for-1979) confirms a decode difference
and a smaller composite-encode difference under its recorded controls; the
absolute timings differ from this table.

### 3.2 Portable `no_std` codecs and the router core

Suite `codecs`. These crates build for
microcontrollers without an allocator; the same code runs here on the host.
CRC stands for cyclic redundancy check. A routed NPDU names its destination
network and address (DNET and DADR); a router adds the source network and
address (SNET and SADR) when it forwards one.

| Codec | Operation | Median time (nanoseconds) |
| --- | --- | --- |
| B/IP BACnet Virtual Link Layer (BVLL) | Encode an Original-Unicast-NPDU of 13 bytes | 4.5 |
| B/IP BVLL | Decode it | 3.8 |
| B/IP BVLL | Encode a Forwarded-NPDU of 1,497 bytes | 15.7 |
| B/IP BVLL | Decode it (the NPDU is borrowed, not copied) | 3.9 |
| MS/TP frame | Encode a Token frame | 3.7 |
| MS/TP frame | Encode a standard data frame of 501 bytes | 883 |
| MS/TP frame | Decode it | 858 |
| MS/TP frame | Encode an extended data frame of 1,497 bytes | 6,203 |
| MS/TP frame | Decode it (in place) | 5,210 |
| MS/TP frame | CRC-16 over 501 bytes (the standard frame's data check) | 871 |
| MS/TP frame | CRC-32K over 1,497 bytes (the extended frame's data check) | 4,963 |
| Router core | Parse a routed ReadProperty NPDU (DNET, 6-byte DADR) | 7.1 |
| Router core | Parse it and write the final-hop rewrite (DNET dropped, SNET and SADR added) | 9.2 |
| `bacnet-encoding` | Decode the same routed NPDU into its owned form, for comparison | 20.7 |

What the table shows:

- The B/IP codec costs a few nanoseconds whatever the size, because decoding
  only checks the header and borrows the payload.
- The MS/TP frame cost is almost all checksum: the CRC-16 runs at about
  1.7 nanoseconds per byte and the CRC-32K at about 3.3. The default
  CRC-32K uses a 16-entry table to save flash; the `crc32k-table` feature
  trades about 1 kilobyte more flash for half the table lookups. Even the
  slowest case is far below the frame's time on the wire: a 1,497-byte
  extended frame takes 130 milliseconds to send at 115,200 baud.
- The router core's borrowed NPDU view parses a routed NPDU in about a
  third of the time `bacnet-encoding`'s owned decoder takes, and rewrites it
  for the next hop in 9 nanoseconds.

### 3.3 ReadRange of a full Trend Log

Suite `read_range`. The server's cost to answer one ReadRange for 100
records from the middle of a full Trend Log, by request kind and log size,
running the server's own ReadRange on the object database with its default
page limits and no transport. The suite plans the read with no work limit,
where a running server first charges it to the request's work limit. The
page is the same size at every log size, so growth with the log is the
cost of finding the window.

| Request kind | Median time, 10,000-record log (microseconds) | Median time, 100,000-record log (microseconds) |
| --- | --- | --- |
| By position | 10.9 | 11.1 |
| By sequence number | 11.6 | 11.6 |
| By time | 11.8 | 11.7 |
| By time, in a log whose clock stepped back once | 33.9 | 152.3 |

Position, sequence and time lookups cost the same at 10 times the log
size. A log whose clock stepped back can't be searched by halving, so the
time lookup scans it, and grows with the log: still under a fifth of a
millisecond at 100,000 records.

These times are from one run after
[#2924](https://github.com/jscott3201/rusty-bacnet/issues/2924), when the
suite moved to the server's own ReadRange. Its page encoder checks the
reply against the server's size limit as it adds each record, which costs
about 3 to 4 microseconds on a 100-record page: before, the suite timed an
encoder without that check, at 7.5 to 7.7 microseconds for the first three
kinds.

### 3.4 Event summaries of a 4,000-object and a 10,000-object device

Suite `event_summary`. The cost of answering one GetEventInformation, one
GetAlarmSummary and two GetEnrollmentSummary requests, with each handler
running directly on the object database and no transport. Each runs the
handler the server uses, with its default limits: the object limit is
raised to the device's size for the larger device, and the reply limit to
the size of the unfiltered GetEnrollmentSummary's answer. Each device has
the Device object, 20 Notification Class objects, and Analog and Binary
Inputs that report their own events, each through one of the 20 classes:
3,979 inputs in the 4,000-object device and 9,979 in the 10,000-object
one. One input in 50 (2 percent: 80 and 200) is in alarm with the alarm
not yet acknowledged; the rest are normal. GetEventInformation and
GetAlarmSummary each answer with the inputs in alarm. GetEnrollmentSummary
is asked twice: for every enrollment, which answers with all the inputs,
and for the active ones, which answers with the inputs in alarm.

Median times in microseconds, before and after the event index of
[#2920](https://github.com/jscott3201/rusty-bacnet/issues/2920). The
"before" and "after" columns are one run each. Other work was running on
the machine during these runs, so read differences under a fifth as noise.

| Request | 4,000 objects, before | 4,000 objects, after | 10,000 objects, before | 10,000 objects, after |
| --- | --- | --- | --- | --- |
| GetEventInformation | 970 | 32 | 2,491 | 78 |
| GetAlarmSummary | 128 | 5.2 | 296 | 14 |
| GetEnrollmentSummary, every enrollment | 358 | 377 | 863 | 962 |
| GetEnrollmentSummary, active only | 277 | 8.5 | 707 | 23 |

The summary rows were timed with handlers that skipped the server's limits
on the objects read and the reply size. Since
[#2924](https://github.com/jscott3201/rusty-bacnet/issues/2924) the suite
runs the server's own handlers, with those checks. One run then gave, for
the 4,000-object and the 10,000-object device: GetAlarmSummary 6.7 and 16
microseconds, GetEnrollmentSummary for every enrollment 376 and 954, and
for active enrollments 8.7 and 21. GetEventInformation, whose handler did
not change, measured 28 and 68 in the same run, so read differences of a
fifth or less as the machine's.

Before the index, every request read every object of the device. The
object database now keeps a list of the objects that are in alarm or have
a transition to acknowledge, updated as each object changes, and a request
reads only the objects that can be in its answer. GetEventInformation,
GetAlarmSummary and a GetEnrollmentSummary filtered to active enrollments
read the inputs in alarm and nothing else, so their cost follows the
number of alarms, not the size of the device: 20 to 30 times faster here.
They also answer on a device larger than the 4,096-object limit, which
now counts the objects a request reads.

A GetEnrollmentSummary for every enrollment still has every input in its
answer. It passes over the database's storage once, as before, then sorts
the objects it will read by identifier so the answer comes in identifier
order. That sort is extra work: the request is about 5 percent slower on
the 4,000-object device and 11 percent slower on the 10,000-object one in
these runs, which is within the noise of this machine but in the direction
the extra work predicts. Keeping the reporting objects in identifier order
in storage would remove the sort, and is the next step for this request.

An earlier step of #2920 had already made GetEventInformation two and a
half times faster on the 4,000-object device (2,044 to 829 microseconds
on the machine it was measured on), by reading each Notification Class's
number and priorities once per request, not once per summarized input.

## 4. Transports

### 4.1 How these were measured

Suites `bip_latency`, `bip_throughput`, `bip6_latency`, `bip6_throughput`,
`sc_mtls_latency` and `sc_mtls_throughput`. One client and one server in the
same process, over loopback. The server holds a Device, 10 Analog Inputs,
an Analog Output and a Binary Value.

- **Latency** is one request and its answer: ReadProperty of an Analog
  Input's Present_Value, WriteProperty of an Analog Output's
  Present_Value, and ReadPropertyMultiple of 10 Present_Values.
- **Throughput** sends 10, 100 or 1,000 requests one after another, each
  waiting for its answer, and reports the batch's time. It is sequential,
  so it is close to the inverse of latency; for concurrent clients, see
  [section 6.1](#61-concurrent-clients).
- BACnet/SC runs through a hub in the same process, with mutual TLS: the
  hub and the node each check the other's certificate. The older
  server-authentication-only mode has been removed, so there is no
  separate figure for it.

### 4.2 Latency

| Transport | ReadProperty median (microseconds) | WriteProperty median (microseconds) | ReadPropertyMultiple of 10 objects, median (microseconds) |
| --- | --- | --- | --- |
| B/IP | 28.7 | 30.9 | 31.1 |
| B/IPv6 | 24.6 | 29.5 | 32.7 |
| BACnet/SC with mutual TLS | 48.2 | 49.1 | 54.9 |

ReadPropertyMultiple of 10 objects costs only 2 to 8 microseconds more
than one ReadProperty: the round trip, not the property reads, is the cost.
In 0.13.0 the three ReadProperty figures were 35.5, 31.1 and 54.0
microseconds.

### 4.3 Sequential throughput

The rate is the batch size divided by the batch's median time.

| Transport | ReadProperty, 1,000 in a row (requests per second) | WriteProperty, 1,000 in a row (requests per second) | Median time for 1,000 ReadProperty requests (milliseconds) |
| --- | --- | --- | --- |
| B/IP | 38,600 | 31,600 | 25.9 |
| B/IPv6 | 40,500 | 35,700 | 24.7 |
| BACnet/SC with mutual TLS | 20,800 | 20,400 | 48.1 |

Batches of 10 and 100 ran at the same rates within 5%.

### 4.4 MS/TP

MS/TP runs over RS-485 serial lines at low baud rates, where the wire, not
the processor, limits throughput. The `stress-test mstp` scenario
measures how close the stack gets to that limit.

**Method.** A client station (MAC address 0) and a server station (MAC
address 1), the only two masters on the line, run the real MS/TP transport
over a simulated RS-485 line (`SimWire` in `benchmarks/src/stress/mstp.rs`).
The line hands each frame's bytes to the other station no sooner than a
serial port's UART (its transmitter hardware) sending them at the baud
rate would, in chunks of about 4
milliseconds, and counts every byte. The client sends one ReadProperty
after another for 10 seconds (20 for the largest reply) at each baud rate.
Three reply sizes:

- **Small:** an Analog Input's Present_Value. Request and reply frames
  together are 52 bytes.
- **Standard:** the Device's Object_List of 92 objects. Request and reply
  frames together are 507 bytes, near the most a standard frame carries.
- **Extended:** the Device's Object_List of 289 objects, over extended
  frames. Request and reply frames together are 1,496 bytes: the reply's
  APDU is about 1,460 bytes, near the 1,476-byte limit.

**The wire limit** is the rate the line could carry the same frames at if
nothing else took time: per request, the request and reply data frames,
one Token frame each way (8 bytes each), and the turnaround of 40 bit times
before each of the four frames, all at 10 bits per byte (start bit, 8 data
bits, stop bit). Every request in every run took exactly those four frames,
so the stack sent no extra frames; the gap between the measured rate and
the limit is time the stations spent between frames.

| Baud rate | Reply | Requests per second | Wire limit (requests per second) | Share of the wire limit | Median latency (milliseconds) | 99th percentile latency (milliseconds) |
| --- | --- | --- | --- | --- | --- | --- |
| 9,600 | Small | 10.7 | 11.4 | 93% | 93.6 | 96.6 |
| 38,400 | Small | 35.8 | 45.7 | 78% | 27.7 | 29.9 |
| 76,800 | Small | 61.6 | 91.4 | 67% | 16.0 | 18.3 |
| 115,200 | Small | 71.8 | 137.1 | 52% | 14.0 | 15.2 |
| 9,600 | Standard | 1.8 | 1.8 | 99% | 568.3 | 570.4 |
| 38,400 | Standard | 6.8 | 7.1 | 96% | 146.3 | 148.1 |
| 76,800 | Standard | 13.1 | 14.2 | 92% | 76.2 | 78.1 |
| 115,200 | Standard | 19.1 | 21.4 | 90% | 52.4 | 54.4 |
| 9,600 | Extended | 0.6 | 0.6 | 100% | 1,598.5 | 1,599.5 |
| 38,400 | Extended | 2.5 | 2.5 | 99% | 404.2 | 405.2 |
| 76,800 | Extended | 4.9 | 5.0 | 97% | 205.2 | 206.8 |
| 115,200 | Extended | 7.2 | 7.5 | 95% | 139.4 | 141.7 |

What it shows:

- Each request spends a roughly fixed 5 to 9 milliseconds beyond its wire
  time, about 1.5 to 2 milliseconds per frame. That is mostly the host's
  timer resolution: Tokio's timers wake on whole milliseconds, and the
  stations wait on a timer before every frame they send. For large replies
  the overhead is small next to the wire time, so the stack reaches 90% to
  100% of the limit. For small replies at high baud rates the wire time
  shrinks to 7 milliseconds and the overhead is half the total.
- One client gets no more from the line by sending concurrently: with one
  information frame per token (the default `max_info_frames` of 1), the
  client sends one request per token rotation
  ([section 5](#5-routing) shows the same through the router).
- The simulated line has no noise, no adapter latency and no other
  stations. A USB serial adapter adds several milliseconds of receive
  latency per frame (16 milliseconds by default on FTDI parts), so real
  hardware will sit further below the limit than this.

### 4.5 Comparison

| Transport | ReadProperty median latency (microseconds) | Sequential ReadProperty requests per second | Most requests per second measured with concurrent clients |
| --- | --- | --- | --- |
| B/IP | 28.7 | 38,600 | 82,200 (10 clients) |
| B/IPv6 | 24.6 | 40,500 | 101,400 (10 clients) |
| BACnet/SC with mutual TLS | 48.2 | 20,800 | 92,900 (50 clients) |
| MS/TP at 115,200 baud, small reply | 14,000 | 71.8 | 71.8 (one line, see above) |
| MS/TP at 38,400 baud, small reply | 27,700 | 35.8 | 35.8 |

BACnet/SC costs about 70% more per request than B/IP when one request is
in flight: the TLS record layer and the hub's extra hop. With many clients
the hub keeps up, and BACnet/SC passed B/IP from 25 clients on
([section 6.1](#61-concurrent-clients)). An MS/TP request takes several
hundred times as long as one over IP because the serial line is that much
slower; the stack's own share of an MS/TP request is a few milliseconds.

### 4.6 BACnet/SC hub relay with 100 and 500 clients

Suite `sc_hub_relay`. One hub and 100 or 500 clients in the same process,
each client a bare WebSocket over mutual TLS that has registered with the
hub. The figures hold the hub's relay, the TLS work at both ends and the
loopback sockets; there is no BACnet stack above the clients. Three shapes,
each with a 50-octet and a 1,400-octet NPDU:

- **Unicast:** one client sends 100 messages to one other client. The time
  is for all 100.
- **Unicast ring:** every client sends one message to its neighbour at the
  same time, so the hub relays on every connection at once. The time is for
  one round: 100 or 500 messages.
- **Broadcast:** one client sends one broadcast, and the time runs until
  every other client has it: 99 or 499 deliveries.

The table compares the hub before and after #2919, which made a unicast
relay one lookup by destination address instead of a scan of every client,
and made the hub build each relayed frame once and hand the same buffer to
every recipient's socket instead of copying it for each. The WebSocket
driver still copies each message into its write buffer once per send; what
went is the stack's own copy per recipient and per send, and the payload
copy when a message is decoded. The two
builds ran alternately, six times each, on a machine that other builds were
using, so single runs varied by a factor of 2 to 3. Each figure is the
lowest of the six Criterion medians, the run least disturbed; treat
differences under 5% as within the noise.

| Shape | Clients | NPDU (octets) | Before (microseconds) | After (microseconds) | Change |
| --- | --- | --- | --- | --- | --- |
| Unicast, 100 messages | 100 | 50 | 241 | 227 | 6% less |
| Unicast, 100 messages | 100 | 1,400 | 332 | 323 | 3% less |
| Unicast, 100 messages | 500 | 50 | 269 | 227 | 15% less |
| Unicast, 100 messages | 500 | 1,400 | 361 | 317 | 12% less |
| Unicast ring, one round | 100 | 50 | 549 | 525 | 4% less |
| Unicast ring, one round | 100 | 1,400 | 607 | 582 | 4% less |
| Unicast ring, one round | 500 | 50 | 2,782 | 2,752 | 1% less |
| Unicast ring, one round | 500 | 1,400 | 3,330 | 3,142 | 6% less |
| Broadcast, one message | 100 | 50 | 336 | 325 | 3% less |
| Broadcast, one message | 100 | 1,400 | 368 | 357 | 3% less |
| Broadcast, one message | 500 | 50 | 1,419 | 1,420 | the same |
| Broadcast, one message | 500 | 1,400 | 1,625 | 1,620 | the same |

What it shows:

- These runs suggest a unicast no longer costs more on a larger hub.
  Before, the best run of 100 messages took 241 microseconds with 100
  clients and 269 with 500; after, 227 with either, about 2.3 microseconds
  a message including the TLS work at both ends. That is indicative, not
  settled: it rests on the lowest of six medians from runs that varied by
  a factor of 2 to 3, and wants repeating on an idle machine.
- A broadcast to 499 clients costs what it did, about 3 microseconds per
  recipient. Nobody has profiled where that goes; each recipient still
  needs a TLS record and a socket write of its own, which the change does
  not touch, and the 499 copies of at most 1,400 octets it removed did not
  show.
- The ring says little about the hub alone. All of its clients are driven
  from one thread, the one Criterion calls, so the clients' own TLS work
  probably sets its time and would hide contention inside the hub. A
  measurement of the registry's locking needs the clients on tasks of
  their own.

## 5. Routing

The `router` scenario of `stress-test` now routes real traffic through
`BACnetRouter` (`--path bip` and `--path mstp`); `--path direct` keeps the
same-network baseline. Every routed request names network 2 and the
server's MAC address in its NPDU, so it takes the router's forwarding path
both ways: the router adds the source network and address on the way in
and strips the destination on the final hop.

**B/IP to B/IP.** Clients on B/IP network 1, the server on B/IP network 2,
the router between them, all on loopback. Each client sends ReadProperty
requests one after another for 10 seconds at each step.

| Concurrent clients | Direct: requests per second | Direct: median latency (microseconds) | Direct: 99th percentile latency (microseconds) | Routed: requests per second | Routed: median latency (microseconds) | Routed: 99th percentile latency (microseconds) | Routed rate as a share of direct |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 42,831 | 22 | 34 | 22,053 | 43 | 61 | 51% |
| 5 | 82,480 | 58 | 107 | 47,318 | 103 | 158 | 57% |
| 10 | 84,271 | 115 | 222 | 53,307 | 184 | 293 | 63% |
| 25 | 71,557 | 349 | 582 | 57,296 | 426 | 719 | 80% |
| 50 | 65,381 | 778 | 1,270 | 57,212 | 836 | 1,484 | 88% |

The router hop adds about 21 microseconds to an idle request: one more UDP
datagram each way through the loopback interface (four per request instead
of two), and the router's receive, table lookup, rewrite and send. Under load the router is a
separate set of tasks working in parallel with the server, so the gap
narrows to 12% at 50 clients. No request failed on either path. The direct
path gained more from #1713 than the routed one, so one idle client's
routed rate is now about half of its direct rate (63% in 0.13.0).

**B/IP to MS/TP.** Clients on B/IP network 1, the server on an MS/TP
network at 115,200 baud behind the router (the router's MS/TP port is
station 0, the server station 1, over the simulated line of
[section 4.4](#44-mstp)).

| Concurrent clients | Requests per second | Median latency (milliseconds) | 99th percentile latency (milliseconds) |
| --- | --- | --- | --- |
| 1 | 67 | 15.4 | 17.6 |
| 5 | 67 | 75.0 | 80.1 |

One client through the router got 67 requests per second against 71.8 for
an MS/TP client on the line itself, so the B/IP side and the router add
about 1.4 milliseconds to a request that the serial line already holds for
14. More clients only queue: the line carries one request per token
rotation, and each client's latency grows with the queue.

## 6. Scale and stress

The `stress-test` binary runs these. All are on B/IP over loopback, in one
process, with clients doing requests one after another as fast as answers
come back; `stress-test clients` can also run over B/IPv6 or BACnet/SC.
Resident memory is the whole process's, read from the operating system, so
it includes the clients.

Each scenario prints one line per step, then a table of every step and a
summary of all of them: the requests that succeeded and failed in all, the
rate over all the steps' measured time, and the fastest step. Its JSON
output holds the same, with each step's counts and measured time in the
degradation curve. Before
[#1714](https://github.com/jscott3201/rusty-bacnet/issues/1714) the
summary came from the last step alone, and its count of successful
requests was that step's rate times 10 seconds, whatever the duration; the
per-step figures below were not affected.

### 6.1 Concurrent clients

`stress-test clients`: N clients reading one Analog Input's Present_Value
from a server with 100 Analog Inputs, 10 seconds per step. Every client
connects before a step's clock starts and keeps its own latency record.
`--transport bip6` runs the same over B/IPv6 on the IPv6 loopback address,
and `--transport sc` over BACnet/SC with mutual TLS, every client and the
server connected to a hub in the same process.

| Concurrent clients | B/IP: requests per second | B/IP: median latency (microseconds) | B/IP: 99th percentile latency (microseconds) | B/IPv6: requests per second | B/IPv6: median latency (microseconds) | BACnet/SC: requests per second | BACnet/SC: median latency (microseconds) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 43,594 | 21 | 34 | 39,120 | 25 | 22,344 | 43 |
| 5 | 81,012 | 59 | 109 | 93,581 | 51 | 64,610 | 75 |
| 10 | 82,229 | 117 | 227 | 101,385 | 96 | 77,422 | 126 |
| 25 | 70,966 | 352 | 589 | 91,842 | 270 | 88,105 | 281 |
| 50 | 65,182 | 779 | 1,297 | 79,413 | 637 | 92,910 | 535 |
| 100 | 52,598 | 1,077 | 2,012 | 65,660 | 899 | 68,653 | 797 |

Throughput peaks at 5 to 10 clients on B/IP and B/IPv6 and falls by 20% to
35% from there to 100; beyond the peak, more clients only lengthen the
queue, and latency grows in proportion. BACnet/SC peaks later, at 50
clients. No request failed up to 50 clients. At 100 clients the historical
harness counted 3,355 failed reads of 638,181 on B/IP (0.5%), 2,153 on B/IPv6
(0.3%) and 289 on BACnet/SC (0.03%). It did not classify those failures, so
these counts do not establish timeout counts. Each step included roughly two
seconds of completion tail. The old 0.13.0 report counted 380 failures of
672,778 B/IP requests (0.06%) using different setup timing and histogram
ownership. Issue-reported pre-#1713 ranges are additional historical context,
not a matched repeat dataset. The normalized B/IP comparison and typed errors
in [section 10.1](#101-repeated-comparison-for-1979) replace the earlier causal
claim; B/IPv6 and BACnet/SC failure categories were not remeasured. Peak resident
memory in this historical B/IP run was 49 megabytes.

Those failures are the server's admission policy at work, not a fault. By
default the server handles at most 60 ordinary confirmed requests at once
and refuses the rest at once with an Abort, so with one request outstanding
per client, refusals start at about 60 clients, a little below it at times
because a request keeps its slot until its reply has been sent. Above the
limit, how many are refused depends on scheduling and varies widely between
runs; with the limit raised to leave room for 100 clients, almost none
were. A few refusals at start-up find all 8 Abort workers busy and are
dropped silently, which costs each such client one 5-second request timeout
before its retry succeeds.
[Section 10.5](#105-the-1979-shifts-explained-by-counts) sums this up,
[perf-s2](benchmarks/results/perf-s2/README.md) has the counts of Aborts
per 100,000 requests from 50 to 100 clients, and
[request admission](docs/request-admission.md#under-load) says how to size
the limit.

### 6.2 Object database size

`stress-test objects`: one client, 5 seconds of ReadProperty of random
Analog Inputs, then ReadPropertyMultiple requests of 10 random objects (one
per 10 objects in the database, at most 100), at each database size.

| Objects | ReadProperty requests per second | ReadProperty median latency (microseconds) | ReadProperty 99th percentile latency (microseconds) | ReadPropertyMultiple of 10, median latency (microseconds) | Resident memory after the step (megabytes) |
| --- | --- | --- | --- | --- | --- |
| 100 | 38,042 | 24 | 39 | 36 | 14.2 |
| 500 | 38,459 | 24 | 38 | 33 | 15.7 |
| 1,000 | 38,527 | 24 | 38 | 31 | 16.3 |
| 2,500 | 38,043 | 24 | 39 | 30 | 18.0 |
| 5,000 | 38,351 | 24 | 38 | 31 | 22.0 |
| 10,000 | 38,152 | 24 | 38 | 30 | 26.9 |

Lookups are indexed, so latency does not change with the database size.
From 100 to 10,000 objects resident memory grew by 12.6 megabytes, about
1.3 kilobytes per Analog Input including the allocator's overhead. 10,000
objects is the server's default object limit.

### 6.3 COV subscriptions

`stress-test cov`: each step's N subscriptions to Analog Outputs come from
as many subscriber clients as the per-subscriber limit of 64 needs, each
taking Analog Outputs 1 to 64 (or fewer), so 1,024 subscriptions come from
16 subscribers. A writer client then writes their Present_Values in turn at
10 writes per second for 10 seconds, and each write notifies every
subscriber of that object. `--confirmed` asks for confirmed notifications,
which each subscriber acknowledges.

| Subscriptions | Subscribers | Accepted | Writes | Unconfirmed notifications received / expected | Confirmed notifications received / expected |
| --- | --- | --- | --- | --- | --- |
| 1 | 1 | 1 | 97 to 98 | 98 / 98 | 99 / 99 |
| 10 | 1 | 10 | 98 | 108 / 108 | 108 / 108 |
| 64 | 1 | 64 | 98 | 162 / 162 | 162 / 162 |
| 256 | 4 | 256 | 97 to 98 | 644 / 644 | 648 / 648 |
| 1,024 | 16 | 1,024 | 98 | 2,592 / 2,592 | 2,592 / 2,592 |

Expected notifications are one initial notification per accepted
subscription plus one per write for every subscriber of the written
object. Every subscription was accepted and every expected notification
arrived, confirmed or not, up to the server's total of 1,024. The server
admits at most 64 subscriptions from one subscriber
(`CovPolicy::max_subscriptions_per_peer`); a single subscriber asking for
more is refused the rest with `RESOURCES` / `NO_SPACE_TO_ADD_LIST_ELEMENT`.

### 6.4 Segmentation

`stress-test segmentation`: ReadPropertyMultiple of N Present_Values, 50
requests at each size. The server and its Device support segmentation in
both directions (the 0.13.0 edition fixed the scenario, which before never
enabled it, so a reply too large for one APDU was refused).

| Objects per request | Reply size and segments | Median latency (microseconds) | 99th percentile latency (microseconds) | Failed requests |
| --- | --- | --- | --- | --- |
| 10 | about 160 bytes, one APDU | 84 | 1,479 | 0 |
| 50 | about 800 bytes, one APDU | 99 | 1,175 | 0 |
| 100 | about 1.6 kilobytes, 2 segments | 183 | 486 | 0 |
| 250 | about 4 kilobytes, 3 segments | 342 | 1,496 | 0 |

Latency grows with the reply's size and its segments: 250 objects in 3
segments take about three and a half times as long as 50 in one APDU. With only 50
requests per size, the 99th percentile is the slowest one or two requests
(typically the first), not a steady-state figure.

A ReadPropertyMultiple of 500 objects was refused with an Abort (out of
resources): by default a server answers at most 256 results or 16,384
bytes in one ReadPropertyMultiple (`ReadPropertyMultipleBudget`).

### 6.5 Mixed workload

`stress-test mixed`: 10 clients for 30 seconds, each request picked at
random: 60% ReadProperty, 15% WriteProperty, 10% ReadPropertyMultiple of 5
objects, 5% a COV subscribe and unsubscribe, 5% Who-Is, and 5%
ReadProperty of the Device. The server holds 550 objects.

| Clients | Operations per second | Median latency (microseconds) | 99th percentile latency (microseconds) | Failed operations | Peak resident memory (megabytes) |
| --- | --- | --- | --- | --- | --- |
| 10 | 85,424 | 117 | 226 | 0 | 19.9 |

### 6.6 BBMD foreign devices

This section was not re-run for this edition: its capacity scenario needs
Linux (see below). The table below is from the scenario's earlier form: a BBMD, which relays
broadcasts for B/IP devices, with N foreign devices registered in its
Foreign Device Table (FDT), all on loopback. The foreign devices took
turns sending a broadcast Who-Is through the BBMD for 10 seconds, with a
100-microsecond pause between sends, and the next device waited up to 10
milliseconds for the forwarded copy.

| Foreign devices requested | Registered in the FDT | Broadcasts sent per second | Median send time (microseconds) | Packets forwarded | Packets held back by the fan-out limit | Failed sends |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 1 | 741 | 13 | 0 | 0 | 0 |
| 5 | 5 | 533 | 14 | 5,120 | 16,208 | 0 |
| 10 | 10 | 532 | 36 | 5,120 | 42,805 | 0 |
| 25 | 16 | 174 | 38 | 5,120 | 13,376 | 270 |

The scenario's own pacing sets its send rate, so the rate is not a
capacity figure. What it shows is that the BBMD forwards broadcasts to
every registered foreign device and that its fan-out limits engage: the
scenario configures at most 512 forwarded packets per second from one
origin, so the BBMD holds the rest back rather than flooding the network.

Only 16 of 25 foreign devices registered: the BBMD admits at most 16
management requests per source address per second, a fixed guard against
floods, and all 25 devices share the address 127.0.0.1 and register within
the same second. On a real network each foreign device has its own
address.

`stress-test bbmd` now measures capacity. Every foreign device sends
broadcasts through the BBMD as fast as its socket takes them, with no
pause and no waiting, for the step's duration, and the BBMD's fan-out
limits are set far above what loopback carries. The step's rate is the
packets the BBMD forwarded per second; it also reports the broadcasts
offered, the copies delivered to the foreign devices, and the forwarding
jobs dropped when the BBMD's queue was full, which is where its capacity
runs out. On Linux each foreign device binds its own loopback address
(127.1.0.1, 127.1.0.2 and so on), so the registration guard no longer caps
the count; on macOS they still share 127.0.0.1. Run it in the Docker
orchestrator container ([section 7.3](#73-reproducing-the-docker-run)) for
the published figure, and replace this table at the next refresh. A short
trial run on macOS (2 seconds a step, on a loaded machine) forwarded about
30,000 packets per second with 5 foreign devices; in the Linux container
all 100 of 100 foreign devices registered. The 1-device step always
forwards nothing: a BBMD doesn't send a broadcast back to the foreign
device it came from, and there is no other.

### 6.7 Device scan

`stress-test device-scan` (named `whois` before
[#1714](https://github.com/jscott3201/rusty-bacnet/issues/1714)): N
servers on loopback, each its own device; one client reads every Device's
Object_Name in turn, as a supervisory tool does once it knows the devices.
It does not broadcast a Who-Is: on loopback each server has its own UDP
port, so a broadcast would reach only one of them. The Docker
orchestrator's discovery scenario
([section 7.1](#71-cross-network-orchestrator)) measures Who-Is discovery.

| Devices | Devices read | Time to read all (milliseconds) | Median read time (microseconds) | 99th percentile read time (microseconds) |
| --- | --- | --- | --- | --- |
| 5 | 5 | 0.6 | 90 | 281 |
| 10 | 10 | 1.9 | 66 | 1,250 |
| 25 | 25 | 3.1 | 90 | 1,132 |
| 50 | 50 | 5.7 | 92 | 1,211 |

Every device answered. The first request to each new server is slower than
the steady-state requests of [section 6.1](#61-concurrent-clients), and the
99th percentile is the slowest one or two of them. The scenario's rate,
devices read per second, now divides by the scan's measured time at full
resolution; it used to divide by whole milliseconds, which meant nothing
for a scan of under a millisecond. It has no duration option: each step
is one pass over the devices.

### 6.8 Durable logs

What a Trend Log, Event Log, Trend Log Multiple and Audit Log cost to keep
on storage as they save themselves today, measured before
[#2921](https://github.com/jscott3201/rusty-bacnet/issues/2921) changes
how they save. These figures are the baseline that work is judged by.
They were taken on 2026-12-11 on the machine of
[section 2](#2-test-environment), then on macOS 27.3 (build 26C60), at
`dev` commit `85139fa7` with this suite added, with the machine
otherwise idle when they started. The suite measures each benchmark for
3 seconds in 20 samples (10 for logs of 10,000 records or more), not the
100 samples of the other suites. Between this run and one just before
it, with the same code for all but the two columns of time under the
guard, the rows on files moved by up to 37 percent, with the drive's
synchronization time, and the others by up to a fifth.

How a log saves itself today:

- A Trend Log, Event Log or Trend Log Multiple with storage saves its whole
  buffer at once: by default after every 100 new records, or on the
  server's once-a-second pass when 60 seconds have gone by since the last
  save and some record is not yet saved. Starting a save copies every
  record in the buffer while the server holds its database write guard,
  so no request that reads or writes the object database can run
  meanwhile. A writer thread then encodes the copy and writes it to one
  of two slots.
- An Audit Log saves its whole state for every record or batch it takes.
  An application's record waits for the save to finish. A batch of
  audit notifications that the server takes is checked and copied under
  the write guard, saved with the guard released, and put in place under
  the guard again.
- Each log's writer thread ends after 30 seconds without a save, and the
  next save starts a new one from the append or pass that queues it,
  under the guard. A log that saves less often than that pays for the
  start each time; the suite and the scenario below keep their writers
  busy, so their figures leave it out.
- On files, a save writes the whole slot and calls Rust's
  `File::sync_all`. On Linux that is `fsync`; on macOS it is `fcntl` with
  `F_FULLFSYNC`, which also asks the drive to empty its write cache. The
  times below are from the laptop's internal solid-state drive. An
  embedded controller's eMMC or SD card writes much more slowly and wears
  with every byte written, so the bytes written per record matter more
  there than the times shown here.

**Bytes written.** Suite `log_persistence` and the test
`benchmarks/tests/log_persistence_octets.rs` count what each log hands
its storage, at the storage boundary: today, the encoded image of each
save, which the file backend writes as it is. The suite's runs on files
are for time only and count no bytes; the stress scenario below counts
them by encoding each image once more after its save. Each log is full,
so every new record pushes the oldest one out.

The test sums the bytes over a window of new records long enough to
cover at least two checkpoint cycles of #2921's journal design, where a
checkpoint is due when the journal reaches the larger of 64 KiB (65,536
bytes) and the image. A record takes at least its share of the image in
the journal, so the window is twice the larger of the image and 64 KiB,
divided by that share: about twice the log's size in records once its
image passes 64 KiB. With today's code, which writes the whole image at
every save, the window only means more saves; once the journal lands, it
keeps the figure honest, where a shorter window would see only journal
appends. The test asserts each figure in the table as a ceiling, today's
figure plus 1 to 2 percent. The 100,000-record rows come from the suite
and are not asserted. The 10,000-record Audit Log and slowly sampled
Trend Log rows would write 18 and 5 gigabytes over their windows, so
they run only on request ([section 11](#11-how-to-reproduce)).

| Log and record | Records in the log | Bytes per save | Bytes written per new record |
| --- | --- | --- | --- |
| Trend Log, a REAL value with its status flags | 1,000 | 26,091 | 260 |
| Trend Log | 10,000 | 260,091 | 2,600 |
| Trend Log | 100,000 | 2,600,091 | 26,000 |
| Trend Log sampled less often than once a minute (saved after every record) | 1,000 | 26,091 | 26,091 |
| Trend Log sampled less often than once a minute | 10,000 | 260,091 | 260,091 |
| Event Log, an out-of-range alarm with a 19-character message | 1,000 | 104,078 | 1,040 |
| Event Log | 10,000 | 1,040,078 | 10,400 |
| Event Log | 100,000 | 10,400,078 | 104,000 |
| Trend Log Multiple, four REAL values | 1,000 | 40,091 | 400 |
| Trend Log Multiple | 10,000 | 400,091 | 4,000 |
| Audit Log, a property write | 100 | 9,151 | 9,151 |
| Audit Log | 1,000 | 91,051 | 91,051 |
| Audit Log (its largest size) | 10,000 | 910,051 | 910,051 |

A Trend Log record takes 26 bytes of an image, an Event Log alarm 104, a
Trend Log Multiple record of four values 40 and an Audit Log record 91;
each image adds a fixed 51 to 91 bytes of header and checksum. A Trend
Log Multiple has no 100,000-record row: a log saved to storage holds at
most 15,848 of its records, so that a slot can hold a full buffer of the
largest records.

**Time under the write guard.** Criterion's median time for the work done
while the server holds the database write guard. For the three logs that
is the copy made when a save starts: on the 100th record since the last
save, or on the once-a-second pass that finds the 60 seconds run out (the
Trend Log rows only). The pass's figure belongs to today's design alone:
with the journal, the pass hands over the new records and the copy goes;
it is kept as the figure before. The Audit Log rows time a batch of one
notification under the guard, leaving out the save in between.

| Log | Records in the log | Append that starts a save (microseconds) | Once-a-second pass that starts a save, today's design only (microseconds) |
| --- | --- | --- | --- |
| Trend Log | 1,000 | 3.0 | 2.4 |
| Trend Log | 10,000 | 21.5 | 22.8 |
| Trend Log | 100,000 | 206 | 234 |
| Event Log | 1,000 | 14.5 | |
| Event Log | 10,000 | 120 | |
| Event Log | 100,000 | 1,202 | |
| Trend Log Multiple | 1,000 | 11.2 | |
| Trend Log Multiple | 10,000 | 116 | |
| Audit Log, a batch of one notification | 100 | 27.4 | |
| Audit Log, a batch of one notification | 1,000 | 263 | |
| Audit Log, a batch of one notification | 10,000 | 2,488 | |

The copy grows with the log: 2 to 3 nanoseconds per Trend Log record and
12 to 15 per Event Log record, whose message text is copied too. An Audit
Log batch also searches the log for a record to merge with and checks the
new state, about 0.25 microseconds per record in the log. At 10,000
records a single audit notification holds the guard for about 2.5
milliseconds.

After a save lands, the writer thread still drops its copy of the log:
for an Event Log or a Trend Log Multiple, one block per record. The suite
waits 100 nanoseconds per record, spinning, before the next records, so
that drop does not run beside the timed copy. The first run had no such
wait and a busier machine; in it the Trend Log Multiple's copy took about
twice as long (28.5 and 234 microseconds), while the 100,000-record Event
Log's hardly moved (1,243).

**Time per record, the save included.** Criterion's median time for 100
new records and the save they start, until the save has finished,
divided by 100. In memory, this is mostly the copy and the encoding; on
files, it adds the write and the synchronization. For an Audit Log, one
record and its save.

| Log | Records in the log | Storage in memory (microseconds per record) | Storage on files (microseconds per record) |
| --- | --- | --- | --- |
| Trend Log | 1,000 | 0.94 | 42 |
| Trend Log | 10,000 | 7.5 | 37 |
| Trend Log | 100,000 | 73 | 116 |
| Event Log | 1,000 | 11.6 | |
| Event Log | 10,000 | 90 | |
| Event Log | 100,000 | 1,057 | |
| Trend Log Multiple | 1,000 | 1.6 | |
| Trend Log Multiple | 10,000 | 14.8 | |
| Audit Log, an application's record | 100 | 94 | 3,293 |
| Audit Log, an application's record | 1,000 | 858 | 3,999 |
| Audit Log, an application's record | 10,000 | 8,831 | 12,530 |

The longest single save on files took 21.6 milliseconds for a
100,000-record Trend Log and 20.5 milliseconds for a 10,000-record Audit
Log; with storage in memory, encoding a 100,000-record Event Log took 100
milliseconds. Against the same save in memory, writing and synchronizing
the image added 3 to 4.5 milliseconds to each save, growing little with
its size, so on files a small log's cost is almost all the
synchronization.

**Memory allocated under the write guard.** The test counts the
allocations made on the thread that holds the log, in a test build. The
record that starts a Trend Log save makes 4 allocation calls, one of them
the copy: a single block of 56 bytes per record. An Event Log alarm and a
Trend Log Multiple record each own a separate block, so their copy makes
one more allocation per record: about 172 and 200 bytes per record. An
application's Audit Log record copies the log with two allocations per
record, its two encoded values, about 290 bytes per record. Its save runs
on the log's writer thread while the caller waits, so the encoding is not
in this count. The test's ceilings are each record type's size plus the
blocks it owns, with 16 bytes of slack per record.

**Under load.** `stress-test logs` puts file-backed logs in a B/IP
server's database and appends records to them at a set rate, each under
the write guard as the server's own trend sampling does, while clients
read an Analog Input's Present_Value over loopback, one request after
another. Each step is a log size; the logs are filled before the step's
clock starts. The scenario times each hold of the guard in nanoseconds
and keeps apart the holds that start a save: a Trend Log's 100th record
since its last save, or an Audit Log record's two holds together
(staging its batch and taking the saved state). These runs had two
readers and ran 10 seconds a step.

Ten Trend Logs taking 1,000 records a second in all, 100 each, saved after
every 100 records. Each step has 100 holds that start a save, so their
99th percentile is the second slowest.

| Records in each log | Records appended per second | Every hold, 99th percentile (microseconds) | Holds starting a save, median (microseconds) | Holds starting a save, 99th percentile (microseconds) | Holds starting a save, longest (microseconds) | Reads per second | Read 99th percentile (microseconds) | Read 99.9th percentile (microseconds) | Bytes written per record | Longest save (milliseconds) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1,000 | 1,000 | 5.0 | 6.1 | 27.0 | 29.8 | 68,810 | 48 | 73 | 245 | 25.9 |
| 10,000 | 1,000 | 18.5 | 25.0 | 80.5 | 80.5 | 71,092 | 45 | 66 | 2,392 | 22.6 |
| 100,000 | 1,000 | 15.8 | 210 | 821 | 837 | 67,822 | 54 | 91 | 23,398 | 34.6 |

One Audit Log taking records as fast as it can, each a batch of one
notification saved before the next. This run left the byte count out
(`--no-octets`), since counting costs each save a second encode and the
save sets this log's pace; the bytes column is from a run with the count,
which took 334, 209 and 59 records a second.

| Records in the log | Records appended per second | Every hold, 99th percentile (microseconds) | A record's holds, median (microseconds) | A record's holds, 99th percentile (microseconds) | A record's holds, longest (microseconds) | Reads per second | Read 99th percentile (microseconds) | Read 99.9th percentile (microseconds) | Bytes written per record | Longest save (milliseconds) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | 397 | 31.5 | 27.9 | 36.2 | 369 | 62,941 | 54 | 76 | 9,151 | 8.6 |
| 1,000 | 282 | 232 | 234 | 250 | 278 | 59,776 | 75 | 264 | 91,051 | 8.4 |
| 10,000 | 85 | 2,458 | 2,351 | 2,671 | 4,461 | 41,154 | 120 | 2,363 | 910,051 | 16.1 |

What the runs show:

- One Trend Log record in 100 starts a save, so those holds are about the
  slowest 1 percent of all holds, and the 99th percentile of every hold
  does not show them. Kept apart, their median under this load matched
  Criterion's quiet copy (210 microseconds against 206 for a
  100,000-record log, 25 against 21.5 at 10,000). For a 100,000-record
  log their 99th percentile and their longest, 821 and 837 microseconds,
  were about four times that median. An earlier run, on a busier machine
  and without this split, had a longest hold of 3.9 milliseconds.
- The longest hold of all in the 1,000-record step, 2.1 milliseconds, did
  not start a save; the step's slowest read took 2.6 milliseconds. The
  scenario does not say what held the guard that long.
- An Audit Log record's own save sets its pace: at 10,000 records it took
  85 records a second and wrote about 77 megabytes a second to do it.
  Each record holds the guard for about 2.4 milliseconds in all, and a
  reader that arrives meanwhile waits: the readers' 99.9th percentile
  rose to 2.4 milliseconds, and they completed a third fewer reads than
  beside a 100-record log.
- The Trend Logs' bytes written per record are a little under the counted
  figures above because the saves still running when a step's time ends
  are not counted, while their records are.
- The slowest single read is noisy, from 0.2 to 8 milliseconds across
  these runs, so the tables give the 99.9th percentile instead.

A third run took ten Trend Logs at one record a second each with a
one-second time trigger, so that each log is saved every few seconds
rather than every 100 records. Each log was saved every 2.5 to 3.3
seconds (30 saves of the 10,000-record logs in 10 seconds, 40 of the
100,000-record ones), with 2.5 to 3.4 new records in each save on
average: 77,254 bytes written per record for 10,000-record logs and
1,029,739 for 100,000-record logs. These saves start on the server's own
once-a-second pass, whose hold of the guard the scenario does not time
(the suite's pass column above does). The readers' 99.9th percentile
stayed at or under 80 microseconds; their slowest single read took 1
millisecond in the 10,000-record step and 8 in the 100,000-record step,
and since the pass is not timed the scenario cannot tell whether it
delayed them.

The scenario's JSON output has these figures for each step, and also the
median and 99.9th percentile of every hold, the number of saves and their
mean time.

## 7. Docker cross-network results

This section is the 0.13.0 run of 2026-10-13, not re-run for this
edition; its macOS columns are that run's.

`examples/docker` runs the stack as separate Linux containers on Docker
bridge networks, so packets cross real (virtual) network interfaces instead
of loopback. Docker Desktop runs the containers in a Linux virtual machine
with 4 processors on the same laptop. The images are Alpine Linux with
statically linked release binaries. The BACnet/SC pair needs credentials:
this run used the development-only recipe in `examples/docker/README.md`,
with the files kept outside the checkout and deleted afterwards.

The topology: B/IP network 1 (172.20.0.0/24) with `server-a` (1,000
objects) and `bbmd-a`; B/IP network 2 (172.20.1.0/24) with `server-b`
(1,000 objects) and `bbmd-b`; the `router` service (`BACnetRouter`) joining
networks 1 and 2; a BACnet/SC hub and device; a foreign-device network
(172.20.4.0/24), which the `ip-router` service joins to network 1 as a
site's IP router would; and a discovery network (172.20.5.0/24) holding
the `fleet` service, 20 copies of one device by default, each with its own
address and Device instance. The orchestrator container sits on networks
1 and 2, the BACnet/SC network and the discovery network, and drives the
tests; the `foreign-bench` container sits on the foreign network alone and
runs the foreign-device scenario. It is in the compose file's `foreign`
profile, so a plain `docker compose up` does not run it alongside the
orchestrator. Docker does not route IP between its
bridge networks, so the hosts on the foreign device's path add routes
through `ip-router` when they start, which needs the `NET_ADMIN`
capability.

### 7.1 Cross-network orchestrator

`stress-orchestrator --duration 10`: one client doing ReadProperty requests
one after another for 10 seconds. Its scenarios are `same-subnet`,
`router`, `discovery` and `foreign`; `--only` and `--skip` pick them, and
without `--only` every one but `foreign` runs. The summary covers every
scenario it ran; it used to report the requests as each path's rate times
the duration, and none as failed.

| Path | Requests per second | Median latency (microseconds) | 99th percentile latency (microseconds) | Failed requests |
| --- | --- | --- | --- | --- |
| Same network: orchestrator to `server-a` | 27,944 | 30 | 89 | 0 |
| Routed: orchestrator on network 1, through `router`, to `server-b` on network 2 | 20,916 | 43 | 120 | 0 |

The router hop added 13 microseconds to the median, close to the 18
measured on macOS loopback in [section 5](#5-routing). An earlier run of
the same-network path, before the fix below, gave 34,109 requests per
second at a median of 27 microseconds: the virtual machine's numbers vary
by about 20% between runs.

Two fixes were needed for this run, both in the benchmark harness, not the
stack:

- The orchestrator's "router hop" sent its requests straight to
  `server-b`'s IP address and relied on IP routing between Docker bridge
  networks, which Docker blocks, so every request timed out and no BACnet
  routing was involved. It now sends them to the `router` service with
  the destination network and address in the NPDU.
- The `bacnet-router` binary bound each port's B/IP transport to the
  wildcard address. Both ports use UDP port 47808, so on Linux one socket
  received every port's unicast and the router could not tell the networks
  apart. It now binds each port to its own address
  (`BipTransport::set_share_port_by_address`).

This run had no foreign-device or discovery figure. The foreign-device
scenario then never registered with a BBMD and, like the old router hop,
depended on IP routing between bridge networks, so every request timed
out. Since [#1714](https://github.com/jscott3201/rusty-bacnet/issues/1714)
two scenarios cover them; measure both at the next refresh:

- **`foreign`**, run by the `foreign-bench` service from the foreign
  network: a client registers as a foreign device with `bbmd-a`, finds
  `server-a` with a Who-Is that `bbmd-a` distributes on network 1, then
  reads from `server-a` for the duration. Only the Who-Is goes through
  the BBMD: by default a server sends its I-Am straight back to the
  device that asked (`DiscoveryPolicy::prefer_directed_responses`), so
  the I-Am and the reads are unicast over `ip-router`. It reports the
  time to register and to discover, and the reads' rate and latency.
- **`discovery`**: the orchestrator broadcasts a Who-Is on the discovery
  network and times how long until every device of the fleet has
  answered with an I-Am, round after round for the duration. A round in
  which some device does not answer within 2 seconds counts as failed.
  `--fleet` tells it how many devices to expect (the fleet's replicas).
  Rounds start 250 milliseconds apart, off the clock: by default a server
  ignores a repeat of the same Who-Is from one source within 200
  milliseconds (`DiscoveryPolicy::coalesce_window`).

A short trial of both (2 seconds each, on a heavily loaded machine) found
`server-a` through the BBMD 5 milliseconds after registering, and read
from it with no failures; and all 20 devices of the fleet answered in
every one of 9 discovery rounds.

### 7.2 Stress scenarios inside a container

The same `stress-test` scenarios as [section 6](#6-scale-and-stress), run
inside one orchestrator container, over the container's loopback interface.
This compares the Linux network stack with macOS's on the same hardware.

| Scenario | Linux container: requests per second | Linux container: median latency (microseconds) | macOS host: requests per second | macOS host: median latency (microseconds) |
| --- | --- | --- | --- | --- |
| 1 client | 45,373 | 21 | 30,502 | 32 |
| 5 clients | 117,006 | 40 | 70,884 | 68 |
| 10 clients | 88,937 | 102 | 73,750 | 132 |
| 25 clients | 104,914 | 230 | 69,895 | 353 |
| 50 clients | 110,152 | 416 | 65,016 | 749 |
| Mixed workload, 10 clients (10 seconds in the container, 30 on the host) | 99,202 | 99 | 76,769 | 130 |
| Routed B/IP to B/IP, 1 client | 38,526 | 24 | 19,366 | 49 |
| Routed B/IP to B/IP, 25 clients | 81,119 | 302 | 55,874 | 435 |

| MS/TP small reply, baud rate | Linux container: requests per second | Linux container: share of the wire limit | macOS host: requests per second | macOS host: share of the wire limit |
| --- | --- | --- | --- | --- |
| 9,600 | 10.2 | 89% | 10.4 | 91% |
| 38,400 | 32.4 | 71% | 34.4 | 75% |
| 76,800 | 47.1 | 51% | 53.2 | 58% |
| 115,200 | 63.8 | 47% | 72.7 | 53% |

The Linux container answered 20% to 70% more requests than macOS on the
same machine with 4 of its 10 processors (about 50% in most rows), and the
routed path gained most, up to twice the rate:
the per-datagram cost on macOS is higher than on Linux. A Linux server is
the better guide to production. MS/TP, which is bound by timers rather than
datagrams, ran a little slower in the virtual machine. Peak resident memory
in the container was 9 to 10 megabytes per scenario.

### 7.3 Reproducing the Docker run

Provision the BACnet/SC credentials first, as `examples/docker/README.md`
describes, then, from `examples/docker`:

```bash
export SC_CERT_DIR=/absolute/path/outside/the/checkout
export COMPOSE_PROJECT_NAME=rusty-bench
# --profile foreign includes foreign-bench, which a plain build or up leaves out.
docker compose --profile foreign build
# Everything but the two runners, whose own commands would run alongside yours.
docker compose up -d server-a bbmd-a server-b bbmd-b router sc-hub sc-server \
  ip-router fleet
docker compose run --rm -T --no-deps orchestrator \
  stress-orchestrator --wait-for-ready=20 --duration 10 --fleet 20
docker compose run --rm -T --no-deps foreign-bench \
  stress-orchestrator --wait-for-ready=5 --duration 10 --only foreign
docker compose run --rm -T --no-deps orchestrator \
  stress-test clients --steps 1,5,10,25,50 --duration 10
# BBMD capacity, one loopback address per foreign device.
docker compose run --rm -T --no-deps orchestrator \
  stress-test bbmd --steps 1,5,10,25,50,100 --duration 10
docker compose down -v --rmi local
```

For a larger fleet, start it with `--scale fleet=50` and pass the
orchestrator `--fleet 50`. `stress-test clients --transport bip6` needs an
IPv6 loopback address, which Docker containers lack unless IPv6 is enabled
for them, so run it on the host. Without BACnet/SC credentials, leave `sc-hub`
and `sc-server` out of the list.

## 8. Embedded footprint

The portable crates build for microcontrollers with no operating system.
`firmware/link` links one small image per stack for four targets, with the
size-optimized `firmware` profile, and `scripts/ci/check-firmware-link.sh`
checks each against `firmware/link/size-budget.toml`. These sizes were
measured for this report with that script (raw output:
`firmware-link.txt`); all images were within their budgets.

The images:

- `mstp`: an MS/TP master node (the frame codec and the Clause 9 master
  core) with standard frames.
- `mstp-extended`: the same with extended frames, for NPDUs up to 1,497
  bytes.
- `bip`: the B/IP and B/IPv6 BVLL codecs.
- `node`: a B/IP foreign-device node.
- `bbmd`: a BBMD's broadcast and foreign device tables.
- `router`: a two-port router, a BBMD's B/IP port to an MS/TP port with
  extended frames.
- `apdu`: the application layer encoder and decoders, with a 1-kilobyte
  heap; the only image with an allocator.
- `device`: a whole MS/TP device with no heap: the data link, the
  network layer and an application layer that answers Who-Is and
  ReadProperty.

Flash is code, read-only data and the vector table. RAM is static RAM
(initialized and zeroed data, the heap arena included), not the stack.
Sizes in bytes.

| Image | Cortex-M0+ (`thumbv6m-none-eabi`) flash | Cortex-M3 (`thumbv7m-none-eabi`) flash | Cortex-M4F (`thumbv7em-none-eabihf`) flash | RISC-V (`riscv32imc-unknown-none-elf`) flash | Static RAM, all targets |
| --- | --- | --- | --- | --- | --- |
| `mstp` | 18,388 | 17,928 | 17,812 | 19,450 | 5,528 |
| `mstp-extended` | 17,220 | 16,880 | 16,792 | 18,302 | 7,696 |
| `bip` | 11,640 | 10,940 | 10,872 | 13,366 | 132 |
| `node` | 15,268 | 14,576 | 14,564 | 16,118 | 240 |
| `bbmd` | 13,288 | 12,056 | 12,000 | 14,274 | 240 |
| `router` | 45,576 | 43,020 | 42,812 | 49,078 | 15,624 |
| `device` | 30,872 | 30,140 | 30,096 | 33,822 | 3,496 |
| `apdu` | 43,620 | 42,724 | 42,504 | 50,038 | 1,056 |

The deepest stack each image reached, measured under QEMU emulation by the
manual check `scripts/emu/emulate-firmware.sh` (Rust 1.99.0, QEMU 10.0.13;
not re-run for this report; see `docs/ci.md`, "Emulation (manual)", and
`firmware/link/stack-budget.toml`). The `node`, `bbmd` and `router`
columns were measured again after their ports changed (#1774). Sizes in
bytes.

| Board (target) | `mstp` | `mstp-extended` | `bip` | `node` | `bbmd` | `router` | `apdu` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| micro:bit (`thumbv6m-none-eabi`) | 2,040 | 3,020 | 2,220 | 5,444 | 2,380 | does not fit | 2,768 |
| LM3S6965 (`thumbv7m-none-eabi`) | 1,824 | 2,868 | 2,100 | 4,972 | 2,260 | 4,456 | 2,536 |
| Netduino Plus 2 (`thumbv7em-none-eabihf`) | 1,832 | 2,868 | 2,100 | 4,972 | 2,260 | 4,456 | 2,536 |
| SiFive E (`riscv32imc-unknown-none-elf`) | 1,712 | 2,732 | 2,020 | 4,808 | 2,132 | does not fit | 2,464 |

The `device` image's deepest stack, measured when it joined (#1771) with
the same toolchain and QEMU, was 2,652 bytes on the micro:bit board and
2,284 on the LM3S6965.

What an embedded project can expect:

- An MS/TP device needs about 18 kilobytes of flash and 7.6 kilobytes of
  RAM (5.5 static, 2 of stack) for the data link; with extended frames,
  about 10.7 kilobytes of RAM.
- The application layer image (`apdu`) is about 43 kilobytes of flash on
  its own, plus its heap.
- A whole MS/TP device that answers Who-Is and ReadProperty without a
  heap (`device`) needs about 30 kilobytes of flash and 6.2 kilobytes of
  RAM (3.5 static, 2.7 of stack). Without the heap, the application layer
  links no formatting code, and the device is smaller in flash than the
  `apdu` image alone.
- The router needs about 20 kilobytes of RAM (15.5 static, 4.5 of stack),
  so it does not fit the 16-kilobyte boards; most of its static RAM is the
  extended-frame buffers an MS/TP router port requires.
- Each image links its own test scenario as well as the stack, so compare
  images with care: `mstp-extended` is smaller in flash than `mstp`
  because their scenarios differ.

## 9. Python bindings

The `rusty-bacnet` package wraps the same Rust client and server for
Python's asyncio. `benchmarks/python` holds four pytest suites, run here on
CPython 3.13.15 against a release build of the package (built with
`maturin develop --release`), over loopback. Each measures 100 or 200
requests, one after another, after a warm-up; the concurrency tests run
50 requests per concurrent task, with that many in flight at once from one
client. These are single runs of small samples.

The two suites are `bench_bip.py`, with client and server both from
Python over B/IP, and `bench_sc.py`, over BACnet/SC with mutual TLS through
a hub. Their concurrency tests keep each client at or under the server's
limit of 16 confirmed requests in flight from one peer: `bench_bip.py` runs
1, 5, 10, 16, 32 and 64 requests in flight, spread over 2 and 4 clients for
the last two, and `bench_sc.py` runs 1, 5, 10 and 16 from one client.

| Suite | ReadProperty median (microseconds) | WriteProperty median (microseconds) | ReadPropertyMultiple of 3 objects and 2 properties, median (microseconds) | COV subscribe and cancel, median (microseconds) |
| --- | --- | --- | --- | --- |
| `bench_bip.py` (B/IP) | 98 | 89 | 71 | 144 |
| `bench_sc.py` (BACnet/SC with mutual TLS, through a hub) | 155 | 91 | 87 | 179 |

| Requests in flight | `bench_bip.py`: requests per second | `bench_sc.py`: requests per second |
| --- | --- | --- |
| 1 | 5,586 | 9,378 |
| 5 | 17,940 | 27,927 |
| 10 | 33,951 | 29,512 |
| 16 | 36,446 | 37,145 |
| 32, over 2 clients | 37,288 | not run |
| 64, over 4 clients | 38,016 | not run |

What it shows:

- A request from Python costs 70 to 100 microseconds, against 29 from Rust
  ([section 4](#4-transports)): the asyncio event loop and the crossing
  between Python and Rust add 40 to 70 microseconds per call.
- Python reaches 34,000 requests per second with 10 requests in flight on
  B/IP and 36,000 to 38,000 from 16 on, about half of what Rust clients
  reach on the same machine. In 0.13.0 the B/IP suites reached 23,000 to
  24,000 with 10 in flight.
- No request failed or stalled: every test kept within the server's limit
  of 16 confirmed requests in flight per peer, and BACnet/SC with 10 or 16
  in flight ran at 30,000 to 37,000 requests per second, its slowest
  request under 1.5 milliseconds. Before
  [#1712](https://github.com/jscott3201/rusty-bacnet/issues/1712), a
  BACnet/SC node's receive queue admitted at most 4 messages from one peer
  and silently dropped the rest of a burst, so 10 requests in flight from
  one Python client stalled on timeouts; the quota is now 32.
- The suites' Who-Is test waits a fixed 300 milliseconds for answers, so
  its 302-millisecond time measures the wait, not the stack; the test is
  named `test_bip_whois_fixed_wait` to say so.

To run them:

```bash
uv venv .venv --python 3.13 && source .venv/bin/activate
uv pip install pytest pytest-benchmark pytest-asyncio psutil maturin
maturin develop --release -m crates/rusty-bacnet/Cargo.toml
cd benchmarks/python
python -m pytest bench_bip.py -s -v   # B/IP, client and server from Python
python -m pytest bench_sc.py -s -v    # BACnet/SC through a hub
```

## 10. Guidance for future work

Where the time goes, and what to measure next.

**Bottlenecks seen in this run.**

- **The IP round trip is the stack, not the encoding.** Encoding and
  decoding a request take under 0.1 microseconds of a 25- to
  29-microsecond round trip. The profile of
  [#1713](https://github.com/jscott3201/rusty-bacnet/issues/1713) puts most
  of the rest in the allocator, Tokio's scheduler and I/O driver, the
  operating system's UDP path, and locks; its remaining items, in order of
  cost, are filed for 0.15.0: copying MAC addresses, Tokio lock
  round trips on the client's transaction table and the server's database,
  encoding the ReadProperty answer in place, the second box around the
  other services' handlers, a buffer per B/IP send, and clock reads.
- **macOS's datagram path is slow; Linux is the better guide.** The same
  binaries in a Linux container on 4 of the laptop's processors answered
  20% to 70% more requests than on macOS in the 0.13.0 run, and up to twice
  as many routed ([section 7.2](#72-stress-scenarios-inside-a-container)).
  Performance work on the IP transports should be measured on Linux.
- **The IP round trip is still slower than in the 0.8.0 report.** That
  edition measured a B/IP ReadProperty at 20.9 microseconds on a machine of
  the same model, under an older operating system and compiler; this run
  measured 28.7. An A/B of 0.8.0 against the current branch on one machine
  would show how much of the gap is left.
- **Two encoding differences remain measurable.** The repeated experiment
  below confirms a consistent NPDU-decode increase and a smaller increase in
  whole-request encoding. [Section 10.5](#105-the-1979-shifts-explained-by-counts)
  ties the encoding increase to one change, in builds without link-time
  optimization only. Instruction counts do not explain the decode increase.
- **Admission refusals at 100 B/IP clients.** Fresh classified runs observe
  `OUT_OF_RESOURCES` Aborts and matching global admission counters. The
  historical failure counts were not timeout evidence. The Aborts are the
  server's admission policy at work, and above its limit the rate varies widely
  between runs ([section 10.5](#105-the-1979-shifts-explained-by-counts)).
- **Concurrency peaks early.** One server peaks at 5 to 10 clients over
  B/IP and B/IPv6 and loses up to a third beyond that. Profiling the
  server's dispatch under 25 to 100 clients would show whether the limit is
  a lock, the request admission control, or the single UDP socket.
- **MS/TP's host overhead is per frame.** About 1.5 to 2 milliseconds per
  frame of timer and scheduling delay halves small-request throughput at
  115,200 baud. The MS/TP transport's `DedicatedThread` execution mode,
  or finer timers, would be the next thing to measure (see also
  [#501](https://github.com/jscott3201/rusty-bacnet/issues/501), a
  deterministic Linux execution mode).
- **The router hop costs about 21 microseconds**, now nearly as much as a
  direct request. Most of it is two more datagrams; the router's own ports
  still hand each packet between tasks, which a profile of its per-packet
  path would weigh.

**What to measure next.**

- The MS/TP scenario on real RS-485 hardware with a USB adapter, to compare
  with the simulated line.
- Stack peaks re-measured under emulation after the next toolchain bump.

**Not re-run for this edition.** The Docker run
([section 7](#7-docker-cross-network-results)), with the `foreign` and
`discovery` scenarios of
[#1714](https://github.com/jscott3201/rusty-bacnet/issues/1714) still to
add, and the BBMD capacity scenario of
[section 6.6](#66-bbmd-foreign-devices), which needs the Linux container's
one address per foreign device.

### 10.1 Repeated comparison for #1979

This follow-up uses one Apple M5 (10 cores, 16 GiB), macOS 27.2 build
26B5112a, Rust/Cargo 1.99.0 and isolated locked builds. A is v0.13.0
`dca94f7f`; B is `f056aba2`, before #1713's final cuts; C is `5b6f5413`,
the production stack plus the measured benchmark overlay `4d5ccc21`.
The final PR also repairs a B/IPv6 setup diagnostic after measurement. That path
is not called by the normalized B/IP or encoding workloads; their timed sources
and frozen binaries are retained unchanged. Rebuilt binary identity and an
unchanged final compilation closure are not claimed.
The [run-level data and provenance](benchmarks/results/1979/README.md) retain
full revisions, measured-source and executable hashes, commands, environment,
original locks, raw-output hashes and qualification limitations.

All three stress binaries compile the same request loop, timing, per-client
histogram, failure accounting and cleanup as local modules. Small setup/error
adapters bridge the historical APIs. An independent live read checks AI1's
Present_Value bytes for 20.1 before each step. No production code, retry default,
admission limit or lockfile was changed. Original dependency graphs remain;
critical inspected runtime features/profiles match, with TLS/parser, host-tool
and libc feature residuals disclosed in provenance. This compares complete
locked stacks under the recorded controls, without isolating a single source
change or guaranteeing identical code layout.

**Encoding.** The original benchmark closures and buffer/copy operations are
unchanged. Six complete invocations per A/C ran in ACCA order repeated three
times, with 100 Criterion samples, a 3-second warm-up and 5-second measurement
per workload. Values below are the median and range of the six run medians;
paired ratios match adjacent per-revision run ordinals.

| Workload | A median [range], ns | C median [range], ns | Paired C/A median [range] |
| --- | --- | --- | --- |
| Decode NPDU, 100-byte payload | 11.854 [11.834–11.898] | 16.061 [16.046–16.082] | 1.355 [1.352–1.357] |
| Whole ReadProperty request | 109.407 [108.895–110.185] | 113.000 [111.081–115.387] | 1.031 [1.014–1.060] |

The decode difference is consistent across runs. Whole-request encoding is
also slower in every pair here, but its approximately 3% paired median change
is smaller than the earlier single comparison. Absolute whole-request timings
from the historical report were not reproduced under these recorded builds.

A preplanned follow-up ran the three existing component workloads three times
per A/C in AC, CA, AC order, using the same frozen executables and flags:

| Standalone encoder | A median [range], ns | C median [range], ns | Paired C/A median [range] |
| --- | --- | --- | --- |
| ReadProperty service | 23.121 [23.087–23.124] | 30.404 [30.139–31.590] | 1.317 [1.304–1.366] |
| Confirmed-request APDU | 23.711 [22.603–24.114] | 23.557 [23.494–23.614] | 0.991 [0.977–1.045] |
| NPDU, 100-byte payload | 20.739 [20.587–20.920] | 21.958 [21.705–23.444] | 1.059 [1.054–1.121] |

The service and NPDU encoder results point to narrower investigation; APDU
pairs have mixed directions. These standalone workloads use different buffer
sizes and payload/copy arrangements from the composite, so their costs cannot
be added to establish the composite's cause. Section 10.2 adds a bounded
historical NPDU decode attribution, and
[section 10.5](#105-the-1979-shifts-explained-by-counts) follows both differences
through the later changes by counting instructions.

**One hundred B/IP clients.** A sanity curve at 1, 10, 50 and 100 clients ran
once per stack; then ABCCBA ran five times, giving ten 100-client repeats per
stack. Each step preconnected clients before a shared 10-second submission
window, retained the five-second timeout and three retries, and included all
in-flight completion time. All 42 curve/repeat steps accounted for every client
and passed validity checks. The 1/10/50-client curves had no errors.

| Stack | Error rate median [range], % | Successful reads/s median [range] | Successful p50 / p99 medians, µs | Elapsed median [range], s |
| --- | --- | --- | --- | --- |
| A | 0.071 [0.060–0.109] | 47,209 [42,363–59,918] | 1,216.5 / 2,178 | 13.582 [10.747–15.001] |
| B | 0.350 [0.252–0.413] | 51,441 [41,323–56,782] | 1,093.5 / 1,993 | 12.400 [10.703–14.230] |
| C | 0.474 [0.406–0.861] | 47,981 [45,265–54,822] | 1,070.5 / 2,005 | 12.768 [11.582–13.715] |

Error rate is `errors / (successful + errors)` for each run. Every terminal
failure was Abort reason 9, `OUT_OF_RESOURCES`; this is distinct from transaction
timer expiry (ASHRAE 135-2020, Clause 18.10). Source dispatch sends that Abort
when request capacity is refused. Each of the 42 steps independently satisfies
`Abort count = abort_admitted` and `global overload = Abort + fallback dropped`,
with zero peer overload. Across the ten repeats:

| Stack | Aborts / admitted Abort workers | Global overload | Fallback responses dropped |
| --- | --- | --- | --- |
| A | 4,858 | 5,309 | 451 |
| B | 21,787 | 22,378 | 591 |
| C | 32,030 | 32,639 | 609 |

The configured admission defaults remain 64 confirmed slots with four reserved
for recovery, an ordinary peer limit of 16 and eight Abort workers. Endpoint
counter samples do not measure the peak active population. Zero terminal
Timeout or TSM_TIMEOUT results does not mean no internal retry deadline fired:
failed calls sometimes exceeded five seconds, and successful calls can include
retries. Completion tails remain visible in the elapsed column. Failure timing
is recorded separately from successful p50/p99. All observed user-space B/IP
receive/drop counters were zero; this does not exclude kernel loss, and
`npdu_too_long` measures size refusals rather than general socket-send failures.

The B-to-C error-rate difference is positive in all ten adjacent pairs: median
0.146 percentage points, range 0.018–0.471. This run does not prove its cause; observing
refusals before #1713's final cuts does not show that later changes had no effect.
Throughput varies substantially between runs, so this data is not a claim of a
stable throughput improvement. No OS UDP sampling or Linux repeat was needed
to classify the observed terminal failures, and neither was performed.
[Section 10.5](#105-the-1979-shifts-explained-by-counts) explains the refusals:
they are the server's admission policy, and above its limit the rate depends on
scheduling. The production optimizations that followed are in sections 10.6 to
10.13.

### 10.2 NPDU owned-decode attribution

A separate fixed experiment brackets the historical owned-decoder transition.
P is parent `eab0b4e7`, Q is child `a5192b89`, and R is Q with the parent's
parsing algorithm adapted to Q's owned representation and error contract.
Only the experimental R parser differs between Q/R; all controls live in
scratch historical checkouts. No production parser or benchmark default changes.
[The dataset and reproduction controls](benchmarks/results/1979-npdu/README.md)
include full revisions, exact locks/source/binary hashes, all 54 estimates and
5,400 samples, compiler-unit profiles, independent oracles and measured assembly.

On the same Apple M5/macOS platform with Rust/Cargo 1.99.0, the predetermined
`P Q R R Q P` order ran three times. Each complete invocation used 100 Criterion
samples, a three-second warm-up and five-second measurement per workload. The
original retained shared-`Bytes` clone/decode/owned-result-drop closure is
unchanged. Untimed literal guards prepromote the retained allocation equally;
this excludes first-clone promotion and uniquely owned input behavior. Values
below are the median and range of six invocation medians, not pooled samples.

| Workload | P median [range], ns | Q median [range], ns | R median [range], ns |
| --- | --- | --- | --- |
| Owned NPDU decode, 100-byte payload | 11.899 [11.839–11.940] | 14.662 [14.651–14.725] | 11.925 [11.725–12.008] |
| Borrowed decode diagnostic | 4.513 [4.470–4.516] | 4.511 [4.506–4.513] | 4.513 [4.510–4.516] |
| Shared buffer clone/drop diagnostic | 3.530 [3.518–3.533] | 3.531 [3.528–3.542] | 3.539 [3.528–3.549] |

Pairing equal invocation ordinals gives owned Q/P median ratio 1.234
[1.229–1.238], R/Q 0.813 [0.800–0.818], and R/P 1.000 [0.989–1.010].
The historical child is consistently slower; the direct-parser control returns
to the parent's range while retaining Q's ABI. Standalone borrowed decode and
clone/drop paired medians remain near one. Their diagnostic costs cannot be
added or subtracted to assign an owned-reconstruction cost.

In the actual measured Q executable, the owned adapter calls the borrowed
decoder out of line, materializes its 88-byte result and reconstructs the
128-byte owned result. R parses directly into the same Q result/error types.
Q/R's successful caller instructions match after relocation normalization, and
both retain slice-related ownership bookkeeping. Owned decoder stack reservations
are 336/368/304 bytes for P/Q/R. P's error representation differs from Q/R despite
equal owned-result size, so P/Q alone is not an ABI-controlled comparison.

This supports a bounded attribution to the compiled borrowed-view/owned-adapter
strategy under Q's representation, rather than a causal claim about one call,
layout or instruction. Code placement also changes with the direct parser. All
variants passed 688 codec tests and 21 doctests, plus independent literal/error
oracles (4 tests on P, 7 on Q/R); all timed invocations succeeded. The earlier
preparation-only test-wrapper failure is preserved in provenance. This does not
establish arbitrary-packet equivalence or a current-head production optimization.

The earlier current-stack value of 16.061 ns in section 10.1 came from a different
revision and experiment. Historical Q's 14.662 ns does not explain that entire
gap, and subtracting the datasets would not quantify a later residual.
[Section 10.5](#105-the-1979-shifts-explained-by-counts) takes up the later decode
changes, the encoding of a full ReadProperty request and the admission refusals.
This experiment contains no production tuning, extra timing bracket or
cross-platform performance claim.

### 10.3 Address-copy experiment (#1978)

The [address-copy experiment](benchmarks/results/1978-macaddr/README.md) reduced
ReadProperty instruction counts in the measured Linux environment, but did not
meet its fixed native latency acceptance criteria. The candidate was rejected
and production source restored. The report retains every observation, the rejected
patch and data-reconstruction tools; it does not qualify a production speedup.

### 10.4 Counting harness

Wall-clock comparisons of small changes stalled on run-to-run spread (sections
10.1 and 10.3), so changes aimed at
[#1978](https://github.com/jscott3201/rusty-bacnet/issues/1978) and
[#1979](https://github.com/jscott3201/rusty-bacnet/issues/1979) are judged on
counts instead: callgrind's instruction reads and the allocator's calls.
Counts move far less than timings, but not never: timer and clock work
follows wall time, which machine load stretches, so only values from one
interleaved matrix compare.

- **What it runs.** `benchmarks/counts/` is a package of its own, with its own
  `Cargo.lock`, so two commits build with the same third-party versions. Its
  `counts` binary runs a ReadProperty (`rp`), a WriteProperty (`wp`) or a
  ten-object ReadPropertyMultiple (`rpm`) round trip over B/IP loopback,
  client and server in one process, on Tokio's current-thread runtime (`ct`)
  or its multi-thread runtime with two workers (`mt`). Its `codec-counts`
  binary loops the seven `encoding` suite workloads. Both check the values
  they read, write or encode before and after the counted loop. The client
  API takes the written value and the ReadPropertyMultiple specifications by
  value, so their clones count as part of each request.
- **Node rows.** The `node-counts` binary sends the same three requests
  between two nodes (`node-rp`, `node-wp` and `node-rpm`;
  [#2617](https://github.com/jscott3201/rusty-bacnet/issues/2617)), and
  measure each request's path through a `bacnet_endpoint::Node`, which owns
  one transport and lets a full client and a full server run on it, each
  through a seat. A seat shares the
  node's network layer and invoke IDs with its role and hands it the
  messages that are its to take, so a seated client or server sends and
  receives through the node rather than through a transport of its own.
  In these rows the client seated on one node asks the server seated on
  another, over the same B/IP loopback, on the same object set. Both
  nodes run both roles, as a device that asks and answers does. A node
  row less its standalone row is the cost of the node's path, in
  instructions per request. After the counted loop the binary checks that
  at least as many requests as it counted went through the server's seat,
  and as many answers through the client's, and that neither seat dropped
  one for a full queue. Ask for the rows by name or as `node`
  (`--workloads rp,wp,rpm,node`); `all` leaves them out, so it runs as long
  as it did and still works against older baselines. The binary builds only with
  the harness's `node` feature, which the script turns on only when node
  rows run, so the `counts` and `codec-counts` binaries are the same with
  or without it, and a baseline older than the node's seats still builds
  them. Both trees of a comparison with node rows need those seats: a tree
  without them stops the run at its build, with a line saying so, and the
  script exits 3.
- **Built like the release.** The harness builds with whole-program LTO and
  one codegen unit, as the published CLI and wheels do (the `dist`
  profile), with line tables for attribution. Under the default release
  profile, a change that only moved the compiler's inlining across codegen
  units showed as +120 to +170 instructions per request; built this way it
  doesn't (#2314).
- **Fixed allocator settings.** Every counted run sets `GLIBC_TUNABLES`: a
  per-thread cache of 32 chunks per size and fixed mmap, trim and top-pad
  thresholds. This is a measurement setting only: the shipped binaries use
  glibc's defaults. With those defaults, which free chunk a request found
  depended on how the tasks interleaved, and the ReadPropertyMultiple
  counts of one binary spread over hundreds of instructions; with these
  settings they spread over tens, and ReadProperty's count is unchanged.
- **Fixed hash-map keys.** Rust's standard hash maps take random keys once
  per process, and the server keeps its objects in such a map. About one
  process in twelve drew keys under which a looked-up object shares its
  probe group with another, so each lookup checked more slots: that
  process's ReadPropertyMultiple cost about 30 to 70 more instructions per
  request, and its WriteProperty 80 to 290 more. Whether such a process was
  among the twelve baseline values decided those rows' noise floors, which
  for unchanged code ranged from 6 to 300 instructions per request
  ([#2591](https://github.com/jscott3201/rusty-bacnet/issues/2591)). The
  harness therefore fixes the keys. The standard library reaches the C
  library's `getrandom` function through a symbol a measurement may
  replace, and the harness's binaries supply their own: given the seed the
  script passes (`--hash-seed`, 1 by default), it hands out the same bytes
  every time, so every run of every build draws the same keys. Like the
  allocator settings, this is a measurement setting only: no library of the
  stack changes, the harness isn't published, and production builds keep
  their random keys. Tokio seeds its random choices from the same keys,
  so those repeat too (which branch a `select!` polls first, which worker
  the multi-thread runtime steals from); how that runtime's workers
  interleave still doesn't. Since the hook relies on how the standard
  library looks the function up, the script stops a count whose runs
  report random keys, or keys unlike the first run's, rather than let it
  run on random keys.
- **What the seed means for a pull request.** Any seed serves for a
  comparison, since both builds use it. The default, 1, happens to make one
  of ReadPropertyMultiple's ten lookups probe further than it does under
  most keys: that row counts about 23 instructions per request more than
  the common per-process figure, all in the hash table's probing, while
  ReadProperty and WriteProperty count the common figure. A pull request
  that changes how the server's object map is laid out can move this
  probing by a few dozen instructions per request either way, under any
  seed, as real work would. Four changes do that: a map or a field built
  from a fresh `RandomState` ahead of `objects` in `ObjectDatabase::new`
  (each one shifts the keys the object map gets); a different capacity for
  that map; a different `Hash` for `ObjectIdentifier`; and inserts that
  `ObjectDatabase::add` adds or drops. Objects the harness itself adds are
  the same in both builds. Such a shift shows in `attribute` as hash-table
  lines (`hashbrown`) inside the database lookups, with no change in calls;
  to tell it from real work, run the pair again with another seed (the
  workflow's `hash_seed` input): a layout shift moves or disappears, real
  work stays. The workflow's `hash_seed: none` runs with per-process keys,
  as production does.
- **Older harnesses.** The harness comes from the candidate, so an older
  candidate brings a harness without the fixed keys, and its runs keep
  per-process keys; every row names the keys its runs had, and the
  workflow's `harness: workflow` input builds the current harness into
  both trees instead. A harness from before #2617 has no node binary, and
  the script stops a run of node rows with one before any tree builds.
- **What fixing the keys changed.** Eight matrices against one baseline
  (ea9f3d728), all floors in instructions per request:

  | Row | Per-process keys (4 matrices) | Fixed keys (4 matrices) |
  | --- | --- | --- |
  | ReadPropertyMultiple, current-thread | 6.0, 39.9, 38.8, 42.5 | 7.8, 9.7, 10.0, 9.5 |
  | ReadPropertyMultiple, multi-thread | 41.4, 78.7, 41.8, 53.9 | 33.4, 41.9, 110.9, 23.2 |
  | WriteProperty, current-thread | 11.5, 104.9 (two matrices) | 4.0, 9.0, 7.1, 8.0 |
  | WriteProperty, multi-thread | 103.7, 109.7 (two matrices) | 10.2, 13.0, 6.8, 11.3 |
  | ReadProperty, both runtimes | 6.5 to 9.9 | 4.3 to 15.1 |

  A candidate whose ReadPropertyMultiple rose by about 50 failed both
  runtimes in both fixed-key matrices; with per-process keys one of two
  matrices passed it on the multi-thread runtime. One whose
  ReadPropertyMultiple rose by about 20 passed both per-process matrices,
  and failed the current-thread row in both fixed-key ones. What is left on
  the multi-thread runtime is its workers' parking and timer work, which
  follows the runner's load: in the matrix with the floor of 110.9, the
  values of the middle block of the order rose by 30 to 80 for both builds
  alike, in `park_internal`, clock reads and the I/O driver.
- **Older figures don't compare.** Counts from before
  [perf-s0b](benchmarks/results/perf-s0b/README.md) used the default release
  profile and glibc's default allocator settings, so they aren't comparable
  with later ones: ReadProperty on the current-thread runtime is 39,864.6
  instructions per request in perf-s0 and 33,827.3 in perf-s0b, mostly
  from the build. Compare only counts taken with the same harness and
  settings, ideally in one matrix.
- **Per request.** Each run happens twice, with 1,000 and with 10,000 requests
  after 200 warm-up requests (100,000 and 1,000,000 iterations for the codec
  workloads). The difference in instructions divided by the difference in
  length is the cost of one request, without setup, checks or shutdown. The
  harness's own counting allocator (about 42 instructions per allocation) is
  subtracted. Allocations per request are the counted loop's allocator
  calls and requested bytes divided by its length.
- **The system allocator is reported, not gated.** The gated figure also
  leaves out the work of glibc's allocator: the instructions it runs in its
  own functions (`malloc`, `free` and internals such as `_int_malloc` and
  `unlink_chunk`), the copy it makes when `realloc` moves a block to a new
  place, and, on arm64, the small atomic helper functions it calls inside
  the C library for its locks. Every other copy stays in the gated figure,
  including the program's own copies that callgrind books to `malloc`
  because the program reaches `malloc` with a tail call. Which free chunk
  serves a request depends on where earlier allocations landed in the
  heap. That can differ between two builds whose request path is the same,
  and on ReadPropertyMultiple between runs of one binary too: 16 bytes of
  padding in one server struct moved that row by about 200 instructions
  per request, all inside glibc, with the same allocation calls and bytes
  ([#2555](https://github.com/jscott3201/rusty-bacnet/issues/2555)). In
  the two matrices that checked this change, two clean builds of one
  commit spread over 673 and 536 instructions per request on
  ReadPropertyMultiple (current-thread runtime) with the allocator
  counted, and over 9 and 66 without it. The table shows the allocator's
  share and the total (the two together, the figure gated before #2555)
  beside the gated figure, each with its change, and the total with its
  own noise floor; those columns are marked as reported only. Allocation
  calls stay gated, so allocating more still fails; a change that only
  makes each allocation dearer, such as a size that moves to a larger bin,
  shows in the allocator's column and isn't gated. A note under the table
  names each row whose allocator share rose by more than the total's own
  noise floor.
- **Finding the allocator.** Its functions are named from glibc's
  debugging symbols, which the image installs with Valgrind, and listed in
  `scripts/perf/count_analysis.py`. These stop the comparison rather than
  gate a figure that still holds the allocator, or one that lost the
  program's own copies: a run that allocated without those functions
  (another C library, or a static or stripped one); a function in glibc's
  allocator sources that the list doesn't name (a newer glibc); a loop
  whose allocations cost the allocator fewer than 10 instructions per
  allocation call (glibc's own cost 182 to 208 on the round trips), which
  means another allocator serves them while glibc runs only at start-up;
  and a run in which callgrind books more copies to the allocator than
  `realloc` moved blocks. After a deliberate glibc update, the lists in
  that file are refreshed from the new image's symbols.
- **Builds and order.** Each commit is exported into its own tree, built in a
  fresh Docker volume at the same paths with `--locked`. A comparison builds
  the baseline twice (A and A') and the candidate once (B), and runs them in
  the order A B A' A' B A, three times, so each build gets six values per
  workload and runtime. Every run first checks its binary's SHA-256.
- **Noise floor.** The range (the highest minus the lowest) of the twelve
  A and A' values of the gated figure per workload and runtime, in
  instructions per request, from the same matrix as the verdict. Two clean
  builds of one commit give byte-identical binaries, and each value comes
  from its own pair of processes, so the range measures how far one
  commit's count moves from process to process. With the hash-map keys
  fixed, what is left is timer work that follows wall time, and on the
  multi-thread runtime the order in which its workers meet. A noise run
  (`--noise`) measures only this.
- **Gates.** A comparison is accepted only when it covers `rp`, `wp` and
  `rpm` on both runtimes and every row passes. The aimed workload (`rp`
  unless `--aim` names others) must fall by at least 100 instructions per
  request and by more than three noise floors, with all six A and B pairs
  lower; an aimed codec workload has the same rule without the
  100-instruction minimum. Every other row may not rise by more than its
  noise floor, and no row's allocation calls may rise by more than 0.01 per
  request. Each instruction rule judges the gated figure, so a saving made
  only inside the system allocator doesn't count as one. Requested bytes
  and the allocator's instructions are reported, not gated. Wire bytes must stay
  identical; the existing test suites check that. The script exits non-zero
  when a comparison isn't accepted. A run of fewer round trips, such as
  `rpm` alone, judges its rows but can't be accepted however they come out;
  its summary says when every row passed, then why the run can't accept.
  Node rows are judged by the same rules and are optional: a run with any
  of them needs all three on both runtimes, beside `rp`, `wp` and `rpm`,
  since the standalone rows stay the standing check. The script warns when
  it plans a comparison with node rows that lacks any of those, then runs
  it: node rows alone still give their floors.
  Runs whose hash-map keys differ (fixed in some, per process in others)
  aren't accepted either.
- **No-regression check.** A change that isn't an optimization, such as a
  refactor or a feature, runs with `--aim none` (the workflow's `aim`
  input). It is accepted when no row rises by more than its noise floor and
  no row adds allocation calls; each row reports its change in floors.
- **Accepting an explained rise.** A rise above the floor fails, however
  small. When `attribute` has explained it and the pull request accepts it
  without a code fix, say because the compiler moved some code in a
  function the change didn't touch, the comparison runs again with an
  override (`--allow rpm/ct:21`, the workflow's `allow` input): each named
  row passes a rise above its floor up to its bound, in instructions per
  request. Cite the attribution in the pull request and set the bound just
  above the measured rise, not wider. Rows not named are judged as always,
  a named row that passed anyway reports its override as unused, a rise
  past the bound still fails, and no override covers allocation calls. The
  summary then reads "Accepted with override" and lists each row with its
  bound, its rise and its floor. An unknown row, an aimed row, or a bound
  that isn't a number above zero stops the run before anything is built
  (maintainer's decision on #2591, 2026-11-25).
- **When a comparison fails.** Compare per-function call counts first:
  `perf_counts.py attribute <run directory> --workload rp --runtime ct`
  lists the calls per request that changed, then the instructions, marking
  the system allocator's functions, and then the share the gate leaves
  out: the allocator's functions, its block copies and the atomic helpers
  it calls. The workflow writes the same
  for each round trip to `attribution.md` when it fails. Unchanged calls
  with changed instructions point at code generation, such as a function
  the compiler stopped inlining, rather than at more work per request.
- **Where.** On Apple silicon, in local Docker; on GitHub, the manual
  `Perf counts` workflow (`.github/workflows/perf-counts.yml`, run from the
  Actions tab with a baseline ref, a candidate ref and the workloads) on an
  arm64 runner. It isn't part of the CI OK or Native OK checks. The image is
  `scripts/perf/Dockerfile`, with its apt packages from a dated Ubuntu
  snapshot.

```bash
# A comparison: baseline built twice, candidate once, one matrix
python3 scripts/perf/perf_counts.py run --baseline dev --candidate my-branch --out /tmp/compare
# The same with the node rows, for a change to the node's path
python3 scripts/perf/perf_counts.py run --baseline dev --candidate my-branch --workloads rp,wp,rpm,node \
  --aim none --out /tmp/compare-node
# The noise floor of one commit alone
python3 scripts/perf/perf_counts.py run --noise dev --workloads all --out /tmp/noise
# The analysis script's tests
python3 -m unittest discover -s scripts/perf
```

`--callers` adds one pair of profile runs per round trip with callgrind's
`--separate-callers`, and splits the Tokio semaphore's cost (#1978 item 2a)
by caller: the client's locks, the server's locks (item 2b) and bounded
channels' permit returns, in `callers.md`. A channel receive inlined into
its caller, like the network layer's APDU receiver, leaves no channel frame,
so that receiver counts as the channel. For quick local iteration only, `--noise-floors /tmp/noise/summary.json`
skips the A' build and takes the floors from an earlier noise run on the
same machine; each row of the table names its floor's source. Floors are
used only for the figure they were measured on: the manifest records it,
and both the run and a later `perf_counts.py analyze` refuse floors from a
noise run before #2555, which hold the allocator's spread.
`perf_counts.py analyze` of a run recorded before #2555 takes the
allocator's share from its raw callgrind files. Each run
writes `summary.md` (the verdict table), per-function and per-line
instruction slopes under `profiles/`, and the #1978 items' share in
`items.md`. The first baseline and noise floors on dev are in
[benchmarks/results/perf-s0](benchmarks/results/perf-s0/README.md), and
the first built like the release with the fixed allocator settings in
[benchmarks/results/perf-s0b](benchmarks/results/perf-s0b/README.md).
Both hold floors of the total, before #2555, so quick mode refuses them;
measure new floors with a noise run.

### 10.5 The #1979 shifts, explained by counts

The counting harness settled the questions sections 10.1 and 10.2 left
open ([perf-s1](benchmarks/results/perf-s1/README.md),
[perf-s2](benchmarks/results/perf-s2/README.md)).

- **Built like the release, dev's codecs run fewer instructions than
  v0.13.0's.** A whole ReadProperty request costs 1,412 instructions
  instead of 1,838, and decoding a 100-byte NPDU 172 instead of 219.
- **The timed encode rise is a build-profile effect.** The Criterion suite
  builds without link-time optimization. Built that way, the whole request
  costs 222 more instructions on dev, 257 of them from #1780's encoders:
  without link-time optimization, their writes through a stack buffer are
  separate function calls.
- **Instruction counts don't explain the timed decode rise.** Built as the
  suite times it, dev's NPDU decode runs 3 fewer instructions: #1788's
  decoding through the borrowed view added 51 and #1821's removal of a
  buffer clone took 55. Why the same count runs slower is not established:
  no cache or branch simulation ran, #1997's explanation (copies of the
  decoded header through the stack) is untested here, and the two atomic
  operations #1821 removed would on their own predict a faster decode.
- **Each change is tied to a merge.** Counts at each merge between the two
  releases add up to both differences, as any such sweep must; the larger
  steps are also traced to the functions they changed.
- **The 100-client Aborts are the admission policy.** The server runs at
  most 60 ordinary confirmed requests at once (64 less a reserve of 4) and
  refuses the rest with an Abort, so refusals start at about 60 clients.
  With room for 100, almost none were refused. A request keeps its slot
  until its reply is sent, so a client can briefly hold two, and refusals
  can start just below the limit.

### 10.6 Request-path copies (#1978 items 1 and 7)

Two changes on the B/IP request path, each counted against its own
baseline with the harness above
([benchmarks/results/perf-s3](benchmarks/results/perf-s3/README.md)):

- **MAC address copies.** Cloning a MAC address copied it one byte at a
  time, eight times per ReadProperty round trip. The client, the
  transaction coordinator and the server now copy the bytes at once or
  borrow them. That saves about 515 instructions per request on
  ReadProperty, WriteProperty and ten-object ReadPropertyMultiple, on both
  runtimes, with every pair lower and allocations unchanged. This is the
  section 10.3 candidate again, now judged on counts rather than wall-clock
  time.
- **Response route.** The server built each request's response route twice;
  it now builds it once. That saves about 80 instructions per ReadProperty
  and WriteProperty request, under the 100-instruction bar for an
  optimization, and adds nothing anywhere. It is kept as a simplification
  of the receive loop.

### 10.7 WriteProperty address copies (#2342)

After S3 (section 10.6), WriteProperty still copied the writer's address
one byte at a time, four times per request, while the commanded object
tracked its Value_Source. `BACnetAddress` now copies its MAC at once, and a
command no longer copies the published source just to compare it
([benchmarks/results/perf-wp-clones](benchmarks/results/perf-wp-clones/README.md)).
WriteProperty falls by about 500 instructions per request on both runtimes,
with every pair lower and allocations unchanged, and its profile has no
byte-by-byte address copies left. ReadProperty and ReadPropertyMultiple are
not higher.

### 10.8 Locks and clocks (#1978 items 2a and 6)

Two more request-path changes, each counted against its own baseline
([benchmarks/results/perf-s4](benchmarks/results/perf-s4/README.md)):

- **Client locks.** The client's transaction, device and SegmentACK route
  tables were Tokio mutexes, four semaphore acquires and releases per
  ReadProperty round trip. No lock of theirs is held across an await, so
  they are now blocking mutexes. That saves about 845 instructions per
  ReadProperty and WriteProperty request and 495 to 660 per
  ReadPropertyMultiple, on both runtimes, with every ReadProperty pair
  lower and allocations unchanged.
- **Clock reads.** The server's receive loop read the clock twice per APDU
  to expire segmented requests, even with none open. It now reads it only
  while one is. That saves about 240 to 280 instructions per ReadProperty
  and WriteProperty request, and 270 per ReadPropertyMultiple on the
  current-thread runtime; on the multi-thread runtime ReadPropertyMultiple
  moved +65.6, inside its floor of 1,192.4. It changes no timeout.

The manual Perf counts workflow then compared dev with the two changes
together (GitHub run 41643594249): ReadProperty fell by 1,117.1
instructions per request on the current-thread runtime and 1,111.0 on the
multi-thread one, WriteProperty by 1,109.9 and 1,089.4, and
ReadPropertyMultiple by 921.1 and 1,162.5, with every pair lower and
allocations unchanged.

### 10.9 Allocations on the request path (#1978 items 3, 5 and 4)

Three changes aimed at allocations, each counted against its own baseline
on dev after section 10.8's changes
([benchmarks/results/perf-s5](benchmarks/results/perf-s5/README.md)):

- **The ReadProperty value.** A ReadProperty reply encoded the value into
  a buffer of its own and copied it twice on the way into the reply. It
  is now encoded straight into the reply, with the same bytes. That saves
  about 460 to 475 instructions and two allocator calls per ReadProperty
  request (22 to 20), on both runtimes, with every pair lower.
  WriteProperty and ReadPropertyMultiple don't take this path and are not
  higher.
- **The B/IP send buffer.** Each B/IP unicast copied the network-layer
  message into a new buffer behind its four-octet header. The socket now
  sends the header and the message as one datagram without the copy (a
  vectored send), with the same bytes on the wire. That saves about 420
  instructions per ReadProperty request on both runtimes, and 422 per
  WriteProperty request on the current-thread runtime and 479 on the
  multi-thread one, with every pair of both lower, and two allocator calls
  per round trip (one per send). Ten-object ReadPropertyMultiple fell by
  444 on the current-thread runtime; its multi-thread figure, 611, is
  only 1.2 times its floor of 530, with 5 of 6 pairs lower, so it is no
  measured saving. Callgrind counts only the program's own instructions,
  so the kernel's side of the vectored send isn't in these figures.
- **Not accepted: one box per request handler.** Every confirmed service
  but ReadProperty boxed its handler a second time. Removing that box saved
  one allocator call and about 270 to 310 instructions per WriteProperty
  request, but on the multi-thread runtime only 1.6 times the run-to-run
  floor, where the rule asks for more than 3. ReadProperty did not rise.
  The change was dropped.

The manual Perf counts workflow then compared dev with the two accepted
changes together (GitHub run 41890882196): ReadProperty fell by 883.5
instructions per request on the current-thread runtime and 907.2 on the
multi-thread one, and WriteProperty by 420.8 and 452.8, with every pair
lower; ReadProperty makes four allocator calls fewer (22 to 18) and
WriteProperty two (27 to 25). ReadPropertyMultiple fell by 274.2 and
499.2, inside or close to its floors of 873.0 and 350.6, with two
allocator calls fewer (141 to 139).

### 10.10 The B/IP receive clock read (#2373)

The B/IP transport read the clock for every datagram it received, only to
pass the time to the B/IP core's management rate-limit check, which used
it for nothing. The core's receive no longer takes the time, so an
ordinary datagram costs no clock read
([benchmarks/results/perf-2373](benchmarks/results/perf-2373/README.md)).
Counted against dev after section 10.9's changes:

- **Two clock reads per round trip.** On both runtimes, every round trip
  makes exactly two clock reads fewer, one per received datagram, and no
  other call count changes. Allocations are unchanged.
- **About 240 instructions per request.** ReadProperty falls by 242.9
  instructions per request on the current-thread runtime and 253.7 on the
  multi-thread one, and WriteProperty by 240.1 and 239.9, with every pair
  lower. Ten-object ReadPropertyMultiple falls by 241.9 on the
  current-thread runtime; its multi-thread figure, 154.8, is inside its
  floor of 985.4. That is about 120 instructions per received datagram.
- **Short of the rule on one row, locally.** On the multi-thread runtime,
  ReadProperty's 253.7 is 2.5 times its floor of 101.5, where the rule
  asks for more than 3. One baseline run, the first, sets that floor; the
  other eleven baseline values lie within 42.6 instructions per request.

The manual Perf counts workflow then compared dev with the change (GitHub
run 41923877549): ReadProperty fell by 240.2 instructions per request on
the current-thread runtime and 230.8 on the multi-thread one, 18.7 and 5.5
times its floors, and WriteProperty by 243.1 and 281.2, with every pair
lower; the change was accepted. Ten-object ReadPropertyMultiple fell by
242.7 and 154.4, the latter inside its floor of 480.5. Allocations are
unchanged.

### 10.11 A cheap policy's trip to the blocking pool (#2049)

Since #2032 the server asks every `ServerPolicy` decision on Tokio's
blocking pool, so that a policy that blocks can't hold a runtime worker or
`stop()`. A policy that only compares a field pays for that trip on every
mutating request; one that declares `decides_inline` is now called on the
request task instead. A WriteProperty round trip with such a policy,
counted the harness's way from one build
([benchmarks/results/perf-2049](benchmarks/results/perf-2049/README.md)):

- **The trip costs about 4,000 to 4,800 instructions per request.** Asked
  on the pool, the policy costs 3,952.3 instructions per request more than
  asked inline on the current-thread runtime and 4,840.5 more on the
  multi-thread one, every pair of runs at least 12 times its range apart,
  plus one allocator call (the blocking task) and 256 bytes.
- **Most of its cost is waiting.** Callgrind doesn't see the kernel's side
  of the two thread wake-ups. In wall time, on the same laptop under other
  builds, the pool added about 12 microseconds to a 5.8-microsecond round
  trip on the current-thread runtime and about 21 to a 17-microsecond one
  on the multi-thread runtime; inline, the policy added about 0.1.
- **What's left inline is shared work.** Inline, the policy still costs
  about 1,760 to 1,795 instructions and four allocator calls per request
  over no policy: decoding the request for it, building its context and
  carrying its decision. A server without a policy doesn't reach the new
  branch, and its count is within 0.15% of the official WriteProperty
  count after section 10.10.

### 10.12 Codec savings for builds without link-time optimization (#2334)

One small change ships from this work: the write into the output buffer
is now inlined into the crates that call the encoders. In a build without
link-time optimization, encoding a ReadProperty request falls from 705 to
611 instructions, and a whole ReadProperty request (network layer,
application layer and service) from 2,157 to 2,063. Built like the
release, with link-time optimization, nothing changes: 306 and 1,412
instructions before and after. No other codec workload moves in either
profile, and allocations are unchanged.

Section 10.5's counts pointed at three places where the codecs spend
instructions they needn't, mostly in builds without link-time
optimization. Each was changed on its own and counted in two build
profiles
([benchmarks/results/perf-2334](benchmarks/results/perf-2334/README.md)):
built like the release, and with Cargo's default release profile, which is
what a crate that depends on the stack gets unless it turns link-time
optimization on. Codec counts are exact: two builds of one commit give the
same count to the instruction, so any change counts. A change was kept
only if its workloads fell in one profile and nothing rose in the other.

- **ReadProperty request encode: kept.** Two larger changes were counted
  and not taken. Inlining the write into the encoders' stack buffer as well
  reaches 395 instructions in the default profile, and encoding the
  request straight into the output reaches 330; but built like the release
  they cost 22 and 2 instructions more, not fewer. About 280 instructions
  per request are still there for a build without link-time optimization.
- **NPDU decode: measured and dropped.** Reading a frame straight into the
  owned NPDU, instead of through the borrowed view, took decoding an NPDU
  that carries 100 bytes from 219 to 154 instructions in the default
  profile and from 172 to 153 built like the release. The maintainer
  decided on 2026-11-10 not to ship it: the stack's own network layer does
  not call `decode_npdu`, the change added a second NPDU parser of about
  160 lines, and it grew the one firmware image that calls `decode_npdu`
  by about 600 bytes of flash.
- **NPDU encode: not kept.** `encode_npdu` fills its output with zeros
  before it writes the NPDU over them. Appending the header and the
  payload instead saves 25 instructions per NPDU of 100 bytes built like
  the release (384 to 359). In the default profile it costs 1 more (446 to
  447), and 10 more for a whole ReadProperty request: there the extra copy
  of the header costs what the fill did. The change was reverted.

The shipped change does not show in a round trip. ReadProperty,
WriteProperty and ten-object ReadPropertyMultiple, built like the
release, moved by at most 0.3 times their run-to-run floors on both
runtimes, with allocations unchanged. The firmware image that encodes
with the allocator-using profile (apdu) grows by 56 bytes of flash on a
Cortex-M3, to 42,924 of its budget of 47,840.

### 10.13 The client's dispatch loop and two write-path clock reads (#1978 items 8 and 6)

One more request-path change, and one measured and dropped, each counted
against its own baseline
([benchmarks/results/perf-1978-dispatch](benchmarks/results/perf-1978-dispatch/README.md)):

- **The client's dispatch loop.** It waited on four sources at once: the
  received APDUs, the network-control messages, the cleanups of requests
  given up on, and the five-minute device purge. Every wake polled all four,
  and each idle one registered the task to be woken again; a ReadProperty
  round trip wakes the loop twice. The loop now takes its work in a fixed
  order and polls an idle source only when the turn would otherwise wait,
  and the purge runs as a task of its own. After 16 APDUs in a row a turn
  looks at the cleanups first, so a steady stream of APDUs can't hold one
  back. That saves 768.7 instructions per ReadProperty request on the
  current-thread runtime and 766.9 on the multi-thread one, 85 and 54 times
  the run-to-run floor, 761.1 and 769.1 per WriteProperty request, and 209.3 and
  902.6 per ten-object ReadPropertyMultiple request, with every pair lower
  and allocations unchanged. On the current-thread ReadPropertyMultiple row
  the same loop savings are partly offset by the memory allocator's work
  (the same calls, finding other free chunks), a heap-layout effect.
- **Not accepted: clock reads on a write.** A ReadProperty round trip
  still reads the clock about 12 times, but only one read is the stack's
  own: the client's request timer, which is the deadline itself. The
  others are Tokio's (its timer and I/O drivers, and its busy-time
  metrics). A WriteProperty reads it twice more on the server, to resolve
  learned device bindings and to filter COV subscriptions, even with
  neither there. Skipping both when there was nothing to resolve or filter
  saved 156.9 instructions per WriteProperty request on both runtimes,
  with 12 of 12 pairs lower and allocations unchanged, but only 1.7 and 2.6
  times the run-to-run floor, where the rule asks for more than three
  times. The change was dropped; nothing else moved.

These counts were taken locally, in Docker on the laptop. The official
count, the manual Perf counts workflow on GitHub's arm64 runner, is still
to come. Wall-clock time was not measured: other builds shared the machine
throughout, so timings from it would not compare.

The kernel's side of the vectored B/IP send (section 10.9) is not in these
counts, as callgrind sees only the program's own instructions. Weighing it
needs a wall-clock comparison of `bip_latency` and `bip_throughput` on a
quiet machine, or kernel instruction counts on Linux, against a build that
sends one joined buffer.

## 11. How to reproduce

Run one suite at a time on an idle machine. Each Criterion suite takes 1 to
2 minutes, each stress scenario 10 seconds per step. For an A/B against
0.13.0, build tag `v0.13.0` with the `benchmarks/` directory and
`Cargo.lock` of commit `deaeb745` (its report's harness) in a separate
checkout with its own target directory, and alternate runs of the two
`stress-test` binaries.

```bash
# Criterion suites
cargo bench -p bacnet-benchmarks --bench encoding
cargo bench -p bacnet-benchmarks --bench codecs
cargo bench -p bacnet-benchmarks --bench read_range
cargo bench -p bacnet-benchmarks --bench event_summary
cargo bench -p bacnet-benchmarks --bench log_persistence
# ...and the bytes each durable log hands storage and allocates per record (section 6.8);
# the two longest rows run only on request, in release
cargo nextest run -p bacnet-benchmarks --test log_persistence_octets --no-capture
cargo test --release -p bacnet-benchmarks --test log_persistence_octets -- --ignored --nocapture
cargo bench -p bacnet-benchmarks --bench bip_latency
cargo bench -p bacnet-benchmarks --bench bip_throughput
cargo bench -p bacnet-benchmarks --bench bip6_latency
cargo bench -p bacnet-benchmarks --bench bip6_throughput
cargo bench -p bacnet-benchmarks --bench sc_mtls_latency
cargo bench -p bacnet-benchmarks --bench sc_mtls_throughput
# 500 clients hold about 1,000 sockets in one process: raise the limit first
(ulimit -n 4096 && cargo bench -p bacnet-benchmarks --bench sc_hub_relay)

# Stress scenarios (build once, then run the binary)
cargo build --release -p bacnet-benchmarks --bins
ST=./target/release/stress-test
$ST clients --steps 1,5,10,25,50,100 --duration 10
$ST clients --transport bip6 --steps 1,5,10,25,50,100 --duration 10
$ST clients --transport sc --steps 1,5,10,25,50,100 --duration 10
$ST objects --steps 100,500,1000,2500,5000,10000 --duration 5
$ST cov --steps 1,10,64,256,1024 --duration 10
$ST cov --steps 1,10,64,256,1024 --duration 10 --confirmed
$ST segmentation --steps 10,50,100,250
$ST mixed --clients 10 --duration 30
$ST router --path direct --steps 1,5,10,25,50 --duration 10
$ST router --path bip --steps 1,5,10,25,50 --duration 10
$ST router --path mstp --baud 115200 --steps 1,5 --duration 10
$ST mstp --reply small --duration 10
$ST mstp --reply standard --duration 10
$ST mstp --reply extended --duration 20
$ST bbmd --steps 1,5,10,25,50,100 --duration 10   # on Linux; see section 7.3
$ST device-scan --steps 5,10,25,50
$ST logs --steps 1000,10000,100000 --duration 10
$ST logs --steps 10000,100000 --rate 10 --commit-interval 1 --duration 10
$ST logs --log audit --logs 1 --rate 0 --steps 100,1000,10000 --duration 10
$ST logs --log audit --logs 1 --rate 0 --no-octets --steps 100,1000,10000 --duration 10

# Embedded image sizes (needs the four targets: rustup target add ...)
bash scripts/ci/check-firmware-link.sh
```

The Docker and Python steps are in their own sections above.
`scripts/bench-local.sh` and `scripts/bench-ab.sh` wrap these suites and
compare two revisions; their output goes to `bench-output/`, which git
ignores. Results promoted into a tracked history should follow
`benchmarks/schema/benchmark-result.schema.json`.
