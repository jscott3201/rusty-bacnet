---
section: Migration notes
---
- **Watch options and snapshots (Rust API, #3137, #3138, #3188, #3233):**
  `watch::hub::WatchOptions` gains `check_every`, `max_subscriptions` and
  `silent_after`: end a literal with `..WatchOptions::default()`.
  `watch::hub::Snapshot` gains `checks`, `check_failures`, `silences` and
  `restarted`: end a literal with `..Snapshot::default()` and a pattern with
  `..`. A match on `watch::Via` needs a `Check` arm.
