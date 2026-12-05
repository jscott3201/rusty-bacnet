---
section: Changed
---
- **Breaking (Rust API):** persisted state that can't be loaded or saved is
  the new `Error::Persistence(PersistenceError)`, an opaque error with a kind,
  in every build, instead of `Error::Encoding` or `OutOfRange` (#1833).
