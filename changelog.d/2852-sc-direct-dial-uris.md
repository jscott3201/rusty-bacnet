---
section: Fixed
---
- A BACnet/SC send dials each URI of an Address-Resolution-ACK once,
  however often the ACK names it. A dial it gives up backs its URI off
  before the goodbye and counts the delay again once the goodbye ends, so
  a sender that waits for each reply goes by the hub, not a new dial
  (#2852).
