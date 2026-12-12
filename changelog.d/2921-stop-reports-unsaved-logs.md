---
section: Changed
---
- **Breaking (behaviour):** `BACnetServer::stop()` returns `Error::Persistence` (Python: raises `BacnetError`)
  naming each log whose storage failed and may hold less than the log served. Everything is stopped and the
  files are free by then; a second `stop()` returns (#2921).
