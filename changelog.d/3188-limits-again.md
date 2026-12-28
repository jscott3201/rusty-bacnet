---
section: Changed
---
- **Breaking (Rust API):** `RequestLimits::slot` and `acquire` are gone. A later
  request in one `Turn` takes `again(turn)`, which lets other devices behind the
  same router go between, and one to no single device takes
  `without_turn(network)` (#3188).
