---
section: Added
---
- **Wire:** Peers can change a BACnet/SC port at protocol revision 24: its
  direct-connect settings, Command and certificate Files.
  `ServerPolicy::authorize_sc_port_change` decides, and refuses by default; a
  ReinitializeDevice password alone activates nothing (#2852).
