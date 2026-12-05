---
section: Security
---
- A BACnet/SC hub and the direct-connection listener cap the TLS handshakes
  pending from one source address, 8 by default (an IPv4 address or an IPv6
  /64), so one host without a certificate can no longer hold every handshake
  slot and lock out clients that reconnect (#2914).
