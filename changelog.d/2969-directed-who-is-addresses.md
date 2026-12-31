---
section: Security
---
- **MCP:** `bacnet_discover` with a range could send a directed Who-Is to a
  broadcast, multicast or loopback address. It now refuses those and the
  profile's own address, whether or not a device was found there (#2969).
