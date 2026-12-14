---
section: Changed
---
- **Breaking (Rust API):** the endpoint's `session` module is `bacnet_endpoint::node`, `SessionExit` is `NodeExit` and
  `PolicyCountersSnapshot` is `ClassifierCounters`, so every name says node (#2617).
