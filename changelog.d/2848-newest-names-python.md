---
section: Changed
---
- **Breaking (Python API):** the same nineteen unit constants are renamed
  on `EngineeringUnits`, and `.name` returns the new names. The CLI, TUI
  and MCP server print the new kebab-case unit and Network Port command
  names and no longer accept the old ones (#2848).
