---
section: Added
---
- A stopped server lets go of its logs' files, so they can be opened again at
  once, by the same process too. **Rust API:** `LogStorage::close` does it for
  one log, and `DurableWrites::release_storage` for an object with storage of
  its own (#2921).
