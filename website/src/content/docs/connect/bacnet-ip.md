---
title: "Configure your connection"
description: "Separate local binds, remote addresses, protocol identities, and timeouts."
---

Most configuration mistakes come from mixing settings that sound similar but act at different layers. Configure the local program, the remote target, and the BACnet network identity separately.

## BACnet/IP settings

| Purpose | CLI | Python | Meaning |
|---|---|---|---|
| Local interface selection | `--interface` | `interface` | Local interface/bind input; not a remote device address |
| Local UDP port | `--port` | `port` | The port used by this local client |
| Discovery broadcast destination | `--broadcast` | `broadcast_address` | Where broadcast discovery is directed |
| APDU timeout | `--timeout` | `apdu_timeout_ms` | Request timeout in milliseconds |
| Foreign-device registration | `--foreign-bbmd`, `--ttl`, `--renewal` | `foreign_device=ForeignDevice(bbmd, ttl, renewal)` | Register with a BBMD, given as an address or a host name, and keep renewing; B/IPv6 registers too, without a renewal setting ([BACnet/IPv6](/rusty-bacnet/connect/ipv6/#register-as-a-foreign-device)) |
| Request pacing | `--min-interval-ms` | `min_request_interval_ms` | Least time between requests to one device, in milliseconds; 0 by default |
| Remote endpoint | Command target | Method `address` | Target address and, where needed, remote port |

The reviewed CLI defaults to local UDP port `47808`, broadcast address `255.255.255.255`, and APDU timeout `6000` ms. One-shot commands without an interface use `0.0.0.0`; the terminal UI may ask for an interface in a dialog.

Do not infer receive isolation or multi-interface behavior from the word “bind.” Broadcast reception can involve wildcard socket behavior. Verify the actual host/interface arrangement, especially when multiple network adapters, VPNs, or local BACnet applications are present. On Windows, a program whose broadcast address is its own address, such as `127.0.0.1` for both, hears no broadcast sent there, because Windows reports it as unicast; Linux and macOS deliver it. Reach such a program by its address, for example with a [directed Who-Is](/rusty-bacnet/start/first-read/#2-confirm-one-known-target).

## A remote port is not a local port

```sh
bacnet --port 47810 read 192.168.1.100:47809 ai:1 pv
```

This example chooses local port `47810` and remote port `47809`. It is a directed-read illustration, not a prescription for changing the ports used by an operational BACnet network.

For standard same-subnet discovery, start with the intended BACnet network's port and address plan. Changing the local port just to avoid a conflict can change discovery and response behavior; first identify the competing process.

## Configuration lives in the interface you use

The reviewed CLI exposes command-line options and terminal UI profiles. These guides do not invent a global `bacnet.toml`, a `--config` flag, or a universal environment-variable layer. The terminal UI also keeps named profiles as TOML files under its configuration directory (`BACNET_CONFIG_DIR` replaces it), chosen with `bacnet tui --profile NAME`.

In Python, construct the client or server with the documented keyword arguments. In Rust, configure the corresponding builder and transport. An application's own JSON/TOML configuration can map to those APIs, but that is an application convention—not a built-in CLI contract.

## Keep units visible

Use `--timeout 6000` for a 6000-millisecond APDU timeout. Discovery's `--wait` and foreign-device registration's `--ttl` and `--renewal` are measured in seconds. MS/TP baud is a line rate, and BACnet/SC heartbeat fields have their own documented units and bounds.

Do not copy a numeric value between settings merely because the names resemble one another.

## Network-specific prerequisites

On multiple subnets, review BACnet routing and authorized BBMD/foreign-device arrangements; broad UDP port forwarding is not a substitute for a documented topology. In containers or virtual machines, a working unicast read does not prove broadcast reception. For BACnet/SC, follow [certificate and identity setup](/rusty-bacnet/connect/bacnet-sc/). For a serial trunk, follow [MS/TP commissioning](/rusty-bacnet/connect/mstp/).

## Keep configuration out of published evidence

Documentation, GitHub Pages, public issues, and screenshots must not contain real private keys, credentials, unredacted building addresses, or customer network captures. Use representative examples and privately retained operational records.

## Sources and release scope

These instructions target **v0.17.0**. Source review is not a claim of hardware qualification.

[CLI definitions](https://github.com/jscott3201/rusty-bacnet/blob/v0.17.0/crates/bacnet-cli/src/args.rs) · [CLI transport construction](https://github.com/jscott3201/rusty-bacnet/blob/v0.17.0/crates/bacnet-cli/src/transport.rs) · [Python constructor](https://github.com/jscott3201/rusty-bacnet/blob/v0.17.0/docs/python-api.md).
