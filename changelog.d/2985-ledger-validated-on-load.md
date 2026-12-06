---
section: Security
---
- The TUI and MCP server read the write ledger file as untrusted input: a
  file this release couldn't have written is refused whole, left in place
  and never reverted from, with a reason that quotes none of it; values
  show as their bytes decode, not as the file's text (#2985).
