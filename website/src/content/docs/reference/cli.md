---
title: "CLI reference"
description: "Every bacnet command and option with its defaults, generated from the CLI's own definitions, plus exit codes, targets and session behavior."
---

The `bacnet` executable (Cargo package `bacnet-cli`) runs one command and exits, or opens the terminal UI. The command and option lists below are generated from the definitions `bacnet --help` prints. Use `bacnet <command> --help` for the binary you actually have.

:::note[On `dev` after the release]
This page is generated from the `dev` branch and tracks the next release, so it can list commands and options merged after v0.16.0 that the released `bacnet` doesn't have. The [v0.16.0 release notes](https://github.com/jscott3201/rusty-bacnet/releases/tag/v0.16.0) and the [changes waiting for the next release](https://github.com/jscott3201/rusty-bacnet/tree/dev/changelog.d) say what changed.
:::

## Features and release executables

Some commands and options need a Cargo feature; their entries below say which. The macOS and Windows release executables carry the terminal UI (`tui`) and BACnet/SC (`sc-tls`); the Linux ones add MS/TP (`serial`) and packet capture (`pcap`). Every release executable also carries `mcp`, the [MCP server for AI agent hosts](/rusty-bacnet/guides/ai-agents/); a source build enables it with `--features mcp`. A source build turns on `tui` by default and the others with `cargo install bacnet-cli --features ...`. A command whose feature is missing still parses, then exits with an error that names the feature.

## Exit status

| Status | Meaning |
|---|---|
| 0 | The command completed |
| 1 | It failed while running, for example a timeout or an error from the device |
| 2 | The arguments did not parse, or a password from `--password-stdin`, `BACNET_PASSWORD` or the password prompt was refused; nothing is sent. Also plain `bacnet` where the terminal UI can't open |
| 3 | `sc-check` could not complete |
| 4 | The write guard refused the command (`--allow-write` or `--yes` missing; for `write` and `writem`, also no usable `--profile`, its workspace in use or the profile connected in a TUI session or `bacnet mcp serve`, a write for a person only off a terminal, or a T2 or T3 change `--accept-tier` doesn't cover off a terminal); nothing is written |
| 5 | `sc-check --connect`: the credentials passed the offline checks, but the dial, or its configuration, failed |

## Names and targets

Examples use `ai:1` for analog input 1, `av:1` for analog value 1, and `pv` for present value. Full object/property names are useful in teaching material; short aliases are convenient in an operator's terminal.

Do not use an object-name string where an object identifier is required. Do not assume a BACnet device instance is an IP address or that a discovered downstream device can be addressed by a router's IP alone.

A new one-shot process has its own lifecycle and keeps no discovered devices, so give it an address, a `bip6:` or `mstp:` target, or a routed `DNET:instance` or `DNET:0xMAC` target (`DNET:0xMAC:one-station` for a MAC that looks like a broadcast but is one station). For a routed target the CLI asks that network for the device with a Who-Is and sends the request through the router that answers. `read`, `readm`, `read-range`, `alarms`, `alarm-summary`, `enrollment-summary`, `file-read`, `file-write`, `write`, `writem`, `subscribe`, `control`, `reinit`, `time-sync`, `create-object`, `delete-object` and `ack-alarm` take routed targets; the BBMD commands `bdt`, `fdt`, `register` and `unregister` address local B/IP peers and refuse them.

## Session behavior

Plain `bacnet` opens the terminal UI when stdin and stdout are terminals; in a pipe or a script, with `--no-tui`, or with `BACNET_NO_TUI` set, it prints the usage and exits with status 2. Scripts call the one-shot commands with `--json`, which also read better with a screen reader than the terminal UI. The [terminal UI guide](/rusty-bacnet/tui/overview/) covers its screens, and its [key reference](/rusty-bacnet/tui/keys/) lists every key and command.

Commands that change a device need `--allow-write`; communication control and reinitialize also need `--yes` or a typed confirmation. `write` and `writem` also run on a profile (`--profile NAME`), whose transport sends them and whose ledger keeps them for the terminal UI to list and revert; a T2 or T3 change asks for a typed confirmation at a terminal and needs `--accept-tier t2` or `t3` off one. The [safe writes guide](/rusty-bacnet/guides/safe-writes/) covers authorization and cleanup.

The device password of `control` and `reinit` can come from four places. A value after `--password` can be read by other users of the machine and stays in shell history, so prefer the others: `--password` given last with no value reads `BACNET_PASSWORD` when it is set and otherwise asks at a prompt that doesn't echo it (in builds with the terminal UI; others refuse), and `--password-stdin` reads the first line of standard input. Without either flag no password is sent, even with `BACNET_PASSWORD` set. Each source refuses an empty password and one over 20 characters before anything is sent.

## Machine-readable output

Use `--json` explicitly in automation. Preserve protocol errors and nonzero process outcomes rather than interpreting an empty result as an empty building. If scripts depend on particular JSON fields, add a small fixture test against the supported CLI version; a formatted example is not a schema guarantee. A character string value prints escaped in table and JSON output alike (`\"`, `\\`, and `\u{..}` for a control or invisible character, as the value grammar reads it back), and table output cleans the other strings a device supplies, but JSON's `decoded` and its names keep the device's exact text. The JSON writer escapes DEL, the C1 controls, the line and paragraph separators and the other invisible characters the table output drops as `\uXXXX` in every string it prints, beside the escapes JSON requires, so a terminal never receives one raw; a JSON reader still gets the exact text, so a script that prints one of those to a terminal should clean it first.

## Sources

The [CLI guide](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/CLI.md) covers target syntax, transports and session details at length. `crates/bacnet-cli/src/args.rs` defines the commands and options below; the test in `crates/bacnet-cli/src/args/reference.rs` writes this part of the page from them, so edit the definitions, not the page.

<!-- generated:start by crates/bacnet-cli/src/args/reference.rs (node website/scripts/reference-cli.mjs); do not edit below this line -->

## Usage

```text
Usage: bacnet [OPTIONS] [COMMAND]
```

BACnet command-line tool.

## Global options

These options go before or after the command, except `--routed-path-limit`, `--no-tui` and `--version`, which go before it. Each command also takes `-h` or `--help`.

- `--allow-write`: Let commands that change a device run: writes, object and file changes, alarm acknowledgment, time sync and unregister, and (with --yes or a typed confirmation) communication control and reinitialize. A write or writem also needs --profile, and above T1 a typed confirmation or --accept-tier. The TUI ignores it: its writes need an armed write session.
- `--accept-tier <TIER>`: Send a write or writem of this tier or lower without a typed confirmation: t2 accepts T1 and T2 changes, t3 every tier but a write for a person only (a Command object's Present\_Value), which goes only at a terminal. Off a terminal a T2 or T3 change needs it; --allow-write alone covers T1. One of `t2`, `t3`.
- `--yes`: Confirm communication control and reinitialize without typing the target; they need it when stdin is not a terminal. It never stands in for --accept-tier.
- `-i, --interface <INTERFACE>`: Network interface IP address to bind (omit to bind all of them; the TUI asks which).
- `-p, --port <PORT>`: BACnet UDP port. Default: `47808`.
- `--share-port`: Share --port with other programs on this host that bind it the same way. Without it the CLI claims the port and fails at once when another program holds it. With it, each unicast to the port reaches only one of the programs on it, so replies can go astray. BACnet/IP and BACnet/IPv6 (--ipv6) only.
- `-b, --broadcast <BROADCAST>`: Broadcast address for WhoIs. Default: `255.255.255.255`.
- `-t, --timeout <TIMEOUT>`: APDU timeout in milliseconds (1 to 4294967295). Default: `6000`.
- `--min-interval-ms <MIN_INTERVAL_MS>`: Least time in milliseconds from the latest request to a device finishing to the next being sent, or from its send while it is still outstanding (0: none, at most 3600000), so paging a log or polling leaves a slow device room for others. Default: `0`.
- `--routed-path-limit <ROUTER/NETWORK=MAX_NPDU>`: Size requests to NETWORK through the router at ROUTER (its address on this network, as whois-router prints it) to at most MAX\_NPDU octets of NPDU, for this run. Repeat it for more paths. Without it a path uses 228 octets, the least every router must carry; set it below that for an older router that carries less, whose requests otherwise time out, or above it for a wider path. Goes before the command.
- `--foreign-bbmd <ADDR>`: Run as a foreign device registered with this BBMD (IP, host name, or either with :port), so broadcasts such as discover reach its network. A host name is looked up at start: until it first resolves, again 30 s after each failure, and from then on alongside the registrations, at most every 30 s. A one-shot command waits for the registration first, and fails when the name doesn't resolve; it is renewed while the CLI runs. With --ipv6: an IPv6 address (ip, or ip in brackets with :port) or a host name, and --device-instance; a host name with --ipv6 and no --ipv6-interface must resolve at start.
- `--ttl <TTL>`: Time-to-live in seconds of a foreign-device registration: with --foreign-bbmd, register and discover --bbmd. Default: `300`.
- `--renewal <SECS>`: Seconds between --foreign-bbmd registrations, less than --ttl (default: half the TTL). Behind NAT, renew often so the mapping the BBMD's replies use stays open.
- `--nat-global-address <IP:PORT>`: Our address and port as the --foreign-bbmd BBMD sees them, when a NAT router translates the registration (IPv4 ip:port). The TUI's Network screen uses it to find our FDT entry; it changes nothing sent.
- `--bip-multicast <GROUP>`: Join this IPv4 multicast group (class D) as a B/IP-M node (Annex J.8): broadcasts such as discover go to the group, and only the group's broadcasts are taken. Needs --interface. BACnet/IP only.
- `--bip-multicast-ttl <TTL>`: Multicast TTL for --bip-multicast, 1 to 255 (default 1, the local network only); raise it for a group that spans IP routers. Default: `1`.
- `--bip-multicast-port <PORT>`: UDP port of the --bip-multicast group (default: --port). Several stacks on one host at one address each need their own --port, and share this one.
- `--ipv6`: Use BACnet/IPv6 transport.
- `--ipv6-interface <IPV6_INTERFACE>`: IPv6 interface address to bind.
- `--device-instance <DEVICE_INSTANCE>`: Device instance whose VMAC the CLI uses on --ipv6. Without it the CLI picks a random VMAC, which needs a multicast-capable link at start (Linux loopback has none).
- `--sc`: Use BACnet/SC transport. Needs the `sc-tls` feature.
- `--sc-url <SC_URL>`: SC hub WebSocket URL. Needs the `sc-tls` feature.
- `--sc-failover-url <URL>`: SC failover hub WebSocket URL, used when the primary hub can't be reached or its reconnects run out. Turns on --sc-reconnect. Needs the `sc-tls` feature.
- `--sc-reconnect`: Redial a lost SC hub connection with backoff (10 s doubling to 10 min, 10 attempts). A TUI profile does this unless it sets reconnect = false. Needs the `sc-tls` feature.
- `--sc-connect-timeout <MS>`: SC connect timeout in milliseconds, for each hub dial and handshake (1 to 600000; default 10000). Needs the `sc-tls` feature.
- `--sc-key-exchange <POLICY>`: SC TLS key-exchange policy: prefer-hybrid offers the hybrid post-quantum groups first and still accepts classical ones; classical-only is for a hub or middlebox known to mishandle the larger hybrid offer, never an answer to one failed handshake; hybrid-required refuses a hub without a hybrid group and is outside the standard's required profile (default prefer-hybrid). Refused off BACnet/SC: it needs --sc or a profile named with tui --profile, and mcp, offline sc-check, capture and mstp-ports refuse it; sc-check --connect takes it. Needs the `sc-tls` feature.
- `--sc-authentication <POLICY>`: SC TLS authentication policy: any-supported (the default) verifies every signature algorithm the TLS library supports; ml-dsa-required verifies ML-DSA-65 and ML-DSA-87 alone, so it needs an ML-DSA CA file, certificate and key and --sc-key-exchange hybrid-required, and it refuses a hub that has only the standard's required profile: for a site whose every SC device verifies ML-DSA. Refused off BACnet/SC as --sc-key-exchange is, except that sc-check takes it offline too, to check a set of files against the policy.
- `--sc-peer-chain-limit <COUNT>`: SC peer chain limit: the most certificates the hub may present in the TLS handshake, its own included, 1 to 16 (default 4). A longer chain is refused before any of it is checked. Refused off BACnet/SC, and taken by sc-check --connect, as --sc-key-exchange is. Needs the `sc-tls` feature.
- `--sc-hub-name-check <CHECK>`: SC hub name check: required (the default) refuses a hub whose certificate does not name the --sc-url host; off accepts it once the chain, dates and key usage have passed, and warns for each connection. With no --sc-hub-key-pin, any holder of a certificate from a trusted CA who can take the hub's address can then pose as the hub. Hub dials only. Refused off BACnet/SC, and taken by sc-check --connect, as --sc-key-exchange is. Needs the `sc-tls` feature.
- `--sc-hub-key-pin <PIN>`: SC hub key pin, repeatable up to 8: spki-sha256: and 64 hex digits (sc-check prints a certificate file's as spki\_sha256). The hub's key must match one, in addition to every other check. Hub dials only. Refused off BACnet/SC, and taken by sc-check --connect, as --sc-key-exchange is. Needs the `sc-tls` feature.
- `--sc-ca <FILE>`: SC trusted site CA PEM file (required for SC; no system-root fallback; read up to 1 MiB). Needs the `sc-tls` feature.
- `--sc-cert <SC_CERT>`: SC TLS certificate PEM file (read up to 1 MiB). Needs the `sc-tls` feature.
- `--sc-key <SC_KEY>`: SC TLS private key PEM file: one unencrypted key (read up to 1 MiB). Needs the `sc-tls` feature.
- `--sc-vmac <SC_VMAC>`: BACnet/SC local VMAC as 12 hex digits or colon-separated bytes. Needs the `sc-tls` feature.
- `--sc-device-uuid <SC_DEVICE_UUID>`: BACnet/SC device UUID as 32 hex digits or RFC 4122 hyphenated text. Needs the `sc-tls` feature.
- `--mstp <PORT>`: Join an MS/TP trunk as a master station on this serial port (see `bacnet mstp-ports`); needs --mstp-mac and the `serial` feature. B/IP, B/IPv6 and SC flags are refused with it.
- `--mstp-baud <BAUD>`: MS/TP baud rate: 9600, 19200, 38400, 57600, 76800 or 115200. Default: `38400`. Needs the `serial` feature.
- `--mstp-mac <MAC>`: This station's MS/TP MAC, 0 to 127; no other device on the trunk may have it. Required with --mstp. Needs the `serial` feature.
- `--mstp-max-master <MAC>`: Highest master MAC on the trunk (Max\_Master), 0 to 127. Default: `127`. Needs the `serial` feature.
- `--mstp-max-info-frames <N>`: Frames this station sends per token (Max\_Info\_Frames), 1 to 255. Default: `1`. Needs the `serial` feature.
- `--mstp-rt-priority <N>`: Run this station's MS/TP token handling under SCHED\_FIFO at this priority, 1 to 99 (Linux only). Needs CAP\_SYS\_NICE or an RLIMIT\_RTPRIO of at least N; joining fails if it can't be applied. Needs the `serial` feature.
- `--mstp-cpus <CPUS>`: Pin this station's MS/TP token handling to these CPUs, such as 2 or 2,3 (Linux only); joining fails if the process may not use them. Needs the `serial` feature.
- `--format <FORMAT>`: Output format: table or json, and csv for inventory alone; without it, a table at a terminal and JSON otherwise. A format the command doesn't print is refused. One of `table`, `json`, `csv`.
- `--json`: JSON output shorthand; it outranks --format.
- `-v, --verbose`: Verbosity (-v, -vv, -vvv). Repeat it for more.
- `--no-tui`: With no command, print the usage instead of opening the terminal UI (as does BACNET\_NO\_TUI set to anything but "" or "0").
- `-h, --help`: Print help (see a summary with '-h').
- `-V, --version`: Print version.

## Commands

| Command | Aliases | Summary |
|---|---|---|
| [`sc-check`](#bacnet-sc-check) | — | Inspect local SC credential files offline; with --connect, then dial the hub once. Needs the `sc-tls` feature. |
| [`tui`](#bacnet-tui) | — | Open the full-screen terminal UI (read-only until W arms writes). Needs the `tui` feature. |
| [`mcp`](#bacnet-mcp) | — | Serve an MCP server to an AI agent host (needs the `mcp` feature). |
| [`mcp serve`](#bacnet-mcp-serve) | — | Serve MCP on stdin and stdout until the agent host closes them. Stdout carries only JSON-RPC; logs go to stderr. Needs the `mcp` feature. |
| [`mcp connect`](#bacnet-mcp-connect) | — | Bridge stdin and stdout to the MCP socket (a named pipe on Windows) of a TUI that has the profile open, so an agent shares its client. Its writes, if the profile offers them, wait for confirmation there. Needs the `mcp` feature. |
| [`mcp authorize`](#bacnet-mcp-authorize) | — | Record, after showing what an agent may reach, that you authorize the MCP server on a profile. Needs a terminal. Needs the `mcp` feature. |
| [`discover`](#bacnet-discover) | `whois` | Discover BACnet devices (WhoIs): a broadcast on this network alone, which no router passes on, unless --dnet, --global or --target says where else. |
| [`find`](#bacnet-find) | `whohas` | Find objects by name (WhoHas): a broadcast on this network alone, which no router passes on, unless --dnet, --global or --target says where else. |
| [`read`](#bacnet-read) | `rp` | Read a property. |
| [`export`](#bacnet-export) | — | Export a device's objects in another model's terms (experimental). |
| [`export 223-experimental`](#bacnet-export-223-experimental) | — | EXPERIMENTAL: the device's analog, binary and multi-state objects and integer values as a proposed ASHRAE Standard 223 point list, in Turtle. |
| [`inventory`](#bacnet-inventory) | — | List a device's objects as point records: each one's name, units, state texts and whether it takes commands. |
| [`readm`](#bacnet-readm) | `rpm` | Read multiple properties. |
| [`write`](#bacnet-write) | `wp` | Write a property, through the profile's ledger and audit log. |
| [`writem`](#bacnet-writem) | `wpm` | Write multiple properties (WritePropertyMultiple), as write does. |
| [`subscribe`](#bacnet-subscribe) | `cov` | Subscribe to COV notifications. |
| [`control`](#bacnet-control) | `dcc` | Device communication control. |
| [`reinit`](#bacnet-reinit) | — | Reinitialize device. |
| [`sc-cert`](#bacnet-sc-cert) | — | Stage, validate and activate a BACnet/SC port's certificates, one step a command, through the profile's audit log. |
| [`sc-cert stage`](#bacnet-sc-cert-stage) | — | Put a certificate in one of a BACnet/SC port's certificate Files: the File is emptied, then written whole. The device keeps it pending until an activation. |
| [`sc-cert validate`](#bacnet-sc-cert-validate) | — | Ask the device to check the port's pending changes, and print its verdict. |
| [`sc-cert activate`](#bacnet-sc-cert-activate) | — | Reinitialize the device with ACTIVATE\_CHANGES: every port's pending changes take effect, and its BACnet/SC connections start again under them. It can't be undone from here. |
| [`alarms`](#bacnet-alarms) | — | List the objects with an active event or an unacknowledged transition (GetEventInformation), following the device's pages. |
| [`alarm-summary`](#bacnet-alarm-summary) | — | List the objects in alarm (GetAlarmSummary). |
| [`enrollment-summary`](#bacnet-enrollment-summary) | — | List the event-initiating objects that match the filters (GetEnrollmentSummary). |
| [`file-read`](#bacnet-file-read) | — | Read a file from a device. |
| [`file-write`](#bacnet-file-write) | — | Write a file to a device. |
| [`mstp-ports`](#bacnet-mstp-ports) | — | List the serial ports to pass to --mstp (a JSON array of names, possibly empty). Opens no port. Needs the `serial` feature. |
| [`bdt`](#bacnet-bdt) | — | Read BBMD broadcast distribution table. |
| [`fdt`](#bacnet-fdt) | — | Read BBMD foreign device table. |
| [`register`](#bacnet-register) | — | Register as foreign device with BBMD, once, for --ttl seconds. |
| [`unregister`](#bacnet-unregister) | — | Unregister from BBMD. |
| [`whois-router`](#bacnet-whois-router) | — | List the routers on the local network and the networks they reach (Who-Is-Router-To-Network). |
| [`routing-table`](#bacnet-routing-table) | — | Read the routing table of the router at TARGET, on the local network, without changing it (an Initialize-Routing-Table query). |
| [`ack-alarm`](#bacnet-ack-alarm) | `ack` | Acknowledge an alarm. |
| [`read-range`](#bacnet-read-range) | `rr` | Read a range of items from a list or log buffer. |
| [`create-object`](#bacnet-create-object) | — | Create an object on a remote device. |
| [`delete-object`](#bacnet-delete-object) | — | Delete an object on a remote device. |
| [`time-sync`](#bacnet-time-sync) | `ts` | Synchronize time with a device. |
| [`capture`](#bacnet-capture) | — | Capture and decode BACnet packets. Needs the `pcap` feature. |

### bacnet sc-check

Inspect local SC credential files offline; with --connect, then dial the hub once.

Requires --sc-cert; --sc-ca and --sc-key are optional. This advisory inventory does not establish TLS acceptance or change connection policy. --connect also needs --sc-ca, --sc-key, --sc-url, --sc-vmac and --sc-device-uuid.

Needs the `sc-tls` feature.

```text
Usage: bacnet sc-check [OPTIONS]
```

Options:

- `--at-unix <SECONDS>`: Inspect at this signed Unix second instead of sampling the clock.
- `--connect`: After an inventory without errors, dial the hub at --sc-url once, report what TLS negotiated or which phase of the dial failed (exit 5), and disconnect. Takes --sc-connect-timeout, --sc-key-exchange, --sc-authentication, --sc-peer-chain-limit, --sc-hub-name-check and --sc-hub-key-pin.

### bacnet tui

Open the full-screen terminal UI (read-only until W arms writes).

Plain `bacnet` on a terminal opens it too, with these defaults. Opens the profile manager by default (B/IP, BACnet/SC and MS/TP profiles). Explicit transport flags without --profile make a nonpersistent B/IP, B/IPv6, SC or MS/TP connection. Writes need a profile, whose workspace holds the ledger and audit log. Needs an interactive terminal: stdin and stdout must be a TTY and TERM must not be "dumb".

Needs the `tui` feature.

```text
Usage: bacnet tui [OPTIONS]
```

Options:

- `--profile <NAME>`: Named B/IP, BACnet/SC or MS/TP profile to preview before connecting.
- `--passive`: Listen for B/IP announcements without sending. :find searches overheard I-Haves locally. No reads, registrations or writes.
- `--mstp-monitor <PORT>`: Listen to an MS/TP trunk on this serial port without transmitting: stations, token ring and errors on the MS/TP screen, where J finds a free MAC to join with. Takes --mstp-baud and --mstp-max-info-frames; not --mstp or a profile. Needs the `serial` feature.
- `--no-profile`: Use global transport flags without reading or writing profiles.
- `--fps <FPS>`: Frames per second for redraws (1-60). Default: `20`.
- `--log-file <FILE>`: Also write log lines to this file (the in-app log pane is `L`).
- `--max-rate <N>`: Most confirmed requests a second the device browser and the watch list send together, across all devices (0 for no cap). Each device has at most one outstanding at a time either way. Default: `20`.
- `--cov-lifetime <SECS>`: Lifetime of the watch list's COV subscriptions, in seconds. They are renewed before it runs out and cancelled on exit. Default: `300`.
- `--poll-interval <SECS>`: Time from the start of one poll to the start of the next, for the watched points a device won't report by COV, in seconds. Default: `10`.
- `--capture-ring <N>`: Frames the Capture screen keeps; past that the oldest go. Default: `50000`.
- `--capture-device <DEVICE>`: Also capture B/IP traffic on the -p port from this network device with libpcap, for the Capture screen (needs the pcap feature and capture rights).

### bacnet mcp

Serve an MCP server to an AI agent host (needs the `mcp` feature).

`bacnet mcp serve --stdio --profile NAME` is what an agent host's configuration launches; `bacnet mcp authorize --profile NAME`, run once in a terminal, records the person's consent first.

```text
Usage: bacnet mcp [OPTIONS] <COMMAND>
```

### bacnet mcp serve

Serve MCP on stdin and stdout until the agent host closes them. Stdout carries only JSON-RPC; logs go to stderr.

Needs the `mcp` feature.

```text
Usage: bacnet mcp serve [OPTIONS] --stdio
```

Options:

- `--stdio`: Serve on stdin and stdout, the transport an agent host launches. Required.
- `--profile <NAME>`: Named profile to connect with; its mcp table limits what the agent may reach. Needed unless --passive; no transport flags with it.
- `--passive`: Build no client and send nothing: only the tools that need no network are offered.

### bacnet mcp connect

Bridge stdin and stdout to the MCP socket (a named pipe on Windows) of a TUI that has the profile open, so an agent shares its client. Its writes, if the profile offers them, wait for confirmation there.

Needs the `mcp` feature.

```text
Usage: bacnet mcp connect [OPTIONS]
```

Options:

- `--profile <NAME>`: The profile the TUI has open; needed when more than one TUI is listening.

### bacnet mcp authorize

Record, after showing what an agent may reach, that you authorize the MCP server on a profile. Needs a terminal.

Needs the `mcp` feature.

```text
Usage: bacnet mcp authorize [OPTIONS] --profile <NAME>
```

Options:

- `--profile <NAME>`: The profile to authorize. Required.

### bacnet discover

Discover BACnet devices (WhoIs): a broadcast on this network alone, which no router passes on, unless --dnet, --global or --target says where else.

Aliases: `whois`.

```text
Usage: bacnet discover [OPTIONS] [RANGE]
```

Arguments:

- `[RANGE]`: Device instance range (e.g., "1000-2000").

Options:

- `--wait <WAIT>`: Seconds to wait for responses. Default: `3`.
- `--target <TARGET>`: Send directed WhoIs to a specific address instead of broadcasting.
- `--bbmd <BBMD>`: Register as foreign device with a BBMD before discovering, once (for --ttl seconds). --foreign-bbmd also renews and sends the Who-Is through the BBMD.
- `--dnet <DNET>`: Broadcast on one remote network (1 to 65534) instead, through its router.
- `--global`: Broadcast on every network instead: a global broadcast, which every router passes on. On a large routed site every device answers it.

### bacnet find

Find objects by name (WhoHas): a broadcast on this network alone, which no router passes on, unless --dnet, --global or --target says where else.

Aliases: `whohas`.

```text
Usage: bacnet find [OPTIONS] [NAME]
```

Arguments:

- `[NAME]`: Object name to find (quote a name with spaces). `--name NAME` says the same; give one or the other.

Options:

- `--name <NAME>`: Object name to find, as a flag: the same as the positional NAME.
- `--wait <WAIT>`: Seconds to wait for responses. Default: `3`.
- `--target <TARGET>`: Send a directed WhoHas to one station on this network instead of broadcasting.
- `--dnet <DNET>`: Broadcast on one remote network (1 to 65534) instead, through its router.
- `--global`: Broadcast on every network instead: a global broadcast, which every router passes on, and every device that hears it searches its objects.

### bacnet read

Read a property.

Aliases: `rp`.

```text
Usage: bacnet read [OPTIONS] <TARGET> <OBJECT> <PROPERTY>
```

Arguments:

- `<TARGET>`: Target device (IP address or instance number). Required.
- `<OBJECT>`: Object specifier, type:instance or type,instance (e.g., analog-input:1, ai:1, analog-input,1). Required.
- `<PROPERTY>`: Property (e.g., present-value, pv). Required.

### bacnet export

Export a device's objects in another model's terms (experimental).

```text
Usage: bacnet export [OPTIONS] <COMMAND>
```

### bacnet export 223-experimental

EXPERIMENTAL: the device's analog, binary and multi-state objects and integer values as a proposed ASHRAE Standard 223 point list, in Turtle.

One 223 property per object, each with a BACnet external reference (device, object, name, property), QUDT units where they map, and the states of multi-state objects. A point list only: no equipment, connections or sensors. The 223 draft and this output can change between releases. Reads the device summary, its object list, then the exported objects a few a request; a target given by address costs one more, a read of its Device object to learn the instance. Stdout carries only the Turtle; a summary goes to stderr. --format and --json are refused.

```text
Usage: bacnet export 223-experimental [OPTIONS] <TARGET>
```

Arguments:

- `<TARGET>`: Target device (address, instance, or routed dnet:instance). Required.

Options:

- `--base-iri <IRI>`: Base IRI of the generated nodes: an ASCII absolute IRI ending in / or #. A device's nodes go under the base followed by device-INSTANCE/. Default: `http://example.org/bacnet/`.
- `--types <TYPES>`: Object types to export, comma-separated (default: ai, ao, av, bi, bo, bv, msi, mso, msv and integer-value).
- `--write-priority <N>`: Command priority (1-16) to name in each commandable point's reference.
- `-o, --output <FILE>`: Write the Turtle to this new file instead of stdout; an existing file is refused.

### bacnet inventory

List a device's objects as point records: each one's name, units, state texts and whether it takes commands.

Reads the device summary, its object list, then the objects in batches by ReadPropertyMultiple, a few objects a request. --format csv prints one row an object, --format json (or --json) the whole inventory with typed values; stdout carries only that, and a summary goes to stderr. If the device stops answering partway, what was read is still printed and the exit status is 1.

```text
Usage: bacnet inventory [OPTIONS] <TARGET>
```

Arguments:

- `<TARGET>`: Target device (address, instance, or routed dnet:instance). Required.

Options:

- `--types <TYPES>`: Object types to read, comma-separated (ai,ao,msv, ...); default: every object, of any type.
- `--values`: Also read each object's Present\_Value, Status\_Flags, Event\_State and Reliability, and the priority in control of a commandable one: four more properties an object (five on an output), so a request holds 3 to 5 objects.
- `--settings`: Also read each object's COV\_Increment, Min\_Pres\_Value, Max\_Pres\_Value, Relinquish\_Default and Polarity, where it has them.
- `--details`: Also read each object's Device\_Type and Profile\_Name, where it has them: two more properties an object.
- `--csv-exact`: Write device text exactly in the CSV; needs --format csv. Without it, a name, description, device type, profile name, state text or string value that starts with =, +, -, @, a tab or a carriage return gets an apostrophe before it, so a spreadsheet doesn't run it as a formula.

### bacnet readm

Read multiple properties.

Aliases: `rpm`.

```text
Usage: bacnet readm [OPTIONS] <TARGET> [SPECS]...
```

Arguments:

- `<TARGET>`: Target device. Required.
- `[SPECS]...`: Object and property specs: "ai:1 pv,object-name ao:1 pv".

### bacnet write

Write a property, through the profile's ledger and audit log.

Needs --allow-write and --profile. The write is read first and previewed at its tier, as in the TUI: T1 goes at once, T2 asks for y and T3 for the device instance typed at a terminal; off a terminal T2 and T3 need --accept-tier.

Aliases: `wp`.

```text
Usage: bacnet write [OPTIONS] <TARGET> <OBJECT> <PROPERTY> <VALUE>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<OBJECT>`: Object specifier. Required.
- `<PROPERTY>`: Property. Required.
- `<VALUE>`: Value to write (e.g., 72.5, true, "string", null). Required.

Options:

- `--profile <NAME>`: The profile whose transport, write policy and workspace (its ledger and audit log) the write uses; transport flags are refused with it.
- `--priority <PRIORITY>`: Priority (1-16).

### bacnet writem

Write multiple properties (WritePropertyMultiple), as write does.

A batch is at least T2, so off a terminal it needs --accept-tier t2, or t3 when one of its writes is T3.

Aliases: `wpm`.

```text
Usage: bacnet writem [OPTIONS] <TARGET> <SPECS> <SPECS>...
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<SPECS>...`: Each object, then its comma-separated writes, each with an optional @priority: "av:1 pv=72.5@8,on=Zone ao:1 pv=10". A comma ends a write only before a property and `=`, so a value may hold commas (`pv=object:ai,1`); quote one that holds `, mode=`. Required.

Options:

- `--profile <NAME>`: The profile whose transport, write policy and workspace the writes use, as write's.

### bacnet subscribe

Subscribe to COV notifications.

Aliases: `cov`.

```text
Usage: bacnet subscribe [OPTIONS] <TARGET> <OBJECT>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<OBJECT>`: Object specifier. Required.

Options:

- `--lifetime <LIFETIME>`: Subscription lifetime in seconds. The subscription is renewed while the command watches and cancelled when it stops (Ctrl+C, or SIGTERM on Unix). 0 asks for one that never expires and stays after the CLI exits, which needs --allow-write. Default: `300`.
- `--confirmed`: Use confirmed notifications.

### bacnet control

Device communication control.

Aliases: `dcc`.

```text
Usage: bacnet control [OPTIONS] <TARGET> <ACTION>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<ACTION>`: Action: enable, disable, disable-initiation. Required.

Options:

- `--duration <DURATION>`: Duration in minutes.
- `--password <PASSWORD>`: Password, at most 20 characters. Give the flag with no value (last, after the target) to read BACNET\_PASSWORD or, when it isn't set, to type the password at a prompt that doesn't echo it. A value given here can be read by other local users and stays in shell history: prefer the bare flag or --password-stdin. Without either flag no password is sent.
- `--password-stdin`: Read the password from the first line of standard input.

### bacnet reinit

Reinitialize device.

```text
Usage: bacnet reinit [OPTIONS] <TARGET> <STATE>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<STATE>`: State: coldstart, warmstart. Required.

Options:

- `--password <PASSWORD>`: Password, at most 20 characters. Give the flag with no value (last, after the target) to read BACNET\_PASSWORD or, when it isn't set, to type the password at a prompt that doesn't echo it. A value given here can be read by other local users and stays in shell history: prefer the bare flag or --password-stdin. Without either flag no password is sent.
- `--password-stdin`: Read the password from the first line of standard input.

### bacnet sc-cert

Stage, validate and activate a BACnet/SC port's certificates, one step a command, through the profile's audit log.

Needs --allow-write and --profile, and a terminal: each step goes once the device instance is typed, and --yes and --accept-tier don't cover it.

```text
Usage: bacnet sc-cert [OPTIONS] <COMMAND>
```

### bacnet sc-cert stage

Put a certificate in one of a BACnet/SC port's certificate Files: the File is emptied, then written whole. The device keeps it pending until an activation.

```text
Usage: bacnet sc-cert stage [OPTIONS] <TARGET> <PORT> <SLOT> <PEM>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<PORT>`: The port's Network Port instance. Required.
- `<SLOT>`: The File: operational, issuer-1 or issuer-2. Required.
- `<PEM>`: A PEM file holding one certificate: not a CA for operational, a CA for issuer-1 and issuer-2. Anything else is refused before a request is sent. Required.

Options:

- `--profile <NAME>`: The profile whose transport and workspace (its audit log) the step uses; transport flags are refused with it.

### bacnet sc-cert validate

Ask the device to check the port's pending changes, and print its verdict.

```text
Usage: bacnet sc-cert validate [OPTIONS] <TARGET> <PORT>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<PORT>`: The port's Network Port instance. Required.

Options:

- `--profile <NAME>`: The profile whose transport and workspace (its audit log) the step uses; transport flags are refused with it.

### bacnet sc-cert activate

Reinitialize the device with ACTIVATE\_CHANGES: every port's pending changes take effect, and its BACnet/SC connections start again under them. It can't be undone from here.

The port's Changes\_Pending is read first: with nothing pending nothing is sent. The device's password goes with --password and no value, read from BACNET\_PASSWORD or typed at a prompt that doesn't echo it; --password-stdin is refused, as the step reads the device instance from the terminal.

```text
Usage: bacnet sc-cert activate [OPTIONS] <TARGET> <PORT>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<PORT>`: The port's Network Port instance. Required.

Options:

- `--profile <NAME>`: The profile whose transport and workspace (its audit log) the step uses; transport flags are refused with it.
- `--password <PASSWORD>`: Password, at most 20 characters. Give the flag with no value (last, after the target) to read BACNET\_PASSWORD or, when it isn't set, to type the password at a prompt that doesn't echo it. A value given here can be read by other local users and stays in shell history: prefer the bare flag or --password-stdin. Without either flag no password is sent.
- `--password-stdin`: Read the password from the first line of standard input.

### bacnet alarms

List the objects with an active event or an unacknowledged transition (GetEventInformation), following the device's pages.

```text
Usage: bacnet alarms [OPTIONS] <TARGET>
```

Arguments:

- `<TARGET>`: Target device. Required.

Options:

- `--max <MAX>`: Stop after this many objects. Default: `10000`.

### bacnet alarm-summary

List the objects in alarm (GetAlarmSummary).

```text
Usage: bacnet alarm-summary [OPTIONS] <TARGET>
```

Arguments:

- `<TARGET>`: Target device. Required.

### bacnet enrollment-summary

List the event-initiating objects that match the filters (GetEnrollmentSummary).

```text
Usage: bacnet enrollment-summary [OPTIONS] <TARGET>
```

Arguments:

- `<TARGET>`: Target device. Required.

Options:

- `--acked <ACKED>`: Acknowledgment: all, acked or not-acked. Default: `all`.
- `--state <STATE>`: Event state: offnormal, fault, normal, all or active.
- `--event-type <EVENT_TYPE>`: Event algorithm, such as out-of-range or change-of-state.
- `--priority <PRIORITY>`: Notification priority, MIN-MAX (0 to 255) or one value.
- `--class <CLASS>`: Notification class number.

### bacnet file-read

Read a file from a device.

```text
Usage: bacnet file-read [OPTIONS] <TARGET> <FILE_INSTANCE>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<FILE_INSTANCE>`: File object instance. Required.

Options:

- `--access <ACCESS>`: BACnet file access mode. One of `stream`, `record`. Default: `stream`.
- `--start <START>`: Initial octet position or record index. Default: `0`.
- `--count <COUNT>`: Per-request octet or record window size. Default: `1024`.
- `--output <OUTPUT>`: Stream output file or required record output directory.

### bacnet file-write

Write a file to a device.

```text
Usage: bacnet file-write [OPTIONS] <TARGET> <FILE_INSTANCE> <INPUT>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<FILE_INSTANCE>`: File object instance. Required.
- `<INPUT>`: Input file path. Required.

Options:

- `--start <START>`: Start position. Default: `0`.
- `--profile <NAME>`: The profile whose transport sends it and whose audit log records it first. A File on a device whose Network Ports can't be read goes only with one, from a person at a terminal (#3117); transport flags are refused with it.

### bacnet mstp-ports

List the serial ports to pass to --mstp (a JSON array of names, possibly empty). Opens no port.

Needs the `serial` feature.

```text
Usage: bacnet mstp-ports [OPTIONS]
```

### bacnet bdt

Read BBMD broadcast distribution table.

```text
Usage: bacnet bdt [OPTIONS] <TARGET>
```

Arguments:

- `<TARGET>`: Target device. Required.

### bacnet fdt

Read BBMD foreign device table.

```text
Usage: bacnet fdt [OPTIONS] <TARGET>
```

Arguments:

- `<TARGET>`: Target device. Required.

### bacnet register

Register as foreign device with BBMD, once, for --ttl seconds.

```text
Usage: bacnet register [OPTIONS] <TARGET>
```

Arguments:

- `<TARGET>`: Target device. Required.

### bacnet unregister

Unregister from BBMD.

```text
Usage: bacnet unregister [OPTIONS] <TARGET>
```

Arguments:

- `<TARGET>`: Target device. Required.

### bacnet whois-router

List the routers on the local network and the networks they reach (Who-Is-Router-To-Network).

```text
Usage: bacnet whois-router [OPTIONS]
```

Options:

- `--router <ADDRESS>`: Ask only the router at this address on the local network and list its own answers. It answers with a local broadcast, so a B/IP router on another IP subnet is heard only through a BBMD (see --foreign-bbmd); without one, no routers is the expected result.
- `--dnet <DNET>`: Ask only for the router to this network number (1 to 65534).
- `--wait <WAIT>`: Seconds to wait for responses. Default: `3`.

### bacnet routing-table

Read the routing table of the router at TARGET, on the local network, without changing it (an Initialize-Routing-Table query).

```text
Usage: bacnet routing-table [OPTIONS] <TARGET>
```

Arguments:

- `<TARGET>`: The router's address on the local network, as `whois-router` prints it. Required.

Options:

- `--wait <WAIT>`: Seconds to wait for the router's first answer (0 to 3600). Default: `3`.

### bacnet ack-alarm

Acknowledge an alarm.

Aliases: `ack`.

```text
Usage: bacnet ack-alarm [OPTIONS] --state <STATE> --timestamp <TIMESTAMP> --ack-time <ACK_TIME> <TARGET> <OBJECT>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<OBJECT>`: Object specifier (e.g., ai:1 or ai,1). Required.

Options:

- `--state <STATE>`: Event state to acknowledge (0=normal, 1=fault, etc.). Required.
- `--source <SOURCE>`: Acknowledgment source string. Default: `bacnet-cli`.
- `--timestamp <TIMESTAMP>`: Exact timestamp from the original event notification. Required.
- `--ack-time <ACK_TIME>`: Caller-selected time of acknowledgment. Required.

### bacnet read-range

Read a range of items from a list or log buffer.

Aliases: `rr`.

```text
Usage: bacnet read-range [OPTIONS] <TARGET> <OBJECT> [PROPERTY]
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<OBJECT>`: Object specifier (e.g., trend-log:1 or trend-log,1). Required.
- `[PROPERTY]`: Property (default: log-buffer). Default: `log-buffer`.

Options:

- `--position <POSITION>`: Read by position, from this one-based index.
- `--sequence <SEQUENCE>`: Read by sequence number, from this record.
- `--time <TIME>`: Read the records logged after this time, in the device's local time: YYYY-MM-DDTHH:MM\[:SS\[.hh\]\], or with the weekday digit (Monday 1) before the time, "2026-11-10 2 16:35:00.00".
- `--count <COUNT>`: Items to read (default 100); negative reads backward from the reference. With --all, the page size.
- `--all`: Page through the log from the oldest record, or from --position, --sequence or --time, until the newest.
- `--strict`: Refuse an answer that breaks a ReadRange rule, instead of showing it with the rules it broke.

### bacnet create-object

Create an object on a remote device.

```text
Usage: bacnet create-object [OPTIONS] <TARGET> <OBJECT>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<OBJECT>`: Object specifier (type:instance or type,instance, e.g., av:100). Required.

### bacnet delete-object

Delete an object on a remote device.

```text
Usage: bacnet delete-object [OPTIONS] <TARGET> <OBJECT>
```

Arguments:

- `<TARGET>`: Target device. Required.
- `<OBJECT>`: Object specifier (type:instance or type,instance). Required.

Options:

- `--profile <NAME>`: The profile whose transport sends it and whose audit log records it first. A File on a device whose Network Ports can't be read goes only with one, from a person at a terminal (#3130); transport flags are refused with it.

### bacnet time-sync

Synchronize time with a device.

Aliases: `ts`.

```text
Usage: bacnet time-sync [OPTIONS] <TARGET>
```

Arguments:

- `<TARGET>`: Target device. Required.

Options:

- `--utc`: Use UTC time synchronization.

### bacnet capture

Capture and decode BACnet packets.

Needs the `pcap` feature.

```text
Usage: bacnet capture [OPTIONS]
```

Options:

- `--read <READ>`: Read from a pcap file instead of live capture.
- `--save <SAVE>`: Save captured packets to a pcap file.
- `--quiet`: Suppress decoded output (use with --save).
- `--decode`: Full protocol decode (BVLC/NPDU/APDU/service details).
- `--device <DEVICE>`: Network interface name for live capture (e.g., en0, eth0).
- `--filter <FILTER>`: Additional BPF filter expression, joined with `and` to "ip and udp port PORT", PORT being -p (47808 by default).
- `--count <COUNT>`: Stop after capturing N packets.
- `--snaplen <SNAPLEN>`: Maximum bytes to capture per packet. Default: `65535`.
<!-- generated:end -->
