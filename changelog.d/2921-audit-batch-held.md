---
section: Changed
---
- **Breaking (Rust API):** `AuditBatchStage` gains `Held`: the log keeps an unconfirmed batch in memory,
  not stored, while it refuses records. The bundled server forwards nothing for it (#2921).
