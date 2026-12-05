---
section: Changed
---
- **Breaking (Rust API):** `EventReporting`'s intrinsic evaluation and tick,
  and the detectors' `evaluate`, `probe` and `tick`, take a
  `bacnet_time::Instant`, and `next_due` says when a pending transition is due
  (#2303).
