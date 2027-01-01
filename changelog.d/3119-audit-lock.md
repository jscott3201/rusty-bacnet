---
section: Changed
---
- **Tool:** The TUI, the MCP server and `bacnet write` on one workspace take
  turns at the audit log through `audit.lock` beside it. A write whose audit
  record can't get the lock within five seconds is refused (#3119).
