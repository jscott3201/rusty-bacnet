---
title: "Use rusty-bacnet with AI agents"
description: "Let an AI agent host such as Claude Code discover and read a BACnet site through an MCP server, and write only with a person's approval."
---

`bacnet mcp serve` is a [Model Context Protocol](https://modelcontextprotocol.io) server: an agent host such as Claude Code or Codex starts it as a child process and calls its tools to discover devices, describe them, find and read their objects, read trend logs, event and audit logs and alarms, map the networks, decode frames, and follow points as they change. It is **experimental**, ships in the prebuilt `bacnet` downloads, and is **read-only by default**: a tool that writes is offered only when the profile opts in, and every write then needs a person's approval: in the host's confirmation form for a low-priority (T1) change, or ahead of time in a plan grant the person authorizes with `bacnet mcp authorize`, which covers the others it names (see [Writes](#writes)).

## Install it

Every prebuilt `bacnet` download on the [installation page](/rusty-bacnet/start/installation/) includes `bacnet mcp serve`, and the release also attaches an MCP bundle for Claude Desktop. [Install the MCP server in an agent host](/rusty-bacnet/guides/mcp-hosts/) walks through Claude Desktop, Claude Code and other hosts. A source build enables the server with the CLI's `mcp` feature:

```sh
cargo install --path crates/bacnet-cli --locked --features mcp
```

## Authorize a profile

The server connects through a [TUI profile](/rusty-bacnet/tui/profiles/), whose `[mcp]` table limits what an agent may reach. An absent table reaches every network and device, at the default rates.

```toml
[mcp]
networks = [0, 2001]          # 0 is the local network
devices = ["1000-1999", "5"]
slow_networks = [2001]        # an MS/TP trunk behind a router: 2 requests a second
broad_discovery = false       # true allows a global or wide Who-Is, one a minute
mcp_writes = "never"          # the default; "elicit" offers bacnet_write and bacnet_revert
```

The table also sets the rates (`max_rate`, `network_rate`, `slow_rate`, `fast_rate`, `principal_rate`, `principal_burst`) and the per-call caps (`max_values`, `page_devices`, `page_objects`, `max_text`, `call_budget_s`). The [profile key reference](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/mcp.md#profile-keys) lists every key with its meaning, default and limits; a value outside the limits stops the server from starting.

Before an agent host can use the profile, a person consents in a terminal. The command shows what the table lets an agent reach and asks for the profile's name:

```sh
bacnet mcp authorize --profile plant-a
```

The authorization covers the table and the profile's transport settings. Widening the table later (another network or device, broad discovery, a higher rate or a larger cap, a network no longer marked slow or fast, turning on writes or arming, or turning the TUI's agent listener, `tui_listener`, back on), adding or changing a plan in any way, or changing the transport clears it, so the server refuses to start until it is given again. Narrowing the table's reach doesn't; narrowing a plan does.

A Who-Is is broad when it is global, has no range, or asks more than 1000 instances, and needs `broad_discovery`. A directed Who-Is without a range counts as broad too, unless its address is a device already discovered: an unknown address may be a subnet's broadcast address. On BACnet/IP a directed Who-Is to 255.255.255.255, the profile's own broadcast address, a multicast or loopback address, or the server's own, is refused, whether or not a device was discovered there; only a server on loopback itself, such as a lab's, may ask a loopback address. The server can't recognise another subnet's broadcast address, so a Who-Is to one is sent when it gives a range. When the table names `devices`, a Who-Is must also ask a range inside them, and when it names `networks`, a global Who-Is is refused.

## Add it to the agent host

Claude Code reads a project's `.mcp.json`. The host launches the command and speaks MCP on its stdin and stdout:

```json
{
  "mcpServers": {
    "bacnet": {
      "command": "bacnet",
      "args": ["mcp", "serve", "--stdio", "--profile", "plant-a"]
    }
  }
}
```

A live server needs an authorized profile, and refuses transport flags beside it: they would change the transport that was authorized. It also checks the profile's workspace before it starts: one that is a symbolic link, belongs to another user or, on Windows, is open to others is refused with what to change, and on Linux and macOS your own is narrowed so only you can open it. Without a profile only `--passive` runs: it builds no client and sends nothing, and offers only the discovery table, empty then, and the decoder. Logs go to stderr (`-v` or `RUST_LOG` for more), never to stdout, which carries only the protocol.

```sh
bacnet mcp serve --stdio --profile plant-a --passive
```

## What the agent can do

| Tool | What it does |
|---|---|
| `bacnet_discover` | Sends a Who-Is (local, to one network, to one address, or global) and lists the devices that answered |
| `bacnet_describe_device` | Summarises a device: vendor, model, firmware, protocol revision, supported services and object types, and object counts |
| `bacnet_list_objects` | Lists a device's objects, filtered by type, with their names on request |
| `bacnet_read` | Reads properties, by ReadPropertyMultiple with a ReadProperty fallback; `preset: "point"` reads what matters about a point |
| `bacnet_find_object` | Finds objects across the discovered devices by name, description, object or type, and says which devices it couldn't search fully |
| `bacnet_network_map` | Shows the networks the profile reaches, the routers to each and the devices on them; asking the routers again is a broad request. On B/IP, `bbmd: true` also reads the BBMD tables in reach and checks that they agree (needs `broad_discovery`) |
| `bacnet_read_trend` | Reads a trend log's records, by count or time window, and summarises them: count, first and last time, minimum, maximum and mean, and counts of states |
| `bacnet_read_log_records` | Reads an Event Log's or Audit Log's records the same way, with event and audit notifications decoded, and counts them by event state, event type or audited operation |
| `bacnet_alarms` | Lists a device's objects in alarm or fault or waiting for acknowledgment, with states, times and priorities named, and optionally its alarm and enrollment summaries |
| `bacnet_decode` | Decodes a frame, NPDU or APDU given as hex into its layers and fields, without sending anything (also in passive mode) |
| `bacnet_watch` | Follows up to 32 points and, called again with its cursor, says which changed since the last call, for hosts without resource subscriptions |
| `bacnet_export_223` | Experimental: writes a device's analog, binary and multi-state points and integer values as a proposed ASHRAE Standard 223 point list in Turtle, with a summary. A large device comes in pages of about 30 points, each a Turtle document of its own; call again with the cursor for the next. Give each site its own `base_iri` |
| `bacnet_inventory` | Lists a device's objects as point records, as `bacnet inventory --json` does: names, units, state texts and whether each takes commands, with values, settings and details on request, read in batches as the CLI reads them (one request for up to 16 objects), in pages with a cursor. A property a device can't give is a problem on its record, not a failed call |

Two prompts start common jobs: `survey_site` surveys a range of devices, their networks and their alarms, and `investigate_point` explains one point's value, status, priority array, alarms and trend. Every value comes as display text and a typed form with enumeration and bit names. A property a device can't give is an error row with the device's error class and code.

## Writes

With `mcp_writes = "elicit"` in the `[mcp]` table the server also offers `bacnet_write` and `bacnet_revert`. They use the TUI's write checks: the same preview tiers, the same [ledger and audit log](/rusty-bacnet/tui/writes/) in the profile's workspace, so the TUI lists an agent's changes (marked `[mcp: "user"]`) and can revert them. A profile whose `[safety]` table says `writes = "never"` can't offer writes: `bacnet mcp authorize` and `bacnet mcp serve` refuse it with `mcp_writes = "elicit"`, naming both keys.

:::caution[What these controls bind]
They bind an agent that reaches the site only through this server: one with **no shell and no write access to the profile or its workspace**. An agent that can run commands as your OS user can run `bacnet write` itself, edit the profile and its authorization, answer `bacnet mcp authorize` in a terminal of its own, or reset a plan's count, since those files are plain text that no key protects. To hold an agent to these controls, give it no shell and no file tool that can write there, or run the server as an OS user the agent isn't, with the profile and workspace open to that user alone.
:::

- **A person approves each write.** The first call reads the target and previews the change; the agent host then shows a confirmation form (the value now and after, who holds the slot), and only a confirmed retry sends it. A confirmation is good once, for that agent, for two minutes, and is refused if the value changed in between.
- **The host's form approves low-priority writes only.** The server can't check that a person answered the host's form, so it accepts it, at priority 9 to 16 or with none, only for the Present_Value of an input, output or value object, a name other than the Device's, a description or location, state texts other than an output's, or units. Priorities 1 to 8, any other write at any priority (T3 over MCP: Out_Of_Service, Relinquish_Default, COV increments, alarm limits, schedules, an Accumulator's or an Access Door's Present_Value at 16 and the like), batches and relinquishing another commander's slot are refused (`needs-verified-approver`, with the reason), and priority 6 always. The form needs a host that takes form elicitations: on the 2026-07-28 revision of MCP it comes back with the call's result, and on older revisions the server asks the host for it directly and waits up to two minutes for the answer. Hosts that take neither are refused (`elicitation-unsupported`) and write only through a plan grant. One call carries at most 20 writes.
- **Some writes are for a person only.** A Command object's Present_Value, which runs one of its action lists, a Program's Program_Change, a Network Port's Command and the size of a File a BACnet/SC port keeps its certificates in are refused (`person-only`) whatever approves them; a person sends them from the bacnet [TUI](/rusty-bacnet/tui/writes/). The server reads the device's Network Ports once to learn which Files they name, and when it can't, refuses every File's size there, saying why. Those File writes have no path over MCP, a person's approval in an attached TUI included.
- **Arming.** As in the TUI, writes need an armed session. With `mcp_arm = "elicit"` the first confirmation also arms one for 15 minutes; otherwise only a plan grant arms MCP writes.
- **Plan grants.** An `[mcp.plan]` table names devices, properties, a priority range, a number of writes and how many hours (8 at most) after `bacnet mcp authorize` they may run without a prompt. Authorizing says so in capitals; a write outside the plan is refused. A plan names properties, not object types, so it never covers a write whose tier comes from the object type: its `present-value` covers only input, output and value objects, and never a Schedule's, Timer's, Channel's, Staging object's, Accumulator's or Access Door's at any priority, nor a setting raised only because its object is access control, life safety, a lift or a Network Port (Out_Of_Service on a door, say). Nor does a plan cover a property whose value is itself a priority, an address or a place to write or report to, or what an object writes to its references at its own priority, which its device and priority ranges can't bound: Priority_For_Writing, a Priority_Array, a lighting command or its default priority, a Command's action lists, object, loop and target references, recipient lists, address bindings, the device address proxy table, the authorization server, a Schedule's weekly and exception schedules, default and effective period, a Calendar's dates, a Timer's state and running flag, and a Staging object's stages. A person sends those. An alarm limit, enable or delay is covered where the plan names it. The count of writes is kept in the profile's workspace, so restarting the server doesn't reset it (editing that file can); authorizing again starts a fresh count. A planned write is counted before it is sent, and stays counted if it is then refused. A plan, like `mcp_arm = "elicit"`, needs `mcp_writes = "elicit"`:

  ```toml
  # A plan grant: writes approved in advance
  [mcp]
  mcp_writes = "elicit"
  mcp_arm = "elicit"            # the first confirmation arms a session

  [mcp.plan]
  devices = ["1201"]            # required
  properties = ["present-value"] # the default
  priority_min = 8              # default 8; priority_max defaults to 16
  max_writes = 50               # required, 1 to 10,000
  hours = 4                     # required, 1 to 8
  reason = "night setback test" # optional
  ```
- **Targets are numbers or addresses.** The device (its instance, `dnet:instance` on one network, or the address of a discovered device such as `10.0.0.2:47808` or `2:0x05`) and `type:instance` objects come from the agent, never from a name a device reported. An instance two addresses claim is refused until the agent names one by its address.
- **Not offered:** DeviceCommunicationControl, ReinitializeDevice, or anything that creates or deletes objects.

`bacnet_revert` puts back what this agent changed: a slot is relinquished (or given back the value another commander had), another property gets its old value. A revert is a write: it takes the tier of the write that puts the old value back and is approved as that write would be, so a plan grant covers it only where it would cover the write, the client confirms only T1 reverts, and the rest are left in the ledger for you to revert from the TUI. A target that no longer holds the value written is left too. The agent's changes are its own ledger entries, apart from yours: when you have written a target since the agent did, its revert leaves that change with nothing sent and names you, since putting its old value back would undo yours. A write the agent makes there after yours is a new change of its own, over your value, so reverting it gives your value back. An older change waits the same way for a newer one to the same target, so changes come undone newest first, one at a time. A slot one of your changes holds is another commander's to the agent.

The agent is known by the OS user that runs its server, so every agent one OS user runs counts as one writer: several servers started from agent hosts, and every agent attached to the TUI. One of them can revert another's change as its own, with no "changed by someone else" check; run agents that must not undo each other's changes as different OS users. From the TUI, reverting an agent's change to a slot at priority 9 to 16 is T1 (in an armed session, confirmed for each device), though relinquishing that slot with a write of your own is T2: the revert goes only while the slot still holds exactly what the agent wrote and nothing written later is over it, so it takes back that one change.

When a plan ends before a revert's turn comes, the result lists each change under `skipped` (`plan-spent`) and leaves it; a write in the same place is refused with an error instead. A ledger file this release couldn't have written refuses every write and revert (`ledger-refused`), naming the file and why, and is left as it is; fix or delete the entry the reason names, or move the file aside. One front end connects on a profile at a time: while a TUI session is connected on it, the server doesn't start, naming the TUI, and while the server runs a TUI doesn't connect on that profile. A passive TUI session may, on a B/IP profile whose port both share (`share_port = true`), and it sees only the traffic that reaches its own socket. Attach the agent to the open TUI instead (`bacnet mcp connect`), and it can write there: each write waits in the TUI's preview dialog, under an agent banner, until you confirm it (any tier, with the TUI's write session armed) or decline it. Disarming the TUI refuses every request still waiting (`not-armed`), and `bacnet://session` tells the agent whether the TUI is armed (`tui.armed`).

The TUI's agent pane, screen `8`, lists every call the attached agents made, newest first: the time, the agent and the name its client gives, the tool, the target, the outcome (`ok`, a refusal and its reason, `declined`, `stale` or an error) and its cost in requests. It also lists the write requests waiting for you, with their ages. Agent hosts often give up on a tool call after about 60 seconds, while a request can wait up to 120 seconds in the TUI: raise your host's tool timeout if it has one, and answer requests promptly. A write you confirm after the host gave up is still sent; the agent can find it in `bacnet://ledger`.

## Resources and subscriptions

The server also offers resources: `bacnet://devices` (paged: a long list names its next page, `bacnet://devices/after/{instance}/{network}/{mac}`), `bacnet://device/{instance}`, a point as `bacnet://device/{instance}/object/{type}:{n}` (one property with `/property/{prop}`), alarms as `bacnet://alarms` and `bacnet://device/{instance}/alarms`, `bacnet://session` and `bacnet://ledger`. A host can subscribe to them, with `subscriptions/listen` on the 2026-07-28 revision of MCP or `resources/subscribe` on older ones such as 2025-06-18: the server watches each point with one COV subscription however many listeners share it, or polls it every 10 seconds when the device refuses COV, and tells the host when it changes. Reading a watched point sends nothing. Bursts of changes are folded into one update a second.

An agent can watch up to 32 points at once, and the server 256 in all. The subscription acknowledgment lists only the resources the server took on: a device not yet discovered, one the profile doesn't reach, or a point past the limit is left out (an older host's `resources/subscribe` gets an error for it instead). Subscriptions are always finite (five minutes, renewed) and are cancelled when the last listener leaves or the server stops; one the device can't be told about ends on its own. Hosts without subscriptions use `bacnet_watch` instead. `bacnet://ledger` lists this agent's changes still in effect. In passive mode only the session resource and the ledger are offered.

## Safety

- **Device text is data.** Names, descriptions, vendor strings and character strings in a decoded frame come back in an `untrusted` envelope that says where each came from, with control characters, bidirectional overrides and other invisible format characters removed, links defanged and the length capped; a character string value arrives with them already shown by their codes (`\u{202e}`), as the value grammar writes them. A device can still say anything in them, so a model can still be misled by what it reads; the server's answer is that nothing changes without a person's approval, for an agent [held to its write controls](#writes).
- **Limits hold on the server.** One request at a time per device, 20 a second in all, 20 a second per network (2 on a network marked slow, 5 on one marked fast), and 5 a second for the agent, with bursts of 20. Each result reports what it cost, including the time spent waiting, so an agent can slow down.
- **Results are paged.** Large lists, trend logs and alarm lists end with a signed cursor that only resumes the same call. A long object list read element by element goes on where the last call stopped. Each trend log request is charged, and a summary reads at most 20,000 records a call.
- **Reads are logged as summaries** on stderr, always: a line per call, and the counts per device when the server stops.
- **Site data reaches the agent's host.** Don't share an agent session that reads a sensitive site with tools that can send data elsewhere.

The design, with the approval channels of later releases, is in [`docs/design/mcp.md`](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/design/mcp.md).
