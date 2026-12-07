---
section: Added
---
- BACnet/SC links and link specs take a disconnect wait, 1 to 300 seconds
  (default 1), for the Disconnect-ACK at stop (within its 2 s budget),
  failover, primary restore and an outbound direct link's retirement;
  accepted links and a send's dial keep the 1 s close grace (#2852).
