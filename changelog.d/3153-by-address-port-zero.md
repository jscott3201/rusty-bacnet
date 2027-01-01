---
section: Added
---
- B/IP `share_port_by_address` takes port 0 with an explicit interface: the
  system picks a port free on that address, and the transport, or
  `local_address()` in Python, reports it. Python clients, servers and
  `BACnetNode.bip` take it too (#3153).
