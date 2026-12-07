---
section: Migration notes
---
- **Quoted strings (#2993):** a shown string (CLI JSON `value`, `datum`,
  `items` and `values`; Python `Value.text`; bacnet-ops `format`) escapes
  `"`, `\` and hidden characters; read the exact text from `decoded`,
  Python's `Value.data` or `quoted::unquote`. A typed double-quoted string
  takes only `\"`, `\\` and `\u{..}`, and nothing after its closing quote:
  write `"C:\temp"` as `"C:\\temp"`, or single-quoted in the TUI bar.
