---
section: Fixed
---
- A BACnet/SC send dials each URI of an Address-Resolution-ACK once,
  however often the ACK names it. A dial it gives up backs its URI off
  before the goodbye, so sends meanwhile go by the hub, and counts the
  delay again once the goodbye ends (#2852).
