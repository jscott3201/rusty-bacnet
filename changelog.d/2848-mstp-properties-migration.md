---
section: Migration notes
---
- **MS/TP property names (Rust, Python, CLI, TUI, MCP, #2848):** rename
  `MAX_MASTER` to `MAX_MANAGER`, `AUTO_SLAVE_DISCOVERY` to
  `AUTO_SUBORDINATE_DISCOVERY`, `MANUAL_SLAVE_ADDRESS_BINDING` to
  `MANUAL_SUBORDINATE_ADDRESS_BINDING`, `SLAVE_ADDRESS_BINDING` to
  `SUBORDINATE_ADDRESS_BINDING` and `SLAVE_PROXY_ENABLE` to
  `SUBORDINATE_PROXY_ENABLE`. A saved profile whose `[mcp.plan] properties`
  names an old kebab-case spelling fails to load until it is edited; the
  error gives the new name.
