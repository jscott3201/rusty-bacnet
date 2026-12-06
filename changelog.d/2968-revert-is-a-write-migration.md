---
section: Migration notes
---
- **MCP revert (#2968):** `bacnet_revert` now asks the client to confirm
  (and arms, with `mcp_arm = "elicit"`) as a T1 write does, or runs under a
  plan grant that covers the write, which it spends; with `mcp_arm =
  "never"` and no plan it reverts nothing. Revert a T2 or T3 entry from the
  bacnet TUI, or attach the agent to it.
