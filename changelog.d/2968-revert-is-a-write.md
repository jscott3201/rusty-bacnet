---
section: Security
---
- **MCP:** a revert is a write: `bacnet_revert` takes the tier of the write
  that puts the old value back, is covered by a plan grant only where the
  plan covers that write (and counts against it), has the client confirm
  only T1 reverts, and skips the rest for a person (#2968).
