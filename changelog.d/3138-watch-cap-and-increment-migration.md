---
section: Migration notes
---
- **Watch options (Rust API, #3138):** `watch::hub::WatchOptions` gains `max_subscriptions`, `None` for no cap: end a struct literal with `..WatchOptions::default()`. A point's priority and increment go to `WatchControl::add_with` as `watch::PointOptions`.
