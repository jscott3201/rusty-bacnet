---
section: Fixed
---
- A BACnet/SC transport whose first hub connect fails, or whose `start` is
  dropped mid-connect, keeps nothing of it: its status reads as never
  connected, and a later `start`, a send or a direct listener's registration
  is refused as closed, since the failed start used the hub socket (#3027).
