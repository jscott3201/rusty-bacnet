---
section: Changed
---
- **Breaking (Rust API):** `bacnet_tool::safety::ledger::Ledger::begin`,
  `covered` and `owns`, and `desk::prepare`'s ledger, take the writer's
  `Origin`; `Ledger::later` names another writer's later entry over a
  target; `Ledger::written_by` is removed (#2988).
