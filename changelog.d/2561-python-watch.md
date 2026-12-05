---
section: Added
---
- **Python API:** `Device.watch()` streams `WatchUpdate`s: COV renewed
  (lifetime up to 28,800 s), polling where COV is refused, retries after 5
  minutes, an address handle's points given up if its device moves or another
  takes it; `close()` or `stop()` ends it; 256 settings a client (#2561,
  #2603).
