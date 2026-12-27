---
section: Migration notes
---
- **Watch options (Rust API, #3188):** `watch::hub::WatchOptions` gains
  `silent_after` (end a literal with `..WatchOptions::default()`).
  `poll_backoff` now spaces the probes of a silent device instead of its
  polls: a device is polled again only once it answered a probe.
  `MissingDevice::Fail` gives up only a point whose device no way was ever
  known to: one reached before stays unreachable when its way goes.
