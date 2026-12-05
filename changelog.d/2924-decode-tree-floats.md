---
section: Changed
---
- The frame decoder's field tree rounds the Real and Double values it reads
  tag by tag to six significant digits, as its named values already were, in
  the TUI's capture screen, Python's frame tree and the MCP decode tool
  (#2924).
