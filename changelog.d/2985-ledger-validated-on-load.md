---
section: Security
---
- The TUI and MCP server trusted the write ledger file. One that this release
  couldn't have written is now refused whole, left in place and never reverted
  from; values are shown as their bytes decode, not as the file's text
  (#2985).
