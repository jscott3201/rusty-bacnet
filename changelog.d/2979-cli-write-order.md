---
section: Security
---
- **CLI:** A one-shot `write` or `writem` takes its profile's workspace, and
  checks the OS user it records, before its transport is built, so a write
  refused for either sends nothing (#2979).
