---
section: Changed
---
- `BACnetServer::stop()` waits, for at most 5 s, for a BACnet/SC port
  activation's save that an aborted request left running, so a server
  built again on the same storage does not load it first (#2852).
