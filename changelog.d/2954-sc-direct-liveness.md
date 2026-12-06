---
section: Security
---
- **Wire:** A direct BACnet/SC listener asks a peer it has written to and
  not heard from since, at half the idle bound or at the first write after
  that: it sends a Heartbeat-Request and a WebSocket Ping, and a peer that
  answers either stays connected (#2954).
