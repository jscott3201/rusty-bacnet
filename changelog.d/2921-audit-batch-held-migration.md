---
section: Migration notes
---
- **Audit batch staging (Rust API, #2921):** code that matches on `AuditBatchStage` adds an arm for `Held`. Treat
  it as stored nowhere yet: do not acknowledge or forward the batch. A sink of your own never needs to return it.
