---
section: Added
---
- Python: `BACnetServer.sc` and `BACnetNode.sc` take `port_change_policy`
  (`"deny_all"` or a callable given an `ScPortChangeContext`) and
  `certificate_storage`; with them `protocol_revision=24` works on BACnet/SC
  (#2852).
