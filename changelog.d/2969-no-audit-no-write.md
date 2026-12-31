---
section: Security
---
- A write, revert, `:dcc` or `:reinit` was sent even when the profile's audit
  log couldn't record it. It is now recorded first or not sent, from `bacnet
  write`, the TUI and MCP; one already sent whose outcome can't be recorded
  says so in its result (#2969).
