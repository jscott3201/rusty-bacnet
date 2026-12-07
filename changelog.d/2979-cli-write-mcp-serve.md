---
section: Security
---
- **CLI, TUI, MCP:** While a TUI session or `bacnet mcp serve` is connected
  on a profile, idle or not, a one-shot `write` or `writem` on it is refused
  (`workspace-locked`) before building the same transport. A write keeps the
  profile until its transport stops; a TUI meanwhile can't connect (#2979).
