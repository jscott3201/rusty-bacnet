---
section: Added
---
- B/IP `share_port_by_address` takes port 0 with an explicit interface: the
  system picks a port free on that address, the transport reports it, and
  unicast is taken there only (#3153).
