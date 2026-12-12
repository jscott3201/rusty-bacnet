---
section: Changed
---
- **Breaking (Rust API):** a durable Trend Log, Event Log or Trend Log Multiple appends each record to a
  journal instead of writing the whole log at every commit. `LogPersistence` and `FileLogPersistence` are
  removed; `with_persistence` is `with_storage`, taking a `LogStorage` (#2921).
