---
section: Changed
---
- **Breaking (Rust API):** `AuditBatchStage` gains `Held`: while storage fails it, the log keeps an unconfirmed
  batch in memory, not stored, until an image lands. Held notifications, once stored, are not forwarded to a parent
  log (#2921).
