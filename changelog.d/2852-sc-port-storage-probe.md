---
section: Added
---
- A server with BACnet/SC port storage saves each port's state once at
  start and takes SC port changes only if that save succeeds;
  `BACnetServer::sc_port_activation()` says whether it does, and why not
  (#2852).
