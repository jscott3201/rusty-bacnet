---
section: Migration notes
---
- **Ledger format 2 (#2988):** a `ledger.json` written by 0.16 or earlier
  loads only when empty: revert its entries with that release first, or by
  hand from the file. A file naming a writer no release writes, or two
  entries of one writer for one target with no other writer's between, is
  refused too. In Rust, pass the writer's `Origin` (`Origin::tui()` or
  `Origin::mcp(principal)`) to `Ledger::begin`, `covered` and
  `desk::prepare`.
