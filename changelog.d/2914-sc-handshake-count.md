---
section: Changed
---
- A BACnet/SC hub's `handshake_count` (Rust `ScHubStatus`, Python `status()`)
  counts each connection from accept until it registers or ends, as the
  admission check does, and no longer counts a replaced registration while
  its connection closes (#2914).
