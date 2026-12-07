# Design: the BACnet/SC rows of the Network Port object (#2852)

Status: **draft for review** (2026-12-07). Nothing here is built. #2852
asks for a design note and a security review of it before any code
(maintainer, 2026-11-27: BACnet/SC stays secure and resistant to
tampering). Sections 3 to 8 are the design; §9 splits it into PRs; §10
holds the questions for the maintainer, each with a recommendation.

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
and failed-request rows (Table 12-71.8). Today the stack has none of
them, so it refuses a claim past 23 on any SC link
(`types/protocol_revision.rs:78`, `:202-214`).

This note proposes:

- **An SC port object** built from the link, aware of the claim
  (`check_claim` and `tell_claim`, #3005): Network_Type SECURE_CONNECT and
  the SC rows at 24 and later; below 24 the pre-24 type (proprietary,
  recommended in §10 question 1) and no SC rows (§4).
- **A read-only view trait in `bacnet-types`** (`ScPortStatus`), in the
  style of the B/IP views in `types/bip_port.rs`, implemented by a
  recorder in the SC transport that the server lends to the object when it
  publishes the port. Reads never wait on the transport's connection lock
  and the object never holds a transport type (§5).
- **Writes in a second phase, off by default.** A new `ServerPolicy`
  decision whose default is deny, asked after `authorize_mutation`, for
  every write that changes where the port connects, whom it trusts or what
  it accepts; pending values and activation follow the B/IP pattern;
  certificate rows hold only the identifiers of local File objects the
  application created, so no path and no private key ever crosses the
  network (§6).
- **One identity helper** that says which declared ports are this SC
  link's, used by both identity checks (§7).
- **Three PRs**, with the start refusal lifted only by the last, because
  revision 24 requires writable certificate files (§9, §10 question 2).

**Decisions this note builds on.**

| Subject | Decision | By |
|---|---|---|
| SC security | BACnet/SC stays secure and resistant to tampering; design note, then a security review of the note and of each PR | maintainer, 2026-11-27 |
| TLS checks | Use the TLS library's own constructors and verifiers; never write a check of our own beside them | maintainer, 2026-11-23 |
| Hardening | A setting is refused wherever it would otherwise be accepted and then ignored | lead, #2886 |
| API | Greenfield until 1.0: reshape outright, no shims or deprecations | maintainer, 2026-11-13 |
| Ladder | 0.17.0 takes the claim ladder through 24; the whole milestone is the bar | maintainer, 2026-12-05 (#2864) |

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
| Pending writes for B/IP | `objects/network_port/pending.rs`, `objects/database/network_port.rs:314-331` | Reads return the written value while the transport keeps the old one; ReinitializeDevice checks then activates, all or none per port; a failed check answers PROPERTY / INVALID_CONFIGURATION_DATA (`server/server/reinitialize.rs:523-550`). |
| Port registration | `objects/database/network_port.rs:61-185` | One reserved slot per database with a lease; B/IP and B/IPv6 only. Published from `server/network_port_registration.rs` and `endpoint/registered_port.rs`. |
| SC link status | `transport/sc/observability.rs` | `ScObserver` (line 313) keeps a leaf std mutex record; `ScLinkMonitor::connection_status()` is a synchronous snapshot that never waits on the connection lock; `ScEvent` is a broadcast stream of 64 (a slow reader sees `Lagged`). |
| SC timers | `transport/sc/config.rs:44-119`, `transport/sc/reconnect.rs:29-42` | Connect timeout 10 s; heartbeat interval 30 s (checked 3..300 s) and heartbeat timeout 60 s; reconnect 10 s initial, 600 s maximum, 10 retries, or no reconnect at all. All in milliseconds. |
| Disconnect-ACK wait | `transport/sc/websocket.rs:19`, `transport/sc/lifecycle.rs:114-117`, `transport/sc/failover.rs:248` | Fixed at `CLOSE_GRACE`, 1 s (#2520), also capped by a stop's budget. |
| Limits | `transport/sc_limits.rs` | Receive NPDU capacity 1478 (APDU 1476 plus 2); default BVLC limit 5705. |
| Hub | `transport/sc_hub.rs:415`, `transport/sc_hub/sessions.rs:132` | Standalone; not tied to any device's port. `status()` and `sessions()` are async (tokio mutex). Admission outcomes are counters only: no per-peer record of a refused request. |
| Direct accept | `transport/sc_tls/direct_sessions.rs:39` | `DirectListener::sessions()` is synchronous and lists accepted peers. The listener is sealed one way at stop (`transport/sc/lifecycle.rs:125`). |
| Direct initiate | `transport/sc/direct_discovery.rs:364-407`, `transport/sc/address_resolution.rs:54` | `with_direct_discovery`, `with_direct_tls`, `with_advertised_uris` (the URIs this node puts in its Address-Resolution-ACK). |
| TLS material | `transport/sc_tls/material.rs`, `transport/sc_tls/tls_config.rs:163-219` | PEM and DER decoding with a 1 MiB cap; the key and leaf are checked by rustls's `CertifiedKey::from_der`; no expiry or chain check before a handshake. |
| Identity checks | `transport/link/sc.rs:84-107`, `endpoint/sc.rs:427-453` | Both compare the link's VMAC only with declared ports of type VIRTUAL whose MAC has six octets. |
| Policy | `server/policy.rs:280`, `server/mutation.rs:160-230` | `authorize_mutation` defaults to **allow**. Its context carries provenance, a trust scope and, only for a direct SC peer, the peer's verified certificate (`principal`); a request relayed by a hub carries none. No decision covers reads. |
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
| SC_Disconnect_Wait_Timeout (Y9) | Unsigned, seconds | configurable, at least 5..300, 10 suggested | **no source**: the wait is fixed at 1 s (§3.5, §10 question 3) |
| SC_Heartbeat_Timeout (Y10) | Unsigned, seconds | configurable, 3..300, 300 suggested | `heartbeat_interval_ms` (30 s): the idle time after which the initiating node sends Heartbeat-Request. Our `heartbeat_timeout_ms` (60 s) is local disconnect policy and has no row. |
| SC_Hub_Connector_State (Y11) | BACnetSCHubConnectorState | read-only | `ScLinkStatus`: not connected, connected to the primary, connected to the failover |
| Operational_Certificate_File (Y24) | BACnetObjectIdentifier | read-only; the File's data writable | a local File object (§6.5) |
| Issuer_Certificate_Files (Y25) | BACnetARRAY[2] of object identifiers | read-only; each File's data writable | two local File objects (§6.5) |
| Certificate_Signing_Request_File (Y26) | BACnetObjectIdentifier | read-only | a local File object (§6.5) |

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

- **Command** becomes optional, present exactly when the object carries
  out at least one command value, and writable when present (Table 12-71
  as amended, Clause 12.56.14). The SC port carries it only from the
  writable phase (§6.6).
- **Command_Validation_Result** (Y28, BACnetHealth) is present exactly when
  the port supports VALIDATE_CHANGES.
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

Two gaps:

- **Disconnect wait.** The node waits 1 s for a Disconnect-ACK
  (`CLOSE_GRACE`, #2520, so that a peer that never answers cannot hold up
  a stop, a failover or a primary restore). Y9 asks for a setting that can
  be put anywhere in at least 5..300 s. §10 question 3.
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
and SECURE_CONNECT from 24. The stack uses
VIRTUAL (`objects/device_identity/network_port.rs:173`), which is not
what AB.1.8 says for any revision and is shared with loopback ports, the
reason the identity checks and #2975 cannot tell the two apart
(`types/protocol_revision.rs:65-77`). §10 question 1 asks whether the
claims below 24 move to one fixed proprietary value of ours in 64..255;
the recommendation is yes. Either way, SECURE_CONNECT from 24 ends the
ambiguity on the claims that matter from 0.17.

### 4.2 Rows by claim, and `tell_claim`

The SC port object is built from the link's settings (`NetworkPortEntry`
gains an SC profile carrying the VMAC, the URIs, the timers, which
direct functions are configured, whether a hub is lent, and the three
File instances). Its rows depend on the claim the database tells it:

- **Claim 24 and later**: Network_Type SECURE_CONNECT; the rows of §3.1
  and those of §3.2 the profile supports, with Table 12-71.8's codes (that
  table lists Network_Number, its quality and APDU_Length as required,
  where the base table gives them as optional with a footnote).
- **Claims 22 and 23**: the pre-24 network type and today's common rows
  only. The SC property identifiers are revision 24 identifiers, so the
  database's row check (`check_fits`) would refuse them below 24 anyway.

`tell_claim` switches between the two. Nothing the object holds is lost
when the claim is lowered, because every SC row is derived from the link
or from the database's File objects. The one exception is a written
value that waits for activation: `check_claim` refuses a claim change
while Changes_Pending is TRUE, which cannot happen in practice because
`set_protocol_revision` is refused while the database is served and
pending values exist only on a served port. The refusal is there so that
the object never answers for a claim whose rows it would have to drop
with a write still in them.

### 4.3 The start refusal

`check_data_link(DataLink::Sc)` keeps refusing claim 24 until the
writable phase lands (§9 PR 3), because revision 24 requires more than
the rows:

- the data of the referenced certificate File objects must be writable,
  with the write pending until activation (Y24, Y25);
- a port that can initiate or accept direct connections must accept
  writes to its enable rows (Y18, Y19).

PRs 1 and 2 are tested at the object and database level at claim 24;
a served device keeps claiming at most 23 on SC until PR 3 removes
`HIGHEST_WITH_SECURE_CONNECT` and `RevisionError::SecureConnectPort`
outright. §10 question 2 offers the alternative.

### 4.4 Required-rows tests

`objects/network_port/required_rows_tests.rs` gains SC kinds (node only,
direct initiate, direct accept, hub host, and all of them) and the
claims 22, 23 and 24. For each pair the oracle lists the rows and codes
from Table 12-71.8 and its footnotes, and the test checks the Property_List,
each row's read, Network_Type, and that `check_fits` accepts the object
at its claim. A second test builds at 23, moves to 24 with `tell_claim`,
and back, and checks the rows each time. New presence conditions in
`objects/property_metadata.rs` name the footnotes: hub function
(footnote 2), hub binding (3), direct initiate (4), direct accept (5),
direct binding (6), direct connect at all (7), failed requests (8).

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
`bacnet-objects`. Recommended: when the server publishes the port it
lends the recorder a clock function (`Fn() -> Option<(Date, Time)>`,
types from `bacnet-types`) built on the Device's `ClockReader`, and the
recorder stamps each event once, when it happens, so two reads never
disagree. Events before publication (the first connect happens during
start) keep their monotonic instant and are stamped once at publication
from their age. A Device with no clock gives unspecified date-times, and
a disconnect that never happened is unspecified too.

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

### 5.7 Hostile input in the status rows

A hub, a direct peer or anyone who can open a TCP connection can put
values into these rows: a failure reason, a VMAC, a UUID, an address. The
recorder therefore stores codes, addresses and identifiers it parsed
itself, never text a peer sent; the detail string is built by us from
the cause, at most 64 characters. Every list is bounded (§5.2, §5.3).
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
- **Writable only if the device chooses**: the hub URIs, the hub function
  enable and the two binding strings (Y4, Y5, Y14, Y16, Y21); pending in
  the same way when writable.
- **Configurable, not necessarily over BACnet**: the five timers and the
  two accept-URI lists. A builder setting meets that.
- **Never writable through the property**: the three certificate
  references themselves; such a write gets WRITE_ACCESS_DENIED.
- **Command**: writable when present (§6.6).

### 6.2 What we accept

Recommended (§10 question 4): only what the standard requires, plus
Command.

- the direct connect enable rows;
- the certificate File data, through AtomicWriteFile and File_Size;
- Command, with VALIDATE_CHANGES and DISCARD_CHANGES.

URIs, the hub enable, bindings and timers stay read-only rows set by the
application. Re-pointing a fleet at a new hub over the network is a real
use, but together with writable trust anchors it is everything a takeover
needs; it can be added later behind the same policy without a reshape.

### 6.3 A new policy decision, deny by default

`authorize_mutation` defaults to allow (`server/policy.rs:280`), so it
cannot be what keeps these writes off. `ServerPolicy` gains:

```rust
/// Whether a peer may change this SC port's connection, trust or exposure
/// settings. Asked after `authorize_mutation` allowed the same request.
/// Default: `false`.
fn authorize_sc_port_change(&self, context: &ScPortChangeContext) -> bool {
    false
}
```

`ScPortChangeContext` carries the mutation context (provenance, trust
scope, principal) and what is being changed: the port instance; the kind
(`DirectInitiate`, `DirectAccept`, `OperationalCertificate`,
`IssuerCertificate(slot)`, `Command(value)`); and, for a File, its
instance and the size of the new data. It never carries the data. The
decision follows the existing calling rules (the blocking pool unless
`decides_inline`). A server with no policy, one whose
`decides_mutations` is `false`, and one that allows every mutation
(`MutationPolicy::Permissive`) all still refuse these changes unless the
application overrides the new method: the server recognizes the targets
itself, before and apart from `authorize_mutation`. The rustdoc and the
Python stubs say so in their first line.

The server asks it for:

- WriteProperty and each WritePropertyMultiple element that targets one
  of the accepted rows of an SC port;
- AtomicWriteFile, and writes to File_Size, on any File object an SC port
  references;
- DeleteObject of such a File, which is refused outright (a port must
  never lose its trust store to a delete), whatever the policy says.

A refusal changes nothing and is counted. It answers PROPERTY /
WRITE_ACCESS_DENIED to a property write, and SERVICES /
FILE_ACCESS_DENIED to AtomicWriteFile, as the file handler answers a
read-only File today (`server/handlers/file.rs:70`).

### 6.4 Pending changes and activation

The SC port follows the B/IP pattern:

- an accepted write stores a pending value; reads return it; the running
  connection keeps the old one; Changes_Pending reads TRUE;
- certificate File data written through AtomicWriteFile is held in the
  File (reads of the File return the new data, as Y24 expects) while the
  port keeps the activated copy; the database, which knows which Files
  the port references, marks the port pending when one changes;
- `check_network_port_changes` runs the validation of §6.6 on every
  pending SC change and builds the TLS configuration it would install,
  so activation cannot fail on it later; a failure answers
  INVALID_CONFIGURATION_DATA and nothing changes;
- `activate_network_port_changes` hands the port's changes to the
  transport all or none: the enable rows re-open or seal the direct
  listener and turn discovery on or off; a trust or identity change
  builds a new TLS configuration from the new certificates and the
  signing key the running configuration already holds, through
  rustls's own builders and the checks `sc_tls/material.rs` makes for
  the constructors today, and re-establishes the hub connection and
  every direct connection with it, as AB.7.4.1.3 asks. The key is never
  re-read, copied out or exported. The rebuild starts from the running
  configuration's own settings record, which `tls_config.rs` keeps so
  that a rebuild carries every setting (the hub name check and key pins
  of #2855, the key exchange and authentication policies of #2872), and
  changes only the certificates;
- activation needs ReinitializeDevice, which keeps its own password check
  and its `authorize_mutation` decision.

What a refused write or a failed activation leaves: the running
connection, its TLS configuration and the activated File copies,
unchanged. A refused write leaves no pending value. A failed activation
keeps the pending values, so VALIDATE_CHANGES can say why, and
DISCARD_CHANGES can drop them.

The listener today is sealed one way at stop (`lifecycle.rs:125`);
re-opening it on activation is new transport work in PR 3.

### 6.5 Certificate files

- **What the rows hold.** Object identifiers of File objects in the same
  device. The SC profile names their instances (the builders pick
  defaults); when the server publishes the port it creates those Files,
  stream-access with room for 64 KiB each (§7.4), and fills them with
  the public PEM the link was built from: the leaf certificate, the one
  or two CA certificates, and the signing request if the application
  gave one. A peer can never set a row to another File, a path or a URI:
  the rows are read-only.
- **Two issuers at most.** The link takes a CA bundle of any length; the
  rows model two issuer certificates. At claim 24 a bundle of more than
  two is refused at start, since the rows could not show what the port
  trusts (#2886's rule). Below 24 nothing changes.
- **What the Files hold.** Public PEM only: the operational certificate,
  up to two issuer certificates, and a signing request. The private key
  never enters a File object, is never readable over the network, and is
  never accepted from it (AB.7.4.1.3). An operational certificate written
  over the network must match the key the device already holds, checked
  by rustls's `CertifiedKey::keys_match` around the key the running
  configuration holds (rustls 0.23.47, `crypto/signer.rs:190`). rustls's
  own `from_der`, which the constructors use today, lets a key whose
  public half it cannot read pass as "unknown"; for a certificate that
  came over the network that answer counts as a mismatch.
- **Before the writable phase**, the Files are Read_Only TRUE and written
  only by the application. From PR 3 they are Read_Only FALSE, and every
  write still needs the policy of §6.3.
- **The signing request.** Without GENERATE_CSR_FILE, Y26 still wants
  the request present with a subject unique to the device. The
  application supplies it with the key at provisioning (the fixed-request
  procedure of Clause 19.Y.3.2); without one, the File is empty
  (File_Size 0) and the PICS says certificate replacement is not
  available.
- **Issuer rollover.** Two issuer slots allow the rollover of
  Clause 19.Y: a new issuer goes into the free slot first, the
  operational certificate follows, the old issuer leaves last. The check
  refuses an activation that would leave the active or pending operational
  certificate unverifiable by every configured issuer: that is the change
  that would cut the device off for good.
- **Revocation.** No revocation checking exists
  (`tls_config.rs` documents that CRLs are skipped); CERTIFICATE_REVOKED,
  optional in Y24, is never answered.

### 6.6 Command values

The port carries Command from PR 3, per Clause 12.56.14 as cc amends it
(and as ci amends it again from claim 27):

| Value | Answer |
|---|---|
| VALIDATE_CHANGES | Supported. Runs the checks below on the pending values and writes Command_Validation_Result; Command returns to IDLE when done. Accepted while Changes_Pending is TRUE. |
| DISCARD_CHANGES | Supported. Drops pending values and restores the File objects' data to the activated copies. |
| GENERATE_CSR_FILE | OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED until #2862 builds key generation on the device. |
| Every other value | OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED. |

Writes of Command go through `authorize_mutation` and the decision of
§6.3 (kind `Command(value)`), so a peer that cannot change the port
cannot discard or probe its pending state either. NOT_ENABLED (for a
command whose function is configured but switched off) exists only from
claim 27; below that the answer is OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED.

The validation uses only the TLS library's own code: the material checks
the configurations are built from (`sc_tls/material.rs`), and rustls's
webpki verifier built from the pending issuers, run on the pending
operational certificate at the current time. The mapping:

| Verdict | Error (class SECURITY) |
|---|---|
| the certificate does not decode | CERTIFICATE_MALFORMED |
| it does not match the device's private key | UNKNOWN_CERTIFICATE_KEY |
| no configured issuer verifies it | CERTIFICATE_INVALID |
| outside its validity period | CERTIFICATE_EXPIRED |

The ML-DSA mode (`ScAuthenticationPolicy`, #2872) takes part: a chain the
active authentication policy would refuse is reported as
CERTIFICATE_INVALID, with the policy named in the detail text.

### 6.7 Audit

- Every decision of §6.3, allowed or refused, is logged at info with the
  port, the kind, the requester's address and, when present, the
  principal's fingerprint, and counted per kind. Values and file data are
  never logged.
- Audit Reporter objects (Clause 19.6) already record writes and
  ReinitializeDevice where configured; the new writes are ordinary
  WriteProperty and AtomicWriteFile requests, so they are recorded the
  same way. Activation and DISCARD_CHANGES record what changed: which
  rows, and the SHA-256 of each File's new data.
- PR 3's tests check a record for an allowed write, a refused write and
  an activation.

### 6.8 Threat model

| Actor | Can | Cannot | What holds the line |
|---|---|---|---|
| Peer with write access (the policy allows it) | Turn direct connect on or off; stage a new operational certificate and issuers; activate with the ReinitializeDevice password | Read the private key; point the port at a File, path or URL of its choosing; install a certificate that does not match the device's key; leave the device with no issuer that verifies its certificate | Read-only references; the key match and issuer checks at validation and activation; activation needs ReinitializeDevice |
| Peer without write access | Read every row, including member and failed-peer addresses | Change anything; probe pending state through Command | Deny by default; refusals change nothing |
| Hostile hub | See, drop and forge any request it relays, including a ReinitializeDevice password sent through it; make the node's hub connection rows show whatever its own behaviour causes | Present a forged principal: hub-relayed requests carry none | Policies should allow port changes only for a verified direct principal, and the rustdoc's example does so; status rows store only values we parsed, bounded |
| Unauthenticated network peer | Fill the failed-request ring | Grow it, or put its own text in it | Fixed ring, overwrite per address, our own detail strings |
| Confused operator | Stage a certificate from the wrong CA, remove the issuer in use, disable the only path in | Activate a certificate the issuers cannot verify; activate without seeing VALIDATE_CHANGES's answer to the same checks | Validation before activation; the rollover order of §6.5; the T3 tier and person-only Command in the client tools |

One risk stays and is documented: a policy that allows these changes for
a hub-relayed requester trusts the hub with the device's identity. The
`ScPortChangeContext` rustdoc says so, and the decision log of §6.7
records each allowed change's provenance, so an audit can find the
relayed ones.

## 7. Identity

### 7.1 One helper

Both identity checks (`transport/link/sc.rs:84-107`,
`endpoint/sc.rs:427-453`) call one helper in `bacnet-objects`, beside
`NetworkPortEntry`, that says which declared ports belong to an SC link.
An entry built as an SC port (the SC profile of §4.2) always does, at
every claim. A hand-built entry does when its raw type is SECURE_CONNECT
or our pre-24 SC value and its MAC has six octets. VIRTUAL stays in that
set only while SC ports are declared as VIRTUAL (§10 question 1, option
2); with a proprietary pre-24 value, VIRTUAL means loopback only and
leaves the set. The tests the #2852 comment lists come with it: a
SECURE_CONNECT port with another VMAC (refused), one with the same VMAC
(accepted), and a VIRTUAL port (as the answer to question 1 says).

### 7.2 Two candidate ports declared

Our builders give one SC entry per link, so two candidates come only from
a hand-built identity, or, while VIRTUAL stays in the set, from a
loopback or other virtual port with a 6-octet MAC beside the SC port.

Recommended (§10 question 5): every candidate must agree with the link.
That closes the case where the check passes on one port while the other
names another node. Its cost falls only on the VIRTUAL case: a device
with a real virtual port beside its SC port would be refused until that
port gets another MAC length or type, which is one more reason for
question 1's first option.

### 7.3 Device_UUID (#2975)

From revision 24 a device with an SC port must serve Device_UUID, and
the Device cannot tell today whether it has one. The SC port object is
that fact: when the database holds a published SC port, the Device's
row check requires the UUID, and the UUID the link uses
(`ScSettings::device_uuid`) is the one the identity declares (the
endpoint already refuses a mismatch). #2975's wider place for link facts
(MS/TP manager rows, routers) can read the same registration.

### 7.4 ML-DSA (#2872) and certificate binding (#2981)

- The File objects must hold ML-DSA certificates. One ML-DSA-87
  certificate is about 8 kB in DER (a 2,592-octet public key and a
  4,627-octet signature) and a third more in PEM; #2872 measured whole
  ML-DSA handshakes at 16 to 27 kB. 64 KiB per File is well above Y24's
  floor (the largest certificate plus 1000 octets).
- Changing over to `ml-dsa-required` stays the two-issuer rollover #2872
  shipped; through this object it becomes: stage the ML-DSA issuer in the
  free slot, then an ML-DSA operational certificate, validate, activate,
  then remove the old issuer.
- The per-port setting for which key algorithm a new signing request
  uses belongs to #2862, with GENERATE_CSR_FILE.
- #2981 (binding the Device UUID to the certificate on direct
  connections) is unaffected: the rows report the UUID a peer claimed,
  marked as claimed in the rustdoc.

## 8. Surfaces

| Surface | PR 1 | PR 2 | PR 3 |
|---|---|---|---|
| Python | `BACnetServer` over SC and `ScEndpoint` register the SC port with its profile (keywords for the three File instances and the accept URIs); `protocol_revision=24` still refused on SC | status rows readable as typed values (`ScHubConnection` and friends) | `sc_port_change_policy` keyword (callable or `"deny_all"`, the default) on the server and endpoint builders; Command and the File writes from the client |
| CLI / TUI | `read` shows the new rows; the TUI SC pane shows the port's instance | decoded status rows in `read` and in the SC pane, next to `sc-check`'s own view | an `sc-cert` command with stage, validate, activate and discard steps, person-only (T3), warning when the path to the device goes through a hub |
| MCP | the rows in property reads | decoded status rows | no writes: Command stays outside MCP, and a plan grant never covers a write whose tier comes from the object type |
| PICS | Network Port rows for SC at the claim; claim 24 on SC still refused | the optional status rows listed | the writable rows, the supported command values, the policy default, and whether certificate replacement is available |
| bacnet-ops | — | decoders and labels for the four constructed types (raw octets only as a fallback) | the stage-validate-activate flow as a typed client call, for the CLI and Python |

## 9. PR split

| PR | Content | Size | Tests |
|---|---|---|---|
| **1. Rows and claim gating** | The identity helper (§7.1); the SC profile on `NetworkPortEntry`; the SC port object with the rows of §3.1 and the direct and accept-URI rows of §3.2; claim-aware type and rows (§4); presence conditions; `ScPortStatus` with the connector state fed from `ScLinkMonitor::connection_status()`; registration and publication for SC in the server and endpoint; certificate File objects created and filled at publication (Read_Only TRUE); at 24, whole-second timers and at most two CAs; Device_UUID tie (§7.3); Python and PICS of §8 | M-L, about 1,200 lines with tests | Required rows per claim (22, 23, 24) and kind; `tell_claim` round trip; Network_Type per claim; identity helper cases; the Files hold the link's public PEM and refuse writes; start still refuses 24 on SC; the connector state follows a live link |
| **2. Status feed** | The constructed types and their codecs in `bacnet-types` and `bacnet-encoding`; the recorder (§5.2); timestamps (§5.4); hub and direct records; the failed-request rings in the hub and the listener (§5.3); the lent hub; bacnet-ops decoders | L, about 1,500 lines; can split into 2a (types, recorder, hub and direct records) and 2b (lent hub, failed requests) | Codec round trips against hand-built octets; records across connect, failover, restore and give-up; failed-request overwrite rule; bounds under a flood; never-started values; timestamps unspecified without a clock |
| **3. Writable settings** | `authorize_sc_port_change` and its context (§6.3); pending values and activation (§6.4); File writes, rollover check and DeleteObject refusal (§6.5); Command with VALIDATE_CHANGES and DISCARD_CHANGES, Command_Validation_Result (§6.6); audit (§6.7); a re-openable direct listener; client commands; removal of `HIGHEST_WITH_SECURE_CONNECT` | L, about 1,800 lines; can split into 3a (policy, enable rows, Command) and 3b (certificate files, validation, removal of the refusal) | Deny by default for every kind; a refused write leaves the connection and Files unchanged; a failed activation leaves the connection unchanged; each validation verdict; rollover refusal; DISCARD restores the Files; audit records for allowed, refused and activated changes; claim 24 on SC starts |

Each PR gets the security review #2852 asks for; PR 3 by a deep
reviewer. PRs 1 and 2 touch no measured request path. PR 3 does: every
WriteProperty and AtomicWriteFile passes the target test of §6.3, so it
runs `perf-counts.yml` with `aim=none`. The test is one compare on the
object type ahead of anything else, and the SC branch lives in an
`#[inline(never)]` function, after the lessons of #2817 and #2820.

Follow-ups outside this split: GENERATE_CSR_FILE and key generation
(#2862), Current_Health, writable URIs if §10 question 4 is answered that
way later, and the cs archive format in the CLI (#2862).

## 10. Open questions

Five questions for the maintainer. The recommended option is first.

**1. The network type of an SC port below claim 24.** AB.1.8 wants a
proprietary type for revisions 17 to 23; we declare VIRTUAL.

1. *(Recommended)* One fixed proprietary value of ours (64) below 24,
   SECURE_CONNECT from 24. Follows AB.1.8, and our own checks and #2975
   can tell an SC port from a loopback at every claim.
2. Keep VIRTUAL below 24. No change for existing readers of claim 22 and
   23 devices, but it stays outside AB.1.8 and ambiguous with loopback.

**2. When SC may claim 24.** Revision 24 needs writable certificate File
data and, on direct-capable ports, writable enable rows (§4.3).

1. *(Recommended)* Keep refusing claim 24 on SC until PR 3; the writes
   then exist and are refused by default by the policy, which is an
   access decision and not a missing function.
2. Lift the refusal with PR 1 and list the read-only certificate Files
   and enable rows as a deviation in the PICS until PR 3.

**3. The disconnect wait.** Y9 asks for a setting covering at least
5..300 s; the node waits a fixed 1 s.

1. *(Recommended)* A new `disconnect_wait` setting on the SC link specs,
   1..300 s, default 1 s (today's behaviour, chosen in #2520 so that a
   silent peer cannot stall a failover or a stop; a stop's own budget
   still caps it). The row shows it.
2. The same setting with the standard's suggested 10 s as its default.
   Closer to the suggestion; a failover or primary restore may wait 10 s
   on a peer that never answers.

**4. Which writes PR 3 accepts.**

1. *(Recommended)* Only those the standard requires (the direct connect
   enable rows and the certificate File data) plus Command.
2. Also the hub URIs and the hub function enable, behind the same
   policy, so a fleet can be moved to a new hub over the network.

**5. Two candidate SC ports declared** (for example VIRTUAL and
SECURE_CONNECT, §7.2).

1. *(Recommended)* Every candidate must agree with the link. Closes the
   case of one port passing while the other names another node; while
   VIRTUAL stays a candidate, a device with a real virtual port beside
   its SC port is refused until that port changes.
2. Either may agree. Accepts that device, and also accepts an identity
   whose SECURE_CONNECT port names another node.

### Notes on the addenda

- Addendum cc's Clause 12.56.14 lets VALIDATE_CHANGES be written while
  changes are pending; ci's rewrite of the same clause (revision 27)
  names only DISCARD_CHANGES there. Validating only makes sense while
  something is pending, so the design accepts it then at every claim.
- In cc's validation table for Y24 the error codes read as shifted by one
  row against their descriptions; the mapping in §6.6 follows the
  definitions cc adds to Clause 18.5.

### Not verified

- **Nothing was built.** Sizes in §9 are estimates from the B/IP row work
  (#2191, #1578), not counts.
- **Which connect timeout governs the Connect-Accept wait** when the
  transport's `connect_timeout_ms` and `ScHubDialer::connect_timeout_ms`
  differ was not traced; PR 1 must serve the one that does, or make them
  one setting.
- **rustls's verifier for a dry run.** That a webpki client verifier
  built from the pending issuers can check a leaf with no TLS session, and
  which error variants it returns for each verdict, was read from rustls
  0.23.47 and rustls-webpki 0.103.17 sources in outline, not tried.
- **Re-opening the direct listener** after a seal, and turning discovery
  off on a running node, are assumed to be transport work of moderate
  size; the pool's internals were not read.
- **The hub's connector record** for Y17 assumes the hub can keep a
  synchronous copy beside its tokio-mutex state without new lock order
  problems; `sc_hub/sessions.rs` was read only at its API.
- **`keys_match` for every key we load.** Whether the aws-lc-rs signing
  keys behind our configurations (ML-DSA included) report their public
  half, so that `keys_match` never answers "unknown" for them, was not
  checked; §6.5 refuses on "unknown" either way.
- **The public PEM a running link keeps.** That the TLS configuration
  keeps its leaf and CA certificates in a form the server can copy into
  the File objects at publication was not traced (`sc_tls/inspection.rs`
  suggests it).
- **Device_UUID with an SC port** at revision 24 is taken from #2975,
  not re-read in the standard.
- **The PICS generator's** Network Port rendering, the bacnet-ops
  decoders, the TUI SC pane and the CLI `sc-check` internals were not
  read; §8 says what they should show, not how.
- **Audit Reporter coverage** of AtomicWriteFile was assumed from its
  coverage of confirmed services in general, not traced.
- **The 2020 base text of Clause 12.56** was read only where cc changes
  it.
