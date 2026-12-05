---
section: Changed
---
- **Breaking (Rust API):** `ServerConfig` has a new `password_throttle` field
  and `DccOutcomeCounters` a new `throttled_total`; the server builders take
  `password_throttle`, `BACnetServer::reinit_outcome_counters` counts
  ReinitializeDevice password refusals, and Python has both (#2915).
