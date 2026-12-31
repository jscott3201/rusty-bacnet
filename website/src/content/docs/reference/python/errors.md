---
title: "Python errors"
description: "The exceptions rusty_bacnet raises, generated from the type stub."
---

:::note[On `dev` after the release]
This page is generated from the type stub on the `dev` branch and tracks the next release, so it can list classes, methods and keywords merged after v0.16.0 that the released wheel doesn't have. The [v0.16.0 release notes](https://github.com/jscott3201/rusty-bacnet/releases/tag/v0.16.0) and the [changes waiting for the next release](https://github.com/jscott3201/rusty-bacnet/tree/dev/changelog.d) say what changed.
:::

The exceptions methods raise. The [Python reference](/rusty-bacnet/reference/python/) lists every group. Each page opens with its main classes, then the other classes, the dictionaries (`TypedDict`) and the type aliases, in stub order.

<!-- generated:start by website/scripts/reference-python.py; do not edit this page -->

## BacnetError

`class BacnetError(Exception)`

Base exception for all BACnet errors.

Raised as itself for, among others, a device that acknowledged a request
with the other kind of acknowledgement than its service takes: a
Complex-ACK to a write or a Simple-ACK to a read (#2721). The request
failed at once with no retry, and whether the device carried it out is
unknown.

## BacnetProtocolError

`class BacnetProtocolError(BacnetError)`

Raised on BACnet protocol-level errors (Error PDU).

Some services answer with a structured error body that adds fields to the
class and code. Each such attribute is None unless the device's error
carried it.

Attributes:
error\_class: The BACnet error class, an `ErrorClass` member
(an int equal to the wire value, #1816).
error\_code: The BACnet error code, an `ErrorCode` member.
first\_failed\_element\_number: For an AddListElement or
RemoveListElement ChangeList-Error, or a CreateObject-Error, the
position (from 1) of the list element or initial value that
failed, or 0 when the request failed for another reason. A
server's write\_property\_local of a list whose object refuses one
element sets it to that element's position in the list written.
first\_failed\_write\_attempt: For a WritePropertyMultiple-Error, the
object, property and index of the first write that failed.
first\_failed\_subscription: For a SubscribeCOVPropertyMultiple-Error
about one COV reference, its object, property and index. None for
a general failure of the request.
vendor\_id: For a ConfirmedPrivateTransfer-Error, the vendor of the
private service.
service\_number: For a ConfirmedPrivateTransfer-Error, the private
service number.
error\_parameters: For a ConfirmedPrivateTransfer-Error, the encoded
vendor-defined error parameters, when the device sent any.
vt\_session\_identifiers: For a VT-Close error that lists them, the
local identifiers of the VT sessions that could not be closed.

Attributes:

- `error_class: ErrorClass`
- `error_code: ErrorCode`
- `first_failed_element_number: Optional[int]`
- `first_failed_write_attempt: Optional[ObjectPropertyReference]`
- `first_failed_subscription: Optional[ObjectPropertyReference]`
- `vendor_id: Optional[int]`
- `service_number: Optional[int]`
- `error_parameters: Optional[bytes]`
- `vt_session_identifiers: Optional[list[int]]`

## BacnetTimeoutError

`class BacnetTimeoutError(BacnetError)`

Raised when a BACnet operation times out.

Attributes:
busy\_router: When a router on the way said it was busy for the
device's network (its Reject-Message-To-Network gave reason 2)
before the request timed out (#2724): that router's address in
the link's own form, as `BacnetNetworkRejectError.router`
writes it. `None` otherwise.
busy\_network: The network that router was busy for, or `None`.

Attributes:

- `busy_router: str | None`
- `busy_network: int | None`

## BacnetRejectError

`class BacnetRejectError(BacnetError)`

Raised when a BACnet request is rejected.

Attributes:
reason: The reject reason, a `RejectReason` member (an int equal
to the wire value, #1816).

Attributes:

- `reason: RejectReason`

## BacnetAbortError

`class BacnetAbortError(BacnetError)`

Raised when a BACnet transaction is aborted.

A typed call that runs out of retries raises it with `reason`
`TSM_TIMEOUT`, the client's own abort.

Attributes:
reason: The abort reason, an `AbortReason` member (an int equal
to the wire value, #1816).
busy\_router: For a `TSM_TIMEOUT` after a router on the way said
it was busy for the device's network (its
Reject-Message-To-Network gave reason 2, #2724): that router's
address in the link's own form, as
`BacnetNetworkRejectError.router` writes it. `None`
otherwise.
busy\_network: The network that router was busy for, or `None`.

Attributes:

- `reason: AbortReason`
- `busy_router: str | None`
- `busy_network: int | None`

## BacnetLogNotAdvancingError

`class BacnetLogNotAdvancingError(BacnetError)`

Raised when a paged log read can't advance (#1530).

The device answered a page by sequence number with records from before
the one asked for, as bacnet-stack 1.6.1 does past its sequence wrap, or
with none where its record counts say it holds that record. Read the log
by position instead.

Attributes:
requested: The sequence number asked for.
returned: What the device numbered the first record it sent; None
when it sent none.

Attributes:

- `requested: int`
- `returned: int | None`

## BacnetReadRangeViolationError

`class BacnetReadRangeViolationError(BacnetError)`

Raised when a strict `read_range` refuses an answer that breaks a
ReadRange rule (#1531). Read again with `validation="lenient"` to keep
the answer and the rules it broke.

Attributes:
rule: The rule broken, in snake case, such as
`"zero_first_sequence_number"`.

Attributes:

- `rule: str`

## BacnetBvlcNakError

`class BacnetBvlcNakError(BacnetError)`

Raised when a BBMD answers a management request (`read_bdt` and
its siblings, #1841) with a BVLC-Result NAK. No reply raises
`BacnetTimeoutError` instead, so a refusal and silence never share a
class.

Attributes:
result\_code: The BVLC result code it sent, such as 0x0010 (Write-BDT
refused), 0x0030 (registration refused) or 0x0050 (delete refused).

Attributes:

- `result_code: int`

## BacnetBvlcUnexpectedResponseError

`class BacnetBvlcUnexpectedResponseError(BacnetError)`

Raised when a management request (`read_bdt` and its siblings,
\#1841) is answered by a BVLC message it doesn't take, such as a success
result to a table read.

Attributes:
expected: The BVLC function code the request takes as its answer.
got: The BVLC function code that came.

Attributes:

- `expected: int`
- `got: int`

## BacnetNetworkRejectError

`class BacnetNetworkRejectError(BacnetError)`

Raised when a router refuses a message the client sent, sending back
a Reject-Message-To-Network: a confirmed request to a `RoutedTarget`
(#2724) or a `routing_table()` query (#2612). A request fails at once,
with no retry, for reason 1 (no route to the network), 6 (an address
length the router found invalid), 0 (other), 5 or a reason the standard
doesn't define. A busy router (reason 2) leaves the request to its
retries; if they run out, the timeout's `busy_router` and
`busy_network` name it. The client takes a reject as a request's own
only when the router it went through delivered it to this station alone
(not as a broadcast), naming its network, after it was sent. Silence
raises `BacnetTimeoutError` instead.

Attributes:
reason: The reject reason octet the router sent.
network: The network the router named.
router: The router's address in the link's own form, such as
`"10.0.0.1:47808"` or `"mstp:5"`, which a `RoutedTarget`'s
`router` takes; `"0x"` and hex, which no target takes, when
the transport doesn't name its link or the MAC has another
length than the link's (#2926); `None` for
`routing_table()`.
reached\_device: `False` when the reject was for the one frame the
request had sent, so the device never received it. `None`
when the device may have it, and a write may have taken
effect: once a retry or a segment went first, and when the
reject may have been for an earlier request to that network
(#3240) or another message the client sent there, such as the
acknowledgment of a notification or an unconfirmed request
(#3244), since a reject names no request. After a request to
that network got no answer, the ones that follow each other to
a router that refuses it all say `None`. A client that takes
confirmed notifications (COV or events) from behind that router
acknowledges them all the time, so nearly every request refused
there says `None`: the reject may have been for an
acknowledgment, so that is no fault. A `watch()` doesn't cause
it, however many points it has. On a node with a Device it
is always `None`: its server sends over the same link, and the reject
may have been for one of its messages.

Attributes:

- `reason: int`
- `network: int`
- `router: str | None`
- `reached_device: bool | None`

## BacnetLookupError

`class BacnetLookupError(BacnetError, LookupError)`

Raised when no device could be placed for the name a call gave
(#2561): no address in the discovery table claims the instance and none
answered a Who-Is for it, or no router is known for a routed address's
network, which the message puts down to the discovery table when that was
full and may have dropped its answer (#3248). Also a `LookupError`.
Nothing was sent to the device. The typed `_from_device` and
`_to_device` calls raise it for an instance the table doesn't hold.
`client.device(instance)` raises it when the one address claiming the
instance, asked which device answers there, didn't answer as it (#2824);
`at` is that address and `answer` says what it did. A write or
relinquish through a handle made from an instance raises it when the
device isn't taken for the instance at the address the handle holds
(#2795): a write never goes to another address on its own. Read through
the handle to have it look for the device, then write again.

Attributes:
target: The device as it was named: an instance (`"1234"`,
`"2:1234"`) or an address (`"2:0x05"`).
instance: The instance named (`1234` for `"1234"` or
`"2:1234"`); None when the device was named by an address.
candidates: An empty list here.
at: The address asked which device answers there, as `(network, mac)` (network 0 the local one): the instance's one claim, or
the address a following handle holds; else None.
candidate: As `(network, mac)`, or None. For `device()` while
handles already follow the instance at `at`: the address
whose device did confirm it; a new handle never moves the live
ones, so read through them (a read asks their address and moves
them) or drop them, then make the handle again. For a write
through a following handle: the one other address the
discovery table has the instance at, an unconfirmed hint, as
the table takes I-Ams nobody asked for.
answer: What the device at `at` did, asked which device it is:
`"silent"`, `"another-device"` (`answer_instance` names
it, also when it announced itself so while a write waited for
its turn there), `"no-device-object"`, `"refused"` or
`"failed"`; None when it wasn't asked (no route to it is
known), or for another lookup error.
answer\_instance: The instance the device at `at` answered as, or
announced, for `"another-device"`; else None.

Attributes:

- `target: Optional[str]`
- `instance: Optional[int]`
- `candidates: list[tuple[int, bytes]]`
- `at: Optional[tuple[int, bytes]]`
- `candidate: Optional[tuple[int, bytes]]`
- `answer: Optional[str]`
- `answer_instance: Optional[int]`

## BacnetAmbiguousDeviceError

`class BacnetAmbiguousDeviceError(BacnetLookupError)`

Raised when a call names a device by its instance and two or more
addresses in the discovery table claim that instance, so which device is
meant is unknown (#2560). A `BacnetLookupError`. Nothing was sent.
Each claimant keeps its own entry in `discovered_devices()` and stays
reachable by its address; once only one claims the instance, by the
purge or a new I-Am, the instance works again.

Attributes:
target: The instance, as text.
instance: The device instance the call named.
candidates: Every claimant as `(network, mac)`, ordered by network
and then MAC: network 0 is the local network, where `mac` is
the device's own; on another network it is the device's MAC
there. Each is a `BACnetClient.device()` target.

Attributes:

- `instance: int`
- `candidates: list[tuple[int, bytes]]`

## BacnetPagingError

`class BacnetPagingError(BacnetError)`

Raised when a device breaks a rule of a paged read, so reading on
would repeat what was read or never end (#2561): an answer naming an
object an earlier answer named, or saying more remain with no new
object to go on after. No call of this release's Python API pages yet;
the alarm reads to come raise it.

Attributes:
service: The paged service, such as `"GetEventInformation"`.
object\_id: The object named again; None when none was.

Attributes:

- `service: str`
- `object_id: Optional[ObjectIdentifier]`

## BacnetWriteDeniedError

`class BacnetWriteDeniedError(BacnetError)`

Raised when the client's `write_policy` refuses the priority a
`write` or `relinquish` names (#2561): 1, 2, 5 or 6 by default.
Nothing was sent. The message says how to allow it:
`BACnetClient.bip(write_policy=WritePolicy().allow_priorities([n]))`.

Attributes:
priority: The priority refused, 1 to 16.
relinquish: True for a relinquish.
object\_id: The object named.
property\_id: The property named (Present\_Value for a relinquish).
array\_index: The array index named, None for the whole property.

Attributes:

- `priority: int`
- `relinquish: bool`
- `object_id: ObjectIdentifier`
- `property_id: PropertyIdentifier`
- `array_index: Optional[int]`

## BacnetReadBackError

`class BacnetReadBackError(BacnetError)`

Raised when the device acknowledged a `relinquish`, so it took
effect, but the read of the object's priorities after it failed
(#2561). Don't send it again: read them with `priority_array` once the
device answers. `__cause__` is why the read failed, such as a
`BacnetTimeoutError`; this class is not one, so a retry on timeouts
leaves it alone.

Attributes:
written: The relinquish as the device acknowledged it.

Attributes:

- `written: Written`

## BacnetNoPriorityArrayError

`class BacnetNoPriorityArrayError(BacnetProtocolError)`

Raised when the device says the object has no Priority\_Array, so its
Present\_Value isn't commandable: a value object built without one
(#2561). `error_class` and `error_code` are the device's PROPERTY
and UNKNOWN\_PROPERTY. After a `relinquish`, the device took the NULL
first as a write to a property that isn't commandable, which changes
nothing, and `written` holds it.

Attributes:
object\_id: The object.
written: The relinquish acknowledged before the read; None for
`priority_array`, which writes nothing.

Attributes:

- `object_id: ObjectIdentifier`
- `written: Optional[Written]`

## BacnetScPortError

`class BacnetScPortError(BacnetError)`

Raised by a step on a BACnet/SC port's certificates (#2852): the
`Device` calls `sc_port`, `stage_sc_certificate` and
`validate_sc_port`, and the application's own `BACnetServer` calls.
Each subclass says by its class what was done, so a caller never reads
the message. A step that failed after a request went has that
request's exception as `__cause__`; none of these classes is a
`BacnetTimeoutError`, even when the cause is, so a retry on timeouts
leaves a stage that may have emptied a File alone.

## BacnetNotScPortError

`class BacnetNotScPortError(BacnetScPortError)`

The object is not a BACnet/SC Network Port of protocol revision 24
or later. Only the read went, or nothing for another object type.

Attributes:
port: The object named.
network\_type: Its Network\_Type in kebab case (`"ipv4"`), for a
Network Port; else None.

Attributes:

- `port: ObjectIdentifier`
- `network_type: Optional[str]`

## BacnetNoCertificateFilesError

`class BacnetNoCertificateFilesError(BacnetScPortError)`

The port names no File for a certificate, as a device that claims
revision 24 does.

Attributes:
port: The Network Port.
property\_id: The property that names none.

Attributes:

- `port: ObjectIdentifier`
- `property_id: PropertyIdentifier`

## BacnetOtherDeviceError

`class BacnetOtherDeviceError(BacnetScPortError)`

Nothing was sent: the `ScPortFiles` given were read at another
address than the handle sends to now. Read the port again.

Attributes:
read\_at: Where the port was read, as `Device.address` gives it.
sends\_to: Where the handle sends now.

Attributes:

- `read_at: str`
- `sends_to: str`

## BacnetCertificateUnsendableError

`class BacnetCertificateUnsendableError(BacnetScPortError)`

Nothing was sent: the certificate's write could not go, so neither
request went and the File is as it was. `__cause__` says why.

Attributes:
slot: `"operational"`, `"issuer-1"` or `"issuer-2"`.
file: The slot's File.

Attributes:

- `slot: Literal["operational", "issuer-1", "issuer-2"]`
- `file: ObjectIdentifier`

## BacnetFileEmptiedError

`class BacnetFileEmptiedError(BacnetScPortError)`

The device took File\_Size 0, then answered the certificate's write
with its Error or Reject, or that write never went, as when another
device claimed the instance in between or the device there announced
itself as another one (the `__cause__`): the File is empty, and stays
so until a certificate is staged again.

Attributes:
slot: `"operational"`, `"issuer-1"` or `"issuer-2"`.
file: The slot's File.

Attributes:

- `slot: Literal["operational", "issuer-1", "issuer-2"]`
- `file: ObjectIdentifier`

## BacnetFileMayBeEmptyError

`class BacnetFileMayBeEmptyError(BacnetScPortError)`

A write of the stage ended without the device's answer: no answer,
an Abort, or a failure as it was sent (the `__cause__`). Whether the
device carried it out is not known, so stage the certificate again.

Attributes:
slot: `"operational"`, `"issuer-1"` or `"issuer-2"`.
file: The slot's File.
emptied: True when the device confirmed File\_Size 0, so it is the
certificate's write that ended so and the File is empty or holds
the certificate; False when it is File\_Size 0 itself, the File
then as it was or empty.

Attributes:

- `slot: Literal["operational", "issuer-1", "issuer-2"]`
- `file: ObjectIdentifier`
- `emptied: bool`

## BacnetVerdictUnreadError

`class BacnetVerdictUnreadError(BacnetScPortError)`

The device took VALIDATE\_CHANGES, then the read of the port's
Command\_Validation\_Result failed (the `__cause__`). Read it again.

Attributes:
port: The Network Port.

Attributes:

- `port: ObjectIdentifier`

## BacnetScPortRefusedError

`class BacnetScPortRefusedError(BacnetScPortError)`

The application's own call on its BACnet/SC port was refused for the
port's state, and changed nothing.

Attributes:
instance: The port's instance.
reason: `"activation_off"` (the server's start decided changes
can't be put in force: see `sc_port_activation()`),
`"takes_no_changes"` (the port claims a revision below 24,
shares its link, or its link can't change), `"hub_lent"` (the
port lends a hub, whose certificates are its own configuration's)
or `"nothing_waits"` (an activation with nothing staged).

Attributes:

- `instance: int`
- `reason: Literal["activation_off", "takes_no_changes", "hub_lent", "nothing_waits"]`

## BacnetTransportError

`class BacnetTransportError(BacnetError, OSError)`

Raised when a transport socket or I/O operation fails.

Covers a failed bind or listen (B/IP, B/IPv6, `ScHub.start`), a refused
or failed dial, other socket errors, an MS/TP serial port that
doesn't open, whose message names the port, and a router-application
client's send to a network whose router port is down while another of
the router's ports runs (`errno.ENETDOWN`, #2875; with none left it is
`BacnetStateError`). It is also an `OSError`:
`errno` is the operating system's code when it reported one, else the
code for the failure's kind (for example `errno.EADDRINUSE`), else
`None`; `strerror` is the message. `except OSError` and
`except BacnetError` both catch it. Unlike a bare `OSError` it is
not narrowed to `ConnectionRefusedError` and the like, so test
`errno`.

Attributes:

- `errno: int | None`
- `strerror: str | None`
- `sc_untrusted_peer: ScUntrustedPeerInfo | None`: Untrusted certificate evidence from the actual failed outbound TLS attempt. None when unavailable at the verification observation point. This is not an authenticated peer or a history of background reconnect failures.
- `sc_key_exchange_failure: ScKeyExchangeFailure | None`: Set when a BACnet/SC dial was refused by this end's key-exchange policy (#2871); None otherwise. The message ends with its `hint`.
- `sc_peer_chain_refusal: ScPeerChainRefusal | None`: Set when a BACnet/SC dial was refused because the peer presented more certificates than this end's `peer_chain_limit` (#2891, #2889); None otherwise.

## BacnetStateError

`class BacnetStateError(BacnetError, RuntimeError)`

Raised when a call is refused for the state its component is in
(#1833): a send on a transport that isn't started or has stopped (a
router-application client's router closed, say), a second start, a
channel closed under the call, or a BACnet/SC node whose hub connection
isn't up. The bindings' own lifecycle checks raise it too (#2819): a
client, server, node, router or hub called before its start, while
or after it stops, or started twice, with the message those checks
have always given. Nothing was done, and the link did not fail:
`except BacnetTransportError` does not catch it. Also a
`RuntimeError`, the class those checks raised before, so `except RuntimeError` still catches them; `except BacnetError` now does too,
so a loop that retries on `BacnetError` should let this class through
(or retry only `"not_connected"`).

A request that went out before the client or its link stopped under it
is not one: it raises `BacnetError` whose message says the device may
have carried it out.

Attributes:
state: Which state refused the call: `"not_running"` (not started
yet, or stopped and able to start again), `"closed"` (stopped
for good, or the channel closed), `"stopping"` (a stop is under
way, a stop failed and awaits another `stop()`, or an abort
ended it and a start waits for the stop to finish), `"already_started"` (a second start, or a change only
a component not started yet takes, such as adding objects) or
`"not_connected"` (running, but its hub or BBMD isn't
connected). None on the class.

Attributes:

- `state: Literal["already_started", "not_running", "stopping", "not_connected", "closed"] | None`

## BacnetRouterCloseError

`class BacnetRouterCloseError(BacnetError)`

A settled cleanup failure. The router retains it and prevents restart.

Attributes:

- `failures: tuple[RouterCleanupFailure, ...]`

## ObjectPropertyReference

`class ObjectPropertyReference(TypedDict)`

The object, property and array index a structured error names.

Keys:

- `object_identifier: ObjectIdentifier`
- `property_identifier: PropertyIdentifier`
- `property_array_index: int | None`
<!-- generated:end -->
