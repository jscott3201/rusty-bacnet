---
section: Changed
---
- **Shown values (CLI, TUI, MCP, Python `Value.text`):** an enumerated value
  that no known enumeration covers (a Tags value, a Schedule's value, a
  proprietary property) shows as `enumerated:3`, not `3`, so it isn't taken
  for an Unsigned and writes back as itself; JSON is unchanged (#3046).
