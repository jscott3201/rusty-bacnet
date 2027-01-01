---
title: "Network Port and Number controls"
description: "Separate a declared object, a registered B/IP receiving port, and local Number learning."
---

[Build and integrate](/rusty-bacnet/integrate/overview/) / Network Port and Number controls

A Network Port object, a transport's bound socket and a learned network number are related but distinct. Choose the contract that fits your task.

## Three different actions

| Action | What it establishes |
|---|---|
| Declare `NetworkPortObject::new_bip` or a DeviceIdentity port | A configured object snapshot; no socket bind, NIC discovery or automatic authority |
| Register one B/IP receiving port | An explicit association between one selected built-in object and this owner's actual bound address and B/IP mode |
| Receive local Number controls | Nonrouter learning, from the answers to the owner's own question, and replies on an opted-in transport; no new registration or router, and only a standalone Rust client takes its number from the application |

## Register a B/IP receiving port

Use registration when a full server or shared B/IP endpoint should expose its actual receiving port through the selected Network Port object.

1. Create a built-in IPV4 Network Port with a concrete unicast interface, configured UDP port and local Port ID 1–255. UDP port zero is allowed before bind; it is not the Port ID.
2. Add it to the database and explicitly select its object identifier with `ServerConfig.registered_network_port`, the server builder's `.registered_network_port(oid)`, or `NodeBuilder::registered_network_port(oid)` on a node over a B/IP link.
3. Start the owner. It validates the bound B/IP capability and reconciles the selected IP, actual UDP port, derived MAC and B/IP mode: NORMAL, FOREIGN or BBMD.
4. Read the selected object or, on the documented RP/RPM paths, the Network Port wildcard instance 4194303. Successful responses name the concrete selected object.

Mask, gateway and DNS stay explicit configuration. Port `APDU_Length` (399) describes local capacity independently of Device `Max_APDU_Length_Accepted` (62), remote requester limits and routed path limits. Do not copy one limit into all four roles.

The port follows the transport's mode (#939). A foreign device adds FD_BBMD_Address and FD_Subscription_Lifetime; a BBMD adds its BDT, FDT and BBMD_Accept_FD_Registrations, read live from the transport's tables. With a ReinitializeDevice handler, the BDT, BBMD_Accept_FD_Registrations and the two foreign-device rows are writable and take effect on ACTIVATE_CHANGES or WARMSTART. FD_BBMD_Address may name the BBMD by host name, on B/IP and B/IPv6: the name is looked up when the change takes effect and again beside later registrations, and a failed lookup is counted and keeps the last address (#1852, #2308). Registration rejects a transport that is both a BBMD and a foreign device, a wildcard interface and links that are neither B/IP nor B/IPv6. It protects the selected object against replacement/removal and activation-dependent changes while admitted work and the socket remain owned. A declaration in a shared database cannot give an unregistered owner another owner's association. The [canonical registration contract](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/rust-api.md#registered-bip-network-port) covers alias resolution and cleanup details.

A full server on B/IPv6 registers the same way with an IPV6 object, `NetworkPortObject::new_bip6` (#1579), and so does a shared endpoint composed over a `Bip6Transport`, which declares the port with `DeviceIdentity::with_bip6_port` (#1940). Build the transport with `Some(instance)` of the served Device: that instance is the VMAC the port publishes, and another instance or a random VMAC fails at start (#2057). Startup publishes the bound address and UDP port, the VMAC as MAC_Address, the multicast group and BACnet_IPv6_Mode, and the port serves the IPv6 address, prefix length, gateway and DNS rows instead of the IPv4 ones. `Bip6Transport` runs NORMAL or FOREIGN, and has no BBMD mode. With a ReinitializeDevice handler its two foreign-device rows are writable, and ACTIVATE_CHANGES moves the running registration, as on B/IP. Registration also refuses IPv4-mapped and link-local addresses.

At protocol revision 24, a registered B/IP or B/IPv6 port whose rows take such writes also serves Command and Command_Validation_Result (#3014). A peer writes VALIDATE_CHANGES to Command to have the waiting values checked without activating them, then reads the verdict from Command_Validation_Result; the write succeeds either way. DISCARD_CHANGES drops every value that waits on that port, which is the way out of a combination no activation takes. Command always reads IDLE and refuses every other value, and below revision 24 neither property exists.

## Let passive Number learning do its work

Supported owners consume What-Is-Network-Number and Network-Number-Is automatically. They make no announcement at startup; a `BACnetRouter` port does, broadcasting Network-Number-Is before its I-Am-Router-To-Network. An unregistered runtime starts UNKNOWN even if its database contains an unrelated configured object, unless it is a standalone Rust client given its number (`NetworkNumberSource::Given`). A registered nonzero configured number starts CONFIGURED and retains that authority.

| Current state and input | Result |
|---|---|
| UNKNOWN + valid local query | No reply because the owner knows no number |
| Valid broadcast NNI that nobody asked for | Take nothing from it; when it names another number, ask with a What-Is-Network-Number: at once the first time, then at most once per hold (a minute, doubling up to ten). A standalone Rust client started with `NetworkNumberSource::AskOnCall` sends nothing |
| Every answer to the owner's own question names one number, none of them flagged 1 | Learn it as LEARNED |
| Every answer to the owner's own question names one number, any of them flagged 1 | Learn it as LEARNED_CONFIGURED; later flag-0 answers cannot replace it |
| Answers name two numbers, or a router on the link routes to the answered number | Keep the number held; count a disagreement |
| Locally CONFIGURED + conflicting NNI | Keep configuration; emit a debug diagnostic |
| Known state + valid local unicast query | Send a local-broadcast NNI at once; learned states transmit flag 0 |
| Known state + valid local broadcast query | Send that NNI after a random wait of 0.5 to 10 seconds, once for all queries in the wait, unless a matching Network-Number-Is (next row) is heard first |
| Answer waiting + broadcast NNI with the owner's number (flag 1 when the owner is CONFIGURED) | Drop the waiting answer |

The owner waits for answers in a window after its question: its APDU timeout or 10 seconds, whichever is longer, and 2 more. A number other than the one it holds also needs a router check, which listens for one APDU timeout, 3 seconds at least, and must hear no router on the link that routes to that number. A full server's APDU timeout here is its `cov_retry_timeout_ms`, 3000 by default. At the default timers a router's announcement is therefore learned about 15 seconds later on a full server and 18 on a shared endpoint or standalone client. Only a question nobody answers leaves the number as it was, unknown on an owner that never learned one; a router that answers the question but not the router check doesn't stop the learning. Where no node answers, give a full server or shared endpoint its number with a registered Network Port that has a configured number, or a standalone Rust client its number with `NetworkNumberSource::Given` (#2826, #2839).

These owners are not routers, so Clause 6.4.19 lets them wait before answering a broadcast query and stay quiet when another device answers first. A segment with many of them then gives about one answer to a query, a router's when a router is there, since a `BACnetRouter` answers at once. A configured owner still answers after a learned one, and two owners whose waits end together both answer. On an MS/TP trunk a second answer is possible too: a frame already queued for the token cannot be recalled when another node's answer arrives.

Routed controls, malformed payloads and unicast NNI are ignored. Rejection of zero, reserved 65535 and flags beyond 0/1 is the implementation's validation policy. A Forwarded-NPDU can be a logical broadcast even when its UDP hop is unicast; it still has to pass that mode's transport admission rules. One announcement no longer changes the number, but learning a number still does not authenticate where the answers came from.

Standalone clients use the same learning rules without a Device object or registration. A full server, alone or as a shared endpoint's server role, asks only when an announcement of another number prompts it. A standalone client, and the client role of a shared endpoint, also ask once, on first need: before the client's first Who-Is, or when it first stores a routed device row while the number is unknown (#2572). A client that only names devices by address never asks. A Rust application can change who asks with `ClientOptions::with_network_number`: with `AskOnCall` the client asks only when the application calls `what_is_network_number` (on a node the server role still asks when an announcement prompts it), and with `Given(n)` a standalone client holds `n` as configured and never asks by itself. A node's client refuses `Given`: the node's number is its registered Network Port's. Give the link's real number: a wrong one sends the requests for that network to the local link. Python clients have no such setting. By default, after that question, a standalone client asks once more each time the link comes back (a BACnet/SC hub reconnect, a B/IP or B/IPv6 foreign device registering again) while the number is still unknown. Learning the number folds a device a router relayed back onto this network into its local discovery-table row. Reconstructing an unregistered runtime resets it to UNKNOWN; learned state is not persistent configuration.

## Know which owner and link were exercised

Full servers and shared endpoints cover NORMAL B/IP, SC and MS/TP; B/IP BBMD/foreign Number controls also have bounded shared-endpoint wire evidence. Standalone Rust clients have independent Number wire evidence for NORMAL/BBMD/foreign B/IP, SC, Linux Ethernet and normal/configured-foreign B/IPv6. Full B/IPv6 servers cover both modes. The standalone B/IP client cases independently capture BBMD Original-Broadcast and configured-foreign DBTN through admission/refusal, alternate forwarding and registration NAK/retry, with requester progress and stopped-socket release. MS/TP LoopbackSerial tests cover the standalone client too, in both execution modes. These are Number-specific claims; broader BBMD/foreign endpoint administration remains experimental.

Each owner has a bounded serial Number worker separate from APDU dispatch. Holding that producer does not stop independent incoming request/ACK processing, but a shared physical writer still serializes outgoing bytes. Stop cancels and joins owned control work. Already transmitted bytes cannot be retracted.

## Next steps

Use the [transport and evidence matrix](/rusty-bacnet/reference/transports/) to distinguish actual wire, simulated and platform coverage. For complete state, capacity and per-media rules, read [Local Network Number controls](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/rust-api.md#local-network-number-controls).
