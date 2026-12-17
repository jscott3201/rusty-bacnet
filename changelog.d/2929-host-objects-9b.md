---
section: Changed
---
- **Breaking (Rust API):** the object, transport and network crates hide
  nothing: what the workspace's crates share is in a documented `host`
  module, `bacnet_server::host`'s traits are sealed, and the capabilities an
  application's own object type needs are public (#2929).
