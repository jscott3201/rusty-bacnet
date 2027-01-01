# Offline SC credential checks

`bacnet sc-check` reads local credential files and reports certificate inventory,
dates, extension observations, key consistency, whether a CA in the trust file
issued the identity leaf directly, and advisory Unix key read bits. The same
checks run before every BACnet/SC dial; see [Before a dial](#before-a-dial).
With `--connect` it then dials the hub once; see
[Checking the hub connection](#checking-the-hub-connection).
It requires the `sc-tls` feature. Build it from the repository with:

```sh
cargo install --path crates/bacnet-cli --locked --features sc-tls
bacnet sc-check --sc-cert node.pem
bacnet --sc-cert 'credentials/node identity.pem' sc-check \
  --sc-ca site-ca.pem --sc-key node.key --format table
bacnet sc-check --sc-cert node.pem --at-unix 1792108800 --json
```

Without `--connect`, the command runs synchronously before runtime, logging and
network setup. It does not create a client, resolve a host, open a socket, prompt
for input or change credentials/permissions. Each selected input is opened and bounded-read once.
The result describes those bytes; later connection startup may read other bytes.

`--sc-cert <FILE>` is required. `--sc-ca <FILE>` and `--sc-key <FILE>` are optional;
omission is explicitly unassessed, while an empty supplied file is an input error.
Paths can appear before or after `sc-check`, including spaces, Unicode and native
OS path representations. Filesystems may reject particular native byte sequences.
Identity entries precede peer-trust entries and keep original zero-based indices.
Identity index 0 is the leaf for dates, key comparison and the direct-issuer
check. No chain is sorted and no path is built: the check asks only whether one
trust-file certificate has the leaf's issuer name as its subject and verifies
the leaf's signature with its key. Certificates after the leaf in the identity
file play no part, because Annex AB.7.4's default peer check accepts only a
leaf signed directly by a configured CA.

`--at-unix <SECONDS>` accepts the full signed 64-bit range, including negative
values. Omission samples the clock once. The command's other option is
`--connect`, which cannot be combined with `--at-unix`: the dial happens now.
`--format table` forces human output through a pipe; `--format json` forces JSON.
Otherwise the terminal gets human output and a pipe gets JSON. `--json` takes
precedence over `--format table`, but an unknown format, or `csv`, is always a
usage error.
Verbosity flags are accepted without initializing logging.

Explicit transport options are usage errors, even when their value equals the
default: `--interface`, `--port`, `--broadcast`, `--timeout`, `--min-interval-ms`,
`--foreign-bbmd`, `--bip-multicast`, `--bip-multicast-ttl`, `--bip-multicast-port`,
`--ttl`, `--renewal`, `--nat-global-address`, `--ipv6`, `--ipv6-interface`, `--device-instance`, `--sc`,
`--sc-url`, `--sc-failover-url`, `--sc-reconnect`, `--sc-connect-timeout`,
`--sc-key-exchange`, `--sc-peer-chain-limit`, `--sc-hub-name-check`,
`--sc-hub-key-pin`, `--sc-vmac`, and `--sc-device-uuid`.
`--connect` takes `--sc-url`, `--sc-vmac`, `--sc-device-uuid`,
`--sc-connect-timeout`, `--sc-key-exchange`, `--sc-peer-chain-limit`,
`--sc-hub-name-check` and `--sc-hub-key-pin`, and refuses the rest. `--sc-authentication` is the one policy flag the offline
check takes as well, since it checks the files against it
([below](#checking-files-against-an-authentication-policy)); with `--connect`
it also sets the dial's policy, and `ml-dsa-required` then needs
`--sc-key-exchange hybrid-required`.
Help remains available in builds without `sc-tls`; execution then returns 3 with
rebuild advice before opening any input.

## Reports and status

Human output includes every certificate's role/index, full SHA-256, metadata,
validity/expiry, SAN, KU, EKU and findings, followed by key observations and all
diagnostics. Dates use UTC plus exact Unix seconds, or a Unix fallback outside
the calendar formatter's range. Remaining/elapsed time includes days and a
sub-day remainder. Both formats retain escaped text and explicit truncation.

| Exit | Meaning |
| --- | --- |
| 0 | Completed without local errors; warnings and unassessed checks can remain. Also normal help/version success. |
| 1 | Completed with local errors; the complete report is still emitted. |
| 2 | Usage error: missing identity, invalid time/format or explicit transport options. Clap writes stderr; stdout has no result. |
| 3 | Input/I/O/feature execution failure, or output write/flush failure. |
| 5 | With `--connect`: the inventory had no local errors, but the dial, or its configuration, failed. |

An expired, future or invalid-interval identity leaf is a local error. The same
date observations on other inventory entries are warnings. Seven/thirty-day
expiry urgency is a warning and never changes exit 0 to 1 by itself. The exact
remaining seconds determine urgency: at most 604800 seconds is `alarm`, at most
2592000 is `warning`, only within the inclusive validity interval. Malformed DER
is a completed local error; malformed PEM prevents completion. A mismatched or
unusable supplied key is a local error, while an unknown comparison is a warning.

Exit 0 does not predict successful TLS or establish standards compliance. A
leaf that no trust-file CA issued directly is a warning, not an error. Whether
remote peers accept the issuer (their own CA stores), certificate-path
validation, expected peer-name matching, revocation and remote acceptance remain
unassessed. Apart from the one direct-issuer signature, the command validates no
signatures and does not enforce SAN/KU/EKU profile requirements. The one
exception is `--sc-authentication`: with it, the TLS library verifies the
certificate path against the `--sc-ca` file, every signature in it, and
`certificate_path` leaves the `unassessed` list
([below](#checking-files-against-an-authentication-policy)).

## JSON fields

After valid dispatch, JSON output is exactly one newline-terminated document.
No tracing, banner or human diagnostic shares stdout. JSON execution failures
use the same top-level fields and leave stderr empty. A write/flush failure
returns 3, attempts a short stderr explanation, and may leave partial stdout;
partial output is not a report. Closed pipes follow this rule without a panic.

| Field | Type and meaning |
| --- | --- |
| `outcome` | String: `completed` or `not_completed`. Local errors can accompany completion. |
| `summary` | Object with integer `errors`, `warnings`, `notices`, counting diagnostics; null on execution failure. |
| `inspection` | Object described below; null on execution failure. |
| `diagnostics` | Array of objects with string `code`, `severity`, `message`, nullable string `role`, nullable integer `index`. Empty on execution failure. |
| `unassessed` | Array: `issuer_authorization`, `certificate_path`, `peer_name_matching`, `revocation`, `remote_acceptance`. `certificate_path` is left out when `--sc-authentication` gave an acceptance verdict (`authentication.accepted`, `accepted_as_client`, `accepted_as_server` or `not_accepted`). |
| `error` | Null when completed; otherwise an execution-error object. |
| `connection` | Null without `--connect`, and when the inventory has errors (nothing is dialled then); otherwise the connection object below. |

Inspection fields are integer `inspected_at_unix`, boolean `peer_trust_supplied`,
string `key_consistency`, nullable object `key_file_permissions`, string
`direct_issuer`, nullable integer `direct_issuer_index`, and array
`certificates`. Key consistency is `not_assessed`, `match`, `mismatch`, `unusable`
or `unknown`. Direct issuer is `not_assessed` (no trust file), `direct`,
`not_direct` or `unknown` (the leaf is unreadable, or a candidate CA's signature
algorithm is unsupported); `direct_issuer_index` is the trust-file index of the
issuing CA when `direct`, otherwise null. Permission objects contain booleans `group_readable` and
`world_readable`; omission and non-Unix platforms yield null. These are mode bits
of the opened key file; ACLs are not assessed.

Certificate fields are string `role` (`identity` or `peer_trust`), integer `index`,
64-character lowercase hex `sha256`, nullable string `spki_sha256` (the key pin
of the certificate's public key, `spki-sha256:` and 64 hex digits, as
`--sc-hub-key-pin` takes it; null when the certificate does not parse; #2855),
nullable object `metadata`, string `validity`,
string `expiry`, three extension objects (`san`, `key_usage`,
`extended_key_usage`), and array `findings`.

Metadata fields are strings `subject`, `issuer`, `public_key_algorithm_oid`,
`signature_algorithm_oid`, and beside each OID its name as the transport
decodes it, `public_key_algorithm` and `signature_algorithm` (#2871): a name
such as `ECDSA P-256` or `ecdsa-with-SHA256`; for an algorithm with no name,
`OID` and the dotted identifier, such as `OID 1.2.3` (ending in `...` when
cut short; for an elliptic-curve key on an unnamed curve, the curve's
identifier); `OID (unreadable)` when no dotted text could be read from it;
and `unknown` when the transport could not decode the certificate's
algorithms. The other metadata fields are signed integers `not_before_unix`
and `not_after_unix` and boolean `text_truncated`. Timestamps are exact signed 64-bit integers. Use an
integer-capable JSON consumer; floating-point conversion may lose precision.

Validity is `unavailable`, `invalid_interval`, `not_yet_valid`, `expired` or
`within_interval`. Expiry is `not_assessed`, `none`, `warning` or `alarm`.
Extension objects contain booleans `assessed`, `present` and string array `values`.
`assessed=false` cannot establish absence. Findings contain string `area` and
`kind`: areas are `certificate`, `san`, `key_usage`, `extended_key_usage`; kinds
are `malformed`, `duplicate`, `unsupported`, `truncated`.

The error object contains string `category` (`input`, `io`, `feature_unavailable`),
nullable string `role`, nullable integer `index`, nullable string `kind`, nullable
integer `os_code`, and bounded string `message`. Input kinds are `input_too_large`,
`certificate_too_large`, `too_many_certificates`, `empty_certificates`,
`malformed_pem`, `missing_private_key`, `multiple_private_keys`,
`unsupported_private_key`, `clock_out_of_range`. The key file is decoded as a
BACnet/SC connect decodes it: exactly one unencrypted PKCS#8, SEC1 or PKCS#1
key, in PEM that is well formed throughout (#2600). Input errors retain
role/index when available and have null `os_code`. I/O errors retain role and
native OS code when available, with null `index`/`kind`. Feature errors have
null role/index/kind/OS code. Supplied paths, source-error text and credentials
are excluded. Parse/help output is ordinary Clap output, never a JSON result.

## Diagnostic codes

Codes and enum spellings identify conditions independently of English messages.
Object-key ordering, indentation and wording are not parsing contracts. Derived
diagnostics sort by identity, peer trust, then private key; within each role they
sort by index, area and code. Certificate indices retain input order.

| Code | Severity and meaning |
| --- | --- |
| `certificate.malformed` | Error: a decoded inventory item could not be interpreted. |
| `certificate.truncated` | Warning: extension-count work bound; extension presence may be unassessed. |
| `certificate.duplicate`, `certificate.unsupported` | Warning if supplied by the native report. |
| `san.malformed`, `san.duplicate`, `san.unsupported`, `san.truncated` | Warning for that extension's interpretation limitation. |
| `key_usage.malformed`, `key_usage.duplicate`, `key_usage.unsupported`, `key_usage.truncated` | Warning for that extension's interpretation limitation. |
| `extended_key_usage.malformed`, `extended_key_usage.duplicate`, `extended_key_usage.unsupported`, `extended_key_usage.truncated` | Warning for that extension's interpretation limitation. |
| `validity.invalid_interval`, `validity.not_yet_valid`, `validity.expired` | Error for identity index 0; warning for any other certificate. |
| `validity.unavailable` | Notice: no interval assessment was possible. |
| `expiry.alarm`, `expiry.warning` | Warning: seven/thirty-day renewal urgency. |
| `metadata.text_truncated` | Warning: bounded metadata display was truncated. |
| `san.not_assessed`, `key_usage.not_assessed`, `extended_key_usage.not_assessed` | Notice: presence/values were not fully assessed. |
| `key.not_assessed` | Notice: no key was supplied. |
| `key.mismatch`, `key.unusable` | Error: supplied key mismatch or unusable representation. |
| `key.unknown` | Warning: comparison did not establish a match. |
| `issuer.not_direct` | Warning: no trust-file CA signed the identity leaf directly. |
| `issuer.unknown` | Warning: direct issuance could not be established. |
| `algorithm.beyond_required_profile` | Warning: the identity leaf's key is not P-256, its CA did not sign it with ECDSA and SHA-256, or the `--sc-ca` CA that signed it has a key other than P-256; a peer with the required profile alone cannot verify it. See [P-384 and RSA-3072 sites](#p-384-and-rsa-3072-sites). |
| `chain.over_default_limit` | Warning: the identity file holds more than 4 certificates, all presented; a peer at the default peer chain limit refuses the chain with a `certificate_unknown` alert that names no count. |
| `authentication.fits_policy` | Notice: with `--sc-authentication`, the CA file, the chain and the key are all of the kinds the policy takes. |
| `authentication.accepted` | Notice: with `--sc-authentication`, the TLS library verified the chain up to a CA in `--sc-ca` with the policy's algorithms, as a client and as a server certificate. |
| `authentication.accepted_as_client`, `authentication.accepted_as_server` | Notice: the same in one role alone; the message says why the other role is refused (the leaf's extended key usage, as a rule). |
| `authentication.not_accepted` | Error: the TLS library refuses the chain in both roles; the message gives its reason in plain words. |
| `authentication.outside_policy` | Error: with `--sc-authentication`, a CA certificate (role `peer_trust`), a certificate of the chain (role `identity`), each with its index, or the key (role `private_key`) is outside the policy. |
| `authentication.unavailable` | Error: this build cannot run the policy (a FIPS build refuses `ml-dsa-required`). |
| `authentication.not_assessed` | Error: `--sc-ca` or `--sc-key` was not given, or the files do not load as a TLS configuration, so they were neither checked against the policy nor verified. |
| `key_permissions.not_assessed` | Notice: Unix read bits unavailable or no key supplied. |
| `key_permissions.group_readable`, `key_permissions.world_readable` | Warning: the corresponding mode bit was observed. |
| `peer_trust.not_assessed` | Notice: no peer-trust file supplied. |

Absent SAN/KU/EKU and matching keys add no diagnostic. Metadata truncation is
separate from extension findings. All codes in the table are projected by the
command; some native enum combinations are reserved rather than currently
produced by the parser.

Complete illustrative documents are linked for
[success](sc-check-examples/success.json),
[five-day warning](sc-check-examples/warning.json),
[completed local error](sc-check-examples/local-error.json), and
[execution error](sc-check-examples/execution-error.json). They were produced
with an ephemeral example identity/key and explicit times; the certificate
fingerprint is illustrative, not an operational credential.

## Bounds

The existing inspection API bounds selected input to 1 MiB total, 64 certificates
and 128 KiB per decoded certificate. Each certificate permits 64 extensions and
16 KiB of selected extension data. Each extension display keeps at most 16 values,
each at most 256 escaped ASCII bytes; four metadata strings each permit 1024
bytes. Findings preserve truncation or unsupported interpretation explicitly.
JSON structure and escaping add bytes, so serialized output is not limited to
1 MiB. PEM, DER and private key contents are never output.

For API behavior and qualification limits, see the
[shared inspection guide](sc-offline-inspection.md). Consumer tests exercise
literal statuses and complete JSON, human output, bounded errors, native paths,
extension limits, hostile text, deterministic ordering and output failures.

## Checking files against an authentication policy

`--sc-authentication ml-dsa-required` (#2872) adds two diagnostics to the
inventory: whether the files fit the policy, and whether the TLS library
accepts the certificate chain. The policy covers the trusted CAs and the key
as much as the chain, so give all three:

```sh
bacnet --sc-authentication ml-dsa-required sc-check \
  --sc-ca site-ca.pem --sc-cert node.pem --sc-key node.key
```

The command decides neither itself. For the first it loads the files into
the TLS configuration a node would start with, under the `hybrid-required`
key exchange the policy needs, and sets the policy on it; the diagnostic is
that configuration's own answer. `authentication.fits_policy` is a notice.
`authentication.outside_policy` is an error (exit 1) that names the file, the
certificate's position and the algorithm found there (ECDSA P-256, say):
every CA in the CA file, every certificate of the chain and the key must be
ML-DSA-65 or ML-DSA-87, and ML-DSA-44 is outside the policy like a classical
key. A CA file that still holds the site's old classical CA is refused the
same way, as a node or hub started with it would be.

That check looks at the kind of each key and verifies no signature, so a
chain from another ML-DSA CA, or one with a damaged signature, passes it.
The second diagnostic, the acceptance row, is where those are caught. The
TLS library's own certificate verifiers, the ones a node and a hub run in a
handshake, are built over the CAs in `--sc-ca` with the policy's signature
algorithms and handed the chain in `--sc-cert`. Every signature from the leaf
through its intermediates to a trusted CA is verified, with the validity
dates at the inventory's time (`--at-unix` moves both) and the leaf's
extended key usage, and the leaf's key must sign with a scheme the verifier
takes. The two roles differ in the extended key usage they ask for, so the
row names them:

- `authentication.accepted`: as a client certificate (a node that dials) and
  as a server certificate (a hub, or a node's direct listener).
- `authentication.accepted_as_client` or `authentication.accepted_as_server`:
  in that role alone; the message says why the other is refused.
- `authentication.not_accepted`: in neither, an error (exit 1). The message
  gives the library's reason in plain words: no CA in the file issued the
  chain, a signature does not verify, a certificate is signed with an
  algorithm the policy does not verify, a date has passed or not arrived,
  or the leaf's key has no scheme under the policy.

`--sc-authentication any-supported` asks the same with the library's default
algorithms, which is how to check a classical set.

A set can be outside the policy and still hold a chain that verifies: a CA
file with the site's ML-DSA CA and its earlier classical one beside it, say.
The acceptance row then opens by saying that no node or hub starts with the
files under the policy, and `authentication.outside_policy` names the file
to change.

The acceptance row is these files checked against each other. When it gives
a verdict, accepted or not, the JSON `unassessed` list no longer names
`certificate_path`; it does when the row is `authentication.not_assessed` or
`authentication.unavailable`, and without the flag. The row does not say what
the real hub trusts, matches no host name and reads no revocation list, so
`issuer_authorization`, `peer_name_matching`, `revocation` and
`remote_acceptance` stay in the list. `--connect` is the check against the
real hub.

Without the flag the inventory says nothing about a policy. With `--connect`
the dial runs under the policy too, and a connection reports it as
`authentication_policy`.

## Checking the hub connection

`bacnet sc-check --connect` adds one dial to the inventory, for a credential
change or a new hub: it needs `--sc-ca`, `--sc-key`, `--sc-url`, `--sc-vmac`
and `--sc-device-uuid` as well, and dials as a one-shot command would with the
same files and settings, then disconnects. Only an inventory without local
errors is followed by a dial; one with errors exits 1 and dials nothing.

```sh
bacnet sc-check --connect --sc-ca site-ca.pem --sc-cert node.pem \
  --sc-key node.key --sc-url wss://hub.example.com:4443 \
  --sc-vmac 02:00:00:00:00:1a --sc-device-uuid 6f1c2a9e44074b3d9a510e7c8821d40b
```

In text, the connection follows the inventory: on success the TLS version,
cipher suite and key-exchange group, the handshake, the policy, the
authentication policy when it is not the default (#2872), the peer
chain limit the connection was made under (#2902), the scheme the hub
signed its handshake with (#2904) and the hub's leaf, as the TUI's
connection view shows them, and the hub check's line when it is not the
default; on failure the limit the dial used, in the heading, the phase that
failed (URL, DNS, TCP, TLS, WebSocket, Connect), each phase's mark, the TUI
doctor's hint, the error's own text with its BACnet/SC error code, and any
certificates a refused hub presented. For a hub certificate for another host,
a `Names:` line under the hint lists the DNS names and IP addresses the
certificate carries (#2909), as the [hub name verification](#hub-name-verification)
section says. A dial that fails, or whose
configuration is refused before any socket opens, exits 5.

In JSON the same document carries a `connection` object: string `hub_url`,
integer `peer_chain_limit` (the limit the dial used), string
`authentication_policy` (the policy the dial used; #2872), string `hub_name_check`
(`required` or `off`) and integer `hub_key_pins` (how many pins the dial
compared the hub's key with; #2855), boolean `connected`,
nullable object `tls` and nullable object `failure`. `tls`, when connected,
has the fields the TUI and the MCP `transport_security` resource use:
`side`, `key_exchange_policy`, `key_exchange_policy_note`,
`key_exchange_fips_fallback`, `authentication_policy`,
`authentication_policy_note`, `key_exchange_group`, `key_exchange_kind`,
`tls_version`, `cipher_suite`, `handshake`, `hello_retry`, `leaf` (object with
`public_key` and `signature`), `leaf_authentication`, `presented`,
`presented_omitted`, `peer_name` (`matched`, or `not-matched` when the hub
name check is off and the certificate does not name the host), `key_pin`
(`none-set` or `matched`), integer `peer_chain_limit` (the limit the
session recorded; #2902) and string `peer_signature_scheme` (the scheme of
the hub's handshake signature by IANA name, such as
`ecdsa_secp256r1_sha256`, or `not-observed` on a resumed session; #2904).
`failure`, when the dial failed, has nullable string
`phase` (`url`, `dns`, `tcp`, `tls`, `websocket` or `connect`; null when the
error does not say), strings `summary`, `hint` and `detail`, nullable string
`error_code`, and array `presented` of objects with `subject`, `issuer`,
integer `not_after_unix`, `signature_algorithm`, array `names` and integer
`more_names`, untrusted and not verified. `names` holds the certificate's
first 8 DNS names and IP addresses, each an object with string `name`, as
the certificate has it, not quoted and not escaped beyond JSON's own
escaping, a DNS name cut at 64 characters, and boolean `cut`, true when
the name went on past them; `more_names` counts the rest (#2909). For a hub
certificate for another host, `detail` names the host dialled and lists
the certificate's first 3 DNS names and IP addresses, each as the Names
line shows it, with a count of the rest. Text a peer chose is escaped in
`detail` (printable ASCII as it is but for `"`, `'` and `\`, which take a
backslash; tab, carriage return and line feed as `\t`, `\r` and `\n`; any
other character as `\u{..}`) and cut, with `… (N more characters)` after
it: the TLS library's own text at 512 characters, a hub's reason for a NAK
and a WebSocket close reason at 256. A connection that succeeds says this node's credentials and
settings work with that hub now; it says nothing about other hubs, and the
inventory's `unassessed` list still describes the offline checks.

## Before a dial

Every BACnet/SC client build runs these checks on its `--sc-cert`, `--sc-ca` and
`--sc-key` files (or a profile's) after the presence checks and before any DNS
lookup or TCP connection. One-shot commands and the TUI both go through
it.

The lint never refuses what the TLS configuration would accept, so a few of
this command's errors weigh less before a dial than in its own report, which
keeps them as errors for auditing.

- **Hard failures block the dial**, with the reason on stderr (or on the TUI's
  connection preview and SC screen): an identity leaf that is expired, has its
  dates reversed, cannot be read, or starts more than five minutes after this
  computer's clock; a key that does not match the leaf or cannot be used; and
  an input that cannot be read or decoded. There is no override: a hub would
  refuse those credentials anyway, later and with a vaguer error.
- **Warnings** are this command's warnings, plus those reweighed errors:
  expiry within 30 days (`expiry.warning`) or 7 days (`expiry.alarm`), a leaf
  no trust-file CA issued directly (`issuer.not_direct`), a certificate file
  of more than 4 certificates (`chain.over_default_limit`), a key file others
  can read, interpretation limits, a leaf that starts at most five minutes ahead
  (likely clock skew), an unreadable CA-file or chain entry (the TLS
  configuration decides about those when it loads them), and files past the
  inspection limits above (`credentials.too_many_certificates` and the like:
  not assessed, still checked by TLS). Two more come from the node's settings
  rather than its files, so this command does not report them: the hub name
  check turned off (`hub_name_check.off`), and that with no key pin
  (`hub_key_pins.none`).
  - In the TUI, a profile with warnings connects only after `y` on the preview
    accepts the warnings shown. The check runs again just before the dial; a
    warning that was not on the preview (a file changed meanwhile) refuses the
    connection until it is reviewed. The client build reads the files once
    more; a warning that first appears at that point is only logged.
  - One-shot commands log each warning on stderr and dial. With
    `--format json` or `--json` these are log lines on stderr beside the JSON
    result on stdout, never part of it. A non-interactive script should not
    start failing a month before a renewal, so there is no flag: run
    `bacnet sc-check` in monitoring when the warnings themselves matter, and
    act on its exit status or JSON.
- **Notices** are not shown before a dial: what was not assessed, and one of
  this command's warnings, a leaf off the required profile's P-256 and
  SHA-256 (`algorithm.beyond_required_profile`). A site chooses its key type
  on purpose, so the check before a dial notes that finding but neither logs
  it nor asks for it to be confirmed; `bacnet sc-check` still warns. See
  [P-384 and RSA-3072 sites](#p-384-and-rsa-3072-sites).

The direct-issuer check verifies the leaf's signature with any algorithm the
signature library knows, SHA-1 included. A SHA-1-signed leaf can therefore
report `direct` here although a WebPKI-based peer, this stack's hub among
them, refuses SHA-1 signatures.

The TUI's SC screen (`5`, then Tab) has a **My credentials** view with the
inventory the last dial used: each certificate's subject, issuer, key
algorithm, SAN and EKU, the days left in its validity window, the key match,
the direct-issuer result and every finding. A refused dial opens that view.

## Hub name verification

Annex AB.7.4 describes the default check of a peer's operational certificate:
well formed, within its validity dates, not revoked when that is known, and
signed directly by a configured CA. It leaves name checks (Common Name,
Distinguished Name or SAN matching) to installations that turn them on.

By default this node's hub dial checks more than that:

- The hub's certificate must name the host in the hub URL: a DNS SAN for a
  host name, an IP SAN for an address. The subject's Common Name is not used.
- If the hub's certificate lists extended key usages, server authentication
  must be one of them.
- The hub may send an intermediate certificate, and a chain through it to a
  configured CA is accepted.

A hub certificate issued without the URL's host in its SAN is refused with a
"hub certificate is for another host" diagnosis, even where a peer using only
the default check would accept it. The TLS library checks the name last, so
by then the certificate has passed every other check. The diagnosis lists the
DNS names and IP addresses the certificate carries, in `sc-check --connect`
and in the TUI's connection doctor (#2909). They come from a certificate no
one has verified, so they are shown bounded: at most 8 and a count of the
rest, each DNS name cut at 64 characters (`…` after the closing quote) and in
double quotes, with every character outside printable ASCII escaped (as
`\u{..}`, a tab or line feed as `\t` or `\n`) and a quote, apostrophe or
backslash after a backslash. A DNS name in a certificate is ASCII and the
check matches no other, so a look-alike letter from another script shows as
its code point. The error's own text, which a running node logs and Python
and MCP report, names the host dialled and lists the first 3 of those names
the same way, with a count of the rest. Reissue the hub's certificate with
that name or address, or dial
a name it already carries.

Where neither is possible, `--sc-hub-name-check off` (`hub_name_check = "off"`
in a profile, `hub_name_check="off"` in Python,
`ScNodeTlsConfig::with_hub_name_check(ScHubNameCheck::Off)` in Rust) drops the
name part for hub dials only; extended key usage, trust, dates and signatures
are still checked, and direct connections keep their checks. Each hub
connection made with it off logs a warning. With it off and no key pin, any
holder of a certificate from a trusted CA who can take the hub's address could
pose as the hub, so pin the hub's key with it: `--sc-hub-key-pin`, up to 8,
each `spki-sha256:` and the SHA-256 of the hub certificate's public key. A pin
is checked in addition to everything else, with the name check on or off; a
hub whose key matches none is refused with "hub key matches no pin" and the
key it presented. Take the pin from the hub's certificate file with this
command, offline:

```sh
bacnet sc-check --sc-cert hub.pem --json | jq -r '.inspection.certificates[0].spki_sha256'
```

or read `Key pin:` under the leaf in text output. Never pin the key a refused
dial reports unless the hub's owner confirms it another way: anyone can present
a key. With the check off or any pin set, hub dials resume no TLS session, so
each one runs every check. The direct-issuer check above concerns this node's
own leaf, which peers using the default check verify.

## A lab PKI with OpenSSL

There is no PKI generator in the CLI. For a lab, OpenSSL 1.1.1 or later makes a
site CA and certificates signed directly by it, with EC P-256 keys that this
stack supports:

```sh
# The site CA, self-signed for ten years.
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
  -keyout site-ca.key -out site-ca.pem -days 3650 -subj "/CN=Lab site CA" \
  -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign,cRLSign"

# A node: a key and a request, then a certificate signed by the site CA.
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
  -keyout node.key -out node.csr -subj "/CN=lab-node-1"
printf 'keyUsage=critical,digitalSignature\nextendedKeyUsage=clientAuth,serverAuth\n' > node.ext
openssl x509 -req -in node.csr -CA site-ca.pem -CAkey site-ca.key \
  -CAcreateserial -days 365 -extfile node.ext -out node.pem

# A hub: the same, naming the host or address in its URL.
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
  -keyout hub.key -out hub.csr -subj "/CN=lab-hub"
printf 'keyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:hub.lab.example,IP:192.0.2.10\n' > hub.ext
openssl x509 -req -in hub.csr -CA site-ca.pem -CAkey site-ca.key \
  -CAcreateserial -days 365 -extfile hub.ext -out hub.pem

chmod 600 site-ca.key node.key hub.key
bacnet sc-check --sc-ca site-ca.pem --sc-cert node.pem --sc-key node.key
```

Keep `site-ca.key` off the nodes. Give every node and hub `site-ca.pem` as its
CA file, so each side's default check finds the other's issuer directly.

These certificates are classical (ECDSA P-256, the required profile's
kind), so they authenticate a connection only against an attacker who cannot
forge ECDSA signatures while it is made. A site whose every BACnet/SC device
verifies ML-DSA can issue post-quantum certificates instead and require them
([an ML-DSA site](#an-ml-dsa-site), #2872). A
connection's key exchange is a separate matter, hybrid post-quantum by
default; the [post-quantum implementation note](sc-post-quantum.md) covers
both.

### P-384 and RSA-3072 sites

The P-256 recipe above is the default and the one to use. The cost of leaving
it is interoperability. Annex AB.7.4, as addendum cd changes it, gives
BACnet/SC a required TLS profile whose one signature algorithm is ECDSA on
P-256 with SHA-256, and a device may implement that profile and nothing
more. Such a device cannot verify a P-384 or an RSA chain: its TLS handshake
with any node or hub of a P-384 or RSA-3072 site fails, whichever side it is
on. This stack verifies both and signs with both, as do peers whose PICS
lists them among the signatures supported beyond the profile. Choose one only
for a site that requires it and whose every node and hub is known to verify
it, and give the CA, every node and every hub the same key type. Neither is
post-quantum: a computer that breaks P-256 breaks P-384 and RSA too.

Each recipe below is complete, like the P-256 one. Run each in an empty
directory: all three write the same file names.

For a P-384 site, every key is on P-384 and every signature uses SHA-384.
Give `-sha384` to each certificate-signing command: OpenSSL otherwise signs
with SHA-256, even with a P-384 key.

```sh
# The site CA, self-signed for ten years.
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-384 -sha384 -nodes \
  -keyout site-ca.key -out site-ca.pem -days 3650 -subj "/CN=Lab site CA" \
  -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign,cRLSign"

# A node: a key and a request, then a certificate signed by the site CA.
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-384 -nodes \
  -keyout node.key -out node.csr -subj "/CN=lab-node-1"
printf 'keyUsage=critical,digitalSignature\nextendedKeyUsage=clientAuth,serverAuth\n' > node.ext
openssl x509 -req -sha384 -in node.csr -CA site-ca.pem -CAkey site-ca.key \
  -CAcreateserial -days 365 -extfile node.ext -out node.pem

# A hub: the same, naming the host or address in its URL.
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-384 -nodes \
  -keyout hub.key -out hub.csr -subj "/CN=lab-hub"
printf 'keyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:hub.lab.example,IP:192.0.2.10\n' > hub.ext
openssl x509 -req -sha384 -in hub.csr -CA site-ca.pem -CAkey site-ca.key \
  -CAcreateserial -days 365 -extfile hub.ext -out hub.pem

chmod 600 site-ca.key node.key hub.key
bacnet sc-check --sc-ca site-ca.pem --sc-cert node.pem --sc-key node.key
```

For an RSA-3072 site, every key is RSA with a 3072-bit modulus and the CA
signs with SHA-256 (`sha256WithRSAEncryption`). In TLS 1.3 the handshake
signatures of an RSA key are RSA-PSS, so a peer has to verify both kinds.

```sh
# The site CA, self-signed for ten years.
openssl req -x509 -newkey rsa:3072 -sha256 -nodes \
  -keyout site-ca.key -out site-ca.pem -days 3650 -subj "/CN=Lab site CA" \
  -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign,cRLSign"

# A node: a key and a request, then a certificate signed by the site CA.
openssl req -newkey rsa:3072 -nodes \
  -keyout node.key -out node.csr -subj "/CN=lab-node-1"
printf 'keyUsage=critical,digitalSignature\nextendedKeyUsage=clientAuth,serverAuth\n' > node.ext
openssl x509 -req -sha256 -in node.csr -CA site-ca.pem -CAkey site-ca.key \
  -CAcreateserial -days 365 -extfile node.ext -out node.pem

# A hub: the same, naming the host or address in its URL.
openssl req -newkey rsa:3072 -nodes \
  -keyout hub.key -out hub.csr -subj "/CN=lab-hub"
printf 'keyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:hub.lab.example,IP:192.0.2.10\n' > hub.ext
openssl x509 -req -sha256 -in hub.csr -CA site-ca.pem -CAkey site-ca.key \
  -CAcreateserial -days 365 -extfile hub.ext -out hub.pem

chmod 600 site-ca.key node.key hub.key
bacnet sc-check --sc-ca site-ca.pem --sc-cert node.pem --sc-key node.key
```

For such a site `bacnet sc-check` warns with
`algorithm.beyond_required_profile`, naming what is off the profile. Before
a dial the same finding is a notice: the site chose its key type, so the
check before a dial neither logs it nor asks for it to be confirmed, and it
never blocks a dial. A PICS of a device of the site says what its key does:
the line "Signs with the required profile's scheme" reads `no` and names the
scheme the device's key signs with.

### An ML-DSA site

For a site that runs the `ml-dsa-required` authentication policy. It does not
interoperate with other vendors' devices, whose required profile signs with
ECDSA on P-256, so use it only where every BACnet/SC device verifies ML-DSA.
The recipe needs OpenSSL 3.5 or later, the first release that makes ML-DSA
keys. ML-DSA-65 is the one to use; `mldsa87` in place of `mldsa65` gives
larger certificates (about 7.5 KB each, against 5.5 KB) for a higher security
level, and ML-DSA-44 is refused by the policy.

```sh
# The site CA, self-signed for ten years.
openssl req -x509 -newkey mldsa65 -nodes -days 3650 -subj "/CN=Site ML-DSA CA" \
  -keyout site-ca.key -out site-ca.pem \
  -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign,cRLSign"

# A node: a key and a request, then a certificate signed by the site CA.
openssl req -newkey mldsa65 -nodes -subj "/CN=node-1a" \
  -keyout node.key -out node.csr
printf "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth,clientAuth\n" > node.ext
openssl x509 -req -in node.csr -CA site-ca.pem -CAkey site-ca.key \
  -CAcreateserial -days 365 -extfile node.ext -out node.pem

# A hub: the same, naming the host or address in its URL.
openssl req -newkey mldsa65 -nodes -subj "/CN=hub.example.com" \
  -keyout hub.key -out hub.csr
printf "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:hub.example.com\n" > hub.ext
openssl x509 -req -in hub.csr -CA site-ca.pem -CAkey site-ca.key \
  -CAcreateserial -days 365 -extfile hub.ext -out hub.pem

chmod 600 site-ca.key node.key hub.key
bacnet --sc-authentication ml-dsa-required sc-check \
  --sc-ca site-ca.pem --sc-cert node.pem --sc-key node.key
```

The last command reports `authentication.fits_policy` when all three files
fit, and `authentication.accepted` when the TLS library verifies the node's
chain up to the site CA. Run the node with `--sc-key-exchange hybrid-required
--sc-authentication ml-dsa-required` (or the two profile keys), and the hub
with the same two policies. The inventory still warns with
`algorithm.beyond_required_profile`, as it does for any key that is not
P-256, since a peer with the required profile alone cannot verify these
certificates, and with `issuer.unknown`, because its offline issuer check
does not verify ML-DSA signatures. Loading the files into a TLS
configuration verifies none either; the acceptance row is the one check
here that does. To change an existing site over, follow the order in the
[post-quantum implementation note](sc-post-quantum.md#ml-dsa-authentication).
