---
title: "Configure BACnet/SC"
description: "Treat certificate trust, local identities, and build features as explicit prerequisites."
---

BACnet/SC setup combines a WebSocket/TLS connection with BACnet-specific identities and hub behavior. A successful TCP or TLS connection alone does not establish a complete BACnet/SC deployment.

This guide covers CLI, Python and Rust setup, trust roles, durable device identity and failure stages. [Post-quantum key exchange on BACnet/SC](/rusty-bacnet/connect/post-quantum/) explains what the TLS layer protects and what its hybrid key exchange adds. The [upgrade guide](/rusty-bacnet/project/upgrading/v0-16/#wire-behavior) lists what the release changes for BACnet/SC on the wire: the hybrid key exchange, the new limits on certificate chains, control messages, broadcasts and pending handshakes, and per-peer limits counted by certificate.

## Before connecting

Obtain the hub URL, the CA certificate that verifies the hub, your node's certificate and private key, and an allocated VMAC and device UUID. Ensure the hub's certificate identity matches the hub name you are using and that the system clock is appropriate for certificate validation.

Keep private keys outside the repository and the generated site. Example names below are not deployable credentials.

## Prepare identities and credentials before connecting

Obtain these from the installation owner:

- The hub's `wss://` URL and the CA PEM used to verify it, including the expected hostname.
- This node's operational certificate and matching private key.
- A nonreserved local VMAC and a nonzero 16-byte device UUID, distinct from other devices.
- A known remote VMAC, object and property for a bounded initial read.

The caller provisions and durably stores the device UUID before first deployment, then loads the same identity across restarts. Do not generate a new UUID in startup code. Distinct devices must not share it; the hub's same-UUID replacement behavior is intentional. Credentials and UUIDs are different roles: a syntactically valid UUID does not establish certificate ownership.

## CLI feature and identity setup

Every [release CLI executable](/rusty-bacnet/start/installation/#install-a-cli-executable) includes BACnet/SC. For a [source build](/rusty-bacnet/start/installation/#prefer-a-source-build), enable the `sc-tls` feature:

```sh
cargo install --path crates/bacnet-cli --locked --features sc-tls
```

The CLI requires a hub URL, the hub's CA, a client certificate and private key, a local VMAC, and a nonzero local device UUID:

```sh
bacnet --sc \
  --sc-url wss://hub.example.com/bacnet \
  --sc-ca site-ca.pem \
  --sc-cert node-cert.pem \
  --sc-key node-key.pem \
  --sc-vmac 22:01:02:03:04:05 \
  --sc-device-uuid 00112233-4455-6677-8899-aabbccddeeff \
  read 00:01:02:03:04:05 ai:1 pv
```

Replace every identity and path with an approved value for your network. The final VMAC is the **remote** target; `--sc-vmac` is the **local** node identity. Do not reuse the example VMAC or UUID throughout a deployment.

The read targets the named peer without discovery. Check the [CLI transport reference](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/CLI.md#transport-variants) for parser and startup failures.

### Trust the hub's issuer, not the system roots

`--sc-ca` names the CA PEM that verifies the hub's certificate. The CLI has no fallback to the operating system's root certificates, so a private hub CA needs no change to the host's trust store.

Do not “fix” certificate failures by disabling certificate validation. A client certificate supplied through `--sc-cert` is not the same thing as trusting the issuer of the hub's certificate.

## Python trust configuration

The Python client and server take `sc_ca_cert`, `sc_client_cert`, `sc_client_key` and a keyword-only `sc_device_uuid`; all four are required for `transport="sc"`. The hub (`ScHub`) takes `ca_cert` for trusted node issuers. These are different roles: a node trusts the hub's issuer, and the hub validates connecting node identities using its configured trust.

A hub always requires `ca_cert` and verifies each node's certificate; there is no server-auth-only mode. Use the Python API and secure-connect example linked below for constructor details rather than translating CLI flags mechanically into Python names.

## Use the same prerequisites in Python and Rust

Python `BACnetClient` and `BACnetServer` with `transport="sc"` require nonempty `sc_ca_cert`, `sc_client_cert`, `sc_client_key` and keyword-only `sc_device_uuid`. Load the latter as 16 bytes from caller-owned durable storage. Missing or invalid identity/credential presence fails construction; file loading and TLS configuration happen at async startup. A trusted hub's verification policy remains a separate fact.

The [Python credential example](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/python-api.md#required-operational-credentials) and [UUID migration](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/python-api.md#sc-device-uuid-migration) are the signature authority. Local TLS configuration errors can be repaired at the same paths and retried within the documented boundary; this does not promise rollback after every later peer/dial failure.

Rust uses `ScNodeTlsConfig` and the transport's configured device identity. Raw `ScTransport::new(ws, vmac)` is initially unconfigured; set a valid UUID before start. Because the caller can dial `ws` first, transport validation cannot undo that earlier connection. A shared endpoint's node is built over an `ScHubLink`, which dials, or an `ScSocketLink` over a caller-dialed TLS WebSocket; see [shared endpoints](/rusty-bacnet/integrate/shared-endpoints/).

### One Python node that serves and asks

Python's `BACnetNode.sc(...)` runs a client and a server over one hub connection and one VMAC. Its connection keywords are `BACnetClient`'s without the `sc_` before them, and `device_uuid` is both the connection's identity and the Device's:

```python
# One BACnet/SC node: a server and a client on one hub connection.
import asyncio

from rusty_bacnet import BACnetNode, ScReconnect


async def main() -> None:
    node = BACnetNode.sc(
        1001,
        hub="wss://hub.example:4443",
        vmac=bytes.fromhex("220102030405"),
        device_uuid=bytes.fromhex("00112233445566778899aabbccddeeff"),
        ca_cert="site-ca.pem",
        client_cert="node-cert.pem",
        client_key="node-key.pem",
        reconnect=ScReconnect(),
        mutation_policy="read_only",
    )
    node.server.add_analog_input(1, "Zone Temp", present_value=21.5)
    async with node:
        events = await node.client.connection_events()
        async for event in events:
            print(event.kind, event.hub)


asyncio.run(main())
```

The TLS files are read and the hub dialed when the node starts, and a start that fails or is cancelled there keeps the objects on `node.server`. Without `mutation_policy="read_only"`, peers may write. For a node that only asks, pass `silent=True` in place of the device instance.

`ScNodeTlsConfig::from_pem_files(ca, cert, key)` builds the configuration from the same three PEM files, and an error names the file at fault. Key memory: the Rust constructors clear the key file's text and every key they decode when they finish, on error paths too, and keep no copy of the key's PEM or DER in the configuration; it holds the parsed private key inside the TLS library, which clears that memory when the configuration drops. Not covered: the PEM decoder's own transient buffers, bytes or text you passed to `from_pem` (clear your own buffer), and Python `str` or `bytes` objects, which the interpreter owns.

## Know how idle links stay up

A node sends a heartbeat once a heartbeat interval passes with nothing received, keeps a hub link that answers, and drops the link when the heartbeat stays unanswered one timeout after the last frame it received. Direct connections take part as well: an accepted connection answers Heartbeat-Request, and a dialed one sends a heartbeat after an interval of silence and closes the link when that goes unanswered.

Two bounds on the accepting side are local settings:

- **Direct listener idle bound.** A Rust `DirectListener` keeps an accepted link for 360 seconds after the last frame its peer sent, which covers every heartbeat timeout up to 300 seconds with a margin. What the listener itself sends doesn't extend the bound, so a dead peer is dropped on time even while the listener keeps sending to it. A peer the listener keeps sending to has no reason to probe. So the listener asks a peer it has written to and not heard from since, once, at half the bound or at the first write after that: it sends a Heartbeat-Request and a WebSocket Ping, and a peer that answers either stays connected. A Pong counts only as the answer to that Ping; the peer's own Pings, and Pongs it was not asked for, don't. For an initiator set above 300 seconds, raise it with `DirectAcceptConfig::with_idle_timeout`. `DirectListener::start` refuses an idle bound of zero or over one day, and a connect timeout of zero or over 300 seconds.
- **Hub liveness bound.** A hub probes a silent connector, and retires it only after 360 seconds with nothing received from it since the probe, so a dead connector stays listed for about eight minutes after its last frame. Set the bound with `ScHubProbePolicy::with_liveness_bound` in Rust or `probe_liveness_bound_ms` on Python's `ScHub`, up to one day. A bound under 300 seconds can retire a working connector whose heartbeat timeout is longer.

## Choose the key-exchange policy

Every BACnet/SC connection here is TLS 1.3. A node and a hub offer two hybrid post-quantum key exchanges, X25519MLKEM768 and SecP256r1MLKEM768, ahead of the classical groups x25519, secp256r1 and secp384r1. A hybrid combines an elliptic-curve exchange with ML-KEM-768, so a session someone records today stays private later unless both parts are broken ([what that protects, and what it does not](/rusty-bacnet/connect/post-quantum/#what-a-quantum-computer-would-change)). The policy is one setting with the same three names everywhere: `--sc-key-exchange` on the `bacnet` command line (`key_exchange` in a TUI profile's `[sc]` table), the `sc_key_exchange=` keyword of Python's `BACnetClient` and `BACnetServer` (`key_exchange=` on `BACnetNode.sc` and `ScHub`), and in Rust `ScNodeTlsConfig::with_key_exchange_policy` and `ScHubTlsConfig::with_key_exchange_policy`, which take an `ScKeyExchangePolicy`. The command line and Python spell the values `prefer-hybrid`, `classical-only` and `hybrid-required`.

| Policy | Offers and accepts | Use it when |
|---|---|---|
| `PreferHybrid` (default) | The two hybrids first, then the classical groups | Always, unless one of the cases below applies |
| `ClassicalOnly` | Only the classical groups | A particular hub, peer or middlebox on the path is confirmed to mishandle the larger first message (see below) |
| `HybridRequired` | Only the two hybrids | Every peer of this node or hub is known to offer a hybrid, and a classical session must never be made |

`PreferHybrid` is a preference. Under it, a peer with no hybrid still connects with a classical group, provided it handles a HelloRetryRequest: a node's first key shares are for X25519MLKEM768 and x25519, so a peer that has only secp256r1 asks for a retry, which costs one extra round trip. That has been tested against rustls peers only, not embedded TLS stacks. A hub or direct listener of this stack that sees a hybrid anywhere in a node's offer ends on the hybrid, even when the node listed a classical group first; both use the same code for that choice. A hub or listener from another vendor picks by its own order, so a session can end classical when both ends support a hybrid. The session report below, and a hub's `hybrid_sessions` and `classical_sessions` counts, show what each connection got.

`HybridRequired` narrows the TLS profile that BACnet/SC requires, which includes plain secp256r1, so a peer without a hybrid is refused. A hub or node started under it, or under `ClassicalOnly`, logs one warning at start so the choice is visible. Neither end ever lowers its own policy after a failed handshake: a refused connection stays refused until the owner changes the setting. The only lowering is the FIPS guard below, which happens when the configuration is built.

Things to know before changing it:

- **The first message is larger.** With a hybrid key share the node's first TLS message is about 1,500 bytes instead of under 400 bytes, and can span two TCP segments. Some older TLS stacks and inspecting middleboxes mishandle that. `ClassicalOnly` is for a hub, peer or middlebox you have confirmed does so: from its documentation or PICS, or from a packet capture taken at that hub, peer or middlebox itself that shows it resetting the connection on that first message. A capture taken at the dialling node does not count: a station on the path can inject a reset that the node sees. A failed connection alone is never the reason either: a station on the path can cause one. Set it only on the node that dials that hub, and plan to remove it.
- **A refusal's apparent cause can be forged.** The alerts that end a handshake this early are not authenticated, so any station on the network path can send one, or remove the hybrid from the offer and make the handshake fail. A failure that names the key exchange (`ScTlsFailure::KeyExchange`) is therefore a reason to look at the path and the peer, never by itself a reason to lower the policy.
- **Authentication stays classical by default.** Certificates and their signatures are still classical, such as ECDSA or RSA, whatever the site's CA issues. The hybrid protects recorded traffic against later decryption; it does not protect a connection against an attacker who can break those signatures while it is being made. The TLS library verifies ML-DSA certificates beside the classical ones by default, which is why a PICS and `ScTlsAlgorithms::verifies()` list the ML-DSA schemes; a site whose every peer verifies them can [require ML-DSA authentication](#require-ml-dsa-authentication), which is a separate, opt-in setting.
- **FIPS builds on some x86 processors.** When the TLS library runs in FIPS mode on a processor with AVX2 but without BMI2, the FIPS guard sets the default to `ClassicalOnly` when the configuration is built, with a warning, and the configuration and hub status report it; `HybridRequired` is refused there with a configuration error.

To see what a link uses, read `key_exchange_policy` and `key_exchange` in a node's `ScLinkStatus`, and `key_exchange_policy` and the `key_exchange_refusals` count in `ScHubStatus`.

## Require ML-DSA authentication

The authentication policy decides which signatures a node or hub verifies, in the peer's certificates and in its handshake. It has the same two names everywhere. `any-supported`, the default, verifies every scheme the TLS library supports, classical and ML-DSA alike. `ml-dsa-required` signs with and verifies ML-DSA-65 and ML-DSA-87 alone (FIPS 204), and refuses a peer whose certificates or key are of any other algorithm. Set it with `--sc-authentication` on the `bacnet` command line (`authentication` in a TUI profile's `[sc]` table, or the profile editor's **Auth policy** field), the `sc_authentication=` keyword of Python's `BACnetClient` and `BACnetServer` (`authentication=` on `BACnetNode.sc` and `ScHub`), and in Rust `with_authentication_policy` on `ScNodeTlsConfig` or `ScHubTlsConfig`, which takes an `ScAuthenticationPolicy`: `AnySupported` or `MlDsaRequired`.

`ml-dsa-required` is never a default and does not interoperate with other vendors' devices: the required TLS profile's one signature is ECDSA on P-256, so a device that implements only that profile is refused. Set it only on a site where every BACnet/SC device verifies ML-DSA. It needs:

- **`hybrid-required` key exchange on the same end.** Whoever can forge classical signatures while a connection is made can break a classical key exchange as well, so every other pairing is refused, on each surface, before anything is read or dialled.
- **ML-DSA files throughout.** Every CA in the CA file, every certificate of the end's own chain and its key must be ML-DSA-65 or ML-DSA-87; ML-DSA-44 is refused like a classical key.
- **A TLS library outside FIPS mode.** A FIPS build refuses the policy.

Each of these is refused with an error when the policy is set; nothing falls back to `any-supported`.

To change a site over, stay on the default, put the old CA and the ML-DSA CA in one CA file, reissue every device's certificate, then remove the old CA and set the policy on each end. A classical certificate is still accepted while both CAs are trusted, so keep that window short. The policy refuses a CA file that still holds the old CA, and checks again at every start, so a CA file put back with the old CA in it stops the node or hub instead of reopening the window. Before deploying a set of files, run `bacnet sc-check` with `--sc-authentication ml-dsa-required` and the CA file, certificate and key: it checks each file against the policy and has the TLS library verify the chain against the CA file, as a node or hub would.

A refusal under the policy is `ScTlsFailure::Authentication` in Rust, and a hub counts it in `authentication_refusals` among its status outcomes. The command line and the TUI's doctor print a hint that names both policies and the fix, ML-DSA files on the peer, never a lower policy; Python raises `BacnetTransportError` whose message names both policies and what to check. A dial that ends with an alert before the hub sends any certificate names the key-exchange policy too, because a peer without an ML-DSA key and a peer without a hybrid group send the same alert, and that alert is not authenticated.

ML-DSA certificates and signatures are several kilobytes each, so a handshake carries more and the accepting end signs more slowly than with P-256. The TLS library takes one handshake message of just under 64 KiB, which a hub's chain of ML-DSA-87 certificates passes at about eight; the doctor names that failure. Read a connection's policy from the session report below (`authentication_policy()`), a hub's from `authentication_policy` in its status.

## Limit the certificates a peer presents

Each end also caps how many certificates the other may present in its handshake, its own included: 4 by default, room for a leaf and up to three issuing CAs, where a site chain is usually two or three. Set it from 1 to 16 with `--sc-peer-chain-limit` on the `bacnet` command line (`peer_chain_limit` in a TUI profile's `[sc]` table), `peer_chain_limit=` on Python's `ScHub` and `BACnetNode.sc`, `sc_peer_chain_limit=` on `BACnetClient` and `BACnetServer`, or `with_peer_chain_limit(ScPeerChainLimit)` on either Rust configuration. A longer chain is refused on its count before any certificate in it is checked, and no session is kept for it. A hub counts each refusal in `peer_chain_refusals` under its status outcomes; a node's failed dial names the count and the limit, and its report of the untrusted peer keeps only the first limit + 1 certificates. Only the refusing end learns the count: a node whose own chain a hub refuses finishes its TLS 1.3 handshake first, then reads a `certificate_unknown` alert, reported as `BadCertificate`, during the WebSocket upgrade, with no count and no limit, the same as any other refusal of its certificate. The setting counts certificates, not bytes: the TLS library already caps each handshake message just under 64 KiB. Each connection's [report](#read-what-a-connection-negotiated) keeps the limit it was made under, so a limit changed later does not change what an open connection reports.

## Check the hub's name, or pin its key

By default a node's hub dial also checks that the hub's certificate names the host in the hub URL: a DNS name for a host name, an IP address for an address. Annex AB.7.4 leaves name checks to the installation, so this goes past its default. A hub certificate without that name is refused with "hub certificate is for another host"; every other check has passed by then, and the error lists the names the certificate carries. `bacnet sc-check --connect` and the TUI's connection doctor list its DNS names and IP addresses beside their hint, bounded and escaped since no one has verified them. Reissue the certificate with the name, or dial a name it carries.

Where neither is possible, the hub name check can be turned off for hub dials only: `--sc-hub-name-check off` on the `bacnet` command line (`hub_name_check = "off"` in a TUI profile's `[sc]` table), `sc_hub_name_check="off"` on Python's `BACnetClient` and `BACnetServer` (`hub_name_check="off"` on `BACnetNode.sc`), or `with_hub_name_check(ScHubNameCheck::Off)` on Rust's `ScNodeTlsConfig`. Trust, dates, signatures and server authentication are still checked, direct connections keep their checks, and each hub connection logs a warning. With the check off and nothing else, any holder of a certificate from a trusted CA who can take the hub's address could pose as the hub, so pin the hub's key as well: `--sc-hub-key-pin` (`hub_key_pins` in a profile, `sc_hub_key_pins=` in Python, `hub_key_pins=` on `BACnetNode.sc`, `with_hub_key_pins` in Rust), up to 8 pins, each `spki-sha256:` and the SHA-256 of the hub certificate's public key. A pin is checked in addition to every other check, with the name check on or off, and a hub whose key matches none is refused with the key it presented.

Take the pin from the hub's certificate file, never from a dial that was refused:

```sh
bacnet sc-check --sc-cert hub-cert.pem --json
```

Each certificate in the report has its `spki_sha256`. With the check off or a pin set, hub dials resume no TLS session, so each one runs every check. The session report's `peer_name` and `key_pin` say what each connection learned, and the TUI's preview asks for `y` on "Hub name check off" and, without a pin, on "No key pin".

## Read what a connection negotiated

Every TLS connection carries a report, `ScTlsSession`, captured once when its handshake finishes. A node reads it from `ScTransport::tls_session()` (or `ScTlsPeerInfo::session()`); a hub lists one per registered client with `ScHub::sessions()`, and counts them in `hybrid_sessions` and `classical_sessions` of `ScHubStatus`. A direct listener lists one per accepted peer with `DirectListener::sessions()`. That list is Rust only, because Python, the CLI, the TUI and the MCP server host no direct listener.

| Field | What it tells you |
|---|---|
| `key_exchange()` and `key_exchange_kind()` | The group the handshake settled on, and whether it is hybrid or classical. This is what protects the recorded traffic. |
| `key_exchange_policy()` and `key_exchange_fips_fallback()` | This end's policy when the handshake ran, and whether it reads `ClassicalOnly` only because a configured `PreferHybrid` fell back: the TLS library's FIPS module cannot run ML-KEM on this CPU. |
| `authentication_policy()` | This end's [authentication policy](#require-ml-dsa-authentication) when the handshake ran. Under `MlDsaRequired` the TLS library verified every signature of the peer's chain, and its handshake signature, with ML-DSA. |
| `version()` and `cipher_suite()` | The protocol version and suite, by their registry names. |
| `handshake()` and `hello_retry()` | Full or resumed, and whether a full handshake took one more round trip because the first key share was for another group. A resumed handshake runs a new key exchange and does not say whether it retried. |
| `leaf()` and `leaf_authentication_kind()` | The key of the certificate that authenticated the peer and the algorithm its issuer signed it with, and which kind of leaf that makes: `LeafClassical`, `LeafPostQuantum` or `Unknown`. It is read from the leaf the peer presents, and the path above the leaf is not judged. |
| `presented()` and `presented_omitted()` | The other certificates the peer sent, **as presented, not verified**. |
| `peer_name()` and `key_pin()` | Whether the certificate named the dialled host (`matched`, or `not-matched` when accepted with the [hub name check](#check-the-hubs-name-or-pin-its-key) off), and whether a hub key pin matched (`none-set` or `matched`). |
| `peer_chain_limit()` | This end's [peer chain limit](#limit-the-certificates-a-peer-presents) when the connection was made. It is kept with the connection, so a configuration changed later does not change it. |
| `peer_signature_scheme()` | The scheme the peer signed its handshake with (its CertificateVerify), such as `ecdsa_secp256r1_sha256` or `mldsa65`, noted only after the TLS library verified that signature. A resumed connection carries no such signature: in Rust the value is `None`, and the decoded report the tools print and serialize reads `not-observed`. |

Three things keep the report honest:

- **Only the leaf is described, and only the leaf.** The TLS library returns the peer's certificates in the order the peer sent them, not the path it validated, so a peer can add certificates that were never used. The leaf is the one the verifier accepted; `leaf_authentication_kind()` reads it alone, and nothing in `presented()` changes it.
- **A post-quantum leaf is not post-quantum authentication.** `LeafPostQuantum` says the leaf's own key and the signature on the leaf are ML-DSA. It says nothing about the issuer's key or any certificate above it, and a classical link anywhere in that path can be forged by whoever breaks it. Judge the whole path from your own certificate authority's records, not from this value. An algorithm the stack has no name for, in the key or in the signature, reads `Unknown` and is never counted as classical.
- **The report is bounded; the TLS library's memory is a separate matter.** The report decodes the leaf and at most four more certificates, counts the rest, and keeps algorithm names instead of certificate bytes, so one report is under 1.5 KiB however long a list the peer sends. That is the size of the report only. The TLS library itself holds the list a client presented, up to its limit of 64 KiB for a certificate message, for as long as the connection lives, and holds it again in each resumption state kept in a hub's session cache. A certificate that does not decode shows as `unknown` and never fails the connection.

A hub also logs each registered client's group with its VMAC at debug level.

### See it from the command line, the terminal screen, an agent and Python

Each of these reads the same report, so a group, a suite or a policy is spelled the same way everywhere, but each shows it in its own form: the command line logs it as one line, and only with `-v`; the terminal screen shows it in the SC screen's views; an agent reads it as JSON under the report's field names, with a note; and Python returns it as a dict, `ScPeerInfo.tls` on a client and one per registered client from a hub's `sessions()`. Every form carries the policy, the group and its kind, the TLS version and suite, whether the handshake was full or resumed, and the leaf certificate's algorithms, and marks a key-exchange or authentication policy other than the default.

**Command line.** With `-v`, a one-shot command logs one line when its hub connection is made:

```sh
bacnet -v --sc --sc-key-exchange hybrid-required \
  --sc-url wss://hub.example.com/bacnet \
  --sc-ca site-ca.pem \
  --sc-cert node-cert.pem \
  --sc-key node-key.pem \
  --sc-vmac 22:01:02:03:04:05 \
  --sc-device-uuid 00112233-4455-6677-8899-aabbccddeeff \
  read 00:01:02:03:04:05 ai:1 pv
```

The line reads `SC: hub connection over TLS 1.3 · TLS_AES_256_GCM_SHA384 · X25519MLKEM768 (hybrid); full handshake, no HelloRetryRequest; policy hybrid-required [!] ...; authentication any-supported; chain 4 certificates at most from the peer, the limit at connection time; signature ecdsa_secp256r1_sha256, the peer's handshake signature; leaf ECDSA P-256, signed with ecdsa-with-SHA256 (leaf only; the path above it is not judged)`. A dial the policy refuses fails with the typed cause and a hint that says what to check.

**Terminal screen.** The SC screen's **Hub connection** view leads with the same facts (TLS, Handshake, Policy, Chain, Identity, Signature, Leaf, and Auth under Policy when the authentication policy is not the default), above the certificates the hub sent. The connection view shows the profile's policies before the dial, and the connection doctor explains a refusal. See [the SC screen](/rusty-bacnet/tui/bacnet-sc/#the-sc-screen).

**An agent (MCP).** On a BACnet/SC profile the `bacnet://session` resource has a `transport_security` object:

```json
{
  "transport": "BACnet/SC",
  "connected": true,
  "hub": "primary",
  "key_exchange_policy": "prefer-hybrid",
  "key_exchange_policy_note": null,
  "authentication_policy": "any-supported",
  "authentication_policy_note": null,
  "tls": {
    "side": "dialled",
    "key_exchange_policy": "prefer-hybrid",
    "key_exchange_policy_note": null,
    "key_exchange_fips_fallback": false,
    "authentication_policy": "any-supported",
    "authentication_policy_note": null,
    "key_exchange_group": "X25519MLKEM768",
    "key_exchange_kind": "hybrid",
    "tls_version": "TLS 1.3",
    "cipher_suite": "TLS_AES_256_GCM_SHA384",
    "handshake": "full",
    "hello_retry": false,
    "leaf": { "public_key": "ECDSA P-256", "signature": "ecdsa-with-SHA256" },
    "leaf_authentication": "leaf-classical",
    "presented": [],
    "presented_omitted": 0,
    "peer_name": "matched",
    "key_pin": "none-set",
    "peer_chain_limit": 4,
    "peer_signature_scheme": "ecdsa_secp256r1_sha256"
  },
  "note": "Only tls.leaf describes authentication, and only the leaf certificate. The policy is set in the profile; a failed handshake is never by itself a reason to lower it."
}
```

Both policies are the profile's; an agent can read them and cannot change them.

**Python.** `ScPeerInfo.tls` is that `tls` object as a dict, and a hub lists one per client:

```python
import asyncio

from rusty_bacnet import BACnetClient, ScHub


async def main() -> None:
    hub = ScHub("127.0.0.1:0", "hub-cert.pem", "hub-key.pem", bytes.fromhex("020000000001"),
                "site-ca.pem", device_uuid=bytes.fromhex("9a21f1641a15454d9ed7e3a2710d7001"),
                key_exchange="prefer-hybrid", authentication="any-supported")
    await hub.start()
    client = BACnetClient(
        transport="sc", sc_hub=await hub.url(), sc_vmac=bytes.fromhex("220102030405"),
        sc_device_uuid=bytes.fromhex("00112233445566778899aabbccddeeff"),
        sc_ca_cert="site-ca.pem", sc_client_cert="node-cert.pem",
        sc_client_key="node-key.pem", sc_key_exchange="prefer-hybrid",
        sc_authentication="any-supported")
    async with client:
        peer = await client.sc_peer_info()
        if peer is not None:
            print(peer.key_exchange_group, peer.key_exchange_kind, peer.tls["cipher_suite"])
            print(peer.authentication_policy)
        status = await hub.status()
        print(status["key_exchange_policy"], status["hybrid_sessions"], status["classical_sessions"])
        print(status["authentication_policy"], status["outcomes"]["authentication_refusals"])
        for session in await hub.sessions():
            print(session["vmac"], session["tls"]["key_exchange_group"])
    await hub.stop()


asyncio.run(main())
```

A dial that this end's policy refuses raises `BacnetTransportError` with `sc_key_exchange_failure` set (a dict: `kind`, `policy`, `negotiated`, `detail`, `hint`); a refused reconnect carries the same dict as `ScEvent.key_exchange_failure`. A dial refused because the hub presented more certificates than this end's limit has `sc_peer_chain_refusal` set instead (a dict: `presented`, `limit`), and a refused reconnect carries it as `ScEvent.peer_chain_refusal`. A BACnet/SC `BACnetServer` reads its own hub connection with the same `sc_peer_info()`, and a `BACnetNode`'s client and server both read the node's.

**Rust.** `bacnet_ops::Client::sc_link()` returns the decoded report (`bacnet_ops::sc_report::ScLinkReport`) that the tools above print; `ScTransport::tls_session()` gives the typed `ScTlsSession` under it.

## Diagnose the stage that failed

| Stage | Useful check |
|---|---|
| Local configuration | CA/certificate/key file readability and PEM validity, matching key, required UUID and VMAC |
| TLS connection | URL, hostname, certificate validity and issuer trust; operational credentials on both peers; the [key-exchange policy](#choose-the-key-exchange-policy) and the [authentication policy](#require-ml-dsa-authentication) on both ends |
| SC Connect | Nonzero peer UUID and nonzero advertised limits; hub admission/replacement policy |
| BACnet request | Remote VMAC, requested object/property, request limits and response/error |
| Shutdown | Await the owning client/server/session cleanup; separately stop and join any caller-owned direct listener |

Zero-limit rejection is a bounded local policy, not a claim that all positive limit combinations satisfy the full Standard. TLS 1.3 and explicit node credentials are local policy; successful connection does not prove that an arbitrary remote hub requested and verified the node certificate.

## Know who can replace a direct connection

A node keeps one direct connection per peer device UUID and per VMAC, whether the peer dialed in or the node dialed out. Both values are the peer's own claims. So a new connection that claims the device UUID of an established one takes its place only when it presents the same certificate: the same leaf certificate, compared by its SHA-256 fingerprint, which is the `ScPrincipal` a server policy sees. A restarted node therefore gets its connection back at once, under its old VMAC or a new one. The rule is always on and has no setting.

Any other certificate is refused, also one the same CA issued. The refused peer reads the answer a duplicate VMAC gets, a BVLC-Result NAK with error class COMMUNICATION and error code NODE_DUPLICATE_VMAC, and then a close with status 1000. The established connection keeps running, and a listener logs a throttled warning. A claim on an established VMAC under a different device UUID is refused in the same way, whatever certificate makes it.

Plan for three consequences:

- **A renewed certificate may have to wait.** A renewed certificate has a new fingerprint, even when it keeps its key pair. If the node's old connection ended in order, the renewed certificate connects at once. If it didn't, after a power loss for example, the peer still holds the old connection and refuses the renewed certificate until it drops the dead one. A listener drops it once the idle bound has passed since the last frame the old connection sent, 360 seconds by default (see above), whether or not the listener is still sending to it. A dialing peer drops it when its heartbeat goes unanswered, within its heartbeat timeout of the last frame received (60 seconds by default). Keep retrying. Until then the node's requests to that peer travel through the hub.
- **Use one certificate for dialing and accepting.** A node that presents one certificate when it dials and another when it accepts looks like two holders: its peer refuses the node's incoming connection for as long as the peer's own connection to the node is up.
- **The first holder keeps a free device UUID.** The rule protects an established connection. It doesn't tie a device UUID to a certificate. While a peer has no direct connection with a node, any holder of a certificate that peer trusts can connect to it under the node's device UUID, and keeps that UUID for as long as it stays connected. Until then the node gets no direct connection with the peer in either direction: its own connection is refused, and so is the one the peer dials to it. The node's traffic still travels through the hub, with one exception: a first holder that also claims the node's VMAC receives what the peer sends directly to that VMAC. A free VMAC went to the first claim before this rule too. Issue node certificates only to devices you trust that far. A setting that ties a device UUID to one certificate on a direct listener, as the hub can, is planned.

A connection a Rust application dials through `with_custom_direct_dialer` shows the stack no certificate. Such connections replace only each other, as before, and never a connection that has a certificate, nor the reverse.

## Renew a device's certificates

A device that claims protocol revision 24 keeps its BACnet/SC port's certificates in File objects that a peer may write, but only where the device's `sc_port_change` policy allows it: by default it refuses every write ([Restrict who can change a device](/rusty-bacnet/integrate/security/)). `bacnet sc-cert` takes the steps one command at a time, each on a [profile](/rusty-bacnet/tui/profiles/), with `--allow-write`, and at a terminal, where it goes once the device instance is typed:

```sh
bacnet --allow-write sc-cert stage --profile site 1201 2 operational device.pem
bacnet --allow-write sc-cert stage --profile site 1201 2 issuer-2 new-ca.pem
bacnet --allow-write sc-cert validate --profile site 1201 2
bacnet --allow-write sc-cert activate --profile site 1201 2 --password
```

- **stage** refuses a file that isn't one PEM certificate of the slot's kind (a CA for `issuer-1` and `issuer-2`, not a CA for `operational`) before anything is sent. It also sends nothing when the certificate can't go to the device in one request, or in segments the device takes. It then empties the File and writes the certificate whole. If the device refuses the second write with an error or a reject, the File is empty. If either write isn't confirmed, as with no answer or an abort, the File may be empty. The command says which; stage the certificate again.
- **validate** asks the device to check what is pending and prints its verdict. A verdict that can't be read afterwards is an error.
- **activate** reinitializes the device with ACTIVATE_CHANGES, and needs a profile with `dangerous = true`. It reads the port's Changes_Pending first and sends nothing, the password included, when nothing is pending. The device's BACnet/SC connections start again under the new certificates. If those don't work, the device can't be reached that way, and nothing here undoes it. When the profile reaches the device through a hub, or the device is on another network, each step warns of this before it asks.

The device's password goes with `--password` and no value: it is read from `BACNET_PASSWORD`, or typed at a prompt that doesn't echo it. `activate` refuses `--password-stdin`, as the step is confirmed at the terminal. Stage one certificate a File at a time: two stages to one File at once can mix their writes.

Each step is recorded in the profile's audit log as `sending` before its first write, and isn't sent when that record can't be written; its outcome follows. No step goes in the ledger, as none can be reverted. An MCP agent can't take these steps. In Rust, `bacnet_ops::Device` has them as `stage_sc_certificate`, `validate_sc_port` and `activate_changes`, after `sc_port` finds the port's Files.

**Python.** A `Device` has the same steps under the same names, each a call of its own:

```python
# Renew a device's BACnet/SC certificates: each step is its own call.
import asyncio
import os
from pathlib import Path

from rusty_bacnet import BACnetClient


async def main() -> None:
    client = BACnetClient(
        transport="sc", sc_hub="wss://hub.example:4443", sc_vmac=bytes.fromhex("220102030499"),
        sc_device_uuid=bytes.fromhex("00112233445566778899aabbccddeeff"),
        sc_ca_cert="site-ca.pem", sc_client_cert="tool-cert.pem", sc_client_key="tool-key.pem")
    async with client:
        device = await client.device("22:01:02:03:04:05")
        files = await device.sc_port("network-port:2")
        await device.stage_sc_certificate(files, "operational", Path("device.pem").read_bytes())
        await device.stage_sc_certificate(files, "issuer-2", Path("new-ca.pem").read_bytes())
        validation = await device.validate_sc_port(files.port)
        print(validation.verdict)
        if validation.verdict.passed:
            await device.activate_changes(password=os.environ["BACNET_PASSWORD"])


asyncio.run(main())
```

A stage's faults are exceptions whose class says what the File holds: `BacnetFileEmptiedError` when the device refused the certificate after emptying it, and `BacnetFileMayBeEmptyError` when a write wasn't confirmed, its `emptied` saying whether the File was. A call cancelled by a task's `cancel()` or by `asyncio.wait_for` raises `CancelledError` or `TimeoutError` instead, and what it sent may still take effect: read the port again with `sc_port`, then stage again, validate again, or, after an activation, wait for the device to come back. The password is stored on no object and is in no message or log line; the binding clears its own copy when the call ends, but the copies the request makes while it is sent are ordinary memory. A server changes its own port with `stage_sc_certificate`, `validate_sc_port` and `activate_sc_port`, without a peer's policy or password ([the Python reference](/rusty-bacnet/reference/python/server/)).

## Keep transport identity separate from operation authority

A successful TLS connection authenticates a peer; it doesn't authorize a write or a control request. Decide that in the server's policy: [Restrict who can change a device](/rusty-bacnet/integrate/security/) covers which requests carry a verified certificate principal (direct connections only, not hub-relayed or routed ones), the hub admission and rate limits, and what Python exposes. The server's per-peer request limits and its password throttle count a direct peer by that same verified certificate, not by its VMAC, so direct peers that present one certificate share one quota; give each node its own certificate. Outgoing client transactions retain their documented correlation/routing rules, not a universal same-leaf continuity guarantee.

Passive Number replies, including replies to direct queries, use the Hub broadcast path. These controls do not add configured SC Network Port authority or control-origin authorization.

## Validate the whole path

Check the package/build feature, hub URL and port, certificate chain and validity, hostname, local VMAC/UUID, hub acceptance, and remote target identity. After joining the hub, perform a bounded read against a known object. Record sanitized failure stages; never attach a private key to an issue.

These instructions explain configuration boundaries. They are not a certificate-authority operating procedure or a BACnet/SC certification claim.

## Sources and release scope

These instructions target **v0.16.0**. Source review is not a claim of hardware qualification.

[CLI SC transport](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/CLI.md#transport-variants) · [CLI flags](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/crates/bacnet-cli/src/args.rs) · [Python credentials](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/python-api.md#required-operational-credentials) · [SC example](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/examples/python/sc_secure_connect.py).

## Next steps

[SC Rust contracts](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/rust-api.md#bacnetsc-client-transport) · [Post-quantum key exchange](/rusty-bacnet/connect/post-quantum/) · [Shared endpoints](/rusty-bacnet/integrate/shared-endpoints/) · [Transport evidence](/rusty-bacnet/reference/transports/) · [Network Number controls](/rusty-bacnet/integrate/network-ports/)
