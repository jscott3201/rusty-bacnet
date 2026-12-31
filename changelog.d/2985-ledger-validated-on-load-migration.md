---
section: Migration notes
---
- **bacnet-tool ledger and desk (Rust API, #2969, #2985, #2988):** match on
  `OpenError` where `Ledger::open` gave a `String`. Pass `desk::prepare` the
  ledger with the writer's `Origin` (`Origin::tui()` or
  `Origin::mcp(principal)`), in place of `Ledger::written_by`.
  `Desk::revert` returns `Undone` rows and
  `bacnet_mcp::attach::DeskJob::run` `desk::Sent` rows, where both gave
  pairs; a `Sent` built by hand sets `audit`, why its outcome isn't in the
  audit log.
