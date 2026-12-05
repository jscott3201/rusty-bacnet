---
section: Added
---
- **Python API:** `Device.watch()` streams `WatchUpdate`s: COV renewed
  (lifetime up to 28,800 s), polling where COV is refused, retries after 5
  minutes, a point given up if its device moves or another takes its address;
  `close()` or `stop()` ends it; 256 settings a client (#2561, #2603).
