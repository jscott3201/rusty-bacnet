# Rusty BACnet

A BACnet protocol stack written in Rust, with Python bindings, a command-line
tool with a terminal UI, and an MCP server for AI agent hosts. Use it to build
BACnet clients, model devices and serve their objects, or explore a network in a
local lab. It targets ASHRAE Standard 135-2020 and isn't BTL certified.

[![crates.io](https://img.shields.io/crates/v/bacnet-client.svg)](https://crates.io/crates/bacnet-client)
[![PyPI](https://img.shields.io/pypi/v/rusty-bacnet.svg)](https://pypi.org/project/rusty-bacnet/)
[![docs.rs](https://img.shields.io/docsrs/bacnet-client)](https://docs.rs/bacnet-client)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**[Documentation](https://jscott3201.github.io/rusty-bacnet/)** ·
**[Rust API](https://docs.rs/bacnet-client)** ·
**[Python API](docs/python-api.md)**

> [!IMPORTANT]
> The packages, the website and docs.rs describe release **0.16.0**; this README
> and [`docs/`](docs/) follow `dev`. It is pre-1.0, so APIs change between minor
> releases. Use it only on networks you are authorized to access: discovery
> sends traffic, writes change real equipment, and it makes no physical-safety
> guarantee.

## What you can build

| Surface | What it gives you | Start here |
|---|---|---|
| Rust client and server | Tokio roles: discovery, segmentation, COV, alarms, and an object database with the standard object types | [Rust guide](https://jscott3201.github.io/rusty-bacnet/start/rust/) |
| Python (asyncio) | Client, server and SC hub, with typed values and COV streams | [Python guide](https://jscott3201.github.io/rusty-bacnet/start/python/) |
| `bacnet` CLI and terminal UI | One-shot commands with JSON output; a full-screen browser, watch list and guarded writes | [CLI reference](docs/CLI.md), [terminal UI](https://jscott3201.github.io/rusty-bacnet/tui/overview/) |
| MCP server (since 0.15.0) | Tools for AI agent hosts, live only on a profile a person authorized; read-only unless that profile offers writes | [AI agents guide](https://jscott3201.github.io/rusty-bacnet/guides/ai-agents/) |
| Shared endpoints | One transport that runs both a client and a full server | [Shared endpoints](https://jscott3201.github.io/rusty-bacnet/integrate/shared-endpoints/) |
| Routing and BBMD | A router between networks and transports; BBMDs and foreign devices | [Routers](https://jscott3201.github.io/rusty-bacnet/integrate/router/), [BBMDs](https://jscott3201.github.io/rusty-bacnet/connect/across-subnets/) |
| Embedded `no_std` cores | MS/TP, BACnet/IP and routing without an allocator | [Embedded guide](https://jscott3201.github.io/rusty-bacnet/start/embedded/) |

## Quickstart

On loopback: [install](#install) the Python package, start the server in one
terminal, then read from it in a second.

### 1. Run a local server (Python)

Save this as `local_server.py`, run `python local_server.py`, and stop it with
**Ctrl+C**. Off loopback, give each device an instance unique on its network.

```python
# local_server.py: one simulated temperature sensor on 127.0.0.1:47808
import asyncio
from rusty_bacnet import BACnetServer


async def main():
    server = BACnetServer.bip(
        device_instance=1234,
        device_name="Local BACnet lab",
        interface="127.0.0.1",
        port=47808,
        broadcast_address="127.0.0.1",
    )
    # Units 62 = degrees Celsius. Add objects before starting the server.
    server.add_analog_input(1, "Zone temperature", units=62, present_value=22.5)
    try:
        await server.start()
        print(f"Listening at {await server.local_address()}", flush=True)
        await asyncio.Event().wait()
    finally:
        await server.stop()


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
```

### 2. Read a property

**Python:**

```python
# read_value.py: read Analog Input 1's present value
import asyncio
from rusty_bacnet import BACnetClient


async def main():
    async with BACnetClient.bip(
        interface="127.0.0.1", port=0, broadcast_address="127.0.0.1"
    ) as client:
        device = await client.device("127.0.0.1:47808")
        value = await device.read("ai:1")  # an object alone is its present value
        print(value.text)  # 22.5


asyncio.run(main())
```

**Rust:** create a project with `cargo new`, add the dependencies from
[Install](#rust), replace `src/main.rs` with this, then `cargo run`:

```rust
use bacnet_client::client::BACnetClient;
use bacnet_encoding::primitives::decode_application_value;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use std::net::Ipv4Addr;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let oid = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1)?;
    let client = BACnetClient::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .broadcast_address(Ipv4Addr::LOCALHOST)
        .build()
        .await?;

    // A BACnet/IP address: four IPv4 octets, then the UDP port (0xBAC0 = 47808).
    let address = [127, 0, 0, 1, 0xBA, 0xC0];
    let response = client
        .read_property(&address, oid, PropertyIdentifier::PRESENT_VALUE, None)
        .await;
    client.stop().await?;

    let ack = response?;
    let (value, _) = decode_application_value(&ack.property_value, 0)?;
    println!("{value:?}");
    Ok(())
}
```

**CLI:**

```bash
bacnet --interface 127.0.0.1 --port 0 read 127.0.0.1:47808 ai:1 pv
bacnet --interface 127.0.0.1 --port 0 --json readm 127.0.0.1:47808 ai:1 pv,object-name
```

`ai:1` is Analog Input 1 and `pv` is Present_Value. Next, try the
[local lab](https://jscott3201.github.io/rusty-bacnet/start/local-lab/) or the
programs in [`examples/`](examples/).

## Tour

### Serve objects from Rust

A device with one analog input, using the dependencies from [Install](#rust)
(more in [Serve objects](https://jscott3201.github.io/rusty-bacnet/integrate/server/)):

```rust
use bacnet_objects::DeviceIdentity;
use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_server::server::BACnetServer;
use bacnet_types::enums::EngineeringUnits;
use std::net::Ipv4Addr;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Vendor 0 is a placeholder: use the identifier ASHRAE assigned you.
    let identity = DeviceIdentity::new(1001, 0)?.with_name("Example air handler");
    let mut database = ObjectDatabase::new();
    database.add(Box::new(DeviceObject::new(DeviceConfig {
        identity: identity.clone(),
        ..DeviceConfig::default()
    })?))?;
    let mut supply = AnalogInputObject::new(1, "Supply air", EngineeringUnits::DEGREES_CELSIUS)?;
    supply.set_present_value(21.5);
    database.add(Box::new(supply))?;

    let mut server = BACnetServer::bip_builder()
        .device(identity)
        .interface(Ipv4Addr::LOCALHOST)
        .port(47809)
        .broadcast_address(Ipv4Addr::LOCALHOST)
        .database(database)
        .build()
        .await?;
    println!("Serving device 1001 on 127.0.0.1:47809; press Ctrl+C to stop");
    tokio::signal::ctrl_c().await?;
    server.stop().await?;
    Ok(())
}
```

### Watch a value from Python

Subscribe to change-of-value (COV) notifications from the quickstart server,
which reports the current value at once, then each change
([observing changes](https://jscott3201.github.io/rusty-bacnet/guides/observe-changes/)):

```python
# watch_value.py: subscribe to Analog Input 1 and print its first notification
import asyncio
from rusty_bacnet import BACnetClient, ObjectIdentifier, ObjectType


async def main():
    sensor = ObjectIdentifier(ObjectType.ANALOG_INPUT, 1)
    async with BACnetClient.bip(
        interface="127.0.0.1", port=0, broadcast_address="127.0.0.1"
    ) as client:
        notifications = await client.cov_notifications()
        await client.subscribe_cov(
            "127.0.0.1:47808",
            subscriber_process_identifier=1,
            monitored_object_identifier=sensor,
            confirmed=False,
            lifetime=60,
        )
        async for notification in notifications:
            if notification.kind != "object":
                continue  # a CovNotificationMultiple (a notification about several objects)
            for change in notification.values:
                print(repr(change["property_id"]), change["value"].value)
            break


asyncio.run(main())
```

### Browse in the terminal UI

Plain `bacnet` on a terminal opens the
[terminal UI](https://jscott3201.github.io/rusty-bacnet/tui/overview/) at its
profile manager; transport flags without a profile connect at once, here on
loopback. It is read-only until you arm a write session.

```sh
bacnet
bacnet tui --interface 127.0.0.1 --port 0 --broadcast 127.0.0.1
```

### Let an AI agent read a site (MCP)

`bacnet mcp serve` is a Model Context Protocol server that an
agent host such as Claude Code starts. It is read-only unless the profile
offers writes, and then each write needs a person's approval.
The prebuilt release downloads include it. A source build
enables it with the `mcp` feature, for example
`cargo install bacnet-cli --locked --features mcp,sc-tls`
(`sc-tls` lets it use BACnet/SC profiles).

Live traffic needs a [TUI profile](https://jscott3201.github.io/rusty-bacnet/tui/profiles/)
that a person has authorized once. Without one, `--passive` sends nothing,
lists no devices and can only decode frames.

```sh
bacnet mcp authorize --profile plant-a
bacnet mcp serve --stdio --passive
```

The agent host's configuration, here Claude Code's `.mcp.json`:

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

More: the [AI agents guide](https://jscott3201.github.io/rusty-bacnet/guides/ai-agents/), and [`docs/mcp.md`](docs/mcp.md#profile-keys) for every key of the profile's `[mcp]` table.

## Install

The [installation guide](https://jscott3201.github.io/rusty-bacnet/start/installation/)
has every platform and checksum step.

- **Python** 3.11 or newer: `python -m pip install rusty-bacnet` (import
  `rusty_bacnet`).
- **CLI:** download the `bacnet-<os>-<arch>` executable from the
  [latest release](https://github.com/jscott3201/rusty-bacnet/releases/latest),
  check it against `SHA256SUMS` and put it on your `PATH` as `bacnet`, or run
  `cargo install bacnet-cli --locked --features sc-tls`.

### Rust

Add only the crates you need. These cover the examples above:

```toml
[dependencies]
bacnet-client = "0.16"
bacnet-encoding = "0.16"
bacnet-objects = "0.16"
bacnet-server = "0.16"
bacnet-types = "0.16"
tokio = { version = "1", features = ["macros", "rt-multi-thread", "signal"] }
```

The 0.16 release uses edition 2024 and needs Rust 1.95 or newer
([building from source](https://jscott3201.github.io/rusty-bacnet/development/build-from-source/)).

## Transports

Cargo features of `bacnet-transport`; `bacnet-client` also offers `ipv6` and
`sc-tls`, and `bacnet-server` and `bacnet-endpoint` offer `sc-tls`. The
Python package has all but Ethernet.

| Transport | Feature | Note |
|---|---|---|
| BACnet/IP | none | BBMD, foreign devices, a BBMD behind NAT, multicast |
| BACnet/IPv6 | `ipv6` | Keeps to one concrete interface and address |
| BACnet/SC | `sc-tls` | Nodes, direct connections and a hub over TLS 1.3; hybrid post-quantum key exchange first by default ([below](#cryptography-on-bacnetsc)) |
| MS/TP | `serial` | Standard and extended frames; on-wire timing not qualified |
| Ethernet | `ethernet` | Linux only; needs `CAP_NET_RAW` |

More: the [transport matrix](https://jscott3201.github.io/rusty-bacnet/reference/transports/).

## Cryptography on BACnet/SC

As of release 0.16.0, December 2026. Release 0.15.0, built with the
project's default features, lists its one hybrid group last, so two 0.15.0
peers settle on a classical key exchange; it has no policy setting or
session report.

**What BACnet/SC protects, and with what.** BACnet/SC (Annex AB of the
standard) carries BACnet messages over a WebSocket inside TLS 1.3. Each end
proves who it is with a certificate from a certificate authority (CA) that
the site configures, and checks the other's. The two ends then agree on
fresh keys that encrypt every message and reveal any change to it. Annex
AB.7.4, as addendum cd amends it, has every device support one profile: the
TLS_AES_128_GCM_SHA256 suite, ECDSA signatures on the P-256 curve and key
exchange on that curve (secp256r1). Anything more is the implementer's
choice, listed in the PICS.

**What a quantum computer would break, and what it would not.** A large
enough quantum computer would break the elliptic-curve mathematics behind
that key exchange and those signatures, and RSA too. Two things follow:

- Traffic recorded today could be decrypted once such a computer exists.
  That is why the key exchange matters now.
- Signatures could be forged from then on, so an attacker could pose as a
  hub or a node in new connections. A recording does not help with that:
  authentication is checked while a connection is made.

It would not read a recorded session whose key exchange was hybrid, unless
ML-KEM is broken too, and it would not break the AES encryption that carries
the traffic: NIST's guidance keeps AES usable at the key sizes TLS uses.

**What this stack does.**

- **Hybrid key exchange first, by default.** Nodes and hubs offer
  X25519MLKEM768, then SecP256r1MLKEM768, then the classical groups x25519,
  secp256r1 and secp384r1. A hybrid runs a classical elliptic-curve exchange
  and ML-KEM-768 (NIST's FIPS 203) together and takes the keys from both, so
  a recording stays private unless both are broken. A hub or direct listener
  of this stack ends on the hybrid whenever a node offers one.
- **Authentication stays classical by default.** Certificates and their
  signatures are ECDSA P-256 in the required profile, or whatever classical
  key the site's CA issues. The lab recipe makes P-256 sites, and
  [P-384 and RSA-3072 sites](docs/sc-check.md#p-384-and-rsa-3072-sites)
  for a site that requires them, at the cost of devices that implement the
  required profile alone. Nothing here claims post-quantum authentication
  by default.
- **ML-DSA authentication is opt-in.** Under the `ml-dsa-required`
  authentication policy every trusted CA, every certificate and every
  handshake signature is ML-DSA-65 or ML-DSA-87, and a peer with anything
  else is refused. It runs only with `hybrid-required`, and it is outside
  the standard's required profile, so every device of the site must
  support it before any end is switched
  ([ML-DSA authentication](docs/sc-post-quantum.md#ml-dsa-authentication),
  [#2872](https://github.com/jscott3201/rusty-bacnet/issues/2872)).

**The default is a preference.** Under `prefer-hybrid` a connection still
ends on a classical group when the peer offers no hybrid; when the other end
is a hub or listener from another vendor that picks by its own order; or when
the FIPS guard (below) lowered the policy as the configuration was built. The session report, and a hub's `hybrid_sessions` and
`classical_sessions` counts, show what each connection got.

**Three key-exchange policies.** `prefer-hybrid` is the default: keep it.
`classical-only` is for a hub, peer or middlebox confirmed to mishandle the
larger first message (about 1,500 bytes instead of under 400 bytes); it turns
the protection of recorded traffic off. `hybrid-required` is for a site where
every peer is known to offer a hybrid; it refuses the rest and narrows the
standard's required profile. A failed handshake is never by itself a reason
to lower the policy: the messages that end a handshake that early are not
authenticated, so anyone on the network path can fake one. `prefer-hybrid`
never lowers itself after a failed handshake. The FIPS guard is the only
lowering, and it happens once, when the configuration is built.

**Devices with only the required profile** connect under the default with a
classical key exchange. When a node of this stack dials one, that relies on
the device handling a HelloRetryRequest: the node's first key shares are
X25519MLKEM768 and x25519, so a device with only secp256r1 asks for a retry,
which costs one round trip. That has been tested against rustls peers only,
not against embedded TLS stacks.

**FIPS and libraries.** No cryptography is hand-built here: TLS is rustls
with the aws-lc-rs provider (AWS-LC). The project ships no FIPS build and
claims none. A build on the library's FIPS module counts ML-KEM as approved
while its validation is pending, so the hybrids stay; the one processor case
where the FIPS guard falls back to classical is in the
[implementation note](docs/sc-post-quantum.md#fips).

**See what a connection negotiated.** A session report gives the group and
its kind, the policy, the TLS version and suite, and the peer's leaf
certificate algorithms: `bacnet -v` on the command line, the TUI's SC
screen, MCP's `bacnet://session`, Python's `ScPeerInfo.tls`, and in Rust
`ScTransport::tls_session()`. A hub lists every registered client's report
(`sessions()`) and counts hybrid and classical sessions in its status. A
direct listener lists each accepted peer's report with
`DirectListener::sessions()`, in Rust only, since the other surfaces host
no direct listener.
The PICS declares the algorithms beyond the required profile and the policy.

More: [post-quantum key exchange on BACnet/SC](https://jscott3201.github.io/rusty-bacnet/connect/post-quantum/)
(plain language), [Configure BACnet/SC](https://jscott3201.github.io/rusty-bacnet/connect/bacnet-sc/#choose-the-key-exchange-policy)
(settings and the report on each surface) and the dated
[implementation note](docs/sc-post-quantum.md) (standards, drafts and
library versions).

## Crates

Depend on the highest layer that covers your task; the
[Rust crate map](https://jscott3201.github.io/rusty-bacnet/reference/rust/) and
[architecture notes](docs/architecture.md) have the details.

- **Codecs and cores** (`no_std`, no allocator): `bacnet-time`, `bacnet-npdu`, `bacnet-mstp-codec`, `bacnet-bip-codec`, `bacnet-mstp-core`, `bacnet-bip-core`, `bacnet-router-core`
- **Protocol** (`no_std`, allocator optional): `bacnet-types`, `bacnet-encoding`, `bacnet-services`
- **BACnet/SC messages** (`no_std` with an allocator): `bacnet-sc-codec`
- **Transports and network:** `bacnet-transport`, `bacnet-network`
- **Roles:** `bacnet-objects` and, new in 0.16.0, `bacnet-device-core` (also `no_std` with an allocator), `bacnet-client`, `bacnet-server`, `bacnet-endpoint-core`, `bacnet-endpoint`
- **Decode, format and grammar** (no I/O; builds for WebAssembly): `bacnet-ops-core`, which `bacnet-ops` re-exports
- **Tools:** `bacnet-cli`, `bacnet-ops` (the high-level client the CLI, TUI and MCP server share), `bacnet-mcp` and, new in 0.16.0, `bacnet-tool` (the tool's own layer over `bacnet-ops`: write safety, command classes and the BBMD survey)
- **Python:** [`crates/rusty-bacnet`](crates/rusty-bacnet), built with [maturin](https://www.maturin.rs/)

## Find it in the docs

The website covers 0.16.0, as do the
[Python](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/python-api.md)
and [CLI](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/CLI.md)
references at the `v0.16.0` tag; [`docs/`](docs/) tracks `dev`.

| Topic | Where to look |
|---|---|
| First steps | [Choose your path](https://jscott3201.github.io/rusty-bacnet/start/choose-your-path/), [local lab](https://jscott3201.github.io/rusty-bacnet/start/local-lab/) |
| Writes | [Safe writes](https://jscott3201.github.io/rusty-bacnet/guides/safe-writes/), [mutation policy](docs/mutation-policy.md) |
| Policies and limits | [Engineering docs index](docs/README.md) |
| Upgrading | [Upgrade guide](https://jscott3201.github.io/rusty-bacnet/project/upgrading/), [changelog](CHANGELOG.md) |
| BACnet/SC security | [Cryptography on BACnet/SC](#cryptography-on-bacnetsc), [post-quantum implementation note](docs/sc-post-quantum.md) |
| Problems | [Troubleshooting](https://jscott3201.github.io/rusty-bacnet/help/troubleshooting/) |

## Status and roadmap

Rusty BACnet is **not BTL certified**;
[What's supported](https://jscott3201.github.io/rusty-bacnet/project/support/#whats-supported)
lists what it implements. From 0.16.0, BACnet/SC key
exchange is hybrid post-quantum first by default; authentication stays
classical by default, with ML-DSA certificates as an opt-in policy
([#2872](https://github.com/jscott3201/rusty-bacnet/issues/2872); see
[cryptography on BACnet/SC](#cryptography-on-bacnetsc)). Planned work is in the
**[open issues](https://github.com/jscott3201/rusty-bacnet/issues)**; releases
have no dates and ship when their planned work is done.

## Contributing

Patches, tests and bug reports are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md)
(pull requests, Python binding setup), [what an issue needs](https://jscott3201.github.io/rusty-bacnet/project/support/#report-a-problem)
and [CI's checks](docs/ci.md).

```bash
git clone https://github.com/jscott3201/rusty-bacnet.git
cd rusty-bacnet
cargo install cargo-nextest --locked
cargo build --locked
cargo nextest run --workspace --exclude rusty-bacnet --locked
cargo test --doc --workspace --exclude rusty-bacnet --locked
```

nextest (0.9.151 or newer) skips doctests. Report vulnerabilities privately
under the [security policy](.github/SECURITY.md).

## License

[MIT](LICENSE)
