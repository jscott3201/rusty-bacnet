---
section: Added
---
- **Python API:** `Device.watch()` streams `WatchUpdate`s: COV renewed (up to
  28,800 s), polled where COV is refused or turned off (`"poll-only"`),
  retried after 5 minutes; address handles' points end if the device moves or
  is replaced; `close()`/`stop()` ends it; 256 settings a client (#2561,
  #2603).
