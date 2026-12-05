---
section: Added
---
- **Python API:** `BACnetServer(max_segmented_responses_per_peer=8)` sets
  each peer's share of segmented responses, and `request_admission_counters()`
  gains `segmented_global_overloaded_total` and
  `segmented_peer_overloaded_total` (#2913).
