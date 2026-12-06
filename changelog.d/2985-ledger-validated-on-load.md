---
section: Security
---
- The TUI and MCP server check the write ledger file as untrusted input: a
  file this release couldn't have written is refused whole, named with the
  reason, left in place, and nothing is reverted from it or recorded in it
  until it is repaired or moved aside (#2985).
