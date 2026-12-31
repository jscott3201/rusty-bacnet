---
section: Changed
---
- **Breaking (Rust API):** `bacnet_device_core`'s `ReporterCounters`,
  `CovCounters` and `TimedCounts` hold `u32` counts since the last take, with
  the new `Reporter::take_counters`. The server's `u64` totals are
  `bacnet_server::cov::CovCounters` (#2999).
