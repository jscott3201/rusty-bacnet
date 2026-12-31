---
section: Migration notes
---
- **bacnet-tool ledger and desk (Rust API, #2969, #2985, #2988):**
  `Ledger::open` fails with `OpenError`, and `desk::prepare` and
  `Desk::prepare` with `Unplanned`, not `String`. Pass `desk::prepare` the
  ledger with the writer's `Origin` (`Origin::tui()` or
  `Origin::mcp(principal)`), not `Ledger::written_by`. `Desk::revert` returns
  `Undone` rows and `bacnet_mcp::attach::DeskJob::run` `desk::Sent` rows, not
  pairs; a `Sent` built by hand sets `audit`.
