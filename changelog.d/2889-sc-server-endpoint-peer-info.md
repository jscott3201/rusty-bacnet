---
section: Added
---
- **Python API:** `BACnetServer.sc_peer_info()` and `ScEndpoint.sc_peer_info()`
  read the BACnet/SC hub connection the server or endpoint dialled, as
  `BACnetClient.sc_peer_info()` does: an `ScPeerInfo`, or `None` while the
  link is down (#2889).
