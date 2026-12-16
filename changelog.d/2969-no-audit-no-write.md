---
section: Security
---
- A write, a revert, `:dcc` or `:reinit` that the profile's audit log can't record first is no longer sent, from
  `bacnet write`, the TUI or MCP, and the ledger isn't touched. One already sent whose outcome can't be recorded says so
  in its result (#2969).
