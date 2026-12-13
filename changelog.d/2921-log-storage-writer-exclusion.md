---
section: Changed
---
- **Breaking (Rust API):** `LogStorage::open` returns `LogOpened`, whose `WriterExclusion` says how the
  backend keeps a second writer out. The three logs warn of one that keeps nobody out; the Audit Log refuses
  it unless `AuditLogObject::new` is given `LockPolicy::WarnIfUnsupported` (#2921).
