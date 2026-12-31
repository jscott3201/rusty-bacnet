---
section: Added
---
- **Python API:** `BACnetServer.add_sc_network_port` registers an SC server's
  Network Port; `hub=` lends it a running `ScHub`. `BACnetServer.sc` and
  `BACnetNode.sc` take `certificate_storage` and `port_change_policy` for
  `protocol_revision=24`; `sc_port_activation()` tells faults (#2852).
