---
section: Migration notes
---
- **Silent devices in a watch (#3188):** `State::Unreachable` (Python
  `"unreachable"`) and its `why` no longer mean that a point isn't
  subscribed: a subscribed point has both while its device is silent, and
  `watch::hub::Snapshot::source` stays `Source::Cov`. In Rust,
  `poll_backoff` spaces a silent device's probes, not its polls, and
  `MissingDevice::Fail` gives up only a point whose device no way was ever
  known to.
