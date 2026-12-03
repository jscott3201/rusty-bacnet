---
section: Fixed
---
- **Python API:** `BACnetRouter.counters()` reads every count as of one
  moment, so a policy denial under `"control"` no longer shows without its
  `denied`; in Rust, `BACnetRouter::counters_and_decisions()` reads the two
  together the same way (#2843).
