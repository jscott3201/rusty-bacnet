---
section: Security
---
- The server's per-peer request and segmented-response limits count a direct
  BACnet/SC peer by its verified certificate, not its VMAC: taking over or
  changing a VMAC no longer moves or renews a share. A peer that names
  routed sources is still counted by those claims (#2936).
