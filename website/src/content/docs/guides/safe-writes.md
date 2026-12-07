---
title: "Write and relinquish deliberately"
description: "Keep control-changing operations separate from read-only onboarding."
---

A BACnet write can change real equipment behavior. Use this page only for an authorized, identified, commandable point with a reviewed site procedure. Prefer an isolated lab device while learning; the [local lab](/rusty-bacnet/start/local-lab/) serves one on loopback as `av:1`.

## Before the write

Confirm the device identity, object name, units, datatype, valid range, and whether the object is commandable. Check the priority array and the site's ownership of the selected priority slot. Do not overwrite someone else's command to make a tutorial succeed.

Do not copy a write to `PRESENT_VALUE` on an arbitrary analog input. This guide uses an **existing commandable analog value** as a lab example; not every analog value is configured for commandable behavior.

## Inspect the target

```sh
bacnet readm 192.168.1.100 av:1 object-name,units,pv
bacnet read 192.168.1.100 av:1 priority-array
bacnet read 192.168.1.100 av:1 relinquish-default
```

A missing or rejected property is information about the target. Resolve it before proceeding rather than treating all points as the same type.

## Write only at an approved priority

For a lab point whose approved test value is `72.5` and whose approved free slot is priority `8`, the commands below show the shape of the write. As shown, without `--allow-write`, the CLI refuses the write and sends nothing; [the write guard](#the-write-guard) gives the commands that send:

```sh
bacnet write 192.168.1.100 av:1 pv 72.5 --priority 8
bacnet read 192.168.1.100 av:1 pv
```

The value, units, target, and priority are examples, not universal operating defaults. A higher-priority command may still determine the effective present value. A successful write response is not proof that equipment physically moved to the intended state.

## Relinquish your command

To release the same priority slot that your test used:

```sh
bacnet write 192.168.1.100 av:1 pv null --priority 8
bacnet read 192.168.1.100 av:1 pv
```

Relinquishing removes that slot's command. It does **not** promise a return to the previously observed number: another active priority or the relinquish default may now determine the effective value. If the slot was already occupied, clearing it is not a valid restoration of the prior command. Use the site's restoration procedure and retain the needed pre-change state.

From Python, take a handle with `device = await client.device("192.168.1.100")`. `await device.write("av:1", "pv", "72.5@8")` sends the write at priority 8 and returns what was sent; `await device.preview_write("av:1", "pv", "72.5@8")` reads what that write would do and sends nothing. `await device.relinquish("av:1", 8)` sends the NULL at that slot, then reads the priority array back and returns it: the sixteen slots, the one now in control (`in_control`) and the relinquish default. `await device.priority_array("av:1")` reads the same before you write. `write` and `relinquish` refuse priorities 1, 2, 5 and 6, sending nothing, unless the client was built with a `write_policy` that allows them; see the [Python client reference](/rusty-bacnet/reference/python/client/).

## The write guard

The CLI refuses a one-shot command that changes a device unless the command line has `--allow-write`. Communication control and reinitialize also need `--yes` when stdin is not a terminal; at a terminal they ask you to type the device instance instead, or the target exactly as you gave it when that was an address. A refused command exits with status 4 and sends nothing, and with `--json` its reason is one line of JSON on stderr. The terminal UI ignores these flags and arms writes with its own time-boxed write session.

`write` and `writem` also run on a profile, named with `--profile` after the subcommand. The profile's transport sends them, and its workspace keeps each change in the write ledger and the audit log, so `bacnet tui` on that profile lists it (`u`) and reverts it (`R`), putting back what was there. The profile must allow write sessions and carry the authorization you attested for it in the TUI. Each write is planned as the TUI plans it: the CLI reads the target first, and puts the change in a tier. A plain value at priority 9 to 16 is T1 and goes with `--allow-write`. A T2 or T3 change (priority 8 or above, or a property off the TUI's T1 list) is shown first at a terminal, where you type `y` (for T3, the device instance), and in a script `--accept-tier t2` (or `t3`) accepts it instead; `--yes` never does. A write for a person only, such as a Command object's Present_Value, goes only at a terminal, once you type the device instance; off one it is refused, whatever `--accept-tier` says. With the flags, in a script, the commands on this page are:

```sh
bacnet --allow-write --accept-tier t2 write 192.168.1.100 av:1 pv 72.5 --priority 8 --profile site-a
bacnet --allow-write --accept-tier t2 write 192.168.1.100 av:1 pv null --priority 8 --profile site-a
```

Executables from earlier releases lack some of these flags and reject them, and before this release `write` and `writem` took no profile. Reads, discovery and an ordinary `subscribe` need neither flag; `subscribe` cancels its subscription when it stops, and only `--lifetime 0`, which never expires, needs `--allow-write`. Treat the flag as a statement of intent for one command, not as a setting to put in every script.

## More consequential operations

Alarm acknowledgments, time synchronization, communication control, object creation/deletion, and file writes are not read-only diagnostics. They need distinct guidance and operator intent. In particular, the CLI's alarm acknowledgment requires the original event timestamp (`--timestamp`) and an explicit acknowledgment time (`--ack-time`); do not manufacture those from an unrelated current clock reading.

Record what was requested, the response, readback, and cleanup outcome in the approved operational record. Keep customer data out of public issues and site examples.

## Sources and release scope

These instructions target **v0.16.0**. Source review is not a claim of hardware qualification.

[Write and relinquish grammar](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/CLI.md) · [CLI arguments and acknowledgment inputs](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/crates/bacnet-cli/src/args.rs) · [Python typed values](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/python-api.md).
