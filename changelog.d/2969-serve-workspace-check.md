---
section: Security
---
- `bacnet mcp serve` now checks an existing profile workspace as the TUI's MCP listener does: a symbolic link, another
  user's directory or, on Windows, one others may list or change is refused, saying what to change; your own looser one
  is narrowed to 0700 (#2969).
