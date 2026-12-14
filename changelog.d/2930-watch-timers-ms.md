---
section: Changed
---
- **Breaking (Python API):** `BACnetClient`'s watch timers are ints of
  milliseconds like every other timer: `watch_lifetime_ms` (whole seconds,
  1000 to 28800000) and `watch_poll_interval_ms` (1000 to 3600000), as
  keywords and attributes; 0 and a part-second lifetime are refused (#2930).
