---
section: Changed
---
- **Wire:** A direct BACnet/SC listener sends a quiet peer it has written to a
  Heartbeat-Request and a WebSocket Ping, at half the idle bound; a peer that
  answers either stays connected (#2954).
