---
section: Security
---
- **CLI, MCP:** `bacnet mcp serve` marks its profile served for its whole
  run, idle or not, and a one-shot `write` or `writem` on that profile is
  refused meanwhile (`workspace-locked`), before it builds the same
  transport; a server doesn't start while such a write runs (#2979).
