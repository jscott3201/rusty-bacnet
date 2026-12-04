# Hub broadcast relay budget (#518 first slice)

This is an always-on, tunable **local overload policy**, not a new BACnet wire
requirement or a claim of full Annex AB conformance.

## Admission and exclusions

Only an already-classified `HubRelayTarget::Broadcast` spends tokens. The three
eligible forwarding families (Encapsulated-NPDU, Unknown, Proprietary) share one
sender bucket and one hub bucket. Checks occur after existing admission and
activity accounting, but before relay encoding, recipient collection, copying,
or fanout. The sender is the client certificate the connection's TLS handshake
verified (#2900), never a peer-supplied origin or the connection itself; see
"Sender identity" below.

Unicast is unchanged, including relayed unicast whose destination is removed.
Address-Resolution/ACK, Advertisement/Solicitation and Results are unicast
transit or existing locally rejected/dropped operations, not shared-state
control processing. Their processing and local rejection/write budgets are
explicitly out of scope. No NPDU decoding, heartbeat/activity/deadline,
replacement, retirement, recipient size gating, or send timeout policy changes.

Exhaustion silently drops the **whole broadcast request**; it does not send a
NAK, close the sender, or queue delayed work. Source check: local licensed
Standard 135-2020, Annex AB.2, printed p. 1383 (PDF position 1385), and AB.2.4,
printed pp. 1386–1387 (PDF positions 1388–1389). Broadcasts must not elicit responses, so
BVLC-Result is not a suitable rate-drop response. This note paraphrases the
source and does not claim the numeric quotas come from it.

## Ahead of it: the control-message limit (#2034)

An Encapsulated-NPDU that carries a network-layer message is first charged
against its client certificate's control-message budget (`control_rate.rs`,
the transports' `ScControlRateLimit` and table), once per message, unicast or
broadcast. Like the sender bucket here, that budget is shared by every
connection under the certificate and outlives them, in its own table.
That check runs before both broadcast buckets, so a message it drops debits
neither of them and counts only in `ScHubOutcomeCounts::control_rate_drops`.
A message that passes it and is then refused here keeps its spent control
token, as a sender token is kept when the hub bucket refuses. APDUs and the
other two forwarding families never touch the control budget.

## Sender identity (#2900)

Each sender bucket belongs to a client certificate: the `ScPrincipal` of the
leaf the TLS handshake verified, the key the control-message limit and the
certificate bindings use. Reconnects and parallel connections under one
certificate spend one sender budget, and so do clients that share a
certificate. A certificate's bucket is created full on its first broadcast
and outlives its connections, so reconnecting refills nothing; only time does.

The buckets live in one hub-wide table, the bounded `RateTable`
(`rate_table.rs`, shared with the control-message limit). Its capacity is the
hub's `ScHubAdmissionLimits::max_clients`, and never less than 256, the
transports' table size and the default client cap; the hub's control-message
table gets the same capacity. When it is full, buckets that have refilled
completely are dropped to make room, losing nothing, as a new bucket starts
full. If none has, new certificates share one overflow bucket with the sender
limits, so certificates already tracked keep their own budgets. Registered
clients never outnumber the table's room, so a certificate lands in the
overflow bucket only while buckets of certificates no longer connected, not yet
refilled, hold that room.

A connection without a verified certificate is keyed by its registered VMAC,
as the control-message limit keys it. Only test fixtures reach that path:
every hub TLS configuration requires a verified client certificate
(`sc_tls/material.rs`), and a client picks its own VMAC, so no production
connection may be keyed by one.

Cost per relayed broadcast: one std lock shared by the hub's connections, one
hash lookup on a 32-byte key and two bucket updates. A certificate's first
broadcast may insert into the table. While the table is full, each broadcast
from a certificate without a bucket of its own first scans the whole table for
refilled buckets, as the control-message table does. Unicast is never charged
and takes no lock.

Memory: one small bucket (a credit, a timestamp and the certificate key) per
certificate in the table, so at most one per client the hub admits, or 256 if
the cap is lower. Buckets are created on a certificate's first broadcast, not
reserved at start.

## Defaults and derivation

| Bucket | Continuous refill | Initial/maximum burst |
|---|---:|---:|
| Client certificate (sender) | 128 broadcasts/s | 1,024 broadcasts |
| Hub aggregate | 512 broadcasts/s | 4,096 broadcasts |

In-repository scale evidence:

- `sc/advertisement.rs`: solicited advertisements have a 1-second local spacing.
- `sc/heartbeat.rs`: default heartbeat interval 30 seconds, timeout 60 seconds;
  `sc_hub/connection.rs` sweeps every 30 seconds. Neither is gated here.
- `bacnet-client/src/tsm.rs`: default APDU/segment retransmission timeouts are
  6,000 ms, with three retries. These are context, not broadcast retry promises.
- `sc_hub/proprietary_transit_tests.rs`: the broadcast fanout case sends two
  back-to-back messages; its opaque unicast matrix sends 32 cases. These small
  functional bursts are evidence of scale, not a deployment throughput study.
- `sc_hub/unknown_transit_tests.rs`: its all-functions/opaque-options test sends
  243 + (3 * 2 * 4 * 2) = 291 broadcasts from one sender without explicit pacing.
- `sc_hub/retirement_capacity_tests.rs`: the terminal-relay capacity test sends
  513 broadcasts from one source among 2,052 target sessions, also without
  pacing. Correct behavior must not depend on TLS/test execution being slow.

Use the existing one-second scale, but allow 128 sender broadcasts in that
second and eight seconds of burst credit. A 1,024-message burst is the next
power of two above the existing 513-broadcast test, with substantial headroom.
The initial 256-message candidate failed those existing high-volume tests and
was raised rather than changing their behavior. This leaves room relative to
the timer scales: 768 sustained broadcasts per 6-second retry interval, or
3,840 per default heartbeat interval, plus the initial burst. The global budget
permits four sender-rate streams, but cannot grow with the number of senders.
The factors 128, eight-second burst, and four sender streams are deliberately
generous local choices, **not measured safe limits for every deployment**.

For any elapsed interval `t` seconds, admissions are at most `burst + rate*t`
(rounded down to whole tokens), not a fixed-window reset quota. The default
256-client cap means aggregate fanout attempts are at most
`255 * (4096 + 512*t)` by default. Tokens count broadcast requests, not bytes
or actual recipients; even no-recipient/oversized-recipient requests spend a
token. Bucket credit is capped, so idle time cannot accumulate unbounded work.
This bounds admitted fanout, not ingress parsing, OS buffers, or fair service
under an aggregate flood. Once the global bucket is empty, any sender can drop.

## Configuration, lifetime, and diagnostics

Use `ScHubTlsConfig::with_broadcast_rate_policy(ScHubBroadcastRatePolicy { .. })`
before any existing public startup API. Every startup validates all four bounds
before binding: zero and values above `u64::MAX / 1_000_000_000` are rejected.
No disable sentinel exists. Raise bursts for measured legitimate discovery
peaks; lower aggregate rates for large/slow fanouts; review recipient count and
observed drop counters before raising sustained rates.

There is O(1) state per handler and, per hub, the hub bucket and a sender table
sized as above, plus the overflow bucket. Neither replacement nor
reconnection resets a certificate's bucket or the aggregate. Configuration
clones start independent hubs, each with its own table. The existing task owner
holds the hub's budgets and explicitly scopes each accepted connection to them;
no background refill task, timer, queue, or lifecycle control is added. Refill
uses monotonic Tokio time and integer nanotokens, retaining partial tokens
exactly. One std mutex guards the sender table and the hub bucket together. It
is held only for the sender lookup and the arithmetic of both checks, never
across an await, and no other lock is held or taken while it is held: the
control-message table's lock is released before it is taken, and the client
registry's async lock is not held around it.

The sender check runs first. Sender-rejected requests do not debit the global
bucket. A request passing the sender check spends that token even if rejected
globally. `ScHub::broadcast_drop_counts()` exposes two saturating lifetime `u64`
counters (`sender_exhausted`, `global_exhausted`); each rate drop counts exactly
once. They are diagnostics only, never admission inputs. Individual reads are
atomic; the pair is not transactional under active traffic. Counts remain
readable after stop. No per-sender metric labels are kept, and the sender
table is bounded as above.
Warnings follow the existing `malformed_diag` one-per-second per-handler idiom
with suppressed-event summaries. A separate throttle keeps malformed-frame
diagnostics independent of rate-drop diagnostics.

## Evidence

`broadcast_rate_tests.rs` covers exact bursts/sub-token boundaries, fractional
refill under repeated rejection, long-idle clamping, stale clock samples, when a
bucket counts as refilled, zero/overflow/max bounds, exact and saturating
counters, sender isolation by certificate, one budget for parallel connections
and reconnects under a certificate, the VMAC key of a connection without one, a
refused sender check leaving the hub bucket untouched, the table's bound,
overflow bucket and eviction, a table sized for 300 clients giving the 257th
certificate a bucket of its own, unicast bypass, and a 16-thread aggregate
admission race.

`broadcast_rate_live_tests.rs` exercises public TLS hub startup with frozen
Tokio time and ordered wire barriers: mixed-family single-sender flooding,
other sender/registration/heartbeat progress, exact refill boundary, concurrent
multi-sender aggregate flooding and replacement, a reconnect and a parallel
connection under one certificate sharing its budget while another certificate
keeps its own, high-rate byte-exact unicast and control traffic, all four
startup APIs rejecting bad bounds, and independent cloned-config hubs. Tests
that need separate senders give each client its own certificate
(`site_test_support.rs`). `control_rate_live_tests.rs` checks that a started
hub sizes both certificate tables from its client cap, never below 256.
