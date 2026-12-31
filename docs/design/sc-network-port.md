# Design: the BACnet/SC rows of the Network Port object (#2852)

Status: **revised after a second security review** (2026-12-07), and
built through PR 3c, part 2a (§6.21): a BACnet/SC device can claim
revision 24. The text below keeps the design as it was reviewed; the "As
built" notes say where the code differs. #2852 asked for a design note and a security review
of it before any code (maintainer, 2026-11-27: BACnet/SC stays secure and
resistant to tampering). Two independent security reviews have read it;
this revision answers the second, mainly the activation order (§6.4,
§6.5), and writes in the decisions the maintainer and the lead took
(§10, recorded on #2852). Sections 3 to 8 are the design; §9 splits it
into PRs; §10 lists the decisions. No question is open.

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
| This note | Fourteen decisions on the drafts' questions and reviews (§10.1) | maintainer and lead, 2026-12-07 |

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
  claim 24 on dev today with no Command. That gap is outside this note and
  tracked in #3014.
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
- **No reconnect.** Below claim 24 a link may run with `reconnect: None`.
  From 24 the start refuses a link that does not reconnect (§6.21): an
  activated change runs on the connection made after it, so on such a
  link it would end the device's connection for good. The rows then
  always show what the link uses.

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
SECURE_CONNECT. SC ports are built with `new_sc`, no longer with
`new_non_bip` and VIRTUAL; VIRTUAL, the type of a virtual network
(Clause H.2), is then left to the stack's loopback ports. This lands
first, with the identity helper (§9, PR 0).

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
whose rows it would have to drop with a write still in them. It was
not built, for that reason: no call can reach it (§6.21).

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

As built (PR 3c, part 2a): all five, with the refusals a link that can't
carry out an activation needs beside them (§6.21).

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

As built (PR 1):

- The entry's SC profile (`ScPortProfile`) carries only the four
  certificate File instances. Everything else a row shows (hub URIs,
  timers, limits, direct functions, accept URIs, the connector state and
  the VMAC) comes from the link through a lent view, `ScPortStatus` in
  `bacnet-types`, which `ScLinkMonitor` implements and every SC transport
  hands out (`TransportPort::sc_port_status`). The settings are copied
  into the observer when the transport starts; the state and the VMAC are
  read live. One source serves every builder, the generic server over a
  hand-made transport included.
- `tell_claim` refuses what `check_claim` refuses, so the claim token
  alone can't reach 24; the tests of the rows at 24 use test-only hooks
  (`claim_for_tests`, `claim_past_sc_refusal_for_tests`).
- The tests are in `network_port/sc_rows_tests.rs` and
  `database/sc_port_tests.rs`, with four kinds (node only, initiate,
  accept, both); the hub host kind comes with the lent hub (PR 2), and so
  do the conditions of footnotes 2, 3 and 6 to 8. PR 1 adds the direct
  initiate and accept conditions and one for Table 12-13's Device_UUID
  footnote.
- The running link keeps no certificate in PEM form (the CA store keeps
  anchors, not DER, and the transport has no PEM encoder), so publication
  takes the PEMs it is given; the server and the endpoint give none yet.
  The Files exist only at 24, which PR 1 still refuses.
- `ScHubDialer` sets the transport's connect timeout to its own, so one
  value governs the dial and the Connect-Accept wait, and the row serves
  it. MAC_Address reads the VMAC of the link's latest connection at every
  claim, so a VMAC drawn after a duplicate refusal shows.
- The disconnect wait is capped at stop by the transport's two-second stop
  budget, and a retired outbound direct connection's worker now waits for
  it too. A send that gives up a direct dial (a peer that answers as
  another node, or one the pool can't take) still waits at most the close
  grace, since no stop budget bounds that path and the send holds a dial
  and a socket permit; a dialled URI that answers as another node now
  backs off as a failed dial does, and both such URIs back off before
  the goodbye, so sends during it go by the hub while the delay lasts; the
  delay then counts again from the goodbye's end, so a sender that waits
  for each reply doesn't redial. A goodbye longer than the delay (a peer
  that never answers) still leaves its end open to a concurrent send, whose
  failed dial lengthens the delay. A send dials each URI of an
  Address-Resolution-ACK once, however often the ACK names it.
  Accepted direct connections keep the close grace.
- Three surfaces of §8 differ from the plan. The TUI SC pane shows no
  port instance: the TUI's client runs no local device, so it has no
  Network Port to name. Python takes no accept-URI keyword: the rows come
  from the link's view, and a Python node runs no direct listener (the
  #2886 rule), so there is nothing for the keyword to set. A Python
  server registers its SC port through `add_sc_network_port`, opt-in as
  `add_bip_network_port` is, rather than on its own.
- The database judges a Network Port's Network_Type, and for an SC type
  its MAC, when it comes in (add, adapter hook) and when the claim changes,
  there before any object is told the claim: an SC port at 24 or later is
  refused whatever its own `check_claim` answers. Only those claim checks
  skip the port below 24; with a Device held, every add, removal or
  adaptation of a Network Port or Device reads each port's Network_Type
  at any claim, to tell the Device whether Device_UUID is required. The Device is told through its authority, which a wrapper
  passes on. An application's port whose Network_Type changes after it is
  added is noticed by neither until one of those events.

As built (PR 2a, the status feed of §5 without the lent hub):

- PR 2 is split. 2a has the types and codecs, the recorder, its dates and
  the rows Y12, Y13 and Y22. 2b has the lent hub and the hub host kind
  (Y14, Y15, Y17), the failed-request rings (Y23) and the decoders of
  `bacnet-ops`; the typed values of the Python surface wait for those.
- All five constructed types of the addendum's Clause 21 additions are
  defined and have codecs now (`types/constructed/sc_port.rs`,
  `encoding/constructed/sc_port.rs`), the hub function connection, the
  failed request and BACnetHealth included, though no row serves those
  three yet.
- The recorder (`transport/sc/port_records.rs`) is not a field of
  `LinkHandles`. `ScObserver` owns it and feeds it from its own entry
  points, so no caller can record an event and forget the row, and the
  view PR 1 lends (`ScLinkMonitor`) reads it. The direct membership
  registry holds the same recorder and tells it of each member it
  establishes and of each end, which covers dialled and accepted
  connections alike; §5.3's copy of the listener's sessions is not needed
  for Y22. Nothing is recorded per frame.
- `ScPortStatus` gains `hub_connection`, `direct_connections` and
  `lend_clock`, each with a default (never connected, none, dropped), so
  a view written for PR 1 still builds.
- The clock function takes an age (`Fn(Duration) -> Option<(Date,
  Time)>`), not §5.4's `Fn()`: an event from before publication is dated
  by asking the clock what the local time was that long ago, which the
  recorder could not work out itself without calendar arithmetic. The
  subtraction is plain local time, so a zone or daylight-saving change in
  between is not undone. A database with no clock lends none, and the
  early events stay waiting for a later publication's.
- An event reads the clock under the clock's own leaf mutex and then
  takes the records' mutex, so a clock lent while an event is recorded
  cannot leave that event undated; a row's read takes only the records'
  mutex.
- A cause with no Annex AB.7.5 code (`error_code()` gives `None`: a
  timeout of ours, a WebSocket or TLS failure, an unexpected reply) reads
  COMMUNICATION / TIMEOUT when a wait ran out and COMMUNICATION / OTHER
  when not, since a record in an error state has to carry an error. The
  details are built from the cause's kind and numbers and never from the
  text of `ScDisconnectCause::Other`, which may hold a peer's words.
- A start that fails before its first connection resets the records
  (#3027: such a start keeps nothing), so its FAILED_TO_CONNECT is not
  shown; a port is not published for a start that failed anyway. A
  restart that fails resets them too, and so loses the earlier run's
  times, as #3027 has it lose the rest of that run. When
  the primary is restored the failover hub's record ends as
  NOT_CONNECTED, though no event says it disconnected.
- Direct records are keyed by the peer and by who dialled. The list has
  room for every connection the link may hold at once (the pool's 16 and
  the listener's configured cap, told to the recorder when the listener
  starts) and 16 more for those that ended or never connected, so its
  size follows the operator's configuration and never what peers do. A
  full list gives up the record that ended longest ago for a new one
  (the list is in the order of each record's last event); a live
  connection's record is never given up, and a failure that arrives
  while at least as many connections are up as the list holds is not
  recorded. A record that ends moves to the list's last place, so Y22's
  order changes at an end: a client reading the array by index across
  one can skip or repeat a record. A record is not replaced by
  one of an earlier connection to the same peer (generations only grow),
  nor a live one by a failed dial. A failed dial's record names the URI
  and no peer, since none confirmed who it was. The count of records
  kept with an empty URI is `ScLinkMonitor::direct_uris_not_shown`.
- A queued send the socket refuses, or that runs out of time, ends a
  dialled connection's record with an error, as it does an accepted
  one's. The worker still tries its goodbye afterwards, as before: the
  write may have reached the peer (`direct_send_disposition_tests` pins
  the Disconnect-Request).
- The object applies the bounds again when it serves a record
  (`network_port/sc_records.rs`): the view is a trait, and another link's
  implementation is not ours to trust. It serves at most 1024 direct
  records (`MAX_DIRECT_CONNECTIONS_SERVED`): the recorder's capacity is
  clamped to that, so a churn of peers can't push a live record out of
  what is served, and a longer list (more connections up than that, or
  another view's) is cut with CONNECTED records served first and then
  the latest others. Past 1024 live records the object serves the first
  1024 of them in list order, the longest-standing, and the newest are
  not shown. It leaves out a peer's host name longer than 255
  octets or not printable. With every string bounded no record can fail
  to encode; one that did would be left out, not fail the read.
- `set_clock_reader` lends the new reader to every published SC port's
  link again, so a device core that lends a new copy of its clock after
  a time synchronization (`DeviceClock::lend`) is followed without a
  change to the device core, and a reader first bound after publication
  dates the events recorded before it. Binding no reader lends the links
  a clock with no date, so their new records read unspecified as the
  database's own times do. The rule is uniform: an event the link has no
  date for (no clock yet, or one with no date to give) keeps its instant
  and is dated from its age by the next clock lent that has a date. The
  database holds no extra field for
  this (`Node<BipTransport>`'s pinned size is unchanged).
- One enum names a hub: `ScActiveHub` now lives in
  `bacnet_types::sc_port`, and the transport re-exports it at its old
  path. One constant is the unspecified date and time:
  `bacnet_types::constructed::UNSPECIFIED_DATE_TIME`, which the objects
  crate uses in place of its own.
- For 2b: the decoders of a single value (`decode_sc_hub_connection`,
  `decode_health` and the other three) return the value and the offset
  past it and do not refuse trailing octets, so a caller that holds one
  whole value, as the `bacnet-ops` decoders will, must check the offset
  reached the end. The list decoders already do.
- Y22's footnote 7 is one new presence condition (`ScDirectConnect`);
  Y12 and Y13 are optional rows with no condition, served by every SC
  port.

As built (PR 2b, the lent hub and the failed requests; the surfaces of §8
are left to a PR 2c):

- The hub is lent through the port's declaration, as §5.3 says:
  `ScHub::port_status()` gives the hub's view (`ScHubFunctionStatus` in
  `bacnet-types`, beside `ScPortStatus`), and
  `ScPortProfile::with_hub_function(ScHubFunction::new(view))` puts it
  on the entry. No server, endpoint or node builder changed: the profile
  already travels with `NetworkPortEntry`. The view holds the hub's
  recorder and not the hub, so it stays readable after the hub stops and
  keeps no socket or task alive. A port with a lent hub serves Y14, Y15
  and Y17; one with none serves none of them. Python cannot lend a hub
  yet (PR 2c).
- Y14 (SC_Hub_Function_Enable) is read-only and reads whether the hub's
  accept loop runs: true from `ScHub::start` until the loop ends, by
  `stop`, a drop or a fault. Y15 is the URIs the application gives the
  declaration (`ScHubFunction::with_accept_uris`), for a reader's
  information only; `ScPortProfile::check` refuses more than 16, and one
  a row can't show (longer than 256 octets, not printable ASCII, or with
  an `@`). The hub knows the address it bound, not the name its clients
  dial, so it can't supply them itself.
- Y17: the hub keeps one record for each registered client, made under
  the registry's lock when the client is registered and ended by a token
  the client's registry entry owns, so every path that takes a client
  out of the registry ends its record (the pattern of the hub's session
  entries). An end is in order (NOT_CONNECTED) unless the heartbeat
  retired the client (no Heartbeat-ACK in time: COMMUNICATION / TIMEOUT;
  a Heartbeat-Request that could not be sent: COMMUNICATION / OTHER; the
  hub's own generation counter exhausted: DEVICE / INTERNAL_ERROR) or the
  serving task ended on a fault (a receive error, a frame that is not
  binary, a second Connect-Request: COMMUNICATION / OTHER). The details
  are fixed words of ours. A record is keyed by device UUID: a device
  that connects again takes its earlier record's place.
- Y17's bound. A connection that is up always has a record, never given
  up for another, so the list can be as long as the hub's `max_clients`,
  which has no upper limit. Records of connections that ended are kept
  only while the list is shorter than its target: `max_clients` and 16,
  or the 1,024 a port serves (`MAX_HUB_FUNCTION_CONNECTIONS_SERVED`),
  whichever is less. The list therefore never holds more than
  `max_clients` and 16 records, and the room for ended ones shrinks to
  nothing as live ones fill the target; the records that ended longest
  ago go first, at a connection and at an end alike. A hub configured
  for more than 1,024 clients, with more than that connected, keeps a
  record for each and none that ended, and its port serves the first
  1,024 of them in list order, the longest-connected (2a's rule for the
  direct records: CONNECTED first, then the latest others). A stop ends
  every live record in one pass, in place. A row's read copies the list
  under the records' mutex and builds its strings after. A hub lent to
  no port keeps the same records (one short critical section for each
  connection made, ended or refused, nothing for a relayed frame); there
  is no switch for it.
- Y23: one ring type (`sc/failed_requests.rs`) is used by the hub and by
  the direct listener (inside the link's recorder, fed through the
  shared membership registry). It keeps 16 entries, fixed: there is no
  setting for the size, which §5.3 called a default. The key is the
  IPv4 address (an IPv4-mapped IPv6 address counts as its IPv4 one) or
  the IPv6 /64, without the on-link exception the handshake admission
  makes; the same source replaces its entry and becomes the latest,
  otherwise the oldest goes. The port serves the hub's entries and then
  the listener's, the last 32 of each should a view hand over more
  (`MAX_FAILED_REQUESTS_SERVED` is 64), and takes the listener's only
  from a link that accepts direct connections. Y23 is served by a port
  with a lent hub or an accepting link (footnote 8).
- What is recorded: a connection turned away at accept for one of the
  admission caps (pending handshakes, in all or from one source, and
  active connections: RESOURCES / OTHER);
  a TLS handshake that failed or ran out of time, with the code from
  the client-certificate set where the failure names one and TLS_ERROR
  otherwise, and a peer that presented no certificate; a WebSocket
  upgrade that failed or ran out of time; no Connect-Request in time; a
  frame that is not binary, or a receive error, where the
  Connect-Request was due; a malformed Connect-Request (the error of
  the NAK it got, or of the one it would have got); and a
  Connect-Request refused with a NAK, with that NAK's error. Only the
  last carries the VMAC and UUID claimed: they are taken only from a
  Connect-Request that decoded whole. The hub and the listener keep the
  same causes, with one difference that was there before: the listener
  closes on a first binary frame it can't decode, or that is too long
  or not a Connect-Request, and keeps it as such, while the hub ignores
  such a frame and keeps the attempt when its Connect wait runs out.
- The first cause kept for a connection attempt stands. A refusal or a
  malformed request is kept before its NAK is written, and a Connect
  wait that runs out while the NAK is still going out is counted as a
  timeout but does not replace the entry.
- A registered client's second Connect-Request is not a failed request.
  Y23 is the list of requests to connect that failed (Clause 12.56.Y23),
  and that node's request succeeded; the BVLC exchange it breaks is an
  established connection's (Annex AB.6.2). The repeat ends the
  connection, and its Y17 record ends with an error. The same holds for
  any fault of a registered client. A flood from one source costs
  one entry however it fails, and one from many sources can turn the
  ring over, as §5.3 accepts. Each failure takes the recorder's two leaf
  mutexes for one short critical section, on the accepting task.
- An entry's details are one of a fixed set of strings in the binary
  (`RequestFailure` holds a `&'static str`), so no text of a peer's can
  reach a row by type; the hostile-text bounds of #3056 are not needed
  on this path because no peer text is taken. The object still cuts
  details to 64 printable ASCII characters and drops a record whose
  host name can't be shown, since a view is a trait another crate can
  implement.
- The hub is lent the database's clock with the link
  (`lend_sc_clock`), and dates its records as the link's
  recorder does: the dating moved to `sc/record_dates.rs`, shared by
  both. A port added with a lent hub after the clock reader was bound is
  lent the clock as it is added, so it needs no publication. A hub lent
  to a port of a database that never binds a clock reads unspecified
  times.
- Presence conditions: `ScHubFunction` (footnote 2) and
  `ScFailedRequests` (footnote 8). The two binding rows (Y16 and Y21,
  footnotes 3 and 6) are optional and not served, so they get no
  condition; §4.4 planned one for each.
- For PR 3: `NetworkPortObject::sc_hub_lent()` says whether the port's
  declaration lends a hub, which is what the refusal of certificate
  writes to such a port reads (decision of 2026-12-07). PR 2b builds no
  write path, and claim 24 stays refused, so the new rows are reached
  only by the objects crate's own tests (`sc_hub_rows_tests.rs`) until
  PR 3; no test reads them over the wire.
- One request path moved, though §9 expected none before PR 3: the two
  new presence conditions lengthen the list `PropertyMetadata::is_required`
  tests, which was inlined into ReadPropertyMultiple's planner by way of
  the ALL, REQUIRED and OPTIONAL expansion. A request naming ten
  properties, which never runs that test, cost 23 instructions more
  (rpm/ct, 2.7 times the floor, all in `plan_specs`'s own count). The
  expansion is now an `#[inline(never)]` function in
  `bacnet-device-core/src/read/rpm.rs`, and the row reads 8 lower than
  dev.
- Proposed PR 2c, the surfaces of §8's PR 2 column: the `bacnet-ops`
  decoders and labels for the four constructed types and BACnetHealth
  (in the value formatter, `bacnet-ops-core/src/format/constructed.rs`,
  checking that a single value's decode reached the end); the decoded
  rows in the CLI `read`, the TUI SC pane and MCP reads; Python typed
  values and a way to lend an `ScHub` to `add_sc_network_port`; the
  PICS listing of the optional status rows. They were left out to keep
  this PR reviewable (it is about 1,200 lines without tests).

As built (PR 2c, the surfaces of §8's PR 2 column):

- One element table keys every surface. The five values are new
  `ConstructedElement`s in `bacnet-encoding` (`ScHubConnection`,
  `ScHubFunctionConnection`, `ScDirectConnection`,
  `ScFailedConnectionRequest`, `Health`), named for the Network Port's
  Y12/Y13, Y17, Y22, Y23, Current_Health and Command_Validation_Result;
  another object's property of the same number keeps the generic view.
  The CLI's `read` and JSON, the TUI's browser, MCP reads, the frame
  decode and Python's typed reads pick them up from there.
- The formatter (`bacnet-ops-core/src/format/sc_port.rs`, under #3060's
  panic-free lints) writes a record as its state, then its fields by
  label in wire order, and gives `fields` by snake-case name: the state
  an enumerated, the times `date-time` elements, the VMAC and UUID as
  octets, the error as class and code. A value is shown only when the
  shared splitter decoded it to its last octet; trailing octets, a cut
  record or one bad record in a list leave it to the generic view.
- Bounds on what a peer sends: a URI, a host name and an error's
  details are cut at 256 characters (a `…` after the quotes in the
  text, as the last character in the typed data) and quoted, escapes
  shown by their codes. A status list writes out its first 1,024
  records, as many as our port serves of its longest lists, and counts
  the rest (`+N more`, and an `omitted` element ending the JSON list);
  the rest are still decoded, so a list with a bad record past the
  1,024th falls back whole. A single value (a hub connection, a health)
  that a device sends as several records is shown as a list and cut the
  same way. The splitter's own bound (10,000 elements) still caps the
  walk. MCP adds its own caps and envelopes each peer
  string; the element kinds are not plain, so their text is enveloped
  too.
- The TUI's SC screen has a fourth middle view, **Port rows**: this
  node's two hub connection records as the port would serve them, the
  shared formatter's text. The worker reads them from the link monitor
  with each status poll and lends the link a UTC clock to date them,
  since a client has no device clock; the view says the times are UTC.
  A client's link keeps no direct or hub function records, so the view
  shows the hub rows only.
- Python: the five values read as `TypedDict`s (`ScHubConnection` and
  friends) with tags `sc_hub_connection` and so on; the state by name,
  times as `BACnetDateTime`, the error as `(ErrorClass, ErrorCode)`, the
  VMAC and UUID as `bytes` (as `ScHub` takes them), the strings
  uncut, since a program reads them and no terminal shows them. A
  single value sent as several records reads as `.octets` only, where
  the formatter shows the list; left so, as no device of ours sends one.
  `add_sc_network_port(hub=, hub_accept_uris=)` lends a running
  `ScHub`: the port gets its read-only `ScHubFunctionStatus` view and
  nothing that changes the hub. The `ScHub` keeps that view in a slot of
  its own, set when a start stores the hub and cleared when a stop takes
  it, so a lend never waits for a call that holds the hub across an
  await (`status()`, `sessions()`). A hub not running is refused
  (`BacnetStateError`); the view keeps that run's records, all ended
  once the hub stops, and a hub started again is not followed. The
  records are dated by the clock of the server that lent the hub last.
  The docstring and `docs/python-api.md` carry §5.7's exposure note.
- PICS: no generator change was needed; the rows come from the port's
  metadata at the claim. A test reaches claim 24 past the refusal
  through the objects crate's `test-support` feature
  (`claim_past_sc_refusal_for_tests` is now hidden public there): Y12
  and Y13 list as optional and read-only, and with a lent hub Y17 and
  Y23 list as required, their presence conditions met.
- The 2b review's nits: `ScHub::port_status` says a stopped hub serves
  only ended records. The HEARTBEAT_EXHAUSTED record was already tested
  (`each_heartbeat_retirement_has_its_own_error`), so no test was added.
- Current_Health and Command_Validation_Result are decoded for other
  devices' ports; ours serves neither until PR 3.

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
published (`publish_sc_ports`, beside the B/IP functions in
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
  least 1, as Y23 asks) keyed by source: the IPv4 address, or the /64
  prefix of an IPv6 address. A new failure from a source already in the
  ring replaces that entry, otherwise the oldest entry goes. What the ring
  guarantees is the latest failure from each of the most recent distinct
  sources, no more: a peer that controls many sources (a routed IPv6
  prefix, say) can push other entries out. The admission counters keep
  the totals and the throttled log keeps the detail, so the ring is a
  convenience for an operator, not a record. Each entry holds the time, the peer address and port, the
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
the new data; for `Activate`, which kinds are pending and the change
generation the decision is for (§6.4). It never carries the data. The decision follows the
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
  every accepted row. Its certificate Files give neither writable storage
  (`file_storage_mut` answers none) nor a writable configuration
  (`file_configuration_mut`, the second way to change a File's data,
  `file.rs:657`, answers none), and refuse every property write. Those
  entry points are what WriteProperty, WritePropertyMultiple,
  AtomicWriteFile, object-made writes, private-transfer handlers and the
  generic local write API all reach.
- **One way in.** A change is made only through `ObjectDatabase` methods
  that take an `ScPortChange` token, and consume it. A token borrows the
  port's owner lease, the `Arc` the server got when it reserved the port
  (the registration lease of `registration.rs:53-113`), and names exactly
  one change: the port, the kind, and the File instance and slot where
  there is one. It is not `Clone`, is used up by the method it is given
  to, and holds only a borrow, so it can never outlive the request that
  made it or keep the port bound after a stop (binding and the
  registration slot count strong references of the lease,
  `registration.rs:156`, `database/network_port.rs:106`, `:153`). The
  server makes a token under the write guard, at the moment it applies a
  change the policy allowed. The database checks the lease with
  `Arc::ptr_eq` against the port's binding. Only the server or endpoint
  that published the port holds the lease; objects, handlers and
  application code that holds the database do not.
- **The target is recognised again under the guard.** The policy is asked
  without the guard. Under the write guard the database checks that the
  token's target is still what the write touches (the same port, row,
  File and slot) and refuses anything the token does not name. Each
  WritePropertyMultiple element needs its own decision and token, and an
  element the handler reaches with no decision is refused, as
  `wpm_ahead.rs:26-30` refuses one today.
- **The change generation.** The port keeps a counter that every accepted
  change to a pending value or a certificate File moves on. A write's
  token carries no generation: the target check above is enough, and the
  elements of one WritePropertyMultiple, decided ahead and applied under
  one guard, would otherwise refuse one another. Only activation uses the
  generation (§6.5): it records the counter when it checks the pending
  state, and installs exactly the snapshot it checked, only if the counter
  has not moved.

Every path that can reach the port or its Files:

| Path | Gate |
|---|---|
| WriteProperty or a WritePropertyMultiple element to an accepted row | the server recognises the target, asks `authorize_mutation` and then `authorize_sc_port_change`, makes the token under the guard and applies it |
| The same to a certificate reference row (Y24 to Y26) | WRITE_ACCESS_DENIED, always |
| AtomicWriteFile, or File_Size, on the operational or an issuer File | as the first row, kind `OperationalCertificate` or `IssuerCertificate` |
| Any other property of those Files, or any write to the signing request File | refused, always |
| `file_storage_mut` or `file_configuration_mut` on a certificate File, from any caller | none given |
| CreateObject of a File at one of the port's instances | refused: the instance is taken, since the server creates the Files at publication, and a start whose instance is already taken refuses |
| DeleteObject, the database's local `remove`, or an `add` that replaces an object at the same identifier, aimed at the port or its Files | refused by `check_network_port_membership` (`database/network_port.rs:350`), which `check_removable` (`database.rs:501`) and `check_addable` (`:242`) both call. Today it covers the registered port; it is extended to the port's certificate Files, so neither a peer nor application code can put a plain writable File at an instance the row still names |
| Code holding `&mut` to a certificate File through `get_mut` | the Files are a type private to the crate with no public setter for their data, so nothing reaches it but the token methods |
| ReinitializeDevice ACTIVATE_CHANGES or WARMSTART with SC changes pending | the password, then the policy with kind `Activate`, tied to a generation (§6.5) |
| `ObjectDatabase::activate_network_port_changes` called by application code (a COLDSTART handler activating in process, say) | leaves the SC port out: it activates B/IP and B/IPv6 ports only. SC changes activate only through the server's SC activation, which needs a token |
| Command | as a row write, kind `Command(value)` |
| Object-made writes (Command action lists, Channel and WriteGroup, Schedule, Timer) | no token: refused, as each of those objects records a refused write |
| ConfirmedPrivateTransfer and other application handlers | the generic database refuses; what a handler does through the application's own API is the application's choice |
| The generic local write API (Rust, Python) | refused |
| The SC port API (`BACnetServer::sc_port(instance)`, the same in Python): stage, validate, activate | the server makes a token for the application, which owns the device; no policy, but logged and audited (§6.10); its activate runs the same steps as §6.5 without the password and the policy |
| Restore from certificate storage at start | the server loads, checks and installs it with its own token before it publishes the port (§6.6) |

### 6.5 Pending changes and activation

The SC port follows the B/IP pattern for pending values: an accepted
write stores a pending value; reads return it; the running connection
keeps the old one; Changes_Pending reads TRUE. Certificate File data
written through AtomicWriteFile is held in the File (reads of the File
return the new data, as Y24 expects), while the port keeps the activated
copy; Changes_Pending is TRUE while any File differs from its activated
copy or an enable row has a pending value.

A ReinitializeDevice with ACTIVATE_CHANGES or WARMSTART runs in this
order. Today the B/IP check, the application's handler and the B/IP
activation already run in one hold of the write guard
(`reinitialize.rs:375-380`); the SC steps fit around that hold without
splitting it.

1. **Password**, as today (with its throttle), before any guard. A
   password alone never activates SC changes: a hub that relays the
   request sees it, and can replay it.
2. **Ahead pass, under a read guard.** If SC changes are pending, the
   server records the port's change generation and copies the pending
   snapshot: the certificate PEMs and the enable values it would install.
   With nothing pending, the SC steps below are skipped up to step 5's
   check.
3. **Policy and checks, with no guard.** `authorize_sc_port_change` with
   kind `Activate` is asked about that generation. Refused: SERVICES /
   SERVICE_REQUEST_DENIED, and nothing activates or restarts, on any
   port. So while SC changes are pending, a requester that may not
   activate them cannot warm-start the device either; the application's
   API can activate them, or a write of the active value back clears
   them. Then the snapshot is checked, through the TLS library only:
   - each pending certificate as VALIDATE_CHANGES checks it (§6.9),
     including our own certificate's usages;
   - the hub's chain verifies under the configuration this snapshot would
     install, with that configuration's own hub verifier (below);
   - that configuration is built, through rustls's own builders around
     the key the running configuration already holds (never re-read,
     copied out or exported), starting from the running configuration's
     settings record so that every other setting carries over (the hub
     name check and key pins of #2855, the key exchange and
     authentication policies of #2872, the peer chain limit).

   Any failure: PROPERTY / INVALID_CONFIGURATION_DATA, as B/IP's check
   answers, and nothing changes.
4. **Staged save.** The snapshot is staged to certificate storage off the
   guard, as durable writes are (§6.6), before the handler can run. A
   failed save answers an Error and nothing changes.
5. **One hold of the write guard.**
   - If SC changes are pending and this request carries no `Activate`
     decision for the current generation (none was asked, because the
     ahead pass saw nothing pending, or the generation moved since), the
     request is refused with SERVICES / SERVICE_REQUEST_DENIED, as
     `wpm_ahead.rs:26-30` refuses an attempt reached with no decision.
     This closes the window in which a granted write lands between a
     password-only request's ahead pass and its guard.
   - Then the B/IP check, the application's handler, the B/IP activation
     and the SC swap, in that order and in this one hold. The swap
     installs the checked snapshot: the port's activated copies take it
     and the transport takes the built configuration in one atomic
     replacement. Changes_Pending becomes FALSE.
   - Any refusal in this hold after step 4's save, whether the
     generation check, the handler, the B/IP check or activation, or the
     swap, answers an Error, activates nothing on the SC port, and rolls
     storage back to the served state, as durable writes do after a
     request that stops part way (`durable.rs:49-56`, #1423). The
     handler's after-reply work does not run, since it never runs for an
     Error reply.
6. **Reply, then reconnect.** The SimpleACK goes out on the connection it
   came in on, which may be the hub connection itself. Then the hub
   connection and every direct connection are re-established, once per
   activation: by the after-reply hook (`reinitialize.rs:22-35`) or, if
   the hook has not run within 2 s (it does not run when the reply could
   not be handed over), by a timer, whichever comes first. The enable
   rows re-open or seal the direct listener and turn discovery on or off
   at the same point.

**Fresh resumption state.** Every TLS configuration the swap installs is
new, and none shares resumption state with the configuration it
replaces:

- the hub dial configuration and its observing verifier wrapper, which
  shares that configuration's resumption cache
  (`attempt_capture.rs:69`): a new client session store;
- the direct dial configuration: a new client session store;
- the direct accept configuration: a new server session store, and the
  hybrid-only acceptor built beside it, which shares the main acceptor's
  server session store (`server_accept.rs:202`), shares the **new** one;
- the relaxed configuration the hub name check opt-out uses already
  resumes nothing (`material.rs:187`).

No configuration sets a session ticketer today, so there is no ticket
key to replace; if one is added, the swap must replace it too. A
handshake that began under the old configuration can finish after the
reconnect sweep: each session records the configuration generation it
was made under, and a session from an older one is closed when it is
admitted to the hub connection or the direct pool. A test shows that a
session from before a trust change is not resumed and that a
late-finishing handshake is closed.

**The hub-chain check.** The observing verifier already copies the
chain a hub presents on each attempt, successful or refused, bounded by
the peer chain limit (`attempt_capture.rs`, #2891); today that copy goes
only into the attempt's refusal or the session's peer details
(`sc_tls.rs:220-240`). PR 3 keeps two on the link: the latest chain,
with whether the configuration that attempt ran under took it, and the
last chain that configuration took, each with the configuration's
generation. Step 3 runs the new configuration's own hub
verifier on it, with the host of the hub URL the link dials, so the name
check, key pins and chain limit take part. The authentication policy
does not: it judges the handshake after the verifier, in `connect`, and
a port change leaves it as it was.

The check refuses only a change that would cut off a hub the running
configuration took (Decision (lead, 2026-12-14)). A chain the running
configuration took, on an attempt made since the latest swap, must pass
the new verifier, or the activation is refused, unless the latest chain
is a later one the running configuration refused and the new verifier
passes it: the reissued hub below. The last chain taken is kept beside
the latest, so a stranger who answers once at the hub's address after
the real hub does not replace the chain the check holds the change to
(review of part 1). A chain it did not take
never refuses: anyone who answers once at the hub's address (a spoofed
name, a misconfigured replacement) leaves such a chain, and if it could
refuse, it would block every later activation, the one that removes a
compromised CA included. So a refused chain is checked under the new
configuration all the same: when it passes, the change goes ahead (a hub
reissued under a new CA, refused under the old trust, which the operator
installs the new issuer for); when it fails too, the change goes ahead
and the link logs at info that the hub's last chain is refused under the
running trust and the new one alike, so the change makes the hub no
worse. A chain taken before the latest swap counts as not taken. A
resumed handshake gives the chain of the session it resumes, which the
TLS library keeps with the ticket, and every session it resumes was made
under the running configuration. When no chain is held (after a restart, before the first attempt),
the check cannot run; the activation goes ahead, and the log says the
hub was not checked. A failover hub we have no chain for is treated the
same.

**No fallback** (decided, §10.1). If the device cannot reach its hub
after an activation, it stays on the activated configuration, reports
the failure in its connection rows and its log, and keeps retrying under
its reconnect settings. A removed issuer stays removed.

What a refused write or a failed activation leaves: the running
connection, its TLS configuration, the activated copies and, after the
roll-back, the stored state, unchanged. A refused write leaves no
pending value. A failed activation keeps the pending values, so
VALIDATE_CHANGES can say why. If the roll-back save itself fails, the
stored state is one that passed step 3's checks and the policy's
`Activate` decision, so the worst case is that change taking effect at
the next start; the failure is logged at warn and counted.

The listener today is sealed one way at stop (`lifecycle.rs:125`), and
discovery has a one-way `disable` (`direct_discovery.rs:470`); turning
either back on at activation is new transport work in PR 3.

### 6.6 Certificate storage

Decided (§10.1): **claim 24 on an SC port requires certificate
storage.** Without it, start refuses claim 24 with a message that names
what is missing, for example: "BACnet/SC port 3: claim 24 needs storage
for the port's certificates; give the server an `ScPortPersistence`, or
claim 23 or lower". Claims 22 and 23 are unaffected.

**So does storage that can never make a save durable** (Decision
(maintainer, 2026-12-16), "Refuse if it never can"): the storage says
which it is, and the start refuses claim 24 before the link's first
dial, naming the port and the storage's reason and saying to supply other
storage or claim 23. A save that fails for now, on a full disk say, still
starts the device with its port read-only.

- **The trait**, in the shape of the other durable configuration
  (`write_config/persistence.rs:241`): `ScPortPersistence: Send + Sync`
  with `load(port) -> Result<Option<ScPortSnapshot>, Error>` and
  `save(port, &ScPortSnapshot) -> Result<(), ScPortSaveError>`, and a file
  backend that replaces one file whole (write, synchronize, rename). Saves
  are staged off the database guard (`durable.rs`). The error is
  `NeverDurable`, with the reason, where no save can ever be made durable,
  and `Failed` for any other failure.
- **A save is complete only when the rename is durable.** The other file
  backends only log a directory sync that fails, through the shared
  `log_directory_sync` (`bacnet-objects/src/durable.rs`); for this storage
  that failure fails the save (`durable` in `sc_persistence.rs`), because
  losing the rename would bring back a removed issuer at the next start.
- **What is stored**, in two parts: the operational certificate PEM with
  the two issuer PEMs (either may be empty), and the two enable values.
  Each part says who put it there (a start, from its configuration, or a
  change that was activated), and the record has a format version. It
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
- **At start**, when storage holds a part that an activation saved, the
  server checks the set it would run, that part with the configuration's
  other one, before anything else uses it:
  - the format version is one it reads, and the record fits the 64 KiB
    per certificate the Files allow;
  - each PEM holds exactly one certificate, which decodes;
  - the operational certificate matches the provisioned key and passes
    the usage checks of §6.9, and verifies under the issuers beside it;
  - a stored enable value of TRUE names a function the link is
    configured for (a stored accept enable on a link with no listener
    configured would be accepted and then ignored, #2886).

  A state that fails refuses start, naming the port and the reason. It
  **never falls back** silently to the builder's certificates. A verdict
  of expired alone is logged and shown in the rows but does not refuse
  start: a certificate expires on its own, and the builder's path does
  not refuse an expired one today either.
- **Stored state wins** (decided, §10.1), part by part (Decision (lead,
  2026-12-16)). Certificates that an activation saved are the ones in
  force once they pass, and the builder's are the factory defaults
  (AB.7.4.2), used only until certificates have been activated. The
  direct-connect settings are decided the same way, on their own. Start
  warns of each part that wins and differs from the builder's, the
  certificates with both fingerprints; clearing the storage returns to
  the factory defaults. After a change of the certificates, a
  re-provisioned key therefore needs a matching certificate stored, or
  the storage cleared, before the next start.
- **What a start saved is no stored state** (Decision (lead,
  2026-12-16)). The start saves what it runs to prove the storage (the
  probe, §6.16), so the record marks each part with who put it there
  (`ScPortOrigin::Configured` or `Changed`). At the next start a
  configured part follows the configuration, and is saved again as that
  is then. Otherwise an operator who takes a compromised CA out of the
  configuration would go on trusting it. An activation, by a peer or the
  application, marks only the part it changes, before it takes effect, so
  a setting changed on its own does not pin the certificates; a roll-back
  puts the earlier record back with both its marks. The three
  certificates are one part, checked and run as one set, and so are the
  two settings.
- **A port that lends its hub** runs its link's certificates whatever is
  stored (§6.19). Its record keeps certificates a change put there,
  marked as they were, through both of its start's saves, an activation
  of a setting and a roll-back, so they win again once the port lends no
  hub. Saving the link's in their place would bring back an issuer that a
  peer had removed. With none there it holds the link's, as the
  configuration's.
- **Faulty storage.** A record that can't be read refuses the start,
  whoever put it there. So does one that holds anything but certificates
  where the link isn't asked about them, since storage that gives back
  what was never saved is faulty. Configured certificates that no longer
  match the key are no fault.

### 6.7 Certificate files

- **What the rows hold.** Object identifiers of File objects in the same
  device. The SC profile names their instances (the builders pick
  defaults); the server creates the Files when it publishes the port at
  claim 24 (below 24 the rows are absent, §4.2),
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
  Decided (§10.1, "Refuse at start"): at claim 24 the identity is the
  leaf alone, and a configured chain with intermediates is refused at
  start with its reason, so what peers read in the object always matches
  what the device presents. Under AB.7.4's default checks a peer verifies
  our leaf against its own configured issuers directly, so a peer that
  follows them gains nothing from intermediates. Deployments that need
  them stay at 23 until a later design. Below 24 nothing changes.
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
- **A lent hub** (decided, §10.1: "Refuse while a hub is lent" and
  "Writable, refused by local rule"). A port whose profile lends an
  `ScHub` refuses every certificate change, before the policy is asked,
  with the reason in its log: the hub's own TLS configuration is the
  application's, built through the hub's API, and this object cannot
  change it. The port knows from its profile, which records the lent hub
  (it is how the hub function rows exist). The answer is
  WRITE_ACCESS_DENIED to a property write and FILE_ACCESS_DENIED to
  AtomicWriteFile. The Files still read Read_Only FALSE: the object
  supports the writes and a local rule refuses them, which the PICS
  names. The device may claim 24.
- **A shorter certificate.** A stream write does not shorten a File, so
  a shorter certificate written over a longer one leaves the old tail,
  which fails validation. A writer sets File_Size to 0 first; the CLI's
  certificate command does. (As built, §6.14: the write itself is
  refused, since a File takes one whole certificate at a time.)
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
  `SigningKey` trait by an adapter over the rustls signing key the
  running configuration already holds. The signature is rustls's own
  signer's.
- **The adapter's two answers come from one table.** rcgen asks a key
  for `algorithm()`, which decides the algorithm identifier and curve
  written into the request, and for `der_bytes()`, which is the inner
  public key bits, not a whole SubjectPublicKeyInfo (`key_pair.rs:480`,
  `:737`); rustls's `public_key()` gives the whole SubjectPublicKeyInfo.
  One table, keyed on the algorithm identifier and parameters of that
  SubjectPublicKeyInfo (parsed with the x509-parser the transport already
  uses), gives the rcgen algorithm and the one rustls scheme for each key
  we load: P-256 with SHA-256, P-384 with SHA-384, P-521 with SHA-512,
  Ed25519, RSA PKCS#1 with SHA-256, and ML-DSA-44, -65 and -87. The public
  key bits are taken from that SubjectPublicKeyInfo, and the adapter calls
  `choose_scheme` with exactly that one scheme. rcgen's own reader of a
  SubjectPublicKeyInfo is no substitute: it needs a feature we do not
  enable, and it takes the first algorithm whose key identifier matches,
  which for P-521 is the SHA-256 variant (`sign_algo.rs:93-107`), while
  rustls signs with P-521 only under SHA-512.
- **Refusal.** A key that matches no row, or whose `choose_scheme`
  answers none, refuses claim 24 at start, naming the key type.
- **Tests.** For every key type, the request's SubjectPublicKeyInfo
  equals rustls's `public_key()` byte for byte, and the request's
  signature verifies with a library verifier.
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
| DISCARD_CHANGES, RESTART_AUTONEGOTIATION, RESTART_PORT, GENERATE_CSR_FILE | PROPERTY / OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED |
| A number the revision gives no meaning, proprietary values included | PROPERTY / VALUE_OUT_OF_RANGE (#3014; this note first had the row above) |
| Any write while Command is not IDLE | OBJECT / BUSY; validation finishes under the guard before the reply, so a peer never sees it in practice |

Writes of Command go through `authorize_mutation` and the decision of
§6.3 (kind `Command(value)`), so a peer that cannot change the port
cannot run its validation either. Changes_Pending itself stays readable
by anyone, as every row is. NOT_ENABLED (for a command whose
function is configured but switched off) exists only from claim 27 and
none of our values needs it.

The validation runs on the operational certificate the snapshot would
install (the pending one, or the active one when only the issuers
changed) and uses only the TLS library's own code:

- the material checks the configurations are built from
  (`sc_tls/material.rs`);
- rustls's `CertifiedKey::keys_match` around the held key (rustls
  0.23.47, `crypto/signer.rs:190`);
- rustls-webpki's end-entity check (`EndEntityCert::verify_for_usage`)
  against the pending issuers at the current time, which needs no host
  name. It runs for client authentication, since the hub, and every
  peer we dial directly, checks our certificate as a client's; and, when
  the port accepts direct connections, for server authentication too,
  since those peers check it as a server's. rustls-webpki applies each
  usage as required when the certificate lists extended key usages
  (`verify_cert.rs:543-552`), as the peers' own rustls verifiers do, so a
  certificate whose list leaves out client authentication fails here
  rather than at the hub, where under "No fallback" it would keep the
  device off its hub. rustls-webpki becomes a normal dependency of
  `bacnet-transport` under `sc-tls` (it is a dev-dependency today, and
  already in the tree through rustls).

The mapping follows the definitions cc adds to Clause 18.5:

| Verdict | Error (class SECURITY) |
|---|---|
| the certificate does not decode, or the File holds other than one certificate | CERTIFICATE_MALFORMED |
| it does not match the device's private key | UNKNOWN_CERTIFICATE_KEY |
| no configured issuer verifies it, or it lacks a usage the port needs | CERTIFICATE_INVALID |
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
| Peer without write access | Read every row, including member and failed-peer addresses and Changes_Pending | Change anything; run a validation through Command; activate, or warm-start while SC changes are pending | Deny by default; the token at the target; refusals change nothing |
| Object acting for a peer (Command, Channel, Schedule, Timer) | Write what its configuration names | Change the SC port or its Files | No token on the object path (§6.4) |
| Hostile hub | See, drop and forge any request it relays, including a ReinitializeDevice password; make the node's hub connection rows show whatever its own behaviour causes | Present a forged principal: hub-relayed requests carry none; activate with a replayed password alone | The `Activate` decision; policies should allow changes only for a verified direct principal, and the rustdoc's example does so; status rows store only bounded values we parsed |
| Unauthenticated network peer | Fill the failed-request ring, and from many sources push other entries out | Grow it, or put long text in it | Fixed ring, overwrite per source, counters and the log beside it, our own detail strings, bounded URIs |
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

### 6.12 As built (PR 3a)

PR 3a is the policy, the token, the two enable rows, Command and the
`Activate` decision with the generation rule. It persists nothing, leaves
the certificate Files refusing every write, and leaves claim 24 refused
for a database that holds an SC port (§4.3), so on a released build none
of it is reachable by a peer yet: the code runs in tests that claim 24
through the test-only bypass.

**Where the note was wrong or silent, and what was built.**

- *The lease.* §6.4 has the token borrow "the `Arc` the server got when
  it reserved the port". An SC port is not reserved: publication lends it
  the link's view and returns nothing. So the database gives the server
  that serves it a lease of its own at start
  (`ScPortChangeSteps::own_sc_ports` in `bacnet_objects::host`, called in the server's
  assembly for a standalone server and for a seat alike). The port keeps a
  weak reference and compares with `Arc::ptr_eq`. The lease is separate
  from the port's binding, so Out_Of_Service and the status rows behave as
  before. One lease at a time: while it is alive, taking the ports again
  gives nothing and changes nothing; a new owner takes them only once the
  earlier lease is dropped.
- *What the token is.* `ScPortChange<'a>` holds a borrow of that lease, the
  port and the kind. It is not a secret and has no octets: there is
  nothing to compare in constant time and nothing a peer could send. It
  cannot be made without the port's lease. The constructor and
  `own_sc_ports` are public (in `bacnet_objects::host` since #2929),
  since the server is another crate, so the type system is not what
  keeps a token from code that holds the database: the one-lease rule
  is. A handler or
  application code that asks for the ports of a served database gets
  none, and a lease it makes itself is no port's owner, so only the
  serving server's gate can mint a token a port takes. On a database no
  server has taken yet, whoever holds it can take the ports first; that
  is the application setting up its own device, and a server started on
  it afterwards gets no lease and changes nothing. It cannot be replayed: it is not `Clone`, the database method
  consumes it, and the borrow ends with the guard. One made for another
  port, row or Command value is refused at the port.
- *No transport effect in 3a.* Turning the listener and discovery back on
  is 3b's transport work (§6.5's last paragraph), and a setting with no
  effect must be refused, not ignored. So the link's half sits behind
  three `ScPortStatus` methods that refuse by default: `can_change`,
  `check` and `activate`. No link implements them in 3a. A port **takes
  changes** only when it serves its SC rows (claim 24), its owner answers
  ReinitializeDevice, and its link says it can change; only then are the
  enable rows writable and Command and Command_Validation_Result present.
  On every real link today the rows stay read-only and answer
  WRITE_ACCESS_DENIED before any policy is asked, as before this PR. The
  tests use a link that implements the three methods.
- *Refusals toward the peer.* A change the policy does not allow, with no
  policy, under `MutationPolicy::DenyAll`, or reached under the guard with
  no decision, answers SERVICES / SERVICE_REQUEST_DENIED, as a refused
  mutation does. The policy is asked before the value is judged: an
  unsupported Command value and a Boolean of the wrong type draw their own
  errors only for a requester the policy allowed. One exception is the
  same for everyone: a Command value that is no enumeration is
  PROPERTY / INVALID_DATA_TYPE, answered under the guard after the audit
  has seen the attempt, in WriteProperty and WritePropertyMultiple alike.
  A NULL is the exception to that: as a datatype error it would be
  acknowledged as a write that leaves the property as it was, so a NULL
  written to Command is refused as a change nobody decided on. (A NULL
  written to an enable row by a requester the policy allowed is
  acknowledged and changes nothing, the rule for a NULL to any property
  that is not commandable.) A write that carries no token (an object's,
  a handler's, the local API's) gets the object's WRITE_ACCESS_DENIED.
- *Refused writes are recorded.* §6.10 asks for a record of a refused
  write. Mutation refusals today leave none (the handler never runs). An
  SC refusal is made at the target, as the write's result, so the Audit
  Reporter records it as it records any failed write, and one code path
  serves WriteProperty and WritePropertyMultiple.
- *The request path.* WriteProperty compares the request's first four
  octets, as one word, with a context-tag-0 identifier of the Network
  Port type, after `authorize_mutation`. A match goes to an out-of-line,
  boxed function that decides the change and hands the decisions to the
  request's audit, which keeps them in the one heap slot it already had
  for the write in progress and drops them with the request. The write
  keeps its one call with the audit as its one observer; the audit's
  `commit_policy` tests the slot and, when it holds decisions, judges
  the target again and makes or refuses the change. A write that reaches
  the guard with decisions kept and none matching is refused as
  undecided; one whose request kept none (a service this PR gives none)
  is refused by the port's own write.
  `perf-counts` on this shape (run 48970226957, `1634144ba`) passes all
  six rows: a ReadProperty -0.5 and -1.8, a ReadPropertyMultiple +3.6
  and -11.5, a WriteProperty +6.9 and +7.3 against floors of 8.0 and
  13.1. A read's audit is the size it is on dev, and what its handler
  inlines for the slot's drop is one test, the release being out of
  line. Places for the decisions that were counted and dropped: a cell
  in the confirmed dispatcher that the audit borrowed (a WriteProperty
  +2 to +4, but a ReadProperty +14 to +15: the audit, built and moved
  for every request, was one word larger); a second field the audit
  owned (a ReadProperty +33: the audit's drop stopped inlining into the
  handlers, with or without an inline test in front of the release); a
  local of the WriteProperty handler with a second write call for the
  SC case (reads untouched, a WriteProperty +27 to +31); and the whole
  SC write in its own boxed future (a WriteProperty +12, but with that
  future in the binary the whole-program build stopped inlining the
  B/IP datagram split into the unicast send, 44 instructions on every
  row).
  WritePropertyMultiple
  walks its attempts for SC changes only on a server that holds an SC
  port, up to the first attempt `authorize_mutation` did not allow.
  AtomicWriteFile gets its test in 3b, with the File kinds; the Files
  refuse every write until then.
- *Pending values.* A written enable waits when it differs from the value
  in effect; writing that value back clears it. The generation moves on
  every accepted enable write, on publication (which drops what waited: a
  link that starts again runs with its own settings) and on activation.
  VALIDATE_CHANGES does not move it.
- *Activation.* The order is §6.5's without the staged save. The request
  runs in two passes. The first (password, the `Activate` decisions, the
  link's check) holds nothing: no database guard and not the
  DeviceCommunicationControl timer slot, which the server takes between
  the passes, so a policy that takes its time holds up neither that
  service nor a DISABLE timer's expiry. The check under the guard
  compares every decision's generation with the one its port has now,
  whether or not values still wait there, and asks that every port with
  values waiting has a decision; the database compares the generation
  again when it activates. So a generation that moved after the decision
  (a write, the value in effect written back, a publication) refuses the
  request ahead of the handler, and such a refusal changes nothing on any
  port. What can still fail after the handler is the link's refusal at
  the swap, the same late race the B/IP activation has, answered the same
  way; with several SC ports the ones already activated stay activated,
  and each has its record.
- *The generation* is a `u64` that never wraps: at its top a change is
  refused.
- *Audit.* The GENERAL record names the port as its target, with a
  comment; a refused activation gets the same record with its Result, and
  a port activated ahead of another port's refusal gets its own.
  File hashes join the comment in 3b. For 3b: a write's Audit record
  carries the written value when it is short (32 octets or fewer today),
  so the AtomicWriteFile path must give the Reporter no octets of a
  certificate File, key material above all, whatever their length.
- *Command.* It reads IDLE always, since validation ends under the guard;
  the OBJECT / BUSY row of §6.9 cannot occur. Command_Validation_Result
  reads OBJECT / SUCCESS with no time before the first validation, and
  takes the database clock's time, or none without a clock.

**Left for later, and why.**

- The Python keyword for the decision, and the stubs' first line (§6.3):
  3c, with the claim-24 conditions. A keyword that can never be asked
  would be a setting with no effect.
- The SC port API for the application (stage, validate, activate): 3b,
  with the storage it stages into.
- `add` over and `remove` of a certificate File, `file_configuration_mut`:
  3b, with the File kinds. The Files already refuse every write.
- DISCARD_CHANGES: decision 14.

**What 3b and 3c build on.** `ScPortChangeKind` is `#[non_exhaustive]` and
takes the certificate kinds; `ScPortChanges` takes the PEMs;
`ScPortStatus::{can_change, check, activate}` are what the SC transport
implements; `ScPortPending::check` is where §6.5 step 3's checks run and
`decide_activation` where the staged save goes; the request's
`ScPortWrites`, which its audit passes every write through under the
guard, is what AtomicWriteFile's path reuses; `ScPortRefusal`
(`#[non_exhaustive]`, owned details) carries a per-file reason; and
`Report::ScPort` carries the activation's audit.

### 6.13 As built (PR 3b-1)

PR 3b is four parts: 3b-1 the certificate checks and the storage, inert;
3b-2 the certificate File writes and validation; 3b-3 activation with
storage, the start checks and the application's port API; 3b-4 the live
link. 3b-1 adds nothing a peer, a server setting or a start can reach.

**Where the note was wrong or silent, and what was built.**

- *No new dependency for the checks.* §6.9 planned rustls-webpki's
  end-entity check as a direct dependency. The transport already asks
  rustls's own client and server certificate verifiers about its own chain
  with no session (`sc_tls/acceptance.rs`, #2872), with the provider of the
  authentication policy, so the checks use that:
  `ScNodeTlsConfig::port_certificate_verdict`. This settles two of the
  "not verified" items below: the dry run needs no session, and the ML-DSA
  policy runs on it. The server role's name check is passed over as the
  hub name relaxation passes it over.
- *One call builds what would run.* `ScNodeTlsConfig::with_port_certificates`
  decodes the three Files, compares the operational certificate with the
  held key (`CertifiedKey::keys_match`; an answer of unknown is a
  mismatch), and assembles a configuration around that key with the
  running settings record, through the function every setter uses. The
  result has client and server configurations of its own, so no session
  cache is shared with the running one.
- *No configuration without the verdict.* That call returns a
  `ScPortCertificateCandidate`, not a configuration. The candidate gives
  the configuration up only through `verified` (an activation: every
  fault refuses) or `verified_or_outside_validity` (a start: a fault of
  the date alone comes back beside the configuration, to be logged and
  shown; every other fault refuses). `verdict` is the dry run and yields
  nothing. The library checks a certificate's dates before its usages,
  issuer and signature and reports only the first refusal, so on a date
  fault the start's way asks once more at the nearest moment inside the
  validity period, taken from the distance the library reports (both
  ends of the period count as inside), and every role must pass there:
  an expired certificate beside issuers that never issued it does not
  start. A date refusal with no distance refuses. No date is read from
  the certificate by our code. A caller therefore cannot run on written or stored
  certificates whose chain, dates and usages were never asked about.
- *The verdicts.* `ScPortCertificateFault` sorts the library's answers and
  maps to §6.9's table. Not yet valid is reported as expired, since the
  code's meaning is a date outside the validity period. With both issuer
  slots empty the answer is CERTIFICATE_INVALID on the issuer Files. A
  fault's text is ours and holds no octet of a certificate.
- *One block per File.* rustls-pki-types' PEM reader skips text outside a
  block, so by itself it would pass the tail a longer certificate leaves
  behind a shorter one (§6.7). The framing rule the Files already had
  (one block of the label, base64 lines, nothing else) moved to
  `bacnet_types::sc_port::is_one_pem_block`, and both the Files and the
  checks call it. It reads the framing only; the certificate is the
  library's to decode. The rule takes one spelling of a File: no blank
  line between the block's two marker lines, and padding only at the end
  of the last base64 line. Blank lines around the block and spaces
  around a line are still passed over.
- *An intermediate as trust.* Tried: a trust store takes an issuing CA that
  is not self-signed as an anchor, and a leaf then verifies with no
  intermediate presented. Both slot layouts of §6.7 are tests.
- *Storage.* `ScPortPersistence`, `ScPortSnapshot` and
  `FileScPortPersistence` are in `bacnet-objects`, beside the other
  durable configuration, with the format in `snapshot::sc_port`
  (`RBNSCP01`, a CRC-32 at the end). The file backend creates its file
  owner-only on Unix, reads it without following a link and only as a
  regular file, and fails a save whose directory sync failed. A filesystem
  that cannot synchronize a directory fails the save too: §6.6 asks that a
  save be complete only when the rename is durable, and there it is not
  known to be.
- *Who can write the storage decides the trust.* The stored issuers are
  the trust anchors after the next start, so the file and its directory
  need the protection the private key has, on every platform. On Unix the
  file backend creates missing directories with mode 0700, and both a
  load and a save refuse a directory that its group or others can write
  to, or that belongs to neither the process's effective user nor root; a
  load also refuses a file of another user or one its group or others can
  write to. The directory is opened first and the file through it
  (`openat`, no link followed), and the checks are made on those two
  handles, so what is checked is what is read. A directory that fails is
  refused even when it holds no file: a removed file must not read as
  "nothing saved" and bring the builder's certificates back. Directories
  further up and access control lists are not checked. The checks need
  the effective user and `openat`, which std does not give without
  unsafe code; they come from `nix` (already in the workspace), Unix
  only, behind the crate's `std` feature.
- *Windows: every save is refused.* Decided (maintainer, 2026-12-12,
  "Refuse everywhere, Windows included"): a save that cannot be made
  durable is refused on every platform. std has no directory sync on
  Windows and no rename that is written through, so a power loss shortly
  after a save could bring the earlier file back, and with it a removed
  issuer. One function (`durable` in `sc_persistence.rs`) holds the
  decision; the file backend's save asks it before writing anything, and
  the error names the cause. #3078, a durable rename on Windows, is what
  lifts the refusal. Until then a device on Windows supplies an
  `ScPortPersistence` of its own to claim 24 (§6.21). A load still reads a file put at the path, and nothing
  checks the directory's access control list, which the deployment has to
  keep to the device's account. *Lifted by #3078:* `bacnet_types::durable`
  now puts the file in place on Windows with `MoveFileExW` and
  `MOVEFILE_WRITE_THROUGH`, which Microsoft documents as returning only
  once the move is on the disk, and answers `Durability::WrittenThrough`,
  which `durable` counts as saved. The file backend saves on Windows, and
  only a platform that is neither Unix nor Windows is still refused before
  anything is written. On a network share the move's guarantee is the
  server's, as on NFS. *Who can write it on Windows:* nothing checks who
  can write the file or its directory there, so a device that claims 24
  on Windows relies on the deployment keeping that directory to its own
  account. Decided (maintainer, 2026-12-16, "Document now, ACL check in
  0.17.0"): the API docs say so, and the check is #3113.
- *Not signed.* Decided (maintainer, 2026-12-12, "OS checks now, signing
  as a filed design"): the snapshot is not authenticated with the held
  key here; its protection is the operating system's, and signing joins
  #3061.
- *No key file.* §6.6 keeps the key out of storage, so there is no key
  file for this work to create; the owner-only rule is applied to the
  stored trust state, whose integrity is what an attacker with write
  access to it would want.

**For the later parts.**

- 3b-2 took the three asks of 3a's review (§6.14).
- 3b-3's start path builds its configuration from stored certificates
  through `verified_or_outside_validity`, and an activation through
  `verified`; the candidate type leaves no other way. Start also probes
  the storage (a save of the state it loaded, or of the builder's) and
  reports, in the log and to the application, when SC port changes
  cannot be activated on it: a filesystem with no directory sync, a
  directory the Unix checks refuse, or the file backend on Windows,
  where every save was refused until #3078. Since part 2a of PR 3c the
  first and the last of these refuse the start (§6.21); since #3078 the
  last is gone.
- 3b-4 adds the check of the configured hubs' chains against the new
  issuers. No real link implements `activate` before that check is in
  place: until then a change of trust could cut the device off from its
  hub with no way back over the network.

### 6.14 As built (PR 3b-2)

3b-2 is the writes to the certificate Files and the validation of what
they hold. It stays closed: no real link says it can change, so no port
takes these writes outside the tests, and claim 24 with an SC port is
still refused.

**Where the note was wrong or silent, and what was built.**

- *A write carries one whole certificate, judged when it is made.* §6.7
  left a shorter certificate over a longer one to fail at validation.
  What a peer writes here becomes trust material, so the File applies
  its rule at the write and never holds anything else
  (`CertificateFile::write`): a stream write starts at the File's first
  octet (an append only to an empty File), else SERVICES /
  INVALID_FILE_START_POSITION; it is at most 64 KiB, judged before the
  octets are copied, else OBJECT / FILE_FULL; it is one PEM
  `CERTIFICATE` block and nothing else (`is_one_pem_block`) and no
  shorter than what the File holds, else SECURITY /
  CERTIFICATE_MALFORMED. File_Size takes 0, which empties the File, and
  the size it has; any other is PROPERTY / VALUE_OUT_OF_RANGE. A record
  write is the handler's INVALID_FILE_ACCESS_METHOD. So a File holds
  nothing, or the octets of one accepted write, and a part of a
  certificate, a second block or a block of another label never reach
  one. The cost: a
  certificate goes in one AtomicWriteFile request, segmented when it is
  larger than an APDU, and within the server's AtomicWriteFile budget
  (16 KiB of stream data by default, which an application raises for
  larger certificates).
- *What a File reads before an activation.* As §6.5 says, the File
  holds what was written and reads it back: its data, File_Size and
  Modification_Date are the waiting certificate's. The port keeps the
  copy in effect and compares at each write, so Changes_Pending is what
  tells a reader that a File is not in effect yet; the same octets
  written back clear it. What the device presents on a connection is
  the link's and does not move before an activation.
- *A File holds a certificate, by the TLS library.* The object's rule
  is label and framing; base64 of a private key under a `CERTIFICATE`
  label passes it, and any peer could then read the key back with
  AtomicReadFile. So the server has its TLS library parse the block as
  an X.509 certificate (`bacnet_transport::sc_tls::is_port_certificate`:
  the library's PEM reader, then rustls's certificate parser) in
  `decide_file_write`, ahead of the guard, and refuses with SECURITY /
  CERTIFICATE_MALFORMED before the policy is asked. What is guaranteed
  is therefore: a File a peer wrote holds one block that parses as a
  certificate. It is not guaranteed to be a certificate anyone should
  trust; that is the validation's and the policy's. A server built
  without `sc-tls` has no library to ask and refuses every certificate
  write (SERVICES / FILE_ACCESS_DENIED). Such a build has no SC link of
  this stack, so only an application's own transport could publish a
  port that reaches the path. The Files the server itself fills at a
  publication come from the link's configuration, not from a peer.
- *Read_Only* reads FALSE on the operational and issuer Files of a port
  that takes changes and lends no hub, and TRUE on every other
  certificate File: where no write can take effect (decision of the
  3b-2 review, which reversed the first build's FALSE on a lent hub's
  Files; §6.21 went back to FALSE there, as decision 12 of §10.1 has
  it). A File can't see its port, so the value is a snapshot the
  database sets at a publication and when a server takes the ports,
  while a write's target is judged live; they differ only if a link's
  `can_change` moves in between, and then the write is refused
  whatever Read_Only read. The policy is never asked about a write
  that is certain to be refused: a port that takes no changes is no
  target, and nothing is decided for it.
- *One port a link.* The database lends one link view to every SC port
  it holds, while each port keeps its own Files, copy in effect and
  generation. Two ports could then activate different sets on the one
  link, or one could report a certificate in effect that the other had
  replaced; 3a's enable rows had the same flaw. So a port takes changes
  (certificates, the enable rows and Command alike) only while no other
  port was lent the same view (`Arc::ptr_eq`); otherwise it is
  read-only and the publication's log says why. Activating one set for
  every port of a link is a later design.
- *The token.* `ScPortChangeKind` gains `OperationalCertificate` and
  `IssuerCertificate(slot)`. A File remembers the port that names it,
  and `apply_sc_certificate_write` checks the token against
  that port and the File's kind, as the port's rows are checked. The
  File lends no storage to write and no File configuration, and its
  `write_property` refuses every row, so `get_mut`, a handler, an
  object writing for a peer and the bindings reach nothing.
- *A lent hub.* The server refuses before the policy is asked, and logs
  it (throttled, not counted as a decision); the port refuses again
  under the guard, with a token too. An AtomicWriteFile is answered by
  the File's Read_Only; a write of File_Size by the gate.
- *The request path.* Every AtomicWriteFile is tested for whether its
  leading identifier names a certificate File a write can change, of
  the ports the server took at start (one comparison on a server with
  none; no decode and no guard for any other File). Such a request is
  decided ahead of the guard (`sc_port_files::decide_file_write`),
  and the handler hands the stream write of such a File to the
  request's audit (`AtomicWriteObserver::commit_stream`), which makes it
  with the decision or refuses. A WriteProperty of File_Size goes the
  way the port's rows go; the test every WriteProperty makes is now
  two comparisons (Network Port or File). A request with no decisions,
  on a server with no lease, can only be refused: the token method is
  the one way to the octets.
- *Validation.* While a File differs, `ScPortChanges::certificates`
  carries all three as the Files hold them, so a link judges the set it
  would run on. `ScNodeTlsConfig::check_port_changes` is the dry run a
  link's `check` makes: both questions of §6.13, the candidate dropped.
  With no certificate waiting and direct accept being turned on, it
  asks whether the certificate in effect serves as a server's.
  VALIDATE_CHANGES asks under the database guard, as 3a built it, so
  the library's verification runs there; an activation's check runs
  with no guard. (A condition on 3b-3, below.)
- *Certificate dates are judged by the system clock.* The database
  lends the link the device's BACnet clock to date its records, and
  TimeSynchronization moves that clock: a peer allowed to set the time
  could make an expired or not yet valid certificate pass. So every
  public certificate check reads the system clock itself and takes no
  time from its caller (decision of the 3b-2 re-review: misuse made
  impossible, not documented): `check_port_changes`,
  `port_certificate_verdict`, and the candidate's `verdict`, `verified`
  and `verified_or_outside_validity`, which 3b-3's activation and start
  call. The forms that take a time are private to
  `sc_tls::port_certificates`: one for a start's second ask, at the
  moment inside the validity period the library's refusal gives, the
  rest `#[cfg(test)]`. The lent BACnet clock must never judge a
  certificate's dates: not in validation, not in activation, not at
  start. (`own_chain_acceptance`, the diagnostic `bacnet sc-check`
  runs at the time of its inventory, still takes one.)
- *Activation* here is the object's half: the copies in effect take the
  set the link took, in the hold that asked it. Saving it is 3b-3.
- *Audit.* An AtomicWriteFile record names the File and the result and
  carries no value; a File_Size record carries the two sizes.
- *From 3b-1's review.* The file backend takes `nix` for the systems
  the transport takes it for, and on any other Unix-like system refuses
  every save and load. The `sc_port_restore` fuzz oracle bounds the
  octets a decode asks for as well as its allocation calls.

**For the later parts.**

- *Conditions on 3b-3, before any link returns `can_change() == true`.*
  The TLS library's verification must not run under the database write
  guard. A validation runs on the `ScPortPending` copy ahead of the
  guard, and records its verdict under the guard only if the generation
  still matches. An activation prepares and verifies the configuration
  ahead, and only swaps under the guard. Every certificate date is
  judged by the system clock, which the checks read themselves; the
  BACnet clock the database lends a link reaches none of them.
- *The order of an activation in 3b-3* (the 3b-2 review's): verify
  ahead; under the guard check the generation; save durably; activate
  the link; take the set as the copy in effect; reply only after all
  of these. If the link refuses after the save, the previous stored
  set is durably restored before the reply. Success is never reported
  while storage and the copy in effect differ.
- 3b-3 adds a GENERAL record naming the SHA-256 of each activated File
  (§6.10), and with it a hidden accessor for the copy in effect, for
  the application and for that hash.
- A request the AtomicWriteFile budget aborts logs a decision, when one
  was made, and writes no audit record: an Abort is an unknown outcome
  to the audit, for every File. 3b-3 decides whether an aborted
  certificate write should be recorded.
- Link-wide activation (one set for every port of a link) is not
  designed; until it is, ports that share a link take no changes.
- The 64 KiB bound of a certificate File rules out SLH-DSA-256f
  certificates. Nothing changes here; it is a note for the
  post-quantum track.
- 3c's client command writes File_Size 0 before a certificate.

### 6.15 As built (PR 3b-3, part 1)

3b-3 is cut in two. This first part is the activation with durable
storage and the validation moved off the guard; the second is the start
from stored certificates, the storage probe at start, the application's
port API and the audit hashes. It stays closed: no real link says it can
change.

**Where the note was wrong or silent, and what was built.**

- *A link prepares, then swaps.* `ScPortStatus::activate` is gone. A
  link's `prepare(&changes)` checks what waits and builds all it would
  run on, with no guard held; what it returns (`ScPortSwap`) is swapped
  in under the guard, at once and with no verification, and hands back
  the work on the connections (`ScPortReconnect`), which the server runs
  after the reply. A link that runs on rustls prepares through
  `ScNodeTlsConfig::prepare_port_changes`: the candidate's `verified`,
  by the system clock, around the held key with every other setting
  carried over. The object takes the values as the copy in effect only
  when the swap is made for exactly the values prepared
  (`ScPortPrepared`: port, generation and values), and only on a port
  that still takes changes.
- *Storage is required.* A port takes changes only on a server with a
  ReinitializeDevice handler and an `ScPortPersistence`
  (`ServerConfig::sc_port_persistence`, set from `ServerBuilder` or
  `ScServerBuilder`); with either missing its rows are read-only, as
  3a made them without the handler. A written value could otherwise
  never survive a restart.
- *The order of an activation, reconciled.* §6.5 stages the save off
  the guard before the hold; the 3b-2 review put the save after the
  generation check under the guard. Both hold with no storage call under
  the write guard: the first pass (`ScPortGate::stage_activation`)
  copies what waits under a read guard, asks the policy and has the
  link prepare with no guard, then takes the gate's turn (one activation
  at a time, so no two interleave a save and a roll-back), checks the
  generations again under a read guard, and saves on the blocking pool.
  The one hold of the write guard then checks the generations a last
  time and runs the B/IP check, the handler, the B/IP activation and the
  swaps. Still under the guard, each port saved and not swapped (refused,
  or never reached) is compared with the values in effect
  (`Staged::left_ahead`); a port swapped leaves the list as its swap is
  made. After the hold, with neither the guard nor the
  DeviceCommunicationControl slot held, the ports that differ are saved
  back to those values (`Staged::settle`), and only then is the reply
  returned and the turn given up. The settle reads nothing: a link
  published again between the guard and the settle reaches storage
  through none of it, and a port swapped is never saved again (the
  review's S2). A failed save, or a refusal after it, answers an Error
  with storage back in step; a failed roll-back is logged at warn and
  counted (`ScPortDecisionCounters::storage_rollback_failures`). The
  roll-back target is the values in effect under the guard, which is
  what the earlier storage held once a start loads from it.
- *What a stop part way leaves.* Before the save: nothing changed.
  During it: the file backend replaces the file whole, so the old or the
  new state. After the save and before the swap (a crash, or a request
  dropped at stop), or after a refusal and before the roll-back: storage
  holds the values this request saved, which its link checked and
  prepared and the policy allowed for that generation, while the
  requester was never told they took. The next start runs them and
  checks them again first (§6.6). This is the worst case §6.5 already
  accepts for a failed roll-back, and the one a lost SimpleACK
  followed by a restart gives. A commit marker would not remove it: it
  needs a second storage call after the swap, whose failure or a crash
  before it leaves the mirror case (values in effect that storage does
  not hold). After the swap: storage and the copy in effect agree.
- *Saves at stop.* A save runs on the blocking pool, so a request
  aborted at stop leaves one it began running, and a server built again
  in the same process could load the port's storage, or make its own
  save, before it lands. The gate counts each save from before its spawn
  until its closure ends (`Saves`, as stop counts released stages,
  #2495), and stop waits, once the requests are joined, for the count to
  reach zero, for at most 5 s. Storage that hangs past that is logged at
  warn and left: its save may land after stop returns, holding what the
  aborted request saved or was putting back. A count and not the join
  handles: the request awaits its handle for the result, and a handle is
  awaited once.
- *Ports activated ahead of a later port's refusal* stay in effect, as
  3b-1 built it; their storage holds them, and their links reconnect
  even though the reply is an Error. A swap is refused only when a link
  changed since its preparation.
- *Reconnect.* The links swapped reconnect once: when the reply has
  been handed off, ahead of the handler's after-reply hooks, or, when
  the request drops that work unrun (the reply never handed off, or the
  request itself dropped), two seconds after the drop. The work is made
  under the guard and held by the request until its storage has settled,
  so no link reconnects before the reply leaves, however long the settle
  takes. The server runs it on a runtime worker; it must not block.
- *VALIDATE_CHANGES* has the link check a copy made under a read guard
  after the policy's decision, with no guard held (`ScPortVerdict`); the
  port records the verdict only while its generation is still the
  copy's, else OBJECT / BUSY and nothing recorded. A
  WritePropertyMultiple that writes a value and then validates in the
  same request therefore gets BUSY for the validation: the copy was made
  before its writes. Validate in a request of its own. The verdict keeps
  the link's words on a refusal as the connection records keep a link's
  words: printable ASCII, cut to `MAX_ERROR_DETAILS` characters, held in
  place. This stack's own refusals are within that bound already. A
  debug line shows more of them (512 bytes, cut at a character
  boundary), escaped, never raw: they are the link's, as the
  preparation's and the swap's refusals are. The
  verdict then has nothing to drop: a request carries it beside its
  decisions, and an owned string there grew the drop of the audit every
  WriteProperty builds, which cost 26 instructions a request in
  `perf-counts`.
- *The reconnect is an after-reply hook*, the first, not a field beside
  them: every confirmed request's future holds that value, and a field
  of its own made each request 8 octets larger and 12 instructions
  dearer.
- *`check` asks `prepare` by default* and drops what it builds, so the
  two answer alike for a link that implements only `prepare`; the TLS
  helper's `check_port_changes` already works that way.
- *An aborted certificate write is not recorded.* The AtomicWriteFile
  budget is checked before the write, so nothing changed; an Abort has
  no class and code for a record's result, and a record would have to
  invent one the wire never carried. The decision, when one was made,
  is logged and counted, as for every File.
- *`own_chain_acceptance`* is documented as a diagnostic only, never
  asked for a validation, activation or start, and never with the lent
  BACnet clock. The link's status and record code lives in
  `bacnet_transport::sc`, outside `sc_tls`, so it cannot reach
  `acceptance::of`, which takes a time and is private to `sc_tls`.
  Nothing built here calls either.

**For the later parts.**

- *3b-3, part 2.* Start builds the link's configuration from stored
  certificates through `verified_or_outside_validity` (the candidate
  leaves no other way), reports a set refused at start and runs what
  §6.6 states instead; publishes the Files and the copy in effect with
  the stored PEMs; probes the storage at start (a save of the loaded or
  the builder's state) and says when SC port changes cannot be activated
  on it; adds the application's port API (§6.4's table) through the
  same staged path and turn; and adds the GENERAL record's SHA-256 of
  each activated File, from the copy in effect
  (`sc_port_snapshot`). It also warns at start when the stored
  set differs from the one the application configured, and makes
  `storage_rollback_failures` readable through the port API.
- *Part 2 merges before 3b-4 lets any link answer `can_change() ==
  true`.* Until a start runs what storage holds, a WARMSTART (or any
  restart) publishes the application's configuration again while
  storage keeps the set activated: the device would run what was
  configured rather than what was activated and acknowledged, and
  storage and the copy in effect would differ with no reply to say so.
- *Link-wide activation* (more than one port on a link, refused today
  by 3b-2's rule) needs a store for each port: `FileScPortPersistence`
  refuses a second port.
- *3b-4.* The live link's `prepare` and swap (fresh resumption state,
  the reconnect sweep, the listener and discovery turned back on) and
  the hub-chain check. Its `prepare` lives where the configuration does,
  under `sc_tls`, beside `acceptance::of`: it must ask through the
  candidate only. Its reconnect work must not block (the server runs it
  on a runtime worker): it spawns the reconnect sweep and returns.

### 6.16 As built (PR 3b-3, part 2)

Part 2 is cut in two again, by size: this PR is the start from storage
and the storage probe; the application's port API and the audit hashes
follow in the next. It stays closed: no real link says it can change,
and no real link can run a stored set, so a real link that finds one
refuses the start.

**Where the note was wrong or silent, and what was built.**

- *A link restores.* `ScPortStatus` gains `restore(&stored)`, which
  checks what storage holds as `prepare` checks what waits, but with the
  TLS library's start verdict, and returns the swap with the refusal a
  date alone would make (`ScPortRestore`); and `certificates()`, the set
  the link was built with, public material only. Both default to a link
  that can't: `restore` refuses and `certificates` names none. A link on
  rustls restores through `ScNodeTlsConfig::restore_port_certificates`,
  which asks the candidate's `verified_or_outside_validity` and nothing
  else; the stored accept setting decides the server role.
- *Where the start runs it.* One step, `sc_port_start`, after the link's
  start and before target Audit installs, while the database is still the
  start's own, so no guard exists to hold: storage is read and probed on
  the blocking pool, and the link's check runs inline as an activation's
  `prepare` does. A refusal lets the link go and hands the database back,
  as target Audit's refusal does. Every path that publishes an SC port
  passes it:
  1. a server on a link of its own: `BACnetServer::start`,
     `ServerBuilder` and `ScServerBuilder` (`network_port::start`
     publishes);
  2. a server seated on an endpoint's node, whose session publishes the
     ports before it seats the server;
  3. WARMSTART and COLDSTART: the server answers and runs the
     application's handler; the restart itself is the application's, a
     new start by path 1 or 2. Nothing republishes a port in process;
  4. the Python server and endpoint, which start through 1 and 2 and
     have no storage setter yet.
- *Stored state wins*, with §6.6's checks in this order: a load that
  fails refuses; a port that shares its link with another can't run a
  stored set and refuses; an enable stored on for a function the link
  was not built for refuses before the link is asked; the link's
  restore, whose refusal refuses; and at the install, a stored set on
  ports another lease holds refuses. The
  refusal names the port, the class, code and property, and the link's
  words, escaped and cut at 512 bytes, and says the built certificates do
  not stand in. When the stored certificates win and differ from those the
  link names, the start logs both sets' SHA-256 fingerprints (of each
  certificate's DER, by the TLS library's digest; without `sc-tls` only
  their lengths).
- *Expired alone* is logged at warn and becomes the port's
  Command_Validation_Result (CERTIFICATE_EXPIRED, naming
  Operational_Certificate_File), dated by the database clock for display
  only, until the next VALIDATE_CHANGES. That is what "shown in the rows"
  became.
- *Put in force with the server's own token*, of a new kind,
  `ScPortChangeKind::Start`, which no policy is asked about and no
  counter counts. `ScPortStartup::start_sc_port` is all or
  none: it checks each certificate File can hold its certificate, makes
  the link's swap, then sets the copy in effect, both enables and the
  Files. The links reconnect once nothing is held.
- *With nothing stored* the set the link names goes into the Files and
  the copy in effect, so they say what runs; a link that names none
  leaves them empty, as before.
- *The probe.* For each port that could take a change (claim 24 or
  later, a link of its own that can change) on a server with a handler
  and storage, the start saves what is now in force through the one
  counted save. The first failure turns activation off for every port:
  a save the storage refused (`StorageRefused`, with its words), or a
  link that names no certificates, for which storage is never asked
  (`LinkNamesNoCertificates`). The one rule is
  `ServerConfig::sc_port_activation` (it replaced
  `activates_sc_port_changes`); the outcome is logged (warn with the
  reason when refused) and readable through
  `BACnetServer::sc_port_activation()` (`ScPortActivation`). It follows
  what the server holds: a start whose ports another lease holds reports
  `NoPortTakesChanges` even when its probe saved. With no port that
  could take a change, activation stays off, so a link that begins to
  say it can change takes nothing before the next start. The probe's
  record marks what the configuration gave as such, so a later
  configuration replaces it (§6.6). Once a direct-connect setting has been
  activated the stored two win: a link rebuilt without direct initiate or
  accept then refuses the start (the stored enable is on, but the link was
  not built for it) until the storage is cleared; turning the enable off
  through the port (a write and an activation, or the port API's `stage`
  and `activate`, §6.17) before the rebuild avoids it.
- *The warning that stored values differ* is one for each part that wins
  and differs, the certificates' with both sets' fingerprints and the
  settings' with both pairs of enables. It says that the configured ones
  are ignored until the port's storage is cleared. A part the
  configuration gave is never named.
- *Saves at stop.* The count of saves is made at start and handed to the
  gate, so the probe's save and the activations' are one count; the
  start awaits its own. `wait_at_stop` returns at once with none counted
  (the part 1 review's note). A start dropped while its probe saves
  leaves that save running uncounted on the blocking pool. A new start in
  the same process may load by then, so `ScPortPersistence` asks every
  implementation to hold a load until a save still running has ended; the
  file backend does, through the same value or a clone of it.
- *Not verified.* The probe's stop at its first failure across several
  ports, and swaps across several ports in one start, have no test: two
  SC ports on one link always share it today, and a shared port takes no
  change.

**For 3b-3, part 2b.** The application's port API (§6.4's table), Rust
and Python, through the same staged path and turn, refused once stop has
sealed the server, with `storage_rollback_failures` readable through it;
the GENERAL record's SHA-256 of each activated File, from the copy in
effect; `sc_port_activation` and a storage setter in Python. Built in
part 2b, except the Python side: §6.17.

**For 3b-4.** Carried forward to §6.17.

### 6.17 As built (PR 3b-3, part 2b)

This part is the application's port API in Rust and the digests in the
activation's Audit record. It stays closed: no real link says it can
change, so on a real link every call is refused as activation off.

**What was built.**

- *The port API* is `BACnetServer::sc_port(instance)`, a `Copy` handle
  (`ScPortControl`) with `stage(ScPortStage)`, `validate()`,
  `activate()` and `storage_rollback_failures()`. Each call runs as a
  task in the server's request task set, so a caller that stops polling
  holds up no request and stop aborts it as it aborts a request; once
  stop has sealed the server a call is refused (`ScPortApiError::Stopped`).
- *No second path.* A staged value is written under the write guard
  through the request's own commit (`ScPortWrites`), with a decision the
  application's call makes in place of the policy's: the target is
  judged again under the guard and the change is made with the gate's
  token or refused. The token's rule is not touched. A certificate is
  judged before the guard by the TLS library, as an AtomicWriteFile's
  octets are (`sc_port_files::unfit`), and replaces the File as a peer
  replaces it: File_Size 0, then the data, in one hold of the guard.
  A validation is the link's verdict on a copy made under a read guard,
  taken with no guard held, and recorded as a write of
  VALIDATE_CHANGES records it; the call returns the port's
  Command_Validation_Result. An activation runs the first pass that
  follows a ReinitializeDevice's decision (`ScPortGate::stage`, split
  out of `stage_activation`: the link prepares, the turn, the
  generation check, the one counted save), then under the write guard
  the generation check (`check_staged`) and the swap, and the roll-back
  of storage after a refusal, then the reconnect with nothing held.
- *Logged and audited.* Each call is logged at info as the
  application's. No policy is asked and no allow is counted, but a call
  refused for want of a decision (a write that landed meanwhile, or a
  target that changed under the guard) counts in `deny_total`, as any
  change reached with no decision does. A stage and a
  validation are recorded as the writes they are, an activation as the
  GENERAL record a ReinitializeDevice's makes, all from the local
  device with no invoke ID. A refused certificate is recorded as the
  failed write of the File's data, which keeps what it held.
- *One rule decides.* Each call is refused while
  `ServerConfig::sc_port_activation` says no change can be activated
  (`ScPortApiError::ActivationOff` carries the reason), so nothing is
  left waiting that could never take effect. An instance with no
  BACnet/SC port, a port that takes no changes, a port that lends a hub
  (for a certificate) and an activation with nothing waiting are each
  refused with their own variant (#2886). Every other refusal is the
  class and code a peer's request would get.
- *The digests.* The activation's GENERAL record (both routes) names the
  SHA-256 of each certificate in effect once the swap is made or
  refused, read from the port's copy in effect
  (`sc_port_snapshot`), never from the request or what waited:
  a refused activation names the earlier set. The activation's info line
  carries the same text. Without `sc-tls` the record gives each
  certificate's length instead, labelled as such.
- *The start's warning.* A start whose ports another lease holds logs
  at warn why it reports `NoPortTakesChanges`.

**Where the note was silent, and what was decided here.**

- A validation is refused like the other calls while activation is off:
  the wire's Command is not writable then either.
- An activation with nothing waiting is refused (`NothingWaits`), where a
  ReinitializeDevice ACTIVATE_CHANGES with nothing waiting is still
  acknowledged.
- A stage writes through the database alone: no COV or event fanout
  follows, as it follows `write_local`. Neither the Network Port nor a
  certificate File takes a COV subscription (SubscribeCOV and
  SubscribeCOVProperty refuse them), both have no event state, and
  neither saves through durable writes. A Network Port that gains COV
  must revisit this.
- A task that panics (a link's check, say) is refused with SERVICES /
  OTHER, as a save that panics is; `Stopped` only when stop has begun.
- An issuer slot other than 1 or 2 is refused with PROPERTY /
  VALUE_OUT_OF_RANGE.
- The generation is checked twice under the write guard, by the gate
  (`check_staged`, which counts the refusal) and by the port's own
  activation; either alone refuses a write that landed after the save.

**For Python (the next PR).** The port API on `BACnetServer` through
`py_async`, `sc_port_activation` readable, and a storage setter (§6.4's
Python row also names a `port_change_policy` keyword). Until 3b-4,
a Python server runs only links that take no changes, so its calls are
refused as activation off.

**For 3b-4.**

- *The stored set before the first handshake.* A real link connects
  before the start's step runs (`ScServerBuilder` dials before it starts
  the server, an own link starts in `network.start()`, a node's link
  before the seat). Swapping afterwards would let connections made on the
  built trust stand, a removed issuer included, so the live link must
  take the stored set before it first connects: load and restore in the
  builder ahead of the dial, or hold its connections until the start's
  restore. Until then a stored set on a real link refuses the start.
  This is a hard gate on whichever PR first implements `restore` on a
  real link: the stored set is in force before the link's first connect,
  the hub dial and direct accept both (Decision (lead, 2026-12-13): a
  follow-up, not part 2a; today the window opens only with a stored set
  on a real link, which refuses the start before any request is
  served).
- *A port with a lent hub.* Its certificate writes are refused (the
  hub's TLS configuration is the application's), but a stored set on it
  is not refused at start. A blanket refusal would refuse every restart
  once the probe or an enable-only activation has saved the port, so
  the rule needs a choice: refuse a stored set whose certificates differ
  from the link's, or take only the enables from storage and the
  certificates from the link.
- *The live link's* `restore`, `certificates`, `prepare` and swap, and
  the hub-chain check (§6.15).
- *Reconnect* captures its own runtime `Handle` instead of calling
  `tokio::spawn`, and its doc says the fallback never runs during runtime
  shutdown.
- *Link-wide activation* needs one store per port:
  `FileScPortPersistence` refuses a second port.

### 6.18 As built (PR 3b-4, part 1)

3b-4 is cut in two by size. This first part is the hub path: a link
built by `ScServerBuilder` runs the stored set from before its first
connection and takes its port's certificate changes, with the hub-chain
check and the reconnect sweep. The direct path, the endpoint's and
`ScHubDialer`'s links, the lent-hub rule, the reconnect's runtime handle
and one store per port follow in part 2.

**What was built.**

- *The port's TLS configuration* is `ScPortTls` (`transport/sc_tls/port_tls.rs`):
  the configuration in effect, its generation, the stored set put in
  force before the first connection, whether a hub dial has begun, and
  the chain the hub last presented with the name it was dialled at. One
  leaf mutex, held for a copy or a replacement; no I/O, verification or
  await under it. `ScPortTls::connect` dials the hub through it and
  gives the unstarted transport, whose connector redials through it, and
  binds the transport's port view to it.
- *The gate* (Decision (lead, 2026-12-13)). `ScServerBuilder::build`,
  once the database is prepared and before its first dial, loads port
  storage on the blocking pool and puts the set in force on the
  configuration (`sc_port_start::restore_before_dial`,
  `ScPortTls::restore_stored`): the TLS library's start verdict by the
  system clock, the start's refusals in the start's words (storage that
  can't be read, a set stored for a port that shares the link, a set the
  link refuses, an enable stored on), and the warning that the stored
  set differs from the built one. Every refusal comes before any
  connection. Once a dial has begun, `restore_stored` refuses. The
  start's step 2 then asks the link to restore the same set
  (`ScPortTls::restore_at_start`): it runs already, so the swap changes
  nothing and the start reports the date verdict saved at the build; a
  different set (storage changed between the two loads) is refused, since
  the link has connected under what it runs. Holding connections until
  the start was not needed.
- *Which link takes changes* (`ScLinkMonitor`, `transport/sc/port_status.rs`).
  A link restores a stored set once it has started, is bound to a port's
  configuration and holds no direct function; it takes changes when it
  also reconnects, which the sweep needs (`ScServerBuilder::reconnect`).
  `with_connector`, `with_failover_connector` and `with_failover` unbind
  it: a socket or dial of the application's own reaches a hub. An unbound
  link names no certificates, refuses a stored set and takes no change,
  as before.
- *The certificates in effect* are the leaf and each CA as one PEM block
  (`Material` now keeps each CA's DER as given); a chain longer than the
  leaf or more than two CAs does not fit the Files, so the link names
  none and the probe reports `LinkNamesNoCertificates`. A set restored
  or activated is named as written. The PEM is written here, standard
  base64 at 64 characters a line, and read back through the TLS
  library's reader in the tests: no dependency gives an encoder.
- *Prepare* refuses an enable turned on (the link holds no direct
  function), builds the configuration through
  `prepare_port_changes` (the candidate's `verified`, by the system
  clock), and then runs the hub-chain check: the new configuration's own
  hub verifier stack, the one its hub dial installs below the observing
  wrapper (chain limit, the library's chain and date checks, the name
  check and pins), now kept in `ClientConfigs`, asked about the chain the
  hub last presented, at the dialled name, by the system clock. The
  chain is kept from accepted and refused attempts alike, each with its
  dial's verdict (the dial came through) and generation, and the
  rule of §6.5 applies. Part 2 keeps the last chain taken beside the
  latest one, so the latest no longer stands in for it (a stranger's
  chain after the real hub's weakened the check before): a failure is CERTIFICATE_INVALID on
  Issuer_Certificate_Files only for a chain taken under the running
  generation; any other failure goes ahead with an info log. A dial the
  hub refused after this end's verifier passed counts as not taken, which
  can only let a change through. A resumed dial gives the chain of the
  session it resumes (tested). With none held the activation goes ahead and
  the link logs at info that the hub was not checked.
- *The swap* checks that no swap was made since the preparation, then
  replaces the configuration and the certificates and moves the
  generation on. Every configuration it installs has new TLS
  configurations, so nothing made before resumes (tested: resumed before
  the swap, full after). The reconnect only sends the new generation on
  a watch: it neither blocks nor spawns.
- *The sweep.* The hub receive loop watches that generation, subscribed
  before its task is spawned. When it moves, the loop retires the hub
  connection (Disconnected with `LocalClose`, which the connection row
  does not count as an error), closes it with 1000 and lets recovery
  dial again through the configuration. A hub dial notes the generation
  it began under; one that finishes after a swap is closed before the
  transport takes it, and recovery tries again. A sweep sent while
  recovery runs is seen on the next connection, which is then made once
  more: a spare reconnect, never a connection on the old trust.
- *Stop and an activation.* The swap is synchronous under the guard and
  the reconnect a watch send, so neither waits on the link. The sweep's
  branch is off while stop's Disconnect-Request is out, and checks the
  state again when it is taken, as the heartbeat's does, so a sweep
  ready in the same poll as a stop's Disconnecting leaves the stop
  waiting for its Disconnect-ACK (tested on Tokio's paused clock). A
  sweep after stop reaches no receiver. A stop during the recovery a sweep
  started ends it as any stop ends recovery.

**Where the note was silent, and what was decided here.**

- *No hub chain note in Command_Validation_Result.* `check` answers only
  a refusal, so "the hub was not checked" is the log line alone; carrying
  it into the result needs a change to `ScPortStatus`.
- *Reconnects are required.* A link without them would lose its hub at
  the first activation and never dial again, so it takes no change; it
  still restores a stored set before its first dial.
- *The swap does not check the hub chain again.* A dial that keeps a
  new chain between `prepare` and the swap is not seen by that
  activation: the window is inside one activation call, and the next
  activation checks the new chain.
- *The PEM text of a built link* is what this stack writes from DER, not
  the text the application loaded: comparisons with storage are of whole
  files, so a stored set from another writer whose text differs only in
  layout reads as different at start, and logs the warning.

**Not built here, and the window it leaves.** Links built without
`ScPortTls` (an application's own `TlsWebSocket::connect` and
`ScTransport::new`, `ScHubDialer`, the endpoint's `ScHubLink`) and every
link with a direct function still connect before the start finds a
stored set and refuses it: the window of 2026-12-13, unchanged. No link
that implements `restore` has it.

**For 3b-4, part 2.**

- The direct path: direct dials and the listener's accept through the
  port's configuration, the pool closing a session from an older
  generation at admission, `retire_all` in the sweep, the listener and
  discovery re-opened or sealed by the enables; then a link with direct
  functions restores and takes changes.
- `ScHubDialer` and the endpoint's SC link bound to the configuration,
  with the stored set restored before `link.open` (the endpoint's
  files are another stream's at the time of writing).
- The lent-hub rule (Decision (lead, 2026-12-14)): a start takes only
  the enables from storage and the certificates from the link, and logs
  at info when they differ.
- The server's reconnect fallback captures its runtime handle rather
  than calling `tokio::spawn`, and says it never runs during runtime
  shutdown.
- One store per port: `FileScPortPersistence` takes a second port, with
  the same counted save, writer exclusion and durable publish.

### 6.19 As built (PR 3b-4, part 2)

This part is the direct path, `ScHubDialer` and the endpoint's link,
the lent-hub rule, the reconnect's runtime handle, one store per port,
and two review items of part 1.

**What was built.**

- *Direct dials and accepts through the port.* `with_direct_port_tls`
  sets a link's direct dialer and discovery on the port's
  configuration, and `DirectAcceptConfig::for_port` its listener. Each
  dial and each accept takes the configuration in effect when it
  begins, with its generation (`PortTrust`); the registry admits the
  connection under its own lock only while that generation is in effect
  and the connection's role is on. A connection from an older
  generation, or for a role turned off since, is closed at admission and
  replaces no member: its peer sees a Disconnect-Request and no NPDU is
  taken (tested over real TLS, an accept begun before a swap whose
  Connect-Request comes after it). A direct dialer or listener of any
  other configuration unbinds the link, which then takes no change.
- *The swap* retires each direct connection the port no longer admits
  (`retire_unadmitted`, from the activation's reconnect): one made under
  an older generation, or for a role now off. Each member keeps the
  configuration and generation it was admitted under, so one admitted
  between the swap and its reconnect stays (review of part 2). Turning
  accept off seals the listener: it still holds its socket, and closes
  each new TCP connection before TLS; turned on, it takes peers again.
  Turning initiate off stops discovery's dials and the send path's
  direct route (a unicast goes to the hub with no Address-Resolution);
  on, they run again. The registry is not sealed by either, so each can
  turn back on. A connection closed at admission is logged at debug.
- *Every swap counts.* A swap of the direct-connect settings alone
  leaves the generation (nothing to sweep) but moves a swap count, and a
  preparation made before any other swap is refused at its swap. A
  certificate change prepared while accept was off skips the serving
  check, so it may not run once a later swap has turned accept on
  (review of part 2).
- *A dialer of the link's own.* `with_direct_tls` or
  `with_custom_direct_dialer` after `with_direct_port_tls` forgets the
  port: discovery no longer follows its initiate setting, and the port's
  activations no longer retire the link's members.
- *Storage before the first connection.* A link with direct functions
  bound to the port restores the stored set, enables included, through
  `ScPortTls::restore_stored` before its first dial or accept, and
  takes changes. The server's builder has no direct function, so a
  stored enable on refuses its build, as it refused before.
- *The lent-hub rule* (Decision (lead, 2026-12-14)). A port whose
  declaration lends a hub runs the certificates its link was built with,
  and takes only the enables a change stored: the copy in effect and the
  Files hold the link's certificates. The probe's save keeps certificates
  a change stored, as a change's (§6.6); this replaced its saving the
  link's there, which lost an earlier removal of an issuer. The start logs
  at info, with both sets' fingerprints, when storage keeps others.
- *The reconnect fallback* takes the runtime handle when the activation
  is made and spawns on it at drop, wherever the drop runs; with no
  runtime it runs the reconnects at once. It never runs while that
  runtime shuts down: a task spawned then is dropped unpolled.
- *One store per port.* `FileScPortPersistence::with_port` gives a port
  a file of its own (two paths name one file when their directories are
  one once canonicalized), with its own lock held across each load and save,
  so two saves of one port never overlap and another port's file is not
  held up. `new`'s file serves the first port that uses it and refuses
  any other, saying to give it its own file; before this, a second port's
  save replaced the first port's file. The server's counted save covers
  each port's save as before. A link with more than one port is still
  refused at start.
- *`retire` checks for a stop under the connection's lock.* A sweep or
  an exhausted rejection NAK that finds Disconnecting there leaves the
  state and the socket to the stop; the heartbeat timeout does the same
  (tested on a multi-thread runtime, the stop set while the sweep waits
  for the lock).

- *`ScHubDialer` and the endpoint's link* (Decision (maintainer,
  2026-12-14)). `ScHubDialer` makes one `ScPortTls` from the
  configuration it is given, dials every hub through it (the first
  dial, and each redial of either hub), and binds the transport to it;
  a clone of the dialer makes its own from the same configuration, so
  two links never share one. `ScHubLink` gives it to its owner
  (`LinkSpec::sc_port`, as a `bacnet-types` trait, `ScPortBeforeDial`,
  so the restore needs no feature of the owner's: a crate built without
  the endpoint's `sc-tls` while another turns the transport's on still
  restores). Before
  `link.open`, a node reads its store from the server builder given to
  `NodeBuilder::server` (`ServerBuilder::sc_port_store`, the
  `sc_port_persistence` the server's start reads, so the two cannot
  disagree) and puts the stored set in force with the SC server
  builder's rule, now public as `restore_sc_port_before_dial`. The ports
  are those of the node's database, or of one built from its identity
  when none was given. A refused set refuses the build before any
  connection; a node without a server has no Network Port object and
  restores nothing. The window of 2026-12-13 is closed for these links
  (tested on a real hub: the stored trust holds from the first dial, a
  refused set makes no connection, the failover hub's dial runs the
  stored set too, and the server's start finds the set running). It
  stays open only for a link the application dials itself.

**For 3c.** The signing request, the claim-24 conditions in place of the
refusal, client commands, and the Python port API (part 2c).

### 6.20 As built (PR 3c, part 1: transport)

This part is the transport's half of §6.8 and the hub unbind follow-up
of part 2's review. The claim-24 conditions of §4.3, the PICS rows and
the end-to-end activation at claim 24 wait: removing the refusal
changes what the Python constructors accept (a claim of 24 on SC is a
ValueError there today), which belongs with the Python work.

- *The signing request.* `ScNodeTlsConfig::signing_request(device_uuid)`
  and `ScPortTls::signing_request` (the configuration in effect) give one
  PEM `CERTIFICATE REQUEST` block, built by rcgen's request builder (now
  an optional dependency under `sc-tls`) and signed by an adapter over
  rustls's signing key, which never leaves rustls. One table
  (`sc_tls/signing_request.rs`) pairs each key's SubjectPublicKeyInfo
  identifier with the request's algorithm and the one rustls scheme; a
  row matches when rustls's own `public_key_to_spki`, given the row's
  identifier and the key's bits, makes exactly what rustls gave, as the
  ML-DSA check of #2872 does, so no identifier is built or parsed by
  hand. The signer is asked for that one scheme and must answer with
  it, and rcgen's encoding of the public key must equal rustls's before
  anything is signed. Subject CN is the Device_UUID's 8-4-4-4-12 text;
  the operational certificate's DNS, URI, email and IP names are asked
  for, and a name those forms cannot carry (not ASCII) is left out.
  Refusals are `ScSigningRequestError::Key`, naming the key's type as
  its public half reads (`ScPublicKeyAlgorithm`).
- *A runtime dependency.* rcgen is now built into every `sc-tls` build,
  and its `aws_lc_rs` feature turns on `aws-lc-rs/aws-lc-sys`; the
  parked FIPS build (#2899, 0.18.0) must account for it.
- *Tests.* For P-256, P-384, P-521 (added to the test PKI), RSA-2048,
  RSA-3072, Ed25519 and ML-DSA-44, -65 and -87: the request's
  SubjectPublicKeyInfo equals rustls's `public_key()` byte for byte, its
  signature algorithm is the key's pairing, and the provider's own
  verifier for that pairing accepts the signature and refuses an altered
  request; the signer is offered exactly the row's scheme. A secp256k1
  key, a key with no public half, a key whose signer offers nothing and
  one whose signer answers with another scheme are refused.
- *Hub unbinds.* `with_failover`, `with_connector`,
  `with_failover_connector` and a listener of another configuration go
  through one helper, `forget_hub_port`, as `forget_direct_port` does: the
  hub's port is forgotten with the membership it took, unless the
  link's direct dials or its direct listener still go through that port.
  `forget_direct_port` keeps a port the listener accepts through as well
  (review of part 1).

The server's half, the claim-24 conditions and a Python node's restore
came with part 2a (§6.21).

### 6.21 As built (PR 3c, part 2a)

A BACnet/SC device can claim 24, in Rust and from Python. The refusal
went outright: `HIGHEST_WITH_SECURE_CONNECT`, `check_data_link`,
`RevisionError::SecureConnectPort`, the object's own refusal and
`PicsConfig::check_claim`.

- *The conditions* (`server/sc_port_claim.rs`) apply to each SC port of a
  device that claims 24 or later, and each has its own text. §4.3's five:
  storage; a ReinitializeDevice handler; a key a request can be signed
  with, named by type when it can't; one identity certificate and at most
  two CAs; whole-second timers, the reconnect waits among them. Beside
  them, so that no device claims what it can't carry out: the link
  reconnects (§6.18 found that an activation needs it); its every dial
  goes through one `ScPortTls`; no other port shares it; the port is the
  one of the server's own link, so a device that only sits beside a
  router's SC port stops at 23; and a device on an SC link has its port.
- *Storage that can never keep a change* refuses the claim too (Decision
  (maintainer, 2026-12-16), "Refuse if it never can"). It amends the
  decision of 2026-12-12 that a start probe which can't save is no
  refusal, for that case alone: the device would claim what it can never
  do. `ScPortPersistence::save` says which failure it met
  (`ScPortSaveError`), so an application's own storage decides for
  itself, and the server reads no error kind and no text. The file backend
  says `NeverDurable` where the platform has no directory sync (Windows,
  until #3078 wrote its rename through; now only a platform that is
  neither Unix nor Windows), where the file system can't synchronize a
  directory, and on a Unix-like system with no checked open, whose load is
  refused before that. Everything else is `Failed`, such as a full disk, a directory the
  process can't write to, or a directory sync that was tried and lost: the
  device starts with its port read-only, and
  `ScPortActivation::StorageRefused` says so. (A directory of the wrong
  owner or mode is `Failed` too, but its load has refused the start
  already.)
- *Before the first dial.* One function, `restore_before_dial`, checks
  the settings, puts the stored set in force, checks the certificates and
  the key the link would dial with, in that order, so a stored set is
  judged by what it holds, and last makes the probe's save, so storage
  that can never keep a change refuses the claim before anything connects.
  Only a save to the real directory tells. It saves what the start's own
  probe saves, a change as a change, so a dial that then fails loses
  nothing; and that probe still runs on the running link, where a failure
  of the moment is judged. Each start at 24 therefore saves twice. The SC
  server builder, the endpoint's node and Python's server and node call
  it (Decision (lead, 2026-12-16)), the last three through
  `NodeServerBuilder::restore_sc_ports_before_dial`. It takes the ports
  (`ScPortAtStart::of` reads one from an object no database holds yet),
  so a Python node runs it inside its link's open, while its objects are
  still its own to give back. The start checks everything again on the
  running link, the only check for a link the application opened itself.
- *A lent hub's port* whose link has certificates that don't fit the
  Files is refused, never run on the stored ones. It takes the enables an
  activation saved, and none that a start saved.
- *Who put the stored values there* (§6.6): each of the record's two
  parts, the certificates and the direct-connect settings, is the
  configuration's when a start saved it, and gives way to a changed
  configuration at the next one, or a change's, and wins. One type,
  `ScPortInForce`, puts a record over what the link was built with, for
  the start and for the step before the first dial, and says what storage
  is to hold then. What a port that lends its hub keeps in storage and
  does not run is beside its copy in effect, so the digests an activation
  logs stay those of what runs. The file format carries both marks in its
  flags; no release had the format before.
- *The request* is built with no guard held: at start, and for an
  activation that changes the operational certificate, from the
  configuration the link prepared, before the swap. Once the swap is made
  nothing undoes it: when the request could not be built, the activation
  stands, the File keeps the request it held (for the same key, with the
  old certificate's names), and a warning names the port and the reason.
  `ScPortStatus::certificates` and `signing_request` return the refusal
  in words, which replaced `ScPortActivation::LinkNamesNoCertificates`.
- *A lent hub's Files* read Read_Only FALSE again (decision 12 of §10.1),
  and every write to them is refused before the policy is asked, with the
  reason logged once.
- *The PICS* describes the port when the device claims 24: the writable
  rows, the one Command value, that no change is allowed without a
  policy, where what was activated is kept, and a lent hub's refusal. A
  server whose start turned activation off says so and why, without the
  storage's own words, and lists no writable row, File or Command value.
  It says the policy is asked only when the gate asks it: both take the
  policy from `ServerConfig::sc_port_change_decider`, which passes over
  one whose `ServerPolicy::decides_sc_port_changes` is false and any
  behind `MutationPolicy::DenyAll`.
- *Python.* `BACnetServer.sc` takes `port_change_policy`,
  `certificate_storage` and `reconnect`, which it did not have: its
  link never redialled, so no activation could have worked. It now dials
  through `ScHubLink`, as a node does. `BACnetNode.sc` takes
  `port_change_policy` and `certificate_storage`. The callable gets an
  `ScPortChangeContext`, runs on the blocking pool with no lock held, and
  denies on an exception or anything but a bool. A keyword nothing would
  use is refused: without an SC port, on another link, on a silent node, a
  policy below 24, and a callable beside a `mutation_policy` that refuses
  every write. A second SC port at 24 is refused as it is added, since an
  added object can't be removed. `ScEndpoint` stayed at 23, with a message
  that named `BACnetNode.sc`, until #3192 removed it.
- *Python reads the start's decision* with
  `BACnetServer.sc_port_activation()`, a dict; a node's server has it too.
- *A port added late.* No publication reaches a port added to a database
  that is served already, so `ObjectDatabase::add` refuses one at claim 24
  and later, and says to add it before the start.
- *A node's two claims.* The ports are judged by the claim of the database
  that holds them. A node given a database of another claim than its
  identity's is refused as it is built, before its link opens; before this
  the start found it, after the dial.
- *Not built.* §4.2's refusal of a claim change while a change waits: no
  call can reach it.

**For part 2b.** The application's stage, validate and activate calls in
Python; the typed client flow in `bacnet-ops` and its Python form; the
CLI's `sc-cert` command.

### 6.22 As built (PR 3c, part 2b: Rust)

- *An application that dials its own link* has one public call for the
  step before the first dial: `ScPortInForce::before_dial(stored, link,
  profile)`. It takes the stored record, if any, the link's
  `ScPortBeforeDial` view and the port's `ScPortProfile`, and applies
  §6.21's rules. A changed part wins and a configured part gives way. A
  port lends its hub when its profile says so (`ScPortProfile::lends_hub`),
  not by a flag the caller could state wrongly, and the server passes the
  same profile. A lent hub runs its link's certificates and takes only
  the enables an activation saved. An enable
  stored on for a function the link was not built for is refused,
  naming its row. `to_dial()` is what the link restores before it dials
  (none when nothing stored changes it), `record()` what storage is to
  hold, and `direct_connect()`, `certificates()` and `kept()` say the
  rest. The server's `restore_before_dial` and the start call the same
  core, so there is one implementation; no `doc(hidden)` item was added
  (#2929). One check stays in the server: that a stored certificate set
  is one the link's TLS library reads. It needs that library, and a link
  that restores a set checks it there too.
- *The client's steps* are `bacnet_ops::sc_port` and four `Device` calls,
  each its own (Decision (lead, 2026-12-16): an activation cuts the
  device's connections and nothing on the client undoes it, so no call
  runs on to one).
  - `sc_port` reads the port once, in one ReadPropertyMultiple: its
    network type, the three certificate Files, the signing request's File
    and Changes_Pending. A port that isn't SC at 24 or later, or names no
    Files, stops there.
  - `stage_sc_certificate` checks the PEM first. Then, with nothing
    sent, it refuses a port read at another device than the handle's
    target, or a following handle that has moved since the read
    (`OtherDevice`), and a certificate whose AtomicWriteFile the client
    could not send (`Unsendable`). That last check is the client's own,
    `BACnetClient::check_request_size`: the request is sized as
    `confirmed_request` sizes it, routed path included, and refused as
    it would refuse it, when it needs segments the peer doesn't take or
    the client doesn't send. Only then does it write File_Size 0 and the
    whole certificate at 0, each in its own turn, since the server takes
    a certificate File only whole (§6.7). The device's Error or Reject
    to the second write is `Emptied`: the File is empty. Either write
    ending any other way is `MayBeEmpty`: the File may be empty, and is
    staged again. That covers no answer, a failure before the request
    went, and every Abort: the client aborts a segmented reply itself
    after the device has done the request, so an Abort never says the
    request was not carried out. A write held back from requests kept
    together (#3231) never went, so the File's state is known: as it was
    for File_Size 0 (`OpsError::Together`), empty for the certificate
    (`Emptied`).
    There is one stager per File: two stages to one File at once can
    interleave, and nothing on the client orders them. It needs
    `sc-tls`, so no build has a weaker check.
  - `validate_sc_port` writes VALIDATE_CHANGES to Command, then reads
    Command_Validation_Result as a `Verdict` (`bacnet-ops-core`): passed
    or failed with the decoded health, raw octets only when it doesn't
    decode. A read that fails after the write is `VerdictUnread`.
  - `activate_changes` sends ReinitializeDevice ACTIVATE_CHANGES.
- *The input check* takes one PEM CERTIFICATE block that the TLS library
  parses, and the slot's kind from its basic constraints: a CA for an
  issuer slot, not one for the operational slot. The transport's
  inspection now reports them (`ScInspectedCertificate::ca`, an
  `ScBasicConstraints`): a CA, not one, no extension, one repeated or
  unparsable, or unread past 64 extensions. No extension is no CA, so
  an issuer slot refuses it, saying the extension is missing. The last
  two are unknown and refused, each saying which. It guards against a
  slip and is stricter than the TLS library for a trust anchor with no
  CA mark. The device's validation judges.
- *The CLI's `sc-cert`* has `stage`, `validate` and `activate`, on a
  profile's desk as `write` is:
  - `--profile` is needed from the first release (#3110).
  - Each step is for a person only. It goes once the device instance is
    typed at a terminal, and neither `--yes` nor `--accept-tier` covers
    it. An activation also needs a profile with dangerous operations.
  - The PEM is checked before anything is sent, discovery included. The
    file is opened without waiting for a FIFO's other end, and the open
    file is what is checked: a regular file, read to at most 64 KiB.
  - Every step names its port and reads it first. An activation with
    nothing pending on it is recorded as not sent: no ReinitializeDevice
    goes, and no password with it. `--password-stdin` is refused there
    before anything is read, as the step is confirmed at the terminal;
    a bare `--password` reads BACNET_PASSWORD or prompts without echo.
  - The confirmation warns when the profile's link is a hub's, or the
    device is on another network.
  - The step is recorded as `sending` before its first write and is not
    sent without that record (#2969); its outcome follows. Nothing goes
    in the ledger, as no step can be reverted. The records carry the
    port, the File and the certificate's SHA-256, and a password only as
    present.
  - A stage that stops after its File may have been emptied says so and
    records `file_state`: `empty` after the device's Error or Reject,
    `unknown` after any other end, an Abort included. A verdict that can't be read after the device took
    the Command fails the command, recorded as `verdict_unread`.
- *MCP* has none of these writes. The tier table keeps a Network Port's
  Command for a person only, and a File's File_Size, a stage's first
  step, is T3 by the File's type, which a plan grant never covers; to a
  File the device's BACnet/SC port names it is for a person only too
  (§6.24). A test pins the refusals with the tool list, so a tool that
  would write a File's data or reinitialize a device changes that test
  first.
- *The request paths* of WriteProperty and AtomicWriteFile in the client
  and the server behave as before: the steps are new callers. The
  client's sizing of a confirmed request now sits in helpers its send
  and `check_request_size` share (the routed path's allowance and the
  request's split), so `perf-counts.yml` runs with `aim=none`. The
  server's change is to its start only.
- *Found while testing.* ACTIVATE_CHANGES with nothing pending is
  acknowledged without the policy being asked, since it asks once per
  pending port; a device on the default policy acknowledges it and keeps
  its connections.

**For later.** Python's stage, validate and activate (the rest of part
2b, §6.23); emptying an issuer slot; DISCARD_CHANGES and GENERATE_CSR_FILE
(#2862).

### 6.23 As built (PR 3c, part 2b: Python)

- *The client's steps* are four `Device` calls over the Rust ones, under
  the same names: `sc_port` returns an `ScPortFiles`,
  `stage_sc_certificate(files, slot, pem)` an `ScStagedCertificate`,
  `validate_sc_port` an `ScPortValidation` holding an `ScPortVerdict`,
  and `activate_changes(*, password=None)` the address it went to. There
  is no call that runs them on (§6.22's decision). A slot is its CLI name
  (`"operational"`, `"issuer-1"`, `"issuer-2"`) and a PEM bytes or str.
  The PEM is checked with `check_certificate` when the call is made, so a
  certificate the slot doesn't take raises ValueError before a Future
  exists. The verdict reads as words with `str()`, its health as the
  `Health` mapping the rows use, and its octets only when they don't
  decode.
- *The password* is taken per call and stored on no object. The binding
  checks it as ReinitializeDevice's is, with no echo in the refusal, on
  the caller's str, and makes no copy of a refused one. Reading the str
  may make CPython build and cache a UTF-8 form inside it, as the old
  `String` extraction did too; that object is the caller's. The
  binding's one copy of an accepted password is cleared when the call's
  Future ends, however it ends. That is the
  binding's part only: `bacnet-ops` copies it into the request, and the
  request's encoding and the copy kept for a retry are ordinary memory,
  not cleared. A test checks every message, `repr` and log line, down to
  TRACE, of a run with a right and a wrong one.
- *Cancellation.* The bridge aborts a call's Future when its asyncio
  Future is done, so a call cancelled by a task's `cancel()` or by
  `asyncio.wait_for` raises CancelledError or TimeoutError, never a
  fault, and what it had sent may still take effect: a stage may have
  emptied the File, a validation may have had its Command taken, and an
  activation may have started. The stubs and the guide say so with the
  faults, and say what to do: read the port with `sc_port` and stage
  again, validate again, or wait for the device and read
  `changes_pending`. A test cancels a stage held between its two writes
  and reads the File empty and the change waiting.
- *The faults* are one tree under `BacnetScPortError`, one class per
  `ScPortFault`, each with the fault's facts as attributes and the
  request's own exception as `__cause__`. Nothing sent is
  `BacnetOtherDeviceError` (`read_at`, `sends_to`, in the link's address
  form) or `BacnetCertificateUnsendableError`; the File empty is
  `BacnetFileEmptiedError`; not known is `BacnetFileMayBeEmptyError` with
  `emptied`; an unread verdict is `BacnetVerdictUnreadError`. `ops_err`
  maps a fault before its timeout rule, so none of them is a
  `BacnetTimeoutError`, and an Abort under a stage stays a
  `BacnetAbortError` cause of a `BacnetFileMayBeEmptyError`. A refusal of
  File_Size 0 is the device's answer and raises as a write's.
- *The application's own port* has `BACnetServer.stage_sc_certificate`,
  `stage_sc_direct_connect`, `validate_sc_port` and `activate_sc_port`
  over `ScPortControl`; `node.server` is the same class. The port's
  refusals that a caller acts on are `BacnetScPortRefusedError` with a
  `reason` (`activation_off`, `takes_no_changes`, `hub_lent`,
  `nothing_waits`); an unknown port is ValueError, a stopped server
  `BacnetStateError`, and the link's own refusal the device's Error as
  `BacnetProtocolError`. The verdict goes through `Verdict::of` on the
  health's encoding, so both paths share one rule for what passes.
- *A failed roll-back* is exposed (Decision (lead, 2026-12-17)):
  `sc_port_activation()`'s dict carries `storage_rollback_failures`, the
  server's count under the Rust accessor's name, since start. Above zero,
  storage holds a set refused after it passed the link's checks, which
  the next start would run. A test makes the roll-back's save fail with a
  handler that makes the storage's directory read-only and then refuses
  the activation (Unix, not as root).
- *The inspection* gives `ScInspectedCertificate.ca` as the vocabulary's
  text, as its other fields are.
- *Tests.* The faults run over real TLS against a device at 24 in
  `tests/test_sc_port_steps.py`: an Error at each write from the device's
  policy, an Abort of the certificate from the AtomicWriteFile budget and
  of File_Size 0 from request admission while the policy holds another
  write, and an unread verdict from a relay that the policy holds, from
  its own thread, once it has seen the Command. No assertion waits on a
  short timeout: the client waits a second for each answer, a Command
  sent again before the hold only asks the policy again, and the
  admission test makes its certificate before it holds a write.

### 6.24 As built (#3117): a certificate File is for a person only

The tier table judges a write by object type and property, so File_Size
was T3 on every File. On a File a port names, File_Size 0 empties a
certificate staged or waiting there: the link runs on until an
activation, but the port's next validation fails, and another person's
stage is undone. Decision (maintainer, 2026-12-17): by reference. Before
judging the write, read which Files the device's Network Ports name,
cached per device, and raise only those to person-only.

- *What is read.* `bacnet_tool::safety::certs` reads the device's
  Object_List, then each Network Port's `ScPortFiles::PROPERTIES`
  (network type, the operational and issuer Files, the signing request's
  File, Changes_Pending), decoded by `ScPortFiles::from_rows`, the decode
  `Device::sc_port` uses, so there is one reader. A ReadPropertyMultiple
  that fails whole is read again a property at a time
  (`Reader::properties_or_each`), as `Device::sc_port` was. The signing
  request's File is raised too: its contents are the device's. A port that
  fails doesn't end the read (#3130): the others are still read, up to a
  second one the device doesn't answer for, so a File one of them names is
  known to be a port's whatever else failed.
- *Fails closed.* When the Files can't be learned, every File write to
  the device is for a person only, and the reason says the tool could not
  learn whether the File holds a port's certificate, then why: the device
  silent, an Abort (never the device's answer, whether it ends the whole
  read or one property's row of a read a property at a time; one for a
  read too long says so), the device's Error or Reject, an Object_List
  read only in part, one that doesn't decode whole or holds no Device
  object, a port with a vendor's network type (values 64 and up, which may
  be an SC port on a device before 24), an SC port that doesn't name all
  its certificate Files, or a signing request's reference that is neither a
  File nor UNKNOWN_PROPERTY (#3130). A list read an element at a time that
  gives one object twice counts as not decoded. A File a port was read to
  name is refused as one all the same. A device with no Network Port, or
  none of SC (a standard type), names none, and its File writes keep T3.
  `ScPortFiles::from_rows` keeps the same line for `sc-cert`: an aborted
  network type or certificate File row comes back as the Abort, where it
  was taken before as the port having no such File, and it wins over the
  device's Error for another row, in any order of rows.
- *One place decides.* The desk's `prepare` reads the Files once per
  preview for a write of a File's File_Size, sets `Planned::person_only`
  and plans it at T3 for the strongest group's reason. The desk's
  `commit` and `revert` refuse a write or revert for a person only for a
  caller that isn't a person's (`Caller::person`), whatever approved it.
  The paths: the TUI's write and revert (a person, confirmed at T3); the
  one-shot `write` and `writem` (at a terminal alone, once the instance
  is typed); `bacnet_write` without a plan, under one, and on a client's
  confirmed retry (refused as `person-only` before anything is asked;
  attached, before the TUI is asked); `bacnet_revert` on stdio and
  attached (left for a person as `person-only`, read after the policy
  allows the entry's address). Attached, the agent's server previews on
  its own memory of the ports and the TUI's desk prepares again on its
  own before sending: when that one knows the File as a certificate's,
  the desk refuses it, recorded, though the server's preview didn't.
  `sc-cert stage` is person-only already and doesn't read the Files
  twice: it writes the port's own Files.
- *`file-write`.* An AtomicWriteFile, outside the desk. To a File a port
  names it is refused, naming `sc-cert stage`, which writes the certificate
  Files of a BACnet/SC port that names all three; the refusal says that any
  other port needs the device's own tool. On a device whose references
  can't be learned it goes from a person alone: with `--profile NAME` at a
  terminal, the reason shown and the device instance typed, recorded in the
  profile's audit log as `sending` first (not sent if that record fails)
  and with its outcome after. After the prompt the ports are read again,
  and a File they now name is refused as above. It is refused off a
  terminal, and without a profile, which leaves no audit log to record it
  in; a failed read of the device's instance is recorded too. On a device
  that names none it goes as before, recorded when a profile is given.
- *`delete-object`* (#3130). The DeleteObject of a File goes as
  `file-write` does, by the same judgement, prompt and records. One a port
  names is refused at a terminal too. The standard has a port's references
  read-only (Addendum 135-2020cc, Clauses 12.56.Y24 to 12.56.Y26), so the
  refusal sends a person to the device's own configuration tool to change
  or remove the port, and to `sc-cert stage` to replace a certificate, with
  the same limit. Any other object is deleted with nothing read. Neither
  the TUI nor the MCP server sends DeleteObject.
- *By address* (#3130). A target given as an address is first read by the
  wildcard instance. Once a person has typed the instance, `file-write` and
  `delete-object` read the ports again by that instance, as a device may
  answer only for its own. A routed station named by its MAC comes with the
  instance of its discovery table row, which any node's I-Am can fill, so
  before the prompt the device is always asked which it is, as a handle's
  first contact asks (`bacnet_ops::device::identify`): by the wildcard
  instance, and when it refuses that, for the given instance's Device
  object. When it answers as another device, doesn't have that object or
  says neither, nothing is sent and the error says so. Only when it is
  silent does the given one stand. Their records always hold the address,
  and the instance when it is known.
- *Effect.* A File a port names, or any File on a device whose
  references can't be learned, has no MCP path for File_Size at all: no
  plan covers it, and a person's approval at an attached TUI doesn't
  either, since the TUI's desk sees a hosted agent's caller. The one-shot
  `write` with `--accept-tier t3` off a terminal no longer sends it.
  Every other File's File_Size stays T3 as before.
- *Cache.* Per session (the TUI's, an MCP server's, a one-shot command's),
  keyed by the device's instance and address in its local form, so a
  device re-addressed, or another one at the address, is read again. A
  failed read isn't kept. A write through the desk to one of the
  properties read, or a ReinitializeDevice from the TUI, has the device
  read again before its next File write; the Files it named before stay
  for a person only beside the new ones, so what the session knew only
  ever adds Files. The three references (Operational_Certificate_File,
  Issuer_Certificate_Files and Certificate_Signing_Request_File) go
  through the desk, and over MCP with a person's approval at an attached
  TUI, so a write to any of them clears the device's entry too. The
  ledger took no property above 4194303, the first of the three among
  them, until #3332. A read that was out across such a change is
  kept as stale, merged with what was known: its Files stay for a person
  only, and the next write reads the device again. Past 1,024 devices a
  new one is read for each write.
- *The limit.* A reference changed another way (another client, another
  session, the device's own console) after the session read it isn't
  seen until the session ends or the tool changes the device. The
  standard has the references read-only, so on a device that follows it
  only the device itself changes them.
- *Not covered.* Record_Count of a record-access File (no certificate
  File is one). CreateObject of a File, which can't empty one a port
  already names. A write that names the File's data by another property.
  In attached mode the two memories of the ports (the server's for the
  preview, the TUI's for the send) can disagree; the send's is the one
  that refuses. `file-write` and `delete-object` keep no memory between
  runs, so a File a port named before its reference changed may not be
  held for them while that change waits for an activation. They read the
  references on every run: on an MS/TP device that doesn't segment, an
  Object_List read an element at a time, then each port's properties.
- *perf-counts.* Unchanged: the harness builds neither `bacnet-ops` nor
  `bacnet-tool`, and the request paths of the client and server are not
  touched.

## 7. Identity

### 7.1 One helper

One helper in `bacnet-objects`, beside `NetworkPortEntry`, says which
declared ports belong to an SC link (`sc_link_ports`), and a second holds
them to the link's VMAC (`check_sc_link_ports`). An entry built as an SC
port (the SC profile of §4.2) always belongs, at every claim. A
hand-built entry does when its raw type is SECURE_CONNECT or 64 and its
MAC has six octets. VIRTUAL, the type of a virtual network (Clause H.2),
which this stack gives its loopback ports, leaves the set with the type
change of §4.1. A hand-built VIRTUAL entry with a six-octet MAC on a
device with an SC link is refused at start, naming the entry: it is
almost certainly an SC port declared the old way, and the identity check
would otherwise skip it without a word. The tests the #2852 comment
lists come with it: a SECURE_CONNECT port with another VMAC (refused),
one with the same VMAC (accepted), and a VIRTUAL port with a loopback
MAC (not compared).

As built (PR 0): the transport cannot depend on `bacnet-objects`, so the
link spec (`transport/link/sc.rs`, `check_node`) does not call the helper.
The endpoint and the server run it: the SC endpoint builder and the SC
server builder before they dial, an endpoint session's start against the
VMAC it was configured with, before its link starts, and a server's own
start against its transport's VMAC, before the transport starts. A
server seated on a running link (an endpoint session's, or a seat built
by hand) compares no VMAC, since the link may have drawn another after a
duplicate refusal, and only refuses the six-octet VIRTUAL entry. The SC endpoint
builder hands the link the MACs of the ports the helper chose
(`LinkNode::with_sc_port_macs`), and the link compares each with its own
VMAC. Beside a router's SC port the device's own link is not SC and the
router port's VMAC is not known at start, so only the VIRTUAL refusal is
made there. Ports of a database the application supplies are not checked
until PR 1 registers SC ports from the database.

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
| Python | `BACnetServer.add_sc_network_port` (opt-in) and `ScEndpoint` register the SC port with its profile (keywords for the three File instances); `protocol_revision=24` still refused | status rows readable as typed values (`ScHubConnection` and friends) | `port_change_policy` (callable or `"deny_all"`, the default) and `certificate_storage` keywords on `BACnetServer.sc` and `BACnetNode.sc` (§6.21); the SC port API (stage, validate, activate); Command and File writes from the client |
| CLI / TUI | `read` shows the new rows | decoded status rows in `read` and in the SC pane, next to `sc-check`'s own view | an `sc-cert` command with stage, validate and activate steps, person-only (T3); it sets File_Size to 0 before each certificate write and warns when the path to the device goes through a hub |
| MCP | the rows in property reads | decoded status rows | no writes: Command stays outside MCP, a plan grant never covers a write whose tier comes from the object type, and File_Size to a File an SC port names is for a person only (§6.24) |
| PICS | Network Port rows for SC at the claim; claim 24 on SC still refused | the optional status rows listed | the writable rows, the supported command values, the policy default, the storage requirement, and a lent hub's refusal |
| bacnet-ops | none | decoders and labels for the four constructed types and BACnetHealth (raw octets only as a fallback) | the stage-validate-activate flow as a typed client call, for the CLI and Python |

## 9. PR split

| PR | Content | Size | Tests |
|---|---|---|---|
| **0. Type and identity** | The proprietary type 64 below 24 in place of VIRTUAL for SC ports (§4.1); the identity helper (§7.1) used by both checks; the start refusal of a six-octet VIRTUAL entry beside an SC link | S, about 300 lines with tests | The three helper cases of the #2852 comment; two candidates that disagree (refused); a loopback VIRTUAL port not compared; a six-octet VIRTUAL entry on an SC device refused at start; Network_Type 64 at 22 and 23 |
| **1. Rows and claim gating** | The SC profile on `NetworkPortEntry`; the SC port object with the rows of §3.1 and the direct and accept-URI rows of §3.2; claim-aware type and rows (§4.2); the object's refusal of claim 24 (§4.3); presence conditions; `ScPortStatus` with the connector state fed from `ScLinkMonitor::connection_status()`; registration and publication for SC in the server and endpoint; the Files created at publication, at claim 24 only (an SC server at 23 or lower that already has a File at a default instance keeps starting), refusing every write; the `disconnect_wait` setting; Device_UUID tie (§7.3); Python and PICS of §8; the port's MAC_Address once the link has drawn a new VMAC (a hub that refuses a duplicate makes the node pick a random one, so the declared VMAC goes stale; PR 0 checks the identity against the configured VMAC only, before the link starts) | M-L, about 1,100 lines with tests | Required rows per claim (22, 23, 24) and kind; the claim round trip; claim 24 refused for a database holding an SC port, on an SC and on a B/IP device; no Files below 24, and a File already at a default instance does not stop a start at 23; the Files hold the link's public PEM and refuse writes; the connector state follows a live link |
| **2. Status feed** | The constructed types and BACnetHealth with their codecs; the recorder (§5.2); timestamps (§5.4); hub and direct records with bounded URIs (§5.7); the failed-request rings in the hub and the listener (§5.3); the lent hub; bacnet-ops decoders | L, about 1,500 lines; can split into 2a (types, recorder, hub and direct records) and 2b (lent hub, failed requests) | Codec round trips against hand-built octets; records across connect, failover, restore and give-up; failed-request overwrite rule; bounds under a flood; an over-long ACK URI shown empty; never-started values; timestamps unspecified without a clock |
| **3. Writable settings** | `authorize_sc_port_change` with its context and kinds (§6.3); the change token and the refusals at the target (§6.4); pending values and the activation order (§6.5); certificate storage (§6.6); File writes, slots and rollover, lent-hub refusal (§6.7); the signing request (§6.8); Command with VALIDATE_CHANGES and Command_Validation_Result (§6.9); audit and logs (§6.10); a re-openable listener and discovery; the SC port API; client commands; the claim-24 conditions of §4.3 in place of the refusal | XL, about 2,500 lines; splits into 3a (policy, token, enable rows, Command, and the `Activate` decision with the generation rule of §6.5, since 3a's pending enable rows and the application's staged changes must not activate on a peer's password alone), 3b (storage, certificate files, validation, the rest of activation) and 3c (signing request, conditions for claim 24, client commands) | Deny by default for every kind, with no policy and with a permissive one; object-made writes refused (Command, Channel, Schedule, Timer); `file_configuration_mut`, `get_mut`, `add` over and `remove` of a certificate File refused; `activate_network_port_changes` leaves the SC port pending; the target re-check refuses a token for another target; a write granted between a password-only request's ahead pass and its guard is not activated (refused for want of a decision); a generation moved during the save refuses and rolls storage back; refused activation changes nothing on any port; a handler refusal after the save rolls storage back; a lost directory sync fails the save; a refused write and a failed activation leave the connection, the Files and the storage unchanged; each validation verdict; a certificate without the client authentication usage refused; the hub-chain refusal through the new configuration's verifier (name check and pins), and the unchecked case with no chain held; the rollover in both slot layouts; a session from before a trust change is not resumed, and a handshake that finishes after the sweep is closed; the reply arrives before the reconnect; a failed save refuses activation; a stored state that fails its checks refuses start (two certificates in one PEM, an unknown format version, an accept enable with no listener); a stored state that passes wins over the builder's; the start refusals' texts; the signing request's public key equals rustls's byte for byte and its signature verifies, for every key type; audit records; claim 24 on SC starts with storage |

Each PR gets the security review #2852 asks for; PR 3's parts by a deep
reviewer. PRs 0 to 2 touch no measured request path. PR 3 does: every
WriteProperty and AtomicWriteFile passes the target test of §6.4, so it
runs `perf-counts.yml` with `aim=none`. The test is one compare on the
object type ahead of anything else, and the SC branch lives in an
`#[inline(never)]` function, after the lessons of #2817 and #2820.

Follow-ups outside this split: GENERATE_CSR_FILE and key generation
(#2862), DISCARD_CHANGES (decision 14), Current_Health, writable URIs,
the cs archive format in the CLI (#2862), and Command for B/IP and
B/IPv6 ports (#3014).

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
   VALIDATE_CHANGES and Command_Validation_Result among them (§6.2).
9. Every declared candidate SC port must agree with the link (§7.2).
10. Every change to the SC port or its Files is refused at the target
    unless it carries a token only the gated wire path or the
    application's own API can make; writes made by objects are refused;
    activation asks the same deny-by-default policy (§6.3 to §6.5).

**Maintainer, on the second revision's questions:**

11. **Stored state at start**: "Stored state wins". The builder's
    certificates are the factory defaults; a stored state that passes its
    checks overrides them, start logs both fingerprints, and clearing the
    storage returns to the defaults. A stored state that fails its checks
    still refuses start (§6.6). What a start saved only to prove its
    storage is not a stored state, and the certificates and the
    direct-connect settings are judged apart, each by who put it there
    (Decision (lead, 2026-12-16), §6.6).
12. **Lent hub's Files**: "Writable, refused by local rule". The Files
    read Read_Only FALSE, every write is refused with a stated reason
    under a local rule the PICS names, and the device may claim 24
    (§6.7).
13. **Intermediates at claim 24**: "Refuse at start". The object shows
    one certificate and two issuer slots, so what peers read matches what
    the device presents; deployments with intermediates stay at 23 until a
    later design (§6.7).

**Lead, same day:**

14. DISCARD_CHANGES is not offered in the first version (the standard
    leaves it optional); a pending change is undone by writing the active
    value back, or by a restart. A follow-up (§9).

**Maintainer, 2026-12-16:**

15. **Storage that can't make a save durable**: "Refuse if it never can".
    A start that claims 24 is refused on storage that can never make a
    save durable, such as the file backend on Windows (until #3078, which
    made its saves durable there) or on a file system that can't
    synchronize a directory, with a message to
    claim 23 or supply other storage. A one-off failure, such as a full
    disk, still starts the device with its port read-only and a warning.
    This amends the decision of 2026-12-12, "Refuse everywhere, Windows
    included", under which a start went on after either (§6.6, §6.21).

### 10.2 Still open

None. The three questions of the second revision are decisions 11 to 13.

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
- **The end-entity check for a dry run.** That rustls-webpki's
  `verify_for_usage` checks a leaf against the pending issuers with no TLS
  session for both usages, which error variants it returns for each
  verdict, and that it takes an intermediate alone as a trust anchor (the
  two-slot rollover of §6.7 relies on it), was read from rustls-webpki
  0.103.17 in outline, not tried. Whether the ML-DSA authentication
  policy of #2872 can run on the same parsed chain without a session was
  not traced.
  *Since 3b-1 (§6.13): tried, through rustls's own verifiers; each
  verdict, the anchor case and the ML-DSA policy have tests.*
- **The hub verifier on a stored chain.** Running the new hub
  configuration's verifier (with the #2855 wrapper) on a chain outside a
  handshake assumes the wrapper can be called directly with the hub's
  name and the current time; its signature was not read.
- **The rcgen adapter.** That rustls's signer for each scheme produces
  the signature X.509 expects for the matching rcgen algorithm (for
  ML-DSA, the pure form with an empty context) was not tried; PR 3's test
  verifies each request's signature with a library verifier. That
  x509-parser 0.18 reads an ML-DSA SubjectPublicKeyInfo's identifier was
  not tried.
  *Since 3c part 1 (§6.20): tried; each key type's request verifies
  with the provider's own verifier, ML-DSA included.*
- **Session tagging.** That the hub connection and the direct pool can
  carry a configuration generation per session, and close a stale one at
  admission without a new lock order, was not traced.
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
- **The PICS generator's** Network Port rendering, the bacnet-ops
  decoders, the TUI SC pane and the CLI `sc-check` internals were not
  read; §8 says what they should show, not how.
- **The 2020 base text of Clause 12.56** was read only where cc changes
  it, and for Clauses 12.56.13 and 12.56.14.
