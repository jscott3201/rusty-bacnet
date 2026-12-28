---
section: Fixed
---
- CLI, TUI and MCP: the write of a revert goes right after the read that allows
  it, before other requests to that network behind a router. It isn't sent if
  its address has become another device's by then, also while the audit log is
  written (#3188).
