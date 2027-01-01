---
section: Migration notes
---
- **Hidden items (Rust API, #3189):** `bacnet_tool::safety`: write through
  `desk`, not the now private `Ledger::begin` and `Ledger::finish`, and read
  `Planned::notes`, not `RESIZE`. `bacnet-device-core`'s hidden test hooks
  are behind its `test-support` feature.
