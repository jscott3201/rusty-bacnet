---
section: Added
---
- BACnet/SC links take a disconnect wait, 1 to 300 seconds (default 1): how
  long a failover, a return to the primary hub or a closing outbound direct
  connection waits for the peer's Disconnect-ACK. A stop waits at most 2
  seconds (#2852).
