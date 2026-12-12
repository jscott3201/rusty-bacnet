---
section: Changed
---
- **Rust API:** `BACnetObject::holds_storage_lock` (feature `durable-writes`) says whether an object holds
  storage through a lock.
  `stop()` waits up to 5 s for a database the application holds only when one of its objects does: a log
  kept in memory alone no longer brings that wait (#2921).
