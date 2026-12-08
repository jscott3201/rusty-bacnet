---
section: Migration notes
---
- **Enumerated text (#3046):** where no known enumeration covers an
  enumerated value (Tags, a Schedule's or Channel's value, a proprietary
  property), the shown text (CLI JSON `value`, Python `Value.text`, the TUI
  and MCP) is `enumerated:N`, not `N`; read the number from `decoded` or
  Python's `Value.data` instead of parsing the text.
