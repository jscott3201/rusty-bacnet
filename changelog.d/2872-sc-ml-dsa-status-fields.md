---
section: Changed
---
- **Breaking (Rust API):** `ScHubStatus` gains `authentication_policy`, so
  code that builds or destructures it names the new field.
  `ScHubOutcomeCounts` gains `authentication_refusals` (#2872).
