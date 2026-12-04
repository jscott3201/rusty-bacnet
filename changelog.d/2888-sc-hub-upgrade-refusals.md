---
section: Added
---
- A BACnet/SC hub counts the WebSocket upgrades it refuses, a request without
  its subprotocol or one that is not a valid upgrade, in
  `ScHubOutcomeCounts::websocket_upgrade_refusals`, apart from timeouts
  (#2888).
