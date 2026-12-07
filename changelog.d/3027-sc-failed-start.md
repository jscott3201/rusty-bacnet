---
section: Fixed
---
- A BACnet/SC transport whose first hub connect fails keeps nothing of it:
  its status reads as never connected, and a later `start` is refused as
  closed rather than already started, since the failed start used the hub
  socket (#3027).
