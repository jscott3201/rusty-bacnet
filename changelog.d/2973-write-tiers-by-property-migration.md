---
section: Migration notes
---
- **Write tiers (TUI and MCP, #2973):** Writes with no priority that took one
  Enter (a Command's Present_Value, a schedule, an alarm limit) now take `y` or
  the device instance typed, and the dialog says why. Over MCP the client's form
  approves only the allow-list: list Out_Of_Service or another raised property
  in `[mcp.plan]` `properties`, or confirm it in an attached TUI. A Command's
  Present_Value, Program_Change and a Network Port's Command are refused over
  MCP: send them from the TUI.
