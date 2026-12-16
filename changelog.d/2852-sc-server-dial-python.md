---
section: Changed
---
- Python: `BACnetServer(transport="sc")` gives up a hub dial after 10
  seconds, where it set no limit, and checks its VMAC, device UUID, heartbeat
  times and hub URL before it dials, so a bad one is refused without a
  connection (#2852).
