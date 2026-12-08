---
section: Changed
---
- **Breaking (shown text: CLI, TUI, MCP, Python `Value.text`):** an enumerated
  value with no known enumeration shows as `enumerated:3`, not `3`: Tags,
  Schedule and Channel values, Command actions, ANY-typed Event_Parameters and
  notification fields, proprietary properties. JSON is unchanged (#3046).
