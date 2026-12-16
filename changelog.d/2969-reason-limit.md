---
section: Fixed
---
- MCP's `bacnet_write` refuses a `reason` longer than the 200 characters its schema gives, before anything is read or
  the client is asked; it took any length into the audit log before (#2969).
