---
section: Migration notes
---
- **Write tiers (TUI and MCP, #2973):** Writes with no priority that took
  Enter (a Command's Present_Value, a schedule, an alarm limit, a COV
  increment) now take `y` or the device instance typed; an Access Door's or
  Schedule's Present_Value is T3 at any priority. Over MCP list a raised
  property in `[mcp.plan]` `properties`, or confirm it in an attached TUI.
  A plan never covers a write whose tier the object type decides, and the
  strongest group is refused: a person sends those from the bacnet TUI.
