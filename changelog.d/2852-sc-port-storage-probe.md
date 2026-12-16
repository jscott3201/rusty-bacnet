---
section: Added
---
- A server whose BACnet/SC port claims revision 24 saves the port's state at
  start, and takes SC port changes only if that save succeeds;
  `BACnetServer::sc_port_activation()` says whether it did. Storage that can
  never make a save durable refuses the start (#2852).
