---
section: Security
---
- A BACnet/SC hub and the direct-connection listener cap the connections from
  one source address still connecting (TLS, upgrade, Connect-Request), so one
  host without a certificate can no longer hold every slot: a hub 8 once half
  its handshake slots are held, direct accept 4 always (#2914).
