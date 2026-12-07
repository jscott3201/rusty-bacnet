---
section: Fixed
---
- A BACnet/SC send dials each URI of an Address-Resolution-ACK once,
  however often the ACK names it, and a dial it gives up backs its URI off
  before the goodbye, so sends meanwhile go by the hub (#2852).
