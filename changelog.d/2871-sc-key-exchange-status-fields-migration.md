---
section: Migration notes
---
- **BACnet/SC status (Rust API, #2871):** code that builds `ScHubStatus` or
  `ScHubOutcomeCounts` with a struct literal, or destructures one without
  `..`, adds the new key-exchange fields (`..Default::default()` covers the
  counts). `WebSocketPort` gains a defaulted `link_tls` returning the new
  `ScLinkTls`; implementations need no change. Make an unlisted group
  with `ScKeyExchangeGroup::from_code_point`, not `Other(code)`; a `match`
  arm on `Other(code)` reads the number with `code.code_point()`.
