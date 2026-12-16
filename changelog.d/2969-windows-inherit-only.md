---
section: Security
---
- On Windows, MCP is no longer served from a profile workspace whose access list lets another user read or change the
  files made in it through an inherit-only entry. Such an entry was skipped, while a direct one was refused (#2969).
