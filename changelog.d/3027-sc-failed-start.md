---
section: Fixed
---
- A BACnet/SC transport whose first hub connect fails, or whose `start` is
  dropped before it ends, reads as never connected, and a later `start` or
  send on it is refused as closed: make a new one (#3027).
