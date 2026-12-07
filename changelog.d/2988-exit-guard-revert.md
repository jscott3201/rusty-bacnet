---
section: Fixed
---
- The TUI no longer quits after a later revert-all once the exit guard's
  own revert has ended with its session or its wait was closed, and an
  empty `USER` no longer gives MCP writes an empty principal (#2988).
