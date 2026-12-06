---
section: Fixed
---
- A revert from the TUI or MCP reads its target first and leaves an entry
  whose slot or property another commander changed since, rather than
  undoing that change (#2968).
