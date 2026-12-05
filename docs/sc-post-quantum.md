# BACnet/SC post-quantum key exchange: implementation note

**As of 2026-12-04**, on `dev` after #2880, #2885 and #2886 (issue #2871)
and the change for #2887.
All of it ships in the next release. Release 0.15.0 has no key-exchange
policy, session report or PICS TLS section, and, built with the project's
default features, lists its one hybrid group last, so two 0.15.0 peers
settle on a classical group. When a later change moves a fact below, it updates this
note and its date; the file's history keeps what was true before.

This note records what the stack implements, against which published
standards and drafts, and with which libraries. The plain-language account,
what a quantum computer could and could not do to a BACnet/SC site, is on the
website: [post-quantum key exchange on BACnet/SC](https://jscott3201.github.io/rusty-bacnet/connect/post-quantum/).
Settings and the session report are in
[Configure BACnet/SC](https://jscott3201.github.io/rusty-bacnet/connect/bacnet-sc/#choose-the-key-exchange-policy),
the Rust contracts in [the Rust API](rust-api.md#bacnetsc-client-transport),
the Python ones in [the Python API](python-api.md#sc-key-exchange) and the
command-line flag in [the CLI reference](CLI.md#global-options).

## Standards and drafts

Each row names its source; the IETF statuses are as the datatracker showed
them on 2026-12-03, and the NIST FAQ was read again on 2026-12-04.

| Document | Status | Used here |
|---|---|---|
| ASHRAE 135-2020 Annex AB.7.4, as addendum cd (approved 2021-08-31, revision 23) amends it | Published | TLS 1.3, mutual certificate authentication and one required profile: the suite TLS_AES_128_GCM_SHA256, signatures with ecdsa_secp256r1_sha256 and key exchange on secp256r1. Anything more is a local matter that the PICS declares (addendum cd's Annex A entries). Every policy but `HybridRequired` keeps the whole profile. |
| [RFC 8446](https://datatracker.ietf.org/doc/rfc8446/), TLS 1.3 | Published | The protocol. TLS 1.2 is neither offered nor accepted, and the library crates no longer compile it in. |
| [FIPS 203](https://csrc.nist.gov/pubs/fips/203/final), ML-KEM (NIST, August 2024) | Final | ML-KEM-768, as one half of each hybrid group. Never alone. |
| [RFC 10024](https://datatracker.ietf.org/doc/rfc10024/), hybrid ECDHE-MLKEM key agreement for TLS 1.3 (August 2026, Proposed Standard; it was draft-ietf-tls-ecdhe-mlkem) | Published | Defines the two hybrid groups offered: X25519MLKEM768 (code point 4588, 0x11EC) and SecP256r1MLKEM768 (4587, 0x11EB). Its third group, SecP384r1MLKEM1024 (0x11ED), is not offered. |
| [draft-ietf-tls-mlkem](https://datatracker.ietf.org/doc/draft-ietf-tls-mlkem/) (ML-KEM alone as a TLS group) | In the RFC Editor's queue | Not used: no group offers ML-KEM without an elliptic-curve half. |
| [FIPS 204](https://csrc.nist.gov/pubs/fips/204/final), ML-DSA (NIST, August 2024) | Final | Verified by default along with every classical algorithm of the TLS library. The opt-in `ml-dsa-required` authentication policy verifies ML-DSA-65 and ML-DSA-87 alone ([ML-DSA authentication](#ml-dsa-authentication), #2872). |
| [draft-ietf-tls-mldsa](https://datatracker.ietf.org/doc/draft-ietf-tls-mldsa/) (ML-DSA signature schemes in TLS 1.3) | In the RFC Editor's queue | The code points the TLS library uses for ML-DSA in a handshake: `mldsa65` and `mldsa87` are the only two an `ml-dsa-required` end offers or asks for. |
| [NIST SP 800-56C Rev. 2](https://csrc.nist.gov/pubs/sp/800/56/c/r2/final), key derivation | Final | Only through the TLS library's FIPS rule for hybrids ([FIPS](#fips)). |
| [IANA TLS parameters](https://www.iana.org/assignments/tls-parameters/tls-parameters.xhtml): Supported Groups, SignatureScheme and Cipher Suites | Live registries | The names every surface prints (`X25519MLKEM768`, `secp256r1`, `TLS_AES_256_GCM_SHA384` and so on). |
| [NIST's post-quantum FAQ](https://csrc.nist.gov/projects/post-quantum-cryptography/faqs), on AES key lengths | Checked 2026-12-04 | The basis for saying the symmetric suites stay usable: NIST says AES with 128-, 192- or 256-bit keys remains usable, absent new weaknesses. |

## Libraries

No cryptography is written in this repository. The stack chooses which of
the TLS library's own groups and suites go into its lists, and in which
order, and reads back what a handshake negotiated. Versions are those in
`Cargo.lock` on the date above:

| Crate | Version | Role |
|---|---|---|
| rustls | 0.23.47 | TLS 1.3, with default features off and `aws_lc_rs`, `logging`, `std` on |
| aws-lc-rs | 1.19.0 | The cryptographic provider: X25519, P-256, P-384, ML-KEM-768, AES-GCM, ChaCha20-Poly1305, signatures. `bacnet-transport` requires 1.19 or later |
| aws-lc-sys | 0.47.0 | AWS-LC 5.12.0 underneath aws-lc-rs |
| tokio-rustls | 0.26.6 | The async handshake, and the hub's look at the ClientHello before it picks a configuration; built without TLS 1.2 |
| rustls-webpki | 0.103.17 | Certificate path validation |
| x509-parser | 0.18.1 | Decodes certificates for the session report, and runs the advisory direct-signing check of the `sc-check` lint; it plays no part in whether a connection is trusted |
| tokio-tungstenite | 0.30.0 | The WebSocket over the TLS stream |

aws-lc-rs 1.19 carries AWS-LC's fix for ML-KEM on x86-64 processors that
have AVX2 but not BMI2, where older versions stopped the process with an
illegal instruction when a peer chose X25519MLKEM768 (see the Security entry
in the changelog). The FIPS module of AWS-LC (aws-lc-fips-sys, up to 0.14.4)
does not have the fix yet; see [FIPS](#fips).

The provider is built in one place,
[`sc_tls/key_exchange.rs`](../crates/bacnet-transport/src/sc_tls/key_exchange.rs),
and the policy and group types in
[`sc/key_exchange.rs`](../crates/bacnet-transport/src/sc/key_exchange.rs).
The lists are spelled out instead of taken from the library's defaults,
because those defaults change with the features any crate in a build turns
on. The first file lists what to recheck on a rustls or aws-lc upgrade.

## What is implemented

**Groups, by policy.** The same lists for a node (as client and as direct
listener) and a hub. The node sends a key share for the first group, and an
x25519 share beside it when x25519 is also listed.

| Policy | Groups offered and accepted, in order | Key shares in the first ClientHello |
|---|---|---|
| `prefer-hybrid` (default) | X25519MLKEM768, SecP256r1MLKEM768, x25519, secp256r1, secp384r1 | X25519MLKEM768 and x25519 |
| `classical-only` | x25519, secp256r1, secp384r1 | x25519 |
| `hybrid-required` | X25519MLKEM768, SecP256r1MLKEM768 | X25519MLKEM768 |

**Cipher suites.** TLS_AES_256_GCM_SHA384, TLS_AES_128_GCM_SHA256 and
TLS_CHACHA20_POLY1305_SHA256, in that order, under every policy. Two peers of
this stack settle on TLS_AES_256_GCM_SHA384.

**First flight.** With a hybrid share the node's ClientHello is about 1,500
bytes (a test pins it between 1,400 and 1,700), against under 400 bytes for
`classical-only`.

**The hub's and the direct listener's choice.** A rustls server takes the
first group in the client's order that it supports. Under `prefer-hybrid` a
hub therefore reads the ClientHello first and, when it names either hybrid,
completes the handshake with a configuration that lists only the hybrids.
The client ends on a hybrid even when it listed a classical group first, at
the cost of one extra round trip when it sent no hybrid key share. A direct
listener makes the same choice through the same code (#2887).

**A preference, not a guarantee.** Under `prefer-hybrid` a connection still
ends on a classical group when the peer offers no hybrid, when the other end
is a hub or listener from another vendor that picks by its own order, or
when the FIPS guard lowered the policy as the configuration was built. The session report and the hub's
`hybrid_sessions` and `classical_sessions` counts show what each connection
got.

**Peers with only the required profile.** A node's first key shares are
X25519MLKEM768 and x25519, so a peer with only secp256r1 answers with a
HelloRetryRequest and the handshake finishes on secp256r1 one round trip
later. Such a peer connects only if it handles that retry. TLS 1.3 requires
it, but this has been tested against rustls peers only (see
[What is not tested](#what-is-not-tested)). A profile-only node that dials a
hub of this stack sends a secp256r1 share and needs no retry.

**No fallback after a failure.** Nothing in the stack lowers a policy after
a failed handshake. Reconnects, failover and redials keep the configured
policy. The one lowering is the FIPS guard below, which runs once, when the
TLS configuration is built, before any peer is involved. A refusal is
`ScTlsFailure::KeyExchange(ScKeyExchangeFailure)`. The hints the CLI, the
TUI and Python print with it say that its apparent cause can be forged by a
station on the path, since the messages that end a handshake this early are
not authenticated, and they never suggest a lower policy. After each
handshake the stack checks the negotiated group against the policy, as a
backstop behind the library's own negotiation.

**Warnings and status.** A node, hub or direct listener started under
`classical-only` or `hybrid-required` logs one warning. `ScLinkStatus`
carries a node's policy and group, `ScHubStatus` the hub's policy, the
FIPS fall-back flag, counts of hybrid and classical sessions and of
key-exchange refusals.

**Session report.** `ScTlsSession`, captured once per handshake: side,
policy, FIPS fall-back, full or resumed, HelloRetryRequest (on a full
handshake), version, suite, group and its kind, the leaf certificate's key
and signature algorithms, and up to four further certificates labelled as
presented and not verified. A node reads its hub link's report, and a hub
lists one per registered client (`ScHub::sessions()`). A direct listener
lists one per accepted peer (`DirectListener::sessions()`, #2887), in Rust
only, since no other surface hosts a direct listener. The CLI (with `-v`), the TUI's SC screen, MCP's `bacnet://session` and Python
show the same report, with one spelling for each group, suite and policy.

**PICS.** A BACnet/SC TLS section per role (node, hub), read back from the
built TLS configuration: whether the required profile is offered and
verified, whether this device's own key signs with the profile's scheme, the
additional suites, signature schemes and key exchanges by IANA name, the
TLS versions beyond 1.3 (none), the key-exchange policy, with a sentence for
a non-default one, and the authentication policy: under `ml-dsa-required` the
section says the device signs with and verifies ML-DSA alone, and under the
default that it verifies ML-DSA beside the classical schemes and so claims no
post-quantum authentication.

## ML-DSA authentication

Opt-in (#2872). `ScAuthenticationPolicy::MlDsaRequired`
(`ml-dsa-required`) on a node or hub TLS configuration cuts the TLS
library's own verification lists down to its ML-DSA-65 and ML-DSA-87
entries, so that end offers and asks for those two signature schemes alone
and verifies no certificate signed with anything else. The default,
`any-supported`, is unchanged and already verifies ML-DSA beside the
classical algorithms.

**For operators.** This mode does not interoperate with other vendors'
devices: the required profile's one signature is ECDSA on P-256, and a
device that implements only that profile is refused. It is never a default.
Use it only on a site where every BACnet/SC device verifies ML-DSA. It
needs `hybrid-required` set first (a party able to forge classical
signatures during a handshake can break a classical key exchange too, so
any other pairing is refused), a CA bundle, chain and key that are all
ML-DSA-65 or ML-DSA-87 (ML-DSA-44 is refused), and a TLS library outside
FIPS mode. Each of these is refused with a typed error when the policy is
set; nothing falls back to the default.

**Changing a site over.** Under the default policy, put the old CA and the
ML-DSA CA in one bundle, reissue every device's certificate, then remove
the old CA and set the policy. While both issuers are trusted a classical
certificate is still accepted, so that window should be short, and the
policy refuses to be set while the old CA is still in the bundle. The same
check runs at every start: once the policy is set, a CA file put back with
the old CA in it makes start-up fail with that error, and does not reopen
the window.

**Refusals.** `ScTlsFailure::Authentication(ScAuthenticationFailure)` names
the policy. A dial that ends with an alert before any server certificate
names the key-exchange policy too, because a peer without an ML-DSA key and
a peer without a hybrid group send the same alert, and that alert is not
authenticated. A hub counts `authentication_refusals`. After every
handshake, resumed ones included, the stack checks the peer's leaf key
against the policy, as a backstop behind the library's own verification.

**Where it is set and shown.** In Rust,
`with_authentication_policy` on a node or hub TLS configuration. On the
command line, `--sc-authentication ml-dsa-required` beside `--sc-key-exchange
hybrid-required`; in a profile, `authentication` beside `key_exchange` in
the `[sc]` table, which the TUI's profile editor edits and an MCP server
reads (a changed policy is authorized again). In Python,
`sc_authentication=` on `BACnetClient`, `BACnetServer` and `ScEndpoint` and
`authentication=` on `ScHub`. Each refuses the policy without
`hybrid-required` before anything is read or dialled. The session report
every front end shares carries `authentication_policy`, the TUI doctor and
the CLI print one hint for every refusal, naming both policies, and the PICS
states the mode. `bacnet sc-check --sc-authentication ml-dsa-required`
checks a set of files against the policy offline and has the TLS library
verify the chain against the CA file, and
[sc-check](sc-check.md#an-ml-dsa-site) has an OpenSSL recipe for an ML-DSA
site CA.

**Cost.** ML-DSA certificates and signatures are several kilobytes each, so
a handshake carries more bytes and the accepting end signs more slowly than
with P-256; `authentication_cost_tests.rs` in `bacnet-transport` prints the
times on the machine it is run on.

## FIPS

The project ships no FIPS build and makes no FIPS claim. A downstream build
that turns on the TLS library's `fips` feature runs AWS-LC's FIPS module.
The stack then keeps only the groups and suites the library itself calls
FIPS-approved: `prefer-hybrid` offers X25519MLKEM768, SecP256r1MLKEM768,
secp256r1 and secp384r1, and ChaCha20-Poly1305 drops out. The library counts
ML-KEM as approved while the FIPS module's validation of it is pending (its
source comment says some regulatory regimes allow that), and a hybrid as
approved when the part that comes first in its shared secret is approved,
its reading of NIST SP 800-56C Rev. 2.

The FIPS module's ML-KEM still has the AVX2-without-BMI2 fault. So on an
x86-64 processor that has AVX2 but not BMI2, in FIPS mode, the guard sets
`prefer-hybrid` to `classical-only` when the configuration is built, with a
warning, which the configuration, the
hub status and the session report all show (`key_exchange_fips_fallback`),
and `hybrid-required` is refused with
`ScTlsConfigError::KeyExchangeUnavailable`. The guard reads the library's
FIPS flag and the processor's feature flags, and comes out when a FIPS
release carries the fix.

## What is not implemented

- **Post-quantum authentication by default.** ML-DSA authentication is
  opt-in (#2872). Sites on the default policy
  are as before: ECDSA P-256 in the required profile and in the
  [lab recipe](sc-check.md#a-lab-pki-with-openssl), ECDSA P-384 or RSA-3072
  in its [variants](sc-check.md#p-384-and-rsa-3072-sites) (#2873). A party
  able to forge classical signatures while a connection is made can
  impersonate a hub or node on such a site under any key-exchange policy.
- **ML-DSA in a FIPS build.** `ml-dsa-required` is refused there.
- **A direct listener's session list outside Rust.** Python, the CLI, the
  TUI and the MCP server host no direct listener, so only Rust lists its
  sessions.
- SecP384r1MLKEM1024, ML-KEM alone, and TLS 1.2 in any form.
- **A measured connect-time cost** of the hybrid: it goes in
  `Benchmarks.md` under #2883 once it has been measured on a quiet machine.

## What is not tested

- **Embedded TLS stacks.** Interoperability, including the HelloRetryRequest
  a profile-only peer sends and the larger first message, has been tested
  against rustls peers only, not against the TLS stacks of embedded BACnet/SC
  devices or against inspecting middleboxes.
- **A FIPS build.** The FIPS guard's decision and the FIPS filter have unit
  tests; no FIPS build of the stack has been run.
