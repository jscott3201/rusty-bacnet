---
section: Added
---
- **Breaking (Rust API):** `ScHubAdmissionLimits` gains
  `max_handshakes_per_source` and `new` takes it third; the direct listener
  sets its own with `DirectAcceptConfig::with_max_handshakes_per_source`, and
  hub refusals count in `source_handshake_accept_drops` (#2914).
