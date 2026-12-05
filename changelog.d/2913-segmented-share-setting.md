---
section: Added
---
- **Breaking (Rust API):** `RequestAdmissionPolicy` gains
  `max_segmented_responses_per_peer`, and `RequestAdmissionCounters` gains
  `segmented_global_overloaded_total` and `segmented_peer_overloaded_total`,
  the segmented responses refused at the server's cap and at a peer's share
  (#2913).
