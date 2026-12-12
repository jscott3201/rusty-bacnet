---
section: Added
---
- **Rust API:** `LogStorage::close` gives up a log storage's lock for good and empties the slot of an image in
  progress. A log calls it when it lets go of its storage, and when a start fails after the open, so the
  files can be opened again through a new storage at once (#2921).
