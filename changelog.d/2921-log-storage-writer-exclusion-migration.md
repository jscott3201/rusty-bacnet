---
section: Migration notes
---
- **Log storage backends (Rust API, #2921):** a `LogStorage` of your own returns
  `LogOpened { lengths, exclusion }` from `open`, with `WriterExclusion::Locked` if it holds a lock that
  refuses a second opener, `SingleWriter` if nothing else can write its medium, or `None`. Pass a `LockPolicy`
  to `AuditLogObject::new` (`Require` unless nothing else writes the storage). `LockPolicy` no longer needs `std`.
