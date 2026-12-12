---
section: Changed
---
- **Breaking (Rust API):** `set_commit_cadence` on the three logs returns `Result` and refuses a log without
  storage, where it did nothing. The cadence, still 100 records or 60 seconds, now says when the journal is
  synchronized (#2921).
