---
section: Changed
---
- **Breaking (Rust API):** bacnet-tool's `Ledger::open` returns a typed
  `OpenError` (the file and why it was refused or unreadable), and a desk
  whose ledger is refused says so through `Desk::ledger_error` (#2985).
