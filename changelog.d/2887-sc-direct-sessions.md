---
section: Added
---
- `DirectListener::sessions()` lists what each peer a BACnet/SC direct
  listener accepted negotiated, ordered by VMAC and bounded by its
  accepted-peer limit, as `ScHub::sessions()` does for a hub's clients
  (#2887).
