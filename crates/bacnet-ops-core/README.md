# bacnet-ops-core

The I/O-free part of [`bacnet-ops`](https://crates.io/crates/bacnet-ops), the
high-level BACnet client of the
[Rusty BACnet](https://github.com/jscott3201/rusty-bacnet) workspace: what
the client decodes, shows and reads as text, with no client, socket, clock or
async runtime underneath. `bacnet-ops` re-exports every module here at the
path it has there (`bacnet_ops::decode`, `bacnet_ops::format`, ...), so an
application on the client needs no dependency on this crate. Depend on it
directly where the client can't build or isn't wanted: it builds for
`wasm32-unknown-unknown`, for a browser, an edge worker or a capture viewer.

- `decode`: one B/IP, B/IPv6, BACnet/SC or MS/TP frame as a header summary,
  its layers, or the tree of its fields with their octet ranges, including
  parse diagnostics and forwarded and routed addresses. Malformed octets
  give diagnostics, never a panic.
- `format` and `label`: property values as typed data and display text, and
  how objects and properties are named. `format::is_binary` and
  `format::is_multistate` say which object types have named states, and
  `format::unit_symbol` abbreviates a unit (`cfm`).
- `parse`: the object, property and value grammar (`ai:1`,
  `present-value[3]`, `72.5@8`).
- `quoted`: a character string in double quotes, escaped as the formatter
  shows it and the value grammar reads it back.
- `write`: a command `Priority`, and what a write at one does to a
  commandable property.
- `error`: `ParseError` and `PagingFault`, each of which `bacnet-ops`'
  `OpsError` takes with `?`.

The target grammar, request limits, the client, inventories and the watch
hub stay in `bacnet-ops`.

The crate needs `std` and an allocator, and has no feature that turns either
off. Its dependencies are the workspace's codec and protocol crates
(`bacnet-bip-codec`, `bacnet-mstp-codec`, `bacnet-sc-codec`, `bacnet-npdu`,
`bacnet-encoding`, `bacnet-services`, `bacnet-types`), `bytes`, `serde` and
`serde_json`. `test-support` adds frame builders for front-end tests
(`decode::testing`) and is not a stable API.

```rust
use bacnet_ops_core::decode::frame::{Framing, summarize_frame};

// A B/IP Original-Broadcast-NPDU carrying a global Who-Is.
let frame = [0x81, 0x0B, 0x00, 0x0C, 0x01, 0x20, 0xFF, 0xFF, 0x00, 0xFF, 0x10, 0x08];
let summary = summarize_frame(Framing::Bip, &frame);
assert_eq!(summary.link_message, "original-broadcast-npdu");
assert_eq!(summary.service.as_deref(), Some("who-is"));
```

The API follows the needs of the `bacnet` tool and changes with it before
1.0.
