---
section: Added
---
- A BACnet/SC Network Port reads its MAC_Address from the VMAC its link
  connected with, and from protocol revision 24 carries Addendum cc's SC rows
  (hub URIs, timers, hub connector state, direct-connect rows, certificate
  Files), read from the link; claim 24 on such a port stays refused (#2852).
