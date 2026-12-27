---
section: Changed
---
- A watch hub's cancel of a COV subscription waits up to 30 s for its turn at the device, then up to 30 s for its answer (#3231). One that never got its turn sent nothing, so it no longer starts the device's backoff.
