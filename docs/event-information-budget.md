# GetEventInformation local budgets

Server dispatch uses `ServerConfig::get_event_information_budget`, a
`bacnet_device_core::event::GetEventInformationBudget` with positive
defaults (it moved from `bacnet_server::server` with the handlers that take
it, #2303):

| Rust field | Python keyword-only constructor argument | Default |
| --- | --- | --- |
| `max_objects` | `event_information_max_objects` | 4096 |
| `max_returned_summaries` | `event_information_max_returned_summaries` | 256 |
| `max_service_ack_bytes` | `event_information_max_service_ack_bytes` | 16384 |

Generic, B/IP and SC Rust builders accept `.get_event_information_budget(...)`.
Zero is rejected before startup or SC dialing. Python rejects zero with
`ValueError`; negative or nonrepresentable integers raise `OverflowError`.

Adding `ServerConfig::get_event_information_budget` is a Rust source-compatibility
change. Existing exhaustive `ServerConfig` literals must add
`get_event_information_budget: Default::default()`, or use `..Default::default()`
where defaulting the remaining fields is appropriate.

After request decoding, dispatch counts the objects the request would read,
under the same held read view as the scan and before any object callback. Since
#2920 that is not the whole database. The database keeps an index of where each
object stands (`ObjectDatabase::event_walk`), and a request reads:

- every object out of NORMAL or with a transition left to acknowledge;
- every object that doesn't say where it stands (a custom object that keeps
  `BACnetObject::event_standing`'s default answer);
- at most one more: the object last borrowed mutably, until the next borrow of
  another object.

Every Notification Class counts as well: a request reads each one's number to
find the classes its summaries name, and CreateObject can add classes, so the
limit bounds that work too.

Built-in objects in NORMAL with nothing to acknowledge, and other built-in
objects with no event state at all, are not read and don't count. Objects
before the cursor do count. More than `max_objects` of them, classes included,
produces a whole server Abort `OUT_OF_RESOURCES`, even when none remains
after the cursor. So `max_objects` bounds the work of one request, not the size
of the database: a device with 20,000 quiet points and 50 alarms answers.

The objects a request reads keep strict projection validation, in encoded
ObjectIdentifier order. Filling a page stops retained item encodings, **not
validation**: a later projection error takes precedence over a byte refusal.
An object in NORMAL with nothing to acknowledge is in no answer and is not
validated, whether the walk included it or not. Before #2920 such an object
naming a missing or duplicated Notification Class refused every request; now it
refuses nothing until it leaves NORMAL or holds an unacknowledged transition,
and from then on refuses as before. Notification Class lookup still matches the
class-number property, not its object instance; missing and duplicate matches
retain their existing errors.

Only the fitting prefix is encoded and retained. Once a qualifying item is
omitted, later smaller items cannot fill the gap. `More_Events` is true exactly
when a qualifying summary was omitted; trailing normal, disabled or non-event
objects alone do not set it. Resume with the last returned identifier. An absent
or deleted cursor retains numeric encoded-identifier successor behavior.

The byte limit includes the list wrappers and `More_Events`, but excludes APDU
and NPDU envelopes. Without response segmentation, bytes are further limited by
the effective peer/local APDU limit minus the actual encoded ComplexACK envelope.
With segmentation available the configured logical byte limit still applies;
generic segmentation constraints remain unchanged. An empty ACK requires four
service bytes. If its wrappers or the first summary cannot fit, dispatch returns
server Abort `BUFFER_OVERFLOW` only after the strict scan finds no service error.
There is no oversized-first-item fallback in configured dispatch.

The public `handle_get_event_information` remains an unconfigured, full-result
handler, now in `bacnet_device_core::event` (#2303). The optional-byte form,
`handle_get_event_information_with_budget`, is a hidden hook behind the core's
`test-support` feature: it keeps its historical first-item fallback for the
server's compatibility tests, and configured dispatch does not use it. A summary
that doesn't project answers OPERATIONAL_PROBLEM; the configured handler returns
it as `EventInformationFailure::Projection`, naming the object and what failed,
which the server logs as a warning before it answers.

These are local retained-encoding and objects-read policies, not BACnet
mandated numeric limits or an RSS/CPU guarantee. At default limits at most 256
retained summaries plus one byte-overflow candidate are encoded. Request decoding,
individual property/metadata callbacks and their allocations, opaque property
results, allocator failure, RSS, deadlines and rollback are outside these bounds.
Repeated Notification Class scans remain O(N*C); there is no lookup cache or
constant-work-per-projection claim.

Protocol basis: local licensed ASHRAE 135-2020 §13.12 (printed 699–700, PDF
701–702) supplies selection, cursor continuation and exact qualifying-omission
semantics. The finite limits and first-item refusal are owner-selected local
resource policies. This change does not expand object, service or conformance
support claims.
