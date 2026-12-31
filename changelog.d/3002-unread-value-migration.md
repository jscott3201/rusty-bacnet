---
section: Migration notes
---
- **Unread old values (#3002):** in the confirmation text of MCP and the
  one-shot CLI, an old value that couldn't be read is `?`, as in the TUI.
  It was `NULL`, which now means an empty priority slot only.
