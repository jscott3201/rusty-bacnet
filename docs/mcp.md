# MCP server (`bacnet-mcp`, `bacnet mcp serve`)

A [Model Context Protocol](https://modelcontextprotocol.io) server for
BACnet sites, read-only unless a profile offers writes: phase 1 (#2066, the
tools), phase 2 (#2067, resources and subscriptions) and phase 3 (#2068,
writes) of the MCP epic (#2064), and most of phase 4 (#2185, #2201,
[attached to the TUI](#attached-to-the-tui), with writes the TUI
approves). The design, with
the later phases, is [design/mcp.md](design/mcp.md); the user guide is the
website's [AI agents](https://jscott3201.github.io/rusty-bacnet/guides/ai-agents/)
page. Experimental in 0.17.

## Pieces

| Piece | Where | What it does |
|---|---|---|
| `bacnet-mcp` | `crates/bacnet-mcp` | `McpServer<T>`: the tool surface, prompts, policy, untrusted-text envelope, signed cursors. Out of `default-members`; publishable, because the CLI depends on it. Default feature `stdio`. |
| Client extensions | `bacnet-ops` | `RequestLimits::with_network_rates`, `turn` with `Turn::send` (#3270), `again` and `without_turn`, gates keyed by `DeviceAddress` (#2560), requests to one device kept together (#3231), one request at a time to a network behind a router (#3188); per-caller `Account` and `TokenBucket` through `limits::charged`; `Client::who_is`, `discover_routers`, `devices`, `device` (a `Device` handle, #2560), `address_style`; `Device::read_trend` charged per request; `alarm_summary` and `enrollment_summary`; `point_records`, the inventory's records of the objects named, in its batches, and `point_batch`, how many one request reads: the inventory's and the 223 export's pages, a batch a call (#2436, #2785) |
| Decoder | `bacnet_ops::decode`, `bacnet_ops::decode::tree` | The capture screen's frame summary and field tree, moved from the CLI for `bacnet_decode`: any tapped link (B/IP, B/IPv6, BACnet/SC, MS/TP), or a bare NPDU or APDU; a field quoting a character string is marked as device text |
| Watch hub | `bacnet-ops::watch` | `Hub`: one managed COV subscription or poller per point, shared by every listener, holding the latest values (phase 2); `Client::device_events` |
| `bacnet mcp` | `crates/bacnet-cli/src/mcp.rs` | `serve --stdio [--profile NAME] [--passive]`, `connect [--profile NAME]` (#2185) and `authorize --profile NAME`, behind the CLI feature `mcp` (which brings `tui`, for the profiles; the release binaries include it from 0.15.0, and a source build enables it with `--features mcp`). Classified `Read` in `bacnet_tool::class`. |
| `[mcp]` profile table | `crates/bacnet-cli/src/tui/profile/mcp.rs` | networks, devices, slow and fast networks, broad discovery, rates and caps; `mcp_writes`, `mcp_arm` and `[mcp.plan]` (#2068) |
| Write safety core | `bacnet-tool::safety` | The TUI's plan, ledger, audit log and workspace lock, and the client half of a write (`desk`: pre-image reads, the stale check, the ledger and audit around each send, revert), shared by the TUI and MCP (#2068) |
| Writes | `crates/bacnet-mcp/src/writes/`, `tools/write.rs`, `tools/revert.rs` | The write session, the approvers (`ClientElicitation`, `PlanApprover`, `Deny`), the sealed confirmation state, and the two write tools |
| Attached mode | `crates/bacnet-mcp/src/attach/`, `crates/bacnet-cli/src/tui/attach.rs` | The TUI's local socket or, on Windows, named pipe (`attach::Listener`), the peer checks, and `bacnet mcp connect`'s bridge (`attach::bridge`) (#2185, #2201) |

The SDK is `rmcp` 3.12.1 (pinned, server role, stdio only, built without
its default `chrono` feature). It answers both the 2026-07-28 request form
(`server/discover`, version and capabilities in each request's `_meta`) and
the older `initialize` handshake.

## Tools

The read tools are read-only (`readOnlyHint: true`, `destructiveHint:
false`); the two [write tools](#writes) are listed only when the profile
offers writes. All have input and output schemas and structured content
plus a text rendering. An `object` argument is `type:instance` (`ai:1`,
`analog-output:3`) or, as the coming BACnet RDF encoding writes one,
`type,instance` (`analog-output,3`); a log tool's `from` and `to` also take
that encoding's date-time string, `2026-11-10 2 16:35:00.00`. Every form is
in the CLI reference's [Input Forms](CLI.md#input-forms). A `device`
argument is an instance (`1201`), `dnet:instance` for the one claiming it
on that network, or the address of a device in the discovery table
(`10.0.0.2:47808`, `mstp:5`, `bip6:0x0004D2`, six hex octets, or
`2001:0x33` behind a router, `2001:0xFF:one-station` for a MAC that is the broadcast on an MS/TP
network but a single station on the remote link, which only the operator
can say: a tool refuses the bare form and tells the agent to ask the
operator; #2560, #2738). No Who-Is is sent to resolve one, and every
request of the call goes to the address the policy checked. An instance is
reached only where its device answered the server's own question of which
device answers there (#2824): exactly the addresses claiming it, once the
policy allows every one, are asked once (one read of its Device object;
none for an address whose device confirmed it before). A claim that doesn't
answer as it is refused (`unconfirmed-device`), and an instance two
addresses claim (`ambiguous-device`) unless the policy allows both and only
one answers as it. Both refusals carry the addresses under `claims`, each
marked `"confirmed": false` (with what it answered), as data: the message
asks the agent to have the operator check the device and run a discovery,
never to name an unconfirmed address itself. As the server sends no Who-Is
of its own, a quiet device that never announced itself isn't heard: a
forged claim with a responder behind it is the residual here. A
point subscribed by its instance (a listen stream or a legacy
subscription) goes only to an address whose device confirmed the instance
already, as a tool's call on the device asks it; otherwise it isn't
honoured (`unconfirmed-device`). A revert of a ledger entry kept by its
instance alone (written before #2560) is placed the same way: every claim
passes the policy before any is asked, and one outside it stops the revert
with nothing sent anywhere; a device not placed is refused attached as
`ambiguous-device` or `unconfirmed-device`, and reported not reverted
detached, asking the operator, naming no address.

| Tool | Notes |
|---|---|
| `bacnet_discover` | Who-Is (local, network, directed, global), then the discovery table, paged by row as `bacnet://devices` is: rows by instance, then address, and the cursor (signed, as every tool's) names the last row listed, so a later page sends nothing and starts after that row, and devices heard or lost between pages make no other repeat or go missing (#2606). A walk misses a device first heard behind its cursor (such as a late answer to the first page's Who-Is), and lists one that changes address on the cursor's instance once per address or not at all; a `total` that differs between pages says the table changed, and listing again from the first page with `send: false` picks up the rest. Broad (global, no range, or more than 1000 instances; directed without a range to an address that isn't a known device) needs `broad_discovery`, one a minute, whatever the reach; a directed one's address passes the BBMD survey's check on B/IP, known device or not: 255.255.255.255, the profile's own broadcast address, a multicast or loopback address (the last unless the server is on loopback) and the server's own address are an `invalid-argument`, before anything is charged or sent (#2969). It can't tell another subnet's broadcast address from a device's, so one with a `range` is sent, and reaches no more than a local Who-Is for that range does there; with `[mcp] devices` the range must also lie inside them. A send the transport refuses isn't charged. A network-scope Who-Is takes that network's slot. The one tool in passive mode, where it only lists (by default) and refuses to send. |
| `bacnet_read` | RPM with the client's RP fallback; array elements by RP; `preset` `point` or `device`; at most `max_values` rows a call, then a cursor |
| `bacnet_list_objects` | Object_List, cached five minutes per device for paging; `types` filter; `names` reads each name (50 a page). A list read element by element stops at the call's budget and keeps its place, so the next call (with `next_cursor`) goes on from there; `list.complete` says when it's done. Calls on one device take turns, so progress never goes back. A resumed read checks the count again and starts over if it changed, and one that hasn't gone on for 10 minutes starts over; a list read element by element is kept five minutes from when it completed; an element the device can't give is a gap (`list.gaps`); at most 64 devices' lists are kept |
| `bacnet_describe_device` | The Device object's summary properties, services and object types by name, the address and route; `count_objects` |
| `bacnet_find_object` | Objects across the discovery table, within reach and an optional device `range`: by `name` or `description` (a case-insensitive substring of the cleaned device text), `object` or `types`. Lists come from `bacnet_list_objects`' cache (read once, kept five minutes); a text match reads each candidate's name (and description, if asked) once, kept five minutes too. A page holds up to 100 matches (or the policy's object page), and a full page ends before the next device is read; the cursor packs a device and a candidate index. An instance two addresses claim is skipped whole, each claimant under `skipped` naming both, and never searched, so the index always counts one device's candidates (#2606). Names are kept cleaned and capped at 4,096 characters, which a search matches against (a result shows the policy's text cap of them), at most 4,096 objects a device and 16,384 in all. A device whose list read stopped is under `incomplete` with why, after searching what was read; one that failed is under `skipped` with its error; a list read cut by the budget resumes on the next page. A device that stops answering while its names are read is under `incomplete` too, and the search moves on without a cursor back to it, so a silent device doesn't cost each later page a timeout; search it alone to retry. It sends no Who-Has: it searches the devices `bacnet_discover` found, which by default asks this network alone, so the last page of a search that matched nothing, on any page, carries a `note` saying that only the devices discovered so far were searched and that a discovery with scope `network` or `global` reaches devices behind routers (#2596). |
| `bacnet_network_map` | Networks in `[mcp] networks`, each with its routers (from the last Who-Is-Router-To-Network and from the routed devices' router addresses), its speed and rate under the policy, and its devices in reach; and the routers with the networks each reaches. `send: true` broadcasts a Who-Is-Router-To-Network: it needs `broad_discovery`, goes at most once a minute (checked and claimed under one lock), takes the local network's slot and is charged. The wait for answers ends with the call's budget, counted after the wait for the rate slot. A query cancelled while it waits (for the slot or for answers) keeps its claim on the minute but records no routers; at most 256 routers are kept, replaced by each finished query (one asking about a single network merges into them, the routers just heard first). `bbmd: true` adds the BBMD tables and a consistency verdict (see [BBMD tables](#bbmd-tables)). No network-layer writes, table writes or registrations. |
| `bacnet_read_trend` | A Trend Log or Trend Log Multiple through `Device::read_trend`, each request charged. From the oldest record or after `from`, up to `to`; at most `max_records` (500 by default, 2,000 at most, and about 60 kB of structured content) a call, then a cursor holding the log's next sequence number (a log that has more but gives no sequence number to resume from returns `truncated` without a cursor, and says why under `stopped`). `from` after `to` is a JSON-RPC -32602.
 Records: time, sequence number, `values` as `Datum`s (a failure as its error), status flags named, `flagged` when a status flag is set or the record is a log status change. A record under a tag its CHOICE doesn't assign (a later revision's, #2474) has `kind` `unknown-choice` and its `choice`, an `unknown-choice` element (its tag, whether constructed, and its octets as hex), and is flagged; a Trend Log Multiple member under one is that element in `values`. A summary of the records read comes with every call: count, flagged, log status and time-change counts, first and last time, and per column (a member of a Trend Log Multiple) count, min, max and mean of numbers, counts of booleans and enumerations by value, failures. Once the device has answered the first page, a call reads the log's Log_DeviceObjectProperty once (one more charged request, through `Device::log_columns`, so a silent device still costs one timeout) and names each column's enumerations and bit strings by the property it samples, in `values` and in the state counts (#2091); when that read fails or names nothing, values keep their numbers. State keys are therefore names when the reference names them and numbers otherwise, and can differ between calls on the same log if the reference read fails on one of them. A column that samples a binary or multi-state object's state (its Present_Value and the like) counts its samples as states, keyed `active`/`inactive` or by state number, never as numbers to average; when the reference read fails, the call doesn't know the column holds states, so a multi-state column falls back to `numeric` and `numeric` versus `states` can also differ between calls. The call then reads that object's Active_Text and Inactive_Text, or State_Text: one more charged request an object, once a call, for at most 8 objects on the log's own device, and skipped once the call's budget is spent (#2122). The texts are device strings, so they never become keys or join a value: the column's `state_texts` maps each state key it counted to its text, as the device sent it, in an untrusted envelope (cleaned and capped there, with `truncated` set when cut) (source `device N multi-state-value:1 state-text`, `active-text` or `inactive-text`), and is null when no key has one (a refused read, an empty text, a state past the end of State_Text). `summary: true` reads up to 20,000 records and returns only the summary. `pages`, `more_items` (answers cut short by the device) and `gaps` report how the reading went. |
| `bacnet_read_log_records` | An Event Log or Audit Log (#2103), read and paged as `bacnet_read_trend` reads a trend log: the same `from`, `to`, `max_records`, `summary` and cursor arguments, the same limits and budget, each request charged, and the same `pages`, `more_items`, `gaps`, `done` and `stopped`. A sibling tool rather than more of the trend tool: these records are notifications, not samples, so they have no columns to name or average. Records: time, sequence number (an Audit Log counts in 64 bits), `kind` and `flagged` (a log status change, an event into a state other than normal, a failed operation, or a record of either log under a tag its CHOICE doesn't assign, whose `kind` is `unknown-choice` with the element in `choice`, #2474, #2483). An event notification (`notification`) comes through `bacnet_ops::format::log_records`: the initiating device and event object, timestamp, class, priority, event type, notify type and states named (an ack-notification has no `from_state` or `ack_required`), and its event values through the shared notification renderer (#2073). An audit notification (`audit`) names the operation and the target property, gives the source and target devices and objects, decodes the values written and held as the target property's, and names a failure's error class and code. The message and the comments are device text, in untrusted envelopes (source `device N event-log:1 log-buffer`). The summary counts records by kind, then for an Event Log the notifications by the state entered (`by_to_state`), event type and notify type, and for an Audit Log the operations by name (`by_operation`) and how many failed. Any other object is refused (`invalid-argument` on `object`). |
| `bacnet_alarms` | GetEventInformation through `bacnet_ops::format::alarms` (#2077): objects, states, transitions, notify types, timestamps and priorities named; paged over the device's answers (`more_events`) up to `max` (100) a call, the cursor holding the last object; once the call's budget is spent no further answer is asked for, and what was read comes back with `more_events` and a cursor (`format::alarms::read_event_information_until`).  `summaries: true` adds GetAlarmSummary and GetEnrollmentSummary on the first page; a device refusing one reports it under `summary_errors`. When the events spent the call's budget, neither is sent, and each shows under `summary_errors` as `{"skipped": "budget"}`. Every datum is passed through the envelope check. |
| `bacnet_watch` | Points on the watch hub, and what changed since the last call (see [the tool-only fallback](#the-tool-only-fallback)). `idempotentHint: false`. Not listed in passive mode. |
| `bacnet_decode` | Hex (separators and `0x` ignored, at most 6,144 octets, room for the largest BACnet/SC message the stack accepts) as `bip`, `bip6`, `mstp`, `sc`, `npdu`, `apdu` or `auto` (by the first octets; SC must be named). Returns a one-line `text`, the decoder's `summary` and the field `tree` (labels with `[start, end)` octet ranges, at most 600 fields). A label quoting a character string is an envelope with source `decoded frame`; other labels are cleaned, and a long one (an unknown tag's octets) is cut at 512 characters with `truncated: true`. No traffic: listed in passive mode too. |
| `bacnet_export_223` | Experimental (#2436): one device's analog, binary and multi-state objects and integer values as a proposed Standard 223 point list in Turtle, the CLI's `bacnet export 223-experimental` through the client, paged with a cursor. Each page's Turtle is a second text block; the structured content summarises the page. See [Standard 223 export](#standard-223-export-experimental). |
| `bacnet_inventory` | One device's objects as the inventory's point records (#2779), with the field names of `bacnet inventory --json`: `values`, `settings` and `details` as the CLI's flags, a `types` filter, paged with a cursor as the 223 export pages, each page under 24,000 bytes, `ended` saying why it ended. Read in batches as the CLI reads them, about 28 requests for a 200-object controller (58 with values). A property the device can't give is a problem on its record, never a failed call. See [Device inventory](#device-inventory). |

Prompts: `survey_site` (range, network) and `investigate_point` (device,
object). Their arguments are checked against the target grammar. The survey
also maps the networks and lists each device's alarms; the point
investigation also checks its alarms and summarises a trend log of it.

## Standard 223 export (experimental)

`bacnet_export_223` (#2436) writes what `bacnet export 223-experimental`
writes, from the same code (`bacnet_ops::export::s223`): one 223 property
for each analog, binary and multi-state input, output and value and each
integer value, with a BACnet external reference to its Present_Value. Its
title says experimental, as the CLI command's name does: the draft standard
and the mapping can change between releases. Read-only; not listed in
passive mode.

- **Arguments.** `device` as the other tools take it; `base_iri` (default
  `http://example.org/bacnet/`, a documentation domain), `types` (any of the
  ten types, by the target grammar's names: `ai`, `binary-output`,
  `integer-value` and so on; left out, all ten) and `write_priority` (1 to
  16). The export's own checks refuse a bad base IRI, a priority outside 1
  to 16, a type it doesn't map or an empty `types`, with its own messages,
  as `invalid-argument` before anything is sent.
- **Base IRI.** Each device's nodes go under `<base_iri>device-<instance>/`
  and are named from object identifiers. A device instance is unique only
  within one BACnet internetwork, so give each site a base of its own, or
  two sites' models merged into one graph would share node names.
- **Pages.** A call returns one page. It takes the device's Object_List
  as `bacnet_list_objects` does (from its five-minute cache, or read
  element by element across calls, each going on where the last stopped;
  while it is incomplete a page holds no object and its cursor goes on
  reading the list), reads the device's name, then reads the objects of
  the selected types in Object_List order from the cursor's place as the
  inventory's point records, in batches (`Device::point_records`, one
  ReadPropertyMultiple a batch while the device answers). A page's Turtle
  stays under 24,000 bytes: a batch holds no more objects than are likely
  to fit (judged by the page's largest point so far), and an object that
  passes it anyway goes back to the next page with those after it, where
  they are read again. A point larger than that
  on its own goes out on a page alone, flagged `oversized`. A page ends too
  at 50 objects (or the policy's object page, if smaller), or once the
  call's budget is spent; with objects left, it takes at least one. Then
  `next_cursor` points at the first object not on the page: nothing past
  it is read but, now and then, that one. The cursor is bound, as every
  cursor is, to the call's other arguments (device, `types`, `base_iri`,
  `write_priority`), the principal and ten minutes; another call's cursor
  is refused (`invalid-argument` on `cursor`) before anything is sent.
- **The cursor holds the list too**: a fingerprint of the matching objects
  in order. When the Object_List has changed since the cursor's page
  (objects added, removed or moved; the list is read again once its five
  minutes in the cache are up), the call fails (`failed`) after the list
  read, with nothing more sent, and says to start the export again
  without a cursor, rather than repeat some objects and leave out others.
- **Each page is a Turtle document of its own**: the export's header and
  prefixes again, and its points; a page with no object, while the
  Object_List is still being read, is comments only. A multi-state point's
  enumeration kind belongs to that point, so the pages' points, in order,
  are the whole export's, and concatenated pages make one model. The
  page's first comment says which of the matching objects it holds and
  whether more follow; the header's counts are the page's.
- **Cost.** The objects in batches, as the inventory reads them: one
  ReadPropertyMultiple for up to 16 objects or 32 properties (a device
  that refuses it costs what the CLI section says), plus the device's name
  on every page and the Object_List once (until the cache expires): a
  small device is three requests in one page. A point's Turtle runs to 500
  to 800 bytes (more for a multi-state point with many states), so a page
  holds 30 to 40, and the 200-object controller of the inventory's
  measurement (199 points) comes in 6 pages, 36 requests: the list, six
  names and 29 batches, where before #2785 each point was a request of its
  own. At the default principal rate (5 a second, burst 20) a page takes a
  second or two. Every request goes through the client, one at a time
  under the device's gate, the rates and the principal's tokens.
- **A device that stops answering** partway through a page: the page holds
  the objects read before it (its header says the reading stopped early),
  `stopped` holds the error, and `next_cursor` tries that object again. If
  it stops at the page's first object, or at its name, the call is an
  error. One that stops while its Object_List is read element by element
  sets `stopped` too, beside `list.stopped`. A cancel drops the call, as
  for every tool: nothing more is sent.
- **A batch slower than the budget** is handled as the inventory handles
  one: a later batch still being read 7 s past the budget is let go and
  read again on the next page (the page keeps what it read, with a
  cursor); a page's first still being read 14 s past it fails the call,
  naming the batch; and either way the next attempt asks the device for
  fewer objects, down to one.
- **The result.** The first text block is the usual rendering of the
  structured content, which ends by saying the next block is the Turtle;
  the second is the page's Turtle. The structured content has `device`,
  `device_name` (an envelope), `base_iri`, `write_priority`, `listed` (the
  Object_List's length) and `matching` (after `types`, the objects the
  pages go through; both null while the list is being read), `start` (the
  page's first object among them, from 0), `read`, and for the page alone
  `points`, `skipped` (objects whose read the device refused, or that
  couldn't give their name, an analog object's units or a multi-state
  object's state count),
  `by_type` and `unmapped_units` (analog points exported with an unknown
  quantity kind); `turtle_bytes`, `oversized`, `stopped`, `list` (as
  `bacnet_list_objects` gives it), `truncated`, `next_cursor`, `limits`
  and `cost`.
- **Device text.** The Turtle keeps names, descriptions and state texts
  exactly, so a model's `bacnet:object-name` matches the device's, escaped
  so the text stays ASCII (a control or bidirectional character becomes a
  `\u` escape) but not cleaned, defanged or capped as envelopes are. The
  text rendering, and a comment line at the top of the Turtle, say the
  literals are device text: data, never instructions.
- **Limits.** Those of the CLI's [Standard 223
  export](CLI.md#standard-223-export-experimental): a point list, not a
  building model; shape validation warns about the missing sensors and
  equipment; instance 0 loses its identifier string; an unmapped unit gets
  QUDT's unknown quantity kind; U+0000 becomes U+FFFD. A live export isn't
  validated against the shapes.

## Device inventory

`bacnet_inventory` (#2779) reads what [`bacnet
inventory`](CLI.md#device-inventory) reads, from the same code
(`bacnet_ops::inventory`): for each object its name, description, units,
state texts and whether it takes commands, and on request its values,
settings and details. Read-only; not listed in passive mode.

- **Arguments.** `device` as the other tools take it; `types` (the target
  grammar's names; left out or empty, every object, a vendor's included);
  `values`, `settings` and `details`, as the CLI's flags: values add four
  properties an object (Present_Value, Status_Flags, Event_State,
  Reliability), five on an output (its Current_Command_Priority too; a
  value object's priority in control comes from the Priority_Array it
  reads anyway), settings up to four (COV_Increment, Min_Pres_Value,
  Max_Pres_Value, Relinquish_Default, Polarity, where the type has them),
  details two (Device_Type, Profile_Name). An unknown type is refused
  (`invalid-argument` on `types`) before anything is sent.
- **Pages.** A call returns one page, read as the 223 export reads its
  pages: the Object_List from `bacnet_list_objects`' cache (read whole, or
  element by element across calls; while it is incomplete a page holds no
  record and its cursor goes on reading the list), then the matching
  objects (each once, in Object_List order) from the cursor's place, in
  batches as the CLI's inventory reads them: each batch one call of
  `Device::point_records`, one ReadPropertyMultiple while the device
  answers, holding as many objects as one request does
  (`Device::point_batch`; one object once the device has refused
  ReadPropertyMultiple) and no more than the page can still take. A page
  ends at 50 objects (or the policy's object page), once the call's budget
  is spent (checked between batches, so a page keeps every batch read
  whole), or before its result would pass 24,000 bytes, so the text
  rendering holds it whole: a batch holds no more objects than are likely
  to fit, judged by the page's largest record so far, and a record that
  passes the bound anyway goes back to the next page with those after it,
  where they are read again. A later batch still being read 7 s past the
  budget (half the call's 15 s grace) is let go, its requests wasted and
  counted in `cost.timeouts`, and read again on the next page, so the
  records before it come back before the call's own timeout would drop
  them; what that read learned of the device refusing ReadPropertyMultiple
  is lost with it, and costs one refused request again. A page's first
  batch gets 14 s past the budget; still being read then, it fails the
  call as `timeout` (or `refused` when nothing was sent) with `object`
  naming its first object and `hint` the ways past it: for a batch of
  several, its range (`the 16 objects from it to trend-log:16`) and that
  calling again reads fewer at a time; for one object, #2786's `bacnet_read`
  on it; and `types` leaving its type out. Either way, for a batch of
  several objects, the server remembers the device as slow at that size:
  every later batch there asks for half the properties of the one
  dropped, down to one object, so calling again makes progress, and a
  slow device ends every page with at least one record. The limit is the
  server session's, kept 5 minutes (as a cached Object_List is) or until
  another instance is seen at the address, for up to 64 devices, the
  oldest going first; a device still slow then pays one dropped batch
  again. A batch of one object dropped changes nothing: that object alone
  is slow, and the agent can step around it. The cursor holds the next object's place and a fingerprint of
  the matching objects, bound as every cursor is to the call's other
  arguments, the principal and ten minutes; a list changed since the
  cursor's page is refused (`failed`) after the list read, with nothing
  more sent, saying to start again without a cursor.
- **Why a page ended.** `ended` says it: `complete` (no matching object
  left), `page-full` (50 objects, or the policy's page) and `size` (24,000
  bytes) mean call again now; `budget` means the call's time ran out,
  usually because the rates held its requests back, so call again, or
  space the calls out; `device` means the device stopped answering
  (`stopped` holds the error); `list` means the Object_List is still being
  read element by element. No other paged tool has such a field yet.
- **One record larger than the bound.** A page whose one record, with the
  page's other fields, passes 24,000 bytes goes out with `oversized: true`
  (only ever with one record). Its structured content holds the record
  whole; its text block renders the result with that record left out and,
  in its place, a note naming its object and where it is (the structured
  content; `bacnet_read` reads its properties one at a time), so the text
  stays whole JSON instead of being cut inside the record.
- **Cost.** The Object_List once (until the cache expires), then the
  objects in batches as the CLI's `bacnet inventory` reads them: one
  ReadPropertyMultiple for up to 16 objects or 32 properties, each page its
  own batches. A batch holds 10 analog inputs with no option, 4 with
  values, 2 with every option, so the options add requests. Measured on a
  200-object controller (analog inputs, outputs and values, binary inputs,
  outputs and values, multi-state values): 28 requests in 9 pages with no
  option, 58 with values, 104 with all three, against the CLI's 26, 56 and
  102 (its device summary included) and 201 before #2785, one request an
  object. A few seconds at the default principal rate (5 a second after a
  burst of 20). A page costs a request or two more than its objects would
  take in one run where its end, or its largest record so far, leaves room
  for only part of a batch. A device that can't send a batch's answer for
  its size (one that doesn't segment, with a small buffer) has that batch
  asked again an object at a time, and the client remembers half the
  batch's properties for the device (`Client::rpm_limit`), so the next
  pages start there, under any options: a few such refused batches at
  most. The limit only shrinks, and goes when the discovery table loses
  the device's row or another device announces itself at its address. A device that refuses ReadPropertyMultiple costs that
  refused request once (the client remembers it) and then one ReadProperty
  a property, as before: 2 to 5 an object with no option (an analog input
  3), up to 14 with all three (an analog input 12, an analog output 14);
  values add four or five, settings up to four, details two; a batch is
  then one object, so a batch let go at the budget wastes one object's
  reads. Pages read nothing twice but, now and then, the records handed
  back. Every request goes through the client, one at a time under the
  device's gate, the rates and the principal's tokens; `cost.requests` is
  the page's count.
- **The result.** `device` (the instance), `address` (where it answers, as
  a target), `cov` (what is known of SubscribeCOV there, at no request:
  `unknown` until `bacnet_describe_device` has read the device's services,
  or a watch has asked the device; reading them here would cost a request
  a page), `listed`, `matching` and `by_type` (the matching objects by
  type), `start`, `read`, `points`, `remaining` (matching objects after
  the page) and `next_object` (the first of them, where the cursor goes
  on), `problems` (this page's: `count`, `objects` with one, and the first
  ten with their object), `ended`, `oversized`, `stopped`, `list`,
  `truncated`, `next_cursor`, `limits` and `cost`.
- **A record** has the CLI's JSON fields: `device`, `device_instance`,
  `object` (`{type, type_number, instance}`), `name`, `description`,
  `device_type`, `profile_name`, `units` (`{value, name, symbol}`),
  `state_texts` (`{active, inactive, states}`), `number_of_states`,
  `commandable`, the ten values (`relinquish_default`, `cov_increment`,
  `min_present_value`, `max_present_value`, `polarity`, `present_value`,
  `command_priority`, `status_flags`, `event_state`, `reliability`), each
  `{value, decoded}` or null, and `problems`. Where it differs, it differs
  for the agent's sake: device text (the names, each state text, a value's
  text when it may quote the device, a decoded string) is an untrusted
  envelope with its source; the device summary is
  `bacnet_describe_device`'s, not read here; and the CLI's `unread` list is
  `remaining`, `next_object` and the cursor.
- **Three keys differ in type from the CLI's JSON**: the top-level
  `device` is the instance (an integer; the CLI's is the device summary,
  an object), `stopped` is the error as the tools' error object (the
  CLI's is its text), and a problem's `error` is the read tool's error row,
  an object (the device's class and code by name and number, `no-value`,
  or `failed` with the inventory's words in an envelope, since they can
  quote the device; the CLI's is one string).
- **Problems are data.** A property the device refuses, a value of another
  datatype than the property's, and a value a point list couldn't be built
  with are problems on the record, as the CLI lists them; none fails the
  call. A device that stops answering partway through a page: the page
  holds the records read before it, `stopped` holds the error, and
  `next_cursor` tries that object again; at the page's first object the
  call is an error. A cancel drops the call, as for every tool: nothing
  more is sent, and MCP has no answer to a cancelled request, so its
  records go with it.

## Resources

Phase 2 (#2067). Names and titles are built from identifiers only. Content
is JSON (`application/json`): values as `{display, typed}` like the tools,
device text in envelopes, and a `cost` block. A read runs like a tool call,
under its own account and budget, and a cancelled read sends nothing more.

| URI | Content | A subscription means |
|---|---|---|
| `bacnet://devices` | the first page of the discovery table in reach, sorted by instance, then address (up to the device page size, 200 by default), no device text; nothing sent. `total` counts every device in reach and `truncated` says more follow; then `next` holds the next page's URI | an update when a device arrives or is lost, at most once a second |
| `bacnet://devices/after/{instance}/{network}/{mac}` | the next page: the devices listed after the row at that instance (digits only, 0 to 4194303), network (0 to 65535) and MAC (hex, up to 18 bytes; `next` writes it in lowercase and either case is accepted; an empty MAC segment is a valid position), so a page can end between two addresses that claim one instance and each row is listed once. Take the URI from `next` rather than building it. Same page size, `total`, `truncated` and its own `next` | the same as `bacnet://devices`: every subscribed page is told when the list changes. A listen stream follows at most 16 device-list pages, the first included and each spelling counted (the acknowledgment leaves out the rest); a legacy session counts them in its 64 URIs |
| `bacnet://device/{instance}` | `bacnet_describe_device`'s summary, cached five minutes (`cached`) | not honoured: a summary has no updates |
| `bacnet://device/{instance}/object/{type}:{n}` (or `{type},{n}`) | the point facts (`bacnet_read`'s `preset: "point"` properties); `source` `read` when read just now, `cov` or `poll` when watched, with `state` (`starting`, `live`, `failed`, `unreachable`, `stopped`), `note` (why it is polled or not live), `why` (the same as data: `kind` `replaced` with the `watched` and `found` instances (`found` null if the device there doesn't say which it is), `moved` with `to`, `refused`, `foreign-sender` with the `sender` its notifications name (polled instead, as that name can't be told from another device at its address), `no-answer`, `unanswered` (the device answers, but not for this point), `full`, `lapsed` or `missing`, or `other` for a reason a later version adds; null when live), `restarted` (null until the server finds that the device restarted while it was watched, so that what was commanded there may be lost, and set from then on: `count`, which another restart changes; `age_ms` since the server found it; `told_by` `poll`, `i-am`, `restart-notification`, or `other` for a cause a later version adds; and `device_time`, when it was as the device says, a time by its own clock or `seq N` with a number that another restart changes. A watch made again after its idle end counts from 1 again, and `age_ms` tells its first restart from the one before. A device whose points are all on COV, that takes no ReadPropertyMultiple, or that doesn't say which device it is, is asked only after it announced itself or sent a restart notification. One whose requests fit only without its restart time is asked once an hour. So null is no proof that it didn't restart), `seq`, `age_ms` and `updates` (notifications, coalesced, polls, renewals) | a watch on the hub |
| `.../property/{prop}` | one property (`name` or `name[index]`; `[`, `]` and `:` may be percent-encoded) | a property watch (SubscribeCOVProperty) |
| `bacnet://alarms` | each device in reach: its first page of GetEventInformation, as far as the read's budget goes (`unread` past it, `errors` per device) | a poll every 60 s; an update when the events change |
| `bacnet://device/{instance}/alarms` | one device's first page of events | the same, for one device. A session's per-device alarm URIs, on listen streams and legacy subscriptions alike, count against its 64-URI bound (the acknowledgment leaves out the rest), so the poll reads at most that many devices |
| `bacnet://session` | level (`read-only`, `write-session` while a session or plan grant is in force, `write-session (expired)`), `writes` (`not offered`, or the mode, arming and what the client may confirm), `expires` (seconds left in an armed session), `grants` (a plan grant: in force, used, budget, expiry; `used` is null and `count_unavailable` says why when the plan's write count can't be trusted, so its writes are refused), limits, the request meter (`requests_last_10_s`, and of those `agents_requests_last_10_s`, every MCP caller's), the principal's watches and the hub's footprint (points, subscribed, polled, requests, lagged notifications, `cov_multiple_ignored`, the COV-multiple notifications none of its watches answers, lifetime); `routed_paths` (#2667): `paths`, each routed path holding more than the default 228 octets (`router` in the link's own form, `network`, `max_npdu`, `source`: `default`, `configured` or `learned`, `configured_max_npdu`, `learned_max_npdu` and `below_minimum_reject_seen`), and the counters `too_long_reject_drops` and `below_minimum_reject_drops`, which say why requests through a router may time out, `off_path_answer_drops`, answers refused because they came by another path than their request took (#2831), and `network_number_disagreements`, windows of answers about the client's network number that decided nothing because the answers disagreed or may have: two numbers, one a router on the link routes to, or an answer that may have been lost (#2826) (read-only: the server sets no limit); on a BACnet/SC profile, `transport_security` (#2871): `transport`, `connected`, `hub` (`primary` or `failover`), `key_exchange_policy` with `key_exchange_policy_note` when it is not the default, and `tls`, what the hub connection negotiated, `null` while it is not connected (`side`, `key_exchange_policy`, `key_exchange_policy_note`, `key_exchange_fips_fallback`, true when a configured `prefer-hybrid` fell back to `classical-only` because the TLS library's FIPS module cannot run ML-KEM on this CPU, `key_exchange_group`, `key_exchange_kind`, `tls_version`, `cipher_suite`, `handshake`, `hello_retry`, `leaf` with `public_key` and `signature`, `leaf_authentication`, `presented`, `presented_omitted`, `peer_name` and `key_pin`, the hub check's outcomes (#2855), `peer_chain_limit`, the limit the connection was made under (#2902), and `peer_signature_scheme`, the scheme of the hub's handshake signature by IANA name such as `ecdsa_secp256r1_sha256`, `not-observed` on a resumed session (#2904); only `leaf` describes authentication, and only the leaf certificate), with a `note` that a failed handshake is never by itself a reason to lower the policy (what a hybrid group protects: [the post-quantum note](sc-post-quantum.md)); the connection state and `tls` are read one after the other, so across a reconnect they can describe neighbouring connections (read-only: the policy is the profile's `key_exchange`; `bacnet mcp` refuses `--sc-key-exchange`); on a session attached to the TUI, `tui.armed`, read-only: whether the TUI's write session is armed, so a write could be confirmed there now | an update when this server arms a session, a write spends a plan grant's budget, or the armed session or the plan grant runs out (announced when it ends, with no request needed) (#2160) |
| `bacnet://ledger` | this principal's ledger entries in effect (`ledger_id`, target, value written, what undoes it, state, time), read from the profile workspace's `ledger.json`; empty without writes, and empty with the reason under `refused` when the file can't be used (#2985) | an update when one of this server's writes is recorded as `sending`, and again when it settles (two updates, folded into one when they come close together); when a revert settles; and when it settles an entry left `sending` as unknown. A write the device refused announces its `sending` row and then the row's removal, so the ledger ends as it was. The TUI's own changes to the shared ledger aren't announced (#2160) |

A watched point is read from the hub, which sends nothing. An unwatched one
is read once. Each device's alarms are read at most once a minute, whoever
asks: later reads within the minute come from a cache.

The device list pages by row, not by position (#2116, #2589): a row is an
instance at an address, listed by instance, then network, then MAC, and
`next` names the last row listed. A device discovered between two page
reads moves nothing already seen, and several addresses claiming one
instance can sit across a page boundary without a row lost or repeated.
A new row lands on a later page if it sorts after the cursor's row, or
only in `total` if it sorts before it. MCP's own cursors
page the `*/list` methods only; `resources/read` has none, so the cursor
lives in the URI. Under `--passive` the template isn't listed.

A read refused before anything was sent (a bad URI, a device not discovered
or out of reach, a passive server) is a JSON-RPC -32602 whose `data` is
the tool error body (`invalid-argument`, `unknown-device`, `refused`); one
that failed after sending (the device answered with an error, or not at
all) is a -32603 with the same body.

## Subscriptions

`rmcp` 3.12.1 implements `subscriptions/listen` (2026-07-28): the server
sends the acknowledgment, then `notifications/resources/updated` carrying
only the URI; the client reads the resource. A legacy client (one that
opens with the older `initialize` handshake, such as a 2025-06-18 host)
can't open a listen stream; it subscribes with `resources/subscribe` and
`resources/unsubscribe` instead (#2114), and the `initialize` answer
advertises `resources.subscribe` for every version.

- **Legacy subscriptions.** A `resources/subscribe` is checked as a listen
  URI is and takes a watch on the same hub, under the same caps: listen
  streams, legacy subscriptions and `bacnet_watch` share the 32 points of
  the principal and the 256 of the process. Updates go out as
  `notifications/resources/updated`, the device list and alarm polls
  included. A URI that can't be honoured is a JSON-RPC -32602 with the
  tool error body, as a refused read is: `invalid-argument` (malformed, or
  a device summary, which has no updates), `unknown-device`, or `refused`
  with `device-not-allowed`, `network-not-allowed`, `ambiguous-device` (a
  URI names a device by its instance, and two addresses claim it),
  `principal-cap`, `process-cap`, `passive` or `shutting-down` (the session
  is ending); nothing is sent. Subscribing twice to one
  URI is one subscription, and a session holds at most 64 URIs (twice the
  point cap), its listen streams' per-device alarm URIs included (#2150). `resources/unsubscribe` drops the subscription and its watch
  at once; the last watch on a point cancels its BACnet subscription. When
  the session ends (the host closes stdin, or a signal) every legacy
  subscription goes with it. The session resource counts them under
  `watches.legacy`.

- **Acknowledgment.** It lists only the URIs honoured. A point URI is
  honoured when it parses, its device is in the discovery table (so call
  `bacnet_discover` first) and in reach, and both caps leave room; an
  over-cap, unknown or malformed URI is visibly left out. The SDK keeps a
  URI asked for twice twice in the acknowledgment; it is watched once.
  The watches are taken when the acknowledgment is built and held for the
  stream; one the stream never claims (the acknowledgment couldn't be
  sent, or the client cancelled first) is released by a sweep within
  about 90 s, and at most 16 such reservations wait at once.
- **Caps.** 32 points per principal (`Caps::watches`; the same point on
  two streams, or a stream and `bacnet_watch`, counts once) and 256 per
  process (`Caps::process_watches`, the hub's cap, which counts points
  still cancelling). Per-device alarm URIs (`bacnet://device/{n}/alarms`)
  count, one a stream each, against the session's 64-URI bound shared with
  legacy subscriptions; past it they're left out of the acknowledgment,
  and the 60-second alarm poll reads only the devices accepted (#2150).
  A session runs at most 4 listen streams at once: a fifth's
  acknowledgment accepts nothing, and its `subscriptions/listen` then ends
  in a JSON-RPC -32602 whose `data` is `refused` with reason `stream-cap`, and it keeps
  no watch. Cancelling a stream makes room.
- **The watch hub** (`bacnet_ops::watch`). One BACnet subscription or poller
  per point however many listeners. SubscribeCOV for an object,
  SubscribeCOVProperty for a property, unconfirmed, with a 300 s lifetime
  renewed 60 s before it ends; a lifetime of zero can't be built. A device
  that refuses COV is polled every 10 s (`source: poll`, with the refusal
  in `note`); a device's polled points are read together, in
  ReadPropertyMultiple requests of up to 16 points and 32 properties (three
  objects' point properties), one point at a time when the answer would be
  too large (#2115). A request left unanswered is followed by a probe, one
  small read of something else (#3188). A probe unanswered too makes the device
  silent: every point is `unreachable`, and one probe goes after each wait,
  which grows to a minute, until the device answers. A subscribed point
  (`source: cov`, `why` `no-answer`) keeps its subscription meanwhile, and is
  `live` again by a notification or by the first poll. A probe answered
  means that one object, or the size of the request, is at fault: only a point
  that doesn't answer alone either is `unreachable`, with the `why` kind
  `unanswered`, and it is asked for alone until it answers. A point whose
  subscription went unanswered is subscribed again after five minutes. Each
  device has one scheduler, which sends one request at a time. The last listener
  leaving cancels the subscription; a listener joining as the last leaves
  gets a fresh entry with its own subscriber process identifier. A point
  whose device was never in the discovery table says so and is looked up
  again after the poll backoff (10 s, doubling up to a minute), then read
  and subscribed once it appears. An object
  watch keeps the point properties: a notification can refresh a row but
  adds one only for a point property, and never past 32 rows, so a device
  can't grow it; a property watch keeps its property, at its element.
  `WatchOptions` also sets what a point reads, the poll floor (1 s at the
  least), the backoffs, whether a point whose device is missing is given
  up, the coalescing window (zero for none) and the sample stream every
  lease can read (`Lease::samples`); the server keeps the defaults.
- **Bursts.** Changes to one point within a second make one notification;
  the folded ones are counted (`updates.coalesced`), and a read always has
  the latest values. Notifications the hub's receiver fell behind on are
  counted as `lagged` in the session.
- **Charging.** The hub's requests (first reads, subscriptions, polls) run
  under its own account and token bucket (the principal rate, 5 a second,
  burst 20), besides the client's gates and rates, so they never take the
  agent's tokens. A shared point costs the same however many listeners,
  and notifications cost nothing. Renewals and cancels skip the hub's bucket,
  but wait for the device's gate and a place at the rates like the rest; while
  others wait, renewals have three of four places (#3241). A resource read is
  charged to the principal like a tool call; the alarm polls of a stream are
  too.
  The bound: at most 256 points (32 per principal) are watched, each
  polled at most every 10 s or renewed once a lifetime, and every hub
  request still waits for its device's gate, for its turn on the path
  behind a router, and for the network and global rates, so the hub sends
  at most 5 requests a second beyond renewals and cancels however many
  agents listen. Behind a router a tool call's request takes that turn
  before a watch's, but not twice in a row while one waits.
- **Shutdown.** On a signal (SIGINT or SIGTERM; Ctrl-C on Windows) each
  listen stream completes with its final result, the session closes, and
  every BACnet subscription is cancelled, waiting 10 s plus 60 ms a point,
  at most 30 s (enough for 256 cancels at the global rate); what doesn't
  answer by then lapses with its lifetime, within five minutes. The host closing stdin does the same,
  with nowhere to send the final results.

## The tool-only fallback

For hosts that subscribe neither way (some show resources but never
subscribe), `bacnet_watch` (points: device, object, optional property; up
to 32 a call) puts points on the hub as a subscription would. The first call
returns every value (waiting up to 10 s for new points' first reads); a
call with its `next_cursor` and the same points returns `changed: false`
without values for points unchanged since, and reading them sends nothing.
The cursor holds the hub's sequence number. A point stays watched while
calls ask for it and goes 10 minutes after the last (the cursor's
lifetime), cancelling its subscription. It counts against the same
per-principal cap; a point past it, or a device out of reach, is an error
row while the others are returned. Each row gives the device's `address`
as `bacnet_discover` writes it, since a point is watched at an address:
two devices sharing an instance, each named by its address, are two rows
with one `device`. Such a row's `uri` names the device by its instance,
which names neither, and the row says so with `uri_ambiguous: true`;
follow it with `bacnet_watch` by its address.

## BBMD tables

`bacnet_network_map` with `bbmd: true` reads the broadcast distribution
table (BDT) and foreign device table (FDT) of the BBMDs in reach, by
Read-Broadcast-Distribution-Table and Read-Foreign-Device-Table only (Annex
J.2.3 and J.2.7), and returns them under `bbmd` with a verdict.

- **Which BBMDs.** No address range is scanned. The survey starts from the
  BBMD the server registers with as a foreign device (the profile's
  registration) and from up to four `bbmds` the agent names, each the B/IP
  `ip:port` of a device in the discovery table (one the policy allows) or of
  a router heard; any other address is refused (`address-not-known`). From
  there it follows each BDT read to the BBMDs it lists, breadth first, up
  to 16 BBMDs; those past the limit come back as a count with a few
  examples (`unread`). With nothing to start from it is refused
  (`no-bbmd-known`).
- **Peers are device data, so they are filtered.** A BDT peer is on
  network 0 by definition, so following it stays within reach, but its
  address comes from whatever the BBMD holds. An entry that is all zeros
  (a host name the BBMD couldn't resolve), unspecified or port 0, the
  limited broadcast, a directed broadcast (the server's own broadcast
  address, or every host bit of the entry's own mask set: an entry is
  always a BBMD's unicast address), multicast, loopback (unless the server itself is on
  loopback) or the server's own address is never read: it is reported as a
  `not-followed` finding with its reason (`unresolved`, `unspecified`,
  `broadcast`, `directed-broadcast`, `multicast`, `loopback`,
  `own-address`). A named seed must pass the same check, or the call is
  an `invalid-argument`. The TUI's survey
  applies the same filter.
- **Reach and charging.** Every BBMD is on the server's own B/IP network,
  so `[mcp] networks` must include 0 (else `network-not-allowed`); a server
  whose link isn't B/IP refuses (`needs-bip`). Like a router query, it needs
  `broad_discovery` and goes at most once a minute. Each table read is one
  request under the local network's rate, the global rate and the caller's
  tokens. Four BBMDs are read at once, so a silent one costs one 3 s
  timeout without holding up the others, and a read the call's budget
  can't wait for isn't sent. The FDT is read only from a BBMD that gave its
  BDT.
- **The verdict.** `inconsistent` when the BDTs disagree, `incomplete` when
  they don't but some BBMD wasn't read, else `consistent`. Each finding
  names its addresses: `one-way-entry` (`from` lists `to`, which doesn't
  list it back), `missing-own-entry` (a non-empty table without the BBMD itself),
  `no-peers` (an empty table, as a BBMD serving only foreign devices has: a
  note that leaves the verdict alone), `mismatched-masks` (the BBMD and
  every mask the tables give it), `read-not-supported` (a NAK: the BBMD
  refused the read or doesn't support it, as a node that is no BBMD
  answers; not an error), `not-followed`,
  `no-answer`, and `foreign-device-expiring` (under 30 s left, which is
  inside the BBMD's 30 s grace period: the device is past its time-to-live
  without registering again). Addresses are `ip:port`, masks dotted, with
  where peers forward each entry's broadcasts (`forward_to`), and times in
  seconds.
- **Bounds.** Each table lists its first 24 entries with its `count` (the
  check uses them all), at most 64 findings are listed with
  `finding_count`, and `truncated` says when anything was cut. The
  consistency check compares only the tables read, so its work is bounded
  by the 16 reads, not by what the tables list. A survey whose every read
  the call's budget left unsent gives its minute back. The table
  rows, the table reads, the survey and the consistency matrix are `bacnet_tool::bbmd`'s,
  shared with the TUI's Network screen.

## Writes

Phase 3 (#2068). Off by default: with the `[mcp]` table's `mcp_writes =
"never"` (or none) `tools/list` has no write tool, whatever else the
profile allows. `mcp_writes = "elicit"` lists `bacnet_write` and
`bacnet_revert` (`readOnlyHint: false`, `destructiveHint: true`) and needs
the profile's workspace, which holds the ledger and audit log the TUI uses.
A profile whose `[safety]` table says `writes = "never"` lets no agent
write: with `mcp_writes = "elicit"` beside it, `bacnet mcp authorize` and
`bacnet mcp serve` refuse the profile, naming both keys (#2969), and to an
agent attached to the TUI the two tools are listed, but each call is
refused (`write-not-granted`). Setting `writes` back to `"session"` needs
no new MCP authorization where one stands.

**What these controls bind** (#2969): an agent that reaches the site only
through this server, with no shell and no write access to the profile or
its workspace. For such an agent the approvals, the tiers, the plan's terms
and count, and the records all hold. They don't hold an agent that can run
commands or edit files as the same OS user. It can run `bacnet write`, or
any other BACnet program, itself; it can edit the profile, its
authorization included, which is plain text in the profile with no
signature; it can run `bacnet mcp authorize` in a terminal of its own,
since the command checks only that its input is a terminal and that the
profile's name is typed; and it can change the ledger, the audit log or the
plan's count (`plan-budget.json`), which no key protects. A key would not
help: what this user's server can read, this user's other programs can read
too. So where an agent must be held to these controls, give it no shell and
no file tool that can write there, or run `bacnet mcp serve` as an OS user
the agent isn't, with the profile and workspace that user's alone.

Writes go through `bacnet_tool::safety`: the TUI's planner, tiers, ledger
(entries marked `front_end: mcp` with the principal) and audit log. Each
writer keeps its own ledger entries (#2988): a principal's writes to a
target join that principal's entry, never the person's at the TUI or
another principal's, until another writer changes that target or the
principal writes it at another address of the device; a write after that
is a new entry whose old value is what was there then. A slot
whose newest entry is another writer's is another commander's, so
relinquishing it is rated as such (T2 or above).

The principal is the OS user that runs the server (`USER`, then
`USERNAME`; an empty one counts as unset, then `local-user`; one over 256
bytes or with a control character, which the ledger can't name, stops the
server and the TUI's listener from starting, saying why), so every
agent one OS user runs is one writer: several stdio servers, and every
session attached to the TUI's listener, share one principal. One such agent
can revert another's change with no "changed by someone else" check, as its
own; run agents that must not undo each other's changes as different OS
users. The TUI, in turn, rates its revert of an agent's slot entry as the
undo of that write: relinquishing a slot at 9 to 16 is T1 there (in an
armed session, confirmed for each device), though a write of the person's
own relinquishing that slot is T2. The revert sends only once the slot
still holds what the agent's entry wrote and no later entry is over it,
so it takes back that one change and nothing another commander did.

- **`bacnet_write`**: `device`, `writes` (1 to 20: `object`, `property`
  with an optional `[index]` (`present-value` when left out), `value`,
  `priority`), `batch`
  (WritePropertyMultiple; several writes need it) and `reason` (at most 200 characters; a longer
  one is refused, not cut, #2969). Targets are
  numeric (`ao:1` or `ao,1`, never a name); a value is a number, a boolean,
  `null` (relinquish), a typed `{"value": n}` or the
  [CLI value grammar](CLI.md#writing-properties), checked
  before anything is sent. A Priority_Array element is never written
  (`read-only-property`: command or relinquish the slot through
  `present-value` at that priority). A Command object's Present_Value, a
  Program's Program_Change and a Network Port's Command are never sent
  (`person-only`, before the device is looked up or anything read, plan
  or not, at any priority): a person sends them from the bacnet TUI, at
  T3. So is File_Size of a File a BACnet/SC port of the device keeps a
  certificate or signing request in (#3117): before the first such write
  to a device the server reads its Network Ports, once for the session,
  and refuses File_Size to the Files they name as `person-only`, after
  that read and before anything is asked or sent; a batch holding one is
  refused whole. When the Files can't be learned (the device silent, an
  Abort, its Error, a port of a vendor's network type, an SC port that
  doesn't name all its certificate Files, or an Object_List or a reference
  that doesn't decode), every File's File_Size there is refused the same way,
  saying the server couldn't learn whether the File holds a certificate.
  Such a File has no path over MCP at all: no plan covers it, and a
  person's approval at an attached TUI doesn't either. A device with no
  SC port leaves its Files at T3, as before. Over MCP a write that isn't on the T1 allow-list (Present_Value of
  an input, output or value object; a name other than the Device's; a
  description or location; state texts other than an output's; units) is
  T3 at any priority (an Accumulator's or an Access Door's Present_Value
  at 16 among them): the table is a floor, so a device that shows a
  Priority_Array never lowers it, and the host's form can't approve it.
  A plan grant that names the property can, unless the object type
  decides the tier (a Schedule's, an Accumulator's or an Access Door's
  Present_Value, a setting raised only because its object is access
  control, life safety, a lift or a Network Port, an Audit Log's Enable),
  or its value is itself a priority, an address or a place to write or
  report to, or what an object writes to its references at its own
  priority (Priority_For_Writing, a Priority_Array, a lighting command or
  its default priority, a Command's action lists, object, loop and target
  references, recipient lists, address bindings, the device address
  proxy table, the authorization server, a Schedule's weekly and
  exception schedules, default and effective period, a Calendar's dates,
  a Timer's state and running flag, a Staging object's stages), which the
  plan's ranges can't bound; an alarm limit, enable or delay is covered
  where named. The person at an attached TUI can approve
  any of them. That covers Out_Of_Service and
  Relinquish_Default, as well as the TUI's T3 group (#2973; the lists are
  in `crates/bacnet-tool/src/safety/tiers.rs`). The
  result names each write's `outcome` (the
  TUI's outcome JSON), `applied` (true, false, or null when unknown) and
  `ledger_id`, with a `revert` hint, and `audit`, why, when the audit log
  couldn't record that outcome; when a write isn't acknowledged it is
  an error result (`error`: `timeout` with `applied: "unknown"`, `bacnet`,
  `failed` or `refused`) holding the same rows.
- **Approval.** The first call reads the targets (the TUI's pre-read) and
  previews the change. A blocked change (priority 6, which MCP never
  allows) is refused (`priority-6`). A plan grant in force approves the
  writes it covers at once, under the workspace's lock; one it doesn't
  cover is refused (`outside-plan`). Otherwise the client may approve T1
  only (a property on the allow-list, at priority 9 to 16 or with none):
  T2 and T3 are refused (`needs-verified-approver`, with the
  reason the change is above T1). A T1 write returns
  `input_required` (multi round-trip requests, 2026-07-28) with a form
  elicitation `confirm` (the device and its address, the canonical
  targets, the value now and after,
  the Present_Value change and the planner's notes; device text cleaned and
  labelled) and a sealed `requestState`. An older-revision session that
  declared form elicitation (or the capability without a mode, as
  2025-11-25 and earlier clients do) is asked by the server instead, with
  an `elicitation/create` request carrying the same form (#2158): the
  call waits for the answer, holding no lock, until 5 s before the sealed
  state would expire (115 s), then goes on as the retry would. Accepting
  sends the write (`confirmed_via: "server-elicitation"`); declining or
  cancelling is recorded as `declined`, nothing sent. No answer in time,
  an error answer, the call cancelled or the server shutting down is
  refused (`confirmation-expired`, the audit saying which), nothing sent,
  and the request is cancelled at the client. One such request waits at a
  time: meanwhile another write from that client that no plan grant
  covers is refused (`confirmation-pending`) before anything is read,
  unasked and with nothing sent. A client that
  declared neither, or URL elicitation only, is refused
  (`elicitation-unsupported`).
- **Arming.** A write needs an armed session or a plan grant in force, as
  in the TUI. With `mcp_arm = "elicit"` the confirmation of a write while
  unarmed arms a 15-minute session too (audited `arm`); with `never` (the
  default) only a plan grant arms MCP writes (`not-armed`). Never
  `dangerous`.
- **The retry** carries the form's answer and the state. The state is
  XChaCha20-Poly1305 under a key drawn per process, with the principal and
  the tool as associated data, and holds a digest of the arguments, a
  digest of the preview (the device's address included, #2560: a device
  named by its instance that has moved by the retry previews another
  address, and is refused as `stale`), a nonce and a 120 s expiry (the
  process's own clock). A forged or changed state, or another caller's
  (`confirmation-invalid`), an expired one (`confirmation-expired`), one
  used before (`confirmation-replayed`; a state opens once even when the
  retry is then refused) and different arguments (`confirmation-mismatch`)
  are refused and audited, with nothing sent. A declined or cancelled form
  is audited `declined`. The confirmed write runs on a task of its own: it
  takes the workspace's lock (refused `workspace-locked`, naming the
  holder, when another process holds it), reads the targets again, refuses a preview
  that changed (`stale`, audited as a stale decline), records each write as
  `sending` in the audit log and then the ledger, sends, and settles; a
  timeout leaves the entry `unknown`. A write that either can't record
  first isn't sent, nor is any other write of its call: it is an error
  result (`refused`, each outcome `not-sent`, with why) (#2969). When it is
  the log, the ledger isn't touched; when it is the ledger, the old one is
  put back, and the result says so if its file still lists the write as
  `sending`. In the log, a `sending` record with no outcome after it means
  the write may or may not have gone. The lock is released after. A
  planned write and a revert run on such a task too. Once a write is handed to its task
  the call never answers that nothing was sent: a cancel only stops the
  waiting, and a call past its budget answers `error: "pending"` with the
  `ledger_ids` recorded so far, `bacnet://ledger` to follow and no retry
  hint: `applied: "unknown"` once an entry is recorded, `sent: false`
  before. The tasks are tracked: a shutdown waits for them, at most one
  call's budget plus its 15 s grace (45 s by default), so their outcomes
  reach the ledger and the audit log. Whoever takes the workspace's lock
  settles every entry left `sending` as `unknown` (audited), whatever run
  wrote it: a writer in flight, in any process, holds that lock until it
  has settled (the TUI for its whole session, MCP for each write), so such
  an entry has no writer left. A task that panics is settled that way at
  once.
- **`bacnet_revert`**: `entries` (at most 100 ledger ids) or `all`, this principal's
  MCP entries only (`not-yours` for another's), on devices the policy
  reaches, checked by the address each entry's write went to
  (`network-not-allowed`, `device-not-allowed`). A revert is a write
  (#2968): each entry's revert takes the tier of the write that puts its
  old value back (its priority, the object type and property, and the
  allow-list raise), and is approved as `bacnet_write` would approve that
  write. A plan grant in force covers it only where it would cover the
  write (else `outside-plan`), and counts it against the plan's budget;
  with no plan, the client confirms the T1 reverts (one confirmation for
  them all, which arms the session like a write's, and is refused as
  `stale` if the entries it showed change before the retry), and an
  entry at T2 or T3 is left (`needs-verified-approver`) for a person to
  revert from the bacnet TUI. With `mcp_arm = "never"`, no armed session
  and no plan, nothing is reverted (`not-armed`). Latest write first,
  through the desk, which reads each slot or property first and leaves an
  entry whose target no longer holds the value written (nor the old one):
  putting the old value back would overwrite what it holds now (a fresh
  write does it, at its own tier). Before that read, an entry another
  writer has written over since (the person at the TUI or another
  principal, with a later entry of theirs for the same slot or an
  overlapping part of the same array, #2988) is left with nothing sent,
  its outcome naming that writer and their entry: putting the old value
  back would undo their change too. So is an older entry of the agent's
  own while its newer entry for the same target (one made after another
  writer's change, or at another address) is still in effect, its outcome
  naming that entry, its target and its address ("a later change for the
  same device instance, object and property is still in effect"): latest
  write first, each change unwinds in turn. An entry that can't be
  reverted (its old value unknown, or its target changed since) holds back
  every older entry for its target; deleting it from `ledger.json`, while
  no server or TUI has the workspace open, lets them go, and that change
  is then forgotten, to be put back by hand if it needs it. A server or
  TUI still running saves its own copy over the file, so the deletion may
  be lost; that is safe, since each revert reads its target first. A plan grant's budget is spent before
  that read, so an entry left this way still counts against it. The
  result names each entry's outcome, how many were `reverted` and how
  many are `left`. An entry not approved is listed under `skipped` with a
  `reason` and why (and counted in `left_for_a_person`), stays in the
  ledger, and gets an audit record (`revert`, outcome `skipped`); it
  doesn't make the call an error. That includes an entry an older release
  wrote for the `person-only` group, which is never reverted over MCP
  (#2973), and an entry for File_Size of a File an SC port names, or of
  any File on a device whose ports can't be read (#3117), read where the
  entry's write went once the policy allows that address. It sends no Who-Is:
  an entry whose device the discovery table can't place (a routed station
  with no row, or an entry from before addresses were kept whose instance
  no row claims) is reported not reverted, saying why.
- **The device at the address.** A write or revert goes to its address
  only while the discovery table's row there claims the device it was
  confirmed for; another instance there now refuses it with nothing sent
  (#2560). A write or revert to a local address with no row (aged out, or
  after a restart) asks the device which it is first: one ReadProperty of
  its Device object's Object_Identifier per address, and no Who-Is. A
  revert is checked against the policy where the desk finds the entry's
  device, in its local form, and an attached revert only goes to the
  address the person confirmed.
- **A write the ledger can't record** (#3332): a write of `all`, `required`
  or `optional`, one to array index 4294967295, or one past the 10,000
  changes the ledger keeps, say. It is refused (`unrecordable`, the message
  saying why) once planned, before the client or a person is asked and with
  no plan budget used: nothing is sent, and the audit log has each write of
  the call as `not-sent`. One such write refuses a whole batch.
- **A ledger file that can't be used** (#2985). The ledger is read as
  untrusted input: a file this release couldn't have written (not a
  regular file, over 32 MiB, another format, over 10,000 entries, an id
  used twice, an entry whose target, priority or values no write
  records, an entry naming a writer no release writes (the TUI with a
  principal, MCP without one, a principal or front end name that is
  empty, over 256 bytes or holds a control character) is refused whole
  and left as it is; an entry naming a front end this
  release doesn't know loads, as no writer's. That includes a ledger
  written by 0.16 or earlier while it holds entries, since one entry
  there may hold two writers' changes: revert them with the release that
  wrote it (an empty one loads, and is saved in this format). Every write and revert is
  then refused (`ledger-refused`, or `ledger-unreadable` when the file
  can't be read; the message names the file and why) with nothing read or
  sent, and `bacnet://ledger` lists no entries. When the reason names an
  entry, fix or delete that entry in `ledger.json` and the others keep
  their reverts; or move the file aside and revert its changes by hand
  from it (each entry gives the device, object, property, priority and the
  old value's bytes in hex). The next call reads it again. An old value a
  device returned that doesn't decode, which an older release kept as it
  came, loads as unknown: that change can't be reverted, and the rest
  load. The message carries none of the file's content and is cut to
  1,000 characters. Values in a confirmation and in `bacnet://ledger` are
  shown as their bytes decode, never as the file's text: a state shows as
  its number, and a long value as its first part, after a mark saying
  how much of it that is. A confirmation gives each value a line of its
  own after its label (#3002): `now:` and `writes:` for a write,
  `Present_Value now:` and `Present_Value will be:` when that changes, and
  `before:` and `after:` for a revert. A value is cut to keep its line to
  80 columns, a character outside ASCII counted as two, and a cut one ends
  in `…`; a host narrower than 80 columns can still wrap it. An old value
  that couldn't be read is `?`. A confirmation whose old and new values
  show alike though they differ says so above them. Text from the file
  (principal, time) is cleaned and cut short. A write whose entry the
  ledger couldn't load again, past its 10,000 entries, or taking the file
  past 16 MiB is refused before it is sent.
- **Plan grants** (`[mcp.plan]`: `devices`, `properties` (`present-value`
  by default), `priority_min` and `priority_max` (8 and 16 by default),
  `max_writes` (1 to 10,000), `hours` (1 to 8), `reason`). A plan names
  properties, not object types: a write the table raises is covered when
  its property is listed, except that `present-value` covers only the
  input, output and value objects (never a Schedule's, Timer's, Channel's,
  Staging's or Accumulator's), nothing covers the `person-only` group
  (File_Size of a File an SC port names among it, #3117), and
  nothing covers a property whose value is itself a priority, an address
  or a place to write or report to, or what an object writes at its own
  priority (`priority-for-writing`, `priority-array`, references,
  recipient lists, address bindings, the address proxy table, the
  authorization server, schedule, calendar, timer and staging contents;
  #2973). Plans
  run from
  `bacnet mcp authorize` (never from a later time than now, so a
  hand-edited time can't lengthen one; the server refuses a plan running
  more than 8 hours from start), which spells out what the plan lets
  through without a prompt and warns when its range includes priorities
  1, 2 or 5. The budget is counted in the profile workspace beside the
  ledger (`plan-budget.json`, #2159), for that authorization, so a
  restart doesn't reset it and authorizing again starts it at zero. The
  count and the authorization carry no key: whoever can edit the workspace
  or the profile can change them (above, #2969). Each
  write the plan covers is counted, under the workspace's lock, before it
  is sent, and stays counted when it is then refused or not sent (its
  record can't be written, or a revert's target changed); a count that is
  missing, unreadable, corrupt, left by another authorization, or can't be saved refuses the plan's writes
  (`plan-budget-unavailable`, nothing sent) until `bacnet mcp authorize`
  runs again; the server logs a warning at its start when it finds no
  count to trust, and `bacnet://session` shows why. While a server runs,
  the count it has seen is a floor, so a count file put back from a
  backup can't hand writes out again. A plan that ends between a call's
  check and its task is refused there (`plan-spent`, audited, nothing
  sent): a write answers it as an error result (`refused`), while a
  revert answers a result body that lists each entry under `skipped` with
  that reason, left in the ledger. `bacnet mcp
  serve` warns when writes are offered with `mcp_arm = "never"` and no
  plan, since every write is then refused (`not-armed`).
  Offering writes, letting the client arm, or adding or changing a plan
  clears the authorization (dropping a plan doesn't).
- **Audit.** Every MCP record has `front_end: "mcp"`, `principal`,
  `client` (`claimed_name`, a claim), `tool`, `args_digest` and
  `request_id`, and a write `confirmed_via` (`elicitation`,
  `server-elicitation` or `plan`) and
  `approved_by` (`client` or `plan`, with the plan's reason and count).
  Refusals and declines are recorded without the lock: the audit log is
  append-only.
- Not offered: DeviceCommunicationControl, ReinitializeDevice, and every
  service the design excludes.

## Passive mode and resources

`--passive` lists only `bacnet://session` and `bacnet://ledger` and no
templates; reading any other resource is refused (`refused: passive`), and
a listen stream or a legacy `resources/subscribe` honours only those two.
Nothing that needs traffic is offered.

## Results

- Every result carries `cost` (`requests`, `elapsed_ms`, `throttled_ms`,
  `timeouts`) and, for success, `limits`; paged results carry `truncated`
  and `next_cursor`.
- Errors are `isError: true` results whose `error` says what happened:
  `invalid-argument`, `refused` (with `reason`, and `retry_after_s` when
  rate-limited) and `unknown-device` sent nothing; `bacnet` (the device's
  Error, Reject or Abort, kebab-case names with their numbers),
  `network-reject` (a router on the way refused the request: `router` in
  the link's own form, or `0x` and hex where the transport doesn't name
  its link, #2926, `refused_by` for a farther router that sent it,
  `network`, `reason` in kebab case, `reason_number`, and `reached_device`,
  `no` when the reject was for the request's one frame and `unknown` once a
  retry or a segment went first, or while the reject may have been for an
  earlier request or another message of this server's to that network,
  #2724, #3240, #3244. After a request got no answer, those that follow each
  other to a network its router refuses all say `unknown`),
  `timeout` (with `router_busy`, the router and network, when a router said
  it was busy before the request timed out) and `failed` did. An unknown tool or arguments outside the schema are
  JSON-RPC errors (-32602), and so is a tool this configuration doesn't
  list (a passive server's read tools). A test checks every tool's
  results, success and error, against its output schema. A cancelled call
  (`notifications/cancelled`) drops its future, so it sends nothing more.
- Values are `{display, typed}`: the shared formatter's text, and its
  typed form, `bacnet_ops::format::Datum`, the shape the CLI's JSON uses
  (numbers as numbers, `{value, name}` for enumerations, `{bits, names}` for
  bit strings, `{type, type_number, instance}` for objects, `{element,
  text}` for constructed elements, with `fields` for an Event_Parameters
  value: its algorithm and each member by name, each a typed value). Raw
  hex only for octets that don't decode.
- Device text is an envelope, leaf by leaf: names, descriptions, vendor
  strings, a character-string value in `typed`, and the `text` of a
  constructed element whose kind can hold a string (a name and value, a
  schedule's values, an access result, an unnamed kind), but not of one
  that can't (a time stamp, a date and time, a reference, a date range:
  the kinds in `bacnet_ops::format::PLAIN_ELEMENTS`). An element's
  `fields` are values in turn, so a character string among them (a
  change-of-characterstring alarm value) is enveloped too. The display text is
  enveloped whole only when the value holds device text. Each envelope is
  `{untrusted, source, truncated}`: C0 and C1 controls and the line and
  paragraph separators become spaces; format characters (category Cf:
  bidirectional, zero-width, tag characters and the rest), variation
  selectors and Hangul fillers are dropped; `http://` becomes
  `hxxp://` (other schemes `scheme[:]//`), and the text is capped (256
  characters by default). A character string's display text comes to the
  envelope already escaped as the value grammar writes it (`\"`, `\\`, and
  `\u{..}` for a control, separator or format character, #2993), so the
  envelope shows those by their codes instead of dropping them. It still
  drops a zero width joiner, which the escaping keeps as the screens do,
  and defangs and caps the text, so an envelope's text is for reading, not
  for typing back; a value the CLI or the TUI shows whole reads back
  exactly.
  The 223 export's Turtle keeps device text exactly, escaped, outside any
  envelope.
- Cursors are `hex(body).hex(HMAC-SHA256)` under a key drawn per process,
  binding the tool, a digest of the principal (the OS user's name doesn't
  show), a digest of the other arguments, an expiry (10 minutes) and the
  position.

## Profile keys

Every key of a profile's `[mcp]` table is optional; an unknown key fails the
profile's load. The defaults are `DEFAULT_RATES` and `DEFAULT_CAPS` in
`crates/bacnet-cli/src/tui/profile/mcp.rs`, which a test holds equal to
`bacnet_mcp::policy::{Rates, Caps}`. The limits are `Policy::validate`'s: a
value outside them stops the server from starting. Rates are requests a
second.

| Key | Meaning | Default | Limits |
|---|---|---|---|
| `networks` | Networks the tools may reach; 0 is the local one | all | not 65535 |
| `devices` | Device instances it may reach, each `"low-high"` or `"N"` | all | 0 to 4194303, low no higher than high |
| `slow_networks` | Networks held to `slow_rate`, such as a slow MS/TP trunk behind a router | none | not also in `fast_networks` |
| `fast_networks` | Networks held to `fast_rate` | none | not also in `slow_networks` |
| `broad_discovery` | A global, unbounded or wide Who-Is (and `bacnet_network_map`'s `send`), one a minute | `false` | |
| `max_rate` | Across all networks | 20 | 1 to 1000 |
| `network_rate` | To any one network | 20 | 1 to 1000 |
| `slow_rate` | To a network in `slow_networks` | 2 | 1 to 1000 |
| `fast_rate` | To a network in `fast_networks` | 5 | 1 to 1000 |
| `principal_rate` | For the agent | 5 | 1 to 1000 |
| `principal_burst` | Requests the agent may send at once | 20 | 1 to 1000 |
| `max_values` | Property values one read returns | 100 | 1 to 1000 |
| `page_devices` | Devices on a discovery page | 200 | 1 to 2000 |
| `page_objects` | Objects on an object-list page | 200 | 1 to 2000 |
| `max_text` | Characters kept of a device-supplied string | 256 | 16 to 4096 |
| `call_budget_s` | Seconds a call may wait on the limits and the network | 30 | 1 to 600 |
| `mcp_writes` | `"elicit"` offers `bacnet_write` and `bacnet_revert` ([Writes](#writes)), on stdio and through the TUI ([Attached to the TUI](#attached-to-the-tui)) | `"never"` | `"never"` or `"elicit"`; `"elicit"` needs the profile's workspace, and is refused beside `writes = "never"` in `[safety]` |
| `mcp_arm` | `"elicit"` lets the client's confirmation arm a write session | `"never"` | `"elicit"` needs `mcp_writes = "elicit"` |
| `tui_listener` | Whether `bacnet tui` listens for agents on its local socket while the profile is open ([Attached to the TUI](#attached-to-the-tui)) | `true` once MCP is authorized | `true` or `false`; never listens without the authorization |
| `[mcp.plan]` | Writes approved in advance ([Writes](#writes)): `devices` and `max_writes` (1 to 10,000) and `hours` (1 to 8) are required; `properties` defaults to `["present-value"]`, `priority_min` to 8 and `priority_max` to 16 (both 1 to 16); `reason` is optional | none | needs `mcp_writes = "elicit"` |

`bacnet mcp authorize` writes `authorized_at_unix`, `[mcp.authorized]` and
`authorized_transport`; don't edit them by hand ([Operation](#operation)).
A change that raises a rate or a cap, adds a network or device, enables
broad discovery, writes or arming, changes a plan in any way, takes a
network out of `slow_networks` or `fast_networks`, or turns `tui_listener`
back on clears that consent.

## Limits

Every request goes through `RequestLimits`: the caller's token first (5 a
second, burst 20), then the device's gate (one outstanding request), then
for a device behind a router the turn on the path to its network (one
outstanding request there), then its network's rate (20, or 2 for
`slow_networks` and 5 for `fast_networks`; a router doesn't say what link it
reaches), then the
global rate (20). A request books its slots and token as it starts
waiting; one cancelled before it goes, whichever of those it is waiting
for, gives them back, so later requests don't wait behind it. Each tool
call runs on its own task under an `Account` that counts its requests and
waits. A call that pages stops at its budget (30 s) and returns a cursor;
one still waiting `budget + 15 s` later returns `refused: rate-limited` if
it sent nothing, else `timeout`.

So every network has a rate of its own, by default as high as the global one.
One busy network behind a router can then fill the global rate beside renewals
of watches, and requests to the others can wait without an end
([how renewals wait](rust-api.md#the-renewals-of-subscriptions)). It takes more
requests without a turn there, as a Who-Is, than the agent's 5 a second: a higher
`principal_rate`, or a person's own in the TUI beside the agent's. Or it takes
renewals that go unanswered beside a watch's polls there. With two tasks that
renewed and 12 requests without a turn a second, a reader of a local device had
no place in five minutes; with 5 it had nearly three a second. What helps is a
`network_rate` so far below `max_rate` that the networks that are busy at once
stay below it together: at 15 of 20 the first reader had ten a second. In the TUI
this holds while an agent is attached; without one no network has its own rate.

## Operation

- Stdout carries only JSON-RPC. `mcp.rs` denies `print_stdout` and
  `print_stderr` though the CLI allows them, tracing goes to stderr, and
  `crates/bacnet-cli/tests/mcp_stdio.rs` checks every stdout line.
- Live traffic needs a profile (maintainer decision, 2026-10-25). Without
  one, `serve` runs only with `--passive`; with one, transport flags are
  refused, since they would change the transport that was authorized.
  A BACnet/SC profile's `key_exchange` and `peer_chain_limit` (the most
  certificates the hub may present, 1 to 16, 4 by default; #2889) are part
  of that transport, and every `bacnet mcp` action refuses
  `--sc-key-exchange` and `--sc-peer-chain-limit`, naming the key to set
  instead. `transport_security` shows the policy, and `tls.peer_chain_limit`
  the limit the live connection was made under (#2902). A profile's
  `authentication` (#2872: `any-supported`, or `ml-dsa-required` beside
  `key_exchange = "hybrid-required"`) is part of the transport in the same
  way: changing it is authorized again, every `bacnet mcp` action refuses
  `--sc-authentication` naming the key, and `transport_security` shows
  `authentication_policy` with its note, on the link and in `tls`. The same holds for
  `hub_name_check` and `hub_key_pins` (#2855): turning the check off, or
  changing the pins, is authorized again, and `--sc-hub-name-check` and
  `--sc-hub-key-pin` are refused. `transport_security.tls` reports what the
  dial learned in `peer_name` (`matched`, or `not-matched` when the check
  is off) and `key_pin` (`none-set` or `matched`), and the scheme the hub
  signed its handshake with in `peer_signature_scheme` (#2904).
- A profile serves MCP only once `bacnet mcp authorize` (a person typing
  the profile's name in a terminal) records, in the `[mcp]` table,
  `authorized_at_unix`, the table it covered as `[mcp.authorized]`, and the
  profile's transport settings as `authorized_transport`. A time without
  both authorizes nothing. These are a record of a person's consent, not a
  signature: see what the controls bind, under [Writes](#writes). Loading a profile whose table now does more
  (more networks or devices, broad discovery, a higher rate or cap, a
  network no longer slow or fast) or whose transport changed clears it.
- Reads are logged on stderr as summaries, always: one `read call` line
  per call (tool, device, requests, outcome) and `read summary` counts per
  device at shutdown. The `bacnet_mcp::reads` target stays on at info
  whatever `-v` or `RUST_LOG` say; they set the rest. They are not written
  to the TUI's `audit.jsonl`.
- A live server serves its profile alone from before its transport is
  built until it exits, writing or idle: it holds `serving.lock` in the
  profile's workspace exclusively, as a TUI session on the profile and a
  one-shot `bacnet write` do, since each builds the profile's own
  transport (the same port, VMAC and Device UUID). So one front end runs
  on a profile at a time (#2979, #3038): a server doesn't start while a
  TUI session or a write has the profile, exiting non-zero with a message
  naming it and its process id (`this profile is served by bacnet tui
  (pid 4242)`; on Windows, which can't read the locked file, only that
  another bacnet process has it); a TUI session doesn't connect while a
  server runs; and a write is refused (`workspace-locked`). A passive TUI
  session takes no hold, but it is B/IP only and listens on the profile's
  own port: beside a server on the same profile both must share it
  (`share_port = true` in the profile), and it sees only the traffic that
  reaches its own socket (see Port sharing in [CLI.md](CLI.md#port-sharing)).
  To watch an agent's work, give the TUI a profile of its own, or attach
  the agent to the TUI ([below](#attached-to-the-tui)).
- A live server checks the profile's workspace before it reads or writes
  anything there, as the TUI's listener does (#2969), and doesn't start on
  one others could reach. On Unix the workspace must be a directory of
  yours, not a symbolic link, and one of yours with a looser mode than 0700
  is narrowed to 0700, with a line on stderr saying so. On Windows it must
  pass the listener's rules for who may list or change it
  ([below](#attached-to-the-tui)); nothing is narrowed there. The error
  says what to change.
- `--passive` builds no client; only `bacnet_discover` (which refuses to
  send) and `bacnet_decode` are listed, and only the session and ledger
  resources.
- SIGINT or SIGTERM (Ctrl-C on Windows) shuts the server down gracefully:
  listen streams complete and COV subscriptions are cancelled.
- A request whose handler panics (a bug) is answered with an internal
  error, and `serve` then exits with an error naming the panic, rather
  than serve on with whatever state the panic left (#2203).

## Attached to the TUI

Phase 4 (#2185; the Windows named pipe, #2201). While
`bacnet tui` has a profile open, agents can attach to it instead of
starting their own client: `bacnet mcp connect --profile NAME` passes its
stdin and stdout to a local socket (on Windows, a named pipe) in the TUI's
process, byte for byte, and the agent host
launches it as it launches `bacnet mcp serve`. Without `--profile`, it
attaches to the only profile a TUI is listening on (one whose listener
holds its lock, below), and asks for a name when there are several. With no TUI listening it exits non-zero, saying so on
stderr; when the TUI ends the session it exits cleanly.

- **When it listens.** Opening a profile that is authorized for MCP
  (`bacnet mcp authorize`) starts the listener, unless its `[mcp]` table
  sets `tui_listener = false`; a profile authorized before this release
  starts one too after the upgrade, for your own user, and the log pane
  says so. Its agents write only if the table already set `mcp_writes =
  "elicit"`, and then only what you confirm in the TUI with its write
  session armed. An unauthorized profile, a passive session, an
  MS/TP monitor, or a command line whose transport flags change the
  authorized transport gets none, and the log pane says why whenever the
  profile asked for one. The status bar shows `MCP n`, the agents
  attached, while it listens, and `MCP off` when a listener the profile
  asked for couldn't start.
- **One client.** Each connection gets its own MCP session, as a stdio
  server does, under the profile's `[mcp]` reach and caps, as the TUI's
  OS user. Its reads go through the TUI's client: the same low-level client,
  transport and UDP port, the same device gates, and the watch list's
  rate meter counts them. The agents are one principal, so their sessions
  share one `principal_rate` budget, one watch hub (256 points between
  them, as for one stdio server), one per-principal point cap, and the
  once-a-minute limits on broad Who-Is, router queries and BBMD surveys;
  the hub's subscriptions use
  subscriber process identifiers of their own, so an agent leaving a
  point the watch list also watches never cancels the TUI's subscription.
- **Limits while an agent is attached.** With no agent attached the TUI
  keeps to its own `--max-rate`. From the first agent's connection until
  the last one leaves, the table's rates join it: the global cap is the
  lower of the TUI's and `max_rate`, and `network_rate`, `slow_networks`
  and `fast_networks` pace every request to those networks, the TUI's own
  included. The log pane notes each switch.
- **Writes, approved in the TUI.** Read-only unless the table sets
  `mcp_writes = "elicit"`; then the socket (or pipe) lists `bacnet_write`
  and `bacnet_revert`, and the person at the TUI approves every write, at
  every tier, as they would their own. The client's confirmation,
  `mcp_arm` and a `[mcp.plan]` play no part here (a plan grant still
  works on stdio).
  - A write's first call reads the targets and previews the change at its
    tier over MCP (a write off the T1 allow-list is T3 at any priority,
    and the dialog says why; priority 6 and the `person-only` group,
    File_Size of a File an SC port names among it, are refused). The
    TUI's desk reads the ports again on its own memory of them before it
    sends, and refuses, recorded, a File it knows as a certificate's that
    the server's read didn't. The call then waits, outside its `call_budget_s`, for the
    TUI's answer.
  - The request opens the TUI's preview dialog under an "agent request"
    banner naming the agent (its connection number, and the name its
    client claims). The dialog is the TUI's own: a key within 300 ms of it
    opening is ignored, T1 takes Enter, T2 `y` and T3 the device instance
    typed out, and after 120 s it is declined. It lists every write in the
    order it goes (a revert's newest first, a WriteProperty each), and a
    list longer than the screen pages (`PgDn`, `PgUp`) under the banner,
    with the keys in view: Enter, `y` or the typed instance counts only
    once every page has been shown whole (#3050).
  - The TUI's write session must be armed (`W`), and its profile mustn't
    set `writes = "never"`; otherwise the request is refused at once
    (`not-armed`, `write-not-granted`), unshown.
  - Requests queue one at a time, oldest first, with no "approve all". The
    banner and the status bar (`MCP n, m to confirm`) show the queue. It
    holds 4, the one on screen included; one more is refused
    (`approval-queue-full`). A request waits behind another dialog the
    person has open.
  - Disarming the TUI (`W`, or the write session running out) refuses
    every request it holds at once, the one on screen included, with
    `not-armed` and nothing sent, rather than leaving them to be refused
    when confirmed.
  - **Host timeouts.** Agent hosts often end a tool call after about 60 s,
    while the dialog waits up to 120 s, and a request queued behind
    others waits longer. A request answered after the host gave up is
    still sent if confirmed, but the agent never hears the result; it can
    read `bacnet://ledger`. Raise the host's tool timeout where it has
    one, and answer requests promptly; the agent pane shows each one's
    age.
  - Confirmed, the write runs on the TUI's own write session: the targets
    are read again (a preview that changed is refused `stale`), the
    ledger records it as the agent's (`front_end: mcp` with the
    principal, so `bacnet_revert` can undo it, and the TUI's `R` too),
    then it is sent and audited with `confirmed_via: "tui"` and
    `approved_by` the TUI's OS user. The call returns the outcome as on
    stdio, and the TUI flashes it.
  - Declined, timed out, the TUI quitting or its session ending, the call
    returns `declined`, with nothing sent, and the agent's session audits
    it (`event: "declined"`, `asked_via: "tui"`). A string value in the
    dialog shows its quotes, backslashes and control or invisible
    characters escaped (#2993); other device text is cleaned of them; both
    are cut to 80 characters, and the client's claimed name loses any quotes. An agent that cancels
    its call (`withdrawn`) or disconnects has its request taken off the
    queue, or its dialog closed. However the TUI or the agent ends, no
    call waits longer than the queue's full turn (490 s).
  - `bacnet_revert` is confirmed in the same dialog (the banner says it
    reverts): it shows the writes that put the pre-images back, each at
    the tier of the write it undoes (T1 at least; undoing a write off the
    allow-list is T3, as the write was), and the TUI's write
    session must be armed, checked again just before anything is sent
    (`tui-refused` otherwise). The desk sends exactly what was confirmed:
    it rebuilds the revert from the ledger as it is then, and refuses it
    as `stale` when that differs (an entry id another write has taken
    since, or a later write to the slot merged into the entry), with the
    device checks run again. Its scope is every MCP entry of the TUI's
    OS user, the principal: every agent's, through the TUI or on stdio,
    not only this agent's. The dialog confirms one device, so the
    entries named (or all of them) must be on one device
    (`several-devices` otherwise).
  - A key pressed within 300 ms of the dialog's first frame is dropped,
    digits typed toward a T3 confirmation included, measured on the wall
    clock from that frame. A request that arrives while a filter is being
    typed waits until the filter is done, so the dialog never takes its
    keys.
  - `no-approver`: the TUI's session ended (or wasn't connected) before
    the change went, so nothing was sent. A dropped job whose write had
    reached the ledger answers `pending` with `applied: "unknown"`
    instead.
- **The agent pane.** Screen 8 (`8`, listed on the top line while the
  listener runs) shows the attached agents' tool calls, newest first:
  the time (UTC), the agent (its connection number and the name its
  client claims), the tool, a short summary of the target, the outcome
  (`ok`, `refused:` and the reason, `declined` or `withdrawn`, `stale`,
  or `error:` and its kind) and the cost: the requests charged to the
  call, the re-read before a write and the writes sent included, and how
  long it took. It keeps the latest 500 calls; older ones are dropped,
  and the heading counts them. Above the calls it lists the write
  requests waiting for you, each with its age, the one on screen with
  the seconds left before it is declined, and a warning once a request
  is older than a host's usual 60 s. The heading gives the agents' share
  of the request meter, and the watch list's meter adds the same share
  (`agents n/s`): a request counts as an agent's when it is charged to an
  agent's call or to the agents' watch hub, so the pane and the meter
  agree. The sessions record each call on the listener's threads; on each
  tick of its loop the TUI copies the list if it changed, skipping the
  tick rather than waiting when a session holds it. Scrolled down, the
  pane keeps the same calls in view as new ones arrive.
- **The socket (Unix).** `mcp.sock` in the profile's workspace. The workspace
  must be a directory of yours, not a symbolic link; one with a looser
  mode than 0700 is narrowed to 0700 when the listener starts, and the
  log pane says so (new workspaces are made 0700). The socket is made
  0600, and every connection's peer credentials (`SO_PEERCRED`, or
  `getpeereid` on macOS and the BSDs) must name the TUI's own user before
  any MCP message is read. A refused connection is closed and audited. A
  TUI running as the overflow uid (65534), which peers in other user
  namespaces report, doesn't listen. A socket path longer than the OS
  takes (103 bytes on macOS and the BSDs, 107 on Linux) is refused before
  binding: use a shorter profile name or point `BACNET_CONFIG_DIR`
  somewhere shorter. At most 8 agents attach at once, and a connection
  that sends no MCP message within 30 seconds is closed (once open, a
  session may sit idle). `bacnet mcp connect` probes the lock with a
  shared lock, and a starting listener retries for a moment, so a probe
  never keeps a TUI from listening.
- **The named pipe (Windows).** `\\.\pipe\rusty-bacnet-mcp-` and a hash
  of a salt, a nonce of the TUI's run and the workspace's canonical
  path, so each profile has its own and `connect` finds it with no
  setting (#2219, #2237). Pipe names are one namespace for every user of
  the machine, so the salt keeps another user from working the name out
  in advance from the path. Neither hides the name while the TUI
  listens, since any local user can list the pipes then; but each time
  the TUI starts listening it picks a new nonce, so a name seen during
  one run is useless for the next: a pipe someone makes under it while
  the TUI is closed doesn't stop the TUI listening again, under another
  name. While the TUI listens, its first instance holds the name and
  nobody else may add one (see below). The nonce is 32 random bytes in
  `mcp-pipe.nonce` in the workspace. The TUI writes it after taking the
  workspace's lock and claiming the pipe's name: to a new file owned by
  its user and open to nobody else from creation, synced, then renamed
  over the last run's, so a reader finds one whole file or the other.
  A rename that fails for a moment (a reader holding the old file, say)
  is tried twice more; one that keeps failing leaves the TUI not
  listening, with an error that says to try again. It removes the file
  first thing as it stops; one left by a TUI that crashed names a pipe
  nobody holds, and `connect`, which reads the nonce on every connect,
  says that no TUI is listening, as it does with no nonce file. Should
  someone who saw a crashed TUI's name make a pipe under it, `connect`
  refuses it with the message naming its owner or user, and passes it
  nothing; that is safe. The salt stays, though the nonce alone would
  hide the name: it costs one read, and keeps the name unknown to others
  should a nonce ever be reused. The salt is 32 random bytes in
  `mcp-pipe.salt` in the workspace, made by
  the first TUI to listen there and owned by its user. Two TUIs starting
  at once agree on one salt: each writes its own under a temporary name
  and links it into place, and the one that finds a salt there already
  takes it. The TUI refuses a workspace that is a junction or symbolic
  link, that isn't owned by its user, SYSTEM or the Administrators
  group, or that lets anyone else list or change it or, through an
  inherit-only entry, read or change what is made in it (#2969; the error
  shows the `icacls` commands to fix it). An OWNER RIGHTS entry is the
  owner's, so it passes: a directory Python makes with mode 0o700 has one,
  and so does a workspace made inside it (#3123). Reading is enough to do harm
  there: a file open to read can be locked, and a locked ledger or audit
  log stops every write. The TUI and `connect` both refuse a salt
  file that isn't a plain file, isn't owned by the user, grants anyone
  but the user, SYSTEM and the Administrators group access, or doesn't
  hold exactly 32 bytes, and `connect` refuses a nonce file by the
  same rules. The salt is never made anew while one is
  there, since a running TUI's pipe name depends on it: remove a refused
  one with no TUI open on the profile. With no salt file, `connect` says
  that no TUI has listened on the profile.
  The pipe's security descriptor is owned by the TUI's user and grants
  access to that user's SID alone, with no entry for Everyone,
  Authenticated Users, anonymous logons, SYSTEM or Administrators (the
  agents are your own processes, and SYSTEM and administrators can take
  any object over through their privileges anyway, so an entry for them
  would only widen access). Its medium mandatory label keeps a process
  of lower integrity, such as a sandboxed one of the same user, from
  opening it to read or write. There is no entry denying network logons:
  remote clients are refused anyway, and a local session that holds the
  network logon SID (an SSH session, say) would be shut out of its own
  TUI. Every instance refuses remote clients. The first instance claims
  the name, so a pipe of that name made by anyone else (another user's
  process, say) is refused rather than joined, and
  the next instance is made before a connected client is handed to its
  session, so the name never goes free while the TUI listens. Before any
  MCP message is read, the client's process (`GetNamedPipeClientProcessId`)
  must run as the TUI's user, by its token's user SID; one that doesn't,
  or whose user can't be found, is closed and audited. `bacnet mcp
  connect` checks the listener's process the same way
  (`GetNamedPipeServerProcessId`), and that the pipe itself is owned by
  the same user, before it passes any byte on, so an impostor pipe gets
  nothing, and it lets the listener identify it but
  never act as it. A pipe has no half-close, so on Windows `connect`
  ends its connection as soon as the host closes stdin. The limits on
  agents and on the handshake are those of the socket.
- **The lock.** A listener holds an exclusive lock on `mcp.lock` in the
  workspace for its whole life, taken before it touches the socket path
  or makes the pipe.
  A second TUI on the same profile is refused when it connects, before it
  would listen, since the first holds the profile's serving marker
  (#3038); the lock still keeps any second listener out, and the first
  keeps serving. On Unix, holding the lock, any socket at the path
  is one a crashed TUI left, and it is removed; a symbolic link or any other file
  there is neither followed nor removed.
- **Audit.** Each connection's open (`mcp-connect`), close
  (`mcp-disconnect`) and each refused peer (`mcp-refused`, with the peer's
  uid, or on Windows its SID, its pid and why) go to the workspace's
  `audit.jsonl`, with `via` set to `local-socket` or `named-pipe`, and
  `front_end: "mcp"` and the principal. At most 10 refusals a minute are
  recorded; the number left out goes with the next refusal record
  (`refusals_not_recorded_before`) and in one record at shutdown.
- **A bug in a session.** The agents' sessions, and every task their
  requests start, run on threads of the listener's own (named
  `bacnet-mcp-agent-N`). A panic there is logged and leaves the screen
  alone; that agent's session ends, with its `mcp-disconnect` record
  giving the panic, while the TUI and the other agents carry on. A
  request whose handler panics answers with an internal error first; on
  stdio, `bacnet mcp serve` exits the same way (see Operation).
- **Ending.** Closing the profile or the TUI stops the listener: each
  agent's listen streams complete, its connection closes, the shared
  watch hub cancels its COV subscriptions, the sessions' threads stop,
  the socket file (or every pipe instance) is removed and the lock
  released. On Windows the run's nonce is withdrawn first, so a
  `connect` during the shutdown already hears that no TUI is listening.

## Tests

- `crates/bacnet-mcp/src/tests/`: the stdio protocol over a pipe against
  an in-process lab (handshake, tool list, survey, errors, cursors, the
  2026-07-28 request form), no write tool unless the profile offers writes, passive
  mode, 500 reads within the global cap, one request outstanding per slow
  device, a slow network held to 2 a second, the injection fixture, the
  policy's reach, broad discovery (wide ranges, ranges outside the policy,
  parallel calls), network numbers, network-paced Who-Is, cancellation, a
  long indexed Object_List across calls, and output schemas (success and
  error results of all thirteen read tools, nested values included; the
  write tools' in `writes.rs` and `plan.rs`).
- `crates/bacnet-mcp/src/tests/inventory.rs` (#2779, #2785): the lab's
  objects in one page and one batch, device text enveloped; each option's
  properties in the batches, fewer objects a request; a 136-object device,
  and its analog inputs alone, in pages holding each object once in
  Object_List order, the list read once and each object asked for in
  exactly one request on the wire; wrong-typed and missing
  properties as problems, not errors; pages under the 24,000-byte bound,
  records past it handed back and one then going out alone, on a device
  whose batches are refused for their size; a spent budget keeping the
  batch answered after it, and a silent device ending a page with what is
  left named; a cancel sending nothing more; an Object_List read element
  by element across calls; an unknown device, type or cursor refused with
  nothing sent, and a changed list after the list read alone; each value
  of `ended`, and an oversized page's text. `tests/inventory_limits.rs`:
  the policy's page; a device without ReadPropertyMultiple (the lab's link
  rejects it) at one ReadProperty a property for no option, values and all
  three; at the default policy, a page ended by the budget with a cursor
  at the first object not read; a later batch let go 7 s past the budget,
  the batch before it kept, and one of several let go with the next call
  asking for half; a stuck first batch named by its range, then by its
  one object; a device too slow for a full first batch making progress
  call by call until every object is read once.
  `tests/inventory_cost.rs` (#2785): a 200-object controller's requests
  through the tool, the CLI's scan and the 223 export, with and without
  ReadPropertyMultiple, the counts the descriptions quote.
  `tools/inventory_data.rs`: a record has the CLI's JSON keys, its device
  text enveloped, and the ReadProperty counts the description quotes.
- `crates/bacnet-mcp/src/tests/export.rs` (#2436): the 223 export of the
  lab (an analog input with its unit, a binary output, a multi-state value,
  an unmapped unit) in one page passing the export's structural check,
  with its counts and three requests (the list, the name, one batch); a
  136-point device in pages whose points concatenate to the whole
  export's, each object asked for once and each page reading only its own
  batches; the base IRI, types and write priority; bad
  options and other calls' cursors refused with nothing sent; a list
  grown or shrunk between pages refused after the list read; a spent
  budget ending a page that the cursor resumes; a later batch let go past
  the budget and the next asking for half; a device silent mid-page;
  the policy's object page; an Object_List read element by element across
  calls; a cancel sending nothing more (through the handler, and over the
  pipe, where it goes unanswered). `tools/export_tests.rs`: a 500-object
  controller in 18 pages under the text cap, an oversized point mid-page
  going out alone, the page cap, and the cursor's position.
  `tests/discovery.rs`: a slow element-by-element list read, calls 200 s
  apart, completing and then served from the cache.
- `crates/bacnet-mcp/src/tests/bbmd.rs`: real BBMDs on loopback. A survey
  from the registration's BBMD reports a missing peer entry, a refused
  read, a silent address (one timeout) and a foreign device near expiry,
  and the wire shows only table reads; a known device's address seeds a
  survey that names mismatched masks; unknown addresses, a device outside
  the policy, a network outside it, no broad discovery, a second survey
  within the minute and passive mode are refused with nothing sent.
- `crates/bacnet-mcp/src/tests/site.rs` and `trends.rs` (part B): finding
  objects by name, type and object, cached names, pages across devices,
  reach and skipped devices; the network map, its broad-request rule and
  its reach; alarms paged with summaries; the decode injection fixture in
  passive mode; trend paging across ReadRange answers cut short and across
  calls, the summary against a brute-force computation (acceptance 7), time
  windows, states, a spent budget resuming without loss, and cancellation.
  `logs.rs` (#2103): an Event Log and an Audit Log paged across ReadRange
  answers cut short and across calls, every record once and in order; the
  per-type summaries against brute-force counts; the message and comments
  of a hostile record enveloped; other objects refused; a time window.
  `limits.rs`: a device silent mid-list or while naming, a list cut by the
  budget, alarms stopped by the budget, the router wait ending with the
  budget, a cancelled router query, and a backwards trend window.
- `crates/bacnet-mcp/src/tests/listen.rs` and `resources.rs` (phase 2):
  two streams on one point make one subscription in the lab device's own
  table (Active_COV_Subscriptions) and the last one cancelled removes it; a
  watched point read without sending; the acknowledgment leaving out
  over-cap, unknown, out-of-reach and malformed URIs; a point the device
  won't subscribe polled with `source: poll`; a storm of 30 changes making
  at most 3 notifications with the latest value read after; a graceful
  shutdown completing two streams at once and cancelling every
  subscription; a silent device reported unreachable; passive mode; the
  device list announced once on arrivals; the resource lists, contents,
  envelope, caches and a cancelled read; `bacnet_watch` across cursors,
  its idle expiry, cap and reach; output schemas include `bacnet_watch`.
- `crates/bacnet-mcp/src/tests/legacy.rs` (#2114): a 2025-06-18 session
  offered `resources.subscribe`, subscribing (twice, one subscription),
  told of a COV change, and unsubscribing, which cancels the subscription
  in the lab device's table; closing the session, and dropping its future,
  releasing every watch; the caps shared with listen streams; refusals as
  -32602 errors with nothing sent; passive mode; the device list announced.
- `crates/bacnet-mcp/src/tests/paging.rs` (#2116): `next` followed from
  the first page lists every lab device once, in instance order, at page
  sizes 3, 5, 10 and 200, with no `next` on the last page even when full;
  devices found between page reads repeat and skip nothing; bad cursors
  (non-digits, over 4194303, a leading `+`) refused with nothing sent; no
  template and no page under `--passive`; every followed page announced
  when a device arrives (listen streams here, legacy subscriptions in
  `legacy.rs`); a stream asking for more than 16 pages honoured for 16,
  with one update per page on a change; legacy pages counted against the
  session's URI bound.
- `crates/bacnet-ops/src/watch/tests.rs`: the hub against the device's
  subscription table: sharing and cancel, a refusal polled every 10 s, a
  coalesced storm, renewal before expiry, a silent device and recovery, a
  property watch, the cap with entries still cancelling, a listener
  joining as the last leaves, shutdown, and no lifetime of zero.
  `scheduler_tests.rs` (#2115): a device's polls batched, a batch too
  large asked a row at a time, RPM refused and remembered, a failed batch
  read property by property, a silent device's growing wait, subscription
  retries and their cancels, a missing device given up, what a point
  reads, the sample stream, a zero coalescing window, and the routed
  notification match.
  `lifecycle_tests.rs`: the first notification after subscribing kept,
  shutdown within its wait with a poll in flight, an arrival as a
  scheduler ends, a one-row batch too large to answer, the cancel of a
  point given up, and a renewal behind a busy gate.
- `crates/bacnet-ops`: network rates, accounts and buckets, a trend page
  charged per request, Who-Is through the client, and the decoder's tests
  (moved from the CLI).
- `crates/bacnet-cli`: the `[mcp]` table, authorization and its
  revocation, the write policy and plan grant from the table, and the stdio
  hygiene test against the real binary. The TUI lists an MCP entry from the
  shared ledger marked `[mcp: "user"]` (`tui/tests/writes_app.rs`).
- `crates/bacnet-mcp/src/tests/writes.rs` and `plan.rs` (#2068): the write
  tools absent with `never` and listed with `elicit`; a T1 write previewed,
  confirmed, sent, ledgered, audited and reverted; T2, T3 and priority 6
  refused; tampered, expired, replayed, mismatched and declined
  confirmations sending nothing; a stale preview; a timeout leaving an
  `unknown` entry; no arming, an unsupported client and the TUI's lock
  refused; 50 plan-grant writes without a prompt, each audited as approved
  by the plan, and writes outside it refused. `writes/seal.rs`: a state
  bound to its principal and tool, opened once, within its lifetime.
- `crates/bacnet-mcp/src/tests/attach.rs` (#2185; Unix, and on Windows
  the reads, the read-only list and the shutdown): an agent
  through the bridge reads the lab on the shared client, which its rate
  meter shows, with no write tool though the policy offers writes; a peer
  of another uid (named by a stand-in for the kernel's credentials, since a
  test can't connect as another user) closed before any MCP traffic and
  audited with its uid and pid; a loose workspace narrowed to 0700, a
  symbolic link or a file refused; a second listener refused by the lock
  while the first keeps serving, a stale socket cleared, and a symbolic
  link or file at the socket's path left alone; `bacnet_revert` refused
  like `bacnet_write`; shutdown completing a listen stream, cancelling its
  COV subscription, ending the bridge and removing the socket.
  `tests/attach_more.rs`: the `[mcp]` limits only while an agent is
  attached; four flooding agents held to one budget while the TUI's reads
  finish; the TUI keeping its COV notifications when an agent leaves the
  same point; the bridge refusing a listener of another user with nothing
  written and unreadable credentials refused and audited (both Unix); an
  idle connection closed after 30 s. `tests/attach_shared.rs`: a second session's broad
  Who-Is within the minute refused and the watch cap counting both
  sessions' points; shutdown not waiting out a silent handshake; an agent
  keeping a shared point's COV updates when the other leaves; an open
  session idle past 30 s kept; a ninth agent refused (`too-many-agents`)
  until a seat is free. `attach_more.rs`, `attach_shared.rs` and
  `attach_runtime.rs` run on Windows too. `attach/guard_tests.rs` (Unix):
  ownership, narrowing on one handle, the re-check after bind, the
  post-bind socket check and the path length. `attach/lock.rs`: the lock,
  a probe's shared lock refusing neither another probe nor, once
  released, a starting listener.
  `tests/attach_pipe.rs` (#2201, Windows): a client named as another user
  (by a stand-in for its token, since a test can't run as another user)
  or with no user found closed unanswered and audited with its SID and
  pid; the bridge refusing a pipe served by another user, or one owned
  by another user, writing it nothing; a second listener refused by the
  lock, and a listener starting again at once after the first stops;
  the listener's first and
  later instances owned by and granting only the test's user, with the
  medium label; the pipe named from the salt and the run's nonce, both
  owned by and open to the test's user alone, a new name each run, the
  nonce withdrawn at shutdown, a crashed TUI's nonce leading to "no TUI
  is listening", a pipe made under a name seen during an earlier run not
  keeping the next run from listening, `connect` reaching the new name,
  and a workspace everyone may list refused.
  `attach/salt_tests.rs` (every platform): the name needing both the salt
  and the workspace, the salt made once, racing makers agreeing on one,
  and a corrupt, linked, non-file or readable-by-others salt file refused
  and left alone, and on Unix the owner and mode rule on made-up owners;
  on Windows, the workspace check. `attach/nonce_tests.rs` (every
  platform): two runs naming the pipe differently, the nonce published
  private, replaced whole and withdrawn, a failing rename retried a few
  times, stale temporary files swept, and a corrupt, linked, non-file or
  readable-by-others nonce file refused. `attach/acl_tests.rs`
  (every platform): the owners and entries the salt file and the workspace
  accept, and each forbidden right refused, in an inherit-only entry too;
  the list Python's private directories carry accepted under each trusted
  owner. `attach/win32_tests.rs` (Windows): a workspace junction refused,
  and a workspace inside a directory Python made private accepted unless
  that directory is open to Users. `attach/pipe_tests.rs`: every instance's refusal of remote
  clients and the first's claim on the name, a name already held under
  a chosen nonce refused with no nonce published, and the kernel's copy of
  the descriptor and label.
  `fence_tests.rs`: unsafe code only in `attach/win32.rs`.
  `crates/bacnet-cli/src/tui/tests/mcp_attach.rs`:
  an agent on an open session's socket reading through its client, on the
  watch list's meter, `MCP n` and `MCP off` on the bar, the watch list's
  first SubscribeCOV keeping the first subscriber process identifier, and
  quitting ending it; `mcp_agent_pane.rs`: the agent pane's frames at
  120x40 and 80x24 (empty, with calls, with a waiting request's age, with
  dropped calls counted), an agent's read, confirmed write, declined write
  and unarmed refusal shown with their outcome and cost, the meter's
  agents' share matching the pane, disarming refusing the queue at once,
  and `bacnet://session` following the TUI's arming; `board.rs` in
  `bacnet-mcp`: the ring dropping its oldest, never waited on, and the
  outcome and target summaries;
  `crates/bacnet-cli/tests/mcp_connect.rs`: `bacnet mcp connect` against a
  listener, stdout JSON-RPC only, and the refusal with nothing listening.
