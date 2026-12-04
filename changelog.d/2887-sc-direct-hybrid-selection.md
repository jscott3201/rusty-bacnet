---
section: Changed
---
- **Wire:** under `prefer-hybrid`, a BACnet/SC direct listener ends on a
  hybrid key exchange whenever the dialling node offers one, wherever it lists
  it, as a hub already did; a node that lists a classical group first takes
  one more round trip (#2887).
