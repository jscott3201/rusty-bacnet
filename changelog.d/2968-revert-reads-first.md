---
section: Fixed
---
- A revert from the TUI or MCP reads its target first and leaves an entry
  whose slot or property no longer holds the value written, rather than
  overwriting what it holds now (#2968).
