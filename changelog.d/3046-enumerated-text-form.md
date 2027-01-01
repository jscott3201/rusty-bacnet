---
section: Changed
---
- **Breaking (shown text: CLI, TUI, MCP, Python `Value.text`):** an enumerated
  value with no known enumeration shows as `enumerated:3`, not `3`: Tags,
  Schedule and Channel values, Command actions, proprietary properties and
  the like. CLI JSON `value` carries it; `decoded` is unchanged (#3046).
