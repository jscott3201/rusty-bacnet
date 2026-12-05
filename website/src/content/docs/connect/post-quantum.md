---
title: "Post-quantum key exchange on BACnet/SC"
description: "What protects a BACnet/SC connection, what a future quantum computer could and could not break, and what the hybrid key exchange changes."
---

:::note[On `dev` after the release]
This page describes the `dev` branch as of December 2026. The hybrid-first key exchange, the key-exchange and authentication policies and the session report are new on `dev` and ship in the next release; the released crates, wheel and executables don't have them. Two peers on the release, built with the project's default features, list their one hybrid group last and so settle on a classical group.
:::

This page explains the cryptography under BACnet/SC for a reader who is not a cryptographer: what protects a connection, what a large quantum computer would change, and what this stack does about it. To set the policy or read what a connection negotiated, go to [Configure BACnet/SC](/rusty-bacnet/connect/bacnet-sc/#choose-the-key-exchange-policy).

## What protects a BACnet/SC connection

BACnet/SC (Annex AB) carries BACnet messages over a WebSocket inside a TLS 1.3 connection. Three things protect that connection:

- **Mutual authentication.** Each end presents a certificate issued by a certificate authority (CA) that the site configures, and proves it holds the certificate's private key by signing the handshake. Each end checks the other's certificate.
- **Key exchange.** The two ends agree on fresh secret keys for this one connection without ever sending the keys.
- **Encryption with integrity checks.** Those keys encrypt every message and reveal any change made to it on the way.

Annex AB.7.4, as addendum cd amends it, has every device support one TLS 1.3 profile: the cipher suite TLS_AES_128_GCM_SHA256, ECDSA signatures on the P-256 curve (ecdsa_secp256r1_sha256) and key exchange on the same curve (secp256r1). Anything beyond that profile is the implementer's choice, which the device's PICS lists. So any two devices have at least that profile in common. The profile has no post-quantum algorithm in it.

## What a quantum computer would change

A large enough quantum computer would break the public-key mathematics in that profile: the elliptic-curve key exchange and the ECDSA signatures, and RSA as well. That has two different consequences.

- **Recorded traffic could be read later.** Someone who records a BACnet/SC session today, and later has such a computer, could work out that session's keys from the recorded key exchange and decrypt the whole recording. That is why the key exchange matters now, before the computer exists. Much building data loses its value quickly, but not all of it: device passwords sent with ReinitializeDevice or DeviceCommunicationControl, for example, or patterns of occupancy or access at a sensitive site.
- **Signatures could be forged from then on.** The same computer could forge certificates and handshake signatures, and so pose as a hub or a node, in connections made once it exists. A recording does not help with this: authentication is checked while a connection is made, so an attacker who could not forge a signature then gains nothing from forging it later.

What such a computer would not do:

- **Read a recorded session whose key exchange was hybrid**, unless ML-KEM, the post-quantum half, is broken too.
- **Break the symmetric encryption** that carries the traffic once the keys are agreed. NIST's guidance is that AES with 128-, 192- or 256-bit keys stays usable against quantum attacks, and two peers of this stack choose AES with 256-bit keys.

## What this stack does

- **Hybrid key exchange first, by default.** Nodes and hubs offer two hybrid groups first, X25519MLKEM768 and then SecP256r1MLKEM768, with the classical groups x25519, secp256r1 and secp384r1 after them. A hybrid group runs a classical elliptic-curve exchange and ML-KEM-768 side by side and derives the session keys from both results. ML-KEM is NIST's post-quantum key-encapsulation standard, FIPS 203. The keys stay private unless both halves are broken: a quantum computer still faces ML-KEM, and a flaw found later in ML-KEM, a young algorithm, still leaves the elliptic-curve half.
- **A hub or direct listener of this stack ends on the hybrid.** When a node offers a hybrid anywhere in its list, a hub or direct-connection listener of this stack completes the handshake on the hybrid, even if the node listed a classical group first.
- **Authentication stays classical by default.** Certificates and their signatures are unchanged: ECDSA P-256 in the required profile, or whatever classical key type the site's CA issues. Under the default authentication policy nothing in this stack is a statement of post-quantum authentication: someone able to forge those signatures while a connection is made can still sit in the middle of that connection under any key-exchange policy. A site whose every peer can verify ML-DSA certificates (FIPS 204) can opt in to the `ml-dsa-required` authentication policy, which signs with and verifies ML-DSA alone and refuses every other peer; [Configure BACnet/SC](/rusty-bacnet/connect/bacnet-sc/#require-ml-dsa-authentication) says what it needs. A site that needs P-384 or RSA-3072 certificates, no more post-quantum than P-256, has OpenSSL recipes in the `sc-check` note linked [below](#what-is-implemented-and-against-what).
- **No fallback after a failure.** The stack never lowers its policy after a failed handshake. Reconnects, failover and redials keep the policy that was set. The one case where the stack lowers a policy is the FIPS guard [below](#the-libraries-underneath-and-fips), and it does so once, when the TLS configuration is built, before any peer is involved.

### When a connection still ends classical

The default, `prefer-hybrid`, is a preference. A connection under it still ends on a classical group when:

- the peer offers or accepts no hybrid group;
- the other end is a hub or listener from another vendor, which picks a group by its own order and may choose a classical one even when both ends support a hybrid;
- the FIPS guard set the policy to classical-only when the configuration was built.

To see what a site actually got, read the session report and a hub's counts of hybrid and classical sessions ([below](#see-what-a-connection-negotiated)).

## Choose a policy

Three policies cover every case. The [BACnet/SC guide](/rusty-bacnet/connect/bacnet-sc/#choose-the-key-exchange-policy) has the table, the setting's name on each surface and what to know before changing it.

- **`prefer-hybrid`**, the default. Keep it.
- **`classical-only`** turns the protection of recorded traffic off. Set it only for a hub, peer or middlebox confirmed to mishandle the larger first message (below), only on the node that dials it, and remove it once that is fixed.
- **`hybrid-required`** refuses every peer without a hybrid group. It suits a site where every peer is known to offer one. It narrows the standard's required profile, which includes plain secp256r1, so a device under it no longer connects to a peer that supports only the profile.

A failed handshake is never by itself a reason to lower the policy. The messages that end a handshake this early are not authenticated, so any station on the network path can send one. If a failure led anyone, software or operator, to fall back to classical key exchange, that station would have won a downgrade it cannot force otherwise: TLS 1.3 ties the session keys to the exact messages each end sent, so removing the hybrid from an offer makes the handshake fail, and finishing it as a classical session instead would take forging the peer's signature at that moment.

## Devices that support only the required profile

- **They connect if they handle a HelloRetryRequest.** A node of this stack sends its first key shares for X25519MLKEM768 and x25519. A peer that has only secp256r1 answers with a HelloRetryRequest that asks for a secp256r1 share, and the handshake then finishes on secp256r1 one round trip later. TLS 1.3 requires every implementation to handle that exchange, but this stack has been tested against rustls peers only, not against embedded TLS stacks. A profile-only node that dials a hub of this stack needs no retry. Either way the session is classical, and the reports below say so.
- **The first message is larger.** With a hybrid key share a node's first TLS message is about 1,500 bytes instead of under 400 bytes, so it can span two TCP segments. Some older TLS stacks and inspecting middleboxes mishandle a first message that size; that, once confirmed, is what `classical-only` is for.

## The libraries underneath, and FIPS

- **No hand-built cryptography.** TLS comes from rustls with the aws-lc-rs provider, which is built on AWS-LC. The stack chooses which of the library's groups and cipher suites to list and in which order, and reads back what a handshake negotiated. The implementation note [below](#what-is-implemented-and-against-what) names the versions.
- **FIPS.** The project ships no FIPS build and claims none. A build that turns on the TLS library's FIPS module keeps only the groups and suites the library calls FIPS-approved. The library counts ML-KEM as approved while the module's validation of it is pending, so both hybrids stay. That module's ML-KEM would stop the process on an x86-64 processor that has AVX2 but not BMI2, so on such a processor the FIPS guard sets `prefer-hybrid` to classical-only, with a warning, when the configuration is built, and refuses `hybrid-required`. The configuration, the hub status and the session report show the fall-back. A FIPS build refuses `ml-dsa-required` too.

## See what a connection negotiated

A node keeps a report of what its hub connection negotiated, and a hub keeps one for each client it registers: the key-exchange group and whether it is hybrid or classical, the key-exchange and authentication policies, the TLS version and cipher suite, and the algorithms of the peer's leaf certificate. A direct-connection listener keeps one for each peer it accepts, which only Rust shows, because the other surfaces host no direct listener.

- **Command line**: a one-shot command with `-v` logs it once the hub connection is made.
- **Terminal UI**: the SC screen's [Hub connection](/rusty-bacnet/tui/bacnet-sc/#hub-connection) view.
- **An agent over MCP**: `transport_security` in the `bacnet://session` resource.
- **Python**: `ScPeerInfo.tls` on a client; `sessions()` and the counts of hybrid and classical sessions in `status()` on an `ScHub`.
- **Rust**: `ScTransport::tls_session()` on a node; `ScHub::sessions()` and the `hybrid_sessions` and `classical_sessions` counts of `ScHubStatus` on a hub; `DirectListener::sessions()` on a direct listener.
- **The PICS**: a BACnet/SC TLS section for each role lists the key exchanges, signature schemes and cipher suites beyond the required profile, and both policies; see [Generate a PICS](/rusty-bacnet/integrate/pics/#read-the-output).

The report describes the leaf certificate only, and the [BACnet/SC guide](/rusty-bacnet/connect/bacnet-sc/#read-what-a-connection-negotiated) explains why it reads no further.

## What is implemented, and against what

:::note[On `dev` after the release]
The [implementation note](https://github.com/jscott3201/rusty-bacnet/blob/dev/docs/sc-post-quantum.md), dated 2026-12-04, records what this stack implements and against which documents: Annex AB.7.4 with addendum cd, TLS 1.3 (RFC 8446), ML-KEM (FIPS 203), the two hybrid groups as RFC 10024 defines them, and ML-DSA (FIPS 204), which the TLS library verifies beside the classical algorithms by default and which the opt-in `ml-dsa-required` policy requires. It also lists the library versions, what is not done and what has not been tested. The [`sc-check` note](https://github.com/jscott3201/rusty-bacnet/blob/dev/docs/sc-check.md#a-lab-pki-with-openssl) has OpenSSL recipes for a P-256 site, for [P-384 and RSA-3072 sites](https://github.com/jscott3201/rusty-bacnet/blob/dev/docs/sc-check.md#p-384-and-rsa-3072-sites) and for [an ML-DSA site](https://github.com/jscott3201/rusty-bacnet/blob/dev/docs/sc-check.md#an-ml-dsa-site).
:::

## Next steps

[Configure BACnet/SC](/rusty-bacnet/connect/bacnet-sc/) · [Diagnose BACnet/SC in the terminal UI](/rusty-bacnet/tui/bacnet-sc/) · [Generate a PICS](/rusty-bacnet/integrate/pics/) · [Restrict who can change a device](/rusty-bacnet/integrate/security/)
