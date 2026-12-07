---
section: Migration notes
---
- **Ledger format 2 (#2988):** a `ledger.json` written by 0.16 or earlier
  loads only when it holds no entries, since one of its entries may hold
  two writers' changes. Revert its entries with the release that wrote it
  before upgrading, or revert them by hand from the file. In Rust, pass the
  writer's `Origin` (`Origin::tui()` or `Origin::mcp(principal)`) to
  `Ledger::begin`, `covered`, `owns` and `desk::prepare`.
