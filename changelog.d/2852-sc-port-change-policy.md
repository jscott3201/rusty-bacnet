---
section: Added
---
- `ServerPolicy::authorize_sc_port_change` (deny by default) decides writes
  to a BACnet/SC port's direct-connect enables and Command, and the
  activation of what waits; a ReinitializeDevice password alone activates
  none of it. Reachable once revision 24 opens for SC ports (#2852).
