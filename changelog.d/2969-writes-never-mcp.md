---
section: Security
---
- **Breaking (MCP):** `bacnet mcp serve` and `bacnet mcp authorize` refuse a profile that sets `writes = "never"` in
  `[safety]` and `mcp_writes = "elicit"` in `[mcp]`: `never` now wins there, as it does in the TUI (#2969).
