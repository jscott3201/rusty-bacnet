---
section: Migration notes
---
- **Watch check reads (Rust API, #3137):** a match on `watch::Via` needs a `Check` arm. `watch::hub::WatchOptions` gains `check_every` (end a literal with `..WatchOptions::default()`); `watch::hub::Snapshot` has no default: a literal adds `checks`, `check_failures` and `silences`.
