---
section: Changed
---
- **Breaking (Rust API):** `ClientConfig` carries `requests: RequestSettings` in place of its millisecond timer
  fields, and `MAX_MIN_REQUEST_INTERVAL_MS` is removed. No default changes (#2928).
