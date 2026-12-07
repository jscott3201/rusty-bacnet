---
section: Migration notes
---
- **Quoted strings (#2993):** in the CLI, TUI, MCP, Python (`Value.text`,
  `write`) and bacnet-ops (`format`, `parse_value`), a double-quoted string
  takes `\"` for a quote, `\\` for a backslash and `\u{1b}` for a character
  by its code; any other backslash, text after the closing quote and an
  unclosed quote are refused. Write `"C:\temp"` as `"C:\\temp"`, or use
  single quotes in the TUI bar. Read shown strings with
  `bacnet_ops::quoted::unquote`.
