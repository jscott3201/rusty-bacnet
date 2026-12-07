---
section: Added
---
- **Rust API:** `bacnet_tool::safety::ledger::Fault::Writer` and
  `Fault::Twice` refuse a ledger file naming a writer no release writes, or
  holding two entries of one writer that one write would have joined
  (#2988).
