---
section: Added
---
- Python: `BACnetServer` takes `sc_port_change_policy` (`"deny_all"` or a
  callable given an `ScPortChangeContext`) and `sc_certificate_storage`, and
  `BACnetNode.sc` `port_change_policy` and `certificate_storage`; with them
  `protocol_revision=24` works on BACnet/SC, on Windows from #3078 (#2852).
