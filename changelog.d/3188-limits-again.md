---
section: Changed
---
- **Breaking (Rust API):** `RequestLimits::slot` and `acquire` are gone: a
  later request in one `Turn` takes `again(turn)`, which lets other devices
  behind the same router go between, and one to no single device
  `without_turn(network)`. `turn` returns a `Result` (#3188).
