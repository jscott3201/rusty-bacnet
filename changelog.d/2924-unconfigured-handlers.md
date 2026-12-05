---
section: Changed
---
- **Breaking (Rust API):** `bacnet_server::handlers` no longer exports the
  unconfigured CreateObject, DeleteObject, file, SubscribeCOV, ReadRange,
  event-summary, AuditLogQuery and list-element handlers, which skipped the
  server's budgets. A running server answers these services (#2924).
