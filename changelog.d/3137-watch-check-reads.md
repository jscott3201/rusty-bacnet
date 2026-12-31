---
section: Changed
---
- **Breaking (Rust API):** `watch::Via` has a `Check` variant, and
  `watch::hub::WatchOptions` and `Snapshot` new fields. A watch can read
  each subscribed point again at an interval; one whose device stopped
  notifying is polled, with `Why::Silent`, and subscribed again later
  (#3137).
