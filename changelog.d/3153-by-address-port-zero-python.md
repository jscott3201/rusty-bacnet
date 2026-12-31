---
section: Added
---
- **Python API:** `share_port_by_address=True` takes `port=0` with an explicit
  `interface`, on a client, server or `BACnetNode.bip`. A server's or node's
  `local_address()` reports the port the system picked (#3153).
