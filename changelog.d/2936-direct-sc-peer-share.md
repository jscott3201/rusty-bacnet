---
section: Security
---
- The server's per-peer request and segmented-response limits count a direct
  BACnet/SC peer by its verified certificate, not the VMAC it claims: a new
  VMAC is no new share, and another certificate on that VMAC has its own
  (#2936).
