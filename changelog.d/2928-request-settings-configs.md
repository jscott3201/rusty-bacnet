---
section: Changed
---
- **Breaking (Rust API):** `ClientConfig` and `SessionConfig` carry
  `requests: RequestSettings` in place of their millisecond timer fields,
  `TsmConfig::segment_timeout` is a `Duration`, and
  `MAX_MIN_REQUEST_INTERVAL_MS` is removed. No default changes (#2928).
