# Design: the BACnet/SC rows of the Network Port object (#2852)

Status: **revised after security review** (2026-12-07). Nothing here is
built. #2852 asks for a design note and a security review of it before
any code (maintainer, 2026-11-27: BACnet/SC stays secure and resistant to
tampering). The first draft had an independent security review; this
revision answers it, and writes in the decisions the maintainer and the
lead took on it (§10, recorded on #2852). Sections 3 to 8 are the design;
§9 splits it into PRs; §10 lists the decisions and the questions still
open.

Line references are to dev at `4d32b67a2`. A path beginning `objects/` is
in `crates/bacnet-objects/src/`, `types/` in `crates/bacnet-types/src/`,
`transport/` in `crates/bacnet-transport/src/`, `server/` in
`crates/bacnet-server/src/` and `endpoint/` in `crates/bacnet-endpoint/src/`.
BACnet references are to Addendum 135-2020cc (revision 24) where the
clause is new there: its new property clauses are numbered 12.56.Y1 to
12.56.Y28, its SC table is Table 12-71.8, and it amends Table 12-71,
Clause 12.56.14 and Annex AB. Later addenda are named where they matter
(ci for the Command property at revision 27, cs for the CA file format).
Other references are to ANSI/ASHRAE 135-2020. The standard is described
in our own words throughout.

## 1. Summary

A device whose BACnet/SC port claims revision 24 or later must give that
port its own Network Port rows: the hub URIs, five timers, the hub
connector state, three certificate file references, the two length limits
and, depending on what the port can do, the hub function, direct connect
and failed-request rows (Table 12-71.8). It must also let the certificate
files be replaced through File objects, with the change pending until a
ReinitializeDevice activates it. Today the stack has none of this, so it
refuses a claim past 23 on any SC link (`types/protocol_revision.rs:78`,
`:202-214`).

This note proposes:

- **An SC port object** built from the link, aware of the claim
  (`check_claim` and `tell_claim`, #3005): Network_Type SECURE_CONNECT and
  the SC rows at 24 and later; below 24 one proprietary type of ours and
  no SC rows (§4).
- **A read-only view trait in `bacnet-types`** (`ScPortStatus`), in the
  style of the B/IP views in `types/bip_port.rs`, implemented by a
  recorder in the SC transport that the server lends to the object when it
  publishes the port. Reads never wait on the transport's connection lock
  and the object never holds a transport type (§5).
- **Writes in a second phase, off by default, enforced at the target.**
  The SC port and its certificate Files refuse every change that does not
  carry a change token, which only the server that owns the port can make:
  on the wire path once a new deny-by-default `ServerPolicy` decision has
  allowed it, and on the application's own API. Writes made by objects
  (Command action lists, Channel, Schedule, Timer) carry none and are
  refused. Activating the changes asks the same policy. Certificate rows
  hold only identifiers of File objects the server created; no path and no
  private key ever crosses the network. The activated state is kept in
  certificate storage the application provides, and claim 24 needs it
  (§6).
- **One identity helper** that says which declared ports are this SC
  link's, used by both identity checks (§7).
- **A small first PR and three more**, with the claim-24 refusal lifted
  only by the last (§9).

**Decisions this note builds on.**

| Subject | Decision | By |
|---|---|---|
| SC security | BACnet/SC stays secure and resistant to tampering; design note, then a security review of the note and of each PR | maintainer, 2026-11-27 |
| TLS checks | Use the TLS library's own constructors and verifiers; never write a check of our own beside them | maintainer, 2026-11-23 |
| Hardening | A setting is refused wherever it would otherwise be accepted and then ignored | lead, #2886 |
| API | Greenfield until 1.0: reshape outright, no shims or deprecations | maintainer, 2026-11-13 |
| Ladder | 0.17.0 takes the claim ladder through 24; the whole milestone is the bar | maintainer, 2026-12-05 (#2864) |
| This note | Ten decisions on the first draft's questions and review (§10.1) | maintainer and lead, 2026-12-07 |

## 2. What exists today

| Piece | Where | State |
|---|---|---|
| Network Port object | `objects/network_port.rs` | B/IP, B/IPv6 and a generic constructor `new_non_bip` (line 122) that takes only ETHERNET or VIRTUAL. Protocol_Level is fixed at BACNET_APPLICATION (line 186). No Command property. |
| SC port declaration | `objects/device_identity/network_port.rs:170-180` | `NetworkPortEntry::sc` declares the SC port as **VIRTUAL**, the type a loopback port also uses. |
| Claim refusal | `types/protocol_revision.rs:78`, `:202-214` | `HIGHEST_WITH_SECURE_CONNECT = R23`; `check_data_link(DataLink::Sc)` refuses 24. Applied at server and endpoint start, for each router port that hosts a device, and in the PICS claim check (`server/pics/mod.rs:329`). |
| SC identifiers | `types/enums/property_id.rs:550-583`, `types/enums/network_port.rs` | Every SC property identifier, SECURE_CONNECT (11), GENERATE_CSR_FILE and VALIDATE_CHANGES are marked revision 24. `ScConnectionState` and `ScHubConnectorState` exist. |
| SC error codes | `types/enums/protocol.rs:358-364` | CERTIFICATE_EXPIRED, _INVALID, _MALFORMED, _REVOKED, UNKNOWN_CERTIFICATE_KEY and REFERENCED_PORT_IN_ERROR at 24; NOT_ENABLED at 27. |
| SC constructed types | none | BACnetSCHubConnection, BACnetSCHubFunctionConnection, BACnetSCDirectConnection, BACnetSCFailedConnectionRequest and BACnetHealth have no type or codec. |
| Live views for B/IP | `types/bip_port.rs` | `BbmdTables`, `ForeignRegistration`, `IpMulticast`: `Send + Sync`, read on each property read, answer at once (no I/O, a short critical section). |
| Pending writes for B/IP | `objects/network_port/pending.rs`, `objects/database/network_port.rs:314-331` | Pending writes are on when the server has a ReinitializeDevice handler (`server/server/network_port.rs:108`). Reads return the written value while the transport keeps the old one; ReinitializeDevice checks then activates, all or none per port; a failed check answers PROPERTY / INVALID_CONFIGURATION_DATA (`server/server/reinitialize.rs:523-550`). |
| Port registration | `objects/database/network_port.rs:61-185`, `objects/network_port/registration.rs:53-155` | One reserved slot per database, owned through a lease (`Arc<()>`, compared with `Arc::ptr_eq`); B/IP and B/IPv6 only. Published from `server/network_port_registration.rs` and `endpoint/registered_port.rs`. |
| ReinitializeDevice | `server/server/reinitialize.rs` | A password check and the application's handler; Network Port activation runs around it. **No policy decision covers it** (lines 84 and 118), and ACTIVATE_CHANGES records no Audit operation (line 469). Its reply goes before restart work, which runs from an after-reply hook (lines 22-35). |
| Object-made writes | `server/server/command_runs.rs:242-281`, `server/server/local_writes.rs:821` | Command, Channel, Schedule and Timer runs write through the local writer (`write_for_run`) with no policy decision. |
| Durable state | `objects/durable.rs`, `objects/write_config/persistence.rs:241` | Application-provided storage per object kind (`load`/`save`), with staged saves made off the database guard; a save that fails refuses the request. |
| SC link status | `transport/sc/observability.rs` | `ScObserver` (line 313) keeps a leaf std mutex record; `ScLinkMonitor::connection_status()` is a synchronous snapshot that never waits on the connection lock; `ScEvent` is a broadcast stream of 64 (a slow reader sees `Lagged`). |
| SC timers | `transport/sc/config.rs:44-119`, `transport/sc/reconnect.rs:29-42` | Connect timeout 10 s; heartbeat interval 30 s (checked 3..300 s) and heartbeat timeout 60 s; reconnect 10 s initial, 600 s maximum, 10 retries, or no reconnect at all. All in milliseconds. |
| Disconnect-ACK wait | `transport/sc/websocket.rs:19`, `transport/sc/lifecycle.rs:114-117`, `transport/sc/failover.rs:248` | Fixed at `CLOSE_GRACE`, 1 s (#2520), also capped by a stop's budget. |
| Limits | `transport/sc_limits.rs` | Receive NPDU capacity 1478 (APDU 1476 plus 2); default BVLC limit 5705. |
| Hub | `transport/sc_hub.rs:415`, `transport/sc_hub/sessions.rs:132` | Standalone; not tied to any device's port. `status()` and `sessions()` are async (tokio mutex). Admission outcomes are counters only: no per-peer record of a refused request. |
| Direct accept | `transport/sc_tls/direct_sessions.rs:39` | `DirectListener::sessions()` is synchronous and lists accepted peers. The listener is sealed one way at stop (`transport/sc/lifecycle.rs:125`). |
| Direct initiate | `transport/sc/direct_discovery.rs:364-475`, `transport/sc/address_resolution.rs:54` | `with_direct_discovery`, `with_direct_tls`, `with_advertised_uris`. A peer's Address-Resolution-ACK URIs are checked as wss URIs (`parse_ack_uris`) but bounded only by the message size. |
| TLS material | `transport/sc_tls/material.rs`, `transport/sc_tls/tls_config.rs:163-219` | PEM and DER decoding with a 1 MiB cap; the identity is a chain, leaf first (`material.rs:79-82`); the key and leaf are checked by rustls's `CertifiedKey::from_der`; every key type the provider loads, ML-DSA included, gives rustls its public half (`sc_tls/inspection_unit_tests.rs:83`). No expiry or chain check before a handshake. |
| TLS resumption | `transport/sc_tls/tls_config.rs:40-44`, `transport/sc_tls/server_accept.rs:202` | Clones of a configuration share one resumption cache across reconnects. |
| Peer chains | `transport/sc/tls_session.rs:553` | A session keeps a bounded summary of the peer's certificates, not their DER. |
| Identity checks | `transport/link/sc.rs:84-107`, `endpoint/sc.rs:427-453` | Both compare the link's VMAC only with declared ports of type VIRTUAL whose MAC has six octets. |
| Policy | `server/policy.rs:280`, `server/mutation.rs:160-230` | `authorize_mutation` defaults to **allow**, and with no policy a mutation is not even decoded for it. Its context carries provenance, a trust scope and, only for a direct SC peer, the peer's verified certificate (`principal`); a request relayed by a hub carries none. No decision covers reads. |
| Diagnostics | `transport/warn_throttle.rs:79` | `warn_throttled!`, used for refused remote writes (`server/server/remote_writes.rs:386`). |
| Certificate library | `Cargo.toml:165`, `crates/bacnet-transport/Cargo.toml:96` | rcgen 0.14.10 (aws-lc-rs) is a dev-dependency only. |
| Client write tiers | `crates/bacnet-tool/src/safety/tiers.rs` | Every Network Port setting is tier T3; Network Port Command is person-only; MCP never sends Command. |

## 3. The rows

All rows below sit in Table 12-71.8's BACNET_APPLICATION column. "Access"
is what the standard says; §6.2 says which writes we accept.

### 3.1 Rows every SC port carries

| Property | Datatype | Access | Source in our stack |
|---|---|---|---|
| Network_Number, Network_Number_Quality, APDU_Length | Unsigned16, enumeration, Unsigned | as for other ports | as today (`new_non_bip` gives APDU_Length 1476) |
| MAC_Address | OCTET STRING | read-only | the link's 6-octet VMAC (`ScSettings::vmac`) |
| Max_BVLC_Length_Accepted (12.56.Y2) | Unsigned | read-only | the node's BVLC receive limit; `DEFAULT_MAX_BVLC_LENGTH` (5705) unless the link sets one. Zero would mean unknown; we always know it. |
| Max_NPDU_Length_Accepted (12.56.Y3) | Unsigned | read-only | `LOCAL_RECEIVE_NPDU_CAPACITY` (1478) |
| SC_Primary_Hub_URI, SC_Failover_Hub_URI (Y4, Y5) | CharacterString | configurable; pending if writable | `ScHubDialer::primary` and `failover`; empty string for no failover, and for a link over a socket the application dialled (`ScSocketLink`), whose URI we do not know |
| SC_Minimum_Reconnect_Time (Y6) | Unsigned, seconds | configurable, 2..300 | `ScReconnectConfig::initial_delay_ms` |
| SC_Maximum_Reconnect_Time (Y7) | Unsigned, seconds | configurable, 2..600 | `ScReconnectConfig::max_delay_ms` |
| SC_Connect_Wait_Timeout (Y8) | Unsigned, seconds | configurable, at least 5..300, 10 suggested | the connect timeout (`connect_timeout_ms`, 10 s) |
| SC_Disconnect_Wait_Timeout (Y9) | Unsigned, seconds | configurable, at least 5..300, 10 suggested | a new `disconnect_wait` setting, 1..300 s, default 1 s (§3.5) |
| SC_Heartbeat_Timeout (Y10) | Unsigned, seconds | configurable, 3..300, 300 suggested | `heartbeat_interval_ms` (30 s): the idle time after which the initiating node sends Heartbeat-Request. Our `heartbeat_timeout_ms` (60 s) is local disconnect policy and has no row. |
| SC_Hub_Connector_State (Y11) | BACnetSCHubConnectorState | read-only | `ScLinkStatus`: not connected, connected to the primary, connected to the failover |
| Operational_Certificate_File (Y24) | BACnetObjectIdentifier | read-only; the File's data writable | a File object the server creates (§6.7) |
| Issuer_Certificate_Files (Y25) | BACnetARRAY[2] of object identifiers | read-only; each File's data writable | two File objects the server creates (§6.7) |
| Certificate_Signing_Request_File (Y26) | BACnetObjectIdentifier | read-only | a File object the server creates and fills with a request built from our key (§6.8) |

### 3.2 Rows that depend on what the port can do

| Property | Datatype | Present when (Table 12-71.8 footnote) | Source |
|---|---|---|---|
| SC_Primary_Hub_Connection_Status, SC_Failover_Hub_Connection_Status (Y12, Y13) | BACnetSCHubConnection | optional; we serve both from PR 2 | the recorder (§5.2): state, last connect and disconnect times, error and details |
| SC_Hub_Function_Enable (Y14) | BOOLEAN | the port can be a hub (footnote 2) | whether the hub lent to the port is running |
| SC_Hub_Function_Accept_URIs (Y15) | array of CharacterString | footnote 2 | an application-given list; informational, it configures nothing |
| SC_Hub_Function_Binding (Y16) | CharacterString | allowed only with the hub function (footnote 3) | the hub's bind address in our own text form; we leave it out at first |
| SC_Hub_Function_Connection_Status (Y17) | list of BACnetSCHubFunctionConnection | footnote 2 | the hub's view (§5.3): each connector's state, times, address, VMAC and UUID |
| SC_Direct_Connect_Initiate_Enable (Y18) | BOOLEAN | the port can initiate direct connections (footnote 4) | `with_direct_discovery`; **writable by the standard** (§6.1) |
| SC_Direct_Connect_Accept_Enable (Y19) | BOOLEAN | the port can accept them (footnote 5) | whether the direct listener admits; **writable by the standard** |
| SC_Direct_Connect_Accept_URIs (Y20) | array of CharacterString | footnote 5 | `with_advertised_uris`; informational |
| SC_Direct_Connect_Binding (Y21) | CharacterString | allowed only with accepting (footnote 6) | the listener's bind address; left out at first |
| SC_Direct_Connect_Connection_Status (Y22) | list of BACnetSCDirectConnection | direct connections at all (footnote 7) | the recorder and the listener's view: each connection's URI (empty when we accepted it), state, times, error and peer fields |
| SC_Failed_Connection_Requests (Y23) | list of BACnetSCFailedConnectionRequest | the hub function or accepting (footnote 8) | **no source**: needs a bounded per-peer record in the hub and the listener (§5.3) |
| Routing_Table | list | optional | routers only; out of scope |

### 3.3 Base rows that addendum cc changes

- **Command** is present exactly when the object carries out at least one
  command value, and writable when present (Table 12-71 as amended). cc's
  VALIDATE_CHANGES entry in Clause 12.56.14 adds that a device supporting
  pending changes must support that command on the port, so from claim 24
  every port with pending changes carries Command. The SC port has pending
  changes from PR 3 (§6.9).
- **Command_Validation_Result** (Y28, BACnetHealth) is present exactly when
  the port supports VALIDATE_CHANGES, so from PR 3 as well.
- The same rule reaches our B/IP and B/IPv6 ports, which support pending
  changes whenever the server has a ReinitializeDevice handler and can
  claim 24 on dev today with no Command. That gap is outside this note; an
  issue for it is drafted beside it.
- **Current_Health** (Y27, BACnetHealth) is optional. Not planned in this
  split; the recorder of §5.2 could feed it later.
- **Reference_Port** and **Additional_Reference_Ports** concern hierarchies
  of ports; an SC port has none.

### 3.4 Which device serves which rows

| Device | Rows beyond §3.1 |
|---|---|
| Node only (hub connector, no direct connect) | Y12 and Y13 |
| Node that initiates direct connections | adds Y18 and Y22 |
| Node that accepts direct connections | adds Y19, Y20, Y22 and Y23 |
| Node whose device hosts the hub on this port | adds Y14, Y15, Y17 and Y23 |

Every SC port carries the hub connector rows: in Annex AB a hub function
is part of a node that also has a hub connector. A device that runs an
`ScHub` without lending it to its port (the common case today, and every
hub process that is not a BACnet device) serves no hub function rows, and
is honest in doing so: footnote 2 ties the rows to the port, and that hub
is not this port's.

### 3.5 Units, ranges and the gaps

The rows are whole seconds; the transport keeps milliseconds. At claim 24
and later the SC link spec refuses at start a timer that is not a whole
number of seconds, since the row could not show it exactly (#2886's rule
applied to reporting). The ranges the standard gives are ranges the
setting must be able to take, not limits on what it may hold, and our
settings already take them (the heartbeat interval is checked to
3..300 s, the maximum reconnect delay to at most 600 s). A value outside
a row's range that the link accepts today is served as it is.

- **Disconnect wait** (decided, §10.1). The node waits 1 s for a
  Disconnect-ACK (`CLOSE_GRACE`, #2520, so that a peer that never answers
  cannot hold up a stop, a failover or a primary restore). A new
  `disconnect_wait` setting on the SC link specs takes 1..300 s, which
  covers the 5..300 s Y9 asks for, and keeps 1 s as its default; a stop's
  own budget still caps it. `CLOSE_GRACE` stays for the WebSocket close
  frame.
- **No reconnect.** A link may run with `reconnect: None`. The two
  reconnect rows still exist; they show the values the reconnect would
  use (the defaults), and the PICS says the node does not reconnect.

The heartbeat interval keeps its 30 s default; 300 s is only the
standard's suggestion.

## 4. Claim gating

### 4.1 Network type by claim

AB.1.8, as addendum cc amends it, describes an SC port at the
BACNET_APPLICATION protocol level in both cases, but its Network_Type
differs: a vendor's own (**proprietary**) value for revisions 17 to 23,
and SECURE_CONNECT from 24. The stack uses VIRTUAL
(`objects/device_identity/network_port.rs:173`), which is not what AB.1.8
says for any revision and is shared with loopback ports, the reason the
identity checks and #2975 cannot tell the two apart
(`types/protocol_revision.rs:65-77`).

Decided (§10.1): below 24 the SC port reads one fixed proprietary value
of ours, **64**, named as a constant beside the SC port; from 24 it reads
SECURE_CONNECT. `new_non_bip` stops taking VIRTUAL for SC ports;
VIRTUAL then means loopback only. This lands first, with the identity
helper (§9, PR 0).

### 4.2 Rows by claim, and `tell_claim`

The SC port object is built from the link's settings (`NetworkPortEntry`
gains an SC profile carrying the VMAC, the URIs, the timers, which
direct functions are configured, whether a hub is lent, and the three
File instances). Its rows depend on the claim the database tells it:

- **Claim 24 and later**: Network_Type SECURE_CONNECT; the rows of §3.1
  and those of §3.2 the profile supports, with Table 12-71.8's codes (that
  table lists Network_Number, its quality and APDU_Length as required,
  where the base table gives them as optional with a footnote).
- **Claims 22 and 23**: type 64 and today's common rows only. The SC
  property identifiers are revision 24 identifiers, so the database's row
  check (`check_fits`) would refuse them below 24 anyway.

`tell_claim` switches between the two. Nothing the object holds is lost
when the claim is lowered, because every SC row is derived from the link,
from the stored certificate state or from the database's File objects.
The one exception is a written value that waits for activation:
`check_claim` refuses a claim change while Changes_Pending is TRUE. That
cannot happen in practice, because `set_protocol_revision` is refused
while the database is served and pending values exist only on a served
port; the refusal is there so that the object never answers for a claim
whose rows it would have to drop with a write still in them.

### 4.3 The refusal of claim 24

Decided (§10.1): claim 24 stays refused for SC until the writable phase
lands (§9 PR 3), because revision 24 asks for more than the rows:

- the data of the referenced certificate File objects must be writable,
  with the write pending until activation (Y24, Y25);
- a port that can initiate or accept direct connections must accept
  writes to its enable rows (Y18, Y19);
- with pending changes, Command, VALIDATE_CHANGES and
  Command_Validation_Result (§3.3).

The refusal is widened to **any database holding an SC port**, not only
a device whose own link is SC: from PR 1 the SC port object's
`check_claim` refuses 24 and later with the same error as
`check_data_link`. That covers a device on another link that declares an
SC port in its identity, the case `types/protocol_revision.rs:72-76`
says the link check cannot reach. PRs 1 and 2 test the rows at 24 by
telling the object the claim directly (the test token of
`objects/claim_token.rs`), not through `check_fits`.

PR 3 removes `HIGHEST_WITH_SECURE_CONNECT`, `RevisionError::SecureConnectPort`
and the object's refusal outright, and puts in their place the real
conditions for claim 24 on an SC port, each refused at start with its
own reason:

- certificate storage given (§6.6);
- a ReinitializeDevice handler, without which nothing can activate
  (pending writes are on only when the server has one);
- a key the request builder can sign with (§6.8);
- at most two CA certificates, and an identity of one certificate
  (§6.7);
- whole-second timers (§3.5).

### 4.4 Required-rows tests

`objects/network_port/required_rows_tests.rs` gains SC kinds (node only,
direct initiate, direct accept, hub host, and all of them) and the
claims 22, 23 and 24. For each pair the oracle lists the rows and codes
from Table 12-71.8 and its footnotes, and the test checks the Property_List,
each row's read and Network_Type. A second test tells the object 23, then
24, then 23, and checks the rows each time. Until PR 3 a third checks
that `check_fits` refuses 24 for a database holding an SC port, on a
B/IP device too. New presence conditions in `objects/property_metadata.rs`
name the footnotes: hub function (footnote 2), hub binding (3), direct
initiate (4), direct accept (5), direct binding (6), direct connect at
all (7), failed requests (8).

## 5. The status feed

### 5.1 The view

`types/sc_port.rs` defines `ScPortStatus`, `Send + Sync`, with the same
rules as the B/IP views: called under the database guard on every read,
so it answers at once, does no I/O and holds its own lock only for a
copy. It returns plain data defined beside it in `bacnet-types` (no
transport type):

- the hub connector state;
- for the primary and the failover hub, a connection record: state,
  connect and disconnect times (§5.4), the error class and code of the
  last failure and a short detail string;
- the direct connections: URI, state, times, error, peer address, VMAC
  and UUID where known;
- with a hub lent, the hub function connections; with the hub or the
  listener, the failed connection requests.

The object holds an `Arc<dyn ScPortStatus>` lent to it when the port is
published (`publish_sc_port_internal`, beside the B/IP functions in
`objects/database/network_port.rs`), the way the B/IP views are lent. An
SC port published without a view (a test, or a declaration-only port of
a device on another link) answers its live rows with the never-started
values of §5.6.

### 5.2 The recorder

The SC transport keeps a recorder behind a leaf std mutex, written from
the places that already feed `ScObserver` (connect, disconnect, connect
failure, failover, primary restore, give-up) and from the direct pool.
It is a sibling of `ScObserver`, not a subscriber to the `ScEvent`
broadcast: a broadcast reader that falls behind loses events (`Lagged`),
and a status row must not. `LinkHandles.sc` gains the recorder's view so
that the server and the endpoint can lend it when they publish the port.

The recorder's memory is fixed: two hub records, at most one record per
direct connection the pool allows, and a ring for failed requests.

### 5.3 Hub function and direct listener

- **Hub function.** An application that runs its hub on the device's SC
  port lends the `ScHub` to the port profile. The hub keeps its own
  synchronous record of connectors (it has one only behind a tokio mutex
  today) and implements the hub part of the view. Without a lent hub the
  rows are absent (§3.4).
- **Direct listener.** The listener's sessions are already readable
  without waiting (`direct_sessions.rs:39`); the view copies them.
- **Failed connection requests** (Y23). Neither the hub nor the listener
  records a refused peer today: admission keeps counters
  (`ScHubOutcomeCounts`). Both gain a small ring (default 16 entries, at
  least 1, as Y23 asks) keyed by the peer's IP address: a new failure from
  an address already in the ring replaces that entry, otherwise the oldest
  entry goes. Each entry holds the time, the peer address and port, the
  VMAC and UUID if the Connect-Request carried them, and the error class
  and code. Only failures in the BVLC exchange are required; TLS and
  WebSocket failures are recorded too, since they are what an operator
  needs.

### 5.4 Timestamps

The connection records carry BACnetDateTime values in the Device's local
time. The transport has no wall clock and must not get one through
`bacnet-objects`. When the server publishes the port it lends the
recorder a clock function (`Fn() -> Option<(Date, Time)>`, types from
`bacnet-types`) built on the Device's `ClockReader`, and the recorder
stamps each event once, when it happens, so two reads never disagree.

- The recorder reads the clock **before** it takes its own mutex, so a
  slow clock never holds the recorder's lock and the lock order stays
  recorder last.
- The clock function must never take the database guard or any lock the
  request path holds: events are recorded from transport tasks that may
  run while a request holds the guard. The rustdoc of the lending method
  says so, and the server's own clock function reads only the
  `ClockReader` it already holds outside the database.
- Events before publication (the first connect happens during start)
  keep their monotonic instant and are stamped once at publication from
  their age. A Device with no clock gives unspecified date-times, and a
  disconnect that never happened is unspecified too.

### 5.5 Consistency of a multi-row read

Each row's read takes one snapshot of the recorder, so one row is always
consistent with itself (a connection record never mixes two connects).
Two rows read in one ReadPropertyMultiple are two snapshots and may
straddle an event: the connector state may say connected while the
primary record, read a moment earlier, still says connecting. This is
the same guarantee the BBMD rows give, and the alternative (holding the
recorder's lock across a whole request under the database guard) would
let a busy link stall the server. The rustdoc of the view and of the
object say so.

### 5.6 Never started, stopped, disconnected

- **Never started, or published without a view**: connector state
  NO_HUB_CONNECTION; both hub records NOT_CONNECTED with unspecified
  times and no error; empty lists.
- **Stopped**: a stop is recorded as a disconnect like any other, so the
  rows show NO_HUB_CONNECTION and NOT_CONNECTED with the last times. The
  object keeps the lent view until the next start publishes a new one, as
  a B/IP port keeps its views once its lease is gone
  (`objects/network_port/registration.rs:155`).
- **A connection that dropped**: DISCONNECTED_WITH_ERRORS, with the times
  of the last connect and disconnect and the error. **Attempts that never
  connected**: FAILED_TO_CONNECT, with the error of the last attempt. The
  error code comes from `ScDisconnectCause::error_code()`
  (`transport/sc/cause_code.rs:41`), class COMMUNICATION.
- **After an activation the hub refuses**: the same, with the TLS error;
  per "No fallback" (§6.5) the port stays on the activated configuration.

### 5.7 Hostile input in the status rows

A hub, a direct peer or anyone who can open a TCP connection can put
values into these rows: a failure reason, a VMAC, a UUID, an address, and
in one case a string. The recorder stores codes, addresses and
identifiers it parsed itself, and builds the detail string from the cause
(at most 64 characters).

The one string a peer supplies is the **URI of a direct connection we
initiated**: it comes from that peer's Address-Resolution-ACK, which
`parse_ack_uris` checks as wss URIs but bounds only by the message size
(5705 octets). Before such a URI reaches a row it must also fit 256
octets and be printable ASCII; one that does not is shown as an empty
string and counted, and the log line says why (throttled). Every list is
bounded (§5.2, §5.3).

Exposure goes the other way too: any reader of the port learns the
addresses, VMACs and UUIDs of the hub's members and of failed peers. The
standard means them to be readable; the stack has no read policy, so a
site that must hide them can only leave the hub function unlent. The
PICS and the rustdoc say so.

## 6. Writable settings (second phase)

### 6.1 What the standard makes writable

- **Required writable**: the two direct connect enable rows, where present
  (Y18, Y19); the data of the operational and issuer certificate File
  objects (Y24, Y25). Each such write is pending until a ReinitializeDevice
  with ACTIVATE_CHANGES or WARMSTART.
- **Command**, where pending changes are supported, with VALIDATE_CHANGES
  (§3.3). DISCARD_CHANGES and GENERATE_CSR_FILE are optional.
- **Writable only if the device chooses**: the hub URIs, the hub function
  enable and the two binding strings (Y4, Y5, Y14, Y16, Y21); pending in
  the same way when writable.
- **Configurable, not necessarily over BACnet**: the five timers and the
  two accept-URI lists. A builder setting meets that.
- **Never writable through the property**: the three certificate
  references themselves; such a write gets WRITE_ACCESS_DENIED. The
  signing request File's data is read-only too (Y26 says only that an
  outside party reads it).

### 6.2 What we accept

Decided (§10.1): only what the standard requires.

- the direct connect enable rows;
- the operational and issuer certificate File data, through
  AtomicWriteFile and File_Size;
- Command with VALIDATE_CHANGES.

DISCARD_CHANGES, GENERATE_CSR_FILE, the URIs, the hub enable, the
bindings and the timers are not accepted. Without DISCARD_CHANGES a
pending change is undone by writing the activated data back (Changes_Pending
follows a comparison with the activated copy, §6.5) or by a restart,
since pending values are not stored (§6.6).

### 6.3 Who decides: a new policy decision, deny by default

`authorize_mutation` defaults to allow (`server/policy.rs:280`) and no
policy covers ReinitializeDevice, so neither can be what keeps these
changes off. `ServerPolicy` gains:

```rust
/// Whether a peer may change this SC port's connection, trust or exposure
/// settings, or activate such a change. Default: `false`.
fn authorize_sc_port_change(&self, context: &ScPortChangeContext) -> bool {
    false
}
```

`ScPortChangeContext` carries the requester's address, provenance, trust
scope and principal, as the mutation context does, and what is being
changed: the port instance and a kind, one of `DirectInitiate`,
`DirectAccept`, `OperationalCertificate`, `IssuerCertificate(slot)`,
`Command(value)` or `Activate`; for a File, its instance and the size of
the new data. It never carries the data. The decision follows the
existing calling rules (the blocking pool unless `decides_inline`).

It is asked on every path a peer can use (§6.4), after
`authorize_mutation` where that is asked too, and **independently of
it**: a server with no policy, one whose `decides_mutations` is `false`,
and one that allows every mutation (`MutationPolicy::Permissive`) still
refuse these changes until the application overrides the new method. The
rustdoc and the Python stubs say so in their first line, and say that a
grant for a requester without a direct principal trusts whatever relayed
the request (§6.11).

### 6.4 Enforcement at the target: the change token

A decision on the wire path is not enough by itself: objects write on a
peer's behalf too, through the local writer and with no policy
(`command_runs.rs:242-281`). So the rule is enforced where the state
lives.

- **Generic entry points refuse.** The SC port's `write_property` refuses
  every accepted row, and its certificate Files give no writable storage
  (`file_storage_mut` answers none) and refuse every property write.
  Those entry points are what WriteProperty, WritePropertyMultiple,
  AtomicWriteFile, object-made writes, private-transfer handlers and the
  generic local write API all reach.
- **One way in.** A change is made only through `ObjectDatabase` methods
  that take an `ScPortChange` token. The token is built from the port's
  owner lease, the `Arc` the server got when it reserved the port (the
  registration lease of `registration.rs:53-113`), and names exactly one
  change: the port, the kind, the File instance and slot where there is
  one, and the port's change generation when the token was made. The
  database checks the lease with `Arc::ptr_eq` against the port's
  binding, under the write guard. Only the server or endpoint that
  published the port holds the lease; objects, handlers and application
  code that holds the database do not.
- **Recognised again under the guard.** The policy is asked without the
  guard. Under the write guard the database checks that the token's
  target is still what the write touches (the same port, row, File and
  slot, and an unchanged generation) and refuses anything the token does
  not name. Each WritePropertyMultiple element needs its own token, as
  each element gets its own `authorize_mutation` decision today.

Every path that can reach the port or its Files:

| Path | Gate |
|---|---|
| WriteProperty or a WritePropertyMultiple element to an accepted row | the server recognises the target, asks `authorize_mutation` and then `authorize_sc_port_change`, makes the token, and applies it under the guard |
| The same to a certificate reference row (Y24 to Y26) | WRITE_ACCESS_DENIED, always |
| AtomicWriteFile, or File_Size, on the operational or an issuer File | as the first row, kind `OperationalCertificate` or `IssuerCertificate` |
| Any other property of those Files, or any write to the signing request File | refused, always |
| CreateObject of a File at one of the port's instances | refused: the server creates the Files at publication and a start whose instance is already taken refuses |
| DeleteObject of the port or of its Files | refused, always |
| ReinitializeDevice ACTIVATE_CHANGES or WARMSTART with SC changes pending | asks the policy, kind `Activate`, before anything else (§6.5) |
| Command | as a row write, kind `Command(value)` |
| Object-made writes (Command action lists, Channel and WriteGroup, Schedule, Timer) | no token: refused, as each of those objects records a refused write |
| ConfirmedPrivateTransfer and other application handlers | the generic database refuses; what a handler does through the application's own API is the application's choice |
| The generic local write API (Rust, Python) | refused |
| The SC port API (`BACnetServer::sc_port(instance)`, the same in Python): stage, validate, activate | the server makes a token for the application, which owns the device; no policy, but logged and audited (§6.10) |
| Restore from certificate storage at start | the server loads, checks and installs it with its own token before it publishes the port (§6.6) |

### 6.5 Pending changes and activation

The SC port follows the B/IP pattern for pending values: an accepted
write stores a pending value; reads return it; the running connection
keeps the old one; Changes_Pending reads TRUE. Certificate File data
written through AtomicWriteFile is held in the File (reads of the File
return the new data, as Y24 expects), while the port keeps the activated
copy; Changes_Pending is TRUE while any File differs from its activated
copy or an enable row has a pending value.

A ReinitializeDevice with ACTIVATE_CHANGES or WARMSTART, while SC changes
are pending, runs in this order:

1. **Password**, as today (with its throttle). A password alone does not
   activate SC changes: a hub that relays the request sees it, and can
   replay it.
2. **Policy.** `authorize_sc_port_change` with kind `Activate`. Refused:
   SERVICES / SERVICE_REQUEST_DENIED, and nothing activates or restarts,
   on any port.
3. **Checks**, under the guard, through the TLS library only:
   - each pending certificate as VALIDATE_CHANGES checks it (§6.9);
   - the device's own operational certificate, pending or active,
     verifies under the pending issuers;
   - the hub's current chain verifies under the pending issuers. The
     transport keeps the DER chain of the last hub handshake for this
     (today it keeps only a summary, `tls_session.rs:553`), bounded by
     the peer chain limit. A failover hub we are not connected to cannot
     be checked; the log says so.
   - the TLS configuration that would be installed is built, through
     rustls's own builders around the key the running configuration
     already holds (never re-read, copied out or exported), starting from
     the running configuration's settings record so that every other
     setting carries over (the hub name check and key pins of #2855, the
     key exchange and authentication policies of #2872).

   Any failure: PROPERTY / INVALID_CONFIGURATION_DATA, as B/IP's check
   answers, and nothing changes.
4. **The application's handler**, as today.
5. **Save.** The new activated state is staged to certificate storage
   off the guard, as durable writes are (§6.6). Under the guard again, a
   changed generation refuses with DEVICE / CONFIGURATION_IN_PROGRESS; a
   failed save answers an Error. Either way nothing activates, and the
   handler's after-reply work does not run, since it never runs for an
   Error reply.
6. **Swap.** Under the guard, the port's activated copies take the
   pending values and the transport takes the built configuration in one
   atomic replacement. The new configuration has **fresh** resumption
   state: a new client session store, a new server session store and a
   new ticket key, never the old configuration's, so a peer whose issuer
   was removed cannot resume a session made under the old trust.
   Changes_Pending becomes FALSE.
7. **Reply, then reconnect.** The SimpleACK goes out on the connection it
   came in on, which may be the hub connection itself. The hub connection
   and every direct connection are then re-established from the
   after-reply hook (`reinitialize.rs:22-35`), with a fallback: if the
   hook has not run within 2 s (it does not run when the reply could not
   be handed over), a timer does the same, so no connection outlives a
   trust change. The enable rows re-open or seal the direct listener and
   turn discovery on or off at the same point.

**No fallback** (decided, §10.1). If the device cannot reach its hub
after an activation, it stays on the activated configuration, reports
the failure in its connection rows and its log, and keeps retrying under
its reconnect settings. A removed issuer stays removed.

What a refused write or a failed activation leaves: the running
connection, its TLS configuration, the activated copies and the stored
state, unchanged. A refused write leaves no pending value. A failed
activation keeps the pending values, so VALIDATE_CHANGES can say why.

The listener today is sealed one way at stop (`lifecycle.rs:125`), and
discovery has a one-way `disable` (`direct_discovery.rs:470`); turning
either back on at activation is new transport work in PR 3.

### 6.6 Certificate storage

Decided (§10.1): **claim 24 on an SC port requires certificate
storage.** Without it, start refuses claim 24 with a message that names
what is missing, for example: "BACnet/SC port 3: claim 24 needs storage
for the port's certificates; give the server an `ScPortPersistence`, or
claim 23 or lower". Claims 22 and 23 are unaffected.

- **The trait**, in the shape of the other durable configuration
  (`write_config/persistence.rs:241`): `ScPortPersistence: Send + Sync`
  with `load(port) -> Result<Option<ScPortSnapshot>, Error>` and
  `save(port, &ScPortSnapshot) -> Result<(), Error>`, and a file backend
  that replaces one file whole (write, synchronize, rename), so a failed
  save leaves the previous file and a completed one survives a power loss.
  Saves are staged off the database guard (`durable.rs`).
- **What is stored**: a format version, the operational certificate PEM,
  the two issuer PEMs (either may be empty) and the two enable values. It
  is public material: no private key, no signing request (it is rebuilt,
  §6.8), and no pending values (a restart discards them, which 135-2020
  Clause 12.56.13 leaves to the device).
- **The key** is never stored by us and never in a File object; there is
  no key File in the standard either. It stays where the application
  provisioned it (a key file or a key store it reads at start). Since
  GENERATE_CSR_FILE is not supported, the key never changes through this
  object, so the storage never needs it. Key generation on the device
  (#2862) will need a key store; that is its design, and the trait above
  does not take a key.
- **At start**, when storage holds a state, the server checks it as an
  activation does: each certificate decodes, the operational certificate
  matches the provisioned key, and it verifies under the stored issuers.
  A state that fails refuses start, naming the port and the verdict. It
  **never falls back** silently to the builder's certificates. A verdict of
  expired alone is logged and shown in the rows but does not refuse
  start: a certificate expires on its own, and the builder's path does
  not refuse an expired one today either. A re-provisioned key therefore
  needs a matching certificate stored, or the storage cleared, before
  the next start.
- **When storage is empty**, the builder's certificates are the factory
  defaults (AB.7.4.2) and are used as given. Whether a stored state that
  differs from the builder's certificates wins is §10.2 question 1.

### 6.7 Certificate files

- **What the rows hold.** Object identifiers of File objects in the same
  device. The SC profile names their instances (the builders pick
  defaults); the server creates the Files when it publishes the port,
  stream-access with room for 64 KiB each (§7.4), and fills them with the
  active state: the stored one, or the builder's. A start whose instance
  is already taken by another object refuses. A peer can never set a row
  to another File, a path or a URI: the rows are read-only.
- **One certificate per File.** The operational certificate File holds
  the leaf and each issuer File one CA certificate. A File holding more
  than one certificate section, or anything but one, fails validation as
  CERTIFICATE_MALFORMED.
- **Intermediates.** The running identity is a chain, leaf first
  (`material.rs:79-82`), but the operational File holds one certificate.
  At claim 24 the identity is the leaf alone, and a configured chain with
  intermediates is refused at start with its reason: the File could not
  show what the port presents, and under AB.7.4's default checks a peer
  verifies our leaf against its own configured issuers directly, so a
  peer that follows them gains nothing from intermediates. Below 24
  nothing changes. §10.2 question 3.
- **Two issuers at most.** The link takes a CA bundle of any length; the
  rows model two. At claim 24 a bundle of more than two is refused at
  start, since the rows could not show what the port trusts (#2886's
  rule).
- **Issuer slots and rollover.** A slot holds a CA that signs leaves
  directly. The rollover of Clause 19.Y puts a new issuer in the free
  slot, then the new operational certificate, then removes the old
  issuer; the activation check of §6.5 refuses any step that would leave
  our own certificate or the hub's chain unverifiable. A site that filled
  both slots with a root and its issuing intermediate has no free slot,
  and rolls over in two activations: first the root's slot takes the new
  issuing CA (our leaf and the hub's still verify through the
  intermediate, which the TLS library takes as a trust anchor on its
  own), then the new leaf, after which the old intermediate's slot is
  free.
- **A lent hub** (decided, §10.1). A port whose profile lends an `ScHub`
  refuses every certificate change, before the policy is asked, with the
  reason in its log: the hub's own TLS configuration is the
  application's, built through the hub's API, and this object cannot
  change it. The port knows from its profile, which records the lent hub
  (it is how the hub function rows exist). The answer is
  WRITE_ACCESS_DENIED to a property write and FILE_ACCESS_DENIED to
  AtomicWriteFile. §10.2 question 2 asks how the PICS and Read_Only
  describe this.
- **A shorter certificate.** A stream write does not shorten a File, so
  a shorter certificate written over a longer one leaves the old tail,
  which fails validation. A writer sets File_Size to 0 first; the CLI's
  certificate command does.
- **Revocation.** No revocation checking exists
  (`tls_config.rs` documents that CRLs are skipped); CERTIFICATE_REVOKED,
  optional in Y24, is never answered.

### 6.8 The signing request

Decided (§10.1, "Build one from our key"): GENERATE_CSR_FILE is not
supported, so Y26 wants a request present whose subject is unique to the
device. The server builds it at start, and again after an activation
that changes the operational certificate, and serves it read-only.

- **Builder.** rcgen's own request builder
  (`CertificateParams::serialize_request`, rcgen 0.14.10
  `certificate.rs:334`). rcgen cannot load an existing ML-DSA private key
  (its `KeyPair::try_from(&PrivateKeyDer)` takes Ed25519, ECDSA P-256,
  P-384 and P-521 and RSA, `key_pair.rs:527-596`, though it generates
  ML-DSA keys), so the request is signed through rcgen's public
  `SigningKey` trait by a thin adapter over the rustls signing key the
  running configuration already holds: the signature is rustls's own
  signer's, for the scheme that matches the key (ECDSA with SHA-256,
  -384 or -512, Ed25519, RSA PKCS#1 with SHA-256, ML-DSA-44, -65, -87).
  The adapter only passes bytes; it does no cryptography of its own.
- **Refusal.** A key whose signer offers none of those schemes refuses
  claim 24 at start, naming the key type.
- **Subject.** CN from the Device_UUID (unique by the rule 135-2020 gives
  that property), with the active certificate's subject alternative names
  requested, so a CA can reissue the same names.
- **Dependency.** rcgen moves from a dev-dependency to an optional
  dependency of `bacnet-transport` under `sc-tls`; PR 3 runs `cargo deny`
  and the default-features check for it.

### 6.9 Command values

The port carries Command from PR 3, per 135-2020 Clause 12.56.14 as cc
amends it (and as ci amends it again from claim 27):

| Value | Answer |
|---|---|
| VALIDATE_CHANGES | Supported. Runs the checks of §6.5 step 3 on the pending values without activating, writes Command_Validation_Result, and returns Command to IDLE before the reply. Accepted while Changes_Pending is TRUE. |
| IDLE | PROPERTY / VALUE_OUT_OF_RANGE |
| A value that belongs to another network type (RENEW_FD_REGISTRATION, RESTART_SUBORDINATE_DISCOVERY, RENEW_DHCP, DISCONNECT) | PROPERTY / VALUE_OUT_OF_RANGE, as each value's entry asks |
| DISCARD_CHANGES, RESTART_AUTONEGOTIATION, RESTART_PORT, GENERATE_CSR_FILE, proprietary values | PROPERTY / OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED |
| Any write while Command is not IDLE | OBJECT / BUSY; validation finishes under the guard before the reply, so a peer never sees it in practice |

Writes of Command go through `authorize_mutation` and the decision of
§6.3 (kind `Command(value)`), so a peer that cannot change the port
cannot probe its pending state either. NOT_ENABLED (for a command whose
function is configured but switched off) exists only from claim 27 and
none of our values needs it.

The validation uses only the TLS library's own code: the material checks
the configurations are built from (`sc_tls/material.rs`), rustls's
`CertifiedKey::keys_match` around the held key (rustls 0.23.47,
`crypto/signer.rs:190`), and rustls's webpki verifier built from the
pending issuers, run on the pending operational certificate at the
current time. The mapping follows the definitions cc adds to Clause 18.5:

| Verdict | Error (class SECURITY) |
|---|---|
| the certificate does not decode, or the File holds other than one certificate | CERTIFICATE_MALFORMED |
| it does not match the device's private key | UNKNOWN_CERTIFICATE_KEY |
| no configured issuer verifies it | CERTIFICATE_INVALID |
| outside its validity period | CERTIFICATE_EXPIRED |

Every key type the provider loads reports its public half
(`inspection_unit_tests.rs:83`), so `keys_match` answers match or
mismatch; an "unknown" answer would count as a mismatch all the same.
The ML-DSA mode (`ScAuthenticationPolicy`, #2872) takes part: a chain the
active authentication policy would refuse is reported as
CERTIFICATE_INVALID, with the policy named in the detail text. The
hub-chain check of §6.5 is not a Y24 validation; its failure goes into
Command_Validation_Result as CERTIFICATE_INVALID with
Issuer_Certificate_Files as the property.

### 6.10 Audit and logs

- **Decisions.** Every decision of §6.3, allowed or refused, is counted
  per kind and logged through `warn_throttled!` (refusals) or at info
  (allowed changes, which only a granted requester can cause), with the
  port, the kind, the requester's address, its provenance and, when
  present, the principal's fingerprint. Values and file data are never
  logged.
- **Writes.** Audit Reporter objects (Clause 19.6) already record
  WriteProperty and AtomicWriteFile (`server/server/requests/atomic_write_file.rs:18`),
  so the accepted writes are recorded the same way.
- **Activation.** Table 19-5 has no operation for ACTIVATE_CHANGES
  (`reinitialize.rs:469`). An SC activation records a GENERAL operation,
  the table's entry for actions no other row covers, from the requester,
  with a comment naming the port and the SHA-256 of each activated File,
  and the same line goes to the log at info. An activation through the
  application's API records the same from the local device.
- **Tests** in PR 3 check a record and a log line for an allowed write, a
  refused write, an activation and a refused activation.

### 6.11 Threat model

| Actor | Can | Cannot | What holds the line |
|---|---|---|---|
| Peer with write access (the policy allows it) | Turn direct connect on or off; stage a new operational certificate and issuers; activate them, if also allowed `Activate` | Read the private key; point the port at a File, path or URL of its choosing; install a certificate that does not match the device's key; leave the device with no issuer that verifies its own certificate or the hub's chain | Read-only references; the checks of §6.5; the policy's deny default |
| Peer without write access | Read every row, including member and failed-peer addresses | Change anything; probe pending state through Command; activate | Deny by default; the token at the target; refusals change nothing |
| Object acting for a peer (Command, Channel, Schedule, Timer) | Write what its configuration names | Change the SC port or its Files | No token on the object path (§6.4) |
| Hostile hub | See, drop and forge any request it relays, including a ReinitializeDevice password; make the node's hub connection rows show whatever its own behaviour causes | Present a forged principal: hub-relayed requests carry none; activate with a replayed password alone | The `Activate` decision; policies should allow changes only for a verified direct principal, and the rustdoc's example does so; status rows store only bounded values we parsed |
| Unauthenticated network peer | Fill the failed-request ring | Grow it, or put long text in it | Fixed ring, overwrite per address, our own detail strings, bounded URIs |
| Confused operator | Stage a certificate from the wrong CA, remove the issuer in use | Activate a change that would leave the device's own certificate or the hub's chain unverifiable | Validation before activation; the rollover order of §6.7; the T3 tier and person-only Command in the client tools |

**What a granted writer can do.** A peer allowed to write the certificate
Files and to activate can take over the device's trust completely: it
puts its own CA in the free issuer slot, writes an operational
certificate that CA issued for our public key (the signing request
publishes that key), and activates. Every check passes, because the
checks prove consistency, not intent. That is why the decision is deny
by default, is asked again at activation, is logged and audited, and why
the rustdoc tells an application to grant it only to a verified direct
principal it trusts with the device's identity. A grant for hub-relayed
requests trusts the hub with that identity.

## 7. Identity

### 7.1 One helper

Both identity checks (`transport/link/sc.rs:84-107`,
`endpoint/sc.rs:427-453`) call one helper in `bacnet-objects`, beside
`NetworkPortEntry`, that says which declared ports belong to an SC link.
An entry built as an SC port (the SC profile of §4.2) always does, at
every claim. A hand-built entry does when its raw type is SECURE_CONNECT
or 64 and its MAC has six octets. VIRTUAL leaves the set with the type
change of §4.1 and means loopback only. The tests the #2852 comment
lists come with it: a SECURE_CONNECT port with another VMAC (refused),
one with the same VMAC (accepted), and a VIRTUAL port (not compared).

### 7.2 Two candidate ports declared

Decided (§10.1): every declared candidate must agree with the link. Our
builders give one SC entry per link, so two candidates come only from a
hand-built identity; refusing a disagreement there closes the case where
the check passes on one port while the other names another node. With
VIRTUAL out of the set, a loopback beside the SC port is never a
candidate.

### 7.3 Device_UUID (#2975)

135-2020 already requires Device_UUID of a device that supports BACnet/SC
ports (a footnote to Table 12-13), at every claim, and the Device cannot
tell today whether it has one. The SC port object is that fact: when the
database holds an SC port, the Device's row check requires the UUID, and
the UUID the link uses (`ScSettings::device_uuid`) is the one the
identity declares (the endpoint already refuses a mismatch). #2975's
wider place for link facts (MS/TP manager rows, routers) can read the
same registration.

### 7.4 ML-DSA (#2872) and certificate binding (#2981)

- The File objects must hold ML-DSA certificates. One ML-DSA-87
  certificate is about 8 kB in DER (a 2,592-octet public key and a
  4,627-octet signature) and a third more in PEM; #2872 measured whole
  ML-DSA handshakes at 16 to 27 kB. 64 KiB per File is well above Y24's
  floor (the largest certificate plus 1000 octets).
- Changing over to `ml-dsa-required` stays the two-issuer rollover #2872
  shipped; through this object it becomes: stage the ML-DSA issuer in the
  free slot, activate, then an ML-DSA operational certificate for a new
  key. A new key needs key generation on the device or a re-provisioned
  key, both outside this note (#2862).
- The per-port setting for which key algorithm a new signing request
  uses belongs to #2862, with GENERATE_CSR_FILE.
- #2981 (binding the Device UUID to the certificate on direct
  connections) is unaffected: the rows report the UUID a peer claimed,
  marked as claimed in the rustdoc.

## 8. Surfaces

| Surface | PR 1 | PR 2 | PR 3 |
|---|---|---|---|
| Python | `BACnetServer` over SC and `ScEndpoint` register the SC port with its profile (keywords for the three File instances and the accept URIs); `protocol_revision=24` still refused | status rows readable as typed values (`ScHubConnection` and friends) | `sc_port_change_policy` keyword (callable or `"deny_all"`, the default) and `sc_certificate_storage` on the server and endpoint builders; the SC port API (stage, validate, activate); Command and File writes from the client |
| CLI / TUI | `read` shows the new rows; the TUI SC pane shows the port's instance | decoded status rows in `read` and in the SC pane, next to `sc-check`'s own view | an `sc-cert` command with stage, validate and activate steps, person-only (T3); it sets File_Size to 0 before each certificate write and warns when the path to the device goes through a hub |
| MCP | the rows in property reads | decoded status rows | no writes: Command stays outside MCP, and a plan grant never covers a write whose tier comes from the object type |
| PICS | Network Port rows for SC at the claim; claim 24 on SC still refused | the optional status rows listed | the writable rows, the supported command values, the policy default, the storage requirement, and a lent hub's refusal |
| bacnet-ops | none | decoders and labels for the four constructed types and BACnetHealth (raw octets only as a fallback) | the stage-validate-activate flow as a typed client call, for the CLI and Python |

## 9. PR split

| PR | Content | Size | Tests |
|---|---|---|---|
| **0. Type and identity** | The proprietary type 64 below 24 in place of VIRTUAL for SC ports (§4.1); the identity helper (§7.1) used by both checks | S, about 300 lines with tests | The three helper cases of the #2852 comment; two candidates that disagree (refused); a VIRTUAL port not compared; Network_Type 64 at 22 and 23 |
| **1. Rows and claim gating** | The SC profile on `NetworkPortEntry`; the SC port object with the rows of §3.1 and the direct and accept-URI rows of §3.2; claim-aware type and rows (§4.2); the object's refusal of claim 24 (§4.3); presence conditions; `ScPortStatus` with the connector state fed from `ScLinkMonitor::connection_status()`; registration and publication for SC in the server and endpoint; the Files created at publication, refusing every write; the `disconnect_wait` setting; Device_UUID tie (§7.3); Python and PICS of §8 | M-L, about 1,100 lines with tests | Required rows per claim (22, 23, 24) and kind; the claim round trip; claim 24 refused for a database holding an SC port, on an SC and on a B/IP device; the Files hold the link's public PEM and refuse writes; the connector state follows a live link |
| **2. Status feed** | The constructed types and BACnetHealth with their codecs; the recorder (§5.2); timestamps (§5.4); hub and direct records with bounded URIs (§5.7); the failed-request rings in the hub and the listener (§5.3); the lent hub; bacnet-ops decoders | L, about 1,500 lines; can split into 2a (types, recorder, hub and direct records) and 2b (lent hub, failed requests) | Codec round trips against hand-built octets; records across connect, failover, restore and give-up; failed-request overwrite rule; bounds under a flood; an over-long ACK URI shown empty; never-started values; timestamps unspecified without a clock |
| **3. Writable settings** | `authorize_sc_port_change` with its context and kinds (§6.3); the change token and the refusals at the target (§6.4); pending values and the activation order (§6.5); certificate storage (§6.6); File writes, slots and rollover, lent-hub refusal (§6.7); the signing request (§6.8); Command with VALIDATE_CHANGES and Command_Validation_Result (§6.9); audit and logs (§6.10); a re-openable listener and discovery; the SC port API; client commands; the claim-24 conditions of §4.3 in place of the refusal | XL, about 2,500 lines; splits into 3a (policy, token, enable rows, Command), 3b (storage, certificate files, validation, activation) and 3c (signing request, conditions for claim 24, client commands) | Deny by default for every kind, with no policy and with a permissive one; object-made writes refused (Command, Channel, Schedule, Timer); the target re-check refuses a token for another target; refused activation changes nothing on any port; a refused write and a failed activation leave the connection, the Files and the storage unchanged; each validation verdict; the hub-chain refusal; the rollover in both slot layouts; a session from before a trust change is not resumed; the reply arrives before the reconnect; a failed save refuses activation; a stored state that fails its checks refuses start; the start refusals' texts; the signing request verifies for every key type; audit records; claim 24 on SC starts with storage |

Each PR gets the security review #2852 asks for; PR 3's parts by a deep
reviewer. PRs 0 to 2 touch no measured request path. PR 3 does: every
WriteProperty and AtomicWriteFile passes the target test of §6.4, so it
runs `perf-counts.yml` with `aim=none`. The test is one compare on the
object type ahead of anything else, and the SC branch lives in an
`#[inline(never)]` function, after the lessons of #2817 and #2820.

Follow-ups outside this split: GENERATE_CSR_FILE and key generation
(#2862), DISCARD_CHANGES, Current_Health, writable URIs, the cs archive
format in the CLI (#2862), and Command for B/IP and B/IPv6 ports (the
drafted issue of §3.3).

## 10. Decisions and open questions

### 10.1 Decisions

Recorded on #2852 on 2026-12-07.

**Maintainer:**

1. **Certificate storage**: "Require storage for 24". Claim 24 on an SC
   port needs certificate storage, saved in stages like the other durable
   configuration; without it start refuses claim 24 with a message naming
   the missing storage, and certificate writes are refused. Claims 22 and
   23 are unaffected (§6.6).
2. **Unreachable hub after activation**: "No fallback". The device stays
   on the activated configuration and reports the failure; before
   activating it checks its own certificate and that the hub's current
   chain verifies under the new issuers (§6.5).
3. **Signing request**: "Build one from our key", at start, with the
   certificate library's own request builder, served read-only; a key the
   library cannot sign with refuses claim 24 and says why (§6.8).
4. **Lent hub**: "Refuse while a hub is lent". Certificate writes to a
   port with a lent hub are refused with a reason; the application
   changes the hub's certificates through its own API (§6.7).

**Lead:**

5. Network type 64 below claim 24, SECURE_CONNECT from 24 (§4.1).
6. Claim 24 refused for SC until PR 3, the refusal widened to any device
   whose database holds an SC port (§4.3).
7. Disconnect wait: a new setting of 1..300 s, default 1 s (§3.5).
8. Writes accepted: only those the standard requires, Command with
   VALIDATE_CHANGES and Command_Validation_Result among them;
   DISCARD_CHANGES optional and not offered (§6.2).
9. Every declared candidate SC port must agree with the link (§7.2).
10. Every change to the SC port or its Files is refused at the target
    unless it carries a token only the gated wire path or the
    application's own API can make; writes made by objects are refused;
    activation asks the same deny-by-default policy (§6.3 to §6.5).

### 10.2 Still open

Three questions this revision raises. The recommended option is first.

**1. A stored state that differs from the builder's certificates at
start.**

1. *(Recommended)* The stored state wins and the builder's certificates
   are the factory defaults (AB.7.4.2), used only while storage is empty;
   start logs both fingerprints when they differ, and a factory reset is
   the application clearing the storage.
2. Refuse start when they differ, so a re-provisioned builder is never
   silently overridden; the application must clear the storage to take
   new builder certificates.

**2. How a port with a lent hub describes its refused certificate
writes.**

1. *(Recommended)* The Files read Read_Only FALSE and every certificate
   write is refused with the reason, as a policy refusal is: the object
   supports the writes, and a local rule refuses them while the hub is
   lent. The PICS names the rule. Claim 24 is allowed.
2. The Files read Read_Only TRUE and the PICS lists the port as a
   deviation from Y24 and Y25 at claim 24.
3. Refuse claim 24 for a port with a lent hub.

**3. Intermediates in the identity at claim 24.**

1. *(Recommended)* Refuse at start a chain with intermediates at claim 24
   (§6.7). The File shows exactly what the port presents, and SC peers
   that follow AB.7.4's default checks need the leaf's direct issuer in
   their own slots anyway.
2. Keep sending intermediates the File does not show, and say so in the
   PICS. Kinder to sites whose peers build paths, but the rows then do not
   describe the port.

### Notes on the addenda

- Addendum cc's Clause 12.56.14 lets VALIDATE_CHANGES be written while
  changes are pending; ci's rewrite of the same clause (revision 27)
  names only DISCARD_CHANGES there, and its IDLE entry names an error code
  (OUT_OF_RANGE) that 135-2020 does not define where 135-2020 itself says
  VALUE_OUT_OF_RANGE. Both read as possible errata in ci, for the
  maintainer's local errata log. Validating only makes sense while
  something is pending, so the design accepts it then at every claim, and
  answers IDLE with VALUE_OUT_OF_RANGE.

### Not verified

- **Nothing was built.** Sizes in §9 are estimates from the B/IP row work
  (#2191, #1578), not counts.
- **Which connect timeout governs the Connect-Accept wait** when the
  transport's `connect_timeout_ms` and `ScHubDialer::connect_timeout_ms`
  differ was not traced; PR 1 must serve the one that does, or make them
  one setting.
- **rustls's verifier for a dry run.** That a webpki verifier built from
  the pending issuers can check a leaf with no TLS session, which error
  variants it returns for each verdict, and that it takes an
  intermediate alone as a trust anchor (the two-slot rollover of §6.7
  relies on it), was read from rustls 0.23.47 and rustls-webpki 0.103.17
  in outline, not tried.
- **The rcgen adapter.** That rustls's signer for each scheme produces
  the signature X.509 expects for the matching rcgen algorithm (for
  ML-DSA, the pure form with an empty context) was not tried; PR 3's test
  verifies each request's signature with a library verifier.
- **The hub's chain after a resumed handshake.** That rustls hands over
  the hub's certificates for a resumed session as for a full one was not
  checked; if not, the transport keeps the chain from the last full
  handshake.
- **Re-opening the direct listener** after a seal, and re-enabling
  discovery after `disable`, are assumed to be transport work of moderate
  size; the pool's internals were not read.
- **The hub's connector record** for Y17 assumes the hub can keep a
  synchronous copy beside its tokio-mutex state without new lock order
  problems; `sc_hub/sessions.rs` was read only at its API.
- **The public PEM a running link keeps.** That the TLS configuration
  keeps its leaf and CA certificates in a form the server can copy into
  the File objects at publication was not traced (`material.rs:79-82`
  keeps the chain in DER).
- **Removing a registered port** from the database while its lease is
  held is assumed refused, as for B/IP; not traced.
- **The PICS generator's** Network Port rendering, the bacnet-ops
  decoders, the TUI SC pane and the CLI `sc-check` internals were not
  read; §8 says what they should show, not how.
- **The 2020 base text of Clause 12.56** was read only where cc changes
  it, and for Clauses 12.56.13 and 12.56.14.
