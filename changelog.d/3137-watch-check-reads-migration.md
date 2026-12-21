---
section: Migration notes
---
- **Watch check reads (Rust API, #3137):** `watch::Via` gains `Check`: a match on it needs the arm. `watch::hub::WatchOptions` gains `check_every` and `watch::hub::Snapshot` gains `checks`, `check_failures` and `silences`: end a struct literal with `..WatchOptions::default()`.
