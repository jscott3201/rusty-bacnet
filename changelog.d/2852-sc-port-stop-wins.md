---
section: Fixed
---
- A BACnet/SC heartbeat timeout or expired rejection that met a stop could
  cut short the stop's wait for its Disconnect-ACK. The stop now finishes
  (#2852).
