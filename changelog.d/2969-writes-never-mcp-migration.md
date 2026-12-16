---
section: Migration notes
---
- **MCP profiles (#2969):** a profile with `writes = "never"` and `mcp_writes = "elicit"` no longer serves. To let
  agents write, set `writes = "session"` in `[safety]`; to keep it read-only, take `mcp_writes`, `mcp_arm` and
  `[mcp.plan]` out of `[mcp]`. Then run `bacnet mcp authorize --profile NAME`.
