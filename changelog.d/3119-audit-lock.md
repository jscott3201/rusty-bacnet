---
section: Changed
commit: a45cf2f5ef16b43713b4c6efb43de2adb1d61c35
---
- **Tool:** The TUI, the MCP server and `bacnet write` on one workspace take
  turns at the audit log through `audit.lock` beside it. A write whose audit
  record can't get the lock within five seconds is refused (#3119).
