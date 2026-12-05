---
section: Changed
---
- **Breaking (Rust API):** refusals from the transport, network, endpoint,
  object, server and client crates are the new `Error::State`,
  `InvalidConfig`, `InvalidArgument`, `Unsupported`, `LimitReached` (and
  `Range`), by kind, not text; wire replies are unchanged (#1833).
